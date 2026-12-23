// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Migawka „needed” aktywnego dziennika dla odznak spotów (`v1.6.0` #1, `1C.1`).
//!
//! Pełne wczytanie robi wątek tła `spot-needed` jedną migawką odczytu puli RO `DbHandle`:
//! `qso_history.seq` = `S`, liczniki `agg_journal_slot` i zrobione stacje. Wynik wraca kanałem
//! do wątku UI. Jest potrzebne tylko na starcie, po zmianie dziennika, po dużej operacji
//! (`JournalReset`), po luce w `seq` i po błędzie.
//!
//! Każdy inny zapis zmienia migawkę przyrostowo: wątek UI odkłada delty z kanału `DeltaHub`
//! ([`NeededState::push`]) i nakłada je na początku klatki ([`NeededState::poll`]), więc w
//! trakcie klatki migawka się nie zmienia, a klatka nie używa muteksu ani SQL. Delty, które
//! przyszły w trakcie wczytywania, czekają na wynik i wchodzą te o `seq > S` — żadna nie ginie
//! i żadna nie liczy się dwa razy. Do czasu wyniku służy poprzednia migawka **tego samego**
//! dziennika; po błędzie odczytu nie ma żadnej.

use crate::core::awards::sink::REBUILD_BUFFER_LIMIT;
use crate::core::database::{DbHandle, DbResult, QsoDelta};
use crate::core::spot_need::{NeedSnapshot, SnapshotMismatch, station_key};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Po takim czasie nieudany odczyt jest ponawiany, choć dziennik się nie zmienił.
pub const NEEDED_RETRY: Duration = Duration::from_secs(10);

/// Migawka i `qso_history.seq`, do którego jest aktualna.
struct Loaded {
    snapshot: Arc<NeedSnapshot>,
    seq: i64,
}

/// `Ok(None)` — anulowano.
type NeededResult = DbResult<Option<(i64, NeedSnapshot)>>;

struct Pending {
    journal: String,
    result: Receiver<NeededResult>,
    cancel: Arc<AtomicBool>,
}

/// Kraje i stacje zmienionych QSO: tylko spoty z nich mogą zmienić status.
#[derive(Debug, Default)]
pub struct Touched {
    entities: HashSet<u32>,
    stations: HashSet<u64>,
}

impl Touched {
    /// Najwięcej zapamiętanych stacji; przy większej zmianie taniej ocenić wszystko od nowa.
    const LIMIT: usize = 1000;

    /// Czy zmiana mogła dotyczyć spotu z kraju `dxcc` i stacji `station` ([`station_key`]).
    #[must_use]
    pub fn affects(&self, dxcc: Option<u32>, station: Option<u64>) -> bool {
        dxcc.is_some_and(|d| self.entities.contains(&d))
            || station.is_some_and(|key| self.stations.contains(&key))
    }

    fn add(&mut self, delta: &QsoDelta) {
        for change in delta.changes() {
            for q in change.before().into_iter().chain(change.after()) {
                self.entities.extend(q.dxcc);
                self.stations
                    .insert(station_key(&q.callsign, &q.band, &q.mode));
            }
        }
    }
}

/// Stan migawki „needed” (wyłącznie wątek UI).
#[derive(Default)]
pub struct NeededState {
    ready: Option<Loaded>,
    pending: Option<Pending>,
    /// Delty do nałożenia, w kolejności publikacji.
    queued: Vec<Arc<QsoDelta>>,
    /// Migawka wymaga pełnego wczytania.
    reload: bool,
    failed: Option<Instant>,
    /// Wątki `spot-needed` w toku (także anulowane), dołączane przy zamknięciu.
    workers: Vec<std::thread::JoinHandle<()>>,
    version: u64,
    loads: u64,
    /// Co zmieniły delty nałożone po wersji `touched_from`.
    touched: Touched,
    touched_from: u64,
}

impl NeededState {
    /// Migawka dziennika `journal_id`; `None`, dopóki nie jest wczytana.
    #[must_use]
    pub fn snapshot(&self, journal_id: &str) -> Option<&Arc<NeedSnapshot>> {
        self.ready
            .as_ref()
            .map(|loaded| &loaded.snapshot)
            .filter(|snapshot| snapshot.journal_id() == journal_id)
    }

    /// Wersja danych, z których liczone są odznaki dziennika `journal_id` — klucz ważności ich
    /// cache. `0` oznacza brak migawki tego dziennika.
    #[must_use]
    pub fn version(&self, journal_id: &str) -> u64 {
        self.snapshot(journal_id).map_or(0, |_| self.version)
    }

    /// Czy migawka dziennika jest gotowa i nic nie czeka na nałożenie ani wczytanie.
    #[must_use]
    pub fn is_settled(&self, journal_id: &str) -> bool {
        self.snapshot(journal_id).is_some()
            && self.pending.is_none()
            && self.queued.is_empty()
            && !self.reload
    }

    /// Ile pełnych wczytań zlecono (testy i pomiar).
    #[must_use]
    pub fn loads(&self) -> u64 {
        self.loads
    }

    /// Oddaje zmiany między wersją `since` a bieżącą i zaczyna zbierać następne. `None` —
    /// migawkę wczytano w tym czasie od nowa albo zmian było za dużo, więc zmienić się mogło
    /// wszystko.
    pub fn take_touched(&mut self, since: u64) -> Option<Touched> {
        let touched = std::mem::take(&mut self.touched);
        let from = std::mem::replace(&mut self.touched_from, self.version);
        (from == since && self.ready.is_some() && touched.stations.len() <= Touched::LIMIT)
            .then_some(touched)
    }

    fn set_ready(&mut self, ready: Option<Loaded>) {
        self.version += u64::from(ready.is_some());
        self.ready = ready;
        self.touched = Touched::default();
        self.touched_from = self.version;
    }

    fn cancel_pending(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Release);
        }
    }

    /// Migawka jest nieważna (podmiana pliku bazy, inny dziennik): znika razem z odczytem w toku
    /// i odłożonymi deltami; spóźniony wynik trafia do zerwanego kanału.
    pub fn reset(&mut self) {
        self.cancel_pending();
        self.queued.clear();
        self.reload = false;
        self.failed = None;
        self.set_ready(None);
    }

    /// Zleca pełne wczytanie w następnej klatce (zmiana dziennika bez delty).
    pub fn request_reload(&mut self) {
        self.failed = None;
        self.reload = true;
    }

    /// Odkłada zatwierdzoną deltę (każdego dziennika — ciągłość `seq` jest wspólna).
    pub fn push(&mut self, delta: &Arc<QsoDelta>) {
        if self.ready.is_none() && self.pending.is_none() {
            // Nic nie jest wczytane ani w toku: przyszły odczyt obejmie tę zmianę, a delta sprzed
            // podmiany pliku bazy go nie dotyczy.
            self.failed = None;
        } else if self.pending.is_some() && self.queued.len() >= REBUILD_BUFFER_LIMIT {
            self.queued.clear();
            self.cancel_pending();
            self.reload = true;
        } else {
            self.queued.push(Arc::clone(delta));
        }
    }

    /// Odbiera wynik, nakłada odłożone delty i — gdy trzeba — zleca pełne wczytanie, najwyżej
    /// jedno naraz. `may_load` — dziennik jest wczytany (tabela ma pierwszeństwo na starcie), a
    /// kanał delt już działa.
    pub fn poll(
        &mut self,
        journal_id: &str,
        may_load: bool,
        db: &DbHandle,
        wake: impl FnOnce() + Send + 'static,
    ) {
        let other = |journal: &str| journal != journal_id;
        if self
            .ready
            .as_ref()
            .is_some_and(|loaded| other(loaded.snapshot.journal_id()))
            || self.pending.as_ref().is_some_and(|p| other(&p.journal))
        {
            self.reset();
        }
        self.receive();
        self.apply_queued(journal_id);
        let failed = self.failed.is_some_and(|at| at.elapsed() < NEEDED_RETRY);
        let wanted = self.reload || self.ready.is_none();
        if wanted && may_load && !failed && self.pending.is_none() {
            self.spawn(journal_id, db, wake);
        }
    }

    fn receive(&mut self) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let result = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => return,
            received => received.ok(),
        };
        self.pending = None;
        match result {
            Some(Ok(Some((seq, snapshot)))) => {
                self.failed = None;
                self.set_ready(Some(Loaded {
                    snapshot: Arc::new(snapshot),
                    seq,
                }));
            }
            Some(Ok(None)) => {}
            Some(Err(e)) => self.fail(&e.to_string()),
            None => self.fail("the worker ended without a result"),
        }
    }

    /// Nakłada odłożone delty o `seq > S`. Delta, która nie idzie zaraz po `S`, i zmiana, która
    /// nie pasuje do migawki, zlecają pełne wczytanie; do jego końca zostaje migawka sprzed niej.
    fn apply_queued(&mut self, journal_id: &str) {
        if self.pending.is_some() || self.queued.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.queued);
        let Some(loaded) = self.ready.as_mut().filter(|_| !self.reload) else {
            return;
        };
        let mut changed = false;
        for delta in queued {
            if delta.seq() <= loaded.seq {
                continue;
            }
            let reset = matches!(delta.as_ref(), QsoDelta::JournalReset { .. });
            if delta.seq() != loaded.seq + delta.history_rows()
                || reset && delta.touches(journal_id)
            {
                self.reload = true;
                break;
            }
            let snapshot = Arc::make_mut(&mut loaded.snapshot);
            let applied: Result<bool, SnapshotMismatch> = delta
                .changes()
                .iter()
                .try_fold(false, |any, change| Ok(snapshot.apply(change)? || any));
            let Ok(applied) = applied else {
                log::warn!("a QSO change does not match the needed counters; reading them again");
                // Częściowo zmieniona migawka nie może oceniać spotów.
                self.request_reload();
                self.set_ready(None);
                return;
            };
            if applied && self.touched.stations.len() <= Touched::LIMIT {
                self.touched.add(&delta);
            }
            changed |= applied;
            loaded.seq = delta.seq();
        }
        self.version += u64::from(changed);
    }

    /// Bez aktualnych liczników nie ma oceny: stara migawka znika, odznaki są zwykłe.
    fn fail(&mut self, error: &str) {
        log::warn!("the needed counters could not be read: {error}");
        self.queued.clear();
        self.failed = Some(Instant::now());
        self.set_ready(None);
    }

    fn spawn(&mut self, journal: &str, db: &DbHandle, wake: impl FnOnce() + Send + 'static) {
        let (tx, result) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let id = journal.to_string();
        let db = db.clone();
        let spawned = std::thread::Builder::new()
            .name("spot-needed".to_string())
            .spawn(move || {
                let loaded = db.read_blocking(move |db| {
                    db.need_snapshot(&id, &|| cancelled.load(Ordering::Acquire))
                });
                let _ = tx.send(loaded);
                wake();
            });
        self.workers.retain(|worker| !worker.is_finished());
        self.reload = false;
        match spawned {
            Ok(worker) => {
                self.loads += 1;
                self.workers.push(worker);
                self.pending = Some(Pending {
                    journal: journal.to_string(),
                    result,
                    cancel,
                });
            }
            Err(e) => self.fail(&e.to_string()),
        }
    }

    /// Reset i dołączenie wątków w czasie `timeout` (podmiana pliku bazy, zamknięcie programu).
    /// `false` — któryś jeszcze pracuje (zostaje odłączony).
    pub fn stop(&mut self, timeout: Duration) -> bool {
        self.reset();
        let deadline = Instant::now() + timeout;
        let mut all_joined = true;
        for worker in std::mem::take(&mut self.workers) {
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            if worker.is_finished() {
                let _ = worker.join();
            } else {
                all_joined = false;
            }
        }
        if !all_joined {
            log::warn!("the needed counters worker is still running; detached");
        }
        all_joined
    }
}

#[cfg(test)]
#[path = "needed_tests.rs"]
mod tests;
