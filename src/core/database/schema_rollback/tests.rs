// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy powrotu do poprzedniej wersji po migracji (D-10, `v1.5.0` #1).
//!
//! **Testy modelowe** (`AGENTS.md` §20): „aktualizację” odgrywa docelowa, prawdziwa para
//! migracji `v11 → v12` tego programu (Migracja 12, `v1.5.0` #4, O13), a „starą binarkę” —
//! model jej kontroli przy otwarciu (`schema ≤ 11`, `integrity_check`, tabela `qso_records`;
//! `validate_schema` z `v1.4.1` odrzuca wyższy schemat) i model jej importu ADIF **bez
//! migracji** ([`v11_writer_import`]: kolumny v11, ta sama tożsamość QSO, pomijanie
//! duplikatów jak w importerze `v1.4.1`). To nie jest natywne E2E poprzedniego wydania.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;
use crate::core::awards::AwardsEngine;
use crate::core::backup::{PreviousDatabase, RestoreOutcome};
use crate::core::events::EventBus;
use crate::core::ingest::ImportOptions;
use crate::core::ingest::QsoIngestor;
use crate::core::prefix::PrefixMatcher;
use crate::core::scp::ScpEngine;

/// Schemat „poprzedniej wersji” w modelu (para `v11 → v12`).
const OLD_SCHEMA: i64 = 11;
/// Schemat „nowej wersji” (bieżący program).
const NEW_SCHEMA: i64 = crate::core::database::LATEST_SCHEMA_VERSION;

fn qso(journal: &str, call: &str, time: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261201".to_string();
    qso.time_on = time.to_string();
    qso.journal_id = Some(journal.to_string());
    qso
}

fn raw(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

fn calls(path: &Path) -> Vec<String> {
    let conn = raw(path);
    let mut stmt = conn
        .prepare("SELECT callsign FROM qso_records ORDER BY callsign")
        .unwrap();
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn comment_of(path: &Path, call: &str) -> Option<String> {
    raw(path)
        .query_row(
            "SELECT comment FROM qso_records WHERE callsign = ?1",
            [call],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap()
}

/// Model kontroli „starej binarki” przy otwarciu bazy (bez jej uruchamiania).
fn old_binary_accepts(path: &Path, max_schema: i64) -> Result<(), BackupError> {
    let version = BackupManager::validate_backup_internal(path)?
        .ok_or_else(|| BackupError::Validation("no schema_version".to_string()))?;
    if version > max_schema {
        return Err(BackupError::SchemaMismatch {
            backup: version,
            current: max_schema,
        });
    }
    BackupManager::require_log_tables(path)
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Baza „poprzedniej wersji” (schemat 11) z czterema QSO; zwraca (ścieżka, dziennik).
fn old_version_database(dir: &Path) -> (PathBuf, String) {
    let path = dir.join("log.db");
    let journal = {
        let db = LogDatabase::open(&path).unwrap();
        let journal = db.get_active_journal().unwrap().id;
        for (call, time) in [
            ("SP1AAA", "100000"),
            ("SP2BBB", "101000"),
            ("SP3CCC", "102000"),
            ("SP4DDD", "103000"),
        ] {
            db.insert_qso(&qso(&journal, call, time)).unwrap();
        }
        LogDatabase::rollback_migration_12(db.raw_conn()).unwrap();
        journal
    };
    assert_eq!(read_schema_version(&path).unwrap(), Some(OLD_SCHEMA));
    (path, journal)
}

/// Model importu ADIF „starej binarki” v11 **bez migracji** (O13): surowe połączenie (schemat
/// zostaje 11), kolumny v11 (`QSO_DATA_COLUMNS` bez kolumn migracji 12), ta sama tożsamość QSO
/// (`identity_key`, niezmieniona w migracji 12) i pomijanie duplikatów jak w importerze `v1.4.1`.
/// Zwraca (zapisane, pominięte).
fn v11_writer_import(path: &Path, journal: &str, records: Vec<QsoRecord>) -> (usize, usize) {
    use crate::core::database::schema::{QSO_DATA_COLUMNS, bind_params, for_storage};
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let v11: Vec<(usize, &str)> = QSO_DATA_COLUMNS
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, c)| *c != "tx_id")
        .collect();
    let sql = format!(
        "INSERT INTO qso_records ({}, identity_key) VALUES ({})",
        v11.iter().map(|(_, c)| *c).collect::<Vec<_>>().join(", "),
        (1..=v11.len() + 1)
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let (mut inserted, mut skipped) = (0, 0);
    for mut record in records {
        record.journal_id = Some(journal.to_string());
        let key = record.identity().canonical_key();
        let exists = conn
            .prepare("SELECT 1 FROM qso_records WHERE journal_id = ?1 AND identity_key = ?2")
            .unwrap()
            .exists(rusqlite::params![journal, key])
            .unwrap();
        if exists {
            skipped += 1;
            continue;
        }
        let stored = for_storage(&record);
        let all = bind_params(&stored);
        let mut params: Vec<&dyn rusqlite::ToSql> = v11.iter().map(|(i, _)| all[*i]).collect();
        params.push(&key);
        conn.execute(&sql, params.as_slice()).unwrap();
        inserted += 1;
    }
    (inserted, skipped)
}

fn id_of(db: &LogDatabase, journal: &str, call: &str) -> i64 {
    db.get_all_qsos_for_journal(journal)
        .unwrap()
        .into_iter()
        .find(|q| q.callsign == call)
        .and_then(|q| q.id)
        .unwrap()
}

fn ingestor(db: Arc<Mutex<LogDatabase>>) -> QsoIngestor {
    QsoIngestor::new(
        crate::core::database::DbHandle::new_without_pool(db),
        Arc::new(Mutex::new(AwardsEngine::new())),
        Arc::new(Mutex::new(ScpEngine::new())),
        Arc::new(PrefixMatcher::empty()),
        EventBus::new(16),
    )
}

fn import_options(journal: &str) -> ImportOptions {
    ImportOptions {
        origin: crate::core::database::ChangeOrigin::Import,
        journal_id: journal.to_string(),
        enrich: false,
        keep_probable_duplicates: false,
    }
}

/// Po „aktualizacji” (migracja 11 → 12 przy otwarciu) operator: dodaje SP5EEE, zmienia
/// komentarz SP2BBB (ta sama tożsamość), poprawia znak SP3CCC → SP3CCX i usuwa SP4DDD.
fn updated_database(dir: &Path) -> (PathBuf, String, LogDatabase) {
    let (path, journal) = old_version_database(dir);
    let db = LogDatabase::open(&path).unwrap();
    assert_eq!(read_schema_version(&path).unwrap(), Some(NEW_SCHEMA));
    db.insert_qso(&qso(&journal, "SP5EEE", "104000")).unwrap();
    let id_b = id_of(&db, &journal, "SP2BBB");
    let mut b = db.get_qso_by_id(id_b).unwrap().unwrap();
    b.comment = Some("edited after update".to_string());
    db.update_qso(id_b, &b).unwrap();
    let id_c = id_of(&db, &journal, "SP3CCC");
    let mut c = db.get_qso_by_id(id_c).unwrap().unwrap();
    c.callsign = "SP3CCX".to_string();
    db.update_qso(id_c, &c).unwrap();
    let id_d = id_of(&db, &journal, "SP4DDD");
    db.delete_qso(id_d).unwrap();
    (path, journal, db)
}

#[test]
fn v150_d10_pre_migration_names_are_parsed_strictly() {
    assert_eq!(
        parse_pre_migration_name("log", "log_pre_migration_v10_to_v11_20261210_101500.123.db"),
        Some((10, 11, "20261210_101500.123".to_string()))
    );
    for bad in [
        "log_pre_migration_v11_to_v10_20261210_101500.123.db",
        "log_pre_migration_v10_to_v10_20261210_101500.123.db",
        "log_pre_migration_v0_to_v11_20261210_101500.123.db",
        "log_pre_migration_v10_to_v11_.db",
        "log_pre_migration_v10_to_v11_x.db",
        "log_pre_migration_v10_to_v11_20261210_101500.123.db.tmp",
        "other_pre_migration_v10_to_v11_20261210_101500.123.db",
        "log_backup_20261210_101500.123.db",
    ] {
        assert_eq!(parse_pre_migration_name("log", bad), None, "{bad}");
    }
}

#[test]
fn v150_d10_newest_copy_for_the_current_schema_is_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("log.db");
    let copies = pre_migration_backup_dir(&db_path);
    std::fs::create_dir_all(&copies).unwrap();
    for name in [
        "log_pre_migration_v9_to_v11_20261201_000000.000.db",
        "log_pre_migration_v10_to_v11_20261205_000000.000.db",
        "log_pre_migration_v10_to_v12_20261209_000000.000.db",
        "other_pre_migration_v10_to_v11_20261209_000000.000.db",
    ] {
        std::fs::write(copies.join(name), b"x").unwrap();
    }
    let found = find_pre_migration_copy(&db_path, 11).unwrap();
    assert_eq!((found.from, found.to), (10, 11));
    assert_eq!(found.stamp, "20261205_000000.000");
    assert_eq!(find_pre_migration_copy(&db_path, 13), None);
}

#[test]
fn v150_d10_no_copy_means_nothing_to_roll_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    drop(LogDatabase::open(&path).unwrap());
    assert_eq!(plan_schema_rollback(&path).unwrap(), None);
}

#[test]
fn v150_d10_copy_whose_schema_differs_from_its_name_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    drop(LogDatabase::open(&path).unwrap());
    let copies = pre_migration_backup_dir(&path);
    std::fs::create_dir_all(&copies).unwrap();
    // Kopia w schemacie 12 udająca kopię schematu 11.
    std::fs::copy(
        &path,
        copies.join("log_pre_migration_v11_to_v12_20261210_000000.000.db"),
    )
    .unwrap();
    let err = plan_schema_rollback(&path).unwrap_err();
    assert!(err.to_string().contains("expected 11"), "{err}");
}

/// O2: importer ADIF (logika identyczna jak w `v1.4.1`, `src/core/ingest/import.rs`) pomija
/// rekord o tożsamości obecnej w dzienniku — zmieniony QSO zaimportowany do bazy z jego
/// starą wersją zostałby po cichu pominięty, a edycja utracona. Ten test utrwala to
/// zachowanie, z którego wynika usuwanie starych wersji w `prepare_schema_rollback`.
#[test]
fn v150_d10_importer_skips_an_edited_qso_when_its_old_version_is_present() {
    let dir = tempfile::tempdir().unwrap();
    let (path, journal, db) = updated_database(dir.path());
    let plan = plan_schema_rollback(&path).unwrap().unwrap();
    let exported = export_post_migration_qsos(&db, &path, &plan, dir.path()).unwrap();
    drop(db);

    // Kopia przedmigracyjna bez usunięcia starych wersji, otwarta bieżącym programem.
    let naive = dir.path().join("naive.db");
    std::fs::copy(&plan.copy.path, &naive).unwrap();
    let records =
        crate::core::adif::parse_adif(&std::fs::read_to_string(&exported[0].path).unwrap());
    let shared = Arc::new(Mutex::new(LogDatabase::open(&naive).unwrap()));
    let report = ingestor(Arc::clone(&shared))
        .import_batch(records, &import_options(&journal))
        .unwrap();
    assert_eq!(
        report.skipped_duplicates, 1,
        "SP2BBB (edited, same identity) is skipped as a duplicate"
    );
    drop(shared);
    assert_eq!(comment_of(&naive, "SP2BBB"), None, "the edit is lost");
}

/// O2 + O3: pełny cykl modelowy aktualizacja → migracja → zapis/edycja/usunięcie →
/// powrót → „stara binarka” otwiera bazę → import ADIF przywraca QSO bez utraty edycji.
#[test]
fn v150_d10_full_cycle_update_migrate_rollback_and_adif_import() {
    let dir = tempfile::tempdir().unwrap();
    let (path, journal, db) = updated_database(dir.path());

    // Plan i eksport przy otwartej bazie (jak w programie).
    let plan = plan_schema_rollback(&path)
        .unwrap()
        .expect("pre-migration copy");
    assert_eq!((plan.copy.from, plan.copy.to), (OLD_SCHEMA, NEW_SCHEMA));
    assert_eq!(plan.current_schema, NEW_SCHEMA);
    assert_eq!(plan.added_ids.len(), 1, "SP5EEE");
    assert_eq!(plan.changed_ids.len(), 2, "SP2BBB comment, SP3CCC callsign");
    assert_eq!(plan.deleted_count, 1, "SP4DDD");
    let out_dir = schema_rollback_dir(&path);
    let exported = export_post_migration_qsos(&db, &path, &plan, &out_dir).unwrap();
    assert_eq!(exported.len(), 1, "one journal");
    assert_eq!(exported[0].journal_id.as_deref(), Some(journal.as_str()));
    assert_eq!(exported[0].count, 3);
    let adif = std::fs::read_to_string(&exported[0].path).unwrap();
    for call in ["SP5EEE", "SP2BBB", "SP3CCX"] {
        assert!(adif.contains(call), "{call} in ADIF");
    }
    assert!(adif.contains("edited after update"));
    assert!(!adif.contains("SP1AAA"), "unchanged QSO is not exported");

    // Przygotowanie, kopia bieżącej bazy, zamknięcie połączeń, podmiana.
    let prepared = BackupManager::prepare_schema_rollback(&plan, &path).unwrap();
    let previous =
        BackupManager::save_before_restore(&path, &path.parent().unwrap().join("backups")).unwrap();
    let PreviousDatabase::Saved(saved) = &previous else {
        panic!("current database is saved before the rollback: {previous:?}");
    };
    drop(db);
    let outcome = prepared.commit(&previous).unwrap();
    assert_eq!(outcome, RestoreOutcome::Saved(saved.clone()));
    assert_eq!(read_schema_version(saved).unwrap(), Some(NEW_SCHEMA));

    // Przywrócona baza: schemat poprzedniej wersji, bez `-wal`/`-shm`, bez stagingu.
    assert_eq!(read_schema_version(&path).unwrap(), Some(OLD_SCHEMA));
    old_binary_accepts(&path, OLD_SCHEMA).expect("old binary opens the restored log");
    old_binary_accepts(saved, OLD_SCHEMA).expect_err("the saved v12 copy is still too new");
    assert!(!sidecar(&path, "-wal").exists() && !sidecar(&path, "-shm").exists());
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("staging")),
        "no staging leftovers"
    );
    assert_eq!(
        calls(&path),
        ["SP1AAA", "SP4DDD"],
        "old versions of edited QSOs are removed; the deleted QSO is back"
    );

    // „Stara wersja” (v11) importuje ADIF do przywróconej bazy BEZ migracji (O13).
    let records = crate::core::adif::parse_adif(&adif);
    assert_eq!(v11_writer_import(&path, &journal, records), (3, 0));
    assert_eq!(
        read_schema_version(&path).unwrap(),
        Some(OLD_SCHEMA),
        "the old version never migrated the log"
    );
    old_binary_accepts(&path, OLD_SCHEMA).expect("still a valid v11 log after the import");
    assert_eq!(
        calls(&path),
        ["SP1AAA", "SP2BBB", "SP3CCX", "SP4DDD", "SP5EEE"]
    );
    assert_eq!(
        comment_of(&path, "SP2BBB").as_deref(),
        Some("edited after update")
    );
}

/// Formaty pakietowe (O1): baza przygotowana do ręcznego przywrócenia, aktywna nietknięta.
#[test]
fn v150_d10_manual_path_keeps_the_active_database_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _journal, db) = updated_database(dir.path());
    let plan = plan_schema_rollback(&path).unwrap().unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    let dest = schema_rollback_dir(&path).join("log_ready_v11.db");
    let prepared = BackupManager::prepare_schema_rollback(&plan, &path).unwrap();
    let kept = prepared.keep_as(&dest).unwrap();
    assert_eq!(kept, dest);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "active log untouched"
    );
    assert_eq!(read_schema_version(&path).unwrap(), Some(NEW_SCHEMA));
    old_binary_accepts(&dest, OLD_SCHEMA).unwrap();
    assert_eq!(calls(&dest), ["SP1AAA", "SP4DDD"]);
    // Ponowne zapisanie pod tą samą nazwą jest odrzucane (bez nadpisania).
    let again = BackupManager::prepare_schema_rollback(&plan, &path).unwrap();
    assert!(again.keep_as(&dest).is_err());
}

/// Plan nieaktualny (QSO zniknęło po jego zbudowaniu): eksport przerwany, bez plików.
#[test]
fn v150_d10_stale_plan_aborts_the_export_without_files() {
    let dir = tempfile::tempdir().unwrap();
    let (path, journal, db) = updated_database(dir.path());
    let plan = plan_schema_rollback(&path).unwrap().unwrap();
    db.delete_qso(id_of(&db, &journal, "SP5EEE")).unwrap();
    let out_dir = dir.path().join("out");
    let err = export_post_migration_qsos(&db, &path, &plan, &out_dir).unwrap_err();
    assert!(err.to_string().contains("disappeared"), "{err}");
    let leftovers = std::fs::read_dir(&out_dir).map_or(0, Iterator::count);
    assert_eq!(leftovers, 0);
}

/// Usunięcie starych wersji nie może po cichu pominąć rekordu: liczba się nie zgadza →
/// błąd, a plik stagingowy znika (porzucony `PreparedRestore`).
#[test]
fn v150_d10_mismatched_old_versions_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _journal, db) = updated_database(dir.path());
    let mut plan = plan_schema_rollback(&path).unwrap().unwrap();
    drop(db);
    plan.changed_ids.push(9_999_999);
    let err = BackupManager::prepare_schema_rollback(&plan, &path).unwrap_err();
    assert!(err.to_string().contains("removed 2"), "{err}");
    assert!(
        std::fs::read_dir(dir.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("staging")),
        "staging removed after the failure"
    );
    assert_eq!(read_schema_version(&path).unwrap(), Some(NEW_SCHEMA));
}

/// Plan dla zadanych QSO dodanych po migracji (bez kopii na dysku — wystarcza eksportowi).
fn plan_for(added_ids: Vec<i64>) -> SchemaRollbackPlan {
    SchemaRollbackPlan {
        copy: PreMigrationCopy {
            path: PathBuf::from("unused.db"),
            from: OLD_SCHEMA,
            to: NEW_SCHEMA,
            stamp: "20261213_120000.000".to_string(),
        },
        current_schema: NEW_SCHEMA,
        added_ids,
        changed_ids: Vec::new(),
        deleted_count: 0,
    }
}

/// `10B.1a` (`A-HIGH-03`): dzienniki o tej samej bezpiecznej części nazwy pliku (`SP6/P`
/// i `SP6_P`, `Contest 2026` i `Contest_2026`, wspólny 48-znakowy prefiks, `no_journal`
/// obok rekordu bez dziennika) dostają osobne pliki ADIF — żaden eksport nie nadpisuje innego.
#[test]
fn v150_10b1a_d10_colliding_journal_names_get_distinct_adif_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let db = LogDatabase::open(&path).unwrap();
    let long = "J".repeat(48);
    let journals: Vec<Option<String>> = vec![
        Some("SP6/P".to_string()),
        Some("SP6_P".to_string()),
        Some("Contest 2026".to_string()),
        Some("Contest_2026".to_string()),
        Some(format!("{long}-A")),
        Some(format!("{long}-B")),
        Some("no_journal".to_string()),
        None,
    ];
    for id in journals.iter().flatten() {
        db.create_journal(&crate::core::database::journals::Journal {
            id: id.clone(),
            name: id.clone(),
            is_default: false,
            ..Default::default()
        })
        .unwrap();
    }
    let mut ids = Vec::new();
    for (n, journal) in journals.iter().enumerate() {
        let mut record = QsoRecord::new(format!("SP{n}COL"), "20m", "CW");
        record.qso_date = "20261201".to_string();
        record.time_on = format!("10{n:02}00");
        record.journal_id = journal.clone();
        ids.push(db.insert_qso(&record).unwrap());
    }
    // Rekord bez dziennika (stan sprzed migracji dzienników) — bezpośrednio w bazie.
    db.raw_conn()
        .execute(
            "UPDATE qso_records SET journal_id = NULL WHERE id = ?1",
            [ids[ids.len() - 1]],
        )
        .unwrap();
    let out_dir = dir.path().join("out");
    let exported =
        export_post_migration_qsos(&db, &path, &plan_for(ids.clone()), &out_dir).unwrap();
    assert_eq!(exported.len(), journals.len(), "one file per journal");
    let mut names: Vec<_> = exported.iter().map(|e| e.path.clone()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), journals.len(), "distinct paths: {names:?}");
    for (n, file) in exported.iter().enumerate() {
        assert_eq!(file.count, 1);
        let adif = std::fs::read_to_string(&file.path).unwrap();
        let expected: Vec<String> = journals
            .iter()
            .enumerate()
            .filter(|(_, j)| **j == file.journal_id)
            .map(|(k, _)| format!("SP{k}COL"))
            .collect();
        assert_eq!(expected.len(), 1, "file {n}");
        assert!(
            adif.contains(&expected[0]),
            "{:?} holds {}",
            file.path,
            expected[0]
        );
    }
    let on_disk = std::fs::read_dir(&out_dir).unwrap().count();
    assert_eq!(on_disk, journals.len(), "nothing was overwritten");
}

/// `10B.1a` (`A-HIGH-04`): edycja wyłącznie pól z `qso_extra` (`NOTES`, pola dodatkowe ADIF)
/// po migracji — dodanie, zmiana i usunięcie — czyni QSO zmienionym, więc trafia do ADIF i
/// nie przepada przy powrocie.
#[test]
fn v150_10b1a_d10_qso_extra_edits_count_as_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let journal = {
        let db = LogDatabase::open(&path).unwrap();
        let journal = db.get_active_journal().unwrap().id;
        for (call, time, extra) in [
            ("SP1AAA", "100000", None),
            ("SP2BBB", "101000", Some(("NOTES", "before"))),
            ("SP3CCC", "102000", Some(("APP_TEST_FIELD", "gone soon"))),
            ("SP4DDD", "103000", None),
        ] {
            let mut record = qso(&journal, call, time);
            if let Some((field, value)) = extra {
                record.extra_fields = vec![(field.to_string(), value.to_string())];
            }
            db.insert_qso(&record).unwrap();
        }
        LogDatabase::rollback_migration_12(db.raw_conn()).unwrap();
        journal
    };
    let db = LogDatabase::open(&path).unwrap();
    assert_eq!(read_schema_version(&path).unwrap(), Some(NEW_SCHEMA));
    let edit = |call: &str, fields: Vec<(String, String)>| {
        let id = id_of(&db, &journal, call);
        let mut record = db.get_qso_by_id(id).unwrap().unwrap();
        record.extra_fields = fields;
        db.raw_conn()
            .execute("DELETE FROM qso_extra WHERE qso_id = ?1", [id])
            .unwrap();
        db.update_qso(id, &record).unwrap();
        id
    };
    // SP1AAA: nowe NOTES; SP2BBB: zmienione NOTES; SP3CCC: usunięte pole dodatkowe.
    let a = edit(
        "SP1AAA",
        vec![("NOTES".to_string(), "added after update".to_string())],
    );
    let b = edit("SP2BBB", vec![("NOTES".to_string(), "after".to_string())]);
    let c = edit("SP3CCC", Vec::new());

    let plan = plan_schema_rollback(&path).unwrap().expect("plan");
    let mut expected = vec![a, b, c];
    expected.sort_unstable();
    assert_eq!(plan.changed_ids, expected, "SP4DDD is unchanged");
    assert_eq!(plan.added_ids, Vec::<i64>::new());
    let exported =
        export_post_migration_qsos(&db, &path, &plan, &schema_rollback_dir(&path)).unwrap();
    let adif = std::fs::read_to_string(&exported[0].path).unwrap();
    assert!(adif.contains("added after update"), "{adif}");
    assert!(adif.contains("after"));
    assert!(!adif.contains("gone soon"));
    assert!(!adif.contains("SP4DDD"));
}
