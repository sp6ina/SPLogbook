// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Kopie zapasowe bazy SQLite i eksportu ADIF: ręczne, okresowe, przy zamknięciu programu
// i po nieoczekiwanym zakończeniu poprzedniej sesji.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{
    Connection, OptionalExtension,
    backup::{Backup, StepResult},
};

use crate::core::database::LogDatabase;
use crate::core::i18n::{Msg, key};

#[derive(Debug)]
pub enum BackupError {
    SourceNotFound,
    SamePath,
    CreateDir(String),
    SqliteBackup(String),
    Validation(String),
    Finalize(String),
    WriteAdif(String),
    Restore(String),
    SchemaMismatch { backup: i64, current: i64 },
}

/// Postęp kopii: `Some(ułamek)` w czasie kopiowania stron, `None` przed kontrolą spójności.
/// `false` przerywa kopię.
type CopyProgress<'a> = &'a dyn Fn(Option<f32>) -> bool;

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SourceNotFound => write!(f, "Source database file does not exist"),
            Self::SamePath => {
                write!(
                    f,
                    "Backup destination cannot be identical to source database"
                )
            }
            Self::CreateDir(detail) => write!(f, "Failed to create backup directory: {detail}"),
            Self::SqliteBackup(detail) => write!(f, "SQLite backup failed: {detail}"),
            Self::Validation(detail) => write!(f, "Backup validation failed: {detail}"),
            Self::Finalize(detail) => write!(f, "Failed to finalize backup: {detail}"),
            Self::WriteAdif(detail) => write!(f, "Failed to write ADIF backup: {detail}"),
            Self::Restore(detail) => write!(f, "Restore failed: {detail}"),
            Self::SchemaMismatch { backup, current } => write!(
                f,
                "Backup schema version ({backup}) is newer than supported application schema ({current})"
            ),
        }
    }
}

impl std::error::Error for BackupError {}

impl BackupError {
    pub fn msg(&self) -> Msg {
        Msg::new(key::BACKUP_CREATE_ERROR).arg("err", self.to_string())
    }
}

pub struct BackupManager;

/// Domyślna liczba zachowywanych kopii bazy i kopii ADIF.
pub const DEFAULT_BACKUP_KEEP: usize = 10;
/// Kopie wykonywane po nieoczekiwanym zakończeniu sesji mają osobną, krótszą retencję.
const UNCLEAN_SHUTDOWN_KEEP: usize = 5;

/// Odcisk pliku bazy: czas modyfikacji i rozmiar bazy oraz pliku `-wal`. Jeśli się nie
/// zmienił od ostatniej kopii, kolejna kopia okresowa byłaby identyczna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbFingerprint {
    db: (std::time::SystemTime, u64),
    wal: Option<(std::time::SystemTime, u64)>,
}

impl DbFingerprint {
    pub fn of(db_path: &Path) -> Option<Self> {
        let stat = |path: &Path| {
            let meta = std::fs::metadata(path).ok()?;
            Some((meta.modified().ok()?, meta.len()))
        };
        let mut wal_path = db_path.as_os_str().to_owned();
        wal_path.push("-wal");
        Some(Self {
            db: stat(db_path)?,
            wal: stat(Path::new(&wal_path)),
        })
    }
}

/// Znacznik działającej sesji obok pliku bazy (`<baza>.session`) pod wyłączną blokadą
/// plikową systemu operacyjnego (F-09).
///
/// Program zakłada go przy starcie i usuwa przy poprawnym zamknięciu. Blokada trwa, dopóki
/// proces trzyma uchwyt pliku, i znika razem z procesem, także po awarii. Dlatego:
/// * plik z treścią, którego nikt nie blokuje — poprzednia sesja nie zamknęła się poprawnie
///   (awaria, zabicie procesu, utrata zasilania);
/// * plik zablokowany — działa druga instancja programu na tym samym dzienniku; to nie
///   awaria, a jej znacznika nie wolno ruszać.
#[derive(Debug)]
pub struct SessionMarker {
    path: PathBuf,
    key: PathBuf,
    /// `None` dopiero w trakcie zwalniania.
    file: Option<fs::File>,
}

/// Wynik zakładania znacznika sesji.
#[derive(Debug)]
pub enum SessionStart {
    /// Znacznik należy do tego procesu. `previous_left_open`: poprzednia sesja nie usunęła
    /// swojego znacznika, czyli nie zakończyła się poprawnie.
    Acquired {
        marker: SessionMarker,
        previous_left_open: bool,
    },
    /// Blokadę trzyma inna działająca instancja programu.
    HeldByAnotherInstance,
}

impl SessionMarker {
    pub fn path_for(db_path: &Path) -> PathBuf {
        db_path.with_extension("session")
    }

    /// Inna żywa instancja, która ma otwarty ten dziennik.
    ///
    /// Najpierw PID ze znacznika i pytanie do systemu, czy proces działa. Windows odmawia
    /// jednak odczytu pliku pod blokadą (kod 33), więc sam nieudany odczyt niczego nie dowodzi:
    /// wtedy, i gdy PID nie wskazuje żywego procesu, rozstrzyga sama blokada (`R3-MED-07`).
    /// Blokada bieżącego procesu też odmawia odczytu, dlatego własne znaczniki są znane z
    /// [`held_here`], a nie z pliku.
    pub fn other_instance(db_path: &Path) -> Option<OtherInstance> {
        let path = Self::path_for(db_path);
        if held_here().contains(&marker_key(&path)) {
            return None;
        }
        let content = fs::read_to_string(&path);
        if let Some(pid) = content
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
        {
            // Flatpak liczy procesy od nowa, więc ten sam numer może mieć inny program.
            if pid != std::process::id()
                && let Ok(crate::core::process::ProcessState::Running { .. }) =
                    crate::core::process::process_state(pid)
            {
                return Some(OtherInstance { pid: Some(pid) });
            }
        }
        let file = fs::File::open(&path).ok()?;
        // Blokada współdzielona: dwie takie próby naraz sobie nie przeszkadzają.
        matches!(
            file.try_lock_shared(),
            Err(std::fs::TryLockError::WouldBlock)
        )
        .then_some(OtherInstance { pid: None })
    }

    /// Zakłada znacznik pod blokadą wyłączną. Plik nie jest obcinany przed zdobyciem blokady,
    /// więc druga instancja nie zmienia znacznika działającej sesji.
    pub fn acquire(db_path: &Path) -> std::io::Result<SessionStart> {
        use std::io::Write as _;

        let path = Self::path_for(db_path);
        // `10B.1a` (`A-MED-02`): blokada sprawdzona względem pliku pod ścieżką (Unix) i bez
        // `FILE_SHARE_DELETE` (Windows) — jak znacznik sesji raportów awarii.
        let Some(mut file) = crate::core::crash_report::lock_session_marker(&path)? else {
            return Ok(SessionStart::HeldByAnotherInstance);
        };
        // Proces, który zamyka się poprawnie, opróżnia plik przed zwolnieniem blokady; treść
        // zostaje wyłącznie po sesji zakończonej awarią.
        let previous_left_open = file.metadata()?.len() > 0;
        file.set_len(0)?;
        file.write_all(std::process::id().to_string().as_bytes())?;
        file.flush()?;
        let key = marker_key(&path);
        held_here().insert(key.clone());
        Ok(SessionStart::Acquired {
            marker: Self {
                path,
                key,
                file: Some(file),
            },
            previous_left_open,
        })
    }

    /// Usuwa znacznik przy poprawnym zamknięciu programu. Plik jest opróżniany i usuwany,
    /// zanim blokada zniknie, więc instancja startująca w tej chwili nie uzna tego zamknięcia
    /// za awarię.
    pub fn release(mut self) -> std::io::Result<()> {
        match self.file.take() {
            Some(file) => crate::core::crash_report::release_session_marker(file, &self.path),
            None => Ok(()),
        }
    }
}

impl Drop for SessionMarker {
    fn drop(&mut self) {
        // Uchwyt zamyka się razem ze znacznikiem, więc blokada też już nie jest nasza.
        held_here().remove(&self.key);
    }
}

/// Ta sama ścieżka niezależnie od zapisu (względna, przez dowiązanie). Rozwiązywany jest
/// katalog, bo sam znacznik znika przy zwolnieniu.
fn marker_key(path: &Path) -> PathBuf {
    let dir = path.parent().and_then(|dir| dir.canonicalize().ok());
    match (dir, path.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => path.to_path_buf(),
    }
}

/// Znaczniki, które trzyma ten proces.
fn held_here() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<PathBuf>> {
    static HELD: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    HELD.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Inna działająca instancja programu z tym samym dziennikiem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherInstance {
    /// `None`: blokada jest zajęta, ale numeru procesu nie da się odczytać.
    pub pid: Option<u32>,
}

impl std::fmt::Display for OtherInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.pid {
            Some(pid) => write!(f, "PID {pid}"),
            None => f.write_str("PID unknown"),
        }
    }
}

/// Podkatalog `backups/` na kopie bieżącej bazy zapisywane tuż przed przywróceniem i na
/// kwarantannę uszkodzonych plików (B-04). Nie podlega retencji zwykłych kopii.
pub const PRE_RESTORE_SUBDIR: &str = "pre-restore";

/// Bieżąca baza zabezpieczona przed przywróceniem kopii ([`BackupManager::save_before_restore`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviousDatabase {
    /// Zweryfikowana kopia bieżącej bazy w `backups/pre-restore/`.
    Saved(PathBuf),
    /// Pliku bazy nie było; pozostawione `-wal`/`-shm` trafią do kwarantanny.
    Missing { quarantine_dir: PathBuf },
    /// Bieżąca baza nie przeszła kontroli spójności; jej surowe pliki trafią do kwarantanny.
    Corrupt {
        quarantine_dir: PathBuf,
        reason: String,
    },
}

/// Wynik udanego przywrócenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// Poprzedni stan zapisano jako zweryfikowaną kopię.
    Saved(PathBuf),
    /// Surowe pliki poprzedniej bazy przeniesiono do tego katalogu kwarantanny.
    Quarantined(PathBuf),
    /// Poprzedniej bazy nie było.
    NoPrevious,
}

/// Kopia gotowa do podmiany ([`BackupManager::prepare_restore`]): zweryfikowana, zmigrowana
/// i samowystarczalna (bez `-wal`/`-shm`) w pliku stagingowym obok aktywnej bazy. Porzucona
/// bez [`Self::commit`] usuwa plik stagingowy.
#[derive(Debug)]
pub struct PreparedRestore {
    staging_path: PathBuf,
    target_db_path: PathBuf,
}

impl PreparedRestore {
    /// Etap 3 przywracania: podmienia aktywną bazę na przygotowaną kopię. Żywe połączenie z
    /// bazą musi być już zamknięte. Błąd przywraca poprzedni stan plików, a gdy to się nie
    /// uda, poprzednia baza zostaje w miejscu podanym w błędzie (H-06).
    pub fn commit(self, previous: &PreviousDatabase) -> Result<RestoreOutcome, BackupError> {
        let target = self.target_db_path.as_path();
        match previous {
            PreviousDatabase::Saved(copy) => {
                self.replace_healthy(target)?;
                Ok(RestoreOutcome::Saved(copy.clone()))
            }
            PreviousDatabase::Missing { quarantine_dir }
            | PreviousDatabase::Corrupt { quarantine_dir, .. } => {
                let moved = BackupManager::quarantine(target, quarantine_dir)?;
                if let Err(err) = self.install(target) {
                    let _ = fs::remove_file(target);
                    for side in sidecars(target) {
                        let _ = fs::remove_file(side);
                    }
                    return Err(match BackupManager::release_quarantine(&moved) {
                        Ok(()) => err,
                        Err(e) => BackupError::Restore(format!(
                            "{err}; putting the previous files back failed ({e}). They are kept in {}",
                            quarantine_dir.display()
                        )),
                    });
                }
                Ok(if moved.is_empty() {
                    RestoreOutcome::NoPrevious
                } else {
                    RestoreOutcome::Quarantined(quarantine_dir.clone())
                })
            }
        }
    }

    /// Poprawna bieżąca baza: migawka `.pre_restore_bak` do wycofania, potem podmiana.
    fn replace_healthy(&self, target: &Path) -> Result<(), BackupError> {
        BackupManager::make_self_contained(target)?;
        let rollback = rollback_path(target);
        if let Err(e) = fs::copy(target, &rollback) {
            let _ = fs::remove_file(&rollback);
            return Err(BackupError::Restore(format!(
                "Failed to create safety rollback snapshot: {e}"
            )));
        }
        if let Err(err) = self.install(target) {
            return Err(BackupManager::roll_back(&rollback, target, err));
        }
        let _ = fs::remove_file(&rollback);
        Ok(())
    }

    /// Przenosi plik stagingowy na miejsce bazy i sprawdza wynik.
    fn install(&self, target: &Path) -> Result<(), BackupError> {
        fs::rename(&self.staging_path, target).map_err(|e| {
            BackupError::Restore(format!("Failed to overwrite active database: {e}"))
        })?;
        BackupManager::validate_backup_internal(target)?;
        BackupManager::require_log_tables(target)
    }

    /// Ścieżka do ręcznego przywrócenia (D-10, formaty pakietowe): zapisuje przygotowaną
    /// bazę pod `dest` zamiast podmieniać aktywną. Aktywna baza nie jest zmieniana.
    pub fn keep_as(self, dest: &Path) -> Result<PathBuf, BackupError> {
        if dest.exists() {
            return Err(BackupError::Restore(format!(
                "{} already exists; refusing to overwrite it",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| BackupError::CreateDir(e.to_string()))?;
        }
        fs::rename(&self.staging_path, dest)
            .map_err(|e| BackupError::Restore(format!("Cannot save {}: {e}", dest.display())))?;
        BackupManager::validate_backup_internal(dest)?;
        BackupManager::require_log_tables(dest)?;
        Ok(dest.to_path_buf())
    }

    fn discard_staging(&self) {
        let _ = fs::remove_file(&self.staging_path);
        for side in sidecars(&self.staging_path) {
            let _ = fs::remove_file(side);
        }
    }
}

impl Drop for PreparedRestore {
    fn drop(&mut self) {
        self.discard_staging();
    }
}

/// Plik pomocniczy SQLite obok bazy (`-wal`, `-shm`).
fn sidecar(db_path: &Path, suffix: &str) -> PathBuf {
    let mut name = db_path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn sidecars(db_path: &Path) -> [PathBuf; 2] {
    [sidecar(db_path, "-wal"), sidecar(db_path, "-shm")]
}

/// Migawka bieżącej bazy na czas podmiany (`.{plik}.pre_restore_bak` obok bazy).
fn rollback_path(target_db_path: &Path) -> PathBuf {
    BackupManager::target_dir(target_db_path).join(format!(
        ".{}.pre_restore_bak",
        BackupManager::target_file_name(target_db_path)
    ))
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl BackupManager {
    /// Wersja schematu obsługiwana przy przywracaniu — jedno źródło prawdy z tablicy migracji.
    pub const SUPPORTED_SCHEMA_VERSION: i64 = crate::core::database::LATEST_SCHEMA_VERSION;

    /// Weryfikuje integralność pliku bazy SQLite za pomocą `PRAGMA quick_check(1)`
    /// oraz odczytuje maksymalną wersję schematu.
    pub fn validate_backup_internal(path: &Path) -> Result<Option<i64>, BackupError> {
        if !path.exists() {
            return Err(BackupError::Validation(
                "Backup file does not exist".to_string(),
            ));
        }
        let meta = fs::metadata(path)
            .map_err(|e| BackupError::Validation(format!("Cannot read backup metadata: {e}")))?;
        if meta.len() == 0 {
            return Err(BackupError::Validation(
                "Backup file is empty (0 bytes)".to_string(),
            ));
        }
        // Plik bez nagłówka SQLite jest odrzucany, zanim otworzy go SQLite: przy pozostawionym
        // `-wal` samo otwarcie przebudowałoby `-shm` obok uszkodzonej bazy (B-04, kwarantanna).
        let mut header = [0u8; 16];
        let header_ok = fs::File::open(path)
            .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut header))
            .is_ok_and(|()| &header == b"SQLite format 3\0");
        if !header_ok {
            return Err(BackupError::Validation(
                "The file is not an SQLite database (missing header)".to_string(),
            ));
        }

        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| {
                BackupError::Validation(format!("Cannot open backup for verification: {e}"))
            })?;

        let integrity: String = conn
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .map_err(|e| BackupError::Validation(format!("PRAGMA integrity_check failed: {e}")))?;

        if integrity != "ok" {
            return Err(BackupError::Validation(format!(
                "Integrity check failed: {integrity}"
            )));
        }

        let schema_ver: Option<i64> = conn
            .query_row("SELECT MAX(version) FROM schema_version;", [], |r| r.get(0))
            .optional()
            .unwrap_or(None);

        Ok(schema_ver)
    }

    /// Wykonuje spójną kopię zapasową bazy danych SQLite.
    ///
    /// Używa wyłącznie API `rusqlite::backup::Backup` z `busy_timeout(Duration::from_secs(5))`.
    /// Zgodnie z DATA-006, nigdy nie stosuje niebezpiecznego fallbacku `fs::copy` na żywym pliku WAL.
    /// Kopia jest tworzona w pliku `.tmp`, weryfikowana przez `validate_backup_internal`,
    /// a następnie atomowo przenoszona do nazwy docelowej.
    pub fn backup_database(
        source_db_path: &Path,
        backup_dir: &Path,
    ) -> Result<PathBuf, BackupError> {
        Self::backup_database_keeping(source_db_path, backup_dir, DEFAULT_BACKUP_KEEP)
    }

    /// Jak [`Self::backup_database`], z retencją `keep` najnowszych kopii tej bazy.
    pub fn backup_database_keeping(
        source_db_path: &Path,
        backup_dir: &Path,
        keep: usize,
    ) -> Result<PathBuf, BackupError> {
        let file_stem = Self::source_stem(source_db_path);
        let dest_filename = format!("{file_stem}_backup_{}.db", Self::backup_timestamp());
        let dest_path = Self::write_validated_copy(source_db_path, backup_dir, &dest_filename)?;

        // Rotacja starych kopii z filtrowaniem po file_stem (DATA-006)
        Self::prune_old_backups(backup_dir, file_stem, ".db", keep.max(1)).ok();

        Ok(dest_path)
    }

    /// Po nieoczekiwanym zakończeniu poprzedniej sesji: sprawdza spójność bazy
    /// (`quick_check`) i zapisuje jej kopię `{stem}_unclean_shutdown_{czas}.db`.
    /// Te kopie mają własną retencję i nie wypierają zwykłych kopii.
    pub fn backup_after_unclean_shutdown(
        source_db_path: &Path,
        backup_dir: &Path,
    ) -> Result<PathBuf, BackupError> {
        Self::validate_backup_internal(source_db_path)?;
        let file_stem = Self::source_stem(source_db_path);
        let prefix = format!("{file_stem}_unclean_shutdown_");
        let dest_filename = format!("{prefix}{}.db", Self::backup_timestamp());
        let dest_path = Self::write_validated_copy(source_db_path, backup_dir, &dest_filename)?;
        Self::prune_with_prefix(backup_dir, &prefix, ".db", UNCLEAN_SHUTDOWN_KEEP).ok();
        Ok(dest_path)
    }

    /// Kopia przedmigracyjna (STAGE-V140-S1): ten sam spójny, zweryfikowany i atomowy zapis co
    /// [`Self::backup_database`], ale z nazwą zawierającą wersje schematu
    /// `{stem}_pre_migration_v{from}_to_v{to}_{czas}.db` i **bez rotacji** — kopie sprzed
    /// migracji nie podlegają retencji 10 ostatnich kopii.
    pub fn backup_database_pre_migration(
        source_db_path: &Path,
        backup_dir: &Path,
        from_version: i64,
        to_version: i64,
        progress: CopyProgress<'_>,
    ) -> Result<PathBuf, BackupError> {
        let file_stem = Self::source_stem(source_db_path);
        let dest_filename = format!(
            "{file_stem}_pre_migration_v{from_version}_to_v{to_version}_{}.db",
            Self::backup_timestamp()
        );
        Self::write_copy(source_db_path, backup_dir, &dest_filename, progress)
    }

    pub(crate) fn source_stem(source_db_path: &Path) -> &str {
        source_db_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("log")
    }

    pub(crate) fn backup_timestamp() -> String {
        jiff::Timestamp::now()
            .strftime("%Y%m%d_%H%M%S%.3f")
            .to_string()
    }

    /// Wspólny rdzeń kopii: online backup SQLite do pliku `.tmp`, walidacja `quick_check`,
    /// atomowe przeniesienie do `dest_filename` w `backup_dir`.
    fn write_validated_copy(
        source_db_path: &Path,
        backup_dir: &Path,
        dest_filename: &str,
    ) -> Result<PathBuf, BackupError> {
        Self::write_copy(source_db_path, backup_dir, dest_filename, &|_| true)
    }

    /// Jak [`Self::write_validated_copy`], z postępem. Przerwana kopia nie zostawia pliku.
    fn write_copy(
        source_db_path: &Path,
        backup_dir: &Path,
        dest_filename: &str,
        progress: CopyProgress<'_>,
    ) -> Result<PathBuf, BackupError> {
        if !source_db_path.exists() {
            return Err(BackupError::SourceNotFound);
        }

        fs::create_dir_all(backup_dir).map_err(|e| BackupError::CreateDir(e.to_string()))?;

        // Zabezpieczenie przed zapisaniem kopii do tej samej ścieżki co aktywna baza
        if let (Ok(source_can), Ok(bdir_can)) =
            (source_db_path.canonicalize(), backup_dir.canonicalize())
            && source_can == bdir_can
        {
            return Err(BackupError::SamePath);
        }

        let dest_path = backup_dir.join(dest_filename);
        let tmp_path = backup_dir.join(format!(".{dest_filename}.tmp"));

        let _ = fs::remove_file(&tmp_path);

        // Wykonanie backupu online z limitem czasu na blokadę
        {
            let source = Connection::open_with_flags(
                source_db_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|e| BackupError::SqliteBackup(format!("Cannot open source database: {e}")))?;

            source.busy_timeout(Duration::from_secs(5)).map_err(|e| {
                BackupError::SqliteBackup(format!("Cannot set busy timeout on source: {e}"))
            })?;

            let mut dest = Connection::open(&tmp_path).map_err(|e| {
                BackupError::SqliteBackup(format!("Cannot create temp backup database: {e}"))
            })?;

            dest.busy_timeout(Duration::from_secs(5)).map_err(|e| {
                BackupError::SqliteBackup(format!("Cannot set busy timeout on destination: {e}"))
            })?;

            let backup = Backup::new(&source, &mut dest).map_err(|e| {
                BackupError::SqliteBackup(format!("Cannot initialize SQLite backup: {e}"))
            })?;

            let copied = Self::copy_pages(&backup, progress);
            drop(backup);
            if let Err(e) = copied {
                drop(dest);
                let _ = fs::remove_file(&tmp_path);
                return Err(e);
            }

            // Kopia dziedziczy tryb WAL źródła. Przełączenie na `DELETE` (checkpoint WAL)
            // czyni plik kopii samowystarczalnym: walidacja tylko do odczytu nie zostawia
            // osieroconych plików `-wal` / `-shm` obok kopii (STAGE-V140-S1).
            dest.pragma_update(None, "journal_mode", "DELETE")
                .map_err(|e| {
                    BackupError::SqliteBackup(format!("Cannot finalize backup journal mode: {e}"))
                })?;
        }

        if !progress(None) {
            let _ = fs::remove_file(&tmp_path);
            return Err(BackupError::SqliteBackup("stopped".to_string()));
        }
        // Walidacja spójności kopii przed zatwierdzeniem
        if let Err(val_err) = Self::validate_backup_internal(&tmp_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(val_err);
        }

        // Atomowe przeniesienie z pliku tymczasowego
        fs::rename(&tmp_path, &dest_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            BackupError::Finalize(e.to_string())
        })?;

        Ok(dest_path)
    }

    /// Kopiuje strony porcjami z przerwą na innych użytkowników bazy (jak
    /// `Backup::run_to_completion(100, 25 ms)`), z postępem po każdej porcji.
    fn copy_pages(backup: &Backup<'_, '_>, progress: CopyProgress<'_>) -> Result<(), BackupError> {
        let failed = |detail: String| {
            BackupError::SqliteBackup(format!("SQLite backup step failed: {detail}"))
        };
        loop {
            let step = backup.step(100).map_err(|e| failed(e.to_string()))?;
            let pages = backup.progress();
            let total = pages.pagecount.max(1) as f32;
            if !progress(Some((total - pages.remaining as f32) / total)) {
                return Err(failed("stopped".to_string()));
            }
            if step == StepResult::Done {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Przywraca bazę z kopii `backup_path` w jednym kroku (narzędzia i testy; GUI wywołuje
    /// etapy osobno, bo między nimi zamyka żywe połączenie z bazą):
    /// 1. [`Self::prepare_restore`] — walidacja i staging wybranej kopii,
    /// 2. [`Self::save_before_restore`] — zabezpieczenie bieżącej bazy w `backups/pre-restore/`,
    /// 3. [`PreparedRestore::commit`] — podmiana pliku z wycofaniem przy błędzie.
    pub fn restore_database(
        backup_path: &Path,
        target_db_path: &Path,
    ) -> Result<RestoreOutcome, BackupError> {
        let prepared = Self::prepare_restore(backup_path, target_db_path)?;
        let backup_dir = Self::target_dir(target_db_path).join("backups");
        let previous = Self::save_before_restore(target_db_path, &backup_dir)?;
        prepared.commit(&previous)
    }

    /// Etap 1 przywracania (B-04, B-05, H-06), wykonywany przy wciąż otwartej bazie:
    /// odrzuca bieżącą bazę wskazaną jako kopię (`SamePath`), uszkodzony plik, nowszy schemat
    /// i obcą bazę bez tabeli `qso_records` (np. `callbook_cache.db`). Poprawną kopię kopiuje
    /// do pliku stagingowego obok bazy, migruje ją do bieżącego schematu, sprawdza kompletny
    /// schemat dziennika i zapisuje jako samowystarczalny plik bez `-wal`/`-shm`.
    /// Kopiuje zamkniętą bazę do pliku stagingowego przez API backupu SQLite.
    fn copy_via_sqlite_backup(source_path: &Path, dest_path: &Path) -> Result<(), BackupError> {
        let _ = fs::remove_file(dest_path);
        let source =
            Connection::open_with_flags(source_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| BackupError::Restore(format!("Cannot open backup for copy: {e}")))?;
        source
            .busy_timeout(Duration::from_secs(5))
            .map_err(|e| BackupError::Restore(format!("Cannot set busy timeout on backup: {e}")))?;

        let mut dest = Connection::open(dest_path)
            .map_err(|e| BackupError::Restore(format!("Cannot create staging database: {e}")))?;
        dest.busy_timeout(Duration::from_secs(5)).map_err(|e| {
            BackupError::Restore(format!("Cannot set busy timeout on staging: {e}"))
        })?;

        let backup = Backup::new(&source, &mut dest)
            .map_err(|e| BackupError::Restore(format!("Cannot initialize SQLite backup: {e}")))?;
        backup
            .run_to_completion(100, Duration::from_millis(25), None)
            .map_err(|e| {
                let _ = fs::remove_file(dest_path);
                BackupError::Restore(format!("SQLite backup step failed: {e}"))
            })?;
        drop(backup);
        dest.pragma_update(None, "journal_mode", "DELETE")
            .map_err(|e| {
                BackupError::Restore(format!("Cannot finalize staging journal mode: {e}"))
            })?;
        Ok(())
    }

    pub fn prepare_restore(
        backup_path: &Path,
        target_db_path: &Path,
    ) -> Result<PreparedRestore, BackupError> {
        if let (Ok(backup), Ok(target)) =
            (backup_path.canonicalize(), target_db_path.canonicalize())
            && backup == target
        {
            return Err(BackupError::SamePath);
        }
        // Restore odmawia, gdy dziennik jest otwarty w innej działającej instancji,
        // niezależnie od blokady pojedynczej instancji w main.rs.
        if let Some(other) = SessionMarker::other_instance(target_db_path) {
            return Err(BackupError::Restore(format!(
                "Restore refused: the log is open in another SPLogbook instance ({other}); close it first"
            )));
        }
        let ver = Self::validate_backup_internal(backup_path)?.unwrap_or(0);
        if ver > Self::SUPPORTED_SCHEMA_VERSION {
            return Err(BackupError::SchemaMismatch {
                backup: ver,
                current: Self::SUPPORTED_SCHEMA_VERSION,
            });
        }
        Self::require_log_tables(backup_path)?;

        let rollback = rollback_path(target_db_path);
        if rollback.exists() {
            return Err(BackupError::Restore(format!(
                "A rollback copy from an earlier failed restore is still present: {}. \
                 Move it to a safe place before restoring again",
                rollback.display()
            )));
        }

        let target_dir = Self::target_dir(target_db_path);
        fs::create_dir_all(target_dir).map_err(|e| BackupError::CreateDir(e.to_string()))?;
        let prepared = PreparedRestore {
            staging_path: target_dir.join(format!(
                ".{}.staging_restore.tmp",
                Self::target_file_name(target_db_path)
            )),
            target_db_path: target_db_path.to_path_buf(),
        };
        prepared.discard_staging();

        Self::copy_via_sqlite_backup(backup_path, &prepared.staging_path)?;
        // Plik stagingowy jest kopią `backup_path`, który pozostaje nienaruszony, więc migracja
        // nie potrzebuje kopii przedmigracyjnej. Otwarcie sprawdza też kompletny schemat.
        drop(
            LogDatabase::open_staged_restore(&prepared.staging_path)
                .map_err(|e| BackupError::Restore(format!("Staged migration failed: {e}")))?,
        );
        Self::make_self_contained(&prepared.staging_path)?;
        Self::validate_backup_internal(&prepared.staging_path)?;
        Self::require_log_tables(&prepared.staging_path)?;
        Ok(prepared)
    }

    /// Przygotowanie powrotu do poprzedniej wersji (D-10): kopia przedmigracyjna z planu trafia
    /// do pliku stagingowego **bez migracji** (schemat poprzedniej wersji zostaje), a z kopii
    /// usuwane są przedmigracyjne wersje QSO zmienionych po migracji — import ADIF wstawi je
    /// z edycją, zamiast pominąć jako duplikat. Wynik jest samowystarczalny (bez `-wal`/`-shm`),
    /// sprawdzony (`integrity_check`, schemat `from`, tabela `qso_records`) i gotowy do
    /// [`PreparedRestore::commit`] (po [`Self::save_before_restore`] i zamknięciu połączeń)
    /// albo do [`PreparedRestore::keep_as`]. Aktywna baza nie jest tu zmieniana.
    pub fn prepare_schema_rollback(
        plan: &crate::core::database::schema_rollback::SchemaRollbackPlan,
        target_db_path: &Path,
    ) -> Result<PreparedRestore, BackupError> {
        let copy = &plan.copy;
        if let (Ok(backup), Ok(target)) = (copy.path.canonicalize(), target_db_path.canonicalize())
            && backup == target
        {
            return Err(BackupError::SamePath);
        }
        if let Some(other) = SessionMarker::other_instance(target_db_path) {
            return Err(BackupError::Restore(format!(
                "Rollback refused: the log is open in another SPLogbook instance ({other}); close it first"
            )));
        }
        let ver = Self::validate_backup_internal(&copy.path)?;
        if ver != Some(copy.from) || copy.from >= copy.to {
            return Err(BackupError::Validation(format!(
                "Pre-migration copy {} has schema {ver:?}, expected {}",
                copy.path.display(),
                copy.from
            )));
        }
        Self::require_log_tables(&copy.path)?;
        let rollback = rollback_path(target_db_path);
        if rollback.exists() {
            return Err(BackupError::Restore(format!(
                "A rollback copy from an earlier failed restore is still present: {}. \
                 Move it to a safe place before restoring again",
                rollback.display()
            )));
        }

        let target_dir = Self::target_dir(target_db_path);
        fs::create_dir_all(target_dir).map_err(|e| BackupError::CreateDir(e.to_string()))?;
        let prepared = PreparedRestore {
            staging_path: target_dir.join(format!(
                ".{}.staging_schema_rollback.tmp",
                Self::target_file_name(target_db_path)
            )),
            target_db_path: target_db_path.to_path_buf(),
        };
        prepared.discard_staging();
        Self::copy_via_sqlite_backup(&copy.path, &prepared.staging_path)?;
        Self::drop_pre_edit_versions(&prepared.staging_path, &plan.changed_ids)?;
        Self::make_self_contained(&prepared.staging_path)?;
        let staged = Self::validate_backup_internal(&prepared.staging_path)?;
        if staged != Some(copy.from) {
            return Err(BackupError::Validation(format!(
                "Prepared database has schema {staged:?}, expected {}",
                copy.from
            )));
        }
        Self::require_log_tables(&prepared.staging_path)?;
        Ok(prepared)
    }

    /// Usuwa w pliku stagingowym wiersze `ids` (z kaskadą kluczy obcych jak przy usuwaniu QSO
    /// w programie); liczba usuniętych musi się zgadzać, inaczej całość jest wycofywana.
    fn drop_pre_edit_versions(staging: &Path, ids: &[i64]) -> Result<(), BackupError> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut conn = Connection::open(staging)
            .map_err(|e| BackupError::Restore(format!("Cannot open staging database: {e}")))?;
        conn.busy_timeout(Duration::from_secs(5))
            .and_then(|()| conn.pragma_update(None, "foreign_keys", "ON"))
            .map_err(|e| BackupError::Restore(format!("Cannot prepare staging database: {e}")))?;
        let tx = conn
            .transaction()
            .map_err(|e| BackupError::Restore(format!("Cannot start transaction: {e}")))?;
        let mut removed = 0usize;
        {
            let mut stmt = tx
                .prepare("DELETE FROM qso_records WHERE id = ?1")
                .map_err(|e| BackupError::Restore(format!("Cannot prepare delete: {e}")))?;
            for id in ids {
                removed += stmt.execute([id]).map_err(|e| {
                    BackupError::Restore(format!("Cannot remove the old version of QSO {id}: {e}"))
                })?;
            }
        }
        if removed != ids.len() {
            return Err(BackupError::Restore(format!(
                "Expected to remove {} old QSO versions, removed {removed}",
                ids.len()
            )));
        }
        tx.commit()
            .map_err(|e| BackupError::Restore(format!("Cannot commit staging changes: {e}")))
    }

    /// Etap 2 przywracania (B-04), wykonywany przy wciąż otwartej bazie, po
    /// [`Self::prepare_restore`]. Poprawna bieżąca baza trafia jako zweryfikowana kopia do
    /// `backups/pre-restore/` — bez retencji, więc żadna zwykła kopia (także ta przywracana)
    /// nie jest usuwana. Baza uszkodzona lub brakująca nie blokuje przywracania: jej surowe
    /// pliki zostaną przeniesione do kwarantanny przy podmianie.
    pub fn save_before_restore(
        target_db_path: &Path,
        backup_dir: &Path,
    ) -> Result<PreviousDatabase, BackupError> {
        let pre_restore = backup_dir.join(PRE_RESTORE_SUBDIR);
        let quarantine_dir = pre_restore.join(format!("quarantine_{}", Self::backup_timestamp()));
        if !target_db_path.exists() {
            return Ok(PreviousDatabase::Missing { quarantine_dir });
        }
        if let Err(e) = Self::validate_backup_internal(target_db_path) {
            return Ok(PreviousDatabase::Corrupt {
                quarantine_dir,
                reason: e.to_string(),
            });
        }
        let name = format!(
            "{}_pre_restore_{}.db",
            Self::source_stem(target_db_path),
            Self::backup_timestamp()
        );
        Self::write_validated_copy(target_db_path, &pre_restore, &name).map(PreviousDatabase::Saved)
    }

    /// Plik jest dziennikiem SPLogbook: ma tabelę `qso_records` (H-06).
    pub(crate) fn require_log_tables(path: &Path) -> Result<(), BackupError> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| BackupError::Validation(format!("Cannot open the database: {e}")))?;
        let is_log = conn
            .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'qso_records'")
            .and_then(|mut stmt| stmt.exists([]))
            .map_err(|e| {
                BackupError::Validation(format!("Cannot read the database schema: {e}"))
            })?;
        if is_log {
            Ok(())
        } else {
            Err(BackupError::Validation(
                "The file is not a SPLogbook log database (table qso_records is missing)"
                    .to_string(),
            ))
        }
    }

    /// Przenosi zawartość `-wal` do pliku bazy i wyłącza tryb WAL, a potem sprawdza, że
    /// `-wal` i `-shm` zniknęły. Połączenie z bazą nie może być wtedy otwarte nigdzie indziej.
    fn make_self_contained(db_path: &Path) -> Result<(), BackupError> {
        {
            let conn = Connection::open(db_path).map_err(|e| {
                BackupError::Restore(format!("Cannot open {}: {e}", db_path.display()))
            })?;
            conn.busy_timeout(Duration::from_secs(5)).map_err(|e| {
                BackupError::Restore(format!(
                    "Cannot set busy timeout for {}: {e}",
                    db_path.display()
                ))
            })?;

            // `PRAGMA journal_mode=DELETE` zwraca nowy tryb; sam `pragma_update` gubił
            // wynik, więc baza mogła pozostać w WAL, a sidecary były usuwane bez dowodu.
            let mode: String = conn
                .pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get(0))
                .map_err(|e| {
                    BackupError::Restore(format!(
                        "Cannot checkpoint {} into a single file: {e}",
                        db_path.display()
                    ))
                })?;
            if !mode.eq_ignore_ascii_case("delete") {
                return Err(BackupError::Restore(format!(
                    "Journal mode of {} is '{mode}', expected 'delete'",
                    db_path.display()
                )));
            }

            // Jawny checkpoint z weryfikacją braku blokad: busy != 0 oznacza, że inny
            // proces nadal trzyma bazę i usunięcie sidecarów byłoby utratą danych.
            let busy: i64 = conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |row| row.get(0))
                .map_err(|e| {
                    BackupError::Restore(format!(
                        "Cannot checkpoint WAL of {}: {e}",
                        db_path.display()
                    ))
                })?;
            if busy != 0 {
                return Err(BackupError::Restore(format!(
                    "WAL checkpoint of {} is still busy ({busy}); close other instances and retry",
                    db_path.display()
                )));
            }
        }
        for side in sidecars(db_path) {
            remove_if_exists(&side).map_err(|e| {
                BackupError::Restore(format!("Cannot remove {}: {e}", side.display()))
            })?;
            if side.exists() {
                return Err(BackupError::Restore(format!(
                    "Sidecar {} still exists after checkpoint",
                    side.display()
                )));
            }
        }
        Ok(())
    }

    /// Przywraca bazę z migawki `.pre_restore_bak` po nieudanej podmianie. Gdy kopiowanie
    /// zawiedzie, migawka zostaje na dysku, a błąd podaje jej ścieżkę (H-06).
    fn roll_back(rollback: &Path, target: &Path, cause: BackupError) -> BackupError {
        for side in sidecars(target) {
            let _ = fs::remove_file(side);
        }
        match fs::copy(rollback, target) {
            Ok(_) => {
                let _ = fs::remove_file(rollback);
                cause
            }
            Err(e) => BackupError::Restore(format!(
                "{cause}; rolling back failed ({e}). The previous database is kept at {}",
                rollback.display()
            )),
        }
    }

    /// Przenosi surowe pliki bazy (`-wal`, `-shm`, na końcu `.db`) do katalogu kwarantanny.
    /// Błąd odkłada już przeniesione pliki na miejsce i pozostawia bazę bez zmian.
    fn quarantine(target: &Path, dir: &Path) -> Result<Vec<(PathBuf, PathBuf)>, BackupError> {
        let [wal, shm] = sidecars(target);
        let present: Vec<PathBuf> = [wal, shm, target.to_path_buf()]
            .into_iter()
            .filter(|path| path.exists())
            .collect();
        if present.is_empty() {
            return Ok(Vec::new());
        }
        fs::create_dir_all(dir).map_err(|e| BackupError::CreateDir(e.to_string()))?;
        let mut moved = Vec::with_capacity(present.len());
        for from in present {
            let to = dir.join(from.file_name().unwrap_or_default());
            if let Err(e) = fs::rename(&from, &to) {
                let _ = Self::release_quarantine(&moved);
                return Err(BackupError::Restore(format!(
                    "Cannot move {} to quarantine: {e}",
                    from.display()
                )));
            }
            moved.push((from, to));
        }
        Ok(moved)
    }

    /// Odkłada pliki z kwarantanny na miejsce (wycofanie nieudanej podmiany).
    fn release_quarantine(moved: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
        for (original, quarantined) in moved.iter().rev() {
            fs::rename(quarantined, original)?;
        }
        Ok(())
    }

    fn target_dir(target_db_path: &Path) -> &Path {
        target_db_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }

    fn target_file_name(target_db_path: &Path) -> &str {
        target_db_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("log.db")
    }

    /// Wykonuje kopię zapasową w formacie ADIF
    pub fn backup_adif(adif_content: &str, backup_dir: &Path) -> Result<PathBuf, BackupError> {
        Self::backup_adif_keeping(adif_content, backup_dir, DEFAULT_BACKUP_KEEP)
    }

    /// Jak [`Self::backup_adif`], z retencją `keep` najnowszych kopii ADIF.
    pub fn backup_adif_keeping(
        adif_content: &str,
        backup_dir: &Path,
        keep: usize,
    ) -> Result<PathBuf, BackupError> {
        fs::create_dir_all(backup_dir).map_err(|e| BackupError::CreateDir(e.to_string()))?;

        let timestamp = jiff::Timestamp::now()
            .strftime("%Y%m%d_%H%M%S%.3f")
            .to_string();
        let dest_filename = format!("SPLogbook_backup_{timestamp}.adi");
        let dest_path = backup_dir.join(&dest_filename);
        let tmp_path = backup_dir.join(format!(".{dest_filename}.tmp"));

        fs::write(&tmp_path, adif_content).map_err(|e| BackupError::WriteAdif(e.to_string()))?;
        fs::rename(&tmp_path, &dest_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            BackupError::Finalize(e.to_string())
        })?;
        Self::prune_old_backups(backup_dir, "SPLogbook", ".adi", keep.max(1)).ok();

        Ok(dest_path)
    }

    /// Usuwa najstarsze kopie zapasowe, zachowując maksymalnie `keep_max` plików.
    /// Filtruje ściśle według prefiksu `{stem}_backup_` (DATA-006), dzięki czemu nie usuwa
    /// kopii innych baz danych ani plików o obcej nazwie.
    fn prune_old_backups(
        dir: &Path,
        stem: &str,
        extension: &str,
        keep_max: usize,
    ) -> std::io::Result<()> {
        Self::prune_with_prefix(dir, &format!("{stem}_backup_"), extension, keep_max)
    }

    fn prune_with_prefix(
        dir: &Path,
        expected_prefix: &str,
        extension: &str,
        keep_max: usize,
    ) -> std::io::Result<()> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let is_app_backup = name.starts_with(expected_prefix) && name.ends_with(extension);
            if path.is_file()
                && is_app_backup
                && let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
            {
                entries.push((path, modified));
            }
        }

        // Sortuj od najstarszego do najnowszego
        entries.sort_by_key(|&(_, time)| time);

        if entries.len() > keep_max {
            let to_remove = entries.len() - keep_max;
            for (path, _) in entries.into_iter().take(to_remove) {
                let _ = fs::remove_file(path);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s5_db_with_one_qso(dir: &Path) -> PathBuf {
        let db_path = dir.join("log.db");
        let db = LogDatabase::open(&db_path).unwrap();
        db.insert_qso(&crate::core::qso::QsoRecord {
            callsign: "SP6INA".to_string(),
            ..Default::default()
        })
        .unwrap();
        db_path
    }

    fn s5_count(dir: &Path, prefix: &str) -> usize {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
            .count()
    }

    fn owned_session(db_path: &Path) -> (SessionMarker, bool) {
        match SessionMarker::acquire(db_path).unwrap() {
            SessionStart::Acquired {
                marker,
                previous_left_open,
            } => (marker, previous_left_open),
            SessionStart::HeldByAnotherInstance => panic!("no other instance is running"),
        }
    }

    #[test]
    fn other_instance_ignores_own_dead_and_invalid_markers() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("log.db");
        let marker_path = SessionMarker::path_for(&db_path);

        fs::write(&marker_path, std::process::id().to_string()).unwrap();
        assert_eq!(SessionMarker::other_instance(&db_path), None);

        fs::write(&marker_path, "999999999").unwrap();
        assert_eq!(SessionMarker::other_instance(&db_path), None);

        fs::write(&marker_path, "not-a-pid").unwrap();
        assert_eq!(SessionMarker::other_instance(&db_path), None);
    }

    fn spawn_live_child() -> std::process::Child {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "timeout", "/T", "10"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn child")
        }
        #[cfg(not(windows))]
        {
            std::process::Command::new("sleep")
                .arg("10")
                .spawn()
                .expect("spawn child")
        }
    }

    #[test]
    fn other_instance_detects_a_live_foreign_process() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("log.db");
        let marker_path = SessionMarker::path_for(&db_path);
        let mut child = spawn_live_child();

        fs::write(&marker_path, child.id().to_string()).unwrap();
        let pid = Some(child.id());
        assert_eq!(
            SessionMarker::other_instance(&db_path),
            Some(OtherInstance { pid })
        );

        let _ = child.kill();
        let _ = child.wait();
    }

    /// Pomocnik testu poniżej: trzyma znacznik, dopóki test nie zamknie jego wejścia.
    #[test]
    fn v160_5b_marker_holder_process() {
        use std::io::Read as _;
        let Some(db_path) = std::env::var_os("SPLOG_TEST_HOLD_MARKER") else {
            return;
        };
        let SessionStart::Acquired { marker, .. } =
            SessionMarker::acquire(Path::new(&db_path)).unwrap()
        else {
            panic!("nobody else holds this marker");
        };
        // Jak na Windows: numeru procesu nie da się odczytać.
        marker.file.as_ref().unwrap().set_len(0).unwrap();
        fs::write(Path::new(&db_path).with_extension("ready"), "1").unwrap();
        let _ = std::io::stdin().read(&mut [0_u8; 1]);
        drop(marker);
    }

    /// `R3-MED-07`: żywa instancja jest wykryta po samej blokadzie, a własna sesja nią nie jest.
    #[test]
    fn v160_5b_a_live_instance_is_found_when_its_marker_cannot_be_read() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("log.db");
        assert_eq!(SessionMarker::other_instance(&db_path), None, "no marker");

        let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "core::backup::tests::v160_5b_marker_holder_process",
            ])
            .env("SPLOG_TEST_HOLD_MARKER", &db_path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ready = db_path.with_extension("ready");
        for _ in 0..3000 {
            if ready.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready.exists(), "the second process holds the marker");
        let found = SessionMarker::other_instance(&db_path);
        let refused = BackupManager::prepare_restore(&temp.path().join("x.backup"), &db_path);
        drop(holder.stdin.take());
        holder.wait().unwrap();
        assert_eq!(found, Some(OtherInstance { pid: None }));
        let refused = refused.expect_err("the log is open elsewhere").to_string();
        assert!(refused.contains("another SPLogbook instance"), "{refused}");

        // Po drugim procesie zostaje pusty plik bez blokady.
        assert_eq!(SessionMarker::other_instance(&db_path), None);
        let (marker, _) = owned_session(&db_path);
        marker.file.as_ref().unwrap().set_len(0).unwrap();
        assert_eq!(SessionMarker::other_instance(&db_path), None, "own session");
        drop(marker);
        assert_eq!(SessionMarker::other_instance(&db_path), None);
    }

    #[test]
    fn prepare_restore_refuses_when_another_instance_is_running() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("log.db");
        let marker_path = SessionMarker::path_for(&db_path);
        let mut child = spawn_live_child();
        fs::write(&marker_path, child.id().to_string()).unwrap();

        let result = BackupManager::prepare_restore(&temp.path().join("missing.backup"), &db_path);
        match result {
            Err(error) => assert!(
                error.to_string().contains("another SPLogbook instance"),
                "unexpected error: {error}"
            ),
            Ok(_) => panic!("restore must refuse while another instance is running"),
        }

        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn session_marker_reports_a_session_that_was_not_closed() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("log.db");

        let (marker, left_open) = owned_session(&db_path);
        assert!(!left_open, "first start");
        assert!(SessionMarker::path_for(&db_path).exists());
        marker.release().unwrap();
        assert!(!SessionMarker::path_for(&db_path).exists());

        let (crashed, left_open) = owned_session(&db_path);
        assert!(!left_open, "after a clean close");
        // Brak `release` = awaria: proces znika razem z blokadą, plik ze znacznikiem zostaje.
        drop(crashed);
        let (again, left_open) = owned_session(&db_path);
        assert!(left_open, "after a crash");
        again.release().unwrap();
    }

    /// F-09: dwa równoległe uchwyty tej samej bazy — druga instancja jest wykryta, a nie
    /// brana za awarię, i nie zmienia znacznika pierwszej.
    #[test]
    fn second_instance_is_detected_without_a_false_crash_report() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("log.db");
        let marker_path = SessionMarker::path_for(&db_path);

        let (first, left_open) = owned_session(&db_path);
        assert!(!left_open);
        for _ in 0..3 {
            assert!(matches!(
                SessionMarker::acquire(&db_path).unwrap(),
                SessionStart::HeldByAnotherInstance
            ));
        }
        assert!(
            marker_path.exists(),
            "the running instance keeps its marker"
        );

        first.release().unwrap();
        assert!(!marker_path.exists());
        let (next, left_open) = owned_session(&db_path);
        assert!(
            !left_open,
            "a second instance that started meanwhile is not a crash of the first"
        );
        next.release().unwrap();
    }

    #[test]
    fn only_one_of_two_parallel_starts_owns_the_session() {
        for _ in 0..20 {
            let temp = tempfile::tempdir().unwrap();
            let db_path = std::sync::Arc::new(temp.path().join("log.db"));
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let db_path = db_path.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        barrier.wait();
                        SessionMarker::acquire(&db_path).unwrap()
                    })
                })
                .collect();
            let results: Vec<SessionStart> =
                handles.into_iter().map(|h| h.join().unwrap()).collect();
            let mut owners = 0;
            for result in results {
                match result {
                    SessionStart::Acquired {
                        marker,
                        previous_left_open,
                    } => {
                        owners += 1;
                        assert!(!previous_left_open, "a parallel start is not a crash");
                        marker.release().unwrap();
                    }
                    SessionStart::HeldByAnotherInstance => {}
                }
            }
            assert_eq!(owners, 1, "exactly one start owns the session");
        }
    }

    #[test]
    fn backup_retention_follows_the_configured_count() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = s5_db_with_one_qso(temp.path());
        let dir = temp.path().join("backups");
        for _ in 0..4 {
            BackupManager::backup_database_keeping(&db_path, &dir, 2).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(s5_count(&dir, "log_backup_"), 2);
    }

    #[test]
    fn unclean_shutdown_backup_checks_the_database_and_keeps_its_own_retention() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = s5_db_with_one_qso(temp.path());
        let dir = temp.path().join("backups");
        BackupManager::backup_database_keeping(&db_path, &dir, 1).unwrap();
        for _ in 0..(UNCLEAN_SHUTDOWN_KEEP + 2) {
            BackupManager::backup_after_unclean_shutdown(&db_path, &dir).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            s5_count(&dir, "log_unclean_shutdown_"),
            UNCLEAN_SHUTDOWN_KEEP
        );
        assert_eq!(
            s5_count(&dir, "log_backup_"),
            1,
            "regular backups are untouched"
        );

        let corrupt = temp.path().join("broken.db");
        fs::write(&corrupt, b"not a database").unwrap();
        assert!(BackupManager::backup_after_unclean_shutdown(&corrupt, &dir).is_err());
    }

    #[test]
    fn test_backup_adif() {
        let temp_dir = std::env::temp_dir().join("splog_backup_test_adif");
        let res = BackupManager::backup_adif("ADIF test content", &temp_dir);
        assert!(res.is_ok());
        let path = res.unwrap();
        assert!(path.exists());
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn test_backup_database_consistent() {
        let temp_dir = std::env::temp_dir().join("splog_backup_db_test_consistent");
        let _ = fs::remove_dir_all(&temp_dir);
        let _ = fs::create_dir_all(&temp_dir);
        let source = temp_dir.join("source.db");
        let backup_dir = temp_dir.join("backups");

        // Przygotuj źródłową bazę z danymi w trybie WAL
        {
            let conn = Connection::open(&source).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY);
                 INSERT OR REPLACE INTO schema_version (version) VALUES (7);
                 CREATE TABLE IF NOT EXISTS qso_records (id INTEGER PRIMARY KEY, callsign TEXT NOT NULL);
                 INSERT INTO qso_records (callsign) VALUES ('SP6INA'), ('SQ6ABC');",
            )
            .unwrap();
        }

        let dest = BackupManager::backup_database(&source, &backup_dir).unwrap();
        assert!(dest.exists());
        assert!(
            dest.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("source_backup_")
        );

        // Kopia musi być spójną, otwieralną bazą z tymi samymi danymi.
        let conn = Connection::open(&dest).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM qso_records", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);

        let schema_ver: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(schema_ver, 7);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn backup_of_a_wal_database_leaves_no_sidecar_files() {
        let temp_dir = tempfile::tempdir().unwrap();
        let source = temp_dir.path().join("source.db");
        let backup_dir = temp_dir.path().join("backups");
        {
            let conn = Connection::open(&source).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE schema_version (version INTEGER PRIMARY KEY);
                 INSERT INTO schema_version (version) VALUES (9);
                 CREATE TABLE qso_records (id INTEGER PRIMARY KEY, callsign TEXT NOT NULL);
                 INSERT INTO qso_records (callsign) VALUES ('SP6INA');",
            )
            .unwrap();
        }

        let regular = BackupManager::backup_database(&source, &backup_dir).unwrap();
        let pre_migration =
            BackupManager::backup_database_pre_migration(&source, &backup_dir, 9, 10, &|_| true)
                .unwrap();

        let mut names: Vec<String> = fs::read_dir(&backup_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names.len(),
            2,
            "tylko pliki kopii, bez -wal/-shm/.tmp: {names:?}"
        );
        assert!(regular.to_string_lossy().contains("source_backup_"));
        assert!(
            pre_migration
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("source_pre_migration_v9_to_v10_")
        );
        for path in [&regular, &pre_migration] {
            let conn = Connection::open(path).unwrap();
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM qso_records", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1, "kopia jest samowystarczalna: {}", path.display());
        }
    }

    #[test]
    fn test_backup_database_rejects_nonexistent_source() {
        let temp_dir = std::env::temp_dir().join("splog_backup_test_nonexistent");
        let non_existent = temp_dir.join("ghost.db");
        let res = BackupManager::backup_database(&non_existent, &temp_dir);
        assert!(matches!(res, Err(BackupError::SourceNotFound)));
        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn test_prune_old_backups_only_removes_matching_database_stem() {
        let temp_dir = std::env::temp_dir().join("splog_backup_test_prune");
        let _ = fs::create_dir_all(&temp_dir);

        // Tworzymy pliki dla bazy A oraz dla bazy B
        let file_a1 = temp_dir.join("dbA_backup_20260101_100000.000.db");
        let file_a2 = temp_dir.join("dbA_backup_20260101_110000.000.db");
        let file_a3 = temp_dir.join("dbA_backup_20260101_120000.000.db");
        let file_b1 = temp_dir.join("dbB_backup_20260101_100000.000.db");
        let file_b2 = temp_dir.join("dbB_backup_20260101_110000.000.db");

        fs::write(&file_a1, "a1").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&file_a2, "a2").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&file_a3, "a3").unwrap();

        fs::write(&file_b1, "b1").unwrap();
        fs::write(&file_b2, "b2").unwrap();

        // Rotujemy dbA z limitem keep_max = 2
        BackupManager::prune_old_backups(&temp_dir, "dbA", ".db", 2).unwrap();

        // Najstarszy plik dbA powinien zostać usunięty
        assert!(!file_a1.exists(), "Oldest dbA backup should be pruned");
        assert!(file_a2.exists(), "dbA backup 2 should be preserved");
        assert!(file_a3.exists(), "dbA backup 3 should be preserved");

        // Żaden plik dbB nie może zostać usunięty!
        assert!(file_b1.exists(), "dbB backup 1 must NOT be pruned");
        assert!(file_b2.exists(), "dbB backup 2 must NOT be pruned");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_backup_validation_detects_corrupt_file() {
        let temp_dir = std::env::temp_dir().join("splog_backup_test_corrupt");
        let _ = fs::create_dir_all(&temp_dir);
        let corrupt_path = temp_dir.join("corrupt.db");

        fs::write(
            &corrupt_path,
            b"This is not a SQLite database file, just random garbage text",
        )
        .unwrap();

        let val_res = BackupManager::validate_backup_internal(&corrupt_path);
        assert!(matches!(val_res, Err(BackupError::Validation(_))));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_backup_database_concurrent_writer() {
        let temp_dir = std::env::temp_dir().join("splog_backup_test_concurrent");
        let _ = fs::remove_dir_all(&temp_dir);
        let _ = fs::create_dir_all(&temp_dir);
        let source = temp_dir.join("concurrent.db");
        let backup_dir = temp_dir.join("backups");

        // Przygotuj bazę WAL z tabelą
        {
            let conn = Connection::open(&source).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY);
                 INSERT OR REPLACE INTO schema_version (version) VALUES (7);
                 CREATE TABLE IF NOT EXISTS logs (id INTEGER PRIMARY KEY, msg TEXT NOT NULL);",
            )
            .unwrap();
        }

        // Uruchom wątek zapisujący w tle
        let source_clone = source.clone();
        let stop_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag_clone = stop_flag.clone();
        let writer_started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer_started_clone = writer_started.clone();

        let writer_thread = std::thread::spawn(move || {
            let conn = Connection::open(&source_clone).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            let mut i = 0;
            while !stop_flag_clone.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = conn.execute(
                    "INSERT INTO logs (msg) VALUES (?1)",
                    rusqlite::params![format!("msg_{i}")],
                );
                if i == 0 {
                    writer_started_clone.store(true, std::sync::atomic::Ordering::Release);
                }
                i += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
        });

        // Poczekaj na wstawienie co najmniej jednego rekordu przed rozpoczęciem snapshotu
        let start_wait = std::time::Instant::now();
        while !writer_started.load(std::sync::atomic::Ordering::Acquire)
            && start_wait.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(2));
        }

        // W czasie trwania kolejnych zapisów wykonaj backup
        std::thread::sleep(Duration::from_millis(30));
        let backup_path = BackupManager::backup_database(&source, &backup_dir).unwrap();
        assert!(backup_path.exists());

        // Zatrzymaj wątek zapisujący
        stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        writer_thread.join().unwrap();

        // Walidacja backupu
        let val = BackupManager::validate_backup_internal(&backup_path).unwrap();
        assert_eq!(val, Some(7));

        let backup_conn = Connection::open(&backup_path).unwrap();
        let count: i64 = backup_conn
            .query_row("SELECT COUNT(*) FROM logs", [], |r| r.get(0))
            .unwrap();
        assert!(
            count > 0,
            "Backup must contain rows written before snapshot finalized"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_restore_valid_backup_success() {
        let temp_dir = std::env::temp_dir().join("splog_restore_test_valid");
        let _ = fs::create_dir_all(&temp_dir);
        let active_db = temp_dir.join("active.db");
        let backup_dir = temp_dir.join("backups");

        // 1. Tworzymy aktywną bazę ze schematem i rekordem
        {
            let db = LogDatabase::open(&active_db).unwrap();
            let mut qso = crate::core::qso::QsoRecord::new("SP6INA", "20m", "SSB");
            qso.qso_date = "20260801".to_string();
            qso.time_on = "100000".to_string();
            qso.journal_id = Some("DEFAULT".to_string());
            db.insert_qso(&qso).unwrap();
        }

        // 2. Tworzymy backup
        let backup_path = BackupManager::backup_database(&active_db, &backup_dir).unwrap();

        // 3. Mutujemy aktywną bazę (dodajemy drugi rekord)
        {
            let db = LogDatabase::open(&active_db).unwrap();
            let mut qso2 = crate::core::qso::QsoRecord::new("SQ6ABC", "40m", "CW");
            qso2.qso_date = "20260801".to_string();
            qso2.time_on = "101500".to_string();
            qso2.journal_id = Some("DEFAULT".to_string());
            db.insert_qso(&qso2).unwrap();
            assert_eq!(db.count_all().unwrap(), 2);
        }

        // 4. Przywracamy bazę z backupu
        BackupManager::restore_database(&backup_path, &active_db).unwrap();

        // 5. Weryfikujemy, że aktywna baza ma z powrotem dokładnie 1 rekord z backupu
        {
            let db = LogDatabase::open(&active_db).unwrap();
            assert_eq!(db.count_all().unwrap(), 1);
            let qsos = db.get_recent_qsos(10).unwrap();
            assert_eq!(qsos[0].callsign, "SP6INA");
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_restore_rejects_corrupted_backup_without_touching_target() {
        let temp_dir = std::env::temp_dir().join("splog_restore_test_corrupt");
        let _ = fs::create_dir_all(&temp_dir);
        let active_db = temp_dir.join("active.db");
        let corrupt_backup = temp_dir.join("corrupt_backup.db");

        // 1. Tworzymy aktywną bazę
        {
            let db = LogDatabase::open(&active_db).unwrap();
            let mut qso = crate::core::qso::QsoRecord::new("SP1INTACT", "15m", "FT8");
            qso.qso_date = "20260802".to_string();
            qso.time_on = "120000".to_string();
            qso.journal_id = Some("DEFAULT".to_string());
            db.insert_qso(&qso).unwrap();
        }

        // 2. Tworzymy uszkodzony plik backupu
        fs::write(
            &corrupt_backup,
            b"THIS IS TOTALLY CORRUPTED AND NOT SQLITE DATA",
        )
        .unwrap();

        // 3. Próba restore musi zwrócić błąd walidacji
        let res = BackupManager::restore_database(&corrupt_backup, &active_db);
        assert!(matches!(res, Err(BackupError::Validation(_))));

        // 4. Aktywna baza musi być nienaruszona!
        {
            let db = LogDatabase::open(&active_db).unwrap();
            let qsos = db.get_recent_qsos(10).unwrap();
            assert_eq!(qsos.len(), 1);
            assert_eq!(qsos[0].callsign, "SP1INTACT");
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_restore_rejects_newer_schema_version() {
        let temp_dir = std::env::temp_dir().join("splog_restore_test_future_schema");
        let _ = fs::create_dir_all(&temp_dir);
        let active_db = temp_dir.join("active.db");
        let future_backup = temp_dir.join("future_backup.db");

        // Tworzymy poprawną bazę SQLite z wersją schematu 99
        {
            let conn = Connection::open(&future_backup).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_version (version INTEGER PRIMARY KEY);
                 INSERT INTO schema_version (version) VALUES (99);
                 CREATE TABLE dummy (id INTEGER);",
            )
            .unwrap();
        }

        // Restore musi odrzucić ze SchemaMismatch
        let res = BackupManager::restore_database(&future_backup, &active_db);
        match res {
            Err(BackupError::SchemaMismatch { backup, current }) => {
                assert_eq!(backup, 99);
                assert_eq!(current, crate::core::database::LATEST_SCHEMA_VERSION);
            }
            other => panic!("Expected SchemaMismatch, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }

    fn s17c_log_with(dir: &Path, name: &str, calls: &[&str]) -> PathBuf {
        let path = dir.join(name);
        let db = LogDatabase::open(&path).unwrap();
        for call in calls {
            db.insert_qso(&crate::core::qso::QsoRecord::new(*call, "20m", "CW"))
                .unwrap();
        }
        path
    }

    fn s17c_calls(path: &Path) -> Vec<String> {
        let conn =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut stmt = conn
            .prepare("SELECT callsign FROM qso_records ORDER BY callsign")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn restore_rejects_a_foreign_database_without_qso_records() {
        let temp = tempfile::tempdir().unwrap();
        let active = s17c_log_with(temp.path(), "active.db", &["SP6INA"]);
        let cache = temp.path().join("callbook_cache.db");
        {
            let conn = Connection::open(&cache).unwrap();
            conn.execute_batch(
                "CREATE TABLE CallbookCache (Call TEXT PRIMARY KEY, Name TEXT, LastFetched INTEGER);
                 INSERT INTO CallbookCache VALUES ('SP6INA', 'Mariusz', 0);",
            )
            .unwrap();
        }

        let res = BackupManager::restore_database(&cache, &active);

        assert!(matches!(res, Err(BackupError::Validation(_))), "{res:?}");
        assert_eq!(s17c_calls(&active), ["SP6INA"], "the log is untouched");
        assert!(
            !temp.path().join("backups").exists(),
            "a refused restore saves nothing"
        );
        assert!(!temp.path().join(".active.db.staging_restore.tmp").exists());
    }

    #[test]
    fn restore_rejects_the_active_database_as_its_own_backup() {
        let temp = tempfile::tempdir().unwrap();
        let active = s17c_log_with(temp.path(), "active.db", &["SP6INA"]);

        let res = BackupManager::restore_database(&active, &active);

        assert!(matches!(res, Err(BackupError::SamePath)), "{res:?}");
        assert_eq!(s17c_calls(&active), ["SP6INA"]);
    }

    #[test]
    fn restore_saves_a_healthy_log_outside_the_regular_retention() {
        let temp = tempfile::tempdir().unwrap();
        let target = s17c_log_with(temp.path(), "log.db", &["SP6INA", "DL1ABC"]);
        let dir = temp.path().join("backups");
        // keep = 1: jedyna zwykła kopia jest tą przywracaną.
        let backup = BackupManager::backup_database_keeping(&target, &dir, 1).unwrap();
        {
            let db = LogDatabase::open(&target).unwrap();
            db.insert_qso(&crate::core::qso::QsoRecord::new("OK1XYZ", "15m", "FT8"))
                .unwrap();
        }

        let outcome = BackupManager::restore_database(&backup, &target).unwrap();

        let RestoreOutcome::Saved(copy) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(copy.parent(), Some(dir.join(PRE_RESTORE_SUBDIR).as_path()));
        assert_eq!(s17c_calls(&copy), ["DL1ABC", "OK1XYZ", "SP6INA"]);
        assert_eq!(s17c_calls(&target), ["DL1ABC", "SP6INA"]);
        assert!(backup.exists(), "the chosen copy survives the restore");
        assert_eq!(s5_count(&dir, "log_backup_"), 1);
        assert!(!temp.path().join(".log.db.pre_restore_bak").exists());
        assert!(!temp.path().join(".log.db.staging_restore.tmp").exists());
    }

    #[test]
    fn restore_quarantines_a_corrupt_log_and_installs_the_backup() {
        let temp = tempfile::tempdir().unwrap();
        let source = s17c_log_with(temp.path(), "source.db", &["SP6INA"]);
        let backup = BackupManager::backup_database(&source, &temp.path().join("archive")).unwrap();
        let target = temp.path().join("log.db");
        let garbage = b"garbage ".repeat(128);
        fs::write(&target, &garbage).unwrap();
        fs::write(temp.path().join("log.db-wal"), b"stale").unwrap();

        let outcome = BackupManager::restore_database(&backup, &target).unwrap();

        let RestoreOutcome::Quarantined(dir) = outcome else {
            panic!("{outcome:?}");
        };
        assert!(dir.starts_with(temp.path().join("backups").join(PRE_RESTORE_SUBDIR)));
        assert_eq!(fs::read(dir.join("log.db")).unwrap(), garbage);
        assert_eq!(fs::read(dir.join("log.db-wal")).unwrap(), b"stale");
        assert_eq!(s17c_calls(&target), ["SP6INA"]);
        assert!(backup.exists());
    }

    #[test]
    fn a_failed_rollback_keeps_the_pre_restore_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let snapshot = temp.path().join(".log.db.pre_restore_bak");
        fs::write(&snapshot, b"previous database").unwrap();
        // Miejsce bazy zajmuje katalog: skopiowanie migawki z powrotem się nie uda.
        let target = temp.path().join("log.db");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"x").unwrap();

        let err = BackupManager::roll_back(
            &snapshot,
            &target,
            BackupError::Restore("install failed".to_string()),
        );

        assert_eq!(
            fs::read(&snapshot).unwrap(),
            b"previous database",
            "the only copy of the previous log is kept"
        );
        assert!(err.to_string().contains(".log.db.pre_restore_bak"), "{err}");
    }

    #[test]
    fn a_rollback_snapshot_left_by_an_earlier_failure_is_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let source = s17c_log_with(temp.path(), "source.db", &["SP6INA"]);
        let backup = BackupManager::backup_database(&source, &temp.path().join("archive")).unwrap();
        let target = s17c_log_with(temp.path(), "log.db", &["DL1ABC"]);
        let snapshot = temp.path().join(".log.db.pre_restore_bak");
        fs::write(&snapshot, b"earlier snapshot").unwrap();

        let res = BackupManager::restore_database(&backup, &target);

        assert!(matches!(res, Err(BackupError::Restore(_))), "{res:?}");
        assert_eq!(fs::read(&snapshot).unwrap(), b"earlier snapshot");
        assert_eq!(s17c_calls(&target), ["DL1ABC"]);
    }

    #[test]
    fn test_restore_older_schema_migrates_to_current() {
        let temp_dir = std::env::temp_dir().join("splog_restore_test_older_schema");
        let _ = fs::remove_dir_all(&temp_dir);
        let _ = fs::create_dir_all(&temp_dir);
        let active_db = temp_dir.join("active.db");
        let older_backup = temp_dir.join("v1_backup.db");

        // Tworzymy bazę w schemacie wersji 1 z jednym QSO
        {
            let conn = Connection::open(&older_backup).unwrap();
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY);
                 INSERT OR REPLACE INTO schema_version (version) VALUES (1);",
            )
            .unwrap();
            LogDatabase::migration_1_base_schema(&conn).unwrap();
            conn.execute(
                "INSERT INTO qso_records (callsign, band, mode, qso_date, time_on, rst_sent, rst_rcvd, journal_id)
                 VALUES ('SP5OLD', '20m', 'CW', '20260101', '120000', '599', '599', 'DEFAULT');",
                [],
            )
            .unwrap();
        }

        // Restore bazy w wersji 1 do active_db
        BackupManager::restore_database(&older_backup, &active_db).unwrap();

        // Aktywna baza po restore musi mieć schemat podniesiony do najnowszego i zachowane dane
        {
            let db = LogDatabase::open(&active_db).unwrap();
            let ver = db.current_schema_version().unwrap();
            assert_eq!(
                ver,
                crate::core::database::LATEST_SCHEMA_VERSION,
                "Restored database must be migrated to the latest schema version"
            );
            let qsos = db.get_recent_qsos(10).unwrap();
            assert_eq!(qsos.len(), 1);
            assert_eq!(qsos[0].callsign, "SP5OLD");
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
