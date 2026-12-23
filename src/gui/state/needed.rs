// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Migawka „needed” aktywnego dziennika dla odznak spotów (`v1.6.0` #1, `1C.1`).
//!
//! Liczniki `agg_journal_slot` czyta pula RO `DbHandle` w wątku tła `spot-needed`, a zrobione
//! stacje liczy z migawki `LogIndex`; wynik wraca kanałem do wątku UI jako niezmienne
//! `Arc<NeedSnapshot>` — bez muteksu i bez SQL w klatce. Klucz to dziennik i rewizja widoku
//! dziennika (każda zmiana QSO ją podnosi). Do czasu nowego wyniku służy poprzednia migawka
//! **tego samego** dziennika; po błędzie odczytu nie ma żadnej.

use crate::core::database::{DbHandle, DbResult, cancelled_read};
use crate::core::log_index::LogIndex;
use crate::core::spot_need::{NeedSnapshot, WorkedStations};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Po takim czasie nieudany odczyt jest ponawiany, choć dziennik się nie zmienił.
pub const NEEDED_RETRY: Duration = Duration::from_secs(10);

/// Dziennik i rewizja widoku dziennika.
type NeededKey = (String, u64);

/// `Ok(None)` — anulowano.
type NeededResult = DbResult<Option<NeedSnapshot>>;

struct Pending {
    key: NeededKey,
    result: Receiver<NeededResult>,
    cancel: Arc<AtomicBool>,
}

/// Stan migawki „needed” (wyłącznie wątek UI).
#[derive(Default)]
pub struct NeededState {
    ready: Option<(NeededKey, Arc<NeedSnapshot>)>,
    pending: Option<Pending>,
    failed: Option<(NeededKey, Instant)>,
    /// Wątki `spot-needed` w toku (także anulowane), dołączane przy zamknięciu.
    workers: Vec<std::thread::JoinHandle<()>>,
    version: u64,
}

impl NeededState {
    /// Migawka dziennika `journal_id`; `None`, dopóki nie jest wczytana.
    #[must_use]
    pub fn snapshot(&self, journal_id: &str) -> Option<&Arc<NeedSnapshot>> {
        self.ready
            .as_ref()
            .map(|(_, snapshot)| snapshot)
            .filter(|snapshot| snapshot.journal_id() == journal_id)
    }

    /// Wersja danych, z których liczone są odznaki dziennika `journal_id` — klucz ważności ich
    /// cache. `0` oznacza brak migawki tego dziennika.
    #[must_use]
    pub fn version(&self, journal_id: &str) -> u64 {
        self.snapshot(journal_id).map_or(0, |_| self.version)
    }

    /// Czy migawka odpowiada bieżącej rewizji dziennika.
    #[must_use]
    pub fn is_current(&self, journal_id: &str, revision: u64) -> bool {
        self.ready
            .as_ref()
            .is_some_and(|(key, _)| key.0 == journal_id && key.1 == revision)
    }

    fn set_ready(&mut self, ready: Option<(NeededKey, Arc<NeedSnapshot>)>) {
        self.version += u64::from(ready.is_some());
        self.ready = ready;
    }

    fn cancel_pending(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Release);
        }
    }

    /// Migawka jest nieaktualna (podmiana pliku bazy, inny dziennik): wynik i odczyt w toku
    /// znikają; spóźniony wynik trafia do zerwanego kanału.
    pub fn reset(&mut self) {
        self.cancel_pending();
        self.failed = None;
        self.set_ready(None);
    }

    /// Odbiera wynik i — gdy dziennik się zmienił — zleca nowy odczyt. Najwyżej jeden odczyt
    /// dziennika naraz: seria zapisów daje kolejne odczyty jeden po drugim, a nie równolegle.
    pub fn poll(
        &mut self,
        journal_id: &str,
        revision: u64,
        index: Option<&LogIndex>,
        db: &DbHandle,
        wake: impl FnOnce() + Send + 'static,
    ) {
        self.receive();
        if self.ready.as_ref().is_some_and(|(k, _)| k.0 != journal_id) {
            self.set_ready(None);
        }
        if self.pending.as_ref().is_some_and(|p| p.key.0 != journal_id) {
            self.cancel_pending();
        }
        let failed = self.failed.as_ref().is_some_and(|(key, at)| {
            key.0 == journal_id && key.1 == revision && at.elapsed() < NEEDED_RETRY
        });
        if self.pending.is_some() || failed || self.is_current(journal_id, revision) {
            return;
        }
        let Some(index) = index.filter(|index| index.journal_id() == journal_id) else {
            return;
        };
        self.spawn((journal_id.to_string(), revision), index.clone(), db, wake);
    }

    fn receive(&mut self) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let result = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => return,
            received => received.ok(),
        };
        let key = pending.key.clone();
        self.pending = None;
        match result {
            Some(Ok(Some(snapshot))) => {
                self.failed = None;
                self.set_ready(Some((key, Arc::new(snapshot))));
            }
            Some(Ok(None)) => {}
            Some(Err(e)) => self.fail(key, &e.to_string()),
            None => self.fail(key, "the worker ended without a result"),
        }
    }

    /// Bez aktualnych liczników nie ma oceny: stara migawka znika, odznaki są zwykłe.
    fn fail(&mut self, key: NeededKey, error: &str) {
        log::warn!("the needed counters could not be read: {error}");
        self.failed = Some((key, Instant::now()));
        self.set_ready(None);
    }

    fn spawn(
        &mut self,
        key: NeededKey,
        index: LogIndex,
        db: &DbHandle,
        wake: impl FnOnce() + Send + 'static,
    ) {
        let (tx, result) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let journal = key.0.clone();
        let db = db.clone();
        let spawned = std::thread::Builder::new()
            .name("spot-needed".to_string())
            .spawn(move || {
                let _ = tx.send(load(&db, &journal, index, &cancelled));
                wake();
            });
        self.workers.retain(|worker| !worker.is_finished());
        match spawned {
            Ok(worker) => {
                self.workers.push(worker);
                self.pending = Some(Pending {
                    key,
                    result,
                    cancel,
                });
            }
            Err(e) => self.fail(key, &e.to_string()),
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

/// Wątek tła: zrobione stacje z indeksu, potem liczniki jednym zapytaniem puli RO.
fn load(
    db: &DbHandle,
    journal: &str,
    index: LogIndex,
    cancelled: &Arc<AtomicBool>,
) -> NeededResult {
    let stop = || cancelled.load(Ordering::Acquire);
    let Some(stations) = WorkedStations::from_index(&index, &stop) else {
        return Ok(None);
    };
    // Bloki indeksu wracają do jedynego właściciela przed czekaniem na bazę.
    drop(index);
    let (id, cancelled) = (journal.to_string(), Arc::clone(cancelled));
    let slots = db.read_blocking(move |db| {
        if cancelled.load(Ordering::Acquire) {
            return cancelled_read();
        }
        db.needed_slots(&id)
    })?;
    Ok(Some(NeedSnapshot::new(journal, &slots, stations)))
}
