// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Przerwanie i błąd w każdym kroku migracji (`v1.6.0`, `3.2`).

use super::super::migrations::{MIGRATIONS, pre_migration_backup_dir};
use super::*;
use rusqlite::params;
use std::sync::Arc;
use std::time::Duration;

/// Baza w pierwszej wersji schematu z `count` łącznościami.
pub(crate) fn first_version_log(dir: &Path, count: usize) -> PathBuf {
    let path = dir.join("log.db");
    let mut conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_version (version INTEGER NOT NULL, \
         applied_at TEXT NOT NULL DEFAULT (datetime('now')));",
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    (MIGRATIONS[0].1)(&tx).unwrap();
    tx.execute("INSERT INTO schema_version (version) VALUES (1)", [])
        .unwrap();
    for n in 0..count {
        tx.execute(
            "INSERT INTO qso_records (callsign, band, mode, qso_date, time_on, rst_sent, rst_rcvd) \
             VALUES (?1, '40m', 'CW', '20250101', ?2, '599', '599')",
            params![format!("SP{}A{n}", n % 10), format!("{:06}", n % 235_959)],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    path
}

/// Instrukcja SQL na zamkniętej bazie (przyczyna błędu migracji i jej usunięcie).
pub(crate) fn raw_sql(path: &Path, sql: &str) {
    Connection::open(path).unwrap().execute_batch(sql).unwrap();
}

/// Wersja, liczba QSO i spójność pliku odczytane osobnym połączeniem.
fn state(path: &Path) -> (i64, i64) {
    let conn = Connection::open(path).unwrap();
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    conn.query_row(
        "SELECT (SELECT MAX(version) FROM schema_version), (SELECT COUNT(*) FROM qso_records)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

fn is_stopped(result: &Result<LogDatabase>) -> bool {
    matches!(result, Err(rusqlite::Error::SqliteFailure(e, _))
        if e.code == rusqlite::ErrorCode::OperationInterrupted)
}

/// Sprawdzenie czyta sam numer wersji i niczego nie zmienia; aktualna, pusta, brakująca,
/// nowsza i nieczytelna baza idzie zwykłą drogą startu.
#[test]
fn v160_5b_only_an_old_log_with_qsos_waits_for_a_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = first_version_log(dir.path(), 3);
    let before = std::fs::read(&path).unwrap();
    let pending = LogDatabase::pending_migration(&path).unwrap();
    assert_eq!((pending.from, pending.to), (1, LATEST_SCHEMA_VERSION));
    assert_eq!(pending.steps(), LATEST_SCHEMA_VERSION - 1);
    assert_eq!(pending.bytes, before.len() as u64);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    drop(LogDatabase::open(&path).unwrap());
    assert_eq!(LogDatabase::pending_migration(&path), None);
    let conn = Connection::open(&path).unwrap();
    conn.execute("INSERT INTO schema_version (version) VALUES (99)", [])
        .unwrap();
    assert_eq!(LogDatabase::pending_migration(&path), None, "newer");

    let other = dir.path().join("other.db");
    assert_eq!(LogDatabase::pending_migration(&other), None, "missing");
    std::fs::write(&other, b"").unwrap();
    assert_eq!(LogDatabase::pending_migration(&other), None, "empty file");
    std::fs::write(&other, b"this is not a database at all").unwrap();
    assert_eq!(LogDatabase::pending_migration(&other), None, "unreadable");
    let empty = tempfile::tempdir().unwrap();
    let empty = first_version_log(empty.path(), 0);
    assert_eq!(LogDatabase::pending_migration(&empty), None, "no QSOs");
}

/// Zatrzymanie na każdym etapie zostawia otwieralną bazę z wszystkimi QSO i pełnymi krokami,
/// a drugi start kończy migrację. Przerwana kopia nie zostawia pliku; dokończona i sprawdzona
/// zostaje.
#[test]
fn v160_5b_a_stop_at_any_stage_leaves_a_log_that_the_next_start_finishes() {
    let steps = LATEST_SCHEMA_VERSION - 1;
    let step = |number| MigrationStage::Step { number, of: steps };
    let mut stages = vec![
        (MigrationStage::Checking, 1),
        (MigrationStage::Copying(1.0), 1),
        (MigrationStage::CheckingCopy, 1),
    ];
    // Krok, na którym padło polecenie, cofa się w całości.
    stages.extend((1..=steps).map(|n| (step(n), n)));
    for (stage, version) in stages {
        let dir = tempfile::tempdir().unwrap();
        let path = first_version_log(dir.path(), 5);
        let watch = MigrationWatch::stopping_at(stage);
        assert!(
            is_stopped(&LogDatabase::open_watched(&path, &watch)),
            "{stage:?}"
        );
        assert_eq!(state(&path), (version, 5), "{stage:?}");

        let copies = std::fs::read_dir(pre_migration_backup_dir(&path)).map_or(0, Iterator::count);
        let whole = matches!(
            stage,
            MigrationStage::CheckingCopy | MigrationStage::Step { .. }
        );
        let expected = usize::from(whole);
        assert_eq!(copies, expected, "{stage:?}: copies");
        assert_eq!(watch.copy().is_some(), expected == 1, "{stage:?}");

        let watch = MigrationWatch::default();
        drop(LogDatabase::open_watched(&path, &watch).unwrap());
        assert_eq!(state(&path), (LATEST_SCHEMA_VERSION, 5), "{stage:?}");
        assert_eq!(watch.stage(), MigrationStage::Finishing);
        assert!(watch.copy().unwrap().is_file());
    }
}

/// Błąd pod koniec każdego kroku cofa cały krok; po usunięciu przyczyny następny start kończy.
#[test]
fn v160_5b_an_error_in_any_step_rolls_that_step_back() {
    for (version, _) in &MIGRATIONS[1..] {
        let dir = tempfile::tempdir().unwrap();
        let path = first_version_log(dir.path(), 5);
        let block = format!(
            "CREATE TRIGGER no_space BEFORE INSERT ON schema_version WHEN NEW.version = {version} \
             BEGIN SELECT RAISE(ABORT, 'no space left'); END;"
        );
        raw_sql(&path, &block);
        let watch = MigrationWatch::default();
        let failed = LogDatabase::open_watched(&path, &watch)
            .map(|_| ())
            .unwrap_err();
        assert!(failed.to_string().contains("no space left"), "{failed}");
        assert_eq!(state(&path), (version - 1, 5));
        let copy = watch.copy().expect("the copy from before the migration");
        assert_eq!(state(&copy), (1, 5));

        raw_sql(&path, "DROP TRIGGER no_space;");
        drop(LogDatabase::open(&path).unwrap());
        assert_eq!(state(&path), (LATEST_SCHEMA_VERSION, 5));
    }
}

/// Zatrzymanie w dowolnej chwili, także w środku instrukcji SQL: wersja i dane zawsze do siebie
/// pasują, bo krok jest jedną transakcją.
#[test]
fn v160_5b_a_stop_inside_a_step_never_leaves_half_of_it() {
    const QSOS: usize = 4000;
    let mut inside = 0;
    for delay in 0..12u64 {
        let dir = tempfile::tempdir().unwrap();
        let path = first_version_log(dir.path(), QSOS);
        let watch = Arc::new(MigrationWatch::default());
        let (seen, file) = (watch.clone(), path.clone());
        let worker = std::thread::spawn(move || LogDatabase::open_watched(&file, &seen));
        while !matches!(watch.stage(), MigrationStage::Step { .. }) && !worker.is_finished() {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(delay * 4));
        while !worker.is_finished() {
            watch.stop();
            std::thread::yield_now();
        }
        let stopped = is_stopped(&worker.join().unwrap());
        inside += usize::from(stopped);
        let (version, count) = state(&path);
        assert_eq!(count, QSOS as i64);
        assert!(stopped || version == LATEST_SCHEMA_VERSION);
        drop(LogDatabase::open(&path).unwrap());
        assert_eq!(state(&path), (LATEST_SCHEMA_VERSION, QSOS as i64));
    }
    assert!(inside > 0, "at least the first stop comes during a step");
}

/// Kopia podaje postęp rosnący do końca, a kroki idą po kolei.
#[test]
fn v160_5b_the_progress_is_what_really_happened() {
    let dir = tempfile::tempdir().unwrap();
    let path = first_version_log(dir.path(), 6000);
    let watch = MigrationWatch::default();
    drop(LogDatabase::open_watched(&path, &watch).unwrap());
    let seen = watch.seen();
    let copied: Vec<f32> = seen
        .iter()
        .filter_map(|s| match s {
            MigrationStage::Copying(done) => Some(*done),
            _ => None,
        })
        .collect();
    assert!(copied.len() > 1 && copied.is_sorted(), "{copied:?}");
    assert!(copied[0] < 1.0 && copied.last() == Some(&1.0));
    let steps: Vec<i64> = seen
        .iter()
        .filter_map(|s| match s {
            MigrationStage::Step { number, of } => {
                assert_eq!(*of, LATEST_SCHEMA_VERSION - 1);
                Some(*number)
            }
            _ => None,
        })
        .collect();
    assert_eq!(steps, (1..LATEST_SCHEMA_VERSION).collect::<Vec<_>>());
    assert_eq!(seen.first(), Some(&MigrationStage::Checking));
    assert_eq!(seen.last(), Some(&MigrationStage::Finishing));
}

/// Baza zostawiona w środku zapisu (WAL albo dziennik wycofania) też dostaje okno migracji:
/// odczyt bez prawa zapisu nie umie jej odtworzyć.
#[test]
fn v160_7b_a_log_left_in_mid_write_still_waits_for_a_migration() {
    for (mode, journal) in [("wal", "log.db-wal"), ("delete", "log.db-journal")] {
        let dir = tempfile::tempdir().unwrap();
        let path = first_version_log(dir.path(), 400);
        let conn = Connection::open(&path).unwrap();
        conn.query_row(&format!("PRAGMA journal_mode={mode}"), [], |_| Ok(()))
            .unwrap();
        conn.execute_batch(
            "PRAGMA wal_autocheckpoint=0; PRAGMA cache_size=1; PRAGMA cache_spill=1; BEGIN; \
             UPDATE qso_records SET rst_sent = '579', rst_rcvd = '579';",
        )
        .unwrap();
        if mode == "wal" {
            conn.execute_batch("COMMIT").unwrap();
        }
        // Migawka plików z chwili „awarii”.
        let crashed = tempfile::tempdir().unwrap();
        let copy = crashed.path().join("log.db");
        std::fs::copy(&path, &copy).unwrap();
        std::fs::copy(dir.path().join(journal), crashed.path().join(journal)).unwrap();
        let pending = LogDatabase::pending_migration(&copy);
        assert!(pending.is_some(), "{mode}");
        assert_eq!(state(&copy), (1, 400), "{mode}");
    }
}
