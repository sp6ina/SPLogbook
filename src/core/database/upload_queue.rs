// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Jedna kolejka wysyłki dla wszystkich serwisów (`v1.6.0` #4, `4B`).
//!
//! Tabela `upload_queue` mówi, **co** czeka: jedno QSO dla jednego serwisu. Treści QSO w niej nie
//! ma (`adif_data` jest puste): powstaje z dziennika tuż przed wysłaniem, więc poprawka i
//! usunięcie wpisu działają od razu (usunięcie kasuje pozycję kluczem obcym). Punkty kontrolne
//! `upload_plans` / `upload_batches` mówią, **co się stało**: każda próba to osobny plan
//! `q-…` z jedną paczką, więc ten sam zbiór QSO można wysłać drugi raz bez pomylenia z pierwszym.
//!
//! Kolumna `last_error` niesie stan pozycji jako JSON ([`Note`]); `NULL` = czeka od teraz.
//!
//! Zmiana treści QSO zostawia ślad w pozycji (`edited`, `earlier`), w tej samej transakcji co
//! zapis QSO. Dzięki temu wynik próby nie ukryje poprawki, której serwis nie dostał, także po
//! ponownym uruchomieniu programu. Nie trzeba do tego historii ani drugiej kopii treści.
//!
//! | Krok | Transakcja | Awaria po nim |
//! |---|---|---|
//! | [`LogDatabase::enqueue_upload`] | razem z zapisem QSO | pozycja czeka |
//! | [`LogDatabase::take_upload_attempt`] | plan, paczka „w locie”, pozycje „wysyłane” | wynik nieznany |
//! | wysłanie | żadna | wynik nieznany |
//! | [`LogDatabase::finish_upload_attempt`] | wynik, stan przy QSO, pozycje | gotowe |
//!
//! Kolejka nie rośnie bez końca: ma najwyżej jedną pozycję na QSO i serwis. Zakończonych prób
//! zostaje [`KEPT_ATTEMPTS`].

use super::LogDatabase;
use super::history::ChangeOrigin;
use super::journal_change::NO_OWN_CALL;
use super::upload_checkpoint::CheckpointError;
use crate::core::own_station::{fill_own_call, lacks_own_call};
use crate::core::qso::QsoRecord;
use crate::core::upload_checkpoint::{BatchState, ErrorClass, OutcomeSnapshot, PlanState};
use crate::core::upload_outcome::{
    Decision, REASON_FILE, REASON_INTERRUPTED, REASON_JOURNAL, REASON_OLD_QUEUE, REASON_RESTORED,
    SendOutcome, decide, detects_duplicates,
};
use crate::core::upload_plan::{
    JournalId, PlanRecord, SelectionPolicy, StoredPlanIdentity, UploadPlan, UploadTarget,
};
use crate::core::upload_state::{
    ban_status, changed_after_upload, must_not_send, sent_field, upload_status,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Ile zakończonych prób zostaje w bazie jako zapis tego, co się stało.
pub const KEPT_ATTEMPTS: usize = 500;

/// Pole w opisie usunięcia w `qso_history` z pozycjami kolejki usuniętych QSO.
pub(crate) const QUEUE_KEY: &str = "upload_queue";

/// Pozycja kolejki usuniętego QSO: `id`, serwis i stan (`last_error`).
pub(crate) type QueuedUpload = (i64, String, Option<String>);

/// Gdzie historia opisuje usunięcie.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Deleted {
    /// Ostatnie usunięcie QSO o tym `id`.
    Qso(i64),
    /// Duże usunięcie o tym `action_id`.
    Large(i64),
}

/// Stan pozycji kolejki.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    /// Czeka; `at` mówi od kiedy wolno wysłać.
    #[default]
    Waiting,
    /// Zbierane do paczki, która wyjdzie o `at` (LoTW).
    Collecting,
    /// Czeka na następną próbę o `at`.
    Retry,
    /// W trakcie wysyłania (`plan`).
    Sending,
    /// Serwis odrzucił QSO.
    Rejected,
    /// Nie wiadomo, czy QSO doszło.
    Unknown,
}

impl ItemState {
    /// Bez decyzji operatora nic się z pozycją nie stanie.
    #[must_use]
    pub const fn needs_decision(self) -> bool {
        matches!(self, Self::Rejected | Self::Unknown)
    }
}

/// Co serwis mógł zapisać w poprzedniej próbie o nieznanym wyniku.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Earlier {
    /// Taką samą treść, jaka jest w dzienniku.
    Same,
    /// Treść sprzed poprawki.
    Changed,
}

/// Stan pozycji zapisany w `last_error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Note {
    #[serde(default)]
    pub state: ItemState,
    /// Od kiedy wolno wysłać (sekundy uniksowe); brak = pozycja nie wychodzi sama.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Największa następna paczka z tą pozycją (szukanie złego QSO w paczce).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<usize>,
    /// Operator kazał wysłać ponownie QSO, które serwis już ma.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    /// Treść QSO zmieniła się po rozpoczęciu trwającej próby.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<Earlier>,
    /// `at` obowiązuje cały serwis, nie tylko tę pozycję.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
}

/// Dlaczego cały serwis czeka.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// Brak połączenia; polecenie operatora może spróbować od razu.
    Offline,
    /// Serwis prosił o przerwę (429, `Retry-After`).
    Service,
}

impl Note {
    fn read(raw: Option<&str>) -> Self {
        raw.map_or_else(
            || Self {
                at: Some(0),
                ..Self::default()
            },
            |raw| {
                serde_json::from_str(raw).unwrap_or_else(|_| Self {
                    state: ItemState::Rejected,
                    why: Some(raw.to_string()),
                    ..Self::default()
                })
            },
        )
    }

    fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Pozycja gotowa do wysłania od nowa: zostaje tylko to, co wiadomo o treści w serwisie.
    fn ready_again(&self) -> Self {
        Self {
            at: Some(0),
            again: self.again,
            earlier: self.earlier,
            ..Self::default()
        }
    }
}

/// Jak dopisać QSO do kolejki.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueue {
    /// Wyślij przy najbliższej okazji; pozycja, która już jest, zostaje bez zmian.
    Now,
    /// Zbieraj do paczki wysyłanej o podanej chwili.
    CollectUntil(u64),
    /// Wyślij ponownie QSO zmienione po wysłaniu.
    Again,
}

/// Próba wysłania: paczka jest zapisana jako „w locie”, zanim cokolwiek wyjdzie.
#[derive(Debug, Clone)]
pub struct UploadAttempt {
    pub plan_id: String,
    pub target: UploadTarget,
    pub journal_id: String,
    pub qsos: Vec<QsoRecord>,
    /// QSO już są w serwisie i mają zostać zastąpione.
    pub again: bool,
    /// Treść do wysłania; jej skrót jest w punkcie kontrolnym.
    pub payload: String,
    /// LoTW: paczkę zrobiono innym znakiem niż znak dziennika (np. `/P`).
    pub other_call: Option<OtherCall>,
}

/// Własny znak paczki LoTW różny od znaku dziennika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherCall {
    pub own: String,
    pub journal: String,
}

impl UploadAttempt {
    #[must_use]
    pub fn ids(&self) -> Vec<i64> {
        self.qsos.iter().filter_map(|qso| qso.id).collect()
    }

    /// Ten sam wynik dla każdego QSO paczki.
    #[must_use]
    pub fn all(&self, outcome: &SendOutcome) -> Vec<(i64, SendOutcome)> {
        self.ids()
            .into_iter()
            .map(|id| (id, outcome.clone()))
            .collect()
    }
}

/// Skutek zakończonej próby.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttemptResult {
    /// QSO, które mają teraz znacznik wysłania.
    pub sent: Vec<i64>,
    pub rejected: usize,
    pub unknown: usize,
    /// Pozycje, które kolejka spróbuje wysłać jeszcze raz.
    pub waiting: usize,
    /// Serwis został wstrzymany, z powodem.
    pub suspended: Option<String>,
    pub reason: Option<String>,
}

/// Stan kolejki jednego serwisu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceQueue {
    pub waiting: usize,
    pub collecting: usize,
    pub sending: usize,
    pub rejected: usize,
    pub unknown: usize,
    /// QSO bez własnego znaku z dziennika, który czeka na odpowiedź operatora
    /// ([`crate::core::open_calls`]).
    pub held: usize,
    /// Najbliższa chwila, w której jest co wysłać.
    pub next_at: Option<u64>,
    /// Serwis wstrzymany, z powodem.
    pub suspended: Option<String>,
    pub last_reason: Option<String>,
}

impl ServiceQueue {
    #[must_use]
    pub const fn total(&self) -> usize {
        self.waiting + self.collecting + self.sending + self.rejected + self.unknown + self.held
    }

    /// Ile spraw czeka na operatora.
    #[must_use]
    pub const fn decisions(&self) -> usize {
        self.rejected + self.unknown + if self.suspended.is_some() { 1 } else { 0 }
    }
}

/// Migawka całej kolejki do okna i paska stanu.
pub type QueueSummary = BTreeMap<&'static str, ServiceQueue>;

/// Pozycja na liście w oknie kolejki.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub qso_id: i64,
    pub callsign: String,
    pub qso_date: String,
    pub time_on: String,
    pub band: String,
    pub mode: String,
    pub attempts: u32,
    pub note: Note,
    /// Czeka na odpowiedź, jakim znakiem zrobiono QSO.
    pub held: bool,
}

/// QSO zmienione w dzienniku po wysłaniu do serwisu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedQso {
    pub qso_id: i64,
    pub callsign: String,
    pub qso_date: String,
    pub time_on: String,
    pub band: String,
    pub mode: String,
}

/// Cały dziennik do wysłania jednym plikiem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WholeLog {
    pub adif: Vec<u8>,
    pub ids: Vec<i64>,
    /// Ile QSO nie weszło do pliku, bo nie wiadomo, jakim znakiem je zrobiono.
    pub held: usize,
    /// Ostatni wpis historii w chwili odczytu: QSO zmienione później nie jest wysłane.
    pub seq: i64,
}

/// Decyzja operatora o pozycjach kolejki.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueAction {
    SendAgain,
    TreatAsSent,
    Remove,
}

/// Pozycja kolejki sprzed `4B`, która znała tylko treść ADIF.
#[derive(Debug, Clone, PartialEq)]
pub struct OldItem {
    pub target: UploadTarget,
    pub state: OldState,
    pub qso: QsoRecord,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OldState {
    Waiting,
    /// Wysyłka była w toku albo się nie udała: nie wiadomo, czy QSO doszło.
    Uncertain,
    Sent,
}

const STATE: &str = "CASE WHEN upload_queue.last_error IS NULL THEN 'waiting' \
     WHEN json_valid(upload_queue.last_error) \
     THEN COALESCE(json_extract(upload_queue.last_error, '$.state'), 'waiting') \
     ELSE 'rejected' END";
const AT: &str = "CASE WHEN upload_queue.last_error IS NULL THEN 0 \
     WHEN json_valid(upload_queue.last_error) \
     THEN json_extract(upload_queue.last_error, '$.at') END";

/// QSO `r`, które nie może wyjść, dopóki operator nie powie, jakim znakiem je zrobiono; `ids` to
/// parametr z tablicą JSON dzienników ([`crate::core::open_calls::OpenCalls::ids_json`]).
fn held(ids: &str) -> String {
    format!("({NO_OWN_CALL} AND r.journal_id IN (SELECT value FROM json_each({ids})))")
}

/// Pole notatki pozycji; tekst, który nie jest JSON, nie ma pól.
fn note_field(name: &str) -> String {
    format!(
        "CASE WHEN json_valid(upload_queue.last_error) \
         THEN json_extract(upload_queue.last_error, '$.{name}') END"
    )
}

fn unix(now: u64) -> i64 {
    i64::try_from(now).unwrap_or(i64::MAX)
}

impl LogDatabase {
    /// Dopisuje QSO do kolejki serwisu. Działa w transakcji wywołującego, więc zapis QSO i
    /// dopisanie do kolejki są jedną zmianą. QSO z zakazem wysyłki nie jest dopisywane. Zwraca,
    /// czy pozycja jest nowa albo odnowiona.
    pub fn enqueue_upload(
        &self,
        qso_id: i64,
        target: UploadTarget,
        how: Enqueue,
    ) -> rusqlite::Result<bool> {
        let note = match how {
            Enqueue::Now => None,
            Enqueue::CollectUntil(at) => Some(Note {
                state: ItemState::Collecting,
                at: Some(at),
                ..Note::default()
            }),
            Enqueue::Again => Some(Note {
                at: Some(0),
                again: true,
                ..Note::default()
            }),
        };
        let on_conflict = if how == Enqueue::Again {
            // Pozycja w trakcie wysyłania zostaje: jej wynik jeszcze nie jest znany.
            format!(
                "DO UPDATE SET last_error = excluded.last_error, retry_count = 0 \
                 WHERE COALESCE({}, '') <> 'sending'",
                note_field("state")
            )
        } else {
            "DO NOTHING".to_string()
        };
        let changed = self
            .conn
            .prepare_cached(&format!(
                "INSERT INTO upload_queue (qso_id, service, adif_data, last_error) \
                 SELECT id, ?2, '', ?3 FROM qso_records WHERE id = ?1 AND {} <> '{}' \
                 ON CONFLICT(qso_id, service) {on_conflict}",
                sent_field(target).status_sql(),
                ban_status(target)
            ))?
            .execute(params![
                qso_id,
                target.as_str(),
                note.as_ref().map(Note::write)
            ])?;
        Ok(changed > 0)
    }

    /// Pozycje kolejki QSO, które zaraz zostanie usunięte. Wynik trwającej próby już do nich nie
    /// trafi, więc po cofnięciu usunięcia zdecyduje operator.
    pub(crate) fn queued_uploads(&self, qso_id: i64) -> rusqlite::Result<Vec<QueuedUpload>> {
        self.conn
            .prepare_cached("SELECT service, last_error FROM upload_queue WHERE qso_id = ?1")?
            .query_map([qso_id], |row| {
                let note: Option<String> = row.get(1)?;
                let sending = note
                    .as_deref()
                    .and_then(|text| serde_json::from_str::<Note>(text).ok())
                    .is_some_and(|note| note.state == ItemState::Sending);
                let note = if sending {
                    let unknown = Note {
                        state: ItemState::Unknown,
                        why: Some(REASON_INTERRUPTED.to_string()),
                        ..Note::default()
                    };
                    Some(unknown.write())
                } else {
                    note
                };
                Ok((qso_id, row.get(0)?, note))
            })?
            .collect()
    }

    /// Odtwarza pozycje kolejki QSO `ids`, które wróciły do dziennika, z opisu ich usunięcia w
    /// historii.
    pub(crate) fn requeue_deleted(
        &self,
        deleted: Deleted,
        ids: &HashSet<i64>,
    ) -> rusqlite::Result<()> {
        let (sql, key) = match deleted {
            Deleted::Qso(id) => (
                "SELECT json_extract(before_json, '$.upload_queue') FROM qso_history \
                 WHERE qso_id = ?1 AND op = 'D' ORDER BY seq DESC LIMIT 1",
                id,
            ),
            Deleted::Large(action) => (
                "SELECT json_extract(after_json, '$.upload_queue') FROM qso_history \
                 WHERE action_id = ?1 AND op = 'B' ORDER BY seq DESC LIMIT 1",
                action,
            ),
        };
        let queued: Option<Option<String>> = self
            .conn
            .prepare_cached(sql)?
            .query_row([key], |row| row.get(0))
            .optional()?;
        let queued: Vec<QueuedUpload> = queued
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut insert = self.conn.prepare_cached(
            "INSERT INTO upload_queue (qso_id, service, adif_data, last_error) \
             VALUES (?1, ?2, '', ?3) ON CONFLICT(qso_id, service) DO NOTHING",
        )?;
        for (id, service, note) in queued.iter().filter(|(id, ..)| ids.contains(id)) {
            insert.execute(params![id, service, note])?;
        }
        Ok(())
    }

    /// Dopisuje QSO, o których nie wiadomo, czy serwis je dostał: czekają na decyzję operatora.
    /// Wysłane, z zakazem i te, które już są w kolejce, zostają bez zmian. Zwraca liczbę nowych.
    pub fn enqueue_uncertain(&self, ids: &[i64], target: UploadTarget) -> rusqlite::Result<usize> {
        let status = sent_field(target).status_sql();
        let note = Note {
            state: ItemState::Unknown,
            why: Some(REASON_INTERRUPTED.to_string()),
            ..Note::default()
        }
        .write();
        let mut insert = self.conn.prepare_cached(&format!(
            "INSERT INTO upload_queue (qso_id, service, adif_data, last_error) \
             SELECT id, ?2, '', ?3 FROM qso_records \
             WHERE id = ?1 AND {status} NOT IN ('Y', 'M', '{}') \
             ON CONFLICT(qso_id, service) DO NOTHING",
            ban_status(target)
        ))?;
        let mut added = 0;
        for id in ids {
            added += insert.execute(params![id, target.as_str(), note])?;
        }
        Ok(added)
    }

    /// Kiedy wychodzi zbierana właśnie paczka; `None`, gdy żadna się nie zbiera.
    pub fn upload_collect_until(&self, target: UploadTarget) -> rusqlite::Result<Option<u64>> {
        let at: Option<i64> = self
            .conn
            .prepare_cached(&format!(
                "SELECT MIN({AT}) FROM upload_queue \
                 WHERE service = ?1 AND {STATE} = 'collecting'"
            ))?
            .query_row([target.as_str()], |row| row.get(0))?;
        Ok(at.and_then(|at| u64::try_from(at).ok()))
    }

    /// Dopisuje do kolejki wszystkie niewysłane QSO dziennika. Zwraca liczbę nowych pozycji.
    pub fn enqueue_unsent(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
    ) -> rusqlite::Result<usize> {
        let tx = self.write_tx()?;
        let mut added = 0;
        for record in self.select_upload_candidates_for_journal(journal_id, target)? {
            added += usize::from(self.enqueue_upload(record.id, target, Enqueue::Now)?);
        }
        // Zebrane i odłożone pozycje tego dziennika wychodzą razem z nimi.
        let earlier = note_field("earlier");
        tx.execute(
            &format!(
                "UPDATE upload_queue SET last_error = CASE WHEN {earlier} IS NOT NULL \
                 THEN json_object('at', 0, 'earlier', {earlier}) END WHERE service = ?1 \
                 AND {STATE} IN ('collecting', 'retry') \
                 AND COALESCE({}, 0) = 0 AND COALESCE({}, '') <> 'service' \
                 AND qso_id IN (SELECT id FROM qso_records WHERE journal_id = ?2)",
                note_field("again"),
                note_field("gate")
            ),
            params![target.as_str(), journal_id.as_str()],
        )?;
        tx.commit()?;
        Ok(added)
    }

    /// Bierze z kolejki następną paczkę i zapisuje ją jako „w locie”, wszystko w jednej
    /// transakcji. `None`, gdy nic nie czeka albo serwis jest wstrzymany. QSO, które w
    /// międzyczasie zostało oznaczone jako wysłane albo „nie wysyłać”, znika z kolejki bez
    /// wysyłania.
    pub fn take_upload_attempt(
        &self,
        target: UploadTarget,
        most: usize,
        now: u64,
        payload: &dyn Fn(&[QsoRecord]) -> String,
    ) -> Result<Option<UploadAttempt>, CheckpointError> {
        let tx = self.write_tx()?;
        self.reject_unnamed_journals(target)?;
        let open = self.open_calls().ids_json();
        if self.upload_suspended(target)? || self.upload_gate(target)?.is_some_and(|at| at > now) {
            return Ok(None);
        }
        loop {
            let first = tx
                .prepare_cached(&format!(
                    "SELECT upload_queue.last_error, r.journal_id, r.station_callsign \
                     FROM upload_queue NOT INDEXED \
                     JOIN qso_records r ON r.id = upload_queue.qso_id \
                     WHERE upload_queue.service = ?1 AND {AT} <= ?2 \
                     AND r.journal_id IS NOT NULL AND NOT {} \
                     ORDER BY upload_queue.id LIMIT 1",
                    held("?3")
                ))?
                .query_row(params![target.as_str(), unix(now), open], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .optional()?;
            let Some((first, journal, own)) = first else {
                tx.commit()?;
                return Ok(None);
            };
            let first = Note::read(first.as_deref());
            let limit = first.batch.unwrap_or(most).clamp(1, most.max(1));
            // W dzienniku, który czeka na odpowiedź, wychodzą tylko QSO z własnym znakiem, a
            // stacja pracuje teraz znakiem z ustawień.
            let current = self.open_calls().current_call(&journal);
            let journal_call = match current.filter(|call| !call.is_empty()) {
                Some(call) => Some(call),
                None => self.journal_own_call(&journal)?,
            };
            // TQSL podpisuje plik jednym certyfikatem, więc paczka LoTW ma jeden własny znak.
            let own = (target == UploadTarget::Lotw).then(|| {
                let own = own.unwrap_or_default().trim().to_ascii_uppercase();
                let journal_call = journal_call.clone().unwrap_or_default();
                if own.is_empty() { journal_call } else { own }
            });
            let ids: Vec<i64> = tx
                .prepare_cached(&format!(
                    "SELECT upload_queue.qso_id \
                     FROM upload_queue NOT INDEXED \
                     JOIN qso_records r ON r.id = upload_queue.qso_id \
                     WHERE upload_queue.service = ?1 AND ({AT} <= ?2 OR {STATE} = 'collecting') \
                     AND r.journal_id = ?3 AND {} IS ?4 \
                     AND COALESCE({}, 0) = ?5 AND (?7 IS NULL OR COALESCE( \
                     NULLIF(UPPER(TRIM(r.station_callsign)), ''), ?8, '') = ?7) \
                     AND NOT {} ORDER BY upload_queue.id LIMIT ?6",
                    note_field("batch"),
                    note_field("again"),
                    held("?9"),
                ))?
                .query_map(
                    params![
                        target.as_str(),
                        unix(now),
                        journal,
                        first.batch.map(|n| n as i64),
                        first.again,
                        limit as i64,
                        own,
                        journal_call,
                        open
                    ],
                    |row| row.get(0),
                )?
                .collect::<Result<_, _>>()?;
            let journal_id = JournalId::new(&journal).map_err(|_| {
                CheckpointError::Database(format!("nieprawidłowy journal_id: {journal}"))
            })?;
            // Znacznik HamQTH, HRDLog i Cloudlog jest w polach dodatkowych.
            let mut qsos = self.qsos_with_extras_by_ids(&journal, &ids)?;
            let settled = |qso: &QsoRecord| {
                must_not_send(qso, target)
                    || (!first.again && upload_status(qso, target) == Some("Y"))
            };
            for qso in qsos.iter().filter(|qso| settled(qso)) {
                self.drop_queue_item(qso.id.unwrap_or_default(), target)?;
            }
            qsos.retain(|qso| !settled(qso));
            if qsos.is_empty() {
                continue;
            }
            let other_call = match (own, &journal_call) {
                (Some(own), Some(call)) if own != *call => Some(OtherCall {
                    own,
                    journal: call.clone(),
                }),
                _ => None,
            };
            if target == UploadTarget::Lotw {
                // TQSL bierze znak z lokalizacji stacji, a pole niezgodne z nią zatrzymałoby całą
                // paczkę. Bez `STATION_CALLSIGN` za znak stacji uznaje `OPERATOR` (pomoc TQSL
                // 2.8.7), więc wtedy znika także on.
                let same = |qso: &QsoRecord| {
                    let own = qso.station_callsign.as_deref().unwrap_or_default().trim();
                    own.is_empty()
                        || journal_call
                            .as_ref()
                            .is_some_and(|call| own.eq_ignore_ascii_case(call))
                };
                for qso in qsos.iter_mut().filter(|qso| same(qso)) {
                    qso.station_callsign = None;
                    qso.operator = None;
                }
            } else {
                for qso in &mut qsos {
                    fill_own_call(qso, journal_call.as_deref());
                }
            }
            let payload = payload(&qsos);
            let attempt = UploadAttempt {
                plan_id: format!("q-{}", uuid::Uuid::new_v4().simple()),
                target,
                journal_id: journal,
                qsos,
                again: first.again,
                payload,
                other_call,
            };
            self.open_attempt(&attempt, journal_id, now)?;
            tx.commit()?;
            return Ok(Some(attempt));
        }
    }

    /// QSO z dziennika, którego identyfikatora kolejka nie przyjmie, nie mogą zatrzymać reszty:
    /// trafiają do odrzuconych z powodem.
    fn reject_unnamed_journals(&self, target: UploadTarget) -> rusqlite::Result<()> {
        let wrong: Vec<String> = self
            .conn
            .prepare_cached(&format!(
                "SELECT DISTINCT r.journal_id FROM upload_queue \
                 JOIN qso_records r ON r.id = upload_queue.qso_id \
                 WHERE upload_queue.service = ?1 AND r.journal_id IS NOT NULL \
                 AND {STATE} IN ('waiting', 'collecting', 'retry')"
            ))?
            .query_map([target.as_str()], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?
            .into_iter()
            .filter(|journal| JournalId::new(journal).is_err())
            .collect();
        let note = Note {
            state: ItemState::Rejected,
            why: Some(REASON_JOURNAL.to_string()),
            ..Note::default()
        }
        .write();
        for journal in wrong {
            self.conn.execute(
                &format!(
                    "UPDATE upload_queue SET last_error = ?3 WHERE service = ?1 \
                     AND {STATE} IN ('waiting', 'collecting', 'retry') \
                     AND qso_id IN (SELECT id FROM qso_records WHERE journal_id = ?2)"
                ),
                params![target.as_str(), journal, note],
            )?;
        }
        Ok(())
    }

    fn open_attempt(
        &self,
        attempt: &UploadAttempt,
        journal_id: JournalId,
        now: u64,
    ) -> Result<(), CheckpointError> {
        let ids = attempt.ids();
        let plan = UploadPlan::restore(
            StoredPlanIdentity {
                target: attempt.target,
                journal_id,
                policy: SelectionPolicy::PendingOnly,
                plan_id: attempt.plan_id.clone(),
                attempt_id: attempt.plan_id.clone(),
                created_at: now,
            },
            ids.clone(),
            ids.len(),
        )
        .map_err(|error| CheckpointError::Database(error.to_string()))?;
        self.open_or_create_upload_checkpoint(&plan)?;
        let digest =
            crate::core::upload_checkpoint::compute_payload_digest(attempt.payload.as_bytes());
        self.prepare_upload_batch(&attempt.plan_id, 0, &digest, now)?;
        self.start_upload_batch(&attempt.plan_id, 0, now)?;
        let note = Note {
            state: ItemState::Sending,
            plan: Some(attempt.plan_id.clone()),
            again: attempt.again,
            ..Note::default()
        }
        .write();
        // Wiedza z poprzedniej próby zostaje do końca tej.
        let mut mark = self.conn.prepare_cached(&format!(
            "UPDATE upload_queue SET last_error = CASE WHEN {0} IS NULL THEN ?3 \
             ELSE json_set(?3, '$.earlier', {0}) END, retry_count = retry_count + 1 \
             WHERE qso_id = ?1 AND service = ?2",
            note_field("earlier")
        ))?;
        for id in ids {
            mark.execute(params![id, attempt.target.as_str(), note])?;
        }
        Ok(())
    }

    /// Zapisuje wynik próby: stan paczki, znacznik wysłania przy QSO i pozycje kolejki — razem.
    /// QSO bez wyniku w `outcomes` ma wynik nieznany. QSO poprawione po rozpoczęciu próby dostaje
    /// „zmienione po wysłaniu”, a odrzucone wraca do kolejki, bo odrzucona była stara treść.
    pub fn finish_upload_attempt(
        &self,
        plan_id: &str,
        outcomes: &[(i64, SendOutcome)],
        now: u64,
    ) -> Result<AttemptResult, CheckpointError> {
        self.close_attempt(plan_id, outcomes, now, None)
    }

    fn close_attempt(
        &self,
        plan_id: &str,
        outcomes: &[(i64, SendOutcome)],
        now: u64,
        error_class: Option<ErrorClass>,
    ) -> Result<AttemptResult, CheckpointError> {
        let tx = self.write_tx()?;
        let plan = self
            .load_upload_plan(plan_id)?
            .ok_or_else(|| CheckpointError::MissingPlan {
                plan_id: plan_id.to_string(),
            })?;
        let target = plan.target;
        let members = self.load_batch_members(plan_id, 0)?;
        let given: HashMap<i64, &SendOutcome> = outcomes
            .iter()
            .map(|(id, outcome)| (*id, outcome))
            .collect();
        let silent = SendOutcome::Unknown(REASON_INTERRUPTED.to_string());
        let outcome_of = |id: &i64| given.get(id).copied().unwrap_or(&silent);

        // QSO usunięte w trakcie wysyłania nie ma już czego oznaczyć.
        let present: HashMap<i64, QsoRecord> = self
            .qsos_anywhere_by_ids(&members)?
            .into_iter()
            .filter_map(|qso| Some((qso.id?, qso)))
            .collect();
        let there: Vec<i64> = members
            .iter()
            .copied()
            .filter(|id| outcome_of(id).is_there())
            .collect();
        let sent: Vec<i64> = there
            .iter()
            .copied()
            .filter(|id| present.contains_key(id))
            .collect();
        let snapshot = snapshot_of(&members, outcome_of, error_class);
        self.record_upload_batch_outcome(plan_id, 0, snapshot, now)?;
        if there.len() == members.len() && sent.len() == members.len() {
            self.commit_batch_acceptance_with_dates(plan_id, 0, now)?;
        }
        // Zmiana sprzed tej próby; zapis znacznika poniżej ją kasuje.
        let was_changed: std::collections::HashSet<i64> = present
            .iter()
            .filter(|(_, qso)| changed_after_upload(qso, target))
            .map(|(id, _)| *id)
            .collect();
        self.write_upload_status(target, &sent, "Y", Some(now))?;

        let mut result = AttemptResult {
            sent,
            ..AttemptResult::default()
        };
        for id in &members {
            let outcome = outcome_of(id);
            let item = self.queue_item(*id, target)?;
            // Bez swojej pozycji (QSO usunięte i przywrócone) nie wiadomo, czy treść jest ta sama.
            let edited = item
                .as_ref()
                .is_none_or(|(_, note)| note.edited || note.plan.as_deref() != Some(plan_id));
            let earlier = item.as_ref().and_then(|(_, note)| note.earlier);
            // „Już jest” nie mówi, którą treść serwis ma, więc liczy się też poprzednia próba, a
            // przy ponownym wysłaniu to, że QSO zmieniono po wysłaniu.
            let resent = item.as_ref().is_some_and(|(_, note)| note.again);
            let outdated = edited
                || (*outcome == SendOutcome::AlreadyThere
                    && (earlier == Some(Earlier::Changed) || (resent && was_changed.contains(id))));
            if outcome.is_there() && outdated && present.contains_key(id) {
                self.mark_changed(*id, target)?;
            }
            let Some((attempts, note)) = item else {
                continue;
            };
            // QSO poszło w tym czasie inną drogą, np. plikiem z całym dziennikiem.
            let sent_elsewhere = !note.again
                && !outcome.is_there()
                && present
                    .get(id)
                    .is_some_and(|qso| upload_status(qso, target) == Some("Y"));
            if sent_elsewhere {
                self.drop_queue_item(*id, target)?;
                continue;
            }
            let why = Some(outcome.reason())
                .filter(|why| !why.is_empty())
                .map(str::to_string);
            let mut next = Note {
                why: why.clone(),
                again: note.again,
                earlier: match outcome {
                    SendOutcome::Unknown(_) | SendOutcome::Mixed(_) if edited => {
                        Some(Earlier::Changed)
                    }
                    SendOutcome::Unknown(_) | SendOutcome::Mixed(_) => {
                        earlier.or(Some(Earlier::Same))
                    }
                    _ => earlier,
                },
                gate: match outcome {
                    SendOutcome::NotSent(_) => Some(Gate::Offline),
                    SendOutcome::TooEarly { .. } => Some(Gate::Service),
                    _ => None,
                },
                ..Note::default()
            };
            match decide(target, outcome, attempts, members.len(), now) {
                Decision::Done => {
                    self.drop_queue_item(*id, target)?;
                    continue;
                }
                Decision::Retry { at, batch } => {
                    result.waiting += 1;
                    next.state = ItemState::Retry;
                    next.at = Some(at);
                    next.batch = batch.or(note.batch);
                }
                Decision::Hold => {
                    result.waiting += 1;
                    result.suspended = why.clone().or_else(|| Some(String::new()));
                    next.at = Some(0);
                }
                Decision::Rejected if edited => {
                    result.waiting += 1;
                    self.requeue(*id, target, &next)?;
                    continue;
                }
                Decision::Rejected => {
                    result.rejected += 1;
                    next.state = ItemState::Rejected;
                }
                Decision::Unknown => {
                    result.unknown += 1;
                    next.state = ItemState::Unknown;
                }
            }
            result.reason = result.reason.or(why);
            self.conn
                .prepare_cached(
                    "UPDATE upload_queue SET last_error = ?3 WHERE qso_id = ?1 AND service = ?2",
                )?
                .execute(params![id, target.as_str(), next.write()])?;
        }

        // Dalszy los każdego QSO jest w kolejce, więc sam plan jest skończony.
        let class = if result.suspended.is_some() {
            ErrorClass::Suspended
        } else {
            ErrorClass::None
        };
        tx.execute(
            "UPDATE upload_plans SET state = ?2, error_class = ?3, updated_at = ?4 \
             WHERE plan_id = ?1",
            params![
                plan_id,
                PlanState::Completed.as_str(),
                class.as_str(),
                unix(now)
            ],
        )?;
        self.prune_attempts()?;
        tx.commit()?;
        Ok(result)
    }

    /// Po starcie: próby przerwane w locie mają wynik nieznany. Bez sieci.
    pub fn recover_upload_queue(&self, now: u64) -> Result<Vec<AttemptResult>, CheckpointError> {
        let tx = self.write_tx()?;
        let open: Vec<String> = tx
            .prepare(
                "SELECT plan_id FROM upload_batches WHERE plan_id GLOB 'q-*' AND state = ?1 \
                 ORDER BY started_at, plan_id",
            )?
            .query_map([BatchState::InFlight.as_str()], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut results = Vec::new();
        for plan_id in open {
            let members = self.load_batch_members(&plan_id, 0)?;
            let outcomes: Vec<(i64, SendOutcome)> = members
                .into_iter()
                .map(|id| (id, SendOutcome::Unknown(REASON_INTERRUPTED.to_string())))
                .collect();
            results.push(self.close_attempt(
                &plan_id,
                &outcomes,
                now,
                Some(ErrorClass::InterruptedInFlight),
            )?);
        }
        tx.commit()?;
        Ok(results)
    }

    /// Po przywróceniu kopii bazy pozycja mogła zostać wysłana po zrobieniu kopii. Serwis, który
    /// nie rozpoznaje duplikatów, dostaje ją dopiero po decyzji operatora.
    pub fn distrust_restored_queue(&self) -> rusqlite::Result<usize> {
        let earlier = note_field("earlier");
        let note = Note {
            state: ItemState::Unknown,
            why: Some(REASON_RESTORED.to_string()),
            ..Note::default()
        }
        .write();
        let mut changed = 0;
        for target in UploadTarget::ALL {
            if !detects_duplicates(target) {
                changed += self.conn.execute(
                    &format!(
                        "UPDATE upload_queue SET last_error = CASE WHEN {earlier} IS NULL THEN ?2 \
                         ELSE json_set(?2, '$.earlier', {earlier}) END WHERE service = ?1"
                    ),
                    params![target.as_str(), note],
                )?;
            }
        }
        Ok(changed)
    }

    /// Przenosi starą kolejkę: QSO jest rozpoznawane po znaku, dacie, godzinie, paśmie i emisji.
    /// Zwraca pozycje, których nie ma w żadnym dzienniku albo pasują do kilku QSO.
    pub fn import_old_queue(&self, items: Vec<OldItem>) -> rusqlite::Result<Vec<OldItem>> {
        let tx = self.write_tx()?;
        let mut unknown = Vec::new();
        for item in items {
            let Some(id) = self.find_exported(&item.qso)? else {
                unknown.push(item);
                continue;
            };
            match item.state {
                OldState::Waiting => {
                    self.enqueue_upload(id, item.target, Enqueue::Now)?;
                }
                OldState::Sent => self.write_upload_status(item.target, &[id], "Y", None)?,
                OldState::Uncertain => {
                    self.enqueue_upload(id, item.target, Enqueue::Now)?;
                    let note = Note {
                        state: ItemState::Unknown,
                        why: Some(REASON_OLD_QUEUE.to_string()),
                        ..Note::default()
                    };
                    tx.execute(
                        "UPDATE upload_queue SET last_error = ?3 \
                         WHERE qso_id = ?1 AND service = ?2",
                        params![id, item.target.as_str(), note.write()],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(unknown)
    }

    fn find_exported(&self, qso: &QsoRecord) -> rusqlite::Result<Option<i64>> {
        let digits = |text: &str| {
            text.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
        };
        let key = |date: &str, time: &str, band: &str, mode: &str, submode: Option<&str>| {
            let time: String = digits(time).chars().take(4).collect();
            let mode = crate::core::qso::normalize_mode_and_submode(mode, submode);
            (digits(date), time, band.trim().to_ascii_lowercase(), mode)
        };
        let wanted = key(
            &qso.qso_date,
            &qso.time_on,
            &qso.band,
            &qso.mode,
            qso.submode.as_deref(),
        );
        let mut found: Vec<(i64, String)> = Vec::new();
        let mut rows = self.conn.prepare_cached(
            "SELECT id, qso_date, time_on, band, mode, submode FROM qso_records \
             WHERE callsign = ?1",
        )?;
        let mut rows = rows.query([qso.callsign.trim().to_ascii_uppercase()])?;
        while let Some(row) = rows.next()? {
            let time: String = row.get(2)?;
            let here = key(
                &row.get::<_, String>(1)?,
                &time,
                &row.get::<_, String>(3)?,
                &row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?.as_deref(),
            );
            if here == wanted {
                found.push((row.get(0)?, digits(&time)));
            }
        }
        // Kilka QSO w tej samej minucie: rozstrzygają sekundy.
        if found.len() > 1 {
            let seconds = digits(&qso.time_on);
            found.retain(|(_, time)| *time == seconds);
        }
        Ok(match found.as_slice() {
            [(id, _)] => Some(*id),
            _ => None,
        })
    }

    /// Zostawia [`KEPT_ATTEMPTS`] zakończonych prób; próba, która wstrzymała serwis, zostaje.
    fn prune_attempts(&self) -> rusqlite::Result<()> {
        let old: Vec<String> = self
            .conn
            .prepare_cached(
                "SELECT plan_id FROM upload_plans WHERE plan_id GLOB 'q-*' AND state = ?1 \
                 AND error_class <> ?2 ORDER BY updated_at DESC, rowid DESC LIMIT 20 OFFSET ?3",
            )?
            .query_map(
                params![
                    PlanState::Completed.as_str(),
                    ErrorClass::Suspended.as_str(),
                    KEPT_ATTEMPTS as i64
                ],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        for plan_id in old {
            for table in ["upload_batch_members", "upload_batches", "upload_plans"] {
                self.conn
                    .prepare_cached(&format!("DELETE FROM {table} WHERE plan_id = ?1"))?
                    .execute([&plan_id])?;
            }
        }
        Ok(())
    }

    /// Czy serwis jest wstrzymany (odmowa 401, 403, blokada) i czeka na operatora.
    pub fn upload_suspended(&self, target: UploadTarget) -> rusqlite::Result<bool> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM upload_plans \
                 WHERE plan_id GLOB 'q-*' AND service = ?1 AND error_class = ?2)",
            )?
            .query_row(
                params![target.as_str(), ErrorClass::Suspended.as_str()],
                |row| row.get(0),
            )
    }

    /// Do kiedy cały serwis ma czekać. Korzysta z indeksu `(service, retry_count)`.
    fn upload_gate(&self, target: UploadTarget) -> rusqlite::Result<Option<u64>> {
        let at: Option<i64> = self
            .conn
            .prepare_cached(&format!(
                "SELECT MAX({AT}) FROM upload_queue WHERE service = ?1 AND retry_count > 0 \
                 AND {} IS NOT NULL",
                note_field("gate")
            ))?
            .query_row([target.as_str()], |row| row.get(0))?;
        Ok(at.and_then(|at| u64::try_from(at).ok()))
    }

    /// Wznawia wstrzymany serwis: po zmianie danych logowania albo na polecenie operatora.
    pub fn resume_upload_service(&self, target: UploadTarget) -> rusqlite::Result<bool> {
        let resumed = self.conn.execute(
            "UPDATE upload_plans SET error_class = ?3 \
             WHERE plan_id GLOB 'q-*' AND service = ?1 AND error_class = ?2",
            params![
                target.as_str(),
                ErrorClass::Suspended.as_str(),
                ErrorClass::Protocol.as_str()
            ],
        )?;
        Ok(resumed > 0)
    }

    fn queue_item(
        &self,
        qso_id: i64,
        target: UploadTarget,
    ) -> rusqlite::Result<Option<(u32, Note)>> {
        self.conn
            .prepare_cached(
                "SELECT retry_count, last_error FROM upload_queue \
                 WHERE qso_id = ?1 AND service = ?2",
            )?
            .query_row(params![qso_id, target.as_str()], |row| {
                Ok((
                    row.get(0)?,
                    Note::read(row.get::<_, Option<String>>(1)?.as_deref()),
                ))
            })
            .optional()
    }

    fn drop_queue_item(&self, qso_id: i64, target: UploadTarget) -> rusqlite::Result<()> {
        self.conn
            .prepare_cached("DELETE FROM upload_queue WHERE qso_id = ?1 AND service = ?2")?
            .execute(params![qso_id, target.as_str()])
            .map(|_| ())
    }

    /// Przywraca pozycję do wysłania przy najbliższej okazji, z pierwszą próbą od nowa.
    fn requeue(&self, qso_id: i64, target: UploadTarget, note: &Note) -> rusqlite::Result<()> {
        let note = note.ready_again();
        let plain = Note {
            at: Some(0),
            ..Note::default()
        };
        self.conn
            .prepare_cached(
                "UPDATE upload_queue SET last_error = ?3, retry_count = 0 \
                 WHERE qso_id = ?1 AND service = ?2",
            )?
            .execute(params![
                qso_id,
                target.as_str(),
                (note != plain).then(|| note.write())
            ])
            .map(|_| ())
    }

    /// Zdejmuje pozycje QSO, które mają już swój znacznik; próba w drodze zapisze własny wynik.
    fn drop_settled_items(&self, target: UploadTarget, ids: &[i64]) -> rusqlite::Result<()> {
        let mut delete = self.conn.prepare_cached(&format!(
            "DELETE FROM upload_queue WHERE qso_id = ?1 AND service = ?2 \
             AND {STATE} <> 'sending'"
        ))?;
        for id in ids {
            delete.execute(params![id, target.as_str()])?;
        }
        Ok(())
    }

    /// Stan kolejki każdego serwisu; serwis bez pozycji i bez wstrzymania nie występuje.
    pub fn upload_queue_summary(&self) -> rusqlite::Result<QueueSummary> {
        let mut summary = QueueSummary::new();
        let mut groups = self.conn.prepare_cached(&format!(
            "SELECT service, CASE WHEN {STATE} IN ('waiting', 'collecting', 'retry') \
                 AND EXISTS (SELECT 1 FROM qso_records r WHERE r.id = upload_queue.qso_id \
                 AND {}) THEN 'held' ELSE {STATE} END, COUNT(*), MIN({AT}), \
             MAX(CASE WHEN json_valid(last_error) THEN json_extract(last_error, '$.why') \
                 ELSE last_error END) \
             FROM upload_queue GROUP BY 1, 2",
            held("?1")
        ))?;
        let rows = groups.query_map([self.open_calls().ids_json()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (service, state, count, at, why) = row?;
            let Some(target) = UploadTarget::from_id(&service) else {
                continue;
            };
            let queue = summary.entry(target.as_str()).or_default();
            let count = usize::try_from(count).unwrap_or(0);
            match state.as_str() {
                "collecting" => queue.collecting += count,
                "sending" => queue.sending += count,
                "rejected" => queue.rejected += count,
                "unknown" => queue.unknown += count,
                "held" => {
                    queue.held += count;
                    continue;
                }
                _ => queue.waiting += count,
            }
            if let Some(at) = at.and_then(|at| u64::try_from(at).ok()) {
                queue.next_at = Some(queue.next_at.map_or(at, |next| next.min(at)));
            }
            queue.last_reason = why.or(queue.last_reason.take());
        }
        for target in UploadTarget::ALL {
            if let (Some(gate), Some(queue)) =
                (self.upload_gate(target)?, summary.get_mut(target.as_str()))
            {
                queue.next_at = queue.next_at.map(|at| at.max(gate));
            }
            if self.upload_suspended(target)? {
                let queue = summary.entry(target.as_str()).or_default();
                queue.suspended = Some(queue.last_reason.clone().unwrap_or_default());
            }
        }
        Ok(summary)
    }

    /// Pozycje serwisu: najpierw te, które czekają na decyzję.
    pub fn upload_queue_items(
        &self,
        target: UploadTarget,
        limit: usize,
    ) -> rusqlite::Result<Vec<QueueItem>> {
        self.conn
            .prepare_cached(&format!(
                "SELECT upload_queue.qso_id, r.callsign, r.qso_date, r.time_on, r.band, r.mode, \
                        upload_queue.retry_count, upload_queue.last_error, \
                        {STATE} IN ('waiting', 'collecting', 'retry') AND {} \
                 FROM upload_queue JOIN qso_records r ON r.id = upload_queue.qso_id \
                 WHERE upload_queue.service = ?1 \
                 ORDER BY {STATE} IN ('rejected', 'unknown') DESC, upload_queue.id LIMIT ?2",
                held("?3")
            ))?
            .query_map(
                params![target.as_str(), limit as i64, self.open_calls().ids_json()],
                |row| {
                    Ok(QueueItem {
                        qso_id: row.get(0)?,
                        callsign: row.get(1)?,
                        qso_date: row.get(2)?,
                        time_on: row.get(3)?,
                        band: row.get(4)?,
                        mode: row.get(5)?,
                        attempts: row.get(6)?,
                        note: Note::read(row.get::<_, Option<String>>(7)?.as_deref()),
                        held: row.get::<_, Option<bool>>(8)?.unwrap_or_default(),
                    })
                },
            )?
            .collect()
    }

    /// Wykonuje decyzję operatora na jednej pozycji (`Some`) albo na wszystkich pozycjach
    /// serwisu, które czekają na decyzję. Pozycja w trakcie wysyłania zostaje. Zwraca `id` QSO.
    pub fn decide_queue_items(
        &self,
        target: UploadTarget,
        qso_id: Option<i64>,
        action: QueueAction,
    ) -> rusqlite::Result<Vec<i64>> {
        let tx = self.write_tx()?;
        let ids: Vec<i64> = tx
            .prepare_cached(&format!(
                "SELECT qso_id FROM upload_queue WHERE service = ?1 AND {STATE} <> 'sending' \
                 AND CASE WHEN ?2 IS NULL THEN {STATE} IN ('rejected', 'unknown') \
                     ELSE qso_id = ?2 END"
            ))?
            .query_map(params![target.as_str(), qso_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        if action == QueueAction::TreatAsSent {
            self.write_upload_status(target, &ids, "Y", None)?;
        }
        for id in &ids {
            let Some((_, note)) = self.queue_item(*id, target)? else {
                continue;
            };
            match action {
                QueueAction::SendAgain => self.requeue(*id, target, &note)?,
                QueueAction::TreatAsSent => {
                    if note.earlier == Some(Earlier::Changed) {
                        self.mark_changed(*id, target)?;
                    }
                    self.drop_queue_item(*id, target)?;
                }
                QueueAction::Remove => self.drop_queue_item(*id, target)?,
            }
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Test: każda odłożona próba może wyjść od razu.
    #[cfg(test)]
    pub(crate) fn skip_queue_delays(&self) -> rusqlite::Result<usize> {
        self.conn.execute(
            &format!(
                "UPDATE upload_queue SET last_error = json_set(last_error, '$.at', 0) \
                 WHERE {STATE} IN ('retry', 'collecting')"
            ),
            [],
        )
    }

    /// Dziennik jako plik ADIF, bez QSO oznaczonych „nie wysyłać” i bez tych, o których znak
    /// program pyta operatora.
    pub fn whole_log(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
    ) -> rusqlite::Result<WholeLog> {
        use crate::core::adif::AdifEngine;
        let mut log = WholeLog {
            seq: self.history_seq()?,
            ..WholeLog::default()
        };
        // Zapis do pamięci się nie psuje.
        let _ = AdifEngine::write_adif_header(
            &mut log.adif,
            &crate::core::adif::ExportHeader::default(),
        );
        let field = sent_field(target).status_extra;
        let private: std::collections::HashSet<i64> = self
            .conn
            .prepare("SELECT qso_id FROM qso_extra WHERE field = ?1 AND value = ?2")?
            .query_map([field, ban_status(target)], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let open = self.open_calls().contains(journal_id.as_str());
        let call = self.known_own_call(journal_id.as_str())?;
        self.for_each_qso_for_journal(journal_id.as_str(), false, |mut qso| {
            fill_own_call(&mut qso, call.as_deref());
            if let Some(id) = qso.id
                && !private.contains(&id)
                && !must_not_send(&qso, target)
            {
                if open && lacks_own_call(&qso) {
                    log.held += 1;
                    return std::ops::ControlFlow::Continue(());
                }
                let _ = AdifEngine::write_adif_record(&mut log.adif, &qso);
                log.ids.push(id);
            }
            std::ops::ControlFlow::Continue(())
        })?;
        Ok(log)
    }

    /// Plik z całym dziennikiem poszedł, ale nie wiadomo, które QSO serwis z niego wziął. Ich
    /// pozycje, które jeszcze czekają, przechodzą do decyzji operatora. Zwraca ich liczbę.
    pub fn hold_whole_log(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
        ids: &[i64],
    ) -> rusqlite::Result<usize> {
        let tx = self.write_tx()?;
        let note = Note {
            state: ItemState::Unknown,
            why: Some(REASON_FILE.to_string()),
            ..Note::default()
        }
        .write();
        let earlier = note_field("earlier");
        let mut held = 0;
        {
            let mut hold = tx.prepare(&format!(
                "UPDATE upload_queue SET last_error = CASE WHEN {earlier} IS NULL THEN ?3 \
                 ELSE json_set(?3, '$.earlier', {earlier}) END \
                 WHERE qso_id = ?1 AND service = ?2 \
                 AND {STATE} IN ('waiting', 'collecting', 'retry') \
                 AND qso_id IN (SELECT id FROM qso_records WHERE journal_id = ?4)"
            ))?;
            for id in ids {
                held += hold.execute(params![id, target.as_str(), note, journal_id.as_str()])?;
            }
        }
        tx.commit()?;
        Ok(held)
    }

    /// Oznacza QSO z [`Self::whole_log`] jako wysłane i zdejmuje je z kolejki. QSO zmienione od
    /// tamtej chwili zostają bez zmian. Zwraca oznaczone.
    pub fn mark_whole_log(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
        ids: &[i64],
        seq: i64,
        now: u64,
    ) -> rusqlite::Result<Vec<i64>> {
        let tx = self.write_tx()?;
        let mut whole = true;
        let mut changed = std::collections::HashSet::new();
        {
            let mut rows = tx.prepare(
                "SELECT DISTINCT qso_id, op FROM qso_history WHERE seq > ?1 AND journal_id = ?2",
            )?;
            let mut rows = rows.query(params![seq, journal_id.as_str()])?;
            while let Some(row) = rows.next()? {
                changed.insert(row.get::<_, i64>(0)?);
                // Zmiana zbiorcza nie wymienia QSO, więc nie wiadomo, których dotyczyła.
                whole &= row.get::<_, String>(1)? != "B";
            }
        }
        if !whole {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| !changed.contains(id))
            .collect();
        self.write_upload_status(target, &ids, "Y", Some(now))?;
        self.drop_settled_items(target, &ids)?;
        tx.commit()?;
        Ok(ids)
    }

    /// Usuwa z kolejki wszystko, co jeszcze nie wyszło (przycisk „Anuluj” przy wysyłce).
    pub fn clear_waiting_uploads(&self, target: UploadTarget) -> rusqlite::Result<usize> {
        self.conn.execute(
            &format!(
                "DELETE FROM upload_queue WHERE service = ?1 \
                 AND {STATE} IN ('waiting', 'collecting', 'retry')"
            ),
            [target.as_str()],
        )
    }

    /// Zapisuje znacznik wysłania przy QSO w miejscu właściwym dla serwisu, z datą próby, jeżeli
    /// jest znana. Data, którą QSO już ma, zostaje.
    pub fn write_upload_status(
        &self,
        target: UploadTarget,
        ids: &[i64],
        status: &str,
        sent_at: Option<u64>,
    ) -> rusqlite::Result<()> {
        let field = sent_field(target);
        let date =
            sent_at.and_then(|at| crate::core::upload_checkpoint::adif_date_from_unix(unix(at)));
        for id in ids {
            if let Some(column) = field.status_column {
                self.conn
                    .prepare_cached(&format!(
                        "UPDATE qso_records SET {column} = ?2 WHERE id = ?1"
                    ))?
                    .execute(params![id, status])?;
                // Plik ADIF zaimportowany przed `4B` zostawił stan w polach dodatkowych.
                self.conn
                    .prepare_cached("DELETE FROM qso_extra WHERE qso_id = ?1 AND field = ?2")?
                    .execute(params![id, field.status_extra])?;
            } else {
                self.put_extra(*id, field.status_extra, status)?;
            }
            if let Some(date) = &date {
                if let Some(column) = field.date_column {
                    self.conn
                        .prepare_cached(&format!(
                            "UPDATE qso_records SET {column} = ?2 \
                             WHERE id = ?1 AND COALESCE({column}, '') = ''"
                        ))?
                        .execute(params![id, date])?;
                } else {
                    self.conn
                        .prepare_cached(
                            "INSERT INTO qso_extra (qso_id, field, value) VALUES (?1, ?2, ?3) \
                             ON CONFLICT DO UPDATE SET value = excluded.value \
                             WHERE TRIM(value) = ''",
                        )?
                        .execute(params![id, field.date_extra, date])?;
                }
            }
            if status == "Y"
                && let Some(changed) = field.changed_extra
            {
                self.conn
                    .prepare_cached("DELETE FROM qso_extra WHERE qso_id = ?1 AND field = ?2")?
                    .execute(params![id, changed])?;
            }
        }
        Ok(())
    }

    fn put_extra(&self, qso_id: i64, field: &str, value: &str) -> rusqlite::Result<()> {
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO qso_extra (qso_id, field, value) VALUES (?1, ?2, ?3)",
            )?
            .execute(params![qso_id, field, value])
            .map(|_| ())
    }

    /// „Zmienione po wysłaniu” w miejscu właściwym dla serwisu.
    fn mark_changed(&self, qso_id: i64, target: UploadTarget) -> rusqlite::Result<()> {
        match sent_field(target).changed_extra {
            Some(changed) => self.put_extra(qso_id, changed, "Y"),
            None => self.write_upload_status(target, &[qso_id], "M", None),
        }
    }

    /// Po zmianie QSO, w transakcji zapisu. Nowy zakaz wysyłki zdejmuje je z kolejki. Po zmianie
    /// treści wysłane dostaje „zmienione po wysłaniu”, odrzucone przez serwis wraca do kolejki,
    /// bo mogło zostać poprawione, a pozycja, której starą treść serwis dostaje teraz albo mógł
    /// dostać wcześniej, zapamiętuje poprawkę. Zwraca, czy zmienił się zapis QSO.
    pub(crate) fn note_change_after_upload(
        &self,
        before: &QsoRecord,
        after: &QsoRecord,
    ) -> rusqlite::Result<bool> {
        let Some(id) = after.id else {
            return Ok(false);
        };
        for target in UploadTarget::ALL {
            if must_not_send(after, target) && !must_not_send(before, target) {
                self.conn
                    .prepare_cached(&format!(
                        "DELETE FROM upload_queue WHERE qso_id = ?1 AND service = ?2 \
                         AND {STATE} NOT IN ('sending', 'unknown')"
                    ))?
                    .execute(params![id, target.as_str()])?;
            }
        }
        if !crate::core::upload_state::content_changed(before, after) {
            return Ok(false);
        }
        let mut noted = false;
        for target in UploadTarget::ALL {
            if upload_status(before, target) != Some("Y")
                || upload_status(after, target) != Some("Y")
            {
                continue;
            }
            self.mark_changed(id, target)?;
            noted = true;
        }
        self.note_change_in_queue(id)?;
        Ok(noted)
    }

    fn note_change_in_queue(&self, qso_id: i64) -> rusqlite::Result<()> {
        let items: Vec<(String, Note)> = self
            .conn
            .prepare_cached("SELECT service, last_error FROM upload_queue WHERE qso_id = ?1")?
            .query_map([qso_id], |row| {
                let note: Option<String> = row.get(1)?;
                Ok((row.get(0)?, Note::read(note.as_deref())))
            })?
            .collect::<Result<_, _>>()?;
        // Naprawa dziennika niczego nie wysyła: odrzucone QSO czeka dalej na decyzję operatora.
        let repair = matches!(
            self.history_origin.get(),
            ChangeOrigin::Repair(_) | ChangeOrigin::RepairBack(_) | ChangeOrigin::RepairUndone(_)
        );
        for (service, note) in items {
            let Some(target) = UploadTarget::from_id(&service) else {
                continue;
            };
            let mut next = note.clone();
            if note.earlier.is_some() || note.state == ItemState::Unknown {
                next.earlier = Some(Earlier::Changed);
            }
            next.edited = note.state == ItemState::Sending;
            if note.state == ItemState::Rejected && !repair {
                self.requeue(qso_id, target, &next)?;
            } else if next != note {
                self.conn
                    .prepare_cached(
                        "UPDATE upload_queue SET last_error = ?3 \
                         WHERE qso_id = ?1 AND service = ?2",
                    )?
                    .execute(params![qso_id, service, next.write()])?;
            }
        }
        Ok(())
    }

    /// Ile QSO dziennika zmieniło się po wysłaniu, dla każdego serwisu.
    pub fn count_changed_after_upload(
        &self,
        journal_id: &JournalId,
    ) -> rusqlite::Result<BTreeMap<&'static str, usize>> {
        let mut counts = BTreeMap::new();
        for target in UploadTarget::ALL {
            let count: i64 = self.conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1 AND {}",
                    changed_sql(target)
                ),
                [journal_id.as_str()],
                |row| row.get(0),
            )?;
            if count > 0 {
                counts.insert(target.as_str(), usize::try_from(count).unwrap_or(0));
            }
        }
        Ok(counts)
    }

    /// QSO dziennika zmienione po wysłaniu, najnowsze pierwsze.
    pub fn changed_after_upload(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
        limit: usize,
    ) -> rusqlite::Result<Vec<ChangedQso>> {
        self.conn
            .prepare(&format!(
                "SELECT id, callsign, qso_date, time_on, band, mode FROM qso_records \
                 WHERE journal_id = ?1 AND {} ORDER BY chrono_utc DESC, id DESC LIMIT ?2",
                changed_sql(target)
            ))?
            .query_map(params![journal_id.as_str(), limit as i64], |row| {
                Ok(ChangedQso {
                    qso_id: row.get(0)?,
                    callsign: row.get(1)?,
                    qso_date: row.get(2)?,
                    time_on: row.get(3)?,
                    band: row.get(4)?,
                    mode: row.get(5)?,
                })
            })?
            .collect()
    }

    /// Dopisuje do kolejki QSO, których według odczytu nie ma w serwisie, choć dziennik mógł
    /// uznać je za wysłane. QSO oznaczone „nie wysyłać” zostają. Zwraca liczbę nowych pozycji.
    pub fn enqueue_missing(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
        ids: &[i64],
    ) -> rusqlite::Result<usize> {
        let tx = self.write_tx()?;
        let field = sent_field(target);
        let mut added = 0;
        for id in ids {
            let status: Option<String> = tx
                .prepare_cached(&format!(
                    "SELECT {} FROM qso_records WHERE id = ?1 AND journal_id = ?2",
                    field.status_sql()
                ))?
                .query_row(params![id, journal_id.as_str()], |row| row.get(0))
                .optional()?;
            match status.as_deref() {
                None => continue,
                Some(status) if status == ban_status(target) => continue,
                Some("") => {}
                Some(_) => {
                    if let Some(column) = field.status_column {
                        tx.prepare_cached(&format!(
                            "UPDATE qso_records SET {column} = NULL WHERE id = ?1"
                        ))?
                        .execute([id])?;
                    }
                    tx.prepare_cached("DELETE FROM qso_extra WHERE qso_id = ?1 AND field = ?2")?
                        .execute(params![id, field.status_extra])?;
                }
            }
            added += usize::from(self.enqueue_upload(*id, target, Enqueue::Now)?);
        }
        tx.commit()?;
        Ok(added)
    }

    /// Dopisuje do kolejki QSO zmienione po wysłaniu, żeby serwis dostał nową treść.
    pub fn enqueue_changed(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
    ) -> rusqlite::Result<usize> {
        let tx = self.write_tx()?;
        let ids: Vec<i64> = tx
            .prepare(&format!(
                "SELECT id FROM qso_records WHERE journal_id = ?1 AND {} ORDER BY id",
                changed_sql(target)
            ))?
            .query_map([journal_id.as_str()], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut added = 0;
        for id in &ids {
            added += usize::from(self.enqueue_upload(*id, target, Enqueue::Again)?);
        }
        tx.commit()?;
        Ok(added)
    }

    /// Ile QSO dziennika nie ma znacznika wysłania ani zakazu wysyłki, a ile było już wysłanych.
    pub fn upload_history(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
    ) -> rusqlite::Result<(usize, usize)> {
        let status = sent_field(target).status_sql();
        let count = |condition: &str| {
            self.conn.query_row(
                &format!("SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1 AND {condition}"),
                [journal_id.as_str()],
                |row| row.get::<_, i64>(0),
            )
        };
        let unsent = self.count_upload_candidates_for_journal(journal_id, target)?;
        let sent = count(&format!("{status} IN ('Y', 'M')"))?;
        Ok((unsent, usize::try_from(sent).unwrap_or(0)))
    }

    /// Uznaje za wysłane QSO sprzed `date` (`RRRRMMDD`), które nie mają znacznika. Zwraca ich `id`.
    pub fn treat_older_as_sent(
        &self,
        journal_id: &JournalId,
        target: UploadTarget,
        date: &str,
    ) -> rusqlite::Result<Vec<i64>> {
        let tx = self.write_tx()?;
        let ids: Vec<i64> = self
            .select_upload_candidates_for_journal(journal_id, target)?
            .iter()
            .filter(|record: &&PlanRecord| {
                record
                    .qso_date
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect::<String>()
                    .as_str()
                    < date
            })
            .map(|record| record.id)
            .collect();
        self.write_upload_status(target, &ids, "Y", None)?;
        self.drop_settled_items(target, &ids)?;
        tx.commit()?;
        Ok(ids)
    }
}

/// Warunek „zmienione po wysłaniu”.
fn changed_sql(target: UploadTarget) -> String {
    let field = sent_field(target);
    field.changed_extra.map_or_else(
        || format!("{} = 'M'", field.status_sql()),
        |name| {
            format!(
                "EXISTS (SELECT 1 FROM qso_extra e \
                 WHERE e.qso_id = qso_records.id AND e.field = '{name}')"
            )
        },
    )
}

/// Stan i liczby paczki z wyników pojedynczych QSO.
fn snapshot_of<'a>(
    members: &[i64],
    outcome_of: impl Fn(&i64) -> &'a SendOutcome,
    error_class: Option<ErrorClass>,
) -> OutcomeSnapshot {
    let (mut accepted, mut rejected, mut unknown, mut unsent) = (0, 0, 0, 0);
    let mut suspended = false;
    for id in members {
        match outcome_of(id) {
            SendOutcome::Accepted | SendOutcome::AlreadyThere => accepted += 1,
            SendOutcome::Rejected(_) => rejected += 1,
            SendOutcome::Suspend(_) => {
                suspended = true;
                unsent += 1;
            }
            SendOutcome::TooEarly { .. } | SendOutcome::NotSent(_) => unsent += 1,
            SendOutcome::Mixed(_) | SendOutcome::Unknown(_) => unknown += 1,
        }
    }
    let (state, class) = if accepted == members.len() {
        (BatchState::Accepted, ErrorClass::None)
    } else if accepted > 0 {
        (BatchState::PartiallyAccepted, ErrorClass::None)
    } else if unknown > 0 {
        (BatchState::Unknown, ErrorClass::UnknownOutcome)
    } else if rejected > 0 {
        (BatchState::Rejected, ErrorClass::Protocol)
    } else if suspended {
        (BatchState::Rejected, ErrorClass::Suspended)
    } else {
        (BatchState::Cancelled, ErrorClass::Transport)
    };
    OutcomeSnapshot {
        state,
        error_class: error_class.unwrap_or(class),
        accepted_count: accepted,
        rejected_count: rejected,
        unknown_count: unknown + unsent,
    }
}

#[cfg(test)]
#[path = "upload_queue_tests.rs"]
mod tests;
