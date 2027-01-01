// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy jednostkowe `LogIndex` (`v1.5.0` #5, 5B.1). Wyłącznie `:memory:` i `tempdir`.

use super::page_cache::PageCache;
use super::query::{Drill, LogQuery, QslDrill, SortSpec, TextSource, run_query};
use super::worker::{LOG_VIEW_THREAD_NAME, ViewRequest, ViewWorker};
use super::*;
use crate::core::database::log_index_sql::ID_CHUNK;
use crate::core::database::{DbHandle, Journal};
use crate::core::qso::QsoRecord;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn qso(call: &str, band: &str, date: &str, time: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, band, "CW");
    q.qso_date = date.to_string();
    q.time_on = time.to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q
}

fn ids(result: &query::QueryResult) -> Vec<i64> {
    result.ids.clone()
}

fn run(index: &LogIndex, db: &LogDatabase, query: &LogQuery) -> Vec<i64> {
    ids(&run_query(index, query, db, &|| false).unwrap().unwrap())
}

/// Wpisy indeksu jako napisy (identyfikatory internerów różnią się między przebudowami).
fn readable(index: &LogIndex) -> Vec<(i64, i64, String, String, u16, String, String, String, u8)> {
    let i = index.interners();
    index
        .entries()
        .map(|e| {
            (
                e.id,
                e.chrono_utc,
                i.call.value(e.call),
                i.grid.value(e.grid),
                e.dxcc,
                i.country.value(u32::from(e.country)),
                i.band.value(u32::from(e.band)),
                i.mode.value(u32::from(e.mode)),
                e.flags,
            )
        })
        .collect()
}

#[test]
fn v150_li_index_entry_is_exactly_32_bytes() {
    assert_eq!(std::mem::size_of::<IndexEntry>(), 32);
    assert_eq!(std::mem::align_of::<IndexEntry>(), 8);
    assert_eq!(BLOCK * std::mem::size_of::<IndexEntry>(), 128 * 1024);
}

#[test]
fn v150_li_interner_ranks_follow_appends_and_counts_are_kept() {
    let interner = Interner::new("callsign", usize::MAX);
    for value in ["SP6INA", "DL1ABC", "K1ABC"] {
        interner.intern(value).unwrap();
    }
    assert_eq!(interner.intern("DL1ABC").unwrap(), 1, "stable id");
    assert_eq!(interner.ranks(), [2, 0, 1]);
    interner.intern("AA1A").unwrap();
    interner.intern("ZZ9Z").unwrap();
    assert_eq!(
        interner.ranks(),
        [3, 1, 2, 0, 4],
        "recomputed after appends"
    );
    interner.add_count(1, 2);
    interner.add_count(1, -1);
    assert_eq!(interner.count(1), 1);
    assert_eq!(interner.lookup("NOPE"), None);
    assert_eq!(interner.value(3), "AA1A");
}

#[test]
fn v150_li_u8_overflow_fails_closed() {
    let interner = Interner::new("band", 256);
    for n in 0..256 {
        interner.intern(&format!("{n}m")).unwrap();
    }
    let err = interner.intern("257m").unwrap_err();
    assert_eq!((err.field, err.capacity), ("band", 256));

    let db = LogDatabase::open_in_memory().unwrap();
    let batch: Vec<QsoRecord> = (0..257)
        .map(|n| {
            qso(
                "SP1AAA",
                &format!("{n}m"),
                "20261210",
                &format!("{:04}", n % 2400),
            )
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    assert!(matches!(
        LogIndex::build(&db, "DEFAULT"),
        Err(IndexError::Overflow(InternerOverflow { field: "band", .. }))
    ));
}

#[test]
fn v150_li_build_streams_in_chrono_order_with_invalid_dates_last() {
    let db = LogDatabase::open_in_memory().unwrap();
    for (call, date, time) in [
        ("SP1A", "20261210", "1200"),
        ("SP2B", "20261209", "2359"),
        ("SP3C", "20260230", "1200"),
        ("SP4D", "20261210", "1201"),
    ] {
        db.insert_qso(&qso(call, "20m", date, time)).unwrap();
    }
    let index = LogIndex::build(&db, "DEFAULT").unwrap();
    let calls: Vec<String> = readable(&index).into_iter().map(|r| r.2).collect();
    assert_eq!(calls, ["SP4D", "SP1A", "SP2B", "SP3C"]);
    let invalid = index.entries().last().unwrap().id;
    assert_eq!(index.raw_time(invalid).unwrap().qso_date, "20260230");
    assert_eq!(index.worked_count("SP1A"), 1);
    assert_eq!(index.worked_count("XX0X"), 0);
}

#[test]
fn v150_li_deltas_equal_a_full_rebuild_after_random_operations() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut index = LogIndex::build(&db, "DEFAULT").unwrap();
    let mut seed = 0x1D_E4_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut live: Vec<i64> = Vec::new();
    for step in 0..600u64 {
        let date = if next(25) == 0 {
            "20260230".to_string()
        } else {
            format!("2026{:02}{:02}", 1 + next(12), 1 + next(28))
        };
        let time = format!("{:02}{:02}{:02}", next(24), next(60), step % 60);
        let mut q = qso(
            &format!("SP{}N{}", next(10), next(300)),
            ["20m", "40m", "6m"][next(3) as usize],
            &date,
            &time,
        );
        q.gridsquare =
            [None, Some("JO81".to_string()), Some("ko02MM".to_string())][next(3) as usize].clone();
        q.country = [
            None,
            Some("Poland".to_string()),
            Some("Germany".to_string()),
        ][next(3) as usize]
            .clone();
        q.lotw_qsl_rcvd = ["N", "Y", "V"][next(3) as usize].to_string();
        match next(5) {
            0..=2 => {
                if let Ok(id) = db.insert_qso(&q) {
                    live.push(id);
                    index.refresh(&db, &[id]).unwrap();
                }
            }
            3 if !live.is_empty() => {
                let id = live[next(live.len() as u64) as usize];
                if db.update_qso(id, &q).is_ok() {
                    index.refresh(&db, &[id]).unwrap();
                }
            }
            _ if !live.is_empty() => {
                let id = live.swap_remove(next(live.len() as u64) as usize);
                db.delete_qso(id).unwrap();
                index.refresh(&db, &[id]).unwrap();
            }
            _ => {}
        }
    }
    let rebuilt = LogIndex::build(&db, "DEFAULT").unwrap();
    assert_eq!(readable(&index), readable(&rebuilt));
    assert_eq!(index.len(), rebuilt.len());
    assert_eq!(index.0.invalid, rebuilt.0.invalid);
    for e in rebuilt.entries() {
        let call = rebuilt.interners().call.value(e.call);
        assert_eq!(
            index.worked_count(&call),
            rebuilt.worked_count(&call),
            "{call}"
        );
    }
    // Sortowanie po każdej kolumnie po deltach = po przebudowie (rangi przeliczone).
    for column in 0..=4 {
        for ascending in [false, true] {
            let query = LogQuery {
                sort: SortSpec { column, ascending },
                ..Default::default()
            };
            assert_eq!(
                run(&index, &db, &query),
                run(&rebuilt, &db, &query),
                "{column} {ascending}"
            );
        }
    }
}

#[test]
fn v150_li_a_single_delta_copies_only_the_touched_block() {
    let db = LogDatabase::open_in_memory().unwrap();
    let batch: Vec<QsoRecord> = (0..3 * BLOCK)
        .map(|n| {
            qso(
                &format!("SP{}C{n}", n % 10),
                "20m",
                "20261210",
                &format!("{:02}{:02}{:02}", n / 3600 % 24, n / 60 % 60, n % 60),
            )
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    let mut index = LogIndex::build(&db, "DEFAULT").unwrap();
    assert_eq!(index.0.blocks.len(), 3);
    let snapshot = index.clone();
    let newest = index.entries().next().unwrap().id;
    let original = snapshot
        .interners()
        .call
        .value(snapshot.entries().next().unwrap().call);
    let mut changed = db.get_qso_by_id(newest).unwrap().unwrap();
    changed.comment = Some("edited".into());
    changed.callsign = "SP0NEW".into();
    db.update_qso(newest, &changed).unwrap();
    index.refresh(&db, &[newest]).unwrap();
    assert!(
        !Arc::ptr_eq(&index.0.blocks[0], &snapshot.0.blocks[0]),
        "touched block copied"
    );
    assert!(
        Arc::ptr_eq(&index.0.blocks[1], &snapshot.0.blocks[1]),
        "others shared"
    );
    assert!(Arc::ptr_eq(&index.0.blocks[2], &snapshot.0.blocks[2]));
    assert_eq!(
        snapshot
            .interners()
            .call
            .value(snapshot.entries().next().unwrap().call),
        original,
        "the snapshot is unchanged"
    );
    assert_eq!(
        index
            .interners()
            .call
            .value(index.entries().next().unwrap().call),
        "SP0NEW"
    );
}

#[test]
fn v150_li_page_cache_fetches_only_missing_rows_and_evicts_lru() {
    let db = LogDatabase::open_in_memory().unwrap();
    let ids: Vec<i64> = (0..10)
        .map(|n| {
            db.insert_qso(&qso(
                &format!("SP{n}PC"),
                "20m",
                "20261210",
                &format!("12{n:02}"),
            ))
            .unwrap()
        })
        .collect();
    let mut cache = PageCache::new(4);
    let fetched = Mutex::new(Vec::new());
    let fetch = |missing: &[i64]| {
        fetched.lock().unwrap().push(missing.to_vec());
        db.qsos_by_ids("DEFAULT", missing)
    };
    let page = cache.page(&ids[0..3], fetch).unwrap();
    assert_eq!(
        page.iter().map(|q| q.id.unwrap()).collect::<Vec<_>>(),
        &ids[0..3]
    );
    let fetch = |missing: &[i64]| {
        fetched.lock().unwrap().push(missing.to_vec());
        db.qsos_by_ids("DEFAULT", missing)
    };
    cache.page(&ids[1..5], fetch).unwrap();
    assert_eq!(
        *fetched.lock().unwrap(),
        vec![ids[0..3].to_vec(), ids[3..5].to_vec()]
    );
    assert_eq!(cache.len(), 4, "capacity kept, the oldest row evicted");
    cache.invalidate(&[ids[1]]);
    assert_eq!(cache.len(), 3);
    cache.clear();
    assert!(cache.is_empty());
}

#[test]
fn v150_li_id_lists_are_split_below_the_sqlite_variable_limit() {
    assert_eq!(ID_CHUNK, 200);
    let db = LogDatabase::open_in_memory().unwrap();
    let batch: Vec<QsoRecord> = (0..450)
        .map(|n| {
            qso(
                &format!("SP{}K{n}", n % 10),
                "20m",
                "20261210",
                &format!("{:02}{:02}", n / 60 % 24, n % 60),
            )
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    // 40 000 `id` (więcej niż SQLITE_MAX_VARIABLE_NUMBER = 32 766) w jednym wywołaniu.
    let wanted: Vec<i64> = (1..=40_000).collect();
    assert_eq!(db.qsos_by_ids("DEFAULT", &wanted).unwrap().len(), 450);
    assert_eq!(db.index_rows_by_ids("DEFAULT", &wanted).unwrap().len(), 450);
}

#[test]
fn v150_li_like_escapes_percent_underscore_and_backslash() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut rows = Vec::new();
    for (n, name) in ["100% sure", "a_b", "back\\slash", "plain ab"]
        .into_iter()
        .enumerate()
    {
        let mut q = qso(&format!("SP{n}LK"), "20m", "20261210", &format!("12{n:02}"));
        q.name = Some(name.into());
        rows.push(db.insert_qso(&q).unwrap());
    }
    assert_eq!(db.quick_text_ids("DEFAULT", "%").unwrap(), [rows[0]]);
    assert_eq!(db.quick_text_ids("DEFAULT", "_").unwrap(), [rows[1]]);
    assert_eq!(db.quick_text_ids("DEFAULT", "\\").unwrap(), [rows[2]]);
    let mut ab = db.quick_text_ids("DEFAULT", "AB").unwrap();
    ab.sort_unstable();
    assert_eq!(ab, [rows[3]], "1–2 characters: LIKE, ASCII without case");
    // `F-LOW-12`: krótki tekst przechodzi to samo oczyszczenie co długi.
    for dirty in ["A\0B", "\tAB\n", " \u{1b}AB\u{7f} "] {
        let found = db.quick_text_ids("DEFAULT", dirty).unwrap();
        assert_eq!(found, [rows[3]], "{dirty:?}");
    }
    assert_eq!(
        db.quick_text_ids("OTHER", "%").unwrap(),
        Vec::<i64>::new(),
        "journal scoped"
    );
}

#[test]
fn v150_li_null_chrono_drill_and_sort_follow_the_raw_date() {
    let db = LogDatabase::open_in_memory().unwrap();
    let valid = db
        .insert_qso(&qso("SP1V", "20m", "20261210", "1530"))
        .unwrap();
    let mut bad = qso("SP2X", "20m", "2026-02-30", "15:10");
    bad.qso_date = "2026-02-30".into();
    let invalid = db.insert_qso(&bad).unwrap();
    let older = db
        .insert_qso(&qso("SP3O", "20m", "20260101", "0000"))
        .unwrap();
    let index = LogIndex::build(&db, "DEFAULT").unwrap();
    let drill = |d: Drill| LogQuery {
        drill: Some(d),
        ..Default::default()
    };
    assert_eq!(
        run(&index, &db, &drill(Drill::Month("2026-02".into()))),
        [invalid]
    );
    assert_eq!(
        run(&index, &db, &drill(Drill::Month("2026-12".into()))),
        [valid]
    );
    assert_eq!(run(&index, &db, &drill(Drill::Hour(15))), [valid, invalid]);
    // Kolumna daty: klucz z surowej daty `20260230` leży między 20260101 a 20261210.
    let desc = LogQuery::default();
    assert_eq!(run(&index, &db, &desc), [valid, invalid, older]);
    let asc = LogQuery {
        sort: SortSpec {
            column: 0,
            ascending: true,
        },
        ..Default::default()
    };
    assert_eq!(run(&index, &db, &asc), [older, invalid, valid]);
    assert_eq!(
        run(&index, &db, &drill(Drill::Qsl(QslDrill::None))).len(),
        3
    );
}

/// Źródło tekstu blokujące pierwsze zapytanie do zwolnienia (test anulowania generacji).
struct GatedSource {
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    db: Arc<Mutex<LogDatabase>>,
}

impl TextSource for GatedSource {
    fn quick_text_ids(&self, journal_id: &str, needle_upper: &str) -> rusqlite::Result<Vec<i64>> {
        if let Some(gate) = self.gate.lock().unwrap().take() {
            if let Some(started) = self.started.lock().unwrap().take() {
                started.send(()).unwrap();
            }
            gate.recv().ok();
        }
        self.db
            .lock()
            .unwrap()
            .quick_text_ids(journal_id, needle_upper)
    }
    fn advanced_text_ids(&self, j: &str, n: &str) -> rusqlite::Result<Vec<i64>> {
        self.db.lock().unwrap().advanced_text_ids(j, n)
    }
    fn date_text_ids(
        &self,
        j: &str,
        f: Option<&str>,
        t: Option<&str>,
    ) -> rusqlite::Result<Vec<i64>> {
        self.db.lock().unwrap().date_text_ids(j, f, t)
    }
    fn marked_ids(&self, j: &str, field: &str) -> rusqlite::Result<Vec<i64>> {
        self.db.lock().unwrap().marked_ids(j, field)
    }
    fn reference_ids(&self, j: &str, n: &str) -> rusqlite::Result<Vec<i64>> {
        self.db.lock().unwrap().reference_ids(j, n)
    }
}

#[test]
fn v150_li_worker_drops_stale_generations_and_joins_on_shutdown() {
    let db = Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap()));
    for n in 0..5 {
        db.lock()
            .unwrap()
            .insert_qso(&qso(
                &format!("SP{n}WK"),
                "20m",
                "20261210",
                &format!("12{n:02}"),
            ))
            .unwrap();
    }
    let index = LogIndex::build(&db.lock().unwrap(), "DEFAULT").unwrap();
    let (release, gate) = channel();
    let (started_tx, started_rx) = channel();
    let (notified_tx, notified_rx) = channel();
    let source = GatedSource {
        gate: Mutex::new(Some(gate)),
        started: Mutex::new(Some(started_tx)),
        db: Arc::clone(&db),
    };
    let mut worker = ViewWorker::spawn(
        Box::new(source),
        Box::new(move || {
            let _ = notified_tx.send(());
        }),
    )
    .unwrap();
    let first = worker.submit(ViewRequest {
        index: index.clone(),
        query: LogQuery {
            quick: "SP1".into(),
            ..Default::default()
        },
    });
    started_rx.recv().unwrap();
    let second = worker.submit(ViewRequest {
        index: index.clone(),
        query: LogQuery {
            quick: "SP3".into(),
            ..Default::default()
        },
    });
    assert_eq!((first, second), (1, 2));
    release.send(()).unwrap();
    notified_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let result = worker.take_result().unwrap();
    assert_eq!(result.generation, 2, "the stale generation was dropped");
    assert_eq!(result.result.unwrap().ids.len(), 1);
    assert!(
        notified_rx
            .recv_timeout(Duration::from_millis(200))
            .is_err(),
        "generation 1 never published"
    );
    assert!(worker.is_running());
    worker.shutdown();
    assert!(!worker.is_running());
    worker.shutdown();
    assert_eq!(LOG_VIEW_THREAD_NAME, "log-view");
}

#[test]
fn v150_li_worker_reads_through_the_db_handle_pool_and_drop_joins() {
    let dir = tempfile::tempdir().unwrap();
    let db = LogDatabase::open(dir.path().join("log.db")).unwrap();
    db.create_journal(&Journal {
        id: "PORT".into(),
        name: "Portable".into(),
        ..Default::default()
    })
    .unwrap();
    let mut q = qso("SP6INA", "20m", "20261210", "1200");
    q.name = Some("Mariusz".into());
    let id = db.insert_qso(&q).unwrap();
    let index = LogIndex::build(&db, "DEFAULT").unwrap();
    let handle = DbHandle::new(Arc::new(Mutex::new(db)));
    let loaded = LogIndex::load(&handle, "DEFAULT").unwrap();
    assert_eq!(readable(&loaded), readable(&index));
    let (tx, rx) = channel();
    let worker = ViewWorker::spawn(
        Box::new(handle.clone()),
        Box::new(move || {
            let _ = tx.send(());
        }),
    )
    .unwrap();
    worker.submit(ViewRequest {
        index,
        query: LogQuery {
            quick: "mariusz".into(),
            ..Default::default()
        },
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(worker.take_result().unwrap().result.unwrap().ids, [id]);
    drop(worker);
    assert!(
        handle.reader_threads() > 0,
        "FTS went through the read-only pool"
    );
}

#[test]
fn v150_li_loader_publishes_every_step_and_cancels_before_a_file_swap() {
    use super::loader::{LOG_LOAD_THREAD_NAME, LoadEvent, LoadRequest, LogLoader, steps};
    let dir = tempfile::tempdir().unwrap();
    let db = LogDatabase::open(dir.path().join("log.db")).unwrap();
    let rows: Vec<QsoRecord> = (0..3000)
        .map(|n| {
            let mut q = qso(&format!("SP{}L{n}", n % 10), "20m", "20261001", "1200");
            q.time_on = format!("{:02}{:02}{:02}", (n / 3600) % 24, (n / 60) % 60, n % 60);
            q.dxcc = Some(269);
            q
        })
        .collect();
    db.batch_insert_qsos(&rows).unwrap();
    let master = dir.path().join("MASTER.SCP");
    std::fs::write(&master, "ZZ9ZZZ\n").unwrap();
    let handle = DbHandle::new(Arc::new(Mutex::new(db)));
    let awards = Arc::new(Mutex::new(crate::core::awards::AwardsEngine::new()));
    let sink =
        crate::core::awards::sink::AwardsSink::attach(&handle.delta_hub(), Arc::clone(&awards));
    let (tx, rx) = channel();
    let mut loader = LogLoader::spawn(
        handle.clone(),
        sink,
        Box::new(move || {
            let _ = tx.send(std::thread::current().name().map(str::to_string));
        }),
    )
    .unwrap();
    let request = LoadRequest {
        journal_id: "DEFAULT".into(),
        steps: steps::ALL,
        master_scp: Some(master),
    };
    let generation = loader.submit(request.clone());
    assert!(loader.wait_idle(Duration::from_secs(60)));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap().as_deref(),
        Some(LOG_LOAD_THREAD_NAME)
    );
    let events = loader.take_events();
    assert!(events.iter().all(|e| e.generation() == generation));
    let mut seen = Vec::new();
    for event in events {
        match event {
            LoadEvent::Index { index, .. } => {
                assert_eq!(index.len(), 3000);
                seen.push("index");
            }
            LoadEvent::Scp { engine, .. } => {
                assert!(engine.search("ZZ9", 5).contains(&"ZZ9ZZZ".to_string()));
                assert!(!engine.search("SP1L1", 5).is_empty(), "journal calls");
                seen.push("scp");
            }
            LoadEvent::Awards { .. } => {
                let engine = awards.lock().unwrap();
                assert_eq!(engine.scoped_journal_id.as_deref(), Some("DEFAULT"));
                assert!(engine.worked_dxcc_all().contains(&269));
                seen.push("awards");
            }
            LoadEvent::Finished { .. } => seen.push("finished"),
            LoadEvent::Failed { error, .. } => panic!("load failed: {error}"),
        }
    }
    assert_eq!(seen, ["index", "scp", "awards", "finished"]);

    // Anulowanie przed zamianą pliku: worker wychodzi z zapytań, nic nie publikuje, a
    // `DbHandle` od razu daje się wstrzymać (bez zadań w toku).
    loader.submit(request.clone());
    assert!(loader.cancel_and_wait(Duration::from_secs(4)));
    assert!(!loader.is_busy());
    assert!(loader.take_events().is_empty());
    let guard = handle
        .suspend_for_file_swap(Duration::from_millis(500))
        .unwrap();
    guard.resume().unwrap();

    loader.shutdown();
    assert!(!loader.is_running());
    loader.submit(request);
    assert!(!loader.is_busy(), "a stopped loader ignores requests");
}

#[test]
fn v150_li_positions_give_chronological_numbers() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (date, time) in [
        ("20260103", "1200"),
        ("20260101", "1200"),
        ("bad", "1200"),
        ("20260102", "1200"),
    ] {
        ids.push(db.insert_qso(&qso("SP1A", "20m", date, time)).unwrap());
    }
    let index = LogIndex::build(&db, "DEFAULT").unwrap();
    let key = |date: &str, id: i64| {
        (
            crate::core::database::schema::chrono_utc(date, "1200").unwrap_or(NO_CHRONO),
            id,
        )
    };
    // Najstarsze = 1; rekord bez `chrono_utc` jest na końcu porządku malejącego (numer 1).
    assert_eq!(index.number_of(key("20260103", ids[0])), Some(4));
    assert_eq!(index.number_of(key("20260102", ids[3])), Some(3));
    assert_eq!(index.number_of(key("20260101", ids[1])), Some(2));
    assert_eq!(index.number_of(key("bad", ids[2])), Some(1));
    assert_eq!(index.number_of(key("20260101", 999)), None);
}

/// `v1.5.0` #6c (O1): usunięcie po kluczu tak, jak robi to `drain_log_deltas` — klucze z
/// rekordu sprzed zmiany i po niej (tylko rekordy dziennika indeksu).
fn keyed(id: i64, before: Option<&QsoRecord>, after: Option<&QsoRecord>) -> KeyedRemoval {
    let in_journal = |q: &&QsoRecord| q.journal_id.as_deref().unwrap_or("DEFAULT") == "DEFAULT";
    let chrono = |q: &QsoRecord| {
        crate::core::database::schema::chrono_utc(&q.qso_date, &q.time_on).unwrap_or(NO_CHRONO)
    };
    let before = before.filter(in_journal);
    KeyedRemoval {
        id,
        keys: [before.map(chrono), after.filter(in_journal).map(chrono)],
        expected: before.is_some(),
    }
}

fn row_of(db: &LogDatabase, id: i64) -> Vec<IndexRow> {
    db.get_qso_by_id(id)
        .unwrap()
        .filter(|q| q.journal_id.as_deref().unwrap_or("DEFAULT") == "DEFAULT")
        .and_then(|q| IndexRow::from_qso(&q))
        .into_iter()
        .collect()
}

fn assert_same_index(keyed_index: &LogIndex, oracle: &LogIndex, what: &str) {
    assert_eq!(readable(keyed_index), readable(oracle), "{what}");
    assert_eq!(keyed_index.len(), oracle.len(), "{what}");
    assert_eq!(keyed_index.0.invalid, oracle.0.invalid, "{what}");
    for e in oracle.entries() {
        let call = oracle.interners().call.value(e.call);
        assert_eq!(
            keyed_index.worked_count(&call),
            oracle.worked_count(&call),
            "{what}: {call}"
        );
    }
}

#[test]
fn v150_li_keyed_deltas_equal_the_full_scan_oracle_and_a_rebuild() {
    let db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&Journal {
        id: "OTHER".to_string(),
        name: "Other".to_string(),
        ..Default::default()
    })
    .unwrap();
    // Trzy bloki na start: przeniesienia między blokami i podziały bloków są w grze.
    let batch: Vec<QsoRecord> = (0..2 * BLOCK + 300)
        .map(|n| {
            qso(
                &format!("SP{}B{}", n % 10, n % 97),
                "20m",
                &format!("2025{:02}{:02}", 1 + n % 12, 1 + n % 28),
                &format!("{:02}{:02}{:02}", n / 3600 % 24, n / 60 % 60, n % 60),
            )
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    let mut keyed_index = LogIndex::build(&db, "DEFAULT").unwrap();
    // Osobna budowa: migawki (`clone`) dzielą internery i liczniki znaków.
    let mut oracle = LogIndex::build(&db, "DEFAULT").unwrap();
    let mut live: Vec<i64> = keyed_index.entries().map(|e| e.id).collect();
    let mut seed = 0x6C_6C_u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut kinds = [0usize; 6];
    let mut nulls: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for step in 0..900u64 {
        // Co trzecia edycja/usunięcie celuje w rekord z `chrono_utc = NULL` (jeśli jest).
        if next(3) == 0
            && let Some(pos) = live.iter().rposition(|id| nulls.contains(id))
        {
            let id = live.remove(pos);
            live.push(id);
        }
        let date = match next(20) {
            0 => "20260230".to_string(), // `chrono_utc = NULL`
            1 => "2026-13-01".to_string(),
            _ => format!(
                "20{:02}{:02}{:02}",
                20 + next(7),
                1 + next(12),
                1 + next(28)
            ),
        };
        let time = format!("{:02}{:02}{:02}", next(24), next(60), step % 60);
        let mut q = qso(
            &format!("SP{}K{}", next(10), next(200)),
            ["20m", "40m", "6m"][next(3) as usize],
            &date,
            &time,
        );
        q.country = [None, Some("Poland".to_string())][next(2) as usize].clone();
        let (id, before) = match next(7) {
            0..=2 => {
                let Ok(id) = db.insert_qso(&q) else { continue };
                live.push(id);
                kinds[0] += 1;
                (id, None)
            }
            3 | 4 if !live.is_empty() => {
                let id = *live.last().unwrap();
                let before = db.get_qso_by_id(id).unwrap().unwrap();
                if next(2) == 0 {
                    // Edycja bez zmiany czasu (klucz bez zmian).
                    q.qso_date.clone_from(&before.qso_date);
                    q.time_on.clone_from(&before.time_on);
                    kinds[1] += 1;
                } else {
                    kinds[2] += 1;
                }
                if db.update_qso(id, &q).is_err() {
                    continue;
                }
                (id, Some(before))
            }
            5 if !live.is_empty() => {
                // Przeniesienie do innego dziennika: znika z indeksu bez wstawienia.
                let id = live.swap_remove(next(live.len() as u64) as usize);
                let before = db.get_qso_by_id(id).unwrap().unwrap();
                let mut moved = before.clone();
                moved.journal_id = Some("OTHER".to_string());
                db.update_qso(id, &moved).unwrap();
                kinds[3] += 1;
                (id, Some(before))
            }
            _ if !live.is_empty() => {
                let id = live.pop().unwrap();
                let before = db.get_qso_by_id(id).unwrap().unwrap();
                db.delete_qso(id).unwrap();
                kinds[4] += 1;
                (id, Some(before))
            }
            _ => continue,
        };
        let after = db.get_qso_by_id(id).unwrap();
        let null_chrono = |q: &QsoRecord| {
            crate::core::database::schema::chrono_utc(&q.qso_date, &q.time_on).is_none()
        };
        if after
            .as_ref()
            .is_some_and(|q| null_chrono(q) && q.journal_id.as_deref() == Some("DEFAULT"))
        {
            nulls.insert(id);
        } else {
            nulls.remove(&id);
        }
        if before.as_ref().is_some_and(|b| {
            crate::core::database::schema::chrono_utc(&b.qso_date, &b.time_on).is_none()
        }) {
            kinds[5] += 1;
        }
        let rows = row_of(&db, id);
        keyed_index
            .apply_keyed(&[keyed(id, before.as_ref(), after.as_ref())], &rows)
            .unwrap();
        oracle.apply(&[id], &rows).unwrap();
        if step % 50 == 0 {
            assert_same_index(&keyed_index, &oracle, &format!("step {step}"));
        }
    }
    assert!(
        kinds.iter().all(|&n| n > 0),
        "every delta kind exercised (insert, edit same time, edit new time, move, delete, NULL chrono): {kinds:?}"
    );
    assert_same_index(&keyed_index, &oracle, "end vs oracle");
    let rebuilt = LogIndex::build(&db, "DEFAULT").unwrap();
    assert_same_index(&keyed_index, &rebuilt, "end vs rebuild");
}

#[test]
fn v150_li_keyed_removal_moves_an_entry_across_blocks_and_copies_only_touched_blocks() {
    let db = LogDatabase::open_in_memory().unwrap();
    let batch: Vec<QsoRecord> = (0..3 * BLOCK)
        .map(|n| {
            qso(
                &format!("SP{}M{n}", n % 10),
                "20m",
                "20261210",
                &format!("{:02}{:02}{:02}", n / 3600 % 24, n / 60 % 60, n % 60),
            )
        })
        .collect();
    db.batch_insert_qsos(&batch).unwrap();
    let mut index = LogIndex::build(&db, "DEFAULT").unwrap();
    assert_eq!(index.0.blocks.len(), 3);
    let snapshot = index.clone();
    // Najnowszy wpis (blok 0) staje się najstarszym (ostatni blok).
    let newest = index.entries().next().unwrap().id;
    let before = db.get_qso_by_id(newest).unwrap().unwrap();
    let mut moved = before.clone();
    moved.qso_date = "20200101".to_string();
    moved.time_on = "000000".to_string();
    db.update_qso(newest, &moved).unwrap();
    let after = db.get_qso_by_id(newest).unwrap();
    index
        .apply_keyed(
            &[keyed(newest, Some(&before), after.as_ref())],
            &row_of(&db, newest),
        )
        .unwrap();
    assert_eq!(
        index.entries().last().unwrap().id,
        newest,
        "moved to the end"
    );
    assert_eq!(index.len(), 3 * BLOCK);
    assert!(
        Arc::ptr_eq(&index.0.blocks[1], &snapshot.0.blocks[1]),
        "an untouched middle block stays shared (no full-scan copy)"
    );
    assert_same_index(&index, &LogIndex::build(&db, "DEFAULT").unwrap(), "rebuild");

    // Czyste wstawienie nie skanuje: wpis spoza indeksu z błędnym kluczem i `expected =
    // false` zostaje (stan sztuczny, dowód braku skanu) …
    let probe_id = index.entries().nth(10).unwrap().id;
    let mut no_scan = index.clone();
    no_scan
        .apply_keyed(
            &[KeyedRemoval {
                id: probe_id,
                keys: [None, Some(1)],
                expected: false,
            }],
            &[],
        )
        .unwrap();
    assert_eq!(
        no_scan.len(),
        index.len(),
        "keyed path without a hit removes nothing"
    );
    // … a `expected = true` pod złym kluczem uruchamia awaryjny pełny skan.
    let mut fallback = index.clone();
    fallback
        .apply_keyed(
            &[KeyedRemoval {
                id: probe_id,
                keys: [Some(1), None],
                expected: true,
            }],
            &[],
        )
        .unwrap();
    let mut oracle = index.clone();
    oracle.apply(&[probe_id], &[]).unwrap();
    assert_eq!(
        fallback.len(),
        index.len() - 1,
        "fallback removed the entry"
    );
    assert_same_index(&fallback, &oracle, "fallback vs oracle");
}

#[test]
fn v150_li_rust_chrono_matches_the_stored_sql_chrono_on_edge_cases() {
    let db = LogDatabase::open_in_memory().unwrap();
    let cases = [
        ("20261211", "1200"),
        ("20261211", "120000"),
        ("2026-12-11", "12:00:00"),
        ("20261211", "235959"),
        ("20261211", "2400"),
        ("20261211", "236000"),
        ("20261211", "235960"),
        ("20261211", "12000"),
        ("20261211", ""),
        ("20260230", "120000"),
        ("20240229", "000000"),
        ("20230229", "000000"),
        ("2026121", "120000"),
        ("2026121A", "120000"),
        ("00010101", "000000"),
        ("99991231", "235959"),
        ("19691231", "235959"),
        ("19700101", "0000"),
    ];
    let mut checked = 0;
    for (n, (date, time)) in cases.iter().enumerate() {
        let q = qso(&format!("SP{n}CHR"), "20m", date, time);
        let Ok(id) = db.insert_qso(&q) else { continue };
        let stored = db.index_rows_by_ids("DEFAULT", &[id]).unwrap();
        let record = db.get_qso_by_id(id).unwrap().unwrap();
        let from_rust = IndexRow::from_qso(&record).unwrap();
        assert_eq!(
            from_rust.chrono_utc, stored[0].chrono_utc,
            "{date:?} {time:?}: Rust chrono_utc vs SQL column"
        );
        checked += 1;
    }
    assert!(
        checked >= cases.len() - 2,
        "most edge cases stored: {checked}"
    );
}

/// `10B.1b` (`B-01`): delta z kilkoma wierszami tego samego `id` (dwa `Updated` jednego QSO)
/// wstawia jeden wpis — ostatni stan — w `apply` i `apply_keyed`.
#[test]
fn b_01_duplicate_rows_of_one_id_give_one_entry() {
    let db = LogDatabase::open_in_memory().unwrap();
    let id = db
        .insert_qso(&qso("SP1DUP", "20m", "20260101", "120000"))
        .unwrap();
    db.insert_qso(&qso("SP2ONE", "40m", "20260102", "120000"))
        .unwrap();
    let mut first = row_of(&db, id);
    let mut second = row_of(&db, id);
    first[0].band = "15m".to_string();
    second[0].band = "10m".to_string();
    let rows = [first.clone(), second.clone()].concat();

    let mut index = LogIndex::build(&db, "DEFAULT").unwrap();
    index.apply(&[id, id], &rows).unwrap();
    assert_eq!(index.len(), 2);
    let ids: Vec<i64> = index.entries().map(|e| e.id).collect();
    assert_eq!(ids.iter().filter(|e| **e == id).count(), 1, "{ids:?}");
    let entry = index.entries().find(|e| e.id == id).unwrap();
    assert_eq!(
        index.interners().band.value(u32::from(entry.band)),
        "10m",
        "last state wins"
    );
    assert_eq!(index.worked_count("SP1DUP"), 1);

    let mut keyed_index = LogIndex::build(&db, "DEFAULT").unwrap();
    let q = db.get_qso_by_id(id).unwrap().unwrap();
    let removal = keyed(id, Some(&q), Some(&q));
    keyed_index.apply_keyed(&[removal, removal], &rows).unwrap();
    assert_eq!(keyed_index.len(), 2);
    assert_eq!(keyed_index.worked_count("SP1DUP"), 1);
}
