// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pola QSO edytowane w tabeli dziennika: odczyt, wpis i kontrola (`v1.6.0` #2, `2B`).
//!
//! Komórka, okno edycji i zmiana zbiorcza sprawdzają QSO tymi samymi funkcjami. Sprzeczność
//! pasma i częstotliwości jest pokazywana, nigdy naprawiana po cichu.

use crate::core::bandplan::{get_band_by_freq, get_band_by_name};
use crate::core::i18n::{Key, Msg, key};
use crate::core::prefix::PrefixInfo;
use crate::core::qso::{QsoIdentity, QsoIssue, QsoRecord};
use std::collections::HashSet;
use std::hash::BuildHasher;

/// Kolumna tabeli, którą można edytować.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellField {
    Date,
    Time,
    Call,
    Band,
    Mode,
    RstSent,
    RstRcvd,
    Name,
    Freq,
    CqZone,
    Iota,
    Comment,
}

/// Dlaczego wpisu nie da się zapisać.
#[derive(Debug, Clone, PartialEq)]
pub enum CellIssue {
    Frequency(String),
    Zone(String),
    Band(String),
    Mode(String),
    Qso(QsoIssue),
    /// Po zmianie QSO byłoby duplikatem innego.
    AlreadyInLog,
}

impl CellIssue {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::Frequency(text) => Msg::new(key::CELL_BAD_FREQUENCY).arg("value", text),
            Self::Zone(text) => Msg::new(key::CELL_BAD_ZONE).arg("value", text),
            Self::Band(text) => Msg::new(key::CELL_BAD_BAND).arg("value", text),
            Self::Mode(text) => Msg::new(key::CELL_BAD_MODE).arg("value", text),
            Self::Qso(issue) => issue.msg(),
            Self::AlreadyInLog => Msg::new(key::CELL_ALREADY_IN_LOG),
        }
    }
}

fn optional(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

impl CellField {
    pub const ALL: [Self; 12] = [
        Self::Date,
        Self::Time,
        Self::Call,
        Self::Band,
        Self::Mode,
        Self::RstSent,
        Self::RstRcvd,
        Self::Name,
        Self::Freq,
        Self::CqZone,
        Self::Iota,
        Self::Comment,
    ];

    /// Kolumna tabeli dziennika; `None` dla kolumn wyliczanych (nr, kraj, QSL).
    #[must_use]
    pub fn from_column(column: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.column() == column)
    }

    #[must_use]
    pub const fn column(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Time => "time",
            Self::Call => "callsign",
            Self::Band => "band",
            Self::Mode => "mode",
            Self::RstSent => "rst_s",
            Self::RstRcvd => "rst_r",
            Self::Name => "name",
            Self::Freq => "freq",
            Self::CqZone => "cqz",
            Self::Iota => "iota",
            Self::Comment => "comment",
        }
    }

    /// Nazwa pola w oknie zmiany zbiorczej.
    #[must_use]
    pub const fn name(self) -> Key {
        match self {
            Self::Date => key::QSO_DATE,
            Self::Time => key::QSO_TIME,
            Self::Call => key::QSO_CALLSIGN,
            Self::Band => key::QSO_BAND,
            Self::Mode => key::QSO_MODE,
            Self::RstSent => key::QSO_RST_SENT,
            Self::RstRcvd => key::QSO_RST_RCVD,
            Self::Name => key::QSO_NAME,
            Self::Freq => key::QSO_FREQ,
            Self::CqZone => key::GEO_CQ_ZONE,
            Self::Iota => key::QSO_IOTA,
            Self::Comment => key::QSO_COMMENT,
        }
    }

    /// Czy pole należy do tożsamości QSO (zmiana może dać duplikat).
    #[must_use]
    pub const fn is_identity(self) -> bool {
        matches!(
            self,
            Self::Date | Self::Time | Self::Call | Self::Band | Self::Mode | Self::Freq
        )
    }

    /// Wartość pola jako tekst do edycji.
    #[must_use]
    pub fn text(self, qso: &QsoRecord) -> String {
        match self {
            Self::Date => qso.qso_date.clone(),
            Self::Time => qso.time_on.clone(),
            Self::Call => qso.callsign.clone(),
            Self::Band => qso.band.clone(),
            Self::Mode => qso.mode.clone(),
            Self::RstSent => qso.rst_sent.clone(),
            Self::RstRcvd => qso.rst_rcvd.clone(),
            Self::Name => qso.name.clone().unwrap_or_default(),
            Self::Freq => qso.freq.map(|mhz| mhz.to_string()).unwrap_or_default(),
            Self::CqZone => qso.cqz.map(|zone| zone.to_string()).unwrap_or_default(),
            Self::Iota => qso.iota.clone().unwrap_or_default(),
            Self::Comment => qso.comment.clone().unwrap_or_default(),
        }
    }

    /// Wpisuje wartość bez porównania z innymi polami; pusty tekst usuwa pole nieobowiązkowe.
    pub fn write(self, qso: &mut QsoRecord, text: &str) -> Result<(), CellIssue> {
        let text = text.trim();
        match self {
            Self::Date => qso.qso_date = text.to_string(),
            Self::Time => qso.time_on = text.to_string(),
            Self::Call => qso.callsign = text.to_uppercase(),
            Self::Band => qso.band = band(text)?,
            Self::Mode => qso.mode = mode(text)?,
            Self::RstSent => qso.rst_sent = text.to_string(),
            Self::RstRcvd => qso.rst_rcvd = text.to_string(),
            Self::Name => qso.name = optional(text),
            Self::Freq => qso.freq = frequency(text)?,
            Self::CqZone => {
                let zone = |text: &str| text.parse().map_err(|_| CellIssue::Zone(text.into()));
                qso.cqz = optional(text).map(|text| zone(&text)).transpose()?;
            }
            Self::Iota => qso.iota = optional(&text.to_uppercase()),
            Self::Comment => qso.comment = optional(text),
        }
        Ok(())
    }
}

/// Pasmo z listy pasm amatorskich; `40` znaczy `40m`.
fn band(text: &str) -> Result<String, CellIssue> {
    if text.is_empty() {
        return Err(CellIssue::Qso(QsoIssue::EmptyBand));
    }
    let known = get_band_by_name(text).or_else(|| get_band_by_name(&format!("{text}m")));
    known
        .map(|band| band.name.to_string())
        .ok_or_else(|| CellIssue::Band(text.to_string()))
}

/// Nazwa emisji: litery, cyfry i łącznik, najwyżej 16 znaków.
fn mode(text: &str) -> Result<String, CellIssue> {
    if text.is_empty() {
        return Err(CellIssue::Qso(QsoIssue::EmptyMode));
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '/';
    if text.len() > 16 || !text.chars().all(allowed) {
        return Err(CellIssue::Mode(text.to_string()));
    }
    Ok(text.to_uppercase())
}

/// Częstotliwość w MHz; przecinek znaczy to samo co kropka.
pub fn frequency(text: &str) -> Result<Option<f64>, CellIssue> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parsed = text.replace(',', ".").parse::<f64>().ok();
    parsed
        .filter(|mhz| mhz.is_finite() && *mhz > 0.0)
        .map(Some)
        .ok_or_else(|| CellIssue::Frequency(text.to_string()))
}

/// Kontrola pasma i częstotliwości, gdy ta zmiana ruszyła choć jedno z nich. Stary rekord
/// ze sprzecznością da się dalej poprawiać w innych polach.
pub fn check_band(before: &QsoRecord, after: &QsoRecord) -> Result<(), QsoIssue> {
    if before.band.eq_ignore_ascii_case(&after.band) && before.freq == after.freq {
        return Ok(());
    }
    let (Some(mhz), Some(band)) = (after.freq, get_band_by_name(after.band.trim())) else {
        return Ok(());
    };
    let of_frequency = get_band_by_freq((mhz * 1_000_000.0).round() as u64);
    if of_frequency.is_some_and(|other| other.name == band.name) {
        return Ok(());
    }
    Err(QsoIssue::BandFrequency {
        band: band.name.to_string(),
        mhz,
    })
}

/// QSO po wpisaniu `text` w pole `field`.
pub fn edit_cell(before: &QsoRecord, field: CellField, text: &str) -> Result<QsoRecord, CellIssue> {
    let mut after = before.clone();
    // Nietknięta wartość przechodzi zawsze, także taka, której kontrola by nie przyjęła.
    if text.trim() == field.text(before).trim() {
        return Ok(after);
    }
    field.write(&mut after, text)?;
    check_band(before, &after).map_err(CellIssue::Qso)?;
    Ok(after)
}

/// Co stanie się z krajem i strefami po zmianie znaku.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recount {
    /// Znak się nie zmienił.
    Same,
    /// Kraj i strefy zostaną policzone od nowa.
    Recounted,
    /// Kraj wpisano ręcznie, więc zostaje.
    KeptByHand,
}

/// Po zmianie znaku liczy od nowa kraj, kontynent i strefy, które wynikały ze starego znaku.
/// Wartości wpisane ręcznie, także w tej samej edycji, zostają. `lookup` to reguły prefiksów.
pub fn recount_station(
    before: &QsoRecord,
    after: &mut QsoRecord,
    lookup: &dyn Fn(&str) -> Option<PrefixInfo>,
) -> Recount {
    if before
        .callsign
        .trim()
        .eq_ignore_ascii_case(after.callsign.trim())
    {
        return Recount::Same;
    }
    let old = lookup(before.callsign.trim());
    let number = |value: u32| (value > 0).then_some(value);
    let old_dxcc = old.as_ref().and_then(|info| number(info.dxcc));
    if before.dxcc.is_some() && before.dxcc != old_dxcc || after.dxcc != before.dxcc {
        return Recount::KeptByHand;
    }
    let new = lookup(after.callsign.trim());
    // Nazwa inna niż w regułach prefiksów to dane operatora albo z importu. Jest prawdziwa,
    // dopóki nowy znak jest z tego samego kraju.
    let same_country = before.dxcc.or(old_dxcc).is_some()
        && before.dxcc.or(old_dxcc) == new.as_ref().and_then(|info| number(info.dxcc));
    let typed = |value: &Option<String>, read: fn(&PrefixInfo) -> &String| {
        let value = value.as_deref().unwrap_or_default().trim();
        let known = old
            .as_ref()
            .map(|info| read(info).trim())
            .unwrap_or_default();
        same_country && !value.is_empty() && !value.eq_ignore_ascii_case(known)
    };
    let own_country = typed(&before.country, |info| &info.country);
    let own_continent = typed(&before.continent, |info| &info.continent);
    let new_number = |read: fn(&PrefixInfo) -> u32| new.as_ref().map(read).and_then(number);
    let new_text = |read: fn(&PrefixInfo) -> &String| {
        new.as_ref()
            .map(|info| read(info).trim().to_string())
            .filter(|text| !text.is_empty())
    };
    after.dxcc = new_number(|info| info.dxcc);
    if after.country == before.country && !own_country {
        after.country = new_text(|info| &info.country);
    }
    if after.continent == before.continent && !own_continent {
        after.continent = new_text(|info| &info.continent);
    }
    let old_number = |read: fn(&PrefixInfo) -> u32| old.as_ref().map(read).and_then(number);
    let computed = |value: Option<u32>, old: Option<u32>| value.is_none() || value == old;
    if after.cqz == before.cqz && computed(before.cqz, old_number(|info| info.cqz)) {
        after.cqz = new_number(|info| info.cqz);
    }
    if after.ituz == before.ituz && computed(before.ituz, old_number(|info| info.ituz)) {
        after.ituz = new_number(|info| info.ituz);
    }
    if own_country || own_continent {
        return Recount::KeptByHand;
    }
    Recount::Recounted
}

/// Podgląd zmiany zbiorczej jednego pola.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BulkPlan {
    /// QSO, które się zmienią: wersja przed i po.
    pub accepted: Vec<(QsoRecord, QsoRecord)>,
    /// QSO, które mają już tę wartość.
    pub unchanged: usize,
    pub rejected: Vec<(QsoRecord, CellIssue)>,
}

/// Sprawdza zmianę pola `field` w każdym z `records` osobno. `finish` to normalizacja i
/// kontrola zapisu, `taken` — tożsamości QSO, które już są w dzienniku.
#[must_use]
pub fn plan_bulk<S: BuildHasher>(
    records: Vec<QsoRecord>,
    field: CellField,
    text: &str,
    mut taken: HashSet<QsoIdentity, S>,
    finish: &dyn Fn(&QsoRecord, &mut QsoRecord) -> Result<(), QsoIssue>,
) -> BulkPlan {
    let mut plan = BulkPlan::default();
    for before in records {
        let edited = edit_cell(&before, field, text).and_then(|mut after| {
            finish(&before, &mut after).map_err(CellIssue::Qso)?;
            Ok(after)
        });
        match edited {
            Err(issue) => plan.rejected.push((before, issue)),
            Ok(after) if field.text(&after) == field.text(&before) => plan.unchanged += 1,
            Ok(after) => {
                let identity = after.identity();
                if identity != before.identity() && !taken.insert(identity) {
                    plan.rejected.push((before, CellIssue::AlreadyInLog));
                } else {
                    plan.accepted.push((before, after));
                }
            }
        }
    }
    plan
}

#[cfg(test)]
#[path = "log_cells_tests.rs"]
mod tests;
