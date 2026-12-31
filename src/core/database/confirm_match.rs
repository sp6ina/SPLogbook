// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Potwierdzenia z serwisu w dzienniku (`v1.6.0` #4, `4B`): które QSO zyskało potwierdzenie i
//! co to daje, które potwierdzenie nie ma pary i dlaczego, oraz które puste pola da się
//! uzupełnić. Samo dopasowanie jest w [`super::qsl`].

use super::history::RecordChange;
use super::qsl::{
    Placed, QSL_MATCH_CHUNK_SIZE, QSL_MATCH_WINDOW_SECS, QslConfirmationRecord,
    channel_modes_match, epoch_seconds, same_own_call,
};
use super::schema::QslChannel;
use super::{DbError, DbHandle, LogDatabase};
use crate::core::confirm_sync::{
    ConfirmService, DatabaseCheck, NearQso, Pending, PendingReason, RemoteConfirmation, Witness,
};
use crate::core::log_compare::LocalQso;
use crate::core::qso::QsoRecord;
use crate::core::qso_change::FieldChange;
use rusqlite::{OptionalExtension, Result, params};
use std::collections::{BTreeMap, HashSet};

/// Najdalsze QSO tej samej stacji, które może być źle zapisaną wersją potwierdzonego.
const NEAR_SECS: i64 = 86_400 + QSL_MATCH_WINDOW_SECS;

const fn channel(service: ConfirmService) -> QslChannel {
    match service {
        ConfirmService::Lotw => QslChannel::Lotw,
        ConfirmService::Eqsl => QslChannel::Eqsl,
        ConfirmService::Qrz => QslChannel::Qrz,
        ConfirmService::ClubLog => QslChannel::ClubLog,
        ConfirmService::Wavelog => QslChannel::Paper,
    }
}

/// Co daje nowe potwierdzenie w dyplomach DXCC i WAZ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gain {
    Country(u32),
    CountryOnBand(u32, String),
    Zone(u32),
}

/// Kraje, kraje na pasmach i strefy potwierdzone przed poborem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfirmedPlaces {
    countries: HashSet<u32>,
    bands: HashSet<(u32, String)>,
    zones: HashSet<u32>,
}

impl ConfirmedPlaces {
    /// Dolicza potwierdzone QSO i mówi, co jest w nim nowe.
    fn add(&mut self, qso: &QsoRecord) -> Vec<Gain> {
        let mut gains = Vec::new();
        if let Some(dxcc) = qso.dxcc.filter(|dxcc| *dxcc > 0) {
            let band = qso.band.to_lowercase();
            let new_band = self.bands.insert((dxcc, band.clone()));
            if self.countries.insert(dxcc) {
                gains.push(Gain::Country(dxcc));
            } else if new_band {
                gains.push(Gain::CountryOnBand(dxcc, band));
            }
        }
        if let Some(zone) = qso.cqz.filter(|zone| (1..=40).contains(zone))
            && self.zones.insert(zone)
        {
            gains.push(Gain::Zone(zone));
        }
        gains
    }
}

/// QSO, które zyskało potwierdzenie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewConfirmation {
    pub qso_id: i64,
    pub callsign: String,
    pub band: String,
    pub mode: String,
    pub qso_date: String,
    pub gains: Vec<Gain>,
    pub credit: Option<String>,
}

/// Puste pole QSO i wartość z serwisu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    pub qso_id: i64,
    pub callsign: String,
    pub field: String,
    pub value: String,
    /// Co jest teraz w polu: brak wartości, pusty tekst albo zero.
    pub before: serde_json::Value,
}

/// Pole, w którym dziennik i serwis mówią co innego. Dziennik zostaje bez zmian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub qso_id: i64,
    pub callsign: String,
    pub field: String,
    pub ours: String,
    pub theirs: String,
}

/// Wynik wpisania potwierdzeń do dziennika.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub new: Vec<NewConfirmation>,
    /// Potwierdzenia QSO, które były już potwierdzone.
    pub known: usize,
    pub pending: Vec<Pending>,
    /// Potwierdzenia dla własnych znaków, których w tym dzienniku nie ma.
    pub other_calls: BTreeMap<String, usize>,
    pub fills: Vec<Fill>,
    pub differences: Vec<Difference>,
}

/// Czego dotyczą potwierdzenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmScope {
    pub service: ConfirmService,
    pub journal: String,
    /// Znak dziennika: obowiązuje dla QSO bez własnego znaku.
    pub journal_call: String,
}

/// Prośba o kartę (OQRS) i QSO, którego dotyczy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardRequest {
    pub asked: RemoteConfirmation,
    /// `None`, gdy w dzienniku nie ma takiego QSO.
    pub qso_id: Option<i64>,
    /// `QSL_SENT` tego QSO.
    pub card: Option<String>,
}

fn record_of(item: &RemoteConfirmation) -> QslConfirmationRecord<'_> {
    QslConfirmationRecord {
        callsign: &item.callsign,
        band: &item.band,
        mode: &item.mode,
        qso_date: &item.qso_date,
        time_on: item.time_on.as_deref(),
        rdate: item.rdate.as_deref(),
        own_call: item.own_call.as_deref(),
    }
}

impl LogDatabase {
    /// Ślad bazy do zapisania razem ze znacznikiem.
    pub fn confirm_witness(&self, journal: &str, service: ConfirmService) -> Result<Witness> {
        let last = self
            .conn
            .prepare_cached("SELECT seq, at_utc FROM qso_history ORDER BY seq DESC LIMIT 1")?
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let (history_seq, history_at) = last.unwrap_or_default();
        Ok(Witness {
            history_seq,
            history_at,
            confirmed: self.confirmed_count(journal, service)?,
        })
    }

    fn confirmed_count(&self, journal: &str, service: ConfirmService) -> Result<usize> {
        let count: i64 = self
            .conn
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1 AND {}",
                channel(service).place().confirmed_sql()
            ))?
            .query_row([journal], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Czy ślad pasuje do tej bazy i czy pominięty wcześniej znak własny jest już w dzienniku.
    pub fn check_witness(
        &self,
        journal: &str,
        service: ConfirmService,
        witness: &Witness,
        other_calls: &[String],
    ) -> Result<DatabaseCheck> {
        // Pusta historia: baza jest ta sama, dopóki nic w niej nie zapisano.
        let history_holds = if witness.history_seq == 0 {
            self.history_seq()? == 0
        } else {
            self.conn
                .prepare_cached("SELECT at_utc FROM qso_history WHERE seq = ?1")?
                .query_row([witness.history_seq], |row| row.get::<_, i64>(0))
                .optional()?
                == Some(witness.history_at)
        };
        let own = if other_calls.is_empty() {
            HashSet::new()
        } else {
            self.own_calls(journal)?
        };
        Ok(DatabaseCheck {
            history_holds,
            confirmed: self.confirmed_count(journal, service)?,
            other_call_used: other_calls.iter().any(|call| own.contains(call)),
        })
    }

    /// Własne znaki wpisane w QSO dziennika, wielkimi literami.
    fn own_calls(&self, journal: &str) -> Result<HashSet<String>> {
        self.conn
            .prepare_cached(
                "SELECT DISTINCT UPPER(TRIM(station_callsign)) FROM qso_records \
                 WHERE journal_id = ?1 AND station_callsign <> ''",
            )?
            .query_map([journal], |row| row.get(0))?
            .collect()
    }

    /// QSO dziennika do porównania z serwisem i własne znaki, pod którymi je zrobiono.
    pub fn compare_rows(&self, journal: &str) -> Result<(Vec<LocalQso>, HashSet<String>)> {
        let rows = self
            .conn
            .prepare_cached(
                "SELECT id, callsign, band, mode, qso_date, time_on FROM qso_records \
                 WHERE journal_id = ?1",
            )?
            .query_map([journal], |row| {
                let (date, time): (String, String) = (row.get(4)?, row.get(5)?);
                Ok(LocalQso {
                    id: row.get(0)?,
                    callsign: row.get(1)?,
                    band: row.get(2)?,
                    mode: row.get(3)?,
                    at: epoch_seconds(&date, &time),
                })
            })?
            .collect::<Result<_>>()?;
        Ok((rows, self.own_calls(journal)?))
    }

    /// Co jest już potwierdzone kartą albo w LoTW, z liczników dyplomów.
    fn confirmed_places(&self, journal: &str) -> Result<ConfirmedPlaces> {
        let mut places = ConfirmedPlaces::default();
        for slot in self.award_slots(journal, super::award_slots::AWARD_DXCC)? {
            if let (true, Ok(dxcc)) = (slot.paper + slot.lotw > 0, slot.entity.parse()) {
                places.countries.insert(dxcc);
                places.bands.insert((dxcc, slot.band.to_lowercase()));
            }
        }
        for slot in self.award_slots(journal, super::award_slots::AWARD_WAZ)? {
            if let (true, Ok(zone)) = (slot.paper + slot.lotw > 0, slot.entity.parse()) {
                places.zones.insert(zone);
            }
        }
        Ok(places)
    }

    fn place(
        &self,
        scope: &ConfirmScope,
        items: &[RemoteConfirmation],
        keep_known: bool,
    ) -> Result<Vec<Placed>> {
        let records: Vec<QslConfirmationRecord<'_>> = items.iter().map(record_of).collect();
        let channel = channel(scope.service);
        let (journal, call) = (&scope.journal, &scope.journal_call);
        self.place_confirmations(journal, call, channel, &records, keep_known)
    }

    /// QSO, o których kartę proszą inne stacje, w kolejności próśb. Niczego nie zapisuje.
    pub fn card_requests(
        &self,
        scope: &ConfirmScope,
        asked: Vec<RemoteConfirmation>,
    ) -> Result<Vec<CardRequest>> {
        let mut requests = Vec::with_capacity(asked.len());
        for asked in asked {
            let id = self.find_confirmed(
                &scope.journal,
                &scope.journal_call,
                channel(scope.service),
                &record_of(&asked),
            )?;
            let found = match id {
                Some(id) => self.qsos_by_ids(&scope.journal, &[id])?.pop(),
                None => None,
            };
            requests.push(CardRequest {
                qso_id: found.as_ref().and_then(|qso| qso.id),
                card: found.map(|qso| qso.qsl_sent),
                asked,
            });
        }
        Ok(requests)
    }

    /// Dlaczego potwierdzenie nie ma pary i które QSO jest najbliższe.
    fn nearest(
        &self,
        scope: &ConfirmScope,
        item: &RemoteConfirmation,
    ) -> Result<(PendingReason, Option<NearQso>)> {
        let time = item.time_on.as_deref().unwrap_or("1200");
        let Some(at) = epoch_seconds(&item.qso_date, time) else {
            return Ok((PendingReason::NoQso, None));
        };
        let mut select = self.conn.prepare_cached(
            "SELECT id, band, mode, qso_date, time_on, station_callsign FROM qso_records \
             WHERE journal_id = ?1 AND callsign = ?2",
        )?;
        let call = item.callsign.trim().to_uppercase();
        let mut rows = select.query(params![scope.journal, call])?;
        let mut best: Option<(i64, PendingReason, NearQso)> = None;
        while let Some(row) = rows.next()? {
            let near = NearQso {
                qso_id: row.get(0)?,
                band: row.get(1)?,
                mode: row.get(2)?,
                qso_date: row.get(3)?,
                time_on: row.get(4)?,
            };
            let own: Option<String> = row.get(5)?;
            let Some(stored) = epoch_seconds(&near.qso_date, &near.time_on) else {
                continue;
            };
            if !same_own_call(
                own.as_deref(),
                &scope.journal_call,
                item.own_call.as_deref(),
            ) {
                continue;
            }
            let distance = (stored - at).abs();
            let band = near.band.eq_ignore_ascii_case(item.band.trim());
            let mode = channel_modes_match(channel(scope.service), &near.mode, &item.mode);
            let reason = match (band, mode) {
                (true, true) if distance <= NEAR_SECS => PendingReason::OtherTime,
                (true, false) if distance <= QSL_MATCH_WINDOW_SECS => PendingReason::OtherMode,
                (false, true) if distance <= QSL_MATCH_WINDOW_SECS => PendingReason::OtherBand,
                _ => continue,
            };
            if best.as_ref().is_none_or(|(so_far, ..)| distance < *so_far) {
                best = Some((distance, reason, near));
            }
        }
        Ok(
            best.map_or((PendingReason::NoQso, None), |(_, reason, near)| {
                (reason, Some(near))
            }),
        )
    }
}

/// Wpisuje potwierdzenia do dziennika porcjami, żeby zapis QSO nigdy nie czekał na całość.
/// `None`, gdy `stop` przerwał pracę: część potwierdzeń może być już wpisana, a wywołujący
/// zostawia stary znacznik.
pub fn apply_confirmations(
    db: &DbHandle,
    scope: &ConfirmScope,
    items: Vec<RemoteConfirmation>,
    stop: &dyn Fn() -> bool,
) -> std::result::Result<Option<Applied>, DbError> {
    apply(db, scope, items, false, stop)
}

/// Potwierdzenia z drugiej ręki (z serwera, który sam pobrał je z LoTW, eQSL albo QRZ): wpisuje
/// brakujące, a przy już potwierdzonym QSO niczego nie zmienia.
pub fn apply_secondhand(
    db: &DbHandle,
    scope: &ConfirmScope,
    items: Vec<RemoteConfirmation>,
    stop: &dyn Fn() -> bool,
) -> std::result::Result<Option<Applied>, DbError> {
    apply(db, scope, items, true, stop)
}

fn apply(
    db: &DbHandle,
    scope: &ConfirmScope,
    items: Vec<RemoteConfirmation>,
    keep_known: bool,
    stop: &dyn Fn() -> bool,
) -> std::result::Result<Option<Applied>, DbError> {
    let journal = scope.journal.clone();
    let (own_calls, mut places) =
        db.read_blocking(move |db| Ok((db.own_calls(&journal)?, db.confirmed_places(&journal)?)))?;
    let mut applied = Applied::default();
    let journal_call = scope.journal_call.trim().to_uppercase();
    let is_mine = |item: &RemoteConfirmation| {
        let own = item.own_call.as_deref().unwrap_or_default().trim();
        let own = own.to_uppercase();
        own.is_empty() || journal_call.is_empty() || own == journal_call || own_calls.contains(&own)
    };
    let mut mine = Vec::with_capacity(items.len());
    for item in items {
        if is_mine(&item) {
            mine.push(item);
        } else {
            let call = item.own_call.unwrap_or_default().trim().to_uppercase();
            *applied.other_calls.entry(call).or_default() += 1;
        }
    }
    let mut mine = mine.into_iter().peekable();
    while mine.peek().is_some() {
        if stop() {
            return Ok(None);
        }
        let chunk: Vec<_> = mine.by_ref().take(QSL_MATCH_CHUNK_SIZE).collect();
        let writer = scope.clone();
        let (chunk, placed) = db.write_blocking(move |db| {
            let placed = db.place(&writer, &chunk, keep_known)?;
            Ok((chunk, placed))
        })?;
        let reader = scope.clone();
        let read = db.read_blocking(move |db| read_back(db, &reader, chunk, &placed))?;
        for (item, state) in read {
            absorb(&mut applied, &mut places, scope.service, item, state);
        }
    }
    Ok(Some(applied))
}

/// Potwierdzenie po zapisie: jego QSO albo powód, dla którego go nie ma.
enum Read {
    Matched(Box<QsoRecord>, bool),
    Waiting(PendingReason, Option<NearQso>),
}

fn read_back(
    db: &LogDatabase,
    scope: &ConfirmScope,
    chunk: Vec<RemoteConfirmation>,
    placed: &[Placed],
) -> Result<Vec<(RemoteConfirmation, Read)>> {
    let ids: Vec<i64> = placed
        .iter()
        .filter_map(|placed| match placed {
            Placed::New(id) | Placed::Known(id) => Some(*id),
            Placed::Ambiguous | Placed::Unmatched => None,
        })
        .collect();
    let mut qsos: std::collections::HashMap<i64, QsoRecord> = db
        .qsos_by_ids(&scope.journal, &ids)?
        .into_iter()
        .filter_map(|qso| Some((qso.id?, qso)))
        .collect();
    let mut read = Vec::with_capacity(chunk.len());
    for (item, placed) in chunk.into_iter().zip(placed) {
        let state = match placed {
            Placed::New(id) | Placed::Known(id) => {
                // QSO usunięte między zapisem a odczytem nie ma już czego pokazać.
                let Some(qso) = qsos.get(id).cloned() else {
                    continue;
                };
                Read::Matched(Box::new(qso), matches!(placed, Placed::New(_)))
            }
            Placed::Ambiguous => Read::Waiting(PendingReason::Ambiguous, None),
            Placed::Unmatched => {
                let (reason, near) = db.nearest(scope, &item)?;
                Read::Waiting(reason, near)
            }
        };
        read.push((item, state));
    }
    qsos.clear();
    Ok(read)
}

fn absorb(
    applied: &mut Applied,
    places: &mut ConfirmedPlaces,
    service: ConfirmService,
    item: RemoteConfirmation,
    state: Read,
) {
    let (qso, new) = match state {
        Read::Matched(qso, new) => (qso, new),
        Read::Waiting(reason, near) => {
            applied.pending.push(Pending {
                confirmation: item,
                reason,
                near,
            });
            return;
        }
    };
    let qso_id = qso.id.unwrap_or_default();
    for (field, theirs) in &item.detail {
        let ours = field_text(&qso, field);
        if ours.is_empty() {
            applied.fills.push(Fill {
                qso_id,
                callsign: qso.callsign.clone(),
                field: field.clone(),
                value: theirs.clone(),
                before: blank_value(&qso, field),
            });
        } else if !same_value(field, &ours, theirs) {
            applied.differences.push(Difference {
                qso_id,
                callsign: qso.callsign.clone(),
                field: field.clone(),
                ours,
                theirs: theirs.clone(),
            });
        }
    }
    if !new {
        applied.known += 1;
        return;
    }
    // ARRL i CQ nie uznają eQSL w DXCC, a potwierdzeń z QRZ nie uznaje żaden sponsor liczonych
    // tu dyplomów, więc zyski są tylko z LoTW.
    let gains = match service {
        ConfirmService::Lotw => places.add(&qso),
        ConfirmService::Eqsl
        | ConfirmService::Qrz
        | ConfirmService::ClubLog
        | ConfirmService::Wavelog => Vec::new(),
    };
    applied.new.push(NewConfirmation {
        qso_id,
        gains,
        credit: item.credit,
        callsign: qso.callsign,
        band: qso.band,
        mode: qso.mode,
        qso_date: qso.qso_date,
    });
}

/// Pola QSO, które serwis podaje z karty drugiej stacji.
pub const DETAIL_FIELDS: [&str; 8] = [
    "dxcc",
    "cqz",
    "ituz",
    "iota",
    "gridsquare",
    "vucc_grids",
    "state",
    "cnty",
];

const NUMBER_FIELDS: [&str; 3] = ["dxcc", "cqz", "ituz"];

/// Wartość pola z [`DETAIL_FIELDS`] jako tekst; pusty, gdy pole jest puste.
#[must_use]
pub fn field_text(qso: &QsoRecord, field: &str) -> String {
    let number = |value: Option<u32>| value.filter(|n| *n > 0).map(|n| n.to_string());
    let text = |value: &Option<String>| value.as_deref().map(|v| v.trim().to_string());
    match field {
        "dxcc" => number(qso.dxcc),
        "cqz" => number(qso.cqz),
        "ituz" => number(qso.ituz),
        "iota" => text(&qso.iota),
        "gridsquare" => text(&qso.gridsquare),
        "vucc_grids" => text(&qso.vucc_grids),
        "state" => text(&qso.state),
        "cnty" => text(&qso.cnty),
        _ => None,
    }
    .unwrap_or_default()
}

/// Zapisana wartość pola, które [`field_text`] uznaje za puste.
fn blank_value(qso: &QsoRecord, field: &str) -> serde_json::Value {
    match field {
        "dxcc" => qso.dxcc.into(),
        "cqz" => qso.cqz.into(),
        "ituz" => qso.ituz.into(),
        "iota" => qso.iota.clone().into(),
        "gridsquare" => qso.gridsquare.clone().into(),
        "vucc_grids" => qso.vucc_grids.clone().into(),
        "state" => qso.state.clone().into(),
        "cnty" => qso.cnty.clone().into(),
        _ => serde_json::Value::Null,
    }
}

/// Lokator krótszy i dłuższy to to samo miejsce, tylko dokładniej.
fn same_value(field: &str, ours: &str, theirs: &str) -> bool {
    let (ours, theirs) = (ours.trim().to_uppercase(), theirs.trim().to_uppercase());
    ours == theirs
        || (field == "gridsquare" && (ours.starts_with(&theirs) || theirs.starts_with(&ours)))
}

/// Uzupełnienia jako zwykła zmiana pól QSO: idzie przez historię, więc da się ją cofnąć, a pole
/// wypełnione w międzyczasie zatrzyma zapis.
#[must_use]
pub fn fill_changes(fills: &[Fill]) -> Vec<RecordChange> {
    let mut by_qso: BTreeMap<i64, Vec<FieldChange>> = BTreeMap::new();
    for fill in fills {
        let after = if NUMBER_FIELDS.contains(&fill.field.as_str()) {
            let Ok(number) = fill.value.trim().parse::<u32>() else {
                continue;
            };
            number.into()
        } else {
            fill.value.trim().into()
        };
        let changes = by_qso.entry(fill.qso_id).or_default();
        if changes.iter().all(|change| change.field != fill.field) {
            changes.push(FieldChange {
                field: fill.field.clone(),
                before: fill.before.clone(),
                after,
            });
        }
    }
    let records = by_qso.into_iter();
    records
        .map(|(id, changes)| RecordChange { id, changes })
        .collect()
}

#[cfg(test)]
#[path = "confirm_match_tests.rs"]
mod tests;
