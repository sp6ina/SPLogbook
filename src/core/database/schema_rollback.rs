// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Powrót do poprzedniej wersji programu po migracji schematu (D-10, `v1.5.0` #1).
//!
//! Poprzednia wersja odrzuca bazę o nowszym schemacie (`validate_schema`), więc przed jej
//! uruchomieniem bazę trzeba przywrócić z kopii przedmigracyjnej
//! (`backups/pre-migration/{stem}_pre_migration_v{from}_to_v{to}_{czas}.db`). Ten moduł:
//!
//! 1. wybiera kopię pasującą do bieżącego schematu ([`find_pre_migration_copy`]);
//! 2. porównuje bieżącą bazę z kopią po `id` i po wspólnych kolumnach `qso_records`
//!    ([`plan_schema_rollback`]): QSO dodane po migracji, zmienione po migracji i liczba
//!    usuniętych (migracje są addytywne, więc wiersze sprzed migracji mają w kopii te same
//!    wartości wspólnych kolumn);
//! 3. eksportuje dodane i zmienione QSO do ADIF, osobny plik na dziennik
//!    ([`export_post_migration_qsos`]) — import trafia do jednego wybranego dziennika.
//!
//! Importer ADIF (także w `v1.4.1`) pomija rekord, którego tożsamość (znak, pasmo, emisja,
//! data, czas…) już jest w dzienniku. Dlatego przygotowanie bazy
//! (`BackupManager::prepare_schema_rollback`) usuwa z przywracanej kopii przedmigracyjne
//! wersje QSO zmienionych po migracji: import ADIF wstawia je z edycją zamiast pominąć jako
//! duplikat. QSO usunięte po migracji wracają z kopią — ich liczba trafia do komunikatu.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::core::adif::AdifEngine;
use crate::core::backup::{BackupError, BackupManager};
use crate::core::qso::QsoRecord;

use super::LogDatabase;
use super::migrations::pre_migration_backup_dir;

/// Podkatalog `backups/` na eksport ADIF i bazę przygotowaną do ręcznego przywrócenia.
pub const SCHEMA_ROLLBACK_SUBDIR: &str = "schema-rollback";

/// Kopia przedmigracyjna wskazana do powrotu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreMigrationCopy {
    pub path: PathBuf,
    /// Schemat kopii (wersja poprzedniego programu).
    pub from: i64,
    /// Schemat, do którego zmigrowano bazę po zrobieniu kopii.
    pub to: i64,
    /// Znacznik czasu z nazwy pliku (`%Y%m%d_%H%M%S%.3f`).
    pub stamp: String,
}

/// Plan powrotu: kopia i różnica bieżącej bazy względem kopii.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaRollbackPlan {
    pub copy: PreMigrationCopy,
    /// Schemat bieżącej bazy (równy `copy.to`).
    pub current_schema: i64,
    /// QSO, których nie ma w kopii (zapisane po migracji).
    pub added_ids: Vec<i64>,
    /// QSO obecne w kopii, ale z inną wartością co najmniej jednej wspólnej kolumny.
    pub changed_ids: Vec<i64>,
    /// QSO z kopii usunięte po migracji (wrócą po przywróceniu).
    pub deleted_count: usize,
}

impl SchemaRollbackPlan {
    /// QSO do eksportu ADIF: dodane i zmienione, rosnąco po `id`.
    #[must_use]
    pub fn exported_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .added_ids
            .iter()
            .chain(&self.changed_ids)
            .copied()
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

/// Plik ADIF z QSO jednego dziennika zapisanymi lub zmienionymi po migracji.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedAdif {
    /// Dziennik QSO (`None` — rekordy bez dziennika).
    pub journal_id: Option<String>,
    pub path: PathBuf,
    pub count: usize,
}

/// Katalog eksportu ADIF i bazy przygotowanej do ręcznego przywrócenia.
#[must_use]
pub fn schema_rollback_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
        .join(SCHEMA_ROLLBACK_SUBDIR)
}

/// Rozbiera nazwę kopii przedmigracyjnej bazy `stem`: `(from, to, znacznik czasu)`.
#[must_use]
pub fn parse_pre_migration_name(stem: &str, file_name: &str) -> Option<(i64, i64, String)> {
    let rest = file_name
        .strip_prefix(stem)?
        .strip_prefix("_pre_migration_v")?
        .strip_suffix(".db")?;
    let (from, rest) = rest.split_once("_to_v")?;
    let (to, stamp) = rest.split_once('_')?;
    let from: i64 = from.parse().ok()?;
    let to: i64 = to.parse().ok()?;
    let stamp_ok = !stamp.is_empty()
        && stamp
            .chars()
            .all(|c| c.is_ascii_digit() || c == '_' || c == '.');
    (from >= 1 && from < to && stamp_ok).then(|| (from, to, stamp.to_string()))
}

/// Najnowsza kopia przedmigracyjna bazy `db_path` zmigrowanej do `current_schema`.
#[must_use]
pub fn find_pre_migration_copy(db_path: &Path, current_schema: i64) -> Option<PreMigrationCopy> {
    let stem = db_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("log");
    let entries = fs::read_dir(pre_migration_backup_dir(db_path)).ok()?;
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (from, to, stamp) = parse_pre_migration_name(stem, &name)?;
            (to == current_schema).then(|| PreMigrationCopy {
                path: entry.path(),
                from,
                to,
                stamp,
            })
        })
        .max_by(|a, b| a.stamp.cmp(&b.stamp))
}

/// Wersja schematu pliku bazy odczytana tylko do odczytu (`None` — brak tabeli wersji).
pub fn read_schema_version(db_path: &Path) -> Result<Option<i64>, BackupError> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| BackupError::Validation(format!("Cannot open {}: {e}", db_path.display())))?;
    let has_table = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_version'")
        .and_then(|mut stmt| stmt.exists([]))
        .map_err(|e| BackupError::Validation(format!("Cannot read the schema: {e}")))?;
    if !has_table {
        return Ok(None);
    }
    conn.query_row("SELECT MAX(version) FROM schema_version", [], |row| {
        row.get::<_, Option<i64>>(0)
    })
    .optional()
    .map(Option::flatten)
    .map_err(|e| BackupError::Validation(format!("Cannot read the schema version: {e}")))
}

/// Buduje plan powrotu dla bazy `db_path` (tylko odczyt: baza może być otwarta w programie).
///
/// `Ok(None)` — brak kopii przedmigracyjnej dla bieżącego schematu (nic do cofnięcia).
/// Błąd — kopia istnieje, ale jest uszkodzona, ma inny schemat niż w nazwie albo nie jest
/// dziennikiem SPLogbook: powrót jest wtedy niemożliwy bez interwencji (fail-closed).
pub fn plan_schema_rollback(db_path: &Path) -> Result<Option<SchemaRollbackPlan>, BackupError> {
    let Some(current_schema) = read_schema_version(db_path)? else {
        return Ok(None);
    };
    let Some(copy) = find_pre_migration_copy(db_path, current_schema) else {
        return Ok(None);
    };
    let copy_schema = BackupManager::validate_backup_internal(&copy.path)?;
    if copy_schema != Some(copy.from) {
        return Err(BackupError::Validation(format!(
            "Pre-migration copy {} has schema {copy_schema:?}, expected {} from its name",
            copy.path.display(),
            copy.from
        )));
    }
    BackupManager::require_log_tables(&copy.path)?;

    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| BackupError::Validation(format!("Cannot open {}: {e}", db_path.display())))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| BackupError::Validation(format!("Cannot set busy timeout: {e}")))?;
    // Dołączona baza dziedziczy tryb tylko do odczytu połączenia głównego.
    conn.execute(
        "ATTACH DATABASE ?1 AS pre",
        [copy.path.to_string_lossy().as_ref()],
    )
    .map_err(|e| BackupError::Validation(format!("Cannot attach the pre-migration copy: {e}")))?;
    let diff = diff_against_copy(&conn)
        .map_err(|e| BackupError::Validation(format!("Cannot compare with the copy: {e}")))?;
    Ok(Some(SchemaRollbackPlan {
        copy,
        current_schema,
        added_ids: diff.added,
        changed_ids: diff.changed,
        deleted_count: diff.deleted,
    }))
}

struct Diff {
    added: Vec<i64>,
    changed: Vec<i64>,
    deleted: usize,
}

fn table_columns(conn: &Connection, schema: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('qso_records', ?1)")?;
    stmt.query_map([schema], |row| row.get::<_, String>(0))?
        .collect()
}

fn table_exists(conn: &Connection, schema: &str, table: &str) -> rusqlite::Result<bool> {
    // `schema` pochodzi wyłącznie ze stałych w tym module (`main`, `pre`).
    conn.prepare(&format!(
        "SELECT 1 FROM {schema}.sqlite_master WHERE type = 'table' AND name = ?1"
    ))?
    .exists([table])
}

fn diff_against_copy(conn: &Connection) -> rusqlite::Result<Diff> {
    let ids = |sql: &str| -> rusqlite::Result<Vec<i64>> {
        let mut stmt = conn.prepare(sql)?;
        stmt.query_map([], |row| row.get::<_, i64>(0))?.collect()
    };
    let added = ids("SELECT m.id FROM main.qso_records m \
         WHERE NOT EXISTS (SELECT 1 FROM pre.qso_records p WHERE p.id = m.id) ORDER BY m.id")?;
    let deleted: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pre.qso_records p \
         WHERE NOT EXISTS (SELECT 1 FROM main.qso_records m WHERE m.id = p.id)",
        [],
        |row| row.get(0),
    )?;

    let current = table_columns(conn, "main")?;
    let previous = table_columns(conn, "pre")?;
    let shared: Vec<&String> = current
        .iter()
        .filter(|c| c.as_str() != "id" && previous.contains(c))
        .collect();
    let mut changed = if shared.is_empty() {
        Vec::new()
    } else {
        let differs = shared
            .iter()
            .map(|c| {
                let c = c.replace('"', "\"\"");
                format!("m.\"{c}\" IS NOT p.\"{c}\"")
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        ids(&format!(
            "SELECT m.id FROM main.qso_records m JOIN pre.qso_records p ON p.id = m.id \
             WHERE {differs} ORDER BY m.id"
        ))?
    };
    // `10B.1a` (`A-HIGH-04`): pola spoza kolumn (`NOTES`, pola dodatkowe ADIF) żyją w
    // `qso_extra`. QSO obecne w obu bazach, którego zbiór `(field, value)` dodano, zmieniono
    // albo usunięto po migracji, też jest zmienione — inaczej powrót po cichu cofa edycję.
    if table_exists(conn, "main", "qso_extra")? && table_exists(conn, "pre", "qso_extra")? {
        changed.extend(ids("SELECT DISTINCT d.qso_id FROM (\
                SELECT * FROM (SELECT qso_id, field, value FROM main.qso_extra \
                               EXCEPT SELECT qso_id, field, value FROM pre.qso_extra) \
                UNION ALL \
                SELECT * FROM (SELECT qso_id, field, value FROM pre.qso_extra \
                               EXCEPT SELECT qso_id, field, value FROM main.qso_extra)\
             ) d \
             WHERE EXISTS (SELECT 1 FROM main.qso_records m WHERE m.id = d.qso_id) \
               AND EXISTS (SELECT 1 FROM pre.qso_records p WHERE p.id = d.qso_id)")?);
        changed.sort_unstable();
        changed.dedup();
    }
    Ok(Diff {
        added,
        changed,
        deleted: usize::try_from(deleted).unwrap_or(0),
    })
}

/// Bezpieczna część nazwy pliku z identyfikatora dziennika.
fn file_component(journal: Option<&str>) -> String {
    let raw = journal.unwrap_or("no_journal");
    let safe: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    if safe.is_empty() {
        "journal".to_string()
    } else {
        safe
    }
}

/// Eksportuje QSO dodane i zmienione po migracji z otwartej bazy `db` do `out_dir`, osobny
/// plik ADIF na dziennik. Zapis atomowy (`.tmp` + zmiana nazwy). Brak QSO — brak plików.
///
/// Rekord z planu, którego nie ma już w bazie, przerywa eksport (plan nieaktualny).
pub fn export_post_migration_qsos(
    db: &LogDatabase,
    db_path: &Path,
    plan: &SchemaRollbackPlan,
    out_dir: &Path,
) -> Result<Vec<ExportedAdif>, BackupError> {
    let mut by_journal: BTreeMap<Option<String>, Vec<QsoRecord>> = BTreeMap::new();
    for id in plan.exported_ids() {
        let qso = db
            .get_qso_by_id(id)
            .map_err(|e| BackupError::WriteAdif(format!("Cannot read QSO {id}: {e}")))?
            .ok_or_else(|| {
                BackupError::WriteAdif(format!(
                    "QSO {id} disappeared after the rollback plan was made; try again"
                ))
            })?;
        by_journal
            .entry(qso.journal_id.clone())
            .or_default()
            .push(qso);
    }
    if by_journal.is_empty() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(out_dir).map_err(|e| BackupError::CreateDir(e.to_string()))?;
    let stem = BackupManager::source_stem(db_path);
    let stamp = BackupManager::backup_timestamp();
    let mut written = Vec::with_capacity(by_journal.len());
    // `10B.1a` (`A-HIGH-03`): różne dzienniki mogą dać tę samą bezpieczną część nazwy
    // (`SP6/P` i `SP6_P`, wspólny 48-znakowy prefiks, `no_journal` obok `None`) — każdy plik
    // dostaje własną nazwę (sufiks `_2`, `_3`, …), więc `rename` nigdy nie nadpisze ADIF
    // innego dziennika ani pliku, który już jest w katalogu.
    let mut used: BTreeSet<String> = BTreeSet::new();
    for (journal_id, qsos) in by_journal {
        let base = format!(
            "{stem}_after_v{}_to_v{}_{}_{stamp}",
            plan.copy.from,
            plan.copy.to,
            file_component(journal_id.as_deref())
        );
        let mut name = format!("{base}.adi");
        let mut n = 1u32;
        while used.contains(&name) || out_dir.join(&name).exists() {
            n += 1;
            name = format!("{base}_{n}.adi");
        }
        used.insert(name.clone());
        let path = out_dir.join(&name);
        let tmp = out_dir.join(format!(".{name}.tmp"));
        let result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            AdifEngine::export_to_writer(&qsos, &mut file)?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &path)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            for done in &written {
                let ExportedAdif { path, .. } = done;
                let _ = fs::remove_file(path);
            }
            return Err(BackupError::WriteAdif(format!(
                "Cannot write {}: {e}",
                path.display()
            )));
        }
        written.push(ExportedAdif {
            journal_id,
            path,
            count: qsos.len(),
        });
    }
    Ok(written)
}

/// Testy GUI (D-10): cofa plik bazy do schematu poprzedniej wersji (prawdziwe wycofanie
/// migracji 12 → schemat 11).
#[cfg(test)]
pub(crate) fn downgrade_log_to_previous_schema_for_tests(db_path: &Path) {
    let db = LogDatabase::open(db_path).expect("open log");
    LogDatabase::rollback_migration_12(db.raw_conn()).expect("rollback 12");
}

#[cfg(test)]
mod tests;
