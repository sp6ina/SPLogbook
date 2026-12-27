// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `DbHandle` — jedyny pisarz SQLite w procesie i pula połączeń tylko do odczytu
//! (`v1.5.0` #3, roadmapa v3 §5.2 p. 1, §8.1 p. 4).
//!
//! * **Pisarz** (`db-writer`) wykonuje zadania z ograniczonej kolejki na jedynym połączeniu
//!   piszącym. W modelu przejściowym (O1) jest nim istniejący `Arc<Mutex<LogDatabase>>`, który
//!   GUI nadal blokuje bezpośrednio (ratchet `.lock()`), więc w procesie zawsze jest dokładnie
//!   jedno połączenie zapisujące.
//! * **Czytelnicy** (`db-reader-N`, [`DB_READER_CONNECTIONS`]) powstają leniwie przy pierwszym
//!   odczycie bazy plikowej (§8.1 p. 3) i używają [`LogDatabase::open_reader`] (`READ_ONLY`,
//!   `query_only=ON`). Baza w RAM nie ma puli: odczyty idą do pisarza.
//! * **Kolejki** mają po 64 miejsca (`Mutex<VecDeque>` + `Condvar`). Wywołania `async` przy
//!   pełnej kolejce od razu dostają [`DbError::Busy`]; wywołania `*_blocking` czekają na miejsce
//!   najwyżej [`DB_ENQUEUE_TIMEOUT`]. Zadanie, które nie wystartowało w [`DB_START_TIMEOUT`],
//!   jest anulowane biletem i nigdy nie wykona się później (ochrona przed zakleszczeniem, gdy
//!   wywołujący trzyma blokadę połączenia piszącego).
//! * **Podmiana pliku** ([`DbHandle::suspend_for_file_swap`]) wstrzymuje przyjmowanie zadań,
//!   czeka na zadania w toku, zamyka całą pulę i zwraca [`SwapGuard`]; `journal_mode=DELETE`
//!   i `rename` w `PreparedRestore::commit` wymagają, by żadne inne połączenie nie było otwarte.
//! * **Zamknięcie** ([`DbHandle::shutdown`]) odrzuca zadania z kolejek, czeka na zadania w toku
//!   i dołącza wątki; wykonuje się też przy zniknięciu ostatniego klona uchwytu.
//!
//! `rusqlite` pozostaje synchroniczny (`bundled`); wywołania `async` jedynie czekają na wynik
//! z dedykowanego wątku systemowego (`tokio::sync::oneshot`), nie blokując workerów Tokio.

use super::LogDatabase;
use super::delta::CommittedDeltas;
use std::cell::Cell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Najwięcej zadań czekających na pisarza (zapisy i odczyty bazy w RAM).
pub const DB_WRITER_QUEUE_CAPACITY: usize = 64;
/// Najwięcej odczytów czekających na pulę czytelników.
pub const DB_READER_QUEUE_CAPACITY: usize = 64;
/// Liczba połączeń tylko do odczytu bazy plikowej (roadmapa: 2–4).
pub const DB_READER_CONNECTIONS: usize = 2;
/// Najdłuższe czekanie `*_blocking` na miejsce w kolejce.
pub const DB_ENQUEUE_TIMEOUT: Duration = Duration::from_secs(5);
/// Najdłuższe czekanie `*_blocking` na start zadania; potem zadanie jest anulowane.
pub const DB_START_TIMEOUT: Duration = Duration::from_secs(30);
/// Najdłuższe czekanie na zadania w toku przed podmianą pliku bazy.
pub const DB_SWAP_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Czekanie na zadania w toku przy zamknięciu.
pub const DB_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// Nazwa wątku pisarza.
pub const DB_WRITER_THREAD_NAME: &str = "db-writer";
/// Przedrostek nazw wątków puli czytelników (`db-reader-0`, `db-reader-1`, …).
pub const DB_READER_THREAD_PREFIX: &str = "db-reader-";

/// Błąd operacji wykonywanej przez [`DbHandle`].
#[derive(Debug)]
pub enum DbError {
    /// Błąd SQLite zwrócony przez operację.
    Sqlite(rusqlite::Error),
    /// Kolejka pełna albo zadanie nie wystartowało w wyznaczonym czasie.
    Busy,
    /// Uchwyt zamknięty (`shutdown`).
    Closed,
    /// Trwa podmiana pliku bazy albo baza jest wstrzymana po niej.
    Suspended,
    /// Operacja spanikowała; transakcja została wycofana, wątek działa dalej.
    Panicked(String),
    /// Wywołanie z wątku `db-*` (zagnieżdżenie zakleszczyłoby wątek).
    Reentrant,
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "{e}"),
            Self::Busy => write!(f, "the log database is busy, try again"),
            Self::Closed => write!(f, "the log database is closed"),
            Self::Suspended => write!(f, "the log database file is being replaced"),
            Self::Panicked(detail) => write!(f, "a log database operation panicked: {detail}"),
            Self::Reentrant => write!(f, "nested log database call from a database thread"),
        }
    }
}

impl std::error::Error for DbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

/// Wynik operacji [`DbHandle`].
pub type DbResult<T> = Result<T, DbError>;

/// Wynik odczytu wewnątrz zadania [`DbHandle::read_blocking`].
pub type ReadResult<T> = rusqlite::Result<T>;

/// Stan uchwytu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbMode {
    /// Przyjmuje zadania.
    Running,
    /// Trwa podmiana pliku ([`SwapGuard`] żyje).
    Suspended,
    /// Wstrzymany po podmianie (nieudane ponowne otwarcie, D-10); [`DbHandle::resume`] wznawia.
    Halted,
    /// Zamknięty na stałe.
    Closed,
}

const TICKET_QUEUED: u8 = 0;
const TICKET_RUNNING: u8 = 1;
const TICKET_CANCELLED: u8 = 2;

thread_local! {
    static IN_DB_WORKER: Cell<bool> = const { Cell::new(false) };
}

fn in_db_worker() -> bool {
    IN_DB_WORKER.with(Cell::get)
}

/// Kontekst wykonania zadania.
enum Exec<'a> {
    Writer(&'a Mutex<LogDatabase>),
    Reader(Result<&'a LogDatabase, DbError>),
    Reject(DbError),
}

type Job = Box<dyn FnOnce(Exec<'_>) + Send>;

enum Reply<T> {
    Blocking(SyncSender<DbResult<T>>),
    Async(tokio::sync::oneshot::Sender<DbResult<T>>),
}

impl<T> Reply<T> {
    fn send(self, result: DbResult<T>) {
        match self {
            Self::Blocking(tx) => {
                let _ = tx.send(result);
            }
            Self::Async(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Queue {
    Write,
    Read,
}

struct State {
    mode: DbMode,
    writer_jobs: VecDeque<Job>,
    reader_jobs: VecDeque<Job>,
    in_flight: usize,
    /// Plik bazy dla puli; `None` = baza w RAM (odczyty do pisarza).
    reader_path: Option<PathBuf>,
    /// Pula działa w bieżącym pokoleniu (po podmianie pliku powstaje od nowa).
    readers_open: bool,
    /// Pokolenie puli (`10B.1a`, `A-MED-04`): rośnie przy każdym zamknięciu puli; wątek
    /// czytelnika starszego pokolenia (np. zajęty w chwili przerwanej podmiany pliku) kończy
    /// pracę zamiast działać obok nowej puli.
    reader_generation: u64,
    writer_thread: Option<JoinHandle<()>>,
    reader_threads: Vec<JoinHandle<()>>,
}

/// Limity czasu (produkcyjnie stałe `DB_*_TIMEOUT`; krótsze tylko w testach).
#[derive(Clone, Copy)]
struct Timeouts {
    enqueue: Duration,
    start: Duration,
}

struct Shared {
    writer: Arc<Mutex<LogDatabase>>,
    /// Rozgłaszanie `QsoDelta` po `COMMIT` pisarza (`v1.5.0` #6).
    hub: Arc<super::delta::DeltaHub>,
    timeouts: Timeouts,
    state: Mutex<State>,
    /// Nowe zadanie albo zmiana stanu dla wątków.
    work: Condvar,
    /// Zwolnione miejsce w kolejce.
    space: Condvar,
    /// Zakończone zadanie (licznik `in_flight` zmalał).
    idle: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reader_path(&self) -> Option<PathBuf> {
        self.writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .file_path()
    }

    fn finish_job(&self) {
        let mut state = self.lock();
        state.in_flight -= 1;
        drop(state);
        self.idle.notify_all();
    }

    /// Strażnik zakończenia zadania (`10B.1a`, `A-MED-03`): `in_flight` maleje i `idle` budzi
    /// czekających także wtedy, gdy zadanie spanikuje poza `catch_unwind`.
    fn job_guard(self: &Arc<Self>) -> JobGuard<'_> {
        JobGuard { shared: self }
    }

    /// Ustawia tryb i odrzuca zadania z kolejek; zwraca odrzucone zadania i uchwyty puli
    /// (do wykonania i dołączenia poza blokadą).
    fn drain(state: &mut State, mode: DbMode) -> (Vec<Job>, Vec<JoinHandle<()>>) {
        state.mode = mode;
        let mut rejected: Vec<Job> = state.writer_jobs.drain(..).collect();
        rejected.extend(state.reader_jobs.drain(..));
        state.readers_open = false;
        state.reader_generation = state.reader_generation.wrapping_add(1);
        (rejected, std::mem::take(&mut state.reader_threads))
    }

    fn wait_idle<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        timeout: Duration,
    ) -> (MutexGuard<'a, State>, bool) {
        let deadline = Instant::now() + timeout;
        while state.in_flight > 0 {
            let now = Instant::now();
            if now >= deadline {
                return (state, false);
            }
            state = self
                .idle
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        (state, true)
    }
}

struct JobGuard<'a> {
    shared: &'a Arc<Shared>,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        self.shared.finish_job();
    }
}

/// Wykonuje zadanie wątku bazy; panika poza `catch_unwind` zadania (np. w odpowiedzi) jest
/// logowana, a wątek pracuje dalej (`10B.1a`, `A-MED-03`). Wywołujący dostaje wtedy
/// rozłączony kanał odpowiedzi (`DbError::Closed`).
fn run_job(job: Job, exec: Exec<'_>) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| job(exec))) {
        log::error!("log database job panicked: {}", panic_text(&*payload));
    }
}

fn reject(jobs: Vec<Job>, error: impl Fn() -> DbError) {
    for job in jobs {
        job(Exec::Reject(error()));
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

/// Wykonuje zadanie pisarza; zwraca wynik i zatwierdzone delty, które wywołujący publikuje
/// dopiero po zwolnieniu blokady połączenia (#6b).
fn run_write<T>(
    db: &mut LogDatabase,
    f: impl FnOnce(&mut LogDatabase) -> rusqlite::Result<T>,
) -> (DbResult<T>, CommittedDeltas) {
    db.set_defer_publish(true);
    let outcome = catch_unwind(AssertUnwindSafe(|| f(&mut *db)));
    db.set_defer_publish(false);
    match outcome {
        // `v1.5.0` #6: delty zapisów z transakcji zadania — po jej `COMMIT`.
        Ok(result) => (result.map_err(DbError::Sqlite), db.take_committed_deltas()),
        Err(payload) => {
            db.roll_back_open_transaction();
            log::error!("log database operation panicked: {}", panic_text(&*payload));
            // Własne `COMMIT` sprzed paniki są trwałe; wycofane zapisy przepadają.
            (
                Err(DbError::Panicked(panic_text(&*payload))),
                db.take_committed_deltas(),
            )
        }
    }
}

fn run_read<T>(
    db: &LogDatabase,
    f: impl FnOnce(&LogDatabase) -> rusqlite::Result<T>,
) -> DbResult<T> {
    match catch_unwind(AssertUnwindSafe(|| f(db))) {
        Ok(result) => result.map_err(DbError::Sqlite),
        Err(payload) => {
            db.roll_back_open_transaction();
            log::error!("log database read panicked: {}", panic_text(&*payload));
            Err(DbError::Panicked(panic_text(&*payload)))
        }
    }
}

fn write_job<T, F>(f: F, ticket: Arc<AtomicU8>, reply: Reply<T>) -> Job
where
    T: Send + 'static,
    F: FnOnce(&mut LogDatabase) -> rusqlite::Result<T> + Send + 'static,
{
    Box::new(move |exec: Exec<'_>| match exec {
        Exec::Writer(slot) => {
            let mut db = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if ticket
                .compare_exchange(
                    TICKET_QUEUED,
                    TICKET_RUNNING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return;
            }
            let (result, deltas) = run_write(&mut db, f);
            // #6b: blokada połączenia zwolniona przed publikacją delt (odbiorcy biorą
            // własne blokady, np. silnika dyplomów) i przed odpowiedzią — po powrocie
            // `write*` blokada pisarza jest wolna. Publikacja nadal w wątku `db-writer`,
            // w kolejności commitów i przed odpowiedzią do wywołującego.
            drop(db);
            deltas.publish();
            reply.send(result);
        }
        Exec::Reader(_) => reply.send(Err(DbError::Suspended)),
        Exec::Reject(e) => reply.send(Err(e)),
    })
}

fn read_job<T, F>(f: F, ticket: Arc<AtomicU8>, reply: Reply<T>) -> Job
where
    T: Send + 'static,
    F: FnOnce(&LogDatabase) -> rusqlite::Result<T> + Send + 'static,
{
    Box::new(move |exec: Exec<'_>| {
        let start = || {
            ticket
                .compare_exchange(
                    TICKET_QUEUED,
                    TICKET_RUNNING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
        };
        match exec {
            Exec::Writer(slot) => {
                let db = slot.lock().unwrap_or_else(PoisonError::into_inner);
                if start() {
                    let result = run_read(&db, f);
                    // #6b: odpowiedź dopiero po zwolnieniu blokady pisarza.
                    drop(db);
                    reply.send(result);
                }
            }
            Exec::Reader(Ok(db)) => {
                if start() {
                    reply.send(run_read(db, f));
                }
            }
            Exec::Reader(Err(e)) | Exec::Reject(e) => reply.send(Err(e)),
        }
    })
}

/// Czeka na wynik wywołania blokującego; zadanie, które nie wystartowało w
/// [`DB_START_TIMEOUT`], jest anulowane i nigdy się nie wykona.
fn wait_blocking<T>(
    rx: &std::sync::mpsc::Receiver<DbResult<T>>,
    ticket: &AtomicU8,
    start_timeout: Duration,
) -> DbResult<T> {
    match rx.recv_timeout(start_timeout) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => {
            if ticket
                .compare_exchange(
                    TICKET_QUEUED,
                    TICKET_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                log::warn!("log database operation did not start in time and was cancelled");
                return Err(DbError::Busy);
            }
            rx.recv().unwrap_or(Err(DbError::Closed))
        }
        Err(RecvTimeoutError::Disconnected) => Err(DbError::Closed),
    }
}

fn writer_loop(shared: &Arc<Shared>) {
    IN_DB_WORKER.with(|flag| flag.set(true));
    loop {
        let job = {
            let mut state = shared.lock();
            loop {
                if let Some(job) = state.writer_jobs.pop_front() {
                    state.in_flight += 1;
                    break job;
                }
                if state.mode == DbMode::Closed {
                    return;
                }
                state = shared
                    .work
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        shared.space.notify_all();
        let _done = shared.job_guard();
        run_job(job, Exec::Writer(shared.writer.as_ref()));
    }
}

fn reader_loop(shared: &Arc<Shared>, generation: u64) {
    IN_DB_WORKER.with(|flag| flag.set(true));
    let mut conn: Option<LogDatabase> = None;
    loop {
        let (job, path) = {
            let mut state = shared.lock();
            loop {
                if !state.readers_open
                    || state.reader_generation != generation
                    || state.mode == DbMode::Closed
                {
                    return;
                }
                if let Some(job) = state.reader_jobs.pop_front() {
                    state.in_flight += 1;
                    break (job, state.reader_path.clone());
                }
                state = shared
                    .work
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        shared.space.notify_all();
        let _done = shared.job_guard();
        if conn.is_none() {
            match path.as_deref().map(LogDatabase::open_reader) {
                Some(Ok(mut opened)) => {
                    opened.open_calls = shared.hub.open_calls().clone();
                    conn = Some(opened);
                }
                Some(Err(e)) => {
                    run_job(job, Exec::Reader(Err(DbError::Sqlite(e))));
                    continue;
                }
                None => {
                    run_job(job, Exec::Reject(DbError::Suspended));
                    continue;
                }
            }
        }
        if let Some(db) = conn.as_ref() {
            run_job(job, Exec::Reader(Ok(db)));
        }
    }
}

/// Zamyka uchwyt, gdy znika ostatni klon [`DbHandle`] (wątki trzymają tylko `Shared`).
struct Owner {
    shared: Arc<Shared>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        shutdown_shared(&self.shared, DB_SHUTDOWN_TIMEOUT);
    }
}

fn shutdown_shared(shared: &Arc<Shared>, timeout: Duration) -> bool {
    let mut state = shared.lock();
    let (rejected, mut threads) = Shared::drain(&mut state, DbMode::Closed);
    threads.extend(state.writer_thread.take());
    drop(state);
    shared.work.notify_all();
    shared.space.notify_all();
    reject(rejected, || DbError::Closed);
    if in_db_worker() {
        // Wątek bazy nie może dołączyć sam siebie; pozostałe zakończą się same.
        return false;
    }
    let (state, idle) = shared.wait_idle(shared.lock(), timeout);
    drop(state);
    if !idle {
        log::warn!("log database shutdown: an operation is still running, threads detached");
        return false;
    }
    for thread in threads {
        let _ = thread.join();
    }
    // `10B.1a` (`A-HIGH-02`): produkcyjna retencja `qso_history` (O9) na połączeniu piszącym
    // w budżecie `HISTORY_PRUNE_CLOSE_BUDGET` (mieści się w `DB_SHUTDOWN_TIMEOUT`); zajęte
    // połączenie jest pomijane zamiast czekania, jak przy `PRAGMA optimize`.
    match shared.writer.try_lock() {
        Ok(db) => {
            db.prune_history_before_close();
        }
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            poisoned.into_inner().prune_history_before_close();
        }
        Err(std::sync::TryLockError::WouldBlock) => {
            log::warn!("log database shutdown: the writer is busy, history retention skipped");
        }
    }
    // O12: ograniczony `PRAGMA optimize` na połączeniu piszącym (nigdy na `query_only`); zajęte
    // połączenie (GUI w trakcie operacji) jest pomijane zamiast czekania.
    match shared.writer.try_lock() {
        Ok(db) => db.optimize_before_close(),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            poisoned.into_inner().optimize_before_close();
        }
        Err(std::sync::TryLockError::WouldBlock) => {
            log::warn!("log database shutdown: the writer is busy, PRAGMA optimize skipped");
        }
    }
    true
}

/// Uchwyt bazy dziennika: jedyny pisarz i pula czytelników. Klonowanie jest tanie.
#[derive(Clone)]
pub struct DbHandle {
    shared: Arc<Shared>,
    _owner: Arc<Owner>,
}

impl std::fmt::Debug for DbHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbHandle")
            .field("mode", &self.mode())
            .finish()
    }
}

impl DbHandle {
    /// Tworzy uchwyt dla jedynego połączenia piszącego. Wątki powstają leniwie (§8.1 p. 3);
    /// plik bazy dla puli czytelników jest odczytywany z połączenia (`None` dla RAM).
    pub fn new(writer: Arc<Mutex<LogDatabase>>) -> Self {
        Self::with_timeouts(
            writer,
            Timeouts {
                enqueue: DB_ENQUEUE_TIMEOUT,
                start: DB_START_TIMEOUT,
            },
        )
    }

    fn with_timeouts(writer: Arc<Mutex<LogDatabase>>, timeouts: Timeouts) -> Self {
        let hub = Arc::new(super::delta::DeltaHub::default());
        let reader_path = {
            let mut db = writer.lock().unwrap_or_else(PoisonError::into_inner);
            db.attach_delta_hub(Arc::clone(&hub));
            db.file_path()
        };
        let shared = Arc::new(Shared {
            writer,
            hub,
            timeouts,
            state: Mutex::new(State {
                mode: DbMode::Running,
                writer_jobs: VecDeque::new(),
                reader_jobs: VecDeque::new(),
                in_flight: 0,
                reader_path,
                readers_open: false,
                reader_generation: 0,
                writer_thread: None,
                reader_threads: Vec::new(),
            }),
            work: Condvar::new(),
            space: Condvar::new(),
            idle: Condvar::new(),
        });
        let owner = Arc::new(Owner {
            shared: Arc::clone(&shared),
        });
        Self {
            shared,
            _owner: owner,
        }
    }

    /// Uchwyt z krótszymi limitami czasu (testy przepełnienia i anulowania).
    #[cfg(test)]
    pub(crate) fn new_with_test_timeouts(
        writer: Arc<Mutex<LogDatabase>>,
        enqueue: Duration,
        start: Duration,
    ) -> Self {
        Self::with_timeouts(writer, Timeouts { enqueue, start })
    }

    /// Uchwyt bez puli czytelników: odczyty idą do pisarza. Testy modelowe „starej binarki”
    /// (D-10), które importują do bazy o starszym schemacie — czytelnik puli odrzuca każdy
    /// schemat inny niż bieżący.
    #[cfg(test)]
    pub(crate) fn new_without_pool(writer: Arc<Mutex<LogDatabase>>) -> Self {
        let handle = Self::new(writer);
        handle.shared.lock().reader_path = None;
        handle
    }

    /// Liczba zadań czekających w kolejce pisarza (testy).
    #[cfg(test)]
    pub(crate) fn queued_writes(&self) -> usize {
        self.shared.lock().writer_jobs.len()
    }

    /// Rozgłaszanie `QsoDelta` pisarza (`v1.5.0` #6). Po zamianie połączenia piszącego (np.
    /// przywrócenie kopii) nowe połączenie trzeba dopiąć: `LogDatabase::attach_delta_hub`.
    #[must_use]
    pub fn delta_hub(&self) -> Arc<super::delta::DeltaHub> {
        Arc::clone(&self.shared.hub)
    }

    /// Dzienniki, których znak nie jest pewny; widzą je wszystkie połączenia tego uchwytu.
    #[must_use]
    pub fn open_calls(&self) -> crate::core::open_calls::OpenCalls {
        self.shared.hub.open_calls().clone()
    }

    /// Jedyne połączenie piszące. Model przejściowy (O1): wyłącznie dla GUI i testów — `api`,
    /// `sync` i `core::ingest` korzystają tylko z kolejek (strażnik architektury).
    #[must_use]
    pub fn legacy_writer(&self) -> &Arc<Mutex<LogDatabase>> {
        &self.shared.writer
    }

    /// Bieżący stan uchwytu.
    #[must_use]
    pub fn mode(&self) -> DbMode {
        self.shared.lock().mode
    }

    /// Liczba działających wątków puli czytelników.
    #[must_use]
    pub fn reader_threads(&self) -> usize {
        self.shared
            .lock()
            .reader_threads
            .iter()
            .filter(|t| !t.is_finished())
            .count()
    }

    /// Czy działa wątek pisarza.
    #[must_use]
    pub fn writer_started(&self) -> bool {
        self.shared
            .lock()
            .writer_thread
            .as_ref()
            .is_some_and(|t| !t.is_finished())
    }

    fn ensure_writer(&self, state: &mut State) -> DbResult<()> {
        // `10B.1a` (`A-MED-03`): zakończony wątek pisarza (nie powinien się zdarzyć — zadania
        // i odbiorcy delt są pod `catch_unwind`) jest zastępowany nowym zamiast kolejki bez
        // konsumenta.
        if state
            .writer_thread
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
        {
            let shared = Arc::clone(&self.shared);
            let thread = std::thread::Builder::new()
                .name(DB_WRITER_THREAD_NAME.to_string())
                .spawn(move || writer_loop(&shared))
                .map_err(|e| {
                    DbError::Panicked(format!("cannot start {DB_WRITER_THREAD_NAME}: {e}"))
                })?;
            state.writer_thread = Some(thread);
        }
        Ok(())
    }

    /// Uruchamia pulę czytelników bieżącego pokolenia. `10B.1a` (`A-MED-04`): `readers_open`
    /// staje się `true` dopiero po uruchomieniu co najmniej jednego wątku (nowe wątki czekają
    /// na blokadę stanu trzymaną przez wywołującego); bez żadnego wątku pula zostaje zamknięta
    /// i odczyt dostaje błąd zamiast kolejki bez konsumenta.
    fn ensure_readers(&self, state: &mut State) -> DbResult<()> {
        if state.readers_open {
            return Ok(());
        }
        // Uchwyty zakończonych wątków poprzednich pokoleń nie są już potrzebne.
        state.reader_threads.retain(|t| !t.is_finished());
        let generation = state.reader_generation;
        let mut started = 0usize;
        let mut last_error = None;
        for n in 0..DB_READER_CONNECTIONS {
            let shared = Arc::clone(&self.shared);
            match spawn_reader(n, move || reader_loop(&shared, generation)) {
                Ok(thread) => {
                    state.reader_threads.push(thread);
                    started += 1;
                }
                Err(e) => {
                    log::error!("cannot start database reader {n}: {e}");
                    last_error = Some(e);
                }
            }
        }
        if started == 0 {
            let detail = last_error.map_or_else(|| "no reader".to_string(), |e| e.to_string());
            return Err(DbError::Panicked(format!(
                "cannot start a database reader: {detail}"
            )));
        }
        state.readers_open = true;
        Ok(())
    }

    /// Dodaje zadanie do kolejki. `wait = None` (async): pełna kolejka to od razu `Busy`.
    fn submit(&self, queue: Queue, job: Job, wait: Option<Duration>) -> DbResult<()> {
        if in_db_worker() {
            return Err(DbError::Reentrant);
        }
        let deadline = wait.map(|w| Instant::now() + w);
        let mut state = self.shared.lock();
        loop {
            match state.mode {
                DbMode::Running => {}
                DbMode::Suspended | DbMode::Halted => return Err(DbError::Suspended),
                DbMode::Closed => return Err(DbError::Closed),
            }
            let to_pool = queue == Queue::Read && state.reader_path.is_some();
            let (len, cap) = if to_pool {
                (state.reader_jobs.len(), DB_READER_QUEUE_CAPACITY)
            } else {
                (state.writer_jobs.len(), DB_WRITER_QUEUE_CAPACITY)
            };
            if len < cap {
                if to_pool {
                    self.ensure_readers(&mut state)?;
                    state.reader_jobs.push_back(job);
                } else {
                    self.ensure_writer(&mut state)?;
                    state.writer_jobs.push_back(job);
                }
                drop(state);
                self.shared.work.notify_all();
                return Ok(());
            }
            let Some(deadline) = deadline else {
                return Err(DbError::Busy);
            };
            let now = Instant::now();
            if now >= deadline {
                return Err(DbError::Busy);
            }
            state = self
                .shared
                .space
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Zapis na jedynym połączeniu piszącym — z wątku systemowego (nie z workera Tokio).
    pub fn write_blocking<T, F>(&self, f: F) -> DbResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut LogDatabase) -> rusqlite::Result<T> + Send + 'static,
    {
        let ticket = Arc::new(AtomicU8::new(TICKET_QUEUED));
        let (tx, rx) = sync_channel(1);
        let job = write_job(f, Arc::clone(&ticket), Reply::Blocking(tx));
        let timeouts = self.shared.timeouts;
        self.submit(Queue::Write, job, Some(timeouts.enqueue))?;
        wait_blocking(&rx, &ticket, timeouts.start)
    }

    /// Odczyt z puli (baza plikowa) albo u pisarza (RAM) — z wątku systemowego.
    pub fn read_blocking<T, F>(&self, f: F) -> DbResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&LogDatabase) -> rusqlite::Result<T> + Send + 'static,
    {
        let ticket = Arc::new(AtomicU8::new(TICKET_QUEUED));
        let (tx, rx) = sync_channel(1);
        let job = read_job(f, Arc::clone(&ticket), Reply::Blocking(tx));
        let timeouts = self.shared.timeouts;
        self.submit(Queue::Read, job, Some(timeouts.enqueue))?;
        wait_blocking(&rx, &ticket, timeouts.start)
    }

    /// Zapis dla kodu `async` (axum, sync): pełna kolejka to od razu [`DbError::Busy`].
    pub async fn write<T, F>(&self, f: F) -> DbResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut LogDatabase) -> rusqlite::Result<T> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job = write_job(f, Arc::new(AtomicU8::new(TICKET_QUEUED)), Reply::Async(tx));
        self.submit(Queue::Write, job, None)?;
        rx.await.unwrap_or(Err(DbError::Closed))
    }

    /// Odczyt dla kodu `async`: pełna kolejka to od razu [`DbError::Busy`].
    pub async fn read<T, F>(&self, f: F) -> DbResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&LogDatabase) -> rusqlite::Result<T> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job = read_job(f, Arc::new(AtomicU8::new(TICKET_QUEUED)), Reply::Async(tx));
        self.submit(Queue::Read, job, None)?;
        rx.await.unwrap_or(Err(DbError::Closed))
    }

    /// Przygotowuje podmianę pliku bazy: wstrzymuje przyjmowanie zadań, odrzuca zadania z
    /// kolejek ([`DbError::Suspended`]), czeka najwyżej `timeout` na zadania w toku i zamyka
    /// całą pulę czytelników. Zadanie w toku dłuższe niż `timeout` przerywa operację
    /// ([`DbError::Busy`]) bez żadnej zmiany stanu bazy.
    ///
    /// Wywołujący nie może trzymać blokady [`Self::legacy_writer`] (zadanie w toku mogłoby na
    /// nią czekać).
    pub fn suspend_for_file_swap(&self, timeout: Duration) -> DbResult<SwapGuard> {
        if in_db_worker() {
            return Err(DbError::Reentrant);
        }
        let mut state = self.shared.lock();
        let previous = state.mode;
        match previous {
            DbMode::Running | DbMode::Halted => {}
            DbMode::Suspended => return Err(DbError::Busy),
            DbMode::Closed => return Err(DbError::Closed),
        }
        let (rejected, readers) = Shared::drain(&mut state, DbMode::Suspended);
        let (mut state, idle) = self.shared.wait_idle(state, timeout);
        if !idle {
            state.mode = previous;
            state.reader_threads.extend(readers);
            // Pula wraca leniwie przy następnym odczycie; istniejące wątki kończą się same.
            drop(state);
            self.shared.work.notify_all();
            reject(rejected, || DbError::Suspended);
            return Err(DbError::Busy);
        }
        drop(state);
        self.shared.work.notify_all();
        self.shared.space.notify_all();
        reject(rejected, || DbError::Suspended);
        for reader in readers {
            let _ = reader.join();
        }
        Ok(SwapGuard {
            shared: Arc::clone(&self.shared),
            decided: false,
        })
    }

    /// Wznawia uchwyt wstrzymany po podmianie pliku ([`DbMode::Halted`]), np. po udanym
    /// ponownym otwarciu bazy albo przejściu do pracy w RAM. Plik puli jest odczytywany z
    /// bieżącego połączenia piszącego (wywołujący nie trzyma jego blokady).
    pub fn resume(&self) -> DbResult<()> {
        resume_shared(&self.shared)
    }

    /// Czeka najwyżej `timeout`, aż kolejki będą puste i żadne zadanie nie będzie w toku
    /// (`v1.5.0` #6c, O4a: izolacja scenariuszy pomiaru od zadań tła poprzednich). Zwraca
    /// `false`, gdy uchwyt nie ucichł w czasie. Nie wstrzymuje przyjmowania nowych zadań.
    pub fn wait_quiescent(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        loop {
            if state.in_flight == 0 && state.writer_jobs.is_empty() && state.reader_jobs.is_empty()
            {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            // `idle` budzi każde zakończone zadanie; krótki krok łapie też zadania z kolejki.
            let step = (deadline - now).min(Duration::from_millis(10));
            state = self
                .shared
                .idle
                .wait_timeout(state, step)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Zamyka uchwyt: odrzuca zadania z kolejek, czeka najwyżej `timeout` na zadania w toku
    /// i dołącza wątki. Zwraca `true` przy czystym zamknięciu. Idempotentne.
    pub fn shutdown(&self, timeout: Duration) -> bool {
        shutdown_shared(&self.shared, timeout)
    }
}

#[cfg(test)]
thread_local! {
    /// Testy (`A-MED-04`): wymuszony błąd uruchomienia wątku czytelnika w tym wątku.
    static FAIL_READER_SPAWN: Cell<bool> = const { Cell::new(false) };
}

/// Testy (`A-MED-04`): od teraz uruchamianie czytelników w bieżącym wątku zawodzi (`true`).
#[cfg(test)]
pub(crate) fn fail_reader_spawn_for_tests(fail: bool) {
    FAIL_READER_SPAWN.with(|flag| flag.set(fail));
}

fn spawn_reader(n: usize, body: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    #[cfg(test)]
    if FAIL_READER_SPAWN.with(Cell::get) {
        return Err(std::io::Error::other("injected reader spawn failure"));
    }
    std::thread::Builder::new()
        .name(format!("{DB_READER_THREAD_PREFIX}{n}"))
        .spawn(body)
}

fn resume_shared(shared: &Arc<Shared>) -> DbResult<()> {
    let path = shared.reader_path();
    let mut state = shared.lock();
    match state.mode {
        DbMode::Closed => Err(DbError::Closed),
        DbMode::Running => Ok(()),
        DbMode::Suspended | DbMode::Halted => {
            state.mode = DbMode::Running;
            state.reader_path = path;
            state.readers_open = false;
            state.reader_generation = state.reader_generation.wrapping_add(1);
            Ok(())
        }
    }
}

/// Wstrzymanie uchwytu na czas podmiany pliku bazy ([`DbHandle::suspend_for_file_swap`]).
///
/// Decyzję podejmuje jawnie [`Self::resume`] (pula wraca leniwie dla bieżącego pliku),
/// [`Self::halt`] albo [`Self::close_permanently`]. Upuszczenie bez decyzji (błąd pośredni,
/// panika) przechodzi w bezpieczny stan [`DbMode::Halted`]: zadania są odrzucane, żaden wątek
/// nie czeka, a [`DbHandle::resume`] może później wznowić pracę.
#[must_use = "decide with resume(), halt() or close_permanently()"]
pub struct SwapGuard {
    shared: Arc<Shared>,
    decided: bool,
}

impl SwapGuard {
    /// Podmiana zakończona: uchwyt znowu przyjmuje zadania na bieżącym pliku.
    pub fn resume(mut self) -> DbResult<()> {
        self.decided = true;
        resume_shared(&self.shared)
    }

    /// Ponowne otwarcie bazy nie powiodło się: zadania są odrzucane do czasu decyzji
    /// operatora ([`DbHandle::resume`]).
    pub fn halt(mut self) {
        self.decided = true;
        set_halted(&self.shared);
    }

    /// D-10: baza wróciła do schematu poprzedniej wersji, program można tylko zamknąć.
    pub fn close_permanently(mut self) {
        self.decided = true;
        set_halted(&self.shared);
    }
}

fn set_halted(shared: &Shared) {
    let mut state = shared.lock();
    if state.mode != DbMode::Closed {
        state.mode = DbMode::Halted;
    }
}

impl Drop for SwapGuard {
    fn drop(&mut self) {
        if !self.decided {
            log::warn!("log database file swap ended without a decision; the handle is halted");
            set_halted(&self.shared);
        }
    }
}

#[cfg(test)]
mod tests;
