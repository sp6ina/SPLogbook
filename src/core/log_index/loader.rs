// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Worker `log-load` (O10, roadmapa v3 §8.1 p. 3): ładowanie dziennika po pierwszej klatce.
//!
//! Kolejno: strumieniowa budowa [`LogIndex`] → podpowiedzi SCP (MASTER.SCP + `DISTINCT` znaki
//! dziennika) → strumieniowa przebudowa `AwardsEngine` (stary silnik do Bramki `#6`). Każdy
//! etap jest publikowany od razu jako [`LoadEvent`] i budzi UI (`notify`). Kolejka ma jedno
//! miejsce: nowe żądanie zastępuje czekające, a bieżące jest anulowane (generacja); odczyty
//! sprawdzają anulowanie co [`super::CANCEL_CHECK_ROWS`] wierszy, więc
//! [`LogLoader::cancel_and_wait`] przed zamianą pliku bazy (`SwapGuard`) kończy się szybko.

use super::{IndexError, LogIndex};
use crate::core::awards::AwardsEngine;
use crate::core::awards::sink::AwardsSink;
use crate::core::database::{DbError, DbHandle};
use crate::core::scp::ScpEngine;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Nazwa wątku workera.
pub const LOG_LOAD_THREAD_NAME: &str = "log-load";

/// Etapy ładowania (maska bitowa).
pub mod steps {
    /// Indeks dziennika (`LogIndex`).
    pub const INDEX: u8 = 1;
    /// Podpowiedzi SCP.
    pub const SCP: u8 = 2;
    /// Stan dyplomów (`AwardsEngine`).
    pub const AWARDS: u8 = 4;
    /// Wszystkie etapy (start, zmiana dziennika, przywrócenie bazy).
    pub const ALL: u8 = INDEX | SCP | AWARDS;
}

/// Żądanie ładowania.
#[derive(Debug, Clone)]
pub struct LoadRequest {
    pub journal_id: String,
    /// Maska [`steps`].
    pub steps: u8,
    /// Plik MASTER.SCP (czytany w workerze; brak pliku = same znaki dziennika).
    pub master_scp: Option<PathBuf>,
}

/// Błąd etapu ładowania.
#[derive(Debug)]
pub enum LoadError {
    Index(IndexError),
    Db(DbError),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Index(e) => write!(f, "{e}"),
            Self::Db(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Zdarzenie ładowania generacji `generation`.
pub enum LoadEvent {
    Index {
        generation: u64,
        index: LogIndex,
    },
    Scp {
        generation: u64,
        engine: Box<ScpEngine>,
    },
    /// Silnik dyplomów przebudowany i podmieniony w `AwardsSink` (z deltami o `seq > S`).
    Awards {
        generation: u64,
    },
    Failed {
        generation: u64,
        step: u8,
        error: LoadError,
    },
    /// Wszystkie etapy żądania zakończone (także po błędzie etapu).
    Finished {
        generation: u64,
    },
}

impl LoadEvent {
    /// Generacja zdarzenia.
    #[must_use]
    pub fn generation(&self) -> u64 {
        match self {
            Self::Index { generation, .. }
            | Self::Scp { generation, .. }
            | Self::Awards { generation, .. }
            | Self::Failed { generation, .. }
            | Self::Finished { generation } => *generation,
        }
    }
}

impl std::fmt::Debug for LoadEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Index { .. } => "Index",
            Self::Scp { .. } => "Scp",
            Self::Awards { .. } => "Awards",
            Self::Failed { .. } => "Failed",
            Self::Finished { .. } => "Finished",
        };
        f.debug_struct(name)
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Slot {
    pending: Option<(u64, LoadRequest)>,
    latest: u64,
    busy: bool,
    events: VecDeque<LoadEvent>,
    shutdown: bool,
}

struct Shared {
    slot: Mutex<Slot>,
    work: Condvar,
    idle: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stale(&self, generation: u64) -> bool {
        let slot = self.lock();
        slot.shutdown || slot.latest != generation
    }
}

/// Worker ładowania dziennika.
pub struct LogLoader {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for LogLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogLoader")
            .field("running", &self.thread.is_some())
            .finish_non_exhaustive()
    }
}

impl LogLoader {
    /// Uruchamia worker; odczyty idą przez pulę RO `db`, `notify` budzi UI po każdym zdarzeniu.
    pub fn spawn(
        db: DbHandle,
        awards: Arc<AwardsSink>,
        notify: Box<dyn Fn() + Send>,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            work: Condvar::new(),
            idle: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name(LOG_LOAD_THREAD_NAME.to_string())
            .spawn(move || run(&worker_shared, &db, &awards, notify.as_ref()))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Zgłasza żądanie; anuluje bieżące i zastępuje czekające. Zwraca numer generacji.
    /// Po [`Self::shutdown`] żądanie jest ignorowane (zwraca numer, który nie da zdarzeń).
    pub fn submit(&self, request: LoadRequest) -> u64 {
        let mut slot = self.shared.lock();
        slot.latest += 1;
        let generation = slot.latest;
        slot.events.clear();
        if !slot.shutdown {
            slot.pending = Some((generation, request));
        }
        drop(slot);
        self.shared.work.notify_all();
        generation
    }

    /// Zabiera zdarzenia najnowszej generacji (starsze nie są publikowane).
    pub fn take_events(&self) -> Vec<LoadEvent> {
        self.shared.lock().events.drain(..).collect()
    }

    /// Numer najnowszej generacji.
    #[must_use]
    pub fn latest_generation(&self) -> u64 {
        self.shared.lock().latest
    }

    /// Czy worker ma zadanie w toku albo czekające.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        let slot = self.shared.lock();
        slot.busy || slot.pending.is_some()
    }

    /// Anuluje bieżące i czekające żądanie i czeka najwyżej `timeout`, aż worker wyjdzie z
    /// odczytów bazy (np. przed `suspend_for_file_swap`). `false` = nie zdążył.
    pub fn cancel_and_wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut slot = self.shared.lock();
        slot.latest += 1;
        slot.pending = None;
        slot.events.clear();
        while slot.busy {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            slot = self
                .shared
                .idle
                .wait_timeout(slot, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Czeka najwyżej `timeout`, aż nie będzie zadań (testy, pomiar). `false` = nie zdążył.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut slot = self.shared.lock();
        while slot.busy || slot.pending.is_some() {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            slot = self
                .shared
                .idle
                .wait_timeout(slot, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Zatrzymuje worker i dołącza wątek (idempotentne).
    pub fn shutdown(&mut self) {
        {
            let mut slot = self.shared.lock();
            slot.shutdown = true;
            slot.pending = None;
            slot.events.clear();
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

impl Drop for LogLoader {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(shared: &Arc<Shared>, db: &DbHandle, awards: &Arc<AwardsSink>, notify: &dyn Fn()) {
    loop {
        let (generation, request) = {
            let mut slot = shared.lock();
            loop {
                if slot.shutdown {
                    slot.busy = false;
                    shared.idle.notify_all();
                    return;
                }
                if let Some(pending) = slot.pending.take() {
                    slot.busy = true;
                    break pending;
                }
                slot.busy = false;
                shared.idle.notify_all();
                slot = shared
                    .work
                    .wait(slot)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let publish = |event: LoadEvent| -> bool {
            let mut slot = shared.lock();
            if slot.shutdown || slot.latest != generation {
                return false;
            }
            slot.events.push_back(event);
            drop(slot);
            notify();
            true
        };
        load(shared, db, awards, generation, &request, &publish);
    }
}

/// Najwięcej prób przebudowy dyplomów po przepełnieniu bufora delt.
const AWARDS_ATTEMPTS: usize = 3;

/// Przebudowa dyplomów (O5): bufor delt przed migawką, wąski strumień na czytelniku puli,
/// podmiana w `AwardsSink` z deltami o `seq > S`. `Ok(false)` — anulowano.
fn rebuild_awards(
    db: &DbHandle,
    awards: &Arc<AwardsSink>,
    journal: &str,
    cancel: &(impl Fn() -> bool + Clone + Send + 'static),
) -> Result<bool, LoadError> {
    for _ in 0..AWARDS_ATTEMPTS {
        awards.begin_rebuild();
        let (journal, cancel_job) = (journal.to_string(), cancel.clone());
        let built = db
            .read_blocking(move |db| AwardsEngine::build_from_db(db, &journal, &cancel_job))
            .map_err(LoadError::Db);
        match built {
            Ok(Some((seq, engine))) => {
                if awards.finish_rebuild(engine, seq).is_ok() {
                    return Ok(true);
                }
                log::warn!("awards rebuild buffer overflowed; rebuilding again");
            }
            Ok(None) => {
                awards.abort_rebuild();
                return Ok(false);
            }
            Err(e) => {
                awards.abort_rebuild();
                return Err(e);
            }
        }
        if cancel() {
            return Ok(false);
        }
    }
    awards.abort_rebuild();
    Err(LoadError::Db(DbError::Busy))
}

fn load(
    shared: &Arc<Shared>,
    db: &DbHandle,
    awards: &Arc<AwardsSink>,
    generation: u64,
    request: &LoadRequest,
    publish: &dyn Fn(LoadEvent) -> bool,
) {
    let cancel = {
        let shared = Arc::clone(shared);
        move || shared.stale(generation)
    };
    std::thread::scope(|scope| {
        // Dyplomy równolegle z indeksem — na drugim czytelniku puli (`v1.5.0` #6).
        let awards_job = (request.steps & steps::AWARDS != 0).then(|| {
            let (cancel, journal) = (cancel.clone(), request.journal_id.clone());
            scope.spawn(move || rebuild_awards(db, awards, &journal, &cancel))
        });
        let mut delivered = true;
        if request.steps & steps::INDEX != 0 {
            let journal = request.journal_id.clone();
            let cancel = cancel.clone();
            let built = db
                .read_blocking(move |db| Ok(LogIndex::build_cancellable(db, &journal, &cancel)))
                .map_err(LoadError::Db)
                .and_then(|built| built.map_err(LoadError::Index));
            delivered = match built {
                Ok(Some(index)) => publish(LoadEvent::Index { generation, index }),
                Ok(None) => false,
                Err(error) => publish(LoadEvent::Failed {
                    generation,
                    step: steps::INDEX,
                    error,
                }),
            };
        }
        if delivered && request.steps & steps::SCP != 0 && !cancel() {
            let master = request
                .master_scp
                .as_ref()
                .and_then(|path| std::fs::read(path).ok());
            let journal = request.journal_id.clone();
            let calls =
                db.read_blocking(move |db| db.get_all_distinct_callsigns_for_journal(&journal));
            delivered = match calls {
                Ok(calls) => {
                    let mut engine = ScpEngine::new();
                    if let Some(bytes) = master.as_deref() {
                        engine.load_from_reader(bytes);
                    }
                    for call in calls {
                        engine.insert(&call);
                    }
                    publish(LoadEvent::Scp {
                        generation,
                        engine: Box::new(engine),
                    })
                }
                Err(e) => publish(LoadEvent::Failed {
                    generation,
                    step: steps::SCP,
                    error: LoadError::Db(e),
                }),
            };
        }
        if let Some(job) = awards_job {
            let outcome = job
                .join()
                .unwrap_or_else(|_| Err(LoadError::Db(DbError::Closed)));
            if delivered {
                delivered = match outcome {
                    Ok(true) => publish(LoadEvent::Awards { generation }),
                    Ok(false) => false,
                    Err(error) => publish(LoadEvent::Failed {
                        generation,
                        step: steps::AWARDS,
                        error,
                    }),
                };
            }
        }
        if delivered {
            publish(LoadEvent::Finished { generation });
        }
    });
}
