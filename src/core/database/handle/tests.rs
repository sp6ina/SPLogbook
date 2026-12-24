// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy `DbHandle` (v1.5.0 #3): wyłącznie `tempdir` i `:memory:`.

use super::*;
use crate::core::backup::{BackupManager, PreviousDatabase};
use crate::core::qso::QsoRecord;
use std::sync::mpsc::channel;

fn qso(call: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, "20m", "CW");
    q.qso_date = "20261210".to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q
}

fn file_handle(dir: &std::path::Path) -> (DbHandle, PathBuf) {
    let path = dir.join("log.db");
    let db = LogDatabase::open(&path).expect("open log");
    db.insert_qso(&qso("SP1AAA")).expect("seed");
    (DbHandle::new(Arc::new(Mutex::new(db))), path)
}

fn memory_handle() -> DbHandle {
    DbHandle::new(Arc::new(Mutex::new(
        LogDatabase::open_in_memory().expect("memory log"),
    )))
}

fn count(handle: &DbHandle) -> usize {
    handle.read_blocking(LogDatabase::count_all).expect("count")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn sidecar(path: &std::path::Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

#[test]
fn v150_db_handle_writes_and_reads_in_wal_with_a_lazy_reader_pool() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _) = file_handle(dir.path());
    assert!(!handle.writer_started(), "no worker before the first call");
    assert_eq!(handle.reader_threads(), 0);

    let id = handle
        .write_blocking(|db| db.insert_qso(&qso("SP2BBB")))
        .unwrap();
    assert!(id > 0);
    assert!(handle.writer_started());
    assert_eq!(handle.reader_threads(), 0, "writes do not start the pool");

    assert_eq!(count(&handle), 2, "a reader sees the committed write");
    assert_eq!(handle.reader_threads(), DB_READER_CONNECTIONS);
    let names: Vec<String> = (0..DB_READER_CONNECTIONS)
        .map(|n| format!("{DB_READER_THREAD_PREFIX}{n}"))
        .collect();
    assert_eq!(names, ["db-reader-0", "db-reader-1"]);
}

#[test]
fn v150_db_handle_long_read_does_not_block_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _) = file_handle(dir.path());
    let reader = handle.clone();
    let (started_tx, started_rx) = channel();
    let long_read = std::thread::spawn(move || {
        reader.read_blocking(move |db| {
            let tx = db.raw_conn().unchecked_transaction()?;
            let before = db.count_all()?;
            started_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(600));
            let after = db.count_all()?;
            tx.commit()?;
            Ok((before, after))
        })
    });
    started_rx.recv().unwrap();
    let started = Instant::now();
    handle
        .write_blocking(|db| db.insert_qso(&qso("SP3CCC")))
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "the write waited for the long read: {:?}",
        started.elapsed()
    );
    let (before, after) = long_read.join().unwrap().unwrap();
    assert_eq!((before, after), (1, 1), "the read keeps its WAL snapshot");
    assert_eq!(count(&handle), 2);
}

#[test]
fn v150_db_handle_readers_reject_writes_and_foreign_schemas() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, path) = file_handle(dir.path());
    let refused = handle.read_blocking(|db| db.insert_qso(&qso("SP4DDD")));
    assert!(
        matches!(refused, Err(DbError::Sqlite(_))),
        "query_only reader: {refused:?}"
    );
    assert_eq!(count(&handle), 1);

    let old = dir.path().join("old.db");
    {
        let db = LogDatabase::open(&old).unwrap();
        LogDatabase::rollback_migration_12(db.raw_conn()).unwrap();
    }
    let err = LogDatabase::open_reader(&old).err().expect("older schema");
    assert!(err.to_string().contains("v11"), "{err}");
    assert!(LogDatabase::open_reader(&path).is_ok());
}

#[test]
fn v150_db_handle_memory_log_routes_reads_to_the_writer() {
    let handle = memory_handle();
    handle
        .write_blocking(|db| db.insert_qso(&qso("SP5EEE")))
        .unwrap();
    assert_eq!(count(&handle), 1);
    assert_eq!(handle.reader_threads(), 0, "no pool for :memory:");
    assert!(handle.writer_started());

    let rt = runtime();
    let n = rt
        .block_on(handle.read(LogDatabase::count_all))
        .expect("async read");
    assert_eq!(n, 1);
    let id = rt
        .block_on(handle.write(|db| db.insert_qso(&qso("SP6FFF"))))
        .expect("async write");
    assert!(id > 0);
}

#[test]
fn v150_db_handle_full_queue_is_busy_for_async_and_bounded_for_blocking() {
    let handle = DbHandle::new_with_test_timeouts(
        Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        Duration::from_millis(300),
        Duration::from_secs(30),
    );
    let (release_tx, release_rx) = channel::<()>();
    let (busy_tx, busy_rx) = channel();
    let blocker = {
        let handle = handle.clone();
        std::thread::spawn(move || {
            handle.write_blocking(move |_| {
                busy_tx.send(()).unwrap();
                release_rx.recv().ok();
                Ok(())
            })
        })
    };
    busy_rx.recv().unwrap();
    let rt = runtime();
    let mut queued = Vec::new();
    for n in 0..DB_WRITER_QUEUE_CAPACITY {
        let handle = handle.clone();
        queued.push(std::thread::spawn(move || {
            handle.write_blocking(move |db| db.insert_qso(&qso(&format!("SP7G{n:02}"))))
        }));
    }
    while handle.queued_writes() < DB_WRITER_QUEUE_CAPACITY {
        std::thread::sleep(Duration::from_millis(5));
    }

    let started = Instant::now();
    let refused = rt.block_on(handle.write(|_| Ok(())));
    assert!(matches!(refused, Err(DbError::Busy)), "{refused:?}");
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "async never waits"
    );

    let started = Instant::now();
    let refused = handle.write_blocking(|_| Ok(()));
    assert!(matches!(refused, Err(DbError::Busy)), "{refused:?}");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(250) && waited < Duration::from_secs(3),
        "bounded wait: {waited:?}"
    );

    release_tx.send(()).unwrap();
    blocker.join().unwrap().unwrap();
    for job in queued {
        job.join().unwrap().unwrap();
    }
    assert_eq!(count(&handle), DB_WRITER_QUEUE_CAPACITY);
}

#[test]
fn v150_db_handle_panic_rolls_back_and_keeps_the_worker() {
    let handle = memory_handle();
    let result: DbResult<()> = handle.write_blocking(|db| {
        db.raw_conn().execute_batch("BEGIN")?;
        db.insert_qso(&qso("SP8HHH"))?;
        panic!("boom inside a transaction");
    });
    match result {
        Err(DbError::Panicked(detail)) => assert!(detail.contains("boom"), "{detail}"),
        other => panic!("expected Panicked, got {other:?}"),
    }
    assert_eq!(count(&handle), 0, "the open transaction was rolled back");
    handle
        .write_blocking(|db| db.insert_qso(&qso("SP9III")))
        .expect("the writer keeps working");
    assert_eq!(count(&handle), 1);
    assert!(
        handle
            .legacy_writer()
            .lock()
            .unwrap()
            .raw_conn()
            .is_autocommit(),
        "no transaction is left open"
    );
}

#[test]
fn v150_db_handle_nested_calls_from_a_db_thread_are_refused() {
    let handle = memory_handle();
    let nested = handle.clone();
    let inner = handle
        .write_blocking(move |_| Ok(nested.read_blocking(LogDatabase::count_all).err()))
        .unwrap();
    assert!(matches!(inner, Some(DbError::Reentrant)), "{inner:?}");
}

#[test]
fn v150_db_handle_cancels_a_write_that_cannot_start_and_never_runs_it_later() {
    let handle = DbHandle::new_with_test_timeouts(
        Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        Duration::from_secs(5),
        Duration::from_millis(200),
    );
    // Model błędu, przed którym chroni bilet: wywołujący trzyma blokadę połączenia piszącego.
    let held = handle.legacy_writer().lock().unwrap();
    let refused = handle.write_blocking(|db| db.insert_qso(&qso("SP0JJJ")));
    assert!(matches!(refused, Err(DbError::Busy)), "{refused:?}");
    drop(held);
    handle
        .write_blocking(|db| db.insert_qso(&qso("SP0KKK")))
        .unwrap();
    let calls = handle
        .read_blocking(|db| db.get_all_distinct_callsigns_for_journal("DEFAULT"))
        .unwrap();
    assert_eq!(
        calls,
        vec!["SP0KKK".to_string()],
        "the cancelled write never ran"
    );
}

#[test]
fn v150_db_handle_shutdown_joins_workers_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _) = file_handle(dir.path());
    assert_eq!(count(&handle), 1);
    assert!(handle.writer_started() || handle.reader_threads() > 0);
    assert!(handle.shutdown(Duration::from_secs(2)));
    assert_eq!(handle.mode(), DbMode::Closed);
    assert_eq!(handle.reader_threads(), 0);
    assert!(!handle.writer_started());
    assert!(matches!(
        handle.write_blocking(|_| Ok(())),
        Err(DbError::Closed)
    ));
    assert!(matches!(
        runtime().block_on(handle.read(|_| Ok(()))),
        Err(DbError::Closed)
    ));
    assert!(handle.shutdown(Duration::from_secs(1)), "idempotent");
}

#[test]
fn v150_db_handle_last_clone_drop_shuts_the_workers_down() {
    let handle = memory_handle();
    handle.write_blocking(|_| Ok(())).unwrap();
    let shared = Arc::clone(&handle.shared);
    drop(handle);
    let state = shared.lock();
    assert_eq!(state.mode, DbMode::Closed);
    assert!(state.writer_thread.is_none());
}

#[test]
fn v150_db_handle_an_open_reader_blocks_the_single_file_step_of_a_restore() {
    // Dlaczego pula musi być zamknięta przed podmianą: `journal_mode=DELETE` wymaga wyłączności.
    let dir = tempfile::tempdir().unwrap();
    let (handle, path) = file_handle(dir.path());
    assert_eq!(count(&handle), 1);
    let other = rusqlite::Connection::open(&path).unwrap();
    other.busy_timeout(Duration::from_millis(100)).unwrap();
    let with_pool = other.pragma_update_and_check(None, "journal_mode", "DELETE", |row| {
        row.get::<_, String>(0)
    });
    assert!(
        !matches!(with_pool.as_deref(), Ok("delete")),
        "an open reader must prevent leaving WAL: {with_pool:?}"
    );
}

#[test]
fn v150_db_handle_swap_closes_the_pool_restores_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, path) = file_handle(dir.path());
    let backup = BackupManager::backup_database(&path, &dir.path().join("archive")).unwrap();
    handle
        .write_blocking(|db| db.insert_qso(&qso("SP2LATE")))
        .unwrap();
    assert_eq!(count(&handle), 2);
    assert_eq!(handle.reader_threads(), DB_READER_CONNECTIONS);

    let prepared = BackupManager::prepare_restore(&backup, &path).unwrap();
    let previous = BackupManager::save_before_restore(&path, &dir.path().join("pre")).unwrap();
    assert!(matches!(previous, PreviousDatabase::Saved(_)));

    let guard = handle
        .suspend_for_file_swap(Duration::from_secs(5))
        .expect("suspend");
    assert_eq!(handle.mode(), DbMode::Suspended);
    assert_eq!(
        handle.reader_threads(),
        0,
        "every reader connection is closed"
    );
    assert!(matches!(
        handle.read_blocking(LogDatabase::count_all),
        Err(DbError::Suspended)
    ));
    {
        let mut slot = handle.legacy_writer().lock().unwrap();
        drop(std::mem::replace(
            &mut *slot,
            LogDatabase::closed_placeholder().unwrap(),
        ));
        prepared
            .commit(&previous)
            .expect("commit with the pool closed");
        assert!(!sidecar(&path, "-wal").exists());
        assert!(!sidecar(&path, "-shm").exists());
        *slot = LogDatabase::open_existing(&path).unwrap();
    }
    guard.resume().unwrap();
    assert_eq!(handle.mode(), DbMode::Running);
    assert_eq!(
        count(&handle),
        1,
        "the restored file is served by a new pool"
    );
    assert_eq!(handle.reader_threads(), DB_READER_CONNECTIONS);
}

#[test]
fn v150_db_handle_swap_waits_for_in_flight_work_and_aborts_without_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _) = file_handle(dir.path());
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel::<()>();
    let reader = handle.clone();
    let long_read = std::thread::spawn(move || {
        reader.read_blocking(move |db| {
            started_tx.send(()).unwrap();
            release_rx.recv().ok();
            db.count_all()
        })
    });
    started_rx.recv().unwrap();
    let refused = handle.suspend_for_file_swap(Duration::from_millis(200));
    assert!(matches!(refused, Err(DbError::Busy)), "{:?}", refused.err());
    assert_eq!(handle.mode(), DbMode::Running, "nothing changed");
    release_tx.send(()).unwrap();
    assert_eq!(long_read.join().unwrap().unwrap(), 1);
    assert_eq!(count(&handle), 1, "the pool comes back lazily");
}

#[test]
fn v150_db_handle_dropped_swap_guard_halts_safely_and_can_resume() {
    let handle = memory_handle();
    {
        let _guard = handle
            .suspend_for_file_swap(Duration::from_secs(1))
            .unwrap();
        // Błąd pośredni: strażnik upuszczony bez decyzji.
    }
    assert_eq!(handle.mode(), DbMode::Halted);
    assert!(matches!(
        handle.write_blocking(|_| Ok(())),
        Err(DbError::Suspended)
    ));
    handle.resume().unwrap();
    assert_eq!(handle.mode(), DbMode::Running);
    handle.write_blocking(|_| Ok(())).unwrap();

    let guard = handle
        .suspend_for_file_swap(Duration::from_secs(1))
        .unwrap();
    guard.close_permanently();
    assert_eq!(
        handle.mode(),
        DbMode::Halted,
        "D-10: the program can only close"
    );
    assert!(matches!(
        handle
            .suspend_for_file_swap(Duration::from_secs(1))
            .map(SwapGuard::halt),
        Ok(())
    ));
}

#[test]
fn v150_db_handle_swap_is_refused_twice_and_after_shutdown() {
    let handle = memory_handle();
    let guard = handle
        .suspend_for_file_swap(Duration::from_secs(1))
        .unwrap();
    assert!(matches!(
        handle.suspend_for_file_swap(Duration::from_secs(1)),
        Err(DbError::Busy)
    ));
    guard.resume().unwrap();
    assert!(handle.shutdown(Duration::from_secs(1)));
    assert!(matches!(
        handle.suspend_for_file_swap(Duration::from_secs(1)),
        Err(DbError::Closed)
    ));
}

/// #6b: odbiorca delt sprawdza, czy blokada pisarza jest wolna w chwili doręczenia.
struct LockProbe {
    writer: Arc<Mutex<LogDatabase>>,
    seen: Mutex<Vec<(i64, bool)>>,
}

impl crate::core::database::delta::DeltaSink for LockProbe {
    fn key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    fn deliver(&self, delta: &Arc<crate::core::database::delta::QsoDelta>) {
        let free = self.writer.try_lock().is_ok();
        self.seen.lock().unwrap().push((delta.seq(), free));
    }
}

fn attach_probe(handle: &DbHandle) -> Arc<LockProbe> {
    let probe = Arc::new(LockProbe {
        writer: Arc::clone(handle.legacy_writer()),
        seen: Mutex::new(Vec::new()),
    });
    handle
        .delta_hub()
        .attach(Arc::clone(&probe) as Arc<dyn crate::core::database::delta::DeltaSink>);
    probe
}

/// Unikalny QSO na rundę (`identity_key` zawiera godzinę).
fn qso_round(call: &str, n: usize) -> QsoRecord {
    let mut q = qso(call);
    q.time_on = format!("12{:02}{:02}", n / 60, n % 60);
    q
}

fn assert_writer_free(handle: &DbHandle, what: &str, n: usize) {
    assert!(
        handle.legacy_writer().try_lock().is_ok(),
        "writer mutex must be free right after {what} returns (iteration {n})"
    );
}

#[test]
fn v150_db_handle_writer_lock_is_free_as_soon_as_a_call_returns() {
    const ROUNDS: usize = 200;
    let dir = tempfile::tempdir().unwrap();
    let (file, _) = file_handle(dir.path());
    let rt = runtime();
    for handle in [memory_handle(), file] {
        for n in 0..ROUNDS {
            handle
                .write_blocking(move |db| db.insert_qso(&qso_round("SP7GGG", n)))
                .unwrap();
            assert_writer_free(&handle, "write_blocking", n);
            // `:memory:` czyta przez pisarza (blokada), baza plikowa — przez pulę.
            handle.read_blocking(LogDatabase::count_all).unwrap();
            assert_writer_free(&handle, "read_blocking", n);
            rt.block_on(handle.write(move |db| db.insert_qso(&qso_round("SP8HHH", n))))
                .unwrap();
            assert_writer_free(&handle, "write", n);
            rt.block_on(handle.read(LogDatabase::count_all)).unwrap();
            assert_writer_free(&handle, "read", n);
            // Błąd SQLite i odrzucony zapis również odpowiadają po zwolnieniu blokady.
            let failed = handle.write_blocking(|db| {
                db.delete_qso(-1)
                    .and(Err::<(), _>(rusqlite::Error::InvalidQuery))
            });
            assert!(failed.is_err());
            assert_writer_free(&handle, "a failed write_blocking", n);
        }
    }
}

#[test]
fn v150_db_handle_publishes_deltas_after_unlocking_and_before_returning() {
    let handle = memory_handle();
    let probe = attach_probe(&handle);

    let id = handle
        .write_blocking(|db| db.insert_qso(&qso("SP9III")))
        .unwrap();
    assert_eq!(
        probe.seen.lock().unwrap().len(),
        1,
        "delivered before return"
    );
    handle
        .write_blocking(move |db| {
            db.update_qso(id, &qso("SP9IIJ"))?;
            db.delete_qso(id)
        })
        .unwrap();

    let seen = probe.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "insert, update, delete: {seen:?}");
    assert!(
        seen.iter().all(|(_, free)| *free),
        "sinks run with the writer mutex released: {seen:?}"
    );
    assert!(
        seen.windows(2).all(|w| w[0].0 < w[1].0),
        "deltas keep commit order: {seen:?}"
    );
}

#[test]
fn v150_db_handle_panic_after_a_commit_still_publishes_the_committed_delta() {
    let handle = memory_handle();
    let probe = attach_probe(&handle);
    let result: DbResult<()> = handle.write_blocking(|db| {
        db.insert_qso(&qso("SP0KKK"))?;
        panic!("after the own commit");
    });
    assert!(matches!(result, Err(DbError::Panicked(_))));
    assert_eq!(count(&handle), 1, "the own commit is durable");
    let seen = probe.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "the committed delta is not lost: {seen:?}");
    assert!(seen[0].1, "delivered with the writer mutex released");
    assert_writer_free(&handle, "a panicked write_blocking", 0);
}

/// `v1.5.0` #6c (O4a): `wait_quiescent` czeka na zadania w toku i w kolejce, a przy zbyt
/// krótkim limicie zwraca `false` (fail-closed bariery pomiaru).
#[test]
fn v150_db_handle_wait_quiescent_waits_for_queued_and_running_jobs() {
    let handle = memory_handle();
    assert!(
        handle.wait_quiescent(Duration::from_millis(10)),
        "idle handle"
    );
    let (release_tx, release_rx) = channel::<()>();
    let (started_tx, started_rx) = channel::<()>();
    let blocker = handle.clone();
    let worker = std::thread::spawn(move || {
        blocker
            .write_blocking(move |_| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
    });
    started_rx.recv().unwrap();
    assert!(
        !handle.wait_quiescent(Duration::from_millis(30)),
        "a running job keeps the handle busy"
    );
    release_tx.send(()).unwrap();
    assert!(
        handle.wait_quiescent(Duration::from_secs(5)),
        "quiet after the job"
    );
    worker.join().unwrap();
}

/// `10B.1a` (`A-HIGH-02`): produkcyjne zamknięcie uchwytu przycina `qso_history` do
/// retencji O9 porcjami w budżecie — każde zamknięcie mieści się w `DB_SHUTDOWN_TIMEOUT`, a
/// zaległość ponad budżet znika w kolejnych zamknięciach.
#[test]
fn v150_10b1a_shutdown_prunes_qso_history_within_the_close_budget() {
    use crate::core::database::delta::HISTORY_KEEP_ROWS;
    let dir = tempfile::tempdir().unwrap();
    let (handle, path) = file_handle(dir.path());
    handle
        .write_blocking(|db| {
            db.raw_conn().execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60000)
                 INSERT INTO qso_history
                    (action_id, qso_id, journal_id, op, before_json, after_json, origin, at_utc)
                 SELECT 1000 + i, 1, 'DEFAULT', 'U', '{}', '{}', 'test', CAST(strftime('%s', 'now') AS INTEGER)
                 FROM n;",
            )
        })
        .unwrap();
    assert_eq!(
        handle.read_blocking(LogDatabase::history_len).unwrap(),
        60_001
    );
    let started = Instant::now();
    assert!(handle.shutdown(DB_SHUTDOWN_TIMEOUT));
    assert!(
        started.elapsed() < DB_SHUTDOWN_TIMEOUT,
        "retention must not block shutdown: {:?}",
        started.elapsed()
    );
    drop(handle);
    let mut closes = 1;
    loop {
        let len = LogDatabase::open(&path).unwrap().history_len().unwrap();
        assert!(len < 60_001, "the first close prunes something");
        if len == HISTORY_KEEP_ROWS {
            break;
        }
        assert!(closes < 50, "retention does not converge: {len} rows");
        let handle = DbHandle::new(Arc::new(Mutex::new(LogDatabase::open(&path).unwrap())));
        let started = Instant::now();
        assert!(handle.shutdown(DB_SHUTDOWN_TIMEOUT));
        assert!(started.elapsed() < DB_SHUTDOWN_TIMEOUT);
        closes += 1;
    }
    // Baza w RAM: bez retencji (i bez błędu).
    let memory = memory_handle();
    assert!(memory.shutdown(DB_SHUTDOWN_TIMEOUT));
}

/// `10B.1a` (`A-MED-03`): odbiorca delty, który panikuje, nie zabija wątku `db-writer`, nie
/// wiesza `in_flight` i nie odbiera delty kolejnym odbiorcom.
#[test]
fn v150_10b1a_panicking_delta_sink_keeps_the_writer_alive() {
    struct PanickingSink;
    impl crate::core::database::delta::DeltaSink for PanickingSink {
        fn key(&self) -> usize {
            std::ptr::from_ref(self) as usize
        }
        fn deliver(&self, _: &Arc<crate::core::database::delta::QsoDelta>) {
            panic!("delta sink boom");
        }
    }
    let handle = DbHandle::new_with_test_timeouts(
        Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        Duration::from_millis(300),
        Duration::from_millis(800),
    );
    handle
        .delta_hub()
        .attach(Arc::new(PanickingSink) as Arc<dyn crate::core::database::delta::DeltaSink>);
    let probe = attach_probe(&handle);
    for n in 0..3 {
        handle
            .write_blocking(move |db| db.insert_qso(&qso_round("SP1PAN", n)))
            .expect("the writer survives a panicking sink");
    }
    assert_eq!(
        probe.seen.lock().unwrap().len(),
        3,
        "later sinks still get deltas"
    );
    assert!(handle.writer_started());
    assert!(
        handle.wait_quiescent(Duration::from_secs(1)),
        "in_flight back to 0"
    );
    assert!(handle.shutdown(Duration::from_secs(1)));
}

/// `10B.1a` (`A-MED-04`): błąd uruchomienia wątków puli nie zostawia `readers_open` przy
/// zerze wątków (kolejka bez konsumenta) — odczyt dostaje błąd, a następny uruchamia pulę.
#[test]
fn v150_10b1a_reader_spawn_failure_leaves_the_pool_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (seeded, path) = file_handle(dir.path());
    drop(seeded);
    let handle = DbHandle::new_with_test_timeouts(
        Arc::new(Mutex::new(LogDatabase::open(&path).unwrap())),
        Duration::from_millis(300),
        Duration::from_millis(800),
    );
    fail_reader_spawn_for_tests(true);
    let refused = handle.read_blocking(LogDatabase::count_all);
    fail_reader_spawn_for_tests(false);
    assert!(matches!(refused, Err(DbError::Panicked(_))), "{refused:?}");
    assert_eq!(handle.reader_threads(), 0);
    assert_eq!(
        handle.read_blocking(LogDatabase::count_all).unwrap(),
        1,
        "the next read starts the pool"
    );
    assert_eq!(handle.reader_threads(), DB_READER_CONNECTIONS);
}

/// `10B.1a` (`A-MED-04`): czytelnik zajęty w chwili przerwanej podmiany pliku kończy pracę
/// po zadaniu, zamiast działać obok nowej puli (liczba wątków wraca do `DB_READER_CONNECTIONS`).
#[test]
fn v150_10b1a_stale_reader_exits_after_an_aborted_swap() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _) = file_handle(dir.path());
    let (started_tx, started_rx) = channel();
    let (release_tx, release_rx) = channel::<()>();
    let reader = handle.clone();
    let long_read = std::thread::spawn(move || {
        reader.read_blocking(move |db| {
            started_tx.send(()).unwrap();
            release_rx.recv().ok();
            db.count_all()
        })
    });
    started_rx.recv().unwrap();
    assert!(matches!(
        handle.suspend_for_file_swap(Duration::from_millis(100)),
        Err(DbError::Busy)
    ));
    // Nowa pula powstaje, zanim stary, zajęty czytelnik skończy zadanie.
    assert_eq!(count(&handle), 1);
    release_tx.send(()).unwrap();
    assert_eq!(long_read.join().unwrap().unwrap(), 1);
    let deadline = Instant::now() + Duration::from_secs(3);
    while handle.reader_threads() > DB_READER_CONNECTIONS && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        handle.reader_threads(),
        DB_READER_CONNECTIONS,
        "the stale reader of the previous pool generation exits"
    );
    assert_eq!(count(&handle), 1);
}

/// `10B.1a` (`A-LOW-03`): panika wewnątrz `with_origin` (przechwycona przez `DbHandle`) nie
/// zostawia nadpisanego pochodzenia wpisów `qso_history` na połączeniu piszącym.
#[test]
fn v150_10b1a_with_origin_is_restored_after_a_panic() {
    let handle = memory_handle();
    let panicked: DbResult<()> = handle.write_blocking(|db| {
        db.with_origin(
            crate::core::database::ChangeOrigin::Api,
            |_| -> rusqlite::Result<()> { panic!("inside with_origin") },
        )
    });
    assert!(matches!(panicked, Err(DbError::Panicked(_))));
    handle
        .write_blocking(|db| db.insert_qso(&qso("SP1ORG")))
        .unwrap();
    let origin: String = handle
        .read_blocking(|db| {
            db.raw_conn().query_row(
                "SELECT origin FROM qso_history ORDER BY seq DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(origin, "app");
}
