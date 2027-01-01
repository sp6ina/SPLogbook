// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Moduł bazy danych SQLite dla logu łączności SPLogbook.
//!
//! Podział na wyspecjalizowane moduły:
//! - `history`: pochodzenie zmian, trwałe cofanie i przeglądanie `qso_history`
//! - `journals`: definicja `Journal` i operacje na profilach dzienników
//! - `migrations`: tablica migracji schematu (`MIGRATIONS`, jedno źródło `LATEST_SCHEMA_VERSION`),
//!   kopia przedmigracyjna i walidacja schematu
//! - `qsl`: obsługa potwierdzeń LoTW i eQSL
//! - `qso_store`: operacje CRUD na rekordach QSO
//! - `schema`: centralna definicja kolumn tabeli, mapowanie wierszy i zapytania SQL
//! - `search`: zaawansowane filtrowanie i wyszukiwanie duplikatów
//! - `stats`: statystyki bazy danych
//! - `upload_checkpoint`: trwałe checkpointy planu uploadu (F-20R / F20-R1)
//! - `upload_queue`: jedna kolejka wysyłki dla wszystkich serwisów (`4B`)
//! - `upload_selection`: dziennikowo ograniczony wybór i zapis statusu uploadu (F-20)

use crate::core::log_use::{LogAlone, LogBusy, LogUse};
use migration_watch::{MigrationStage, MigrationWatch};
use rusqlite::{Connection, Result};
use std::path::Path;

pub mod award_slots;
pub mod confirm_match;
pub mod delta;
pub mod departed;
pub mod handle;
pub mod history;
pub mod journal_change;
pub mod journal_stream;
pub mod journals;
pub mod log_index_sql;
pub mod log_repair;
mod migration_12;
pub use migration_12::{DROPPED_INDEXES, agg_group_by_sql};
pub mod migration_watch;
pub mod migrations;
#[cfg(test)]
mod open_calls_db_tests;
pub mod qsl;
pub mod qso_store;
pub mod replace;
pub mod schema;
pub mod schema_rollback;
pub mod search;
#[cfg(test)]
mod search_tests;
mod stats;
pub mod upload_checkpoint;
pub mod upload_queue;
pub mod upload_selection;

#[cfg(test)]
mod tests;

pub use delta::{BatchKind, DeltaHub, DeltaSink, QsoChange, QsoDelta};
pub use handle::{DbError, DbHandle, DbMode, DbResult, ReadResult, SwapGuard};
pub use history::ChangeOrigin;
pub use journal_stream::ExportStreamError;
pub use journals::Journal;
pub use log_index_sql::IndexRow;
pub use migrations::{LATEST_SCHEMA_VERSION, pre_migration_backup_dir};
pub use search::{AdvancedQsoFilter, QsoCursor, QsoPage, QsoPageStart};

/// Czy otwarcie bazy plikowej ma wykonać kopię przedmigracyjną (STAGE-V140-S1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreMigrationBackup {
    /// Domyślnie: kopia przed każdą zaległą migracją bazy zawierającej QSO.
    Required,
    /// Wyłącznie plik stagingowy przywracania: jest kopią pliku kopii zapasowej, który
    /// pozostaje nienaruszony, więc stan sprzed migracji już istnieje.
    SkipForStagedRestore,
}

/// Menedżer bazy danych SQLite dla logu łączności
pub struct LogDatabase {
    conn: Connection,
    /// Rozgłaszanie `QsoDelta` po `COMMIT` (`v1.5.0` #6; tylko połączenie piszące `DbHandle`).
    hub: Option<std::sync::Arc<delta::DeltaHub>>,
    /// Dzienniki, których znak nie jest pewny; wspólne dla wszystkich połączeń `DbHandle`.
    open_calls: crate::core::open_calls::OpenCalls,
    /// Pochodzenie zapisów w `qso_history` (`with_origin`).
    history_origin: std::cell::Cell<ChangeOrigin>,
    /// Następny `qso_history.action_id` (jedyny pisarz; leniwie z `MAX(action_id)`).
    next_action: std::cell::Cell<Option<i64>>,
    /// Delty odłożone do końca zadania pisarza (`v1.5.0` #6) z flagą „własny `COMMIT`”;
    /// zapisy w transakcji wywołującego idą dalej, jeśli ich wiersz historii przetrwał.
    deferred: std::cell::RefCell<Vec<(delta::QsoDelta, bool)>>,
    /// Zadanie pisarza `DbHandle` w toku: publikacja dopiero po zwolnieniu blokady (#6b).
    defer_publish: std::cell::Cell<bool>,
    /// Zgłoszenie, że ten program ma otwarty plik dziennika. Zwalniane po zamknięciu połączenia.
    log_use: Option<LogUse>,
}

/// Wynik zadania odczytu przerwanego przez zlecającego (`SQLITE_INTERRUPT`): podmiana pliku
/// bazy albo zamknięcie programu (`10B.1b`, `B-05`, `B-06`). GUI nie sięga po typy `rusqlite`
/// (D-29).
pub fn cancelled_read<T>() -> Result<T> {
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
        None,
    ))
}

/// Naruszenie unikalnej tożsamości QSO (`idx_qso_identity_unique`): `SQLITE_CONSTRAINT_UNIQUE`
/// (2067) albo `SQLITE_CONSTRAINT_PRIMARYKEY` (1555).
pub(crate) fn is_identity_conflict(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(e, _) if e.extended_code == 2067 || e.extended_code == 1555
    )
}

impl LogDatabase {
    fn from_conn(conn: Connection) -> Self {
        Self {
            conn,
            hub: None,
            open_calls: crate::core::open_calls::OpenCalls::default(),
            history_origin: std::cell::Cell::new(ChangeOrigin::Unknown),
            next_action: std::cell::Cell::new(None),
            deferred: std::cell::RefCell::new(Vec::new()),
            defer_publish: std::cell::Cell::new(false),
            log_use: None,
        }
    }
}

/// `cache_size` połączenia piszącego: 32 MiB (wartość ujemna = KiB; O12, D-31).
pub const WRITER_CACHE_KIB: i64 = -32_768;
/// `cache_size` każdego czytelnika puli `DbHandle`: 16 MiB.
pub const READER_CACHE_KIB: i64 = -16_384;
/// Żądany `mmap_size`: 256 MiB. Strony z `mmap` są pamięcią plikową (liczą się do `VmRSS`,
/// nie do `RssAnon`), w przeciwieństwie do `cache_size` na stercie.
pub const MMAP_SIZE_BYTES: i64 = 256 * 1024 * 1024;

/// Ustawia `mmap_size` i loguje, gdy SQLite przyjął mniej (np. 0 na platformie bez `mmap`).
/// Wariant A decyzji O14 (`v1.5.0` #6, OWNER 2026-12-11): 256 MiB na pisarzu i na każdym
/// czytelniku puli — najniższy szczyt `RssAnon` i najlepsze czasy (pomiar 6B.1).
fn apply_mmap(conn: &Connection) {
    match conn.query_row(&format!("PRAGMA mmap_size = {MMAP_SIZE_BYTES}"), [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(granted) if granted >= MMAP_SIZE_BYTES => {}
        Ok(granted) => log::warn!("mmap_size: requested {MMAP_SIZE_BYTES} B, granted {granted} B"),
        Err(e) => log::warn!("mmap_size: {e}"),
    }
}

/// Nazwa podkatalogu danych użytkownika z bazami.
pub const DATABASES_SUBDIR: &str = "databases";
/// Nazwa pliku domyślnego dziennika.
pub const DEFAULT_LOG_DB_FILE: &str = "default_log.db";

/// Ścieżka domyślnego dziennika w katalogu danych użytkownika, budowana wyłącznie przez
/// `join` (bez mieszania `\` i `/` w jednym łańcuchu na Windowsie).
#[must_use]
pub fn default_log_db_path(app_data_dir: &Path) -> std::path::PathBuf {
    app_data_dir
        .join(DATABASES_SUBDIR)
        .join(DEFAULT_LOG_DB_FILE)
}

/// Tworzy katalog nadrzędny pliku (rekurencyjnie). Na czystym profilu katalog `databases`
/// nie istnieje — instalatory nie dostarczają już gotowych baz.
pub fn ensure_parent_dir(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent),
        _ => Ok(()),
    }
}

impl LogDatabase {
    /// Surowe SQL wyłącznie w testach (np. symulacja błędu odczytu).
    #[cfg(test)]
    pub(crate) fn execute_batch_for_test(&self, sql: &str) -> rusqlite::Result<()> {
        self.conn.execute_batch(sql)
    }

    /// Otwiera bazę danych SQLite (lub tworzy nową) i inicjalizuje schemat tabel.
    ///
    /// Katalog nadrzędny jest tworzony, jeśli nie istnieje (czysty profil); niepowodzenie
    /// tworzenia katalogu zwraca czytelny błąd `CANTOPEN` z przyczyną, a nie ciche „unable
    /// to open database file”.
    ///
    /// Gdy baza zawiera QSO i ma zaległe migracje, najpierw powstaje zweryfikowana kopia
    /// przedmigracyjna (`backups/pre-migration/`); jej niepowodzenie zwraca błąd bez migracji.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_policy(db_path.as_ref(), PreMigrationBackup::Required, None)
    }

    /// Otwiera plik stagingowy przywracanej kopii (`BackupManager::restore_database`) bez kopii
    /// przedmigracyjnej — źródłowy plik kopii zapasowej pozostaje nienaruszony.
    pub(crate) fn open_staged_restore(db_path: &Path) -> Result<Self> {
        Self::open_with_policy(db_path, PreMigrationBackup::SkipForStagedRestore, None)
    }

    fn open_with_policy(
        db_path: &Path,
        policy: PreMigrationBackup,
        watch: Option<&MigrationWatch>,
    ) -> Result<Self> {
        migration_watch::enter(watch, MigrationStage::Checking)?;
        ensure_parent_dir(db_path).map_err(|e| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(format!(
                    "cannot create directory for {}: {e}",
                    db_path.display()
                )),
            )
        })?;
        // Plik pośredni przywracania nie jest dziennikiem, więc nikt inny go nie otwiera.
        let mut log_use = match policy {
            PreMigrationBackup::Required => LogUse::begin(db_path).map_err(|busy| {
                rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    Some(busy.to_string()),
                )
            })?,
            PreMigrationBackup::SkipForStagedRestore => None,
        };
        // M-02: baza nowsza niż obsługiwana jest odrzucana, zanim cokolwiek zmieni plik.
        Self::reject_newer_schema_read_only(db_path)?;
        let conn = Connection::open(db_path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // Ten sam warunek na zwykłym połączeniu (np. gdy plik wymagał odtworzenia WAL i odczyt
        // tylko do odczytu był niemożliwy) — nadal przed przełączeniem WAL i migracjami.
        Self::reject_newer_schema(&conn)?;
        if let Some(watch) = watch {
            watch.attach(&conn);
        }

        // O14: migracja (kopia przedmigracyjna, WAL wypełnienia, FTS) potrzebuje miejsca na dysku;
        // przy braku miejsca nic się nie zaczyna.
        Self::ensure_space_for_pending_migrations(&conn, db_path)?;

        // Kopia przedmigracyjna przed jakąkolwiek zmianą pliku (także przed przełączeniem WAL).
        if policy == PreMigrationBackup::Required {
            Self::backup_before_pending_migrations(&conn, db_path, watch)?;
        }

        // Włącz tryb WAL (Write-Ahead Logging) dla najwyższej współbieżności i wydajności
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;

        let mut db = Self::from_conn(conn);
        db.init_schema_watched(watch)?;
        if let Some(log_use) = &mut log_use {
            log_use.opened();
        }
        db.log_use = log_use;
        Ok(db)
    }

    /// Otwiera bazę danych w pamięci RAM (np. do testów jednostkowych)
    #[cfg(test)]
    pub fn raw_conn(&self) -> &Connection {
        &self.conn
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut db = Self::from_conn(conn);
        db.init_schema()?;
        Ok(db)
    }

    /// Wyłączność na pliku tego dziennika przed jego podmianą. Gdy ma go też inny program, błąd,
    /// a dziennik pracuje dalej.
    pub(crate) fn exclude_others(&mut self) -> std::result::Result<Option<LogAlone>, LogBusy> {
        match self.log_use.take().map(LogUse::into_alone) {
            None => Ok(None),
            Some(Ok(alone)) => Ok(Some(alone)),
            Some(Err((log_use, busy))) => {
                self.log_use = Some(log_use);
                Err(busy)
            }
        }
    }

    /// Podmiany nie będzie: inne programy znowu mogą otworzyć ten dziennik.
    pub(crate) fn share_again(&mut self, alone: Option<LogAlone>) {
        if let Some(alone) = alone {
            self.log_use = alone.into_use();
        }
    }

    /// Kopia całej bazy w pamięci. Trwa krótko, a praca na niej nie zajmuje wątku bazy.
    pub(crate) fn copy_in_memory(&self) -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        rusqlite::backup::Backup::new(&self.conn, &mut conn)?.step(-1)?;
        let mut copy = Self::from_conn(conn);
        copy.open_calls = self.open_calls.clone();
        Ok(copy)
    }

    /// Włącza albo wyłącza odrzucanie każdego zapisu (`PRAGMA query_only`). Baza zastępcza
    /// po nieudanym ponownym otwarciu pliku nie przyjmuje po cichu żadnego QSO (B-05).
    pub fn set_query_only(&self, on: bool) -> Result<()> {
        self.conn.pragma_update(None, "query_only", on)
    }

    /// Otwiera istniejący plik bazy. Brak pliku jest błędem: ponowne otwarcie nigdy nie
    /// zakłada po cichu nowego, pustego dziennika (B-05).
    pub fn open_existing(path: &Path) -> Result<Self> {
        Self::require_existing_file(path)?;
        Self::open(path)
    }

    /// Błąd `SQLITE_CANTOPEN`, gdy pliku bazy nie ma (B-05).
    pub fn require_existing_file(path: &Path) -> Result<()> {
        if path.is_file() {
            return Ok(());
        }
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some(format!("{} does not exist", path.display())),
        ))
    }

    /// Połączenie tylko do odczytu dla puli [`handle::DbHandle`] (v1.5.0 #3): plik otwarty z
    /// `SQLITE_OPEN_READ_ONLY`, `query_only=ON` i `busy_timeout` 5 s, bez migracji. Schemat
    /// musi mieć dokładnie wersję [`LATEST_SCHEMA_VERSION`] — czytelnik nigdy nie widzi bazy
    /// sprzed migracji ani nowszej.
    pub fn open_reader(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "query_only", true)?;
        // O12: mniejszy cache czytelnika (16 MiB), wspólne strony pliku przez `mmap`.
        conn.pragma_update(None, "cache_size", READER_CACHE_KIB)?;
        apply_mmap(&conn);
        let version = Self::probe_schema_version(&conn)?;
        if version != LATEST_SCHEMA_VERSION {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISMATCH),
                Some(format!(
                    "reader schema v{version} differs from v{LATEST_SCHEMA_VERSION}"
                )),
            ));
        }
        Ok(Self::from_conn(conn))
    }

    /// Wolne miejsce przed zaległymi migracjami bazy z QSO (O14): co najmniej 2× rozmiar pliku
    /// bazy z `-wal` (kopia przedmigracyjna i WAL migracji). Znany brak miejsca to błąd bez
    /// żadnej zmiany pliku; platforma bez pomiaru — ostrzeżenie w logu.
    fn ensure_space_for_pending_migrations(conn: &Connection, db_path: &Path) -> Result<()> {
        if Self::probe_schema_version(conn)? >= LATEST_SCHEMA_VERSION
            || !Self::probe_has_qsos(conn)?
        {
            return Ok(());
        }
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let mut wal = db_path.as_os_str().to_owned();
        wal.push("-wal");
        let db_bytes = size(db_path).saturating_add(size(Path::new(&wal)));
        for (dir, needed) in Self::migration_space_checks(db_path, db_bytes) {
            Self::check_free_space(&dir, needed, crate::core::disk_space::available_space(&dir))?;
        }
        Ok(())
    }

    /// Katalogi i wymagane wolne miejsce przed migracją (`10B.1a`, `A-LOW-03`): wolumen pliku
    /// bazy po rozwiązaniu dowiązań (`canonicalize` — tam powstaje WAL migracji) — 2× rozmiar
    /// bazy z `-wal`, jak dotąd; osobno wolumen kopii przedmigracyjnej (najbliższy istniejący
    /// katalog na drodze do `backups/pre-migration`, np. punkt montowania albo katalog obok
    /// dowiązania) — 1× rozmiar, gdy to inny katalog niż katalog bazy.
    pub(crate) fn migration_space_checks(
        db_path: &Path,
        db_bytes: u64,
    ) -> Vec<(std::path::PathBuf, u64)> {
        fn parent_or_dot(path: &Path) -> &Path {
            match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            }
        }
        let resolved = std::fs::canonicalize(db_path).unwrap_or_else(|_| db_path.to_path_buf());
        let db_dir = parent_or_dot(&resolved).to_path_buf();
        let mut checks = vec![(db_dir.clone(), db_bytes.saturating_mul(2))];
        let backup_dir = migrations::pre_migration_backup_dir(db_path);
        let existing = backup_dir
            .ancestors()
            .find(|dir| dir.is_dir())
            .map(|dir| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        if let Some(copy_dir) = existing
            && copy_dir != db_dir
        {
            checks.push((copy_dir, db_bytes));
        }
        checks
    }

    /// Decyzja kontroli wolnego miejsca (wydzielona dla testów).
    pub(crate) fn check_free_space(
        dir: &Path,
        needed: u64,
        measured: std::io::Result<Option<u64>>,
    ) -> Result<()> {
        match measured {
            Ok(Some(free)) if free < needed => Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
                Some(format!(
                    "not enough free space in {} for the schema migration: {free} B free, \
                     {needed} B needed; the migration was not started and the database is unchanged",
                    dir.display()
                )),
            )),
            Ok(Some(_)) => Ok(()),
            Ok(None) => {
                log::warn!(
                    "free space in {} cannot be measured on this platform; migrating anyway",
                    dir.display()
                );
                Ok(())
            }
            Err(e) => {
                log::warn!("free space in {}: {e}; migrating anyway", dir.display());
                Ok(())
            }
        }
    }

    /// PRAGMA połączenia piszącego (O12): `cache_size` 32 MiB, `mmap_size` 256 MiB dla pliku
    /// (z odczytem faktycznej wartości) i ograniczony `PRAGMA optimize` po migracjach.
    fn apply_writer_pragmas(&self) {
        let _ = self
            .conn
            .pragma_update(None, "cache_size", WRITER_CACHE_KIB);
        if self.file_path().is_some() {
            apply_mmap(&self.conn);
        }
        let _ = self
            .conn
            .execute_batch("PRAGMA analysis_limit=400; PRAGMA optimize=0x10002;");
    }

    /// `PRAGMA optimize` przed zamknięciem (O12): tylko na pliku i nigdy na połączeniu
    /// `query_only` (czytelnicy puli, baza zastępcza).
    pub(crate) fn optimize_before_close(&self) {
        if self.file_path().is_none() || self.is_query_only() {
            return;
        }
        if let Err(e) = self
            .conn
            .execute_batch("PRAGMA analysis_limit=400; PRAGMA optimize;")
        {
            log::warn!("PRAGMA optimize before close: {e}");
        }
    }

    /// Czy połączenie odrzuca zapisy (`PRAGMA query_only`).
    pub(crate) fn is_query_only(&self) -> bool {
        !matches!(
            self.conn
                .query_row("PRAGMA query_only", [], |r| r.get::<_, i64>(0)),
            Ok(0)
        )
    }

    /// Kilka zapytań w jednej transakcji odczytu — spójny obraz bazy (WAL).
    pub fn read_snapshot<T>(&self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        // Wewnątrz otwartej transakcji (np. zagnieżdżona migawka) jest już spójny obraz.
        if !self.conn.is_autocommit() {
            return f(self);
        }
        let snapshot = self.conn.unchecked_transaction()?;
        let out = f(self)?;
        snapshot.commit()?;
        Ok(out)
    }

    /// Wycofuje transakcję pozostawioną otwartą przez przerwaną operację (`DbHandle`).
    pub(crate) fn roll_back_open_transaction(&self) {
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }

    /// Plik bazy tego połączenia; `None` dla bazy w RAM.
    #[must_use]
    pub fn file_path(&self) -> Option<std::path::PathBuf> {
        self.conn
            .path()
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from)
    }

    /// Baza zastępcza na czas podmiany pliku i po nieudanym ponownym otwarciu: w RAM i tylko
    /// do odczytu, więc żadne QSO nie trafia do niej po cichu (B-05).
    pub fn closed_placeholder() -> Result<Self> {
        let db = Self::open_in_memory()?;
        db.set_query_only(true)?;
        Ok(db)
    }

    /// Odczyt wersji schematu przez połączenie tylko do odczytu (M-02). Plik nieistniejący,
    /// pusty albo nieczytelny w tym trybie (np. WAL do odtworzenia po awarii) przechodzi
    /// dalej — decyduje wtedy [`Self::reject_newer_schema`] na zwykłym połączeniu.
    fn reject_newer_schema_read_only(db_path: &Path) -> Result<()> {
        if !std::fs::metadata(db_path).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
            return Ok(());
        }
        let probe =
            Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|conn| {
                    conn.busy_timeout(std::time::Duration::from_secs(5))?;
                    Self::probe_schema_version(&conn)
                });
        match probe {
            Ok(version) => Self::check_supported_version(version),
            Err(e) => {
                log::debug!("read-only schema probe of {}: {e}", db_path.display());
                Ok(())
            }
        }
    }

    /// Odrzuca bazę o wersji schematu nowszej niż obsługiwana, bez modyfikowania pliku.
    fn reject_newer_schema(conn: &Connection) -> Result<()> {
        Self::check_supported_version(Self::probe_schema_version(conn)?)
    }

    fn check_supported_version(version: i64) -> Result<()> {
        if version > LATEST_SCHEMA_VERSION {
            log::error!(
                "Baza ma nowszą wersję schematu {version} (obsługiwana: {LATEST_SCHEMA_VERSION}); plik pozostaje bez zmian"
            );
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(())
    }
}
