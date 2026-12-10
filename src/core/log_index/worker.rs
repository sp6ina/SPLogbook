// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Worker `log-view` (O7, roadmapa v3 §8.1 p. 4): liczy zapytania widoku dziennika poza wątkiem
//! UI. Kolejka ma jedno miejsce — nowe żądanie zastępuje czekające (najnowsze wygrywa); każde
//! żądanie ma numer generacji, a silnik sprawdza anulowanie między etapami, więc przy szybkim
//! pisaniu przestarzałe zapytania nie zajmują workera. Zamknięcie (`shutdown`, także w `Drop`)
//! odrzuca czekające żądanie i dołącza wątek.

use super::LogIndex;
use super::query::{LogQuery, QueryResult, TextSource, run_query};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

/// Nazwa wątku workera.
pub const LOG_VIEW_THREAD_NAME: &str = "log-view";

/// Żądanie widoku.
pub struct ViewRequest {
    pub index: LogIndex,
    pub query: LogQuery,
}

/// Wynik dla generacji `generation`.
#[derive(Debug, Clone)]
pub struct ViewResult {
    pub generation: u64,
    pub result: Result<QueryResult, Arc<rusqlite::Error>>,
}

#[derive(Default)]
struct Slot {
    pending: Option<(u64, ViewRequest)>,
    latest: u64,
    result: Option<ViewResult>,
    shutdown: bool,
}

struct Shared {
    slot: Mutex<Slot>,
    work: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Worker widoku dziennika.
pub struct ViewWorker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ViewWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewWorker")
            .field("running", &self.thread.is_some())
            .finish_non_exhaustive()
    }
}

impl ViewWorker {
    /// Uruchamia worker. `source` daje zbiory `id` z bazy (np. przez pulę RO `DbHandle`),
    /// `notify` jest wołane po każdym gotowym wyniku (np. prośba o odświeżenie klatki).
    pub fn spawn(
        source: Box<dyn TextSource + Send>,
        notify: Box<dyn Fn() + Send>,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            work: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name(LOG_VIEW_THREAD_NAME.to_string())
            .spawn(move || run(&worker_shared, source.as_ref(), notify.as_ref()))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Zgłasza żądanie; zastępuje czekające. Zwraca numer generacji.
    pub fn submit(&self, request: ViewRequest) -> u64 {
        let mut slot = self.shared.lock();
        slot.latest += 1;
        let generation = slot.latest;
        slot.pending = Some((generation, request));
        drop(slot);
        self.shared.work.notify_all();
        generation
    }

    /// Najnowszy gotowy wynik (zabiera go). Wyniki przestarzałych generacji nie są publikowane.
    pub fn take_result(&self) -> Option<ViewResult> {
        self.shared.lock().result.take()
    }

    /// Numer najnowszej zgłoszonej generacji.
    #[must_use]
    pub fn latest_generation(&self) -> u64 {
        self.shared.lock().latest
    }

    /// Zatrzymuje worker i dołącza wątek (idempotentne).
    pub fn shutdown(&mut self) {
        {
            let mut slot = self.shared.lock();
            slot.shutdown = true;
            slot.pending = None;
        }
        self.shared.work.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Czy wątek workera działa.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for ViewWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(shared: &Shared, source: &dyn TextSource, notify: &dyn Fn()) {
    loop {
        let (generation, request) = {
            let mut slot = shared.lock();
            loop {
                if slot.shutdown {
                    return;
                }
                if let Some(pending) = slot.pending.take() {
                    break pending;
                }
                slot = shared
                    .work
                    .wait(slot)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let stale = || {
            let slot = shared.lock();
            slot.shutdown || slot.latest != generation
        };
        let outcome = run_query(&request.index, &request.query, source, &stale);
        let result = match outcome {
            Ok(Some(result)) => Ok(result),
            Ok(None) => continue,
            Err(e) => Err(Arc::new(e)),
        };
        let mut slot = shared.lock();
        if slot.shutdown {
            return;
        }
        if slot.latest == generation {
            slot.result = Some(ViewResult { generation, result });
            drop(slot);
            notify();
        }
    }
}
