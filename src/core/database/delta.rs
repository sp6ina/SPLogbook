// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #6 (6B.1, O2/O3/O5/O9): `QsoDelta`, `DeltaHub` i zapis `qso_history`.
//!
//! Każda metoda `LogDatabase` zmieniająca `qso_records` (wstawienie, edycja, usunięcie,
//! przywrócenie, import partią, potwierdzenia QSL, przeniesienie dziennika) pracuje w jednej
//! transakcji pisarza: czyta stan „przed”, zmienia rekordy, dopisuje `qso_history` i dopiero
//! **po udanym `COMMIT`** publikuje [`QsoDelta`] w [`DeltaHub`]. Wycofana transakcja nie
//! zostawia ani wiersza historii, ani delty. `seq` delty to `qso_history.seq` jej ostatniego
//! wiersza — rośnie z każdym zatwierdzeniem, więc przebudowa z migawki `S` dosypuje dokładnie
//! delty o `seq > S`.
//!
//! Subskrybenci (`DeltaSink`) dostają deltę w wątku, który zatwierdził zapis (wątek
//! `db-writer` albo posiadacz blokady pisarza). Wolno im tylko szybkich operacji w RAM — nigdy
//! `DbHandle` ani blokady pisarza (porządek blokad: pisarz → odbiorca).

use super::LogDatabase;
use super::history::{ActionDone, ActionSpan, ChangeOrigin};
use super::upload_queue::{QUEUE_KEY, QueuedUpload};
use crate::core::log_use::LogUse;
use crate::core::qso::QsoRecord;
use rusqlite::{Connection, OptionalExtension, Result, params};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// Najwięcej zmian niesionych przez jedną deltę zbiorczą i zapisywanych w historii wiersz po
/// wierszu; większa operacja to jeden wiersz `B` z zakresami `id` i delta
/// [`QsoDelta::JournalReset`] (odbiorcy przebudowują stan w tle).
pub const BATCH_DELTA_LIMIT: usize = 2048;

/// Retencja `qso_history` (O9): ostatnie wiersze i najstarszy wiek.
pub const HISTORY_KEEP_ROWS: i64 = 20_000;
pub const HISTORY_KEEP_SECS: i64 = 180 * 86_400;
/// Wiersze usuwane jednym poleceniem przycinania (porcja po `seq`).
pub const HISTORY_PRUNE_CHUNK: i64 = 2_000;
/// Budżet produkcyjnego przycinania `qso_history` przy zamknięciu uchwytu bazy
/// (`10B.1a`, `A-HIGH-02`) — mieści się w limicie zamknięcia `DB_SHUTDOWN_TIMEOUT` (2 s);
/// nieprzycięta reszta zostaje na kolejne zamknięcie.
pub const HISTORY_PRUNE_CLOSE_BUDGET: Duration = Duration::from_millis(100);

/// Zmiana jednego rekordu.
#[derive(Debug, Clone, PartialEq)]
pub enum QsoChange {
    Inserted(Box<QsoRecord>),
    Updated {
        before: Box<QsoRecord>,
        after: Box<QsoRecord>,
    },
    Deleted(Box<QsoRecord>),
}

impl QsoChange {
    /// `id` zmienionego rekordu.
    #[must_use]
    pub fn id(&self) -> Option<i64> {
        match self {
            Self::Inserted(q) | Self::Deleted(q) => q.id,
            Self::Updated { after, .. } => after.id,
        }
    }

    /// Stan po zmianie (`None` po usunięciu).
    #[must_use]
    pub fn after(&self) -> Option<&QsoRecord> {
        match self {
            Self::Inserted(q) | Self::Updated { after: q, .. } => Some(q.as_ref()),
            Self::Deleted(_) => None,
        }
    }

    /// Stan przed zmianą (`None` dla wstawienia).
    #[must_use]
    pub fn before(&self) -> Option<&QsoRecord> {
        match self {
            Self::Deleted(q) | Self::Updated { before: q, .. } => Some(q.as_ref()),
            Self::Inserted(_) => None,
        }
    }
}

/// Rodzaj operacji zbiorczej.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchKind {
    Import,
    Restore,
    Delete,
    QslMatch,
    /// Zmiana, cofnięcie albo ponowienie wielu QSO naraz.
    Edit,
}

impl BatchKind {
    fn label(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Restore => "restore",
            Self::Delete => "delete",
            Self::QslMatch => "qsl_match",
            Self::Edit => "edit",
        }
    }
}

/// Zatwierdzona zmiana dziennika.
#[derive(Debug, Clone, PartialEq)]
pub enum QsoDelta {
    Single {
        seq: i64,
        change: QsoChange,
    },
    Batch {
        seq: i64,
        kind: BatchKind,
        changes: Vec<QsoChange>,
    },
    /// Zmiana zbyt duża na delty rekordów (import, przeniesienie dziennika): stan dzienników
    /// `journal_ids` trzeba przebudować.
    JournalReset {
        seq: i64,
        journal_ids: Vec<String>,
    },
}

impl QsoDelta {
    /// Numer zatwierdzenia (`qso_history.seq`).
    #[must_use]
    pub fn seq(&self) -> i64 {
        match self {
            Self::Single { seq, .. } | Self::Batch { seq, .. } | Self::JournalReset { seq, .. } => {
                *seq
            }
        }
    }

    /// Ile wierszy `qso_history` zapisała operacja: import i operacja ponad
    /// [`BATCH_DELTA_LIMIT`] to jeden wiersz `B`, pozostałe mają wiersz na rekord. Delta idzie
    /// zaraz po stanie `S`, gdy `seq() == S + history_rows()`; inaczej brakuje zmiany.
    #[must_use]
    pub fn history_rows(&self) -> i64 {
        match self {
            Self::Batch { kind, changes, .. } if *kind != BatchKind::Import => {
                i64::try_from(changes.len()).unwrap_or(i64::MAX)
            }
            _ => 1,
        }
    }

    /// Zmiany rekordów (pusto dla [`Self::JournalReset`]).
    #[must_use]
    pub fn changes(&self) -> &[QsoChange] {
        match self {
            Self::Single { change, .. } => std::slice::from_ref(change),
            Self::Batch { changes, .. } => changes,
            Self::JournalReset { .. } => &[],
        }
    }

    /// Czy delta dotyczy dziennika `journal_id` (zakres DATA-005).
    #[must_use]
    pub fn touches(&self, journal_id: &str) -> bool {
        let of = |q: &QsoRecord| q.journal_id.as_deref().unwrap_or("DEFAULT") == journal_id;
        match self {
            Self::JournalReset { journal_ids, .. } => journal_ids.iter().any(|j| j == journal_id),
            _ => self
                .changes()
                .iter()
                .any(|c| c.before().is_some_and(of) || c.after().is_some_and(of)),
        }
    }
}

/// Odbiorca delt. Wywoływany w wątku, który zatwierdził zapis (zob. dokumentacja modułu).
pub trait DeltaSink: Send + Sync {
    /// Klucz odbiorcy — drugi odbiorca o tym samym kluczu nie jest dopisywany.
    fn key(&self) -> usize;
    fn deliver(&self, delta: &Arc<QsoDelta>);
}

/// Rozgłaszanie delt po `COMMIT` do odbiorców.
#[derive(Default)]
pub struct DeltaHub {
    sinks: RwLock<Vec<Arc<dyn DeltaSink>>>,
    /// Te same odbiorcy jako `Any` (zwracanie już dopiętego odbiorcy danego typu).
    shared: Mutex<Vec<(usize, Arc<dyn std::any::Any + Send + Sync>)>>,
    /// Dzienniki, których znak nie jest pewny: przechodzą razem z odbiorcami na nowe połączenie.
    open_calls: crate::core::open_calls::OpenCalls,
    /// Zapis odmówiony, bo ktoś podmienił otwarty plik dziennika.
    log_replaced: AtomicBool,
    /// Ile zmian opublikowano od otwarcia bazy.
    published: AtomicU64,
}

impl std::fmt::Debug for DeltaHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeltaHub")
            .field("sinks", &self.sinks.read().map_or(0, |s| s.len()))
            .finish_non_exhaustive()
    }
}

impl DeltaHub {
    pub(super) fn open_calls(&self) -> &crate::core::open_calls::OpenCalls {
        &self.open_calls
    }

    /// Czy zapis został odmówiony, bo pod ścieżką dziennika leży już inny plik.
    #[must_use]
    pub fn log_was_replaced(&self) -> bool {
        self.log_replaced.load(Ordering::Acquire)
    }

    /// Program pracuje już na właściwym pliku.
    pub fn forget_replaced_log(&self) {
        self.log_replaced.store(false, Ordering::Release);
    }

    /// Numer stanu dziennika: rośnie z każdą opublikowaną zmianą.
    #[must_use]
    pub fn published(&self) -> u64 {
        self.published.load(Ordering::Acquire)
    }

    /// Dopisuje odbiorcę (idempotentnie po [`DeltaSink::key`]).
    pub fn attach(&self, sink: Arc<dyn DeltaSink>) {
        let mut sinks = self.sinks.write().unwrap_or_else(PoisonError::into_inner);
        if !sinks.iter().any(|s| s.key() == sink.key()) {
            sinks.push(sink);
        }
    }

    /// Dopina odbiorcę typu `T` albo zwraca już dopiętego o tym samym kluczu.
    pub fn attach_shared<T: DeltaSink + 'static>(&self, sink: Arc<T>) -> Arc<T> {
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = shared
            .iter()
            .find(|(key, _)| *key == sink.key())
            .and_then(|(_, any)| Arc::clone(any).downcast::<T>().ok())
        {
            return existing;
        }
        shared.push((
            sink.key(),
            Arc::clone(&sink) as Arc<dyn std::any::Any + Send + Sync>,
        ));
        drop(shared);
        self.attach(Arc::clone(&sink) as Arc<dyn DeltaSink>);
        sink
    }

    /// Kanał delt (np. dla wątku UI); `wake` jest wołane po każdej delcie.
    pub fn subscribe(&self, wake: Box<dyn Fn() + Send + Sync>) -> Receiver<Arc<QsoDelta>> {
        let (tx, rx) = channel();
        self.attach(Arc::new(ChannelSink {
            tx: Mutex::new(tx),
            wake,
        }));
        rx
    }

    /// Publikuje zatwierdzoną deltę.
    ///
    /// `10B.1a` (`A-MED-03`): panika odbiorcy jest przechwytywana i logowana — nie zabija
    /// wątku `db-writer` (ani wątku GUI publikującego własny zapis) i nie odbiera delty
    /// pozostałym odbiorcom.
    pub fn publish(&self, delta: QsoDelta) {
        self.published.fetch_add(1, Ordering::AcqRel);
        let delta = Arc::new(delta);
        let sinks = self
            .sinks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for sink in sinks {
            let delivered =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink.deliver(&delta)));
            if let Err(payload) = delivered {
                let detail = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string());
                log::error!("a QSO delta sink panicked (seq {}): {detail}", delta.seq());
            }
        }
    }
}

/// Zatwierdzone delty zadania pisarza, do publikacji poza blokadą połączenia.
#[must_use]
pub(crate) struct CommittedDeltas {
    hub: Option<Arc<DeltaHub>>,
    deltas: Vec<QsoDelta>,
}

impl CommittedDeltas {
    /// Rozgłasza delty w kolejności zapisu.
    pub(crate) fn publish(self) {
        if let Some(hub) = self.hub {
            for delta in self.deltas {
                hub.publish(delta);
            }
        }
    }
}

struct ChannelSink {
    tx: Mutex<Sender<Arc<QsoDelta>>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl DeltaSink for ChannelSink {
    fn key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    fn deliver(&self, delta: &Arc<QsoDelta>) {
        let sent = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(Arc::clone(delta));
        if sent.is_ok() {
            (self.wake)();
        }
    }
}

/// Transakcja zapisu [`LogDatabase::write_tx`].
pub(crate) struct WriteTx<'a> {
    tx: Option<rusqlite::Transaction<'a>>,
    conn: &'a Connection,
}

impl std::ops::Deref for WriteTx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl WriteTx<'_> {
    /// `COMMIT` własnej transakcji; `Ok(true)`, gdy transakcja była własna.
    pub(crate) fn commit(self) -> Result<bool> {
        match self.tx {
            Some(tx) => tx.commit().map(|()| true),
            None => Ok(false),
        }
    }
}

/// Operacja w toku: `action_id`, wiersze historii i zmiany do opublikowania po `COMMIT`.
pub(crate) struct Changeset {
    action_id: i64,
    origin: ChangeOrigin,
    at_utc: i64,
    pub(crate) changes: Vec<QsoChange>,
    /// Pozycje kolejki wysyłki usuwanych QSO; ich wiersze znikają razem z QSO.
    pub(crate) queued: BTreeMap<i64, Vec<QueuedUpload>>,
    first_seq: i64,
    last_seq: i64,
}

fn now_utc() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn journal_of(q: &QsoRecord) -> String {
    q.journal_id.as_deref().unwrap_or("DEFAULT").to_string()
}

/// Dopisuje do opisu usunięcia pozycje kolejki wysyłki, żeby cofnięcie mogło je odtworzyć.
/// Starsza wersja programu pomija nieznane pole.
fn with_queue(text: &str, queued: &[QueuedUpload]) -> String {
    let Ok(serde_json::Value::Object(mut map)) = serde_json::from_str(text) else {
        return text.to_string();
    };
    map.insert(QUEUE_KEY.to_string(), serde_json::json!(queued));
    serde_json::Value::Object(map).to_string()
}

fn json(q: Option<&QsoRecord>) -> Option<String> {
    q.and_then(|q| serde_json::to_string(q).ok())
}

impl Changeset {
    /// Wiersz `I`/`U`/`D` z pełnymi migawkami JSON (z `qso_extra`).
    pub(crate) fn record(&mut self, conn: &Connection, change: QsoChange) -> Result<()> {
        let mut before = json(change.before());
        if let (QsoChange::Deleted(_), Some(text)) = (&change, &mut before)
            && let Some(queued) = self.queued.remove(&change.id().unwrap_or_default())
        {
            *text = with_queue(text, &queued);
        }
        let (op, qso) = match &change {
            QsoChange::Inserted(q) => ("I", q.as_ref()),
            QsoChange::Updated { after, .. } => ("U", after.as_ref()),
            QsoChange::Deleted(q) => ("D", q.as_ref()),
        };
        conn.execute(
            "INSERT INTO qso_history (action_id, qso_id, journal_id, op, before_json, \
             after_json, origin, at_utc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                self.action_id,
                qso.id.unwrap_or(0),
                journal_of(qso),
                op,
                before,
                json(change.after()),
                self.origin.to_string(),
                self.at_utc,
            ],
        )?;
        self.row_written(conn);
        self.changes.push(change);
        Ok(())
    }

    /// Wiersz `B` operacji zbiorczej: zakresy `id` i licznik, bez migawek.
    pub(crate) fn batch_row(
        &mut self,
        conn: &Connection,
        kind: BatchKind,
        journal_id: &str,
        ids: &[i64],
    ) -> Result<()> {
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        let mut ranges: Vec<[i64; 2]> = Vec::new();
        for id in sorted {
            match ranges.last_mut() {
                Some(range) if range[1] + 1 == id => range[1] = id,
                _ => ranges.push([id, id]),
            }
        }
        let summary = serde_json::json!({
            "kind": kind.label(),
            "count": ids.len(),
            "ranges": ranges,
        })
        .to_string();
        let summary = if self.queued.is_empty() {
            summary
        } else {
            let queued = std::mem::take(&mut self.queued);
            let queued: Vec<QueuedUpload> = queued.into_values().flatten().collect();
            with_queue(&summary, &queued)
        };
        conn.execute(
            "INSERT INTO qso_history (action_id, qso_id, journal_id, op, before_json, \
             after_json, origin, at_utc) VALUES (?1, ?2, ?3, 'B', NULL, ?4, ?5, ?6)",
            params![
                self.action_id,
                ids.first().copied().unwrap_or(0),
                journal_id,
                summary,
                self.origin.to_string(),
                self.at_utc,
            ],
        )?;
        self.row_written(conn);
        Ok(())
    }

    fn row_written(&mut self, conn: &Connection) {
        self.last_seq = conn.last_insert_rowid();
        if self.first_seq == 0 {
            self.first_seq = self.last_seq;
        }
    }

    /// Opis zapisanego działania; `None`, gdy niczego nie zapisało. `detailed`: wiersze mają
    /// pełne wersje QSO, więc opis też je niesie.
    pub(crate) fn done(&self, detailed: bool) -> Option<ActionDone> {
        (self.last_seq > 0).then(|| ActionDone {
            span: ActionSpan {
                action_id: self.action_id,
                first_seq: self.first_seq,
                last_seq: self.last_seq,
            },
            origin: self.origin,
            detailed,
            changes: if detailed {
                self.changes.clone()
            } else {
                Vec::new()
            },
        })
    }

    /// `seq` ostatniego wiersza historii operacji.
    pub(crate) fn last_seq(&self) -> i64 {
        self.last_seq
    }

    pub(crate) fn action_id(&self) -> i64 {
        self.action_id
    }

    /// Pochodzenie, które zależy od numeru działania.
    pub(crate) fn set_origin(&mut self, origin: ChangeOrigin) {
        self.origin = origin;
    }

    /// Zmiana bez wiersza historii (operacja zbiorcza zapisana jednym wierszem `B`).
    pub(crate) fn push(&mut self, change: QsoChange) {
        self.changes.push(change);
    }

    /// Delta operacji zbiorczej: zmiany rekordów do [`BATCH_DELTA_LIMIT`], większa operacja
    /// to [`QsoDelta::JournalReset`] dotkniętych dzienników.
    /// `detailed` — zmiany niosą migawki rekordów (operacja w limicie); bez nich zawsze
    /// `JournalReset`.
    pub(crate) fn into_batch_delta(
        self,
        kind: BatchKind,
        journal_ids: Vec<String>,
        detailed: bool,
    ) -> Option<QsoDelta> {
        if !detailed || self.changes.len() > BATCH_DELTA_LIMIT {
            let mut journal_ids = journal_ids;
            journal_ids.sort();
            journal_ids.dedup();
            return Some(QsoDelta::JournalReset {
                seq: self.last_seq,
                journal_ids,
            });
        }
        self.into_delta(Some(kind))
    }

    /// Delta operacji (po `COMMIT`).
    pub(crate) fn into_delta(self, kind: Option<BatchKind>) -> Option<QsoDelta> {
        let seq = self.last_seq;
        let mut changes = self.changes;
        match kind {
            None => changes.pop().map(|change| QsoDelta::Single { seq, change }),
            Some(kind) => (!changes.is_empty()).then_some(QsoDelta::Batch { seq, kind, changes }),
        }
    }
}

impl LogDatabase {
    /// Dopina rozgłaszanie delt do połączenia piszącego (`DbHandle`; także po zamianie pliku).
    pub fn attach_delta_hub(&mut self, hub: Arc<DeltaHub>) {
        self.open_calls = hub.open_calls().clone();
        self.hub = Some(hub);
    }

    /// Wykonuje `f` z pochodzeniem zapisów `origin` w `qso_history`.
    ///
    /// `10B.1a` (`A-LOW-03`): poprzednie pochodzenie przywraca strażnik `Drop`, także gdy `f`
    /// spanikuje (panikę przechwytuje `DbHandle`, a połączenie pracuje dalej).
    pub fn with_origin<T>(&self, origin: ChangeOrigin, f: impl FnOnce(&Self) -> T) -> T {
        struct Restore<'a> {
            cell: &'a std::cell::Cell<ChangeOrigin>,
            previous: ChangeOrigin,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.cell.set(self.previous);
            }
        }
        let _restore = Restore {
            cell: &self.history_origin,
            previous: self.history_origin.replace(origin),
        };
        f(self)
    }

    pub(crate) fn begin_changeset(&self, conn: &Connection) -> Result<Changeset> {
        // Numer nadaje baza w tej samej transakcji (blokada zapisu już jest): ostatni wiersz mógł
        // zapisać inny program albo inne połączenie.
        let last: i64 = if let Some(next) = self.next_action.get() {
            let last: Option<i64> = conn
                .prepare_cached("SELECT action_id FROM qso_history ORDER BY seq DESC LIMIT 1")?
                .query_row([], |r| r.get(0))
                .optional()?;
            last.unwrap_or_default().max(next - 1)
        } else {
            conn.query_row(
                "SELECT COALESCE(MAX(action_id), 0) FROM qso_history",
                [],
                |r| r.get(0),
            )?
        };
        let next = last + 1;
        self.next_action.set(Some(next + 1));
        Ok(Changeset {
            action_id: next,
            origin: self.history_origin.get(),
            at_utc: now_utc(),
            changes: Vec::new(),
            queued: BTreeMap::new(),
            first_seq: 0,
            last_seq: 0,
        })
    }

    /// Transakcja zapisu: własna `BEGIN IMMEDIATE` (blokada zapisu od razu, `busy_timeout`
    /// działa; `DEFERRED` z odczytem przed zapisem kończy się `SQLITE_BUSY` przy drugim
    /// pisarzu), albo — wewnątrz transakcji wywołującego — jej połączenie.
    pub(crate) fn write_tx(&self) -> Result<WriteTx<'_>> {
        if self.conn.is_autocommit() {
            self.refuse_a_replaced_file()?;
            let tx = rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            Ok(WriteTx {
                tx: Some(tx),
                conn: &self.conn,
            })
        } else {
            Ok(WriteTx {
                tx: None,
                conn: &self.conn,
            })
        }
    }

    /// Zapis do pliku, który ktoś podmienił, przepadłby po cichu.
    fn refuse_a_replaced_file(&self) -> Result<()> {
        if self.log_use.as_ref().is_none_or(LogUse::is_current) {
            return Ok(());
        }
        if let Some(hub) = &self.hub {
            hub.log_replaced.store(true, Ordering::Release);
        }
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY_DBMOVED),
            Some("the log file was replaced by another program".to_string()),
        ))
    }

    /// Publikacja po udanym `COMMIT` własnej transakcji (`own`); zapis w transakcji
    /// wywołującego odkłada deltę do [`Self::take_committed_deltas`]. W zadaniu pisarza
    /// `DbHandle` (`defer_publish`) odkładane są wszystkie delty, żeby odbiorcy (np.
    /// `AwardsSink` z blokadą silnika) dostali je dopiero po zwolnieniu blokady połączenia.
    pub(crate) fn publish_delta(&self, own: bool, delta: Option<QsoDelta>) {
        let Some(delta) = delta else {
            return;
        };
        let Some(hub) = self.hub.as_ref() else {
            return;
        };
        if !own || self.defer_publish.get() {
            self.deferred.borrow_mut().push((delta, own));
            return;
        }
        hub.publish(delta);
    }

    /// Włącza/wyłącza odkładanie publikacji na czas zadania pisarza `DbHandle`.
    pub(crate) fn set_defer_publish(&self, defer: bool) {
        self.defer_publish.set(defer);
    }

    /// Po zadaniu pisarza: odłożone delty zatwierdzone — własny `COMMIT` albo wiersz
    /// historii, który przetrwał transakcję wywołującego — w kolejności zapisu; wycofane
    /// przepadają. Publikację ([`CommittedDeltas::publish`]) wykonuje wywołujący, już
    /// po zwolnieniu blokady połączenia.
    pub(crate) fn take_committed_deltas(&self) -> CommittedDeltas {
        let mut out = CommittedDeltas {
            hub: self.hub.clone(),
            deltas: Vec::new(),
        };
        if !self.conn.is_autocommit() {
            return out;
        }
        let deferred = std::mem::take(&mut *self.deferred.borrow_mut());
        for (delta, own) in deferred {
            let committed = own
                || self
                    .conn
                    .query_row(
                        "SELECT 1 FROM qso_history WHERE seq = ?1",
                        params![delta.seq()],
                        |_| Ok(()),
                    )
                    .is_ok();
            if committed {
                out.deltas.push(delta);
            }
        }
        out
    }

    /// Pełny rekord `id` (z `qso_extra`) na połączeniu transakcji.
    pub(crate) fn snapshot_qso(&self, id: i64) -> Result<Option<QsoRecord>> {
        self.get_qso_by_id(id)
    }

    /// Najwyższy zatwierdzony `qso_history.seq` (migawka przebudowy, O5).
    pub fn history_seq(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM qso_history", [], |r| {
                r.get(0)
            })
    }

    /// Liczba wierszy `qso_history` (testy, diagnostyka).
    pub fn history_len(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM qso_history", [], |r| r.get(0))
    }

    /// Wiersze historii po `seq` (testy, diagnostyka): `(seq, action_id, qso_id, op, before,
    /// after, origin)`.
    #[allow(clippy::type_complexity)]
    pub fn history_rows(
        &self,
        after_seq: i64,
    ) -> Result<
        Vec<(
            i64,
            i64,
            i64,
            String,
            Option<String>,
            Option<String>,
            String,
        )>,
    > {
        let mut stmt = self.conn.prepare(
            "SELECT seq, action_id, qso_id, op, before_json, after_json, origin FROM qso_history \
             WHERE seq > ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![after_seq], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect()
    }

    /// Przycina `qso_history` (O9): wiersze starsze niż `keep_secs` albo spoza ostatnich
    /// `keep_rows`, porcjami po [`HISTORY_PRUNE_CHUNK`] po kluczu `seq`, najwyżej `budget`.
    /// Działanie znika w całości albo wcale (`2B`): przycięte w części dałoby się cofnąć tylko w
    /// części. Zwraca liczbę usuniętych wierszy.
    pub fn prune_history(&self, keep_rows: i64, keep_secs: i64, budget: Duration) -> Result<usize> {
        let started = Instant::now();
        let max_seq = self.history_seq()?;
        let by_count = max_seq - keep_rows;
        let cutoff = now_utc() - keep_secs;
        let mut removed = 0usize;
        loop {
            if started.elapsed() >= budget {
                break;
            }
            // Najstarsza porcja (po `seq`, klucz główny): ile z jej początku jest do usunięcia.
            let mut stmt = self
                .conn
                .prepare_cached("SELECT seq, at_utc FROM qso_history ORDER BY seq LIMIT ?1")?;
            let chunk: Vec<(i64, i64)> = stmt
                .query_map(params![HISTORY_PRUNE_CHUNK], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_>>()?;
            let last = chunk
                .iter()
                .take_while(|(seq, at)| *seq <= by_count || *at < cutoff)
                .last()
                .map(|(seq, _)| *seq);
            let Some(last) = last else {
                break;
            };
            let Some(last) = self.end_of_whole_actions(last, by_count, cutoff)? else {
                break;
            };
            removed += self
                .conn
                .execute("DELETE FROM qso_history WHERE seq <= ?1", params![last])?;
            if usize::try_from(HISTORY_PRUNE_CHUNK).is_ok_and(|n| chunk.len() < n) {
                break;
            }
        }
        Ok(removed)
    }

    /// Ostatni wiersz do usunięcia, za którym zaczyna się nowe działanie. `None`, gdy przed `last`
    /// nie kończy się żadne działanie, a rozpięte na `last` ma jeszcze wiersze do zachowania.
    fn end_of_whole_actions(&self, last: i64, by_count: i64, cutoff: i64) -> Result<Option<i64>> {
        let (first, end, at): (i64, i64, i64) = self.conn.query_row(
            "WITH cut AS (SELECT action_id FROM qso_history WHERE seq = ?1) \
             SELECT (SELECT COALESCE(MAX(seq), 0) FROM qso_history \
                     WHERE seq < ?1 AND action_id <> (SELECT action_id FROM cut)), \
                    (SELECT COALESCE(MIN(seq) - 1, (SELECT MAX(seq) FROM qso_history)) \
                     FROM qso_history WHERE seq > ?1 AND action_id <> (SELECT action_id FROM cut)), \
                    (SELECT at_utc FROM qso_history WHERE seq = ?1)",
            params![last],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if end == last || end <= by_count || at < cutoff {
            return Ok(Some(end));
        }
        Ok((first > 0).then_some(first))
    }

    /// Produkcyjna retencja `qso_history` (O9) przy zamknięciu połączenia piszącego
    /// (`10B.1a`, `A-HIGH-02`): [`HISTORY_KEEP_ROWS`] / [`HISTORY_KEEP_SECS`] w budżecie
    /// [`HISTORY_PRUNE_CLOSE_BUDGET`]. Pomija bazę w RAM i połączenia `query_only` (baza
    /// zastępcza). Zwraca liczbę usuniętych wierszy (0 przy błędzie, który jest logowany).
    pub(crate) fn prune_history_before_close(&self) -> usize {
        if self.file_path().is_none() || self.is_query_only() {
            return 0;
        }
        match self.prune_history(
            HISTORY_KEEP_ROWS,
            HISTORY_KEEP_SECS,
            HISTORY_PRUNE_CLOSE_BUDGET,
        ) {
            Ok(removed) => {
                if removed > 0 {
                    log::info!("qso_history retention: {removed} rows pruned before close");
                }
                removed
            }
            Err(e) => {
                log::warn!("qso_history retention before close: {e}");
                0
            }
        }
    }

    /// Ostatnie `id` w `qso_records` (początek zakresu importu partią).
    pub(crate) fn max_qso_id(conn: &Connection) -> Result<i64> {
        conn.query_row("SELECT COALESCE(MAX(id), 0) FROM qso_records", [], |r| {
            r.get(0)
        })
    }
}
