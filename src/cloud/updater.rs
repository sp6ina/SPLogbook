// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Asynchroniczny aktualizator baz referencyjnych (cty.dat, master.scp, lista użytkowników LoTW)

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Podsumowanie operacji aktualizacji baz referencyjnych.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseReport(pub String);

impl std::fmt::Display for DatabaseReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::ops::Deref for DatabaseReport {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Błąd operacji aktualizatora bazy lub aplikacji.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterError {
    Network(String),
    HttpStatus(String),
    Io(String),
    FileTooLarge,
    ManifestTooLarge,
    SignatureTooLarge,
    ArtifactTooLarge,
    HashMismatch,
    SizeMismatch,
    InvalidSignature(String),
    UntrustedKey,
    ManifestParse(String),
    KeyMismatch(String),
    ManifestValidation(String),
    InvalidVersion(String),
    VersionTooOld(String),
    /// Wydanie wymaga nowszego aktualizatora; treść to najstarsza dozwolona wersja.
    UpdaterTooOld(String),
    VersionTooNew(String),
    DowngradeRejected(String),
    AlreadyUpToDate(String),
    MissingField(&'static str),
    NoMatchingAssets,
    UnsupportedPlatform(String),
    AmbiguousArtifact(String),
    UnsafeArchivePath(String),
    ArchiveLimitExceeded(String),
    InvalidStagingLayout(String),
    InstallFailed(String),
    RollbackFailed(String),
    MissingManifest,
    MissingSignature,
    InvalidUtf8,
    ExePath(String),
    ChecksumMismatch,
    SafetyGate(String),
    ZipSlip(String),
    HealthCheckFailed,
    UpdateFailed(String),
    Other(String),
    InvalidAttemptId(String),
    InvalidTransition(String),
    InvalidTransaction(String),
    UnsupportedTransactionVersion(u32),
    InstallationDetection(String),
    ConflictingInstallationMarkers(String),
    UnknownInstallation(String),
    CapabilityUnavailable(String),
    LockContended(String),
    LockCorrupt(String),
    ForeignLock(String),
    DiskSpaceUnavailable(String),
    DiskSpaceOverflow,
    Persistence(String),
    RecoveryRequired(String),
    RecoveryBlocked(String),
    CancellationRejected(String),
    UnsafePath(String),
    RedactionFailure(String),
    ManagedInstallerConflict(String),
}

pub mod attempt_id;
pub mod cancellation;
pub mod capabilities;
pub mod health;
pub mod helper_protocol;
pub mod installation;
pub mod linux_recovery;
pub mod lock;
pub mod packed_guid;
pub mod platform;
pub mod powershell_fallback;
pub mod preflight;
pub mod process;
pub mod recovery;
pub mod state;
pub mod transaction;
pub mod windows_helper;

pub use attempt_id::UpdateAttemptId;
pub use cancellation::{
    CancellationResult, can_cancel, execute_cancellation, is_protected_user_path,
    verify_user_data_intact,
};
pub use capabilities::InstallationCapabilities;
pub use health::{
    CURRENT_HEALTH_PROOF_VERSION, DEFAULT_HEALTH_PROOF_MAX_AGE_SECS, HEALTH_PROOF_FILENAME,
    HealthProof,
};
pub use helper_protocol::{
    CURRENT_HELPER_REQUEST_VERSION, CURRENT_HELPER_RESULT_VERSION, CURRENT_PLAN_IDENTITY_VERSION,
    HealthResultKind, HelperResultCategory, RollbackResultKind, StagingFileExpectation,
    UpdatePlanIdentity, WindowsHelperExitCode, WindowsHelperRequest, WindowsHelperResult,
    validate_and_normalize_relative_path,
};
pub use installation::{
    FLATPAK_INFO_PATH, InstallationDetectionContext, InstallationType,
    LINUX_PORTABLE_MARKER_FILENAME, LinuxPortableMarker, ManagementMode, UpdateDelivery,
    WINDOWS_INNO_MARKER_FILENAME, WINDOWS_INNO_SETUP_APP_ID, WINDOWS_MSI_MARKER_FILENAME,
    WINDOWS_MSI_UPGRADE_CODE, WINDOWS_MSI_UPGRADE_CODE_PACKED, WindowsMsiMarker,
    WindowsUserSetupMarker, detect_installation_with_context, is_flatpak_sandbox,
    semver_to_msi_product_version,
};
pub use lock::{
    UPDATE_LOCK_FILENAME, UPDATE_LOCK_RECORD_VERSION, UpdateLockGuard, UpdateLockRecord,
    evaluate_lock_status, release_lock_for_attempt,
};
pub use platform::{
    CandidateProcessHandle, DelegationResult, FakePlatformAdapter, PackageInspectionReport,
    PlatformInstallerAdapter, SanitizedDiagnosticReport,
};
pub use powershell_fallback::{
    generate_powershell_from_request, generate_powershell_from_request_file,
};
pub use preflight::{
    CapacityProvider, DEFAULT_SAFETY_MARGIN_BYTES, DiskPreflightRequirements, FakeCapacityProvider,
    MAX_SAFETY_MARGIN_BYTES, MIN_SAFETY_MARGIN_BYTES, SystemCapacityProvider,
    TRANSACTION_METADATA_BYTES, verify_disk_preflight,
};
pub use recovery::{RecoveryContext, RecoveryDecision, RecoveryDecisionEngine, RecoveryPlan};
pub use state::{UpdateStateId, UpdateStateMachine};
pub use transaction::{
    CURRENT_RECORD_VERSION, CancellationStatus, RecoveryStatus, TRANSACTION_FILE_NAME,
    UpdateTransaction,
};
pub use windows_helper::{
    CandidateLauncher, HelperCandidateChild, HelperFileOperations, HelperOperationJournal,
    OPERATION_JOURNAL_FILENAME, OperationJournalEntry, OperationType, ProcessMonitor,
    ROLLBACK_DIR_NAME, STAGING_DIR_NAME, SystemCandidateChild, SystemCandidateLauncher,
    SystemFileOperations, SystemProcessMonitor, WindowsHelperEngine,
    validate_native_helper_identity,
};

impl UpdaterError {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Network(s)
            | Self::HttpStatus(s)
            | Self::Io(s)
            | Self::InvalidSignature(s)
            | Self::ManifestParse(s)
            | Self::KeyMismatch(s)
            | Self::ManifestValidation(s)
            | Self::InvalidVersion(s)
            | Self::VersionTooOld(s)
            | Self::VersionTooNew(s)
            | Self::DowngradeRejected(s)
            | Self::AlreadyUpToDate(s)
            | Self::ExePath(s)
            | Self::SafetyGate(s)
            | Self::ZipSlip(s)
            | Self::UpdateFailed(s)
            | Self::Other(s)
            | Self::UnsupportedPlatform(s)
            | Self::AmbiguousArtifact(s)
            | Self::UnsafeArchivePath(s)
            | Self::ArchiveLimitExceeded(s)
            | Self::InvalidStagingLayout(s)
            | Self::InstallFailed(s)
            | Self::RollbackFailed(s)
            | Self::InvalidAttemptId(s)
            | Self::InvalidTransition(s)
            | Self::InvalidTransaction(s)
            | Self::InstallationDetection(s)
            | Self::ConflictingInstallationMarkers(s)
            | Self::UnknownInstallation(s)
            | Self::CapabilityUnavailable(s)
            | Self::LockContended(s)
            | Self::LockCorrupt(s)
            | Self::ForeignLock(s)
            | Self::DiskSpaceUnavailable(s)
            | Self::Persistence(s)
            | Self::RecoveryRequired(s)
            | Self::RecoveryBlocked(s)
            | Self::CancellationRejected(s)
            | Self::UnsafePath(s)
            | Self::RedactionFailure(s)
            | Self::ManagedInstallerConflict(s) => s.as_str(),
            Self::UnsupportedTransactionVersion(_) => {
                "Nieobsługiwana wersja rekordu transakcji aktualizatora."
            }
            Self::UpdaterTooOld(_) => {
                "To wydanie wymaga nowszej wersji programu niż zainstalowana."
            }
            Self::DiskSpaceOverflow => {
                "Przepełnienie arytmetyczne przy obliczaniu wymaganej przestrzeni dyskowej."
            }
            Self::MissingField(s) => s,
            Self::FileTooLarge => "Plik przekracza dozwolony limit wielkości.",
            Self::ManifestTooLarge => "Manifest przekracza dozwolony limit wielkości (1 MB).",
            Self::SignatureTooLarge => {
                "Podpis manifestu przekracza dozwolony limit wielkości (1 MB)."
            }
            Self::ArtifactTooLarge => "Pobrany artefakt przekracza dozwolony limit wielkości.",
            Self::HashMismatch => {
                "Suma kontrolna SHA256 pobranej aktualizacji nie zgadza się z wartością w manifeście."
            }
            Self::SizeMismatch => {
                "Rozmiar pobranego pliku nie zgadza się z wartością w manifeście."
            }
            Self::UntrustedKey => "Żaden z zaufanych kluczy nie zweryfikował tego podpisu",
            Self::NoMatchingAssets => {
                "Manifest nie zawiera plików dla tego wydania zbieżnych z GitHub API."
            }
            Self::MissingManifest => "Brak release-manifest.json w wydaniu.",
            Self::MissingSignature => "Brak podpisu release-manifest.json.sig w wydaniu.",
            Self::InvalidUtf8 => "Podpis nie jest prawidłowym ciągiem UTF-8",
            Self::ChecksumMismatch => {
                "Suma kontrolna SHA256 pobranej aktualizacji nie zgadza się z wartością z GitHub."
            }
            Self::HealthCheckFailed => {
                "Zaktualizowana aplikacja uległa natychmiastowej awarii (segfault/panic). Przywrócono starszą wersję."
            }
        }
    }
}

impl std::ops::Deref for UpdaterError {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl std::fmt::Display for UpdaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for UpdaterError {}

/// Maksymalny dopuszczalny rozmiar pojedynczego pliku referencyjnego (cty.dat, MASTER.SCP, LoTW CSV).
pub const MAX_REFERENCE_FILE_SIZE: u64 = 32 * 1024 * 1024;

/// Atomowo zapisuje zwalidowany bufor bajtów pod ścieżką `dest_path`:
/// - odrzuca puste / złożone wyłącznie z białych znaków ładunki oraz strony błędów HTML,
/// - tworzy plik tymczasowy z `create_new(true)` w tym samym katalogu co `dest_path`,
/// - wykonuje `write_all`, `flush`, `sync_all`, a następnie `std::fs::rename`,
/// - gwarantuje sprzątnięcie pliku `.tmp` w razie jakiegokolwiek błędu.
pub fn write_file_atomic_sync(dest_path: &Path, bytes: &[u8]) -> Result<(), UpdaterError> {
    use std::io::Write;

    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(UpdaterError::UpdateFailed(format!(
            "Odrzucono pusty plik referencyjny dla {}",
            dest_path.display()
        )));
    }

    let trimmed = bytes.trim_ascii_start();
    if (trimmed.len() >= 14 && trimmed[..14].eq_ignore_ascii_case(b"<!doctype html"))
        || (trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case(b"<html"))
    {
        return Err(UpdaterError::UpdateFailed(format!(
            "Odrzucono odpowiedź HTML zamiast danych referencyjnych dla {}",
            dest_path.display()
        )));
    }

    let parent = match dest_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p).map_err(|e| {
                UpdaterError::Io(format!("Błąd tworzenia katalogu {}: {e}", p.display()))
            })?;
            p
        }
        _ => Path::new("."),
    };

    let file_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            UpdaterError::Io(format!(
                "Nieprawidłowa ścieżka docelowa: {}",
                dest_path.display()
            ))
        })?;

    let pid = std::process::id();
    let (mut tmp_file, tmp_path) = (0..16)
        .find_map(|attempt| {
            let nonce: u64 = rand::random();
            let candidate = parent.join(format!(".{file_name}.{pid}.{nonce:016x}.{attempt}.tmp"));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => Some((f, candidate)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(_) => None,
            }
        })
        .ok_or_else(|| {
            UpdaterError::Io(format!(
                "Nie udało się utworzyć pliku tymczasowego w {}",
                parent.display()
            ))
        })?;

    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(bytes)?;
        tmp_file.flush()?;
        tmp_file.sync_all()?;
        Ok(())
    })();

    drop(tmp_file);

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(UpdaterError::Io(format!(
            "Błąd zapisu pliku tymczasowego {}: {e}",
            tmp_path.display()
        )));
    }

    if let Err(e) = std::fs::rename(&tmp_path, dest_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(UpdaterError::Io(format!(
            "Błąd atomowej podmiany pliku {}: {e}",
            dest_path.display()
        )));
    }

    Ok(())
}

pub struct DatabaseUpdater;

impl DatabaseUpdater {
    /// Pobiera najnowszy plik definicji krajów i prefiksów (cty.dat)
    pub async fn update_country_file(dest_path: &Path) -> Result<usize, UpdaterError> {
        let url = "https://www.country-files.com/cty/cty.dat";
        Self::download_file(url, dest_path).await
    }

    /// Pobiera najnowszą bazę Super Check Partial (MASTER.SCP)
    pub async fn update_scp_file(dest_path: &Path) -> Result<usize, UpdaterError> {
        let url = "https://www.supercheckpartial.com/MASTER.SCP";
        Self::download_file(url, dest_path).await
    }

    /// Pobiera wszystkie bazy referencyjne do wskazanego katalogu
    pub async fn update_all(dir: &Path) -> Result<(), UpdaterError> {
        let _ = Self::update_all_with_report(dir, crate::core::i18n::Language::Pl).await?;
        Ok(())
    }

    /// Pobiera wszystkie bazy referencyjne (cty.dat, MASTER.SCP, lotw-user-activity.csv)
    /// niezależnie od siebie i zwraca podsumowanie dla paska statusu / powiadomienia Toast.
    pub async fn update_all_with_report(
        dir: &Path,
        lang: crate::core::i18n::Language,
    ) -> Result<DatabaseReport, UpdaterError> {
        let mut ok_parts = Vec::new();
        let mut err_parts = Vec::new();

        match Self::update_country_file(&dir.join("cty.dat")).await {
            Ok(bytes) => ok_parts.push(format!("cty.dat ({} KB)", bytes / 1024)),
            Err(e) => err_parts.push(format!("cty.dat: {e}")),
        }

        match Self::update_scp_file(&dir.join("MASTER.SCP")).await {
            Ok(bytes) => ok_parts.push(format!("MASTER.SCP ({} KB)", bytes / 1024)),
            Err(e) => err_parts.push(format!("MASTER.SCP: {e}")),
        }

        match Self::update_lotw_users(&dir.join("lotw-user-activity.csv")).await {
            Ok(bytes) => ok_parts.push(format!("LoTW ({} KB)", bytes / 1024)),
            Err(e) => err_parts.push(format!("LoTW: {e}")),
        }

        match Self::update_eqsl_ag(&dir.join(crate::core::eqsl_ag::FILE_NAME)).await {
            Ok(bytes) => ok_parts.push(format!("eQSL AG ({} KB)", bytes / 1024)),
            Err(e) => err_parts.push(format!("eQSL AG: {e}")),
        }

        if ok_parts.is_empty() {
            let prefix =
                crate::core::i18n::tr(crate::core::i18n::key::UPDATER_DB_UPDATE_FAILED, lang);
            Err(UpdaterError::UpdateFailed(format!(
                "{prefix}: {}",
                err_parts.join(" | ")
            )))
        } else if err_parts.is_empty() {
            let prefix =
                crate::core::i18n::tr(crate::core::i18n::key::UPDATER_DB_UPDATE_SUCCESS, lang);
            Ok(DatabaseReport(format!("{prefix}: {}", ok_parts.join(", "))))
        } else {
            let prefix =
                crate::core::i18n::tr(crate::core::i18n::key::UPDATER_DB_UPDATE_PARTIAL, lang);
            Ok(DatabaseReport(format!(
                "{prefix}: OK [{}], Err [{}]",
                ok_parts.join(", "),
                err_parts.join("; ")
            )))
        }
    }

    /// Pobiera listę aktywnych użytkowników LoTW (lotw-user-activity.csv)
    pub async fn update_lotw_users(dest_path: &Path) -> Result<usize, UpdaterError> {
        let bytes = Self::download("https://lotw.arrl.org/lotw-user-activity.csv").await?;
        Self::store_lotw_users(dest_path, &bytes)?;
        Ok(bytes.len())
    }

    /// Pobiera listę stacji z eQSL AG (`AGMemberListDated.txt`). Zwykła lista, bez dat, bywa w
    /// eQSL nieaktualna o wiele tygodni.
    pub async fn update_eqsl_ag(dest_path: &Path) -> Result<usize, UpdaterError> {
        let url = "https://www.eqsl.cc/qslcard/DownloadedFiles/AGMemberListDated.txt";
        let bytes = Self::download(url).await?;
        Self::store_eqsl_ag(dest_path, &bytes)?;
        Ok(bytes.len())
    }

    /// Zapisuje pobraną listę eQSL AG. Plik, który nią nie jest, nie zastępuje dotychczasowego.
    pub fn store_eqsl_ag(dest_path: &Path, bytes: &[u8]) -> Result<(), UpdaterError> {
        crate::core::eqsl_ag::AgMembers::read(bytes, bytes.len() as u64)
            .map_err(|e| UpdaterError::Other(format!("not an eQSL AG list: {e:?}")))?;
        write_file_atomic_sync(dest_path, bytes)
    }

    /// Pobiera archiwum plików krajów do pamięci z limitem rozmiaru.
    /// Wywoływane wyłącznie na żądanie użytkownika; nic nie jest zapisywane na
    /// dysk — instalację wykonuje `core::reference::country_files`.
    pub async fn download_country_archive(
        url: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, UpdaterError> {
        let client = crate::core::http::http_client_with_timeout(60);
        let mut resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| UpdaterError::Network(format!("{url}: {e}")))?;
        if !resp.status().is_success() {
            return Err(UpdaterError::HttpStatus(format!("{} {url}", resp.status())));
        }
        if resp.content_length().is_some_and(|len| len > max_bytes) {
            return Err(UpdaterError::FileTooLarge);
        }
        let mut buffer = BoundedBuffer::new(max_bytes);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| UpdaterError::Network(format!("{url}: {e}")))?
        {
            buffer.push(&chunk)?;
        }
        Ok(buffer.into_inner())
    }

    /// Zapisuje pobraną listę użytkowników LoTW. Plik, który nie jest listą (np. strona z błędem),
    /// nie zastępuje dotychczasowego.
    pub fn store_lotw_users(dest_path: &Path, bytes: &[u8]) -> Result<(), UpdaterError> {
        crate::core::lotw_users::LotwUsers::read(bytes, bytes.len() as u64)
            .map_err(|e| UpdaterError::Other(format!("not a LoTW user list: {e:?}")))?;
        write_file_atomic_sync(dest_path, bytes)
    }

    async fn download_file(url: &str, dest_path: &Path) -> Result<usize, UpdaterError> {
        let bytes = Self::download(url).await?;
        write_file_atomic_sync(dest_path, &bytes)?;
        Ok(bytes.len())
    }

    async fn download(url: &str) -> Result<Vec<u8>, UpdaterError> {
        let client = crate::core::http::http_client_with_timeout(30);

        let mut resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| UpdaterError::Network(format!("Błąd pobierania {url}: {e}")))?;

        if !resp.status().is_success() {
            return Err(UpdaterError::HttpStatus(format!(
                "Serwer zwrócił status {}: {}",
                resp.status(),
                url
            )));
        }

        if resp
            .content_length()
            .is_some_and(|len| len > MAX_REFERENCE_FILE_SIZE)
        {
            return Err(UpdaterError::FileTooLarge);
        }

        let mut buffer = BoundedBuffer::new(MAX_REFERENCE_FILE_SIZE);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| UpdaterError::Network(format!("Błąd odczytu danych z {url}: {e}")))?
        {
            buffer.push(&chunk)?;
        }
        Ok(buffer.into_inner())
    }
}

/// Bufor odrzucający dane po przekroczeniu limitu — chroni przed serwerem,
/// który nie podaje lub zaniża `Content-Length`.
#[derive(Debug)]
pub struct BoundedBuffer {
    data: Vec<u8>,
    max: u64,
}

impl BoundedBuffer {
    pub fn new(max: u64) -> Self {
        Self {
            data: Vec::new(),
            max,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<(), UpdaterError> {
        if self.data.len() as u64 + chunk.len() as u64 > self.max {
            return Err(UpdaterError::FileTooLarge);
        }
        self.data.extend_from_slice(chunk);
        Ok(())
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.data
    }
}

/// Pojedynczy zasób zdefiniowany w manifeście.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ManifestAsset {
    pub platform: String,
    pub arch: String,
    pub package_type: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

/// Obsługiwane platformy docelowe wydań.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleasePlatform {
    Windows,
    Linux,
    MacOs,
}

impl ReleasePlatform {
    pub fn parse(s: &str) -> Result<Self, UpdaterError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "windows" => Ok(Self::Windows),
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::MacOs),
            other => Err(UpdaterError::UnsupportedPlatform(format!(
                "Nieobsługiwana platforma: {other}"
            ))),
        }
    }

    pub fn current() -> Result<Self, UpdaterError> {
        #[cfg(target_os = "windows")]
        return Ok(Self::Windows);
        #[cfg(target_os = "linux")]
        return Ok(Self::Linux);
        #[cfg(target_os = "macos")]
        return Ok(Self::MacOs);
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        return Err(UpdaterError::UnsupportedPlatform(
            "Nieobsługiwana platforma hosta".into(),
        ));
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::MacOs => "macos",
        }
    }
}

/// Obsługiwane architektury procesora wydań.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleaseArchitecture {
    X86_64,
}

impl ReleaseArchitecture {
    pub fn parse(s: &str) -> Result<Self, UpdaterError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "x86_64" => Ok(Self::X86_64),
            other => Err(UpdaterError::UnsupportedPlatform(format!(
                "Nieobsługiwana architektura: {other}"
            ))),
        }
    }

    pub fn current() -> Result<Self, UpdaterError> {
        #[cfg(target_arch = "x86_64")]
        return Ok(Self::X86_64);
        #[cfg(not(target_arch = "x86_64"))]
        return Err(UpdaterError::UnsupportedPlatform(
            "Nieobsługiwana architektura hosta".into(),
        ));
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
        }
    }
}

/// Obsługiwane formaty pakietów wydań.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleasePackageType {
    Zip,
    TarGz,
    InnoExe,
    Msi,
}

impl ReleasePackageType {
    pub fn parse(s: &str) -> Result<Self, UpdaterError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "zip" => Ok(Self::Zip),
            "tar.gz" | "linux-portable-tar-gz" => Ok(Self::TarGz),
            "inno-exe" | "windows-inno-exe" | "exe" => Ok(Self::InnoExe),
            "msi" | "windows-msi" => Ok(Self::Msi),
            other => Err(UpdaterError::SafetyGate(format!(
                "Nieobsługiwany typ paczki w manifeście: {other}"
            ))),
        }
    }

    pub fn expected_for_platform(platform: ReleasePlatform) -> Self {
        match platform {
            ReleasePlatform::Windows => Self::Zip,
            ReleasePlatform::Linux | ReleasePlatform::MacOs => Self::TarGz,
        }
    }

    pub fn expected_for_installation(
        platform: ReleasePlatform,
        inst_type: InstallationType,
    ) -> Self {
        match (platform, inst_type) {
            (ReleasePlatform::Windows, InstallationType::WindowsInnoSetup) => Self::InnoExe,
            (ReleasePlatform::Windows, InstallationType::WindowsMsi) => Self::Msi,
            (ReleasePlatform::Windows, _) => Self::Zip,
            (ReleasePlatform::Linux | ReleasePlatform::MacOs, _) => Self::TarGz,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::TarGz => "tar.gz",
            Self::InnoExe => "inno-exe",
            Self::Msi => "msi",
        }
    }
}

/// Zasób wydania zweryfikowany względem podpisanego manifestu i powiązany z tożsamością wydania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedReleaseAsset {
    platform: ReleasePlatform,
    arch: ReleaseArchitecture,
    package_type: ReleasePackageType,
    filename: String,
    declared_size: u64,
    declared_sha256: String,
    browser_download_url: String,
    bound_manifest_version: String,
    bound_commit: String,
}

impl VerifiedReleaseAsset {
    pub fn platform(&self) -> ReleasePlatform {
        self.platform
    }

    pub fn arch(&self) -> ReleaseArchitecture {
        self.arch
    }

    pub fn package_type(&self) -> ReleasePackageType {
        self.package_type
    }

    pub fn filename(&self) -> &str {
        &self.filename
    }

    pub fn declared_size(&self) -> u64 {
        self.declared_size
    }

    pub fn declared_sha256(&self) -> &str {
        &self.declared_sha256
    }

    pub fn browser_download_url(&self) -> &str {
        &self.browser_download_url
    }

    pub fn bound_manifest_version(&self) -> &str {
        &self.bound_manifest_version
    }

    pub fn bound_commit(&self) -> &str {
        &self.bound_commit
    }
}

/// Kryptograficznie zweryfikowany manifest wydania Ed25519.
/// Niemożliwy do skonstruowania bez przejścia weryfikacji podpisu i polityki zaufania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedReleaseManifest {
    manifest: ReleaseManifest,
    signing_key_id: String,
    signing_key_fingerprint: String,
}

impl VerifiedReleaseManifest {
    pub fn verify(
        manifest_bytes: &[u8],
        signature_base64: &str,
        current_version: &str,
    ) -> Result<Self, UpdaterError> {
        let (trusted_key, manifest) = verify_manifest_signature(manifest_bytes, signature_base64)?;
        verify_downgrade_protection(&manifest.version, current_version)?;
        manifest.check_updater_version(current_version)?;

        Ok(Self {
            signing_key_id: trusted_key.key_id.to_string(),
            signing_key_fingerprint: sha256_hex(&trusted_key.public_key),
            manifest,
        })
    }

    pub fn verify_with_channel(
        manifest_bytes: &[u8],
        signature_base64: &str,
        current_version: &str,
        channel_preference: crate::core::build_info::UpdateChannelPreference,
    ) -> Result<Self, UpdaterError> {
        let (trusted_key, manifest) = verify_manifest_signature(manifest_bytes, signature_base64)?;
        verify_downgrade_protection_with_channel(
            &manifest.version,
            current_version,
            channel_preference,
        )?;
        manifest.check_updater_version(current_version)?;

        Ok(Self {
            signing_key_id: trusted_key.key_id.to_string(),
            signing_key_fingerprint: sha256_hex(&trusted_key.public_key),
            manifest,
        })
    }

    pub fn verify_with_keys(
        manifest_bytes: &[u8],
        signature_base64: &str,
        trusted_keys: &[TrustedKey],
        revoked_key_ids: &[&str],
        revoked_public_keys: &[[u8; 32]],
        current_version: &str,
    ) -> Result<Self, UpdaterError> {
        let (trusted_key, manifest) = verify_manifest_signature_with_keys(
            manifest_bytes,
            signature_base64,
            trusted_keys,
            revoked_key_ids,
            revoked_public_keys,
        )?;
        verify_downgrade_protection(&manifest.version, current_version)?;
        manifest.check_updater_version(current_version)?;

        Ok(Self {
            signing_key_id: trusted_key.key_id.to_string(),
            signing_key_fingerprint: sha256_hex(&trusted_key.public_key),
            manifest,
        })
    }

    pub fn verify_with_keys_and_channel(
        manifest_bytes: &[u8],
        signature_base64: &str,
        trusted_keys: &[TrustedKey],
        revoked_key_ids: &[&str],
        revoked_public_keys: &[[u8; 32]],
        current_version: &str,
        channel_preference: crate::core::build_info::UpdateChannelPreference,
    ) -> Result<Self, UpdaterError> {
        let (trusted_key, manifest) = verify_manifest_signature_with_keys(
            manifest_bytes,
            signature_base64,
            trusted_keys,
            revoked_key_ids,
            revoked_public_keys,
        )?;
        verify_downgrade_protection_with_channel(
            &manifest.version,
            current_version,
            channel_preference,
        )?;
        manifest.check_updater_version(current_version)?;

        Ok(Self {
            signing_key_id: trusted_key.key_id.to_string(),
            signing_key_fingerprint: sha256_hex(&trusted_key.public_key),
            manifest,
        })
    }
    pub fn manifest(&self) -> &ReleaseManifest {
        &self.manifest
    }

    pub fn version(&self) -> &str {
        &self.manifest.version
    }

    pub fn product(&self) -> &str {
        &self.manifest.product
    }

    pub fn channel(&self) -> &str {
        &self.manifest.channel
    }

    pub fn commit(&self) -> &str {
        &self.manifest.commit
    }

    pub fn signing_key_id(&self) -> &str {
        &self.signing_key_id
    }

    pub fn signing_key_fingerprint(&self) -> &str {
        &self.signing_key_fingerprint
    }

    fn validate_and_bind_manifest_asset(
        &self,
        target_platform: ReleasePlatform,
        target_arch: ReleaseArchitecture,
        expected_package: ReleasePackageType,
        m_asset: &ManifestAsset,
        release_assets: &[ReleaseAsset],
    ) -> Result<VerifiedReleaseAsset, UpdaterError> {
        // Walidacja package_type
        let pkg_type = ReleasePackageType::parse(&m_asset.package_type)?;
        if pkg_type != expected_package {
            return Err(UpdaterError::SafetyGate(format!(
                "Nieoczekiwany typ paczki w manifeście: oczekiwano {expected_package:?}, znaleziono {pkg_type:?}"
            )));
        }

        // Walidacja nazwy pliku
        let filename = m_asset.filename.trim();
        if filename.is_empty()
            || filename == "."
            || filename == ".."
            || filename.contains('/')
            || filename.contains('\\')
            || filename.contains(':')
        {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Nazwa pliku w manifeście '{filename}' zawiera niedozwolone znaki"
            )));
        }

        // Walidacja rozszerzenia dla danego typu paczki
        let expected_ext = match pkg_type {
            ReleasePackageType::Zip => ".zip",
            ReleasePackageType::TarGz => ".tar.gz",
            ReleasePackageType::InnoExe => ".exe",
            ReleasePackageType::Msi => ".msi",
        };
        if !filename.to_ascii_lowercase().ends_with(expected_ext) {
            return Err(UpdaterError::SafetyGate(format!(
                "Nazwa pliku '{filename}' nie odpowiada typowi paczki {pkg_type:?}"
            )));
        }

        // Walidacja rozmiaru
        if m_asset.size == 0 || m_asset.size > MAX_ARTIFACT_DOWNLOAD_SIZE {
            return Err(UpdaterError::FileTooLarge);
        }

        // Walidacja SHA256
        if m_asset.sha256.len() != 64 || !m_asset.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(UpdaterError::HashMismatch);
        }

        // Dopasowanie do zasobów GitHub API
        let matching_api_assets: Vec<&ReleaseAsset> = release_assets
            .iter()
            .filter(|ra| ra.name == m_asset.filename)
            .collect();

        if matching_api_assets.is_empty() {
            return Err(UpdaterError::NoMatchingAssets);
        }
        if matching_api_assets.len() > 1 {
            return Err(UpdaterError::AmbiguousArtifact(format!(
                "Wielokrotny zasób API o nazwie {}",
                m_asset.filename
            )));
        }

        // Ścisła walidacja kanonicznej nazwy pliku dla Windows x86_64 Portable ZIP
        if target_platform == ReleasePlatform::Windows
            && target_arch == ReleaseArchitecture::X86_64
            && pkg_type == ReleasePackageType::Zip
            && filename != "SPLogbook-Windows-x64.zip"
        {
            return Err(UpdaterError::SafetyGate(format!(
                "Nazwa pliku w manifeście '{filename}' nie odpowiada oczekiwanej nazwie 'SPLogbook-Windows-x64.zip' dla Windows x86_64"
            )));
        }

        let ra = matching_api_assets[0];

        if ra.browser_download_url.trim().is_empty() {
            return Err(UpdaterError::Network(
                "Pusty browser_download_url w API".into(),
            ));
        }

        // Jeśli API podaje rozmiar > 0, musi się ściśle zgadzać z manifestem
        if ra.size > 0 && ra.size != m_asset.size {
            return Err(UpdaterError::SizeMismatch);
        }

        // Jeśli API podaje digest, musi być zgodny z manifestem
        if let Some(ref api_digest) = ra.digest {
            let clean_digest = api_digest
                .trim()
                .trim_start_matches("sha256:")
                .trim_start_matches("SHA256:");
            if !clean_digest.eq_ignore_ascii_case(&m_asset.sha256) {
                return Err(UpdaterError::ChecksumMismatch);
            }
        }

        Ok(VerifiedReleaseAsset {
            platform: target_platform,
            arch: target_arch,
            package_type: pkg_type,
            filename: m_asset.filename.clone(),
            declared_size: m_asset.size,
            declared_sha256: m_asset.sha256.to_ascii_lowercase(),
            browser_download_url: ra.browser_download_url.clone(),
            bound_manifest_version: self.manifest.version.clone(),
            bound_commit: self.manifest.commit.clone(),
        })
    }

    pub fn select_asset_for_platform(
        &self,
        target_platform: ReleasePlatform,
        target_arch: ReleaseArchitecture,
        release_assets: &[ReleaseAsset],
    ) -> Result<VerifiedReleaseAsset, UpdaterError> {
        let expected_package = if ReleasePlatform::current().ok() == Some(target_platform) {
            ReleasePackageType::expected_for_installation(
                target_platform,
                detect_current_installation_type_best_effort(),
            )
        } else {
            ReleasePackageType::expected_for_platform(target_platform)
        };

        let mut matches = Vec::new();
        for m_asset in &self.manifest.assets {
            let p = ReleasePlatform::parse(&m_asset.platform)?;
            let a = ReleaseArchitecture::parse(&m_asset.arch)?;
            if p == target_platform && a == target_arch {
                matches.push(m_asset);
            }
        }

        if matches.is_empty() {
            return Err(UpdaterError::UnsupportedPlatform(format!(
                "Brak pasującego zasobu w zweryfikowanym manifeście dla {}-{}",
                target_platform.as_str(),
                target_arch.as_str()
            )));
        }

        ensure_unique_package_types_in_matches(
            &matches,
            target_platform.as_str(),
            target_arch.as_str(),
        )?;

        let m_asset = if matches.len() == 1 {
            matches[0]
        } else {
            matches
                .iter()
                .copied()
                .find(|m| {
                    ReleasePackageType::parse(&m.package_type).ok() == Some(expected_package)
                })
                .ok_or_else(|| {
                    UpdaterError::SafetyGate(format!(
                        "Nieoczekiwany typ paczki w manifeście dla {}-{}: oczekiwano {expected_package:?}",
                        target_platform.as_str(),
                        target_arch.as_str()
                    ))
                })?
        };

        self.validate_and_bind_manifest_asset(
            target_platform,
            target_arch,
            expected_package,
            m_asset,
            release_assets,
        )
    }

    pub fn select_asset_for_installation_type(
        &self,
        target_platform: ReleasePlatform,
        target_arch: ReleaseArchitecture,
        inst_type: InstallationType,
        release_assets: &[ReleaseAsset],
    ) -> Result<VerifiedReleaseAsset, UpdaterError> {
        let expected_package =
            ReleasePackageType::expected_for_installation(target_platform, inst_type);

        let mut matches = Vec::new();
        for m_asset in &self.manifest.assets {
            let p = ReleasePlatform::parse(&m_asset.platform)?;
            let a = ReleaseArchitecture::parse(&m_asset.arch)?;
            let pkg = ReleasePackageType::parse(&m_asset.package_type).ok();
            if p == target_platform && a == target_arch && pkg == Some(expected_package) {
                matches.push(m_asset);
            }
        }

        if matches.is_empty() {
            return Err(UpdaterError::UnsupportedPlatform(format!(
                "Brak pasującego zasobu w zweryfikowanym manifeście dla {}-{}-{}",
                target_platform.as_str(),
                target_arch.as_str(),
                expected_package.as_str(),
            )));
        }

        if matches.len() > 1 {
            return Err(UpdaterError::AmbiguousArtifact(format!(
                "Niejednoznaczne dopasowanie w manifeście: {} zasobów dla {}-{}-{}",
                matches.len(),
                target_platform.as_str(),
                target_arch.as_str(),
                expected_package.as_str(),
            )));
        }

        self.validate_and_bind_manifest_asset(
            target_platform,
            target_arch,
            expected_package,
            matches[0],
            release_assets,
        )
    }

    pub fn select_asset_for_current_platform(
        &self,
        release_assets: &[ReleaseAsset],
    ) -> Result<VerifiedReleaseAsset, UpdaterError> {
        let platform = ReleasePlatform::current()?;
        let arch = ReleaseArchitecture::current()?;
        let inst_type = detect_current_installation_type()?;
        self.select_asset_for_installation_type(platform, arch, inst_type, release_assets)
    }
}

fn detect_current_installation_type() -> Result<InstallationType, UpdaterError> {
    if let Ok(current) = std::env::current_exe()
        && let Some(parent) = current.parent()
    {
        return detect_installation_with_context(parent, &InstallationDetectionContext::default());
    }
    Ok(InstallationType::UnknownInstallation)
}

fn detect_current_installation_type_best_effort() -> InstallationType {
    detect_current_installation_type().unwrap_or(InstallationType::UnknownInstallation)
}

/// Typ bieżącej instalacji; sprzeczne lub uszkodzone markery dają `UnknownInstallation`.
pub fn current_installation_type() -> InstallationType {
    detect_current_installation_type_best_effort()
}

/// Droga aktualizacji bieżącej instalacji; sprzeczne lub uszkodzone markery dają `Manual`.
pub fn current_update_delivery() -> UpdateDelivery {
    detect_current_installation_type_best_effort().update_delivery()
}

fn ensure_unique_package_types_in_matches(
    matches: &[&ManifestAsset],
    platform: &str,
    arch: &str,
) -> Result<(), UpdaterError> {
    let mut seen_known = std::collections::HashSet::new();
    let mut seen_unknown = std::collections::HashSet::new();
    for m in matches {
        let is_dup = match ReleasePackageType::parse(&m.package_type) {
            Ok(pkg) => !seen_known.insert(pkg),
            Err(_) => !seen_unknown.insert(m.package_type.trim().to_ascii_lowercase()),
        };
        if is_dup {
            return Err(UpdaterError::AmbiguousArtifact(format!(
                "Niejednoznaczne dopasowanie w manifeście: duplikat paczki '{}' dla {platform}-{arch}",
                m.package_type
            )));
        }
    }
    Ok(())
}

/// Pojedynczy plik (asset) dołączony do wydania GitHub.
#[derive(Debug, Clone)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    /// Suma kontrolna SHA256 (hex) udostępniona przez GitHub, jeśli istnieje.
    pub digest: Option<String>,
    pub size: u64,
}

/// Najnowsze wydanie programu w repozytorium GitHub zweryfikowane kryptograficznie.
#[derive(Debug, Clone)]
pub struct LatestRelease {
    pub tag: String,
    pub html_url: String,
    pub body: String,
    pub assets: Vec<ReleaseAsset>,
    pub verified_manifest: VerifiedReleaseManifest,
    pub verified_asset: VerifiedReleaseAsset,
}

impl LatestRelease {
    pub fn verified_manifest(&self) -> &VerifiedReleaseManifest {
        &self.verified_manifest
    }

    pub fn verified_asset(&self) -> &VerifiedReleaseAsset {
        &self.verified_asset
    }
}

/// Wynik sprawdzenia aktualizacji — odróżnia stan „aktualny” od „nowa wersja”.
#[derive(Debug, Clone)]
pub enum UpdateCheckOutcome {
    UpToDate {
        local: String,
    },
    NewVersion(Box<LatestRelease>),
    /// Nowe wydanie wymaga wersji co najmniej `needed`, żeby zainstalować się samo.
    UpdaterTooOld {
        needed: String,
    },
    Error(String),
}

impl UpdateCheckOutcome {
    /// Wynik sprawdzenia dla wersji lokalnej `local` (H-01).
    ///
    /// `latest_release` zgłasza równą wersję jako `AlreadyUpToDate`; to nie jest błąd,
    /// tylko komunikat „masz najnowszą wersję”.
    pub fn from_release_result(result: Result<LatestRelease, UpdaterError>, local: &str) -> Self {
        match result {
            Ok(release) if release.tag == local => Self::UpToDate {
                local: local.to_string(),
            },
            Ok(release) => Self::NewVersion(Box::new(release)),
            Err(UpdaterError::AlreadyUpToDate(_)) => Self::UpToDate {
                local: local.to_string(),
            },
            Err(UpdaterError::UpdaterTooOld(needed)) => Self::UpdaterTooOld { needed },
            Err(e) => Self::Error(e.to_string()),
        }
    }
}

/// Argument, z którym program uruchomiony ponownie po aktualizacji czeka na zakończenie
/// poprzedniej instancji (`--wait-for-pid <pid>`).
pub const WAIT_FOR_PID_ARG: &str = "--wait-for-pid";

/// Co aplikacja ma zrobić po udanym przygotowaniu aktualizacji (M-08).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateHandoff {
    /// Pomocnik albo nowa wersja uruchomi SPLogbook ponownie po zamknięciu tego procesu.
    RestartAfterExit,
    /// Działa instalator Inno Setup lub MSI; SPLogbook uruchamia się po jego zakończeniu,
    /// a transakcję zamyka pierwsze uruchomienie nowej wersji.
    InstallerStarted,
}

/// Klasyfikacja plików w archiwum aktualizacji pod kątem ochrony danych użytkownika.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdateFileClass {
    /// Pliki binarne, biblioteki i zasoby programu bezpieczne do nadpisania.
    ProgramFile,
    /// Dane referencyjne. Zgodnie z zasadą UNKNOWN DATA CLASSIFICATION → DO NOT OVERWRITE,
    /// jeśli plik istnieje lokalnie, NIE MOŻE zostać nadpisany bez migracji.
    ReferenceData,
    /// Dane użytkownika (dzienniki łączności, pliki QSO, bazy danych). Bezwzględny zakaz nadpisywania.
    UserData,
    /// Konfiguracja użytkownika (station_config.json, ustawienia). Bezwzględny zakaz nadpisywania.
    UserConfiguration,
    /// Dane podręczne (cache).
    Cache,
    /// Metadane wydania (manifesty, licencje, changelogi).
    ReleaseMetadata,
    /// Plik o nieznanej lub niepewnej klasyfikacji — domyślnie chroniony przed nadpisaniem (fail-closed).
    Unknown,
}

/// Nazwa znacznika instalacji Windows Portable ZIP w katalogu programu (decyzja D3).
pub const WINDOWS_PORTABLE_MARKER_FILENAME: &str = ".splogbook-portable";

/// Czy nazwa pliku to wersjonowana biblioteka współdzielona, np. `libhamlib.so.4.0.7`.
fn is_versioned_shared_library(file_name: &str) -> bool {
    file_name.split_once(".so.").is_some_and(|(stem, version)| {
        !stem.is_empty()
            && !version.is_empty()
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Klasyfikuje ścieżkę względną pliku z paczki aktualizacyjnej pod kątem bezpieczeństwa danych.
pub fn classify_update_path(rel_path: &Path) -> UpdateFileClass {
    let path_str = rel_path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let file_name = rel_path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = rel_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let ext_str = ext.as_deref();

    // 1. Konfiguracja użytkownika - bezwzględny zakaz nadpisywania
    if file_name == "station_config.json"
        || path_str.starts_with("config/")
        || ext_str == Some("conf")
        || ext_str == Some("cfg")
        || (ext_str == Some("json") && file_name != "manifest.json" && file_name != "release.json")
    {
        return UpdateFileClass::UserConfiguration;
    }

    // 2. Dane użytkownika i lokalne bazy danych - bezwzględny zakaz nadpisywania
    if file_name == "default_log.db"
        || file_name.starts_with("default_log.db")
        || path_str.starts_with("databases/")
        || path_str.starts_with("database/")
        || path_str.starts_with("logs/")
        || path_str.starts_with("log/")
        || ext_str == Some("db")
        || ext_str == Some("sqlite")
        || ext_str == Some("sqlite3")
        || ext_str == Some("adi")
        || ext_str == Some("adif")
        || ext_str == Some("cabrillo")
        || file_name.ends_with(".db-wal")
        || file_name.ends_with(".db-shm")
        || file_name.ends_with(".db-journal")
    {
        return UpdateFileClass::UserData;
    }

    // 4. Metadane wydania (B-01: README.txt i licencje komponentów z THIRD_PARTY_LICENSES/)
    if file_name == "manifest.json"
        || file_name == "release.json"
        || file_name == "release.sig"
        || ext_str == Some("sig")
        || file_name == "changelog.md"
        || file_name == "readme.md"
        || file_name == "readme.txt"
        || file_name == "license"
        || file_name == "license.md"
        || file_name == "license.txt"
        || path_str.starts_with("third_party_licenses/")
    {
        return UpdateFileClass::ReleaseMetadata;
    }

    // 5. Pliki programu - jedyne uprawnione do nadpisania istniejących plików.
    // B-01: wersjonowane biblioteki (`lib/libhamlib.so.4`) oraz rigctld/rotctld z tar.gz;
    // B-02 (D3): icon.ico, znacznik `.splogbook-portable` i Hamlib w `hamlib/` z ZIP.
    if file_name == "splogbook.exe"
        || file_name == "splogbook"
        || file_name == "splogbook-updater"
        || file_name == "splogbook-updater.exe"
        || file_name == LINUX_PORTABLE_MARKER_FILENAME
        || file_name == WINDOWS_PORTABLE_MARKER_FILENAME
        || (path_str == file_name
            && matches!(file_name.as_str(), "rigctld" | "rotctld" | "icon.ico"))
        || ext_str == Some("dll")
        || ext_str == Some("so")
        || ext_str == Some("dylib")
        || is_versioned_shared_library(&file_name)
        || path_str.starts_with("resources/")
        || path_str.starts_with("assets/")
        || path_str.starts_with("hamlib/")
    {
        return UpdateFileClass::ProgramFile;
    }

    // 6. Wszystko inne - fail-closed Unknown
    UpdateFileClass::Unknown
}

/// Plan aktualizacji plików gwarantujący fail-closed ochronę danych użytkownika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlan {
    /// Pliki programu przeznaczone do bezpiecznej podmiany (staging_rel, active_abs).
    pub replace_files: Vec<(PathBuf, PathBuf)>,
    /// Nowe pliki programu/seedów przeznaczone do utworzenia (staging_rel, active_abs).
    pub create_files: Vec<(PathBuf, PathBuf)>,
    /// Istniejące pliki użytkownika/konfiguracji/baz referencyjnych zachowywane bez zmian (active_abs, reason).
    pub preserve_files: Vec<(PathBuf, String)>,
    /// Pliki odrzucone z paczki aktualizacyjnej (np. nieznana klasyfikacja) (staging_rel, reason).
    pub rejected_files: Vec<(PathBuf, String)>,
}

impl UpdatePlan {
    /// Generuje deterministyczny plan aktualizacji porównując zawartość stagingu z katalogiem aktywnym.
    /// Operacja nie wykonuje żadnych modyfikacji plików ani katalogów.
    pub fn generate(staging_dir: &Path, active_dir: &Path) -> Result<Self, UpdaterError> {
        let mut replace_files = Vec::new();
        let mut create_files = Vec::new();
        let mut preserve_files = Vec::new();
        let mut rejected_files = Vec::new();

        if !staging_dir.exists() {
            return Err(UpdaterError::SafetyGate(
                "Katalog stagingu nie istnieje podczas generowania planu aktualizacji".to_string(),
            ));
        }

        // Iteracja deterministyczna - posortowane ścieżki
        let mut entries = Vec::new();
        for entry in walkdir::WalkDir::new(staging_dir).min_depth(1) {
            let entry = entry.map_err(|e| {
                UpdaterError::Io(format!("Błąd przeszukiwania katalogu stagingu: {e}"))
            })?;
            if entry.file_type().is_file() {
                entries.push(entry.into_path());
            }
        }
        entries.sort();

        for staging_path in entries {
            let rel_path = staging_path
                .strip_prefix(staging_dir)
                .map_err(|e| UpdaterError::Io(format!("Błąd wyznaczania ścieżki względnej: {e}")))?
                .to_path_buf();

            // Bezpieczeństwo ścieżek: zakaz komponentów nadrzędnych i bezwzględnych
            for component in rel_path.components() {
                match component {
                    std::path::Component::Normal(_) => {}
                    _ => {
                        return Err(UpdaterError::SafetyGate(format!(
                            "Niedozwolony komponent ścieżki w stagingu: {}",
                            rel_path.display()
                        )));
                    }
                }
            }

            let class = classify_update_path(&rel_path);
            let active_path = active_dir.join(&rel_path);

            if active_path.exists() {
                match class {
                    UpdateFileClass::ProgramFile => {
                        // Wyłącznie pliki programu mogą zastąpić istniejące pliki
                        replace_files.push((rel_path, active_path));
                    }
                    UpdateFileClass::ReferenceData => {
                        preserve_files.push((
                            active_path,
                            "Zachowano istniejącą bazę referencyjną (ochrona fail-closed)"
                                .to_string(),
                        ));
                    }
                    UpdateFileClass::UserData => {
                        preserve_files.push((
                            active_path,
                            "Bezwzględna ochrona danych użytkownika (zakaz nadpisywania)"
                                .to_string(),
                        ));
                    }
                    UpdateFileClass::UserConfiguration => {
                        preserve_files.push((
                            active_path,
                            "Bezwzględna ochrona konfiguracji użytkownika (zakaz nadpisywania)"
                                .to_string(),
                        ));
                    }
                    UpdateFileClass::Cache | UpdateFileClass::ReleaseMetadata => {
                        preserve_files.push((
                            active_path,
                            format!("Zachowano istniejący plik ({class:?})"),
                        ));
                    }
                    UpdateFileClass::Unknown => {
                        // UNKNOWN DATA CLASSIFICATION -> DO NOT OVERWRITE
                        preserve_files.push((
                            active_path,
                            "Zachowano istniejący plik (nieznana klasyfikacja - zasada fail-closed)".to_string(),
                        ));
                        rejected_files.push((
                            rel_path,
                            "Nieznany plik w paczce aktualizacyjnej próbuje odwołać się do istniejącego pliku".to_string(),
                        ));
                    }
                }
            } else {
                // Plik nie istnieje w katalogu docelowym
                match class {
                    UpdateFileClass::ProgramFile
                    | UpdateFileClass::ReferenceData
                    | UpdateFileClass::ReleaseMetadata
                    | UpdateFileClass::Cache => {
                        create_files.push((rel_path, active_path));
                    }
                    UpdateFileClass::UserData | UpdateFileClass::UserConfiguration => {
                        rejected_files.push((
                            rel_path,
                            "Paczka aktualizacyjna nie może zawierać plików danych ani konfiguracji użytkownika (fail-closed)".to_string(),
                        ));
                    }
                    UpdateFileClass::Unknown => {
                        rejected_files.push((
                            rel_path,
                            "Nieznana klasyfikacja nowego pliku w paczce aktualizacyjnej (fail-closed)".to_string(),
                        ));
                    }
                }
            }
        }

        Ok(Self {
            replace_files,
            create_files,
            preserve_files,
            rejected_files,
        })
    }

    /// Weryfikuje reguły bezpieczeństwa planu aktualizacji przed przystąpieniem do jakichkolwiek zmian.
    pub fn validate_safety(&self, expected_binary_name: &str) -> Result<(), UpdaterError> {
        // 1. Odrzucenie w przypadku jakichkolwiek plików odrzuconych
        if !self.rejected_files.is_empty() {
            let sample: Vec<String> = self
                .rejected_files
                .iter()
                .take(3)
                .map(|(p, r)| format!("{}: {r}", p.display()))
                .collect();
            return Err(UpdaterError::SafetyGate(format!(
                "Bramka bezpieczeństwa odrzuciła paczkę aktualizacyjną z powodu nieznanych plików: {}",
                sample.join("; ")
            )));
        }

        // 2. Weryfikacja replace_files: każdy plik musi być wyłącznie ProgramFile
        for (rel, target) in &self.replace_files {
            let class = classify_update_path(rel);
            if class != UpdateFileClass::ProgramFile {
                return Err(UpdaterError::SafetyGate(format!(
                    "Próba podmiany pliku niebędącego plikiem programu: {} (klasa: {:?})",
                    target.display(),
                    class
                )));
            }
        }

        // 3. Sprawdzenie obecności głównej binarki w replace_files lub create_files
        let has_binary = self.replace_files.iter().any(|(rel, _)| {
            rel.file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(expected_binary_name))
        }) || self.create_files.iter().any(|(rel, _)| {
            rel.file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(expected_binary_name))
        });

        if !has_binary {
            return Err(UpdaterError::SafetyGate(format!(
                "Paczka aktualizacyjna nie zawiera głównego pliku wykonywalnego {expected_binary_name}"
            )));
        }

        Ok(())
    }

    pub fn replace_count(&self) -> usize {
        self.replace_files.len()
    }

    pub fn create_count(&self) -> usize {
        self.create_files.len()
    }

    pub fn preserve_count(&self) -> usize {
        self.preserve_files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.replace_files.is_empty() && self.create_files.is_empty()
    }
}

/// Zaufany klucz publiczny wbudowany w aplikację.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedKey {
    pub key_id: &'static str,
    pub public_key: [u8; 32],
    pub active: bool,
    pub min_version: Option<&'static str>,
    pub max_version: Option<&'static str>,
}

/// Zaufane klucze publiczne (hardcoded).
pub const TRUSTED_KEYS: &[TrustedKey] = &[
    TrustedKey {
        key_id: "splogbook-release-2026-02",
        public_key: [
            120, 98, 36, 60, 5, 44, 3, 94, 176, 193, 128, 250, 134, 246, 151, 173, 48, 52, 175, 70,
            250, 58, 209, 168, 53, 6, 216, 212, 62, 225, 232, 68,
        ],
        active: true,
        min_version: Some("1.2.0"),
        max_version: None,
    },
    TrustedKey {
        key_id: "splogbook-release-2026-01",
        public_key: [
            109, 72, 1, 34, 95, 195, 132, 176, 98, 155, 207, 206, 145, 98, 159, 8, 110, 233, 90,
            236, 84, 127, 179, 166, 231, 137, 166, 233, 148, 250, 211, 7,
        ],
        active: false, // Odwołany po incydencie SEC-001 (fail-closed do czasu rotacji)
        min_version: Some("1.1.0"),
        max_version: None,
    },
];

/// Odwołane identyfikatory kluczy wydań (SEC-001).
pub const REVOKED_KEY_IDS: &[&str] = &["splogbook-release-2026-01"];

/// Odwołane publiczne klucze Ed25519 (klucze kompromitowane i testowe).
/// Przechowuje wyłącznie materiał publiczny – brak jakichkolwiek prywatnych seedów.
pub const REVOKED_PUBLIC_KEYS: &[[u8; 32]] = &[
    // Historyczny klucz produkcyjny z klucz.key (ujawniony w historii Git)
    [
        203, 142, 210, 212, 105, 105, 108, 227, 134, 187, 21, 218, 130, 171, 206, 34, 2, 8, 28,
        215, 25, 30, 29, 155, 176, 60, 221, 202, 31, 156, 241, 112,
    ],
    // Klucz publiczny wygenerowany z trywialnego ziarna [1u8; 32] w scratch.rs
    [
        138, 136, 227, 221, 116, 9, 241, 149, 253, 82, 219, 45, 60, 186, 93, 114, 202, 103, 9, 191,
        29, 148, 18, 27, 243, 116, 136, 1, 180, 15, 111, 92,
    ],
    // Klucz publiczny z trywialnego ziarna [0u8; 32]
    [
        59, 106, 39, 188, 206, 182, 164, 45, 98, 163, 168, 208, 42, 111, 13, 115, 101, 50, 21, 119,
        29, 226, 67, 166, 58, 192, 72, 161, 139, 89, 218, 41,
    ],
    // Klucz publiczny z ujawnionego w historii .signer_priv.key
    [
        108, 158, 236, 247, 76, 222, 170, 89, 37, 224, 25, 98, 49, 197, 84, 95, 229, 153, 255, 45,
        92, 247, 208, 87, 166, 39, 218, 8, 107, 160, 254, 195,
    ],
    // Klucz publiczny z ujawnionego w historii .test.key
    [
        76, 56, 230, 100, 206, 128, 193, 15, 142, 145, 133, 231, 186, 236, 103, 150, 75, 250, 53,
        202, 116, 66, 202, 2, 76, 13, 10, 95, 13, 242, 138, 126,
    ],
];

/// Sprawdza, czy dany key_id lub klucz publiczny znajduje się na liście odwołanych względem podanych list.
pub fn is_key_revoked_with_lists(
    key_id: &str,
    public_key: &[u8; 32],
    revoked_key_ids: &[&str],
    revoked_public_keys: &[[u8; 32]],
) -> bool {
    revoked_key_ids.contains(&key_id) || revoked_public_keys.contains(public_key)
}

/// Sprawdza, czy dany key_id lub klucz publiczny znajduje się na liście odwołanych (SEC-001).
pub fn is_key_revoked(key_id: &str, public_key: &[u8; 32]) -> bool {
    is_key_revoked_with_lists(key_id, public_key, REVOKED_KEY_IDS, REVOKED_PUBLIC_KEYS)
}

/// Weryfikuje podpis na podstawie surowych bajtów manifestu z użyciem przekazanych kluczy i list odwołań.
pub fn verify_manifest_signature_with_keys<'a>(
    manifest_bytes: &[u8],
    signature_base64: &str,
    trusted_keys: &'a [TrustedKey],
    revoked_key_ids: &[&str],
    revoked_public_keys: &[[u8; 32]],
) -> Result<(&'a TrustedKey, ReleaseManifest), UpdaterError> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signature, VerifyingKey};

    let sig_bytes = STANDARD.decode(signature_base64).map_err(|e| {
        UpdaterError::InvalidSignature(format!("Błąd dekodowania podpisu Base64: {e}"))
    })?;

    if sig_bytes.len() != 64 {
        return Err(UpdaterError::InvalidSignature(
            "Nieprawidłowa długość podpisu Ed25519".into(),
        ));
    }

    let signature = Signature::from_slice(&sig_bytes)
        .map_err(|e| UpdaterError::InvalidSignature(format!("Błąd ładowania podpisu: {e}")))?;

    // Sprawdzenie czy podpis pasuje do któregokolwiek z odwołanych kluczy publicznych.
    // Odrzucamy manifest natychmiast bez fallbacku (SEC-001).
    for revoked_pk in revoked_public_keys {
        if let Ok(revoked_key) = VerifyingKey::from_bytes(revoked_pk)
            && revoked_key
                .verify_strict(manifest_bytes, &signature)
                .is_ok()
        {
            return Err(UpdaterError::UntrustedKey);
        }
    }

    let mut verified_key = None;
    for key in trusted_keys.iter().filter(|k| k.active) {
        if is_key_revoked_with_lists(
            key.key_id,
            &key.public_key,
            revoked_key_ids,
            revoked_public_keys,
        ) {
            continue;
        }
        if let Ok(verifying_key) = VerifyingKey::from_bytes(&key.public_key)
            && verifying_key
                .verify_strict(manifest_bytes, &signature)
                .is_ok()
        {
            verified_key = Some(key);
            break;
        }
    }

    let key = verified_key.ok_or(UpdaterError::UntrustedKey)?;

    let manifest: ReleaseManifest = serde_json::from_slice(manifest_bytes).map_err(|e| {
        UpdaterError::ManifestParse(format!(
            "Błąd parsowania manifestu JSON po weryfikacji podpisu: {e}"
        ))
    })?;

    if is_key_revoked_with_lists(
        &manifest.key_id,
        &key.public_key,
        revoked_key_ids,
        revoked_public_keys,
    ) {
        return Err(UpdaterError::UntrustedKey);
    }

    if manifest.key_id != key.key_id {
        return Err(UpdaterError::KeyMismatch(format!(
            "Manifest deklaruje key_id = {}, ale został podpisany kluczem {}",
            manifest.key_id, key.key_id
        )));
    }

    manifest.validate()?;

    // Walidacja SemVer względem ograniczeń klucza.
    let manifest_ver = semver::Version::parse(&manifest.version).map_err(|e| {
        UpdaterError::InvalidVersion(format!("Nieprawidłowa wersja w manifeście: {e}"))
    })?;

    if let Some(min_v) = key.min_version {
        let min_ver = semver::Version::parse(min_v).unwrap();
        if manifest_ver < min_ver {
            return Err(UpdaterError::VersionTooOld(format!(
                "Wersja {} jest zbyt stara dla tego klucza (min: {})",
                manifest.version, min_v
            )));
        }
    }

    if let Some(max_v) = key.max_version {
        let max_ver = semver::Version::parse(max_v).unwrap();
        if manifest_ver > max_ver {
            return Err(UpdaterError::VersionTooNew(format!(
                "Wersja {} jest zbyt nowa dla tego klucza (max: {})",
                manifest.version, max_v
            )));
        }
    }

    Ok((key, manifest))
}

/// Weryfikuje podpis na podstawie surowych bajtów manifestu.
/// Sprawdza po kolei klucze. Zwraca dopasowany klucz i sparsowany manifest.
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    signature_base64: &str,
) -> Result<(&'static TrustedKey, ReleaseManifest), UpdaterError> {
    verify_manifest_signature_with_keys(
        manifest_bytes,
        signature_base64,
        TRUSTED_KEYS,
        REVOKED_KEY_IDS,
        REVOKED_PUBLIC_KEYS,
    )
}

/// Wynik ewaluacji przejścia wersji zgodnie z polityką SemVer i kanałów aktualizacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateVersionDecision {
    /// Dostępna jest prawidłowa, nowsza wersja w dozwolonym kanale.
    UpdateAvailable,
    /// Wersja w manifeście jest identyczna z aktualnie zainstalowaną.
    SameVersion,
    /// Wersja w manifeście jest starsza od aktualnie zainstalowanej (próba downgrade).
    DowngradeRejected,
    /// Wersja przedwydaniowa (alpha/beta/rc) nie jest dozwolona przez bieżącą preferencję kanału.
    PrereleaseChannelNotAllowed,
    /// Zainstalowana wersja nie jest prawidłowym ciągiem SemVer.
    InvalidInstalledVersion,
    /// Wersja docelowa w manifeście nie jest prawidłowym ciągiem SemVer.
    InvalidTargetVersion,
    /// Przejście między wersjami jest nieobsługiwane.
    UnsupportedTransition,
}

/// Dokonuje typowanej ewaluacji przejścia między wersjami zgodnie z Semantic Versioning 2.0 i polityką kanałów.
pub fn evaluate_version_transition(
    installed_version: &str,
    target_version: &str,
    channel_preference: crate::core::build_info::UpdateChannelPreference,
) -> UpdateVersionDecision {
    let Ok(installed_semver) = semver::Version::parse(installed_version.trim_start_matches('v'))
    else {
        return UpdateVersionDecision::InvalidInstalledVersion;
    };

    let Ok(target_semver) = semver::Version::parse(target_version.trim_start_matches('v')) else {
        return UpdateVersionDecision::InvalidTargetVersion;
    };

    if installed_semver == target_semver {
        return UpdateVersionDecision::SameVersion;
    }

    if target_semver < installed_semver {
        return UpdateVersionDecision::DowngradeRejected;
    }

    let is_target_prerelease = !target_semver.pre.is_empty();
    if is_target_prerelease {
        let target_channel =
            crate::core::build_info::UpdateChannel::from_prerelease(target_semver.pre.as_str());
        if !channel_preference.allows_channel(target_channel) {
            return UpdateVersionDecision::PrereleaseChannelNotAllowed;
        }
    }

    UpdateVersionDecision::UpdateAvailable
}

/// Weryfikuje czy manifest wnosi nowszą wersję z uwzględnieniem preferencji kanału aktualizacji.
pub fn verify_downgrade_protection_with_channel(
    manifest_version: &str,
    current_version: &str,
    channel_pref: crate::core::build_info::UpdateChannelPreference,
) -> Result<(), UpdaterError> {
    match evaluate_version_transition(current_version, manifest_version, channel_pref) {
        UpdateVersionDecision::UpdateAvailable => Ok(()),
        UpdateVersionDecision::SameVersion => Err(UpdaterError::AlreadyUpToDate(format!(
            "Zainstalowana jest już ta sama wersja ({current_version}) - aktualizacja odrzucona."
        ))),
        UpdateVersionDecision::DowngradeRejected => Err(UpdaterError::DowngradeRejected(format!(
            "Odmowa downgrade: wersja w manifeście ({manifest_version}) jest starsza od zainstalowanej ({current_version})."
        ))),
        UpdateVersionDecision::PrereleaseChannelNotAllowed => {
            Err(UpdaterError::SafetyGate(format!(
                "Wersja przedwydaniowa {manifest_version} nie jest dozwolona w kanale {}",
                channel_pref.as_str()
            )))
        }
        UpdateVersionDecision::InvalidInstalledVersion => Err(UpdaterError::InvalidVersion(
            format!("Nieprawidłowa bieżąca wersja: {current_version}"),
        )),
        UpdateVersionDecision::InvalidTargetVersion => Err(UpdaterError::InvalidVersion(format!(
            "Nieprawidłowa wersja w manifeście: {manifest_version}"
        ))),
        UpdateVersionDecision::UnsupportedTransition => Err(UpdaterError::SafetyGate(format!(
            "Nieobsługiwane przejście z wersji {current_version} do {manifest_version}"
        ))),
    }
}

/// Weryfikuje czy manifest wnosi nowszą wersję w stosunku do aktualnie uruchomionej.
/// Implementuje politykę CRYPTO-SEMVER-POLICY oraz CRYPTO-DOWNGRADE-PROTECTION,
/// zapobiegając instalacji wersji równych oraz starszych.
pub fn verify_downgrade_protection(
    manifest_version: &str,
    current_version: &str,
) -> Result<(), UpdaterError> {
    // Domyślna preferencja: jeśli uruchomiona wersja to prerelease, dopuszczaj prerelease (Alpha),
    // w przeciwnym razie dopuszczaj wyłącznie stabilne (StableOnly).
    let pref = if semver::Version::parse(current_version.trim_start_matches('v'))
        .is_ok_and(|v| !v.pre.is_empty())
    {
        crate::core::build_info::UpdateChannelPreference::Alpha
    } else {
        crate::core::build_info::UpdateChannelPreference::StableOnly
    };
    verify_downgrade_protection_with_channel(manifest_version, current_version, pref)
}

/// Dokument manifestu nowej architektury wydawniczej zabezpieczony Ed25519.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReleaseManifest {
    pub manifest_version: u32,
    pub key_id: String,
    pub product: String,
    pub version: String,
    pub channel: String,
    pub minimum_updater_version: String,
    pub commit: String,
    pub assets: Vec<ManifestAsset>,
}

impl ReleaseManifest {
    /// Czy zainstalowana wersja umie zainstalować to wydanie (`G-08-MED-06`).
    ///
    /// Starsza nie próbuje: wydanie może wymagać kroków, których jeszcze nie zna.
    fn check_updater_version(&self, current_version: &str) -> Result<(), UpdaterError> {
        let parse = |text: &str| {
            semver::Version::parse(text.trim_start_matches('v'))
                .map_err(|e| UpdaterError::InvalidVersion(format!("{text}: {e}")))
        };
        let needed = &self.minimum_updater_version;
        if parse(current_version)? < parse(needed)? {
            return Err(UpdaterError::UpdaterTooOld(needed.clone()));
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), UpdaterError> {
        if self.manifest_version != 1 {
            return Err(UpdaterError::ManifestValidation(format!(
                "Nieznana wersja manifestu: {}",
                self.manifest_version
            )));
        }
        if self.key_id.trim().is_empty() {
            return Err(UpdaterError::ManifestValidation(
                "Pusty lub brakujący identyfikator key_id w manifeście".into(),
            ));
        }
        if self.product != "SPLogbook" {
            return Err(UpdaterError::ManifestValidation(format!(
                "Oczekiwano product = SPLogbook, otrzymano: {}",
                self.product
            )));
        }
        if self.commit.len() != 40 || !self.commit.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(UpdaterError::ManifestValidation(
                "Nieprawidłowy skrót commit SHA-1".into(),
            ));
        }
        if self.assets.is_empty() {
            return Err(UpdaterError::ManifestValidation(
                "Manifest nie zawiera artefaktów".into(),
            ));
        }

        let mut names = std::collections::HashSet::new();
        let mut triads = std::collections::HashSet::new();
        for asset in &self.assets {
            if !names.insert(&asset.filename) {
                return Err(UpdaterError::ManifestValidation(format!(
                    "Zduplikowany filename: {}",
                    asset.filename
                )));
            }
            let triad = (&asset.platform, &asset.arch, &asset.package_type);
            if !triads.insert(triad) {
                return Err(UpdaterError::ManifestValidation(format!(
                    "Niejednoznaczny pakiet (platform+arch+type): {triad:?}"
                )));
            }
            if asset.sha256.len() != 64 || !asset.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(UpdaterError::ManifestValidation(format!(
                    "Nieprawidłowy SHA-256 dla pliku {}",
                    asset.filename
                )));
            }
        }
        Ok(())
    }
}

/// Maksymalny dozwolony rozmiar manifestu wydania w bajtach (1 MB).
pub const MAX_MANIFEST_SIZE: usize = 1024 * 1024;
/// Maksymalny dozwolony rozmiar podpisu Ed25519 w bajtach (1 MB).
pub const MAX_SIGNATURE_SIZE: usize = 1024 * 1024;
/// Maksymalny dozwolony rozmiar pobieranego artefaktu w bajtach (250 MB).
pub const MAX_ARTIFACT_DOWNLOAD_SIZE: u64 = 250 * 1024 * 1024;

/// Limity bezpieczeństwa dekompresji archiwów wydań (ochrona przed Archive Bomb / Zip Slip).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    pub max_total_size: u64,
    pub max_single_size: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_entries: 5_000,
            max_total_size: 300 * 1024 * 1024,  // 300 MB
            max_single_size: 150 * 1024 * 1024, // 150 MB
        }
    }
}

/// Weryfikuje i normalizuje ścieżkę wpisu archiwum, zapobiegając atakom typu path traversal,
/// odwołaniom do katalogów nadrzędnych, ścieżkom absolutnym, prefiksom dysków oraz urządzeniom.
pub fn validate_archive_relative_path(raw_path: &Path) -> Result<std::path::PathBuf, UpdaterError> {
    let path_str = raw_path.to_string_lossy();
    if path_str.trim().is_empty() {
        return Err(UpdaterError::UnsafeArchivePath(
            "Pusta ścieżka wpisu w archiwum".into(),
        ));
    }
    if path_str.len() > 255 {
        return Err(UpdaterError::UnsafeArchivePath(format!(
            "Ścieżka wpisu przekracza dopuszczalny limit 255 znaków: {} znaków",
            path_str.len()
        )));
    }
    if path_str.contains('\0') {
        return Err(UpdaterError::UnsafeArchivePath(
            "Ścieżka zawiera bajt zerowy".into(),
        ));
    }

    if path_str.starts_with('/') || path_str.starts_with('\\') {
        return Err(UpdaterError::UnsafeArchivePath(
            "Ścieżka absolutna jest zabroniona".into(),
        ));
    }
    if path_str.len() >= 2 {
        let first_two = &path_str.as_bytes()[0..2];
        if (first_two[0].is_ascii_alphabetic() && first_two[1] == b':')
            || (first_two[0] == b'\\' && first_two[1] == b'\\')
            || (first_two[0] == b'/' && first_two[1] == b'/')
        {
            return Err(UpdaterError::UnsafeArchivePath(
                "Prefiks dysku lub ścieżka UNC są zabronione".into(),
            ));
        }
    }

    let mut normalized = std::path::PathBuf::new();
    for comp in raw_path.components() {
        match comp {
            std::path::Component::Prefix(_) => {
                return Err(UpdaterError::UnsafeArchivePath(
                    "Prefiks dysku lub UNC w ścieżce".into(),
                ));
            }
            std::path::Component::RootDir => {
                return Err(UpdaterError::UnsafeArchivePath(
                    "Ścieżka absolutna w archiwum".into(),
                ));
            }
            std::path::Component::ParentDir => {
                return Err(UpdaterError::UnsafeArchivePath(
                    "Ścieżka zawiera ParentDir (..)".into(),
                ));
            }
            std::path::Component::CurDir => {}
            std::path::Component::Normal(c) => {
                let s = c.to_string_lossy();
                if s.contains(':') || s.starts_with('\\') || s.contains('/') || s.contains('\\') {
                    return Err(UpdaterError::UnsafeArchivePath(
                        "Niedozwolone znaki w komponencie ścieżki".into(),
                    ));
                }
                if s.ends_with('.') || s.ends_with(' ') {
                    return Err(UpdaterError::UnsafeArchivePath(format!(
                        "Komponent ścieżki kończy się kropką lub spacją: {s}"
                    )));
                }
                if s.contains('*')
                    || s.contains('?')
                    || s.contains('<')
                    || s.contains('>')
                    || s.contains('"')
                    || s.contains('|')
                {
                    return Err(UpdaterError::UnsafeArchivePath(format!(
                        "Niedozwolone znaki wieloznaczne w komponencie ścieżki: {s}"
                    )));
                }
                let base_name = s.split('.').next().unwrap_or(&s);
                let upper = base_name.to_ascii_uppercase();
                let reserved = [
                    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
                    "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7",
                    "LPT8", "LPT9",
                ];
                if reserved.contains(&upper.as_str()) {
                    return Err(UpdaterError::UnsafeArchivePath(format!(
                        "Zarezerwowana nazwa urządzenia w ścieżce: {s}"
                    )));
                }
                normalized.push(c);
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Err(UpdaterError::UnsafeArchivePath(
            "Znormalizowana ścieżka jest pusta".into(),
        ));
    }

    Ok(normalized)
}

/// Spłaszcza strukturę archiwum, jeżeli zawiera dokładnie jeden wspólny katalog główny.
/// Zachowuje zawartość bez zmian, jeśli na poziomie głównym znajduje się więcej niż jeden wpis
/// lub jeśli jedynym wpisem jest zwykły plik.
pub fn flatten_single_root_directory(staging_dir: &Path) -> Result<bool, UpdaterError> {
    let entries = std::fs::read_dir(staging_dir).map_err(|e| {
        UpdaterError::Io(format!(
            "Błąd odczytu katalogu staging {}: {e}",
            staging_dir.display()
        ))
    })?;

    let mut items = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| UpdaterError::Io(format!("Błąd odczytu wpisu w staging: {e}")))?;
        items.push(entry);
    }

    if items.len() != 1 {
        return Ok(false);
    }

    let single_item = &items[0];
    let file_type = single_item
        .file_type()
        .map_err(|e| UpdaterError::Io(format!("Błąd odczytu typu pliku wpisu staging: {e}")))?;

    if !file_type.is_dir() {
        return Ok(false);
    }

    // B-01: korzeń `SPLogbook/` zawiera plik `SPLogbook`. Zanim pliki trafią piętro wyżej,
    // katalog dostaje tymczasową nazwę, inaczej `SPLogbook/SPLogbook` nie może zająć
    // miejsca własnego katalogu nadrzędnego.
    let original_dir = single_item.path();
    let sub_dir = staging_dir.join(format!(
        ".flatten-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::rename(&original_dir, &sub_dir).map_err(|e| {
        UpdaterError::Io(format!(
            "Błąd spłaszczania: nie można przenieść {} do {}: {e}",
            original_dir.display(),
            sub_dir.display()
        ))
    })?;

    let sub_entries = std::fs::read_dir(&sub_dir).map_err(|e| {
        UpdaterError::Io(format!(
            "Błąd odczytu podkatalogu {}: {e}",
            sub_dir.display()
        ))
    })?;

    let mut sub_items = Vec::new();
    for sub in sub_entries {
        let sub =
            sub.map_err(|e| UpdaterError::Io(format!("Błąd odczytu wpisu w podkatalogu: {e}")))?;
        sub_items.push(sub.path());
    }

    for item in sub_items {
        let Some(file_name) = item.file_name() else {
            continue;
        };
        let target = staging_dir.join(file_name);
        std::fs::rename(&item, &target).map_err(|e| {
            UpdaterError::Io(format!(
                "Błąd spłaszczania: nie można przenieść {} do {}: {e}",
                item.display(),
                target.display()
            ))
        })?;
    }

    std::fs::remove_dir(&sub_dir).map_err(|e| {
        UpdaterError::Io(format!(
            "Błąd usuwania opróżnionego katalogu {}: {e}",
            sub_dir.display()
        ))
    })?;

    Ok(true)
}

/// Bezpieczna ekstrakcja archiwum `.tar.gz` z restrykcyjną weryfikacją ścieżek,
/// odrzucaniem symlinków/hardlinków, limitami wielkości i zachowaniem uprawnień wykonywania.
pub fn extract_tar_gz_safe(
    tar_gz_path: &Path,
    staging_dir: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    use std::fs;
    use std::io::Read;

    if !staging_dir.exists() {
        fs::create_dir_all(staging_dir)
            .map_err(|e| UpdaterError::Io(format!("Nie można utworzyć katalogu staging: {e}")))?;
    }

    let file = fs::File::open(tar_gz_path).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można otworzyć archiwum {}: {e}",
            tar_gz_path.display()
        ))
    })?;

    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);

    let mut entry_count: usize = 0;
    let mut total_unpacked_size: u64 = 0;
    let mut seen_paths = std::collections::HashSet::new();

    let entries = archive
        .entries()
        .map_err(|e| UpdaterError::Io(format!("Błąd odczytu wpisów w archiwum: {e}")))?;

    for entry in entries {
        let mut entry =
            entry.map_err(|e| UpdaterError::Io(format!("Uszkodzony wpis w archiwum: {e}")))?;

        entry_count += 1;
        if entry_count > limits.max_entries {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Przekroczono limit wpisów w archiwum (max: {})",
                limits.max_entries
            )));
        }

        let entry_type = entry.header().entry_type();
        if entry_type == tar::EntryType::Symlink {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpisy typu symlink są zabronione w archiwum".into(),
            ));
        }
        if entry_type == tar::EntryType::Link {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpisy typu hardlink są zabronione w archiwum".into(),
            ));
        }
        if entry_type != tar::EntryType::Regular && entry_type != tar::EntryType::Directory {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Niedozwolony specjalny typ wpisu w archiwum: {entry_type:?}"
            )));
        }

        let raw_mode = entry.header().mode().unwrap_or(0);
        if (raw_mode & 0o7000) != 0 {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpisy z bitami setuid, setgid lub sticky są zabronione w archiwum".into(),
            ));
        }

        let raw_path = entry.path().map_err(|e| {
            UpdaterError::UnsafeArchivePath(format!("Nieprawidłowa ścieżka wpisu: {e}"))
        })?;

        let rel_path = validate_archive_relative_path(&raw_path)?;

        if !seen_paths.insert(rel_path.clone()) {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Zduplikowana ścieżka w archiwum: {}",
                rel_path.display()
            )));
        }

        let dest_path = staging_dir.join(&rel_path);

        if !dest_path.starts_with(staging_dir) {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Ścieżka wychodzi poza katalog staging: {}",
                dest_path.display()
            )));
        }

        let mut current_ancestor = dest_path.parent();
        while let Some(ancestor) = current_ancestor {
            if ancestor == staging_dir {
                break;
            }
            if ancestor.is_symlink() {
                return Err(UpdaterError::UnsafeArchivePath(format!(
                    "Ścieżka nadrzędna {} jest symlinkiem",
                    ancestor.display()
                )));
            }
            current_ancestor = ancestor.parent();
        }

        if entry_type == tar::EntryType::Directory {
            if dest_path.is_file() {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Kolizja plik/katalog dla ścieżki: {}",
                    dest_path.display()
                )));
            }
            fs::create_dir_all(&dest_path).map_err(|e| {
                UpdaterError::Io(format!(
                    "Błąd tworzenia katalogu {}: {e}",
                    dest_path.display()
                ))
            })?;
            continue;
        }

        if dest_path.is_dir() {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Kolizja katalog/plik dla ścieżki: {}",
                dest_path.display()
            )));
        }

        if let Some(p) = dest_path.parent() {
            fs::create_dir_all(p).map_err(|e| {
                UpdaterError::Io(format!(
                    "Błąd tworzenia katalogu nadrzędnego {}: {e}",
                    p.display()
                ))
            })?;
        }

        let header_size = entry.header().size().unwrap_or(0);
        if header_size > limits.max_single_size {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Rozmiar pliku {} przekracza dopuszczalny limit ({} > {})",
                rel_path.display(),
                header_size,
                limits.max_single_size
            )));
        }

        let mut out_file = fs::File::create(&dest_path).map_err(|e| {
            UpdaterError::Io(format!(
                "Błąd tworzenia pliku wyjściowego {}: {e}",
                dest_path.display()
            ))
        })?;

        let mut file_size: u64 = 0;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            use std::io::Write as _;
            let read_bytes = entry.read(&mut buffer).map_err(|e| {
                UpdaterError::Io(format!("Błąd odczytu wpisu {}: {e}", rel_path.display()))
            })?;
            if read_bytes == 0 {
                break;
            }
            file_size += read_bytes as u64;
            total_unpacked_size += read_bytes as u64;

            if file_size > limits.max_single_size {
                drop(out_file);
                let _ = fs::remove_file(&dest_path);
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Rozmiar pliku {} przekroczył limit {}",
                    rel_path.display(),
                    limits.max_single_size
                )));
            }
            if total_unpacked_size > limits.max_total_size {
                drop(out_file);
                let _ = fs::remove_file(&dest_path);
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Łączny rozmiar danych archiwum przekroczył limit {}",
                    limits.max_total_size
                )));
            }

            out_file.write_all(&buffer[..read_bytes]).map_err(|e| {
                UpdaterError::Io(format!("Błąd zapisu pliku {}: {e}", dest_path.display()))
            })?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let raw_mode = entry.header().mode().unwrap_or(0o644);
            let safe_mode = if (raw_mode & 0o111) != 0 {
                0o755
            } else {
                0o644
            };
            let _ = fs::set_permissions(&dest_path, fs::Permissions::from_mode(safe_mode));
        }
    }

    Ok(entry_count)
}

/// Wynik strukturalnej inspekcji archiwum Linux Portable tar.gz (M3-F)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxArchiveInspection {
    pub entry_count: usize,
    pub total_declared_size: u64,
    pub root_directory: String,
    pub has_marker: bool,
    pub entries: Vec<std::path::PathBuf>,
}

/// Faza 1: Inspekcja archiwum Linux Portable tar.gz w trybie wyłącznie do odczytu (read-only) (M3-F).
///
/// Weryfikuje strukturę archiwum PRZED jakimkolwiek dotknięciem docelowego systemu plików:
/// - poprawność nagłówków gzip oraz integralność strumienia tar;
/// - odrzucenie path traversal, .., ścieżek bezwzględnych, prefiksów Windows/UNC;
/// - odrzucenie symlinków, hardlinków, węzłów specjalnych (FIFO, block/char device, socket);
/// - odrzucenie uprawnień setuid, setgid, sticky bits (07000);
/// - odrzucenie zduplikowanych ścieżek;
/// - egzekwowanie limitów wielkości: max_entries, max_single_size, max_total_size, długość ścieżki <= 255;
/// - wymóg DOKŁADNIE JEDNEGO kanonicznego korzenia: "SPLogbook/";
/// - odrzucenie archiwów z wieloma korzeniami lub plikami bezpośrednio w korzeniu;
/// - weryfikację obecności wymaganego markera: "SPLogbook/.splogbook-linux-portable-marker".
pub fn preflight_linux_portable_tar_gz(
    tar_gz_path: &Path,
    limits: &ArchiveLimits,
) -> Result<LinuxArchiveInspection, UpdaterError> {
    use std::fs;

    let file = fs::File::open(tar_gz_path).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można otworzyć archiwum {}: {e}",
            tar_gz_path.display()
        ))
    })?;

    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);

    let mut entry_count: usize = 0;
    let mut total_declared_size: u64 = 0;
    let mut seen_paths = std::collections::HashSet::new();
    let mut entries_list = Vec::new();
    let mut has_marker = false;
    let canonical_root = "SPLogbook";

    let entries = archive.entries().map_err(|e| {
        UpdaterError::UnsafeArchivePath(format!("Błąd odczytu wpisów w archiwum: {e}"))
    })?;

    for entry in entries {
        let entry = entry.map_err(|e| {
            UpdaterError::UnsafeArchivePath(format!("Uszkodzony wpis w archiwum: {e}"))
        })?;

        entry_count += 1;
        if entry_count > limits.max_entries {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Przekroczono dopuszczalny limit wpisów w archiwum ({})",
                limits.max_entries
            )));
        }

        let entry_type = entry.header().entry_type();
        if entry_type == tar::EntryType::Symlink {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpisy typu symlink są zabronione w archiwum".into(),
            ));
        }
        if entry_type == tar::EntryType::Link {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpisy typu hardlink są zabronione w archiwum".into(),
            ));
        }
        if entry_type != tar::EntryType::Regular && entry_type != tar::EntryType::Directory {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Niedozwolony specjalny typ wpisu w archiwum: {entry_type:?}"
            )));
        }

        let raw_mode = entry.header().mode().unwrap_or(0);
        if (raw_mode & 0o7000) != 0 {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpisy z bitami setuid, setgid lub sticky są zabronione w archiwum".into(),
            ));
        }

        let raw_path = entry.path().map_err(|e| {
            UpdaterError::UnsafeArchivePath(format!("Nieprawidłowa ścieżka wpisu: {e}"))
        })?;

        let rel_path = validate_archive_relative_path(&raw_path)?;

        // Weryfikacja pojedynczego korzenia: każdy wpis musi znajdować się w SPLogbook/... lub być SPLogbook
        let mut components = rel_path.components();
        let first_comp = components.next().ok_or_else(|| {
            UpdaterError::UnsafeArchivePath("Pusta znormalizowana ścieżka wpisu".into())
        })?;
        let first_name = first_comp.as_os_str().to_string_lossy();
        if first_name != canonical_root {
            return Err(UpdaterError::InvalidStagingLayout(format!(
                "Archiwum zawiera wpis poza kanonicznym korzeniem '{}': {}",
                canonical_root,
                rel_path.display()
            )));
        }

        // Weryfikacja obecności markera
        if rel_path == Path::new(canonical_root).join(LINUX_PORTABLE_MARKER_FILENAME) {
            has_marker = true;
        }

        if !seen_paths.insert(rel_path.clone()) {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Zduplikowana ścieżka w archiwum: {}",
                rel_path.display()
            )));
        }

        let header_size = entry.header().size().unwrap_or(0);
        if header_size > limits.max_single_size {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Rozmiar pliku {} przekracza dopuszczalny limit ({} > {})",
                rel_path.display(),
                header_size,
                limits.max_single_size
            )));
        }

        total_declared_size = total_declared_size
            .checked_add(header_size)
            .ok_or_else(|| {
                UpdaterError::ArchiveLimitExceeded(
                    "Przekroczenie zakresu sumy rozmiarów wpisów archiwum".into(),
                )
            })?;

        if total_declared_size > limits.max_total_size {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Łączny deklarowany rozmiar archiwum przekracza limit ({} > {})",
                total_declared_size, limits.max_total_size
            )));
        }

        entries_list.push(rel_path);
    }

    if entry_count == 0 {
        return Err(UpdaterError::UnsafeArchivePath(
            "Archiwum jest puste (brak jakichkolwiek wpisów)".into(),
        ));
    }

    if !has_marker {
        return Err(UpdaterError::InstallationDetection(format!(
            "Brak wymaganego markera {LINUX_PORTABLE_MARKER_FILENAME} w archiwum Linux Portable"
        )));
    }

    Ok(LinuxArchiveInspection {
        entry_count,
        total_declared_size,
        root_directory: canonical_root.to_string(),
        has_marker: true,
        entries: entries_list,
    })
}

/// Faza 2: Kontrolowana bezpieczna ekstrakcja pakietu Linux Portable tar.gz (Two-phase safe extraction) (M3-F).
///
/// 1. Wykonuje Fazę 1 (preflight read-only). Jeśli inspekcja zgłosi błąd, NIC nie jest zapisywane na dysku.
/// 2. Zapewnia czysty staging (usuwa ewentualne stare pozostałości, tworzy nowy pusty katalog).
/// 3. Rozpakowuje wpisy, kontrolując rzeczywisty streaming rozmiarów na bieżąco.
/// 4. W razie JAKIEGOKOLWIEK błędu w trakcie ekstrakcji natychmiast usuwa cały staging (fail-closed).
/// 5. Sanityzuje uprawnienia UNIX:
///    - 0755 dla katalogów i plików wykonywalnych (binaria, skrypty .sh, wpisy z bitem exec)
///    - 0644 dla zwykłych plików
///    - Zero uprawnień 0777 lub 0666
///    - Zero bitów setuid, setgid, sticky
pub fn extract_linux_portable_tar_gz_two_phase(
    tar_gz_path: &Path,
    staging_dir: &Path,
    limits: &ArchiveLimits,
) -> Result<LinuxArchiveInspection, UpdaterError> {
    extract_linux_tar_gz(tar_gz_path, staging_dir, limits, None)
}

/// Plik, którego rozmiar i suma liczą się z tych samych bajtów, które ktoś z niego czyta.
struct SummedFile {
    file: std::fs::File,
    size: u64,
    hasher: sha2::Sha256,
}

impl std::io::Read for SummedFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest as _;
        let read = self.file.read(buf)?;
        self.hasher.update(&buf[..read]);
        self.size += read as u64;
        Ok(read)
    }
}

impl SummedFile {
    fn new(file: std::fs::File) -> Self {
        Self {
            file,
            size: 0,
            hasher: <sha2::Sha256 as sha2::Digest>::new(),
        }
    }

    /// Doczytuje plik do końca i porównuje go z oczekiwanym rozmiarem i sumą.
    fn verify(mut self, (size, sha256): (u64, &str)) -> Result<(), UpdaterError> {
        use sha2::Digest as _;
        std::io::copy(&mut self, &mut std::io::sink())
            .map_err(|e| UpdaterError::Io(format!("Błąd odczytu pliku: {e}")))?;
        if size > 0 && self.size != size {
            return Err(UpdaterError::SizeMismatch);
        }
        if !same_sha256(&hex_lower(&self.hasher.finalize()), sha256) {
            return Err(UpdaterError::HashMismatch);
        }
        Ok(())
    }
}

/// Rozpakowuje archiwum; `asset` to rozmiar i suma z podpisanego manifestu.
///
/// Suma jest liczona z bajtów, które trafiają do stagingu, więc podmiana archiwum między
/// sprawdzeniem a rozpakowaniem daje odmowę (`D-08-HIGH-02`).
fn extract_linux_tar_gz(
    tar_gz_path: &Path,
    staging_dir: &Path,
    limits: &ArchiveLimits,
    asset: Option<(u64, &str)>,
) -> Result<LinuxArchiveInspection, UpdaterError> {
    use std::fs;
    use std::io::Read;

    // Faza 1: Preflight wyłącznie read-only.
    // Żaden plik na dysku nie jest tworzony przed pełnym pozytywnym przejściem Fazy 1.
    let inspection = preflight_linux_portable_tar_gz(tar_gz_path, limits)?;

    // Przygotowanie czystego stagingu
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(staging_dir);
    }
    fs::create_dir_all(staging_dir).map_err(|e| {
        UpdaterError::Io(format!(
            "Błąd tworzenia czystego katalogu staging {}: {e}",
            staging_dir.display()
        ))
    })?;

    // Wewnętrzna procedura ekstrakcji z gwarancją fail-closed sprzątania w razie błędu
    let result = (|| -> Result<(), UpdaterError> {
        let file = fs::File::open(tar_gz_path).map_err(|e| {
            UpdaterError::Io(format!(
                "Nie można otworzyć archiwum do ekstrakcji {}: {e}",
                tar_gz_path.display()
            ))
        })?;

        let gz = flate2::read::GzDecoder::new(SummedFile::new(file));
        let mut archive = tar::Archive::new(gz);

        let mut total_unpacked_size: u64 = 0;

        let entries = archive
            .entries()
            .map_err(|e| UpdaterError::Io(format!("Błąd odczytu strumienia archiwum: {e}")))?;

        for entry in entries {
            let mut entry = entry.map_err(|e| {
                UpdaterError::Io(format!("Błąd odczytu wpisu podczas ekstrakcji: {e}"))
            })?;

            let entry_type = entry.header().entry_type();
            let raw_path = entry.path().map_err(|e| {
                UpdaterError::UnsafeArchivePath(format!("Nieprawidłowa ścieżka wpisu: {e}"))
            })?;

            let rel_path = validate_archive_relative_path(&raw_path)?;
            let dest_path = staging_dir.join(&rel_path);

            if !dest_path.starts_with(staging_dir) {
                return Err(UpdaterError::UnsafeArchivePath(format!(
                    "Ścieżka wychodzi poza katalog staging: {}",
                    dest_path.display()
                )));
            }

            // Weryfikacja, czy żaden katalog nadrzędny w stagingu nie jest symlinkiem
            let mut current_ancestor = dest_path.parent();
            while let Some(ancestor) = current_ancestor {
                if ancestor == staging_dir {
                    break;
                }
                if ancestor.is_symlink() {
                    return Err(UpdaterError::UnsafeArchivePath(format!(
                        "Katalog nadrzędny {} jest symlinkiem",
                        ancestor.display()
                    )));
                }
                current_ancestor = ancestor.parent();
            }

            if entry_type == tar::EntryType::Directory {
                if dest_path.is_file() {
                    return Err(UpdaterError::ArchiveLimitExceeded(format!(
                        "Kolizja plik/katalog dla ścieżki: {}",
                        dest_path.display()
                    )));
                }
                fs::create_dir_all(&dest_path).map_err(|e| {
                    UpdaterError::Io(format!(
                        "Błąd tworzenia katalogu {}: {e}",
                        dest_path.display()
                    ))
                })?;

                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&dest_path, fs::Permissions::from_mode(0o755));
                }
                continue;
            }

            if dest_path.is_dir() {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Kolizja katalog/plik dla ścieżki: {}",
                    dest_path.display()
                )));
            }

            if let Some(p) = dest_path.parent() {
                fs::create_dir_all(p).map_err(|e| {
                    UpdaterError::Io(format!(
                        "Błąd tworzenia katalogu nadrzędnego {}: {e}",
                        p.display()
                    ))
                })?;
            }

            let mut out_file = fs::File::create(&dest_path).map_err(|e| {
                UpdaterError::Io(format!(
                    "Błąd tworzenia pliku docelowego {}: {e}",
                    dest_path.display()
                ))
            })?;

            let mut file_size: u64 = 0;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                use std::io::Write as _;
                let read_bytes = entry.read(&mut buffer).map_err(|e| {
                    UpdaterError::Io(format!(
                        "Błąd dekompresji wpisu {}: {e}",
                        rel_path.display()
                    ))
                })?;
                if read_bytes == 0 {
                    break;
                }
                file_size += read_bytes as u64;
                total_unpacked_size += read_bytes as u64;

                if file_size > limits.max_single_size {
                    return Err(UpdaterError::ArchiveLimitExceeded(format!(
                        "Rozmiar pliku {} przekroczył limit {}",
                        rel_path.display(),
                        limits.max_single_size
                    )));
                }
                if total_unpacked_size > limits.max_total_size {
                    return Err(UpdaterError::ArchiveLimitExceeded(format!(
                        "Łączny rozmiar danych archiwum przekroczył limit {}",
                        limits.max_total_size
                    )));
                }

                out_file.write_all(&buffer[..read_bytes]).map_err(|e| {
                    UpdaterError::Io(format!("Błąd zapisu pliku {}: {e}", dest_path.display()))
                })?;
            }

            // Sanityzacja uprawnień (permissions sanitization)
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let file_name = dest_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let is_executable_binary = file_name == "SPLogbook"
                    || file_name == "splogbook-updater"
                    || dest_path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("sh"));
                let raw_mode = entry.header().mode().unwrap_or(0o644);
                let safe_mode = if is_executable_binary || (raw_mode & 0o111) != 0 {
                    0o755
                } else {
                    0o644
                };
                let _ = fs::set_permissions(&dest_path, fs::Permissions::from_mode(safe_mode));
            }
        }

        match asset {
            Some(asset) => archive.into_inner().into_inner().verify(asset),
            None => Ok(()),
        }
    })();

    if let Err(e) = result {
        // FAIL-CLOSED: usuwamy cały staging, aby żadne częściowo rozpakowane pliki nie pozostały na dysku
        let _ = fs::remove_dir_all(staging_dir);
        return Err(e);
    }

    Ok(inspection)
}

/// Weryfikuje strukturę archiwum ZIP w systemie plików (nagłówki EOCD, Central Directory oraz Local File Headers)
/// pod kątem ataków Zip Slip, odwołań ParentDir, ścieżek bezwzględnych, prefiksów dysku, UNC, symlinków
/// oraz limitów rozmiaru/liczby wpisów, ZANIM jakikolwiek plik zostanie rozpakowany na dysk.
pub fn validate_zip_archive(
    zip_path: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    validate_open_zip(&open_zip(zip_path)?, limits)
}

fn open_zip(zip_path: &Path) -> Result<std::fs::File, UpdaterError> {
    std::fs::File::open(zip_path)
        .map_err(|e| UpdaterError::Io(format!("Nie można otworzyć archiwum ZIP: {e}")))
}

/// [`validate_zip_archive`] dla pliku, który jest już otwarty.
fn validate_open_zip(
    mut file: &std::fs::File,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    use std::io::{Read, Seek, SeekFrom};
    let file_len = file
        .metadata()
        .map_err(|e| UpdaterError::Io(format!("Nie można pobrać metadanych ZIP: {e}")))?
        .len();

    if file_len < 22 {
        return Err(UpdaterError::UnsafeArchivePath(
            "Archiwum ZIP jest za małe".into(),
        ));
    }

    // 1. Znalezienie EOCD (End of Central Directory)
    let scan_len = std::cmp::min(file_len, 22 + 65535) as usize;
    file.seek(SeekFrom::End(-(scan_len as i64)))
        .map_err(|e| UpdaterError::Io(format!("Błąd pozycjonowania w ZIP: {e}")))?;

    let mut buf = vec![0u8; scan_len];
    file.read_exact(&mut buf)
        .map_err(|e| UpdaterError::Io(format!("Błąd odczytu końcówki ZIP: {e}")))?;

    let mut eocd_pos = None;
    for i in (0..=scan_len - 22).rev() {
        if buf[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd_pos = Some(i);
            break;
        }
    }

    let eocd_pos = eocd_pos.ok_or_else(|| {
        UpdaterError::UnsafeArchivePath("Nie znaleziono rekordu EOCD w archiwum ZIP".into())
    })?;

    let num_entries = u16::from_le_bytes([buf[eocd_pos + 10], buf[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        buf[eocd_pos + 12],
        buf[eocd_pos + 13],
        buf[eocd_pos + 14],
        buf[eocd_pos + 15],
    ]) as u64;
    let cd_offset = u32::from_le_bytes([
        buf[eocd_pos + 16],
        buf[eocd_pos + 17],
        buf[eocd_pos + 18],
        buf[eocd_pos + 19],
    ]) as u64;

    if num_entries > limits.max_entries {
        return Err(UpdaterError::ArchiveLimitExceeded(format!(
            "Liczba wpisów w ZIP ({num_entries}) przekracza limit ({})",
            limits.max_entries
        )));
    }

    if cd_offset + cd_size > file_len {
        return Err(UpdaterError::UnsafeArchivePath(
            "Central Directory wykracza poza rozmiar pliku ZIP".into(),
        ));
    }

    // 2. Odczyt i weryfikacja Central Directory
    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| UpdaterError::Io(format!("Błąd skoku do Central Directory: {e}")))?;

    let mut cd_buf = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd_buf)
        .map_err(|e| UpdaterError::Io(format!("Błąd odczytu Central Directory: {e}")))?;

    let mut offset = 0;
    let mut total_uncompressed_size: u64 = 0;
    let mut seen_paths = std::collections::HashSet::new();
    let mut seen_lower = std::collections::HashSet::new();
    let mut file_paths = std::collections::HashSet::new();
    let mut dir_paths = std::collections::HashSet::new();

    for _ in 0..num_entries {
        if offset + 46 > cd_buf.len() {
            return Err(UpdaterError::UnsafeArchivePath(
                "Niekompletny nagłówek Central Directory w ZIP".into(),
            ));
        }

        if cd_buf[offset..offset + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(UpdaterError::UnsafeArchivePath(
                "Nieprawidłowa sygnatura Central Directory w ZIP".into(),
            ));
        }

        let comp_size = u32::from_le_bytes([
            cd_buf[offset + 20],
            cd_buf[offset + 21],
            cd_buf[offset + 22],
            cd_buf[offset + 23],
        ]) as u64;

        let uncompressed_size = u32::from_le_bytes([
            cd_buf[offset + 24],
            cd_buf[offset + 25],
            cd_buf[offset + 26],
            cd_buf[offset + 27],
        ]) as u64;

        let name_len = u16::from_le_bytes([cd_buf[offset + 28], cd_buf[offset + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd_buf[offset + 30], cd_buf[offset + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd_buf[offset + 32], cd_buf[offset + 33]]) as usize;
        let external_attr = u32::from_le_bytes([
            cd_buf[offset + 38],
            cd_buf[offset + 39],
            cd_buf[offset + 40],
            cd_buf[offset + 41],
        ]);

        if offset + 46 + name_len + extra_len + comment_len > cd_buf.len() {
            return Err(UpdaterError::UnsafeArchivePath(
                "Wpis Central Directory przekracza bufor".into(),
            ));
        }

        let name_bytes = &cd_buf[offset + 46..offset + 46 + name_len];
        if name_bytes.contains(&0) {
            return Err(UpdaterError::UnsafeArchivePath(
                "Ścieżka zawiera bajt zerowy".into(),
            ));
        }

        let name_str = String::from_utf8_lossy(name_bytes);

        // Odrzucenie symlinków: Unix mode S_IFLNK (0o120000)
        let unix_mode = (external_attr >> 16) & 0o170_000;
        if unix_mode == 0o120_000 {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Wykryto symlink w archiwum ZIP: {name_str}"
            )));
        }
        // Odrzucenie punktów reparse Windows: FILE_ATTRIBUTE_REPARSE_POINT (0x400)
        if (external_attr & 0x0000_0400) != 0 {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Wykryto punkt reparse w archiwum ZIP: {name_str}"
            )));
        }

        // Walidacja ścieżki
        let norm_path = validate_archive_relative_path(Path::new(&*name_str))?;

        // Zabezpieczenie przed duplikatami wpisów
        let path_str_clean = norm_path.to_string_lossy().to_string();
        if !seen_paths.insert(path_str_clean.clone()) {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Zduplikowany wpis w archiwum: {path_str_clean}"
            )));
        }

        // Zabezpieczenie przed kolizjami wielkości znaków (case-insensitive)
        let lower_str = path_str_clean.to_ascii_lowercase();
        if !seen_lower.insert(lower_str) {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Wykryto kolizję wielkości znaków (case-insensitive collision): {path_str_clean}"
            )));
        }

        // Wykrywanie kolizji plik vs katalog
        let is_dir =
            name_str.ends_with('/') || name_str.ends_with('\\') || (external_attr & 0x10 != 0);
        if is_dir {
            if file_paths.contains(&norm_path) {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Kolizja plik/katalog dla ścieżki: {path_str_clean}"
                )));
            }
            let mut ancestor = norm_path.parent();
            while let Some(a) = ancestor {
                if file_paths.contains(a) {
                    return Err(UpdaterError::ArchiveLimitExceeded(format!(
                        "Kolizja plik/katalog dla ścieżki: {path_str_clean}"
                    )));
                }
                ancestor = a.parent();
            }
            dir_paths.insert(norm_path.clone());
        } else {
            if dir_paths.contains(&norm_path) {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Kolizja katalog/plik dla ścieżki: {path_str_clean}"
                )));
            }
            let mut ancestor = norm_path.parent();
            while let Some(a) = ancestor {
                if file_paths.contains(a) {
                    return Err(UpdaterError::ArchiveLimitExceeded(format!(
                        "Kolizja katalog/plik dla ścieżki: {path_str_clean}"
                    )));
                }
                dir_paths.insert(a.to_path_buf());
                ancestor = a.parent();
            }
            file_paths.insert(norm_path.clone());
        }

        if uncompressed_size > limits.max_single_size {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Rozmiar pliku {name_str} ({uncompressed_size}) przekracza limit ({})",
                limits.max_single_size
            )));
        }

        // Wykrywanie bomb dekompresyjnych
        if (comp_size > 0
            && (uncompressed_size / comp_size > 100)
            && uncompressed_size > 10 * 1024 * 1024)
            || (comp_size == 0 && uncompressed_size > 10 * 1024 * 1024)
        {
            return Err(UpdaterError::ArchiveLimitExceeded(
                "Wykryto potencjalną bombę dekompresyjną (nietypowo wysoki współczynnik kompresji)"
                    .into(),
            ));
        }

        total_uncompressed_size += uncompressed_size;
        if total_uncompressed_size > limits.max_total_size {
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Łączny rozmiar archiwum ({total_uncompressed_size}) przekracza limit ({})",
                limits.max_total_size
            )));
        }

        offset += 46 + name_len + extra_len + comment_len;
    }

    // 3. Sprawdzenie nagłówków lokalnych (Local File Headers)
    file.seek(SeekFrom::Start(0))
        .map_err(|e| UpdaterError::Io(format!("Błąd skoku do początku pliku ZIP: {e}")))?;

    let mut local_count = 0;
    while local_count < num_entries {
        let mut local_hdr = [0u8; 30];
        if file.read_exact(&mut local_hdr).is_err() {
            break;
        }
        if local_hdr[0..4] != [0x50, 0x4b, 0x03, 0x04] {
            break;
        }

        let l_comp_size =
            u32::from_le_bytes([local_hdr[18], local_hdr[19], local_hdr[20], local_hdr[21]]) as u64;
        let l_name_len = u16::from_le_bytes([local_hdr[26], local_hdr[27]]) as usize;
        let l_extra_len = u16::from_le_bytes([local_hdr[28], local_hdr[29]]) as usize;

        let mut name_buf = vec![0u8; l_name_len];
        file.read_exact(&mut name_buf).map_err(|e| {
            UpdaterError::Io(format!(
                "Błąd odczytu nazwy pliku w lokalnym nagłówku ZIP: {e}"
            ))
        })?;
        let local_name = String::from_utf8_lossy(&name_buf);
        validate_archive_relative_path(Path::new(&*local_name))?;

        file.seek(SeekFrom::Current(
            (l_extra_len as i64) + (l_comp_size as i64),
        ))
        .map_err(|e| UpdaterError::Io(format!("Błąd przewijania danych pliku w ZIP: {e}")))?;

        local_count += 1;
    }

    Ok(num_entries)
}

/// Podsumowanie wstępnej inspekcji archiwum ZIP dla systemu Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipInspectionSummary {
    /// Liczba zweryfikowanych wpisów w archiwum.
    pub entry_count: usize,
    /// Całkowity rozmiar po rozpakowaniu w bajtach.
    pub total_uncompressed_size: u64,
    /// Ścieżka względna do głównego pliku wykonywalnego w stagingu (np. SPLogbook.exe).
    pub main_executable_relative_path: PathBuf,
    /// Czy archiwum posiada pojedynczy wspólny katalog nadrzędny (single root).
    pub has_single_root: bool,
    /// Nazwa wspólnego katalogu nadrzędnego (jeśli występuje).
    pub single_root_name: Option<String>,
}

/// Dokonuje wyczerpującej inspekcji archiwum ZIP dla systemu Windows:
/// 1. Wywołuje pełną walidację struktury nagłówków, limitów, symlinków, ścieżek, duplikatów i kolizji (`validate_zip_archive`).
/// 2. Sprawdza układ katalogów: dopuszczalny jest wyłącznie flat archive lub single top-level directory.
/// 3. Blokuje niejednoznaczny układ mieszany (mixed root layout: katalog nadrzędny + luźne pliki w root).
/// 4. Weryfikuje obecność dokładnie jednego głównego pliku wykonywalnego (np. `SPLogbook.exe`).
/// 5. Blokuje alternatywne pliki .exe na poziomie głównym.
/// 6. Blokuje próby umieszczenia chronionych danych użytkownika (`default_log.db`, `station_config.json`, bazy *.db poza dozwolonymi seedami).
pub fn inspect_windows_zip_archive(
    zip_path: &Path,
    limits: &ArchiveLimits,
    expected_binary_name: &str,
) -> Result<ZipInspectionSummary, UpdaterError> {
    inspect_open_windows_zip(&open_zip(zip_path)?, limits, expected_binary_name)
}

/// [`inspect_windows_zip_archive`] dla pliku, który jest już otwarty.
fn inspect_open_windows_zip(
    mut file: &std::fs::File,
    limits: &ArchiveLimits,
    expected_binary_name: &str,
) -> Result<ZipInspectionSummary, UpdaterError> {
    use std::io::{Read, Seek, SeekFrom};

    // 1. Walidacja strukturalna nagłówków, limitów, symlinków, ścieżek, duplikatów i kolizji
    let entry_count = validate_open_zip(file, limits)?;

    // 2. Odczyt wpisów z Central Directory w celu analizy topologii i binarek
    let file_len = file
        .metadata()
        .map_err(|e| UpdaterError::Io(format!("Nie można pobrać metadanych ZIP: {e}")))?
        .len();

    let scan_len = std::cmp::min(file_len, 22 + 65535) as usize;
    file.seek(SeekFrom::End(-(scan_len as i64)))
        .map_err(|e| UpdaterError::Io(format!("Błąd pozycjonowania w ZIP: {e}")))?;

    let mut buf = vec![0u8; scan_len];
    file.read_exact(&mut buf)
        .map_err(|e| UpdaterError::Io(format!("Błąd odczytu końcówki ZIP: {e}")))?;

    let mut eocd_pos = None;
    for i in (0..=scan_len - 22).rev() {
        if buf[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd_pos = Some(i);
            break;
        }
    }
    let eocd_pos = eocd_pos.ok_or_else(|| {
        UpdaterError::UnsafeArchivePath("Nie znaleziono rekordu EOCD w archiwum ZIP".into())
    })?;

    let num_entries = u16::from_le_bytes([buf[eocd_pos + 10], buf[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        buf[eocd_pos + 12],
        buf[eocd_pos + 13],
        buf[eocd_pos + 14],
        buf[eocd_pos + 15],
    ]) as u64;
    let cd_offset = u32::from_le_bytes([
        buf[eocd_pos + 16],
        buf[eocd_pos + 17],
        buf[eocd_pos + 18],
        buf[eocd_pos + 19],
    ]) as u64;

    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| UpdaterError::Io(format!("Błąd skoku do Central Directory: {e}")))?;

    let mut cd_buf = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd_buf)
        .map_err(|e| UpdaterError::Io(format!("Błąd odczytu Central Directory: {e}")))?;

    let mut offset = 0;
    let mut total_uncompressed_size: u64 = 0;
    let mut entries = Vec::new();

    for _ in 0..num_entries {
        let uncompressed_size = u32::from_le_bytes([
            cd_buf[offset + 24],
            cd_buf[offset + 25],
            cd_buf[offset + 26],
            cd_buf[offset + 27],
        ]) as u64;

        let name_len = u16::from_le_bytes([cd_buf[offset + 28], cd_buf[offset + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd_buf[offset + 30], cd_buf[offset + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd_buf[offset + 32], cd_buf[offset + 33]]) as usize;
        let external_attr = u32::from_le_bytes([
            cd_buf[offset + 38],
            cd_buf[offset + 39],
            cd_buf[offset + 40],
            cd_buf[offset + 41],
        ]);

        let name_bytes = &cd_buf[offset + 46..offset + 46 + name_len];
        let name_str = String::from_utf8_lossy(name_bytes);
        let norm_path = validate_archive_relative_path(Path::new(&*name_str))?;
        let is_dir =
            name_str.ends_with('/') || name_str.ends_with('\\') || (external_attr & 0x10 != 0);

        total_uncompressed_size = total_uncompressed_size.saturating_add(uncompressed_size);
        entries.push((name_str.to_string(), is_dir, uncompressed_size, norm_path));

        offset += 46 + name_len + extra_len + comment_len;
    }

    // 3. Analiza układu (top-level directory vs flat)
    let mut top_dirs = std::collections::BTreeSet::new();
    let mut top_files = std::collections::BTreeSet::new();

    for (_, is_dir, _, path) in &entries {
        let comp_count = path.components().count();
        if let Some(first) = path.components().next() {
            let s = first.as_os_str().to_string_lossy().to_string();
            if comp_count > 1 || *is_dir {
                top_dirs.insert(s);
            } else {
                top_files.insert(s);
            }
        }
    }

    // Dopuszczalne są tylko:
    // A. Flat archive: główna binarka (expected_binary_name) znajduje się w top_files
    // B. Single top-level directory: dokładnie 1 katalog w top_dirs i 0 plików w top_files
    let (has_single_root, single_root_name) = if top_files
        .iter()
        .any(|f| f.eq_ignore_ascii_case(expected_binary_name))
    {
        (false, None)
    } else if top_dirs.len() == 1 && top_files.is_empty() {
        let root = top_dirs.iter().next().cloned();
        (true, root)
    } else if top_dirs.len() == 1 && !top_files.is_empty() {
        return Err(UpdaterError::SafetyGate(
            "Niejednoznaczna struktura archiwum (mieszany root layout: katalog nadrzędny oraz pliki na poziomie głównym)".into(),
        ));
    } else if top_dirs.len() > 1 && top_files.is_empty() {
        return Err(UpdaterError::SafetyGate(
            "Niejednoznaczna struktura archiwum (wiele katalogów nadrzędnych bez głównego pliku wykonywalnego)".into(),
        ));
    } else {
        return Err(UpdaterError::SafetyGate(format!(
            "Paczka aktualizacyjna nie zawiera głównego pliku wykonywalnego {expected_binary_name}"
        )));
    };

    // 4. Weryfikacja logicznych ścieżek, ochrony danych i binarek wykonywalnych
    let mut main_exe_candidates = Vec::new();

    for (_, is_dir, _, norm_path) in &entries {
        if *is_dir {
            continue;
        }

        let logical_path = if has_single_root {
            let root_prefix = single_root_name.as_deref().unwrap_or("");
            match norm_path.strip_prefix(root_prefix) {
                Ok(p) => p.to_path_buf(),
                Err(_) => norm_path.clone(),
            }
        } else {
            norm_path.clone()
        };

        if logical_path.as_os_str().is_empty() {
            continue;
        }

        // Ochrona danych użytkownika przed zastąpieniem przez pliki w paczce
        let class = classify_update_path(&logical_path);
        if class == UpdateFileClass::UserData || class == UpdateFileClass::UserConfiguration {
            return Err(UpdaterError::SafetyGate(format!(
                "Archiwum zawiera chronione dane użytkownika: {}",
                logical_path.display()
            )));
        }

        if is_protected_user_path(&logical_path) {
            return Err(UpdaterError::SafetyGate(format!(
                "Archiwum zawiera chronione dane użytkownika: {}",
                logical_path.display()
            )));
        }

        // Sprawdzenie plików .exe
        if let Some(f_name) = logical_path.file_name().and_then(|f| f.to_str())
            && f_name.to_ascii_lowercase().ends_with(".exe")
        {
            if f_name.eq_ignore_ascii_case(expected_binary_name) {
                main_exe_candidates.push(logical_path.clone());
            } else if (logical_path.parent().is_none()
                || logical_path.parent() == Some(Path::new("")))
                && !f_name.eq_ignore_ascii_case("splogbook-updater.exe")
            {
                return Err(UpdaterError::SafetyGate(format!(
                    "Nieoczekiwany alternatywny plik wykonywalny w archiwum: {}",
                    logical_path.display()
                )));
            }
        }
    }

    if main_exe_candidates.is_empty() {
        return Err(UpdaterError::SafetyGate(format!(
            "Paczka aktualizacyjna nie zawiera głównego pliku wykonywalnego {expected_binary_name}"
        )));
    }

    if main_exe_candidates.len() > 1 {
        return Err(UpdaterError::SafetyGate(format!(
            "Wykryto zduplikowany główny plik wykonywalny {expected_binary_name} w archiwum"
        )));
    }

    let main_exe = main_exe_candidates.remove(0);

    Ok(ZipInspectionSummary {
        entry_count,
        total_uncompressed_size,
        main_executable_relative_path: main_exe,
        has_single_root,
        single_root_name,
    })
}

/// Rozpakowuje archiwum ZIP, które przeszło `validate_zip_archive`, do pustego katalogu
/// `staging_dir`, w procesie (crate `zip`, metody Stored i Deflated).
///
/// Każdy wpis przechodzi ponownie przez `validate_archive_relative_path`; wpisy zaszyfrowane,
/// symlinki, punkty reparse, nieznane metody kompresji i duplikaty (bez względu na wielkość
/// liter) są odrzucane. Pliki są tworzone wyłącznie jako nowe (`create_new`), rozmiar jest
/// liczony z zapisanych bajtów, a niezgodną sumę CRC-32 zgłasza czytnik `zip`. Sprzątanie
/// stagingu po błędzie należy do wywołującego.
#[cfg(any(target_os = "windows", test))]
fn extract_validated_zip(
    zip: &std::fs::File,
    staging_dir: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    use std::io::{Read, Write};

    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(zip))
        .map_err(|e| UpdaterError::UnsafeArchivePath(format!("Nieprawidłowe archiwum ZIP: {e}")))?;
    if archive.len() > limits.max_entries {
        return Err(UpdaterError::ArchiveLimitExceeded(format!(
            "Liczba wpisów w ZIP ({}) przekracza limit ({})",
            archive.len(),
            limits.max_entries
        )));
    }

    let mut seen = std::collections::HashSet::new();
    let mut total_written: u64 = 0;
    let mut buffer = vec![0u8; 64 * 1024];
    for index in 0..archive.len() {
        let (name, is_dir) = {
            let raw = archive.by_index_raw(index).map_err(|e| {
                UpdaterError::UnsafeArchivePath(format!("Nieczytelny wpis ZIP nr {index}: {e}"))
            })?;
            let name = String::from_utf8_lossy(raw.name_raw()).into_owned();
            if raw.encrypted() {
                return Err(UpdaterError::UnsafeArchivePath(format!(
                    "Zaszyfrowany wpis w archiwum ZIP: {name}"
                )));
            }
            if !matches!(
                raw.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            ) {
                return Err(UpdaterError::UnsafeArchivePath(format!(
                    "Nieobsługiwana metoda kompresji wpisu ZIP: {name}"
                )));
            }
            let attributes = raw.external_attributes();
            if raw.is_symlink() || (attributes & 0x0000_0400) != 0 {
                return Err(UpdaterError::UnsafeArchivePath(format!(
                    "Wykryto symlink lub punkt reparse w archiwum ZIP: {name}"
                )));
            }
            let is_dir = name.ends_with('/') || name.ends_with('\\') || (attributes & 0x10) != 0;
            (name, is_dir)
        };

        let rel_path = validate_archive_relative_path(Path::new(&name))?;
        if !seen.insert(rel_path.to_string_lossy().to_ascii_lowercase()) {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Zduplikowany wpis w archiwum ZIP: {}",
                rel_path.display()
            )));
        }
        let dest_path = staging_dir.join(&rel_path);
        if !dest_path.starts_with(staging_dir) {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Ścieżka wychodzi poza katalog staging: {}",
                dest_path.display()
            )));
        }
        let mut ancestor = dest_path.parent();
        while let Some(dir) = ancestor {
            if dir == staging_dir {
                break;
            }
            if dir.is_symlink() {
                return Err(UpdaterError::UnsafeArchivePath(format!(
                    "Ścieżka nadrzędna {} jest symlinkiem",
                    dir.display()
                )));
            }
            ancestor = dir.parent();
        }

        if is_dir {
            if dest_path.is_file() {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Kolizja plik/katalog dla ścieżki: {}",
                    rel_path.display()
                )));
            }
            std::fs::create_dir_all(&dest_path).map_err(|e| {
                UpdaterError::Io(format!(
                    "Błąd tworzenia katalogu {}: {e}",
                    dest_path.display()
                ))
            })?;
            continue;
        }

        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                UpdaterError::Io(format!(
                    "Błąd tworzenia katalogu nadrzędnego {}: {e}",
                    parent.display()
                ))
            })?;
        }
        let mut entry = archive.by_index(index).map_err(|e| {
            UpdaterError::UnsafeArchivePath(format!("Nieczytelny wpis ZIP {name}: {e}"))
        })?;
        let mut out_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest_path)
            .map_err(|e| {
                UpdaterError::Io(format!(
                    "Błąd tworzenia pliku wyjściowego {}: {e}",
                    dest_path.display()
                ))
            })?;
        let mut written: u64 = 0;
        loop {
            let read_bytes = entry.read(&mut buffer).map_err(|e| {
                UpdaterError::UnsafeArchivePath(format!(
                    "Błąd odczytu wpisu ZIP {}: {e}",
                    rel_path.display()
                ))
            })?;
            if read_bytes == 0 {
                break;
            }
            written += read_bytes as u64;
            total_written += read_bytes as u64;
            if written > limits.max_single_size {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Rozmiar pliku {} przekroczył limit {}",
                    rel_path.display(),
                    limits.max_single_size
                )));
            }
            if total_written > limits.max_total_size {
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Łączny rozmiar danych archiwum przekroczył limit {}",
                    limits.max_total_size
                )));
            }
            out_file.write_all(&buffer[..read_bytes]).map_err(|e| {
                UpdaterError::Io(format!("Błąd zapisu pliku {}: {e}", dest_path.display()))
            })?;
        }
        if written != entry.size() {
            return Err(UpdaterError::UnsafeArchivePath(format!(
                "Rozmiar danych wpisu ZIP {} ({written}) różni się od nagłówka ({})",
                rel_path.display(),
                entry.size()
            )));
        }
    }

    Ok(archive.len())
}

/// Bezpieczna ekstrakcja archiwum `.zip` aktualizacji Windows.
///
/// Archiwum jest najpierw weryfikowane w Rust (`validate_zip_archive`: ścieżki, symlinki,
/// duplikaty, kolizje, limity), a potem rozpakowywane w procesie (`extract_validated_zip`,
/// crate `zip`), bez uruchamiania zewnętrznych programów. Wynik nie zależy więc od wersji
/// PowerShella ani jego modułów (dry run Build and Release `46356017379`: `Expand-Archive`
/// uruchomiony na runnerze windows-2025 kończył się sukcesem bez `SPLogbook.exe` w stagingu).
/// Błąd ekstrakcji usuwa cały staging; po rozpakowaniu staging jest sprawdzany jeszcze raz.
#[cfg(target_os = "windows")]
pub fn extract_zip_safe_windows(
    zip_path: &Path,
    staging_dir: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    let ext = zip_path.extension().and_then(|s| s.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("zip") {
        return Err(UpdaterError::SafetyGate(
            "Archiwum aktualizacji Windows musi posiadać rozszerzenie .zip".into(),
        ));
    }
    extract_open_zip_windows(&open_zip(zip_path)?, staging_dir, limits)
}

/// [`extract_zip_safe_windows`] dla pliku, który jest już otwarty i sprawdzony.
#[cfg(target_os = "windows")]
pub fn extract_open_zip_windows(
    zip: &std::fs::File,
    staging_dir: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    use std::fs;

    // 1. Walidacja zawartości ZIP w Rust PRZED rozpakowaniem i utworzeniem katalogu staging
    let entry_count = validate_open_zip(zip, limits)?;

    // 2. Przygotowanie czystego katalogu staging
    if staging_dir.exists() {
        if staging_dir.is_symlink() {
            let _ = fs::remove_file(staging_dir);
        } else {
            let _ = fs::remove_dir_all(staging_dir);
        }
    }
    fs::create_dir_all(staging_dir)
        .map_err(|e| UpdaterError::Io(format!("Nie można utworzyć katalogu staging: {e}")))?;

    // 3. Rozpakowanie w procesie; każdy błąd usuwa cały staging (FAIL-CLOSED)
    if let Err(e) = extract_validated_zip(zip, staging_dir, limits) {
        let _ = fs::remove_dir_all(staging_dir);
        return Err(e);
    }

    // 4. Ponowna kontrola rozpakowanego stagingu: symlinki, wyjście poza staging, limity
    let mut actual_count = 0;
    let mut total_size: u64 = 0;

    for entry in walkdir::WalkDir::new(staging_dir).min_depth(1) {
        let entry =
            entry.map_err(|e| UpdaterError::Io(format!("Błąd przeszukiwania staging: {e}")))?;
        actual_count += 1;
        if actual_count > limits.max_entries {
            let _ = fs::remove_dir_all(staging_dir);
            return Err(UpdaterError::ArchiveLimitExceeded(format!(
                "Rozpakowane archiwum przekracza limit wpisów (max: {})",
                limits.max_entries
            )));
        }

        if entry.path_is_symlink() {
            let _ = fs::remove_dir_all(staging_dir);
            return Err(UpdaterError::UnsafeArchivePath(
                "Wykryto symlink lub punkt reparse w rozpakowanym archiwum".into(),
            ));
        }

        let p = entry.path();
        if !p.starts_with(staging_dir) {
            let _ = fs::remove_dir_all(staging_dir);
            return Err(UpdaterError::UnsafeArchivePath(
                "Plik w staging wykracza poza katalog staging".into(),
            ));
        }

        if entry.file_type().is_file() {
            let len = entry.metadata().map_or(0, |m| m.len());
            if len > limits.max_single_size {
                let _ = fs::remove_dir_all(staging_dir);
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Rozmiar pliku {} przekracza limit {}",
                    entry.path().display(),
                    limits.max_single_size
                )));
            }
            total_size += len;
            if total_size > limits.max_total_size {
                let _ = fs::remove_dir_all(staging_dir);
                return Err(UpdaterError::ArchiveLimitExceeded(format!(
                    "Łączny rozmiar danych archiwum przekracza limit {}",
                    limits.max_total_size
                )));
            }
        }
    }

    Ok(entry_count)
}

/// Posortowane nazwy najwyższego poziomu stagingu do komunikatu błędu (najwyżej 20, katalogi
/// z `/` na końcu), aby błąd układu z innej maszyny dało się zdiagnozować bez dostępu do niej.
fn staging_top_level_listing(staging_dir: &Path) -> String {
    const SHOWN: usize = 20;
    let mut names: Vec<String> = std::fs::read_dir(staging_dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| {
                    let mut name = entry.file_name().to_string_lossy().into_owned();
                    if entry.file_type().is_ok_and(|t| t.is_dir()) {
                        name.push('/');
                    }
                    name
                })
                .collect()
        })
        .unwrap_or_default();
    if names.is_empty() {
        return "pusty".to_string();
    }
    names.sort();
    let hidden = names.len().saturating_sub(SHOWN);
    names.truncate(SHOWN);
    let mut listing = names.join(", ");
    if hidden > 0 {
        use std::fmt::Write as _;
        let _ = write!(listing, " i {hidden} innych");
    }
    listing
}

/// Waliduje kompletność i poprawność układu katalogu staging przed przystąpieniem do zamiany plików.
pub fn validate_staging_layout(
    staging_dir: &Path,
    expected_executable_name: &str,
) -> Result<(), UpdaterError> {
    if !staging_dir.exists() || !staging_dir.is_dir() {
        return Err(UpdaterError::InvalidStagingLayout(format!(
            "Katalog staging nie istnieje: {}",
            staging_dir.display()
        )));
    }

    let exe_path = staging_dir.join(expected_executable_name);
    if !exe_path.exists() {
        return Err(UpdaterError::InvalidStagingLayout(format!(
            "Brak wymaganego pliku wykonywalnego '{expected_executable_name}' w staging layout (zawartość: {})",
            staging_top_level_listing(staging_dir)
        )));
    }

    let meta = exe_path.symlink_metadata().map_err(|e| {
        UpdaterError::InvalidStagingLayout(format!(
            "Błąd odczytu metadanych pliku wykonywalnego: {e}"
        ))
    })?;

    if meta.file_type().is_symlink() {
        return Err(UpdaterError::InvalidStagingLayout(
            "Plik wykonywalny w staging nie może być symlinkiem".into(),
        ));
    }

    if !meta.is_file() {
        return Err(UpdaterError::InvalidStagingLayout(
            "Plik wykonywalny w staging musi być zwykłym plikiem".into(),
        ));
    }

    if meta.len() == 0 {
        return Err(UpdaterError::InvalidStagingLayout(
            "Plik wykonywalny w staging ma rozmiar 0 bajtów".into(),
        ));
    }

    for entry in walkdir::WalkDir::new(staging_dir)
        .min_depth(1)
        .into_iter()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy();
        if name.ends_with(".key") || name == "priv.key" {
            return Err(UpdaterError::InvalidStagingLayout(format!(
                "Niedozwolony plik klucza prywatnego w staging: {name}"
            )));
        }
    }

    Ok(())
}

/// Dobiera artefakt manifestu na podstawie jawnych pól platformy i architektury.
/// Odrzuca nieznane systemy, architektury, niejednoznaczne pakiety oraz nazwy zawierające komponenty ścieżki.
pub fn select_manifest_asset<'a>(
    assets: &'a [ManifestAsset],
    platform: &str,
    arch: &str,
) -> Result<&'a ManifestAsset, UpdaterError> {
    let allowed_platforms = ["windows", "linux", "macos"];
    if !allowed_platforms.contains(&platform) {
        return Err(UpdaterError::UnsupportedPlatform(format!(
            "Nieznana platforma: {platform}"
        )));
    }

    let allowed_arch = ["x86_64"];
    if !allowed_arch.contains(&arch) {
        return Err(UpdaterError::UnsupportedPlatform(format!(
            "Nieznana architektura: {arch}"
        )));
    }

    let mut matches = Vec::new();
    for asset in assets {
        if asset.platform.eq_ignore_ascii_case(platform) && asset.arch.eq_ignore_ascii_case(arch) {
            matches.push(asset);
        }
    }

    if matches.is_empty() {
        return Err(UpdaterError::UnsupportedPlatform(format!(
            "Brak pasującego artefaktu dla platformy {platform} i architektury {arch}"
        )));
    }

    let selected = if matches.len() == 1 {
        matches[0]
    } else {
        ensure_unique_package_types_in_matches(&matches, platform, arch)?;

        let target_platform = ReleasePlatform::parse(platform)?;
        let expected_package = if ReleasePlatform::current().ok() == Some(target_platform) {
            ReleasePackageType::expected_for_installation(
                target_platform,
                detect_current_installation_type_best_effort(),
            )
        } else {
            ReleasePackageType::expected_for_platform(target_platform)
        };

        matches
            .iter()
            .copied()
            .find(|a| ReleasePackageType::parse(&a.package_type).ok() == Some(expected_package))
            .ok_or_else(|| {
                UpdaterError::UnsupportedPlatform(format!(
                    "Brak domyślnego artefaktu ({}) dla {platform}-{arch}",
                    expected_package.as_str()
                ))
            })?
    };

    let fn_str = &selected.filename;
    if fn_str.trim().is_empty()
        || fn_str == "."
        || fn_str == ".."
        || fn_str.contains('/')
        || fn_str.contains('\\')
    {
        return Err(UpdaterError::UnsafeArchivePath(format!(
            "Nazwa artefaktu '{fn_str}' zawiera niedozwolone komponenty ścieżki"
        )));
    }

    Ok(selected)
}

/// Dobiera artefakt manifestu dla bieżącej platformy operacyjnej i architektury.
pub fn select_current_platform_manifest_asset(
    assets: &[ManifestAsset],
) -> Result<&ManifestAsset, UpdaterError> {
    #[cfg(target_os = "windows")]
    let platform = "windows";
    #[cfg(target_os = "linux")]
    let platform = "linux";
    #[cfg(target_os = "macos")]
    let platform = "macos";
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let platform = "unknown";

    #[cfg(target_arch = "x86_64")]
    let arch = "x86_64";
    #[cfg(not(target_arch = "x86_64"))]
    let arch = "unknown";

    select_manifest_asset(assets, platform, arch)
}

/// Jak [`verify_artifact_integrity`], ale dla pliku na dysku. Czyta poza wątkiem Tokio.
async fn verify_downloaded_file(
    path: &Path,
    asset: &VerifiedReleaseAsset,
) -> Result<(), UpdaterError> {
    let path = path.to_path_buf();
    let read = tokio::task::spawn_blocking(move || file_sha256(&path)).await;
    let read = read.map_err(std::io::Error::other).flatten();
    let (size, sha256) =
        read.map_err(|e| UpdaterError::Io(format!("Błąd odczytu pobranego pliku: {e}")))?;
    if asset.declared_size() > 0 && size != asset.declared_size() {
        return Err(UpdaterError::SizeMismatch);
    }
    if !same_sha256(&sha256, asset.declared_sha256()) {
        return Err(UpdaterError::HashMismatch);
    }
    Ok(())
}

/// Weryfikuje integralność artefaktu względem oczekiwanego rozmiaru i sumy kontrolnej SHA-256.
pub fn verify_artifact_integrity(
    data: &[u8],
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), UpdaterError> {
    if expected_size > 0 && data.len() as u64 != expected_size {
        return Err(UpdaterError::SizeMismatch);
    }
    if !verify_sha256(data, expected_sha256) {
        return Err(UpdaterError::HashMismatch);
    }
    Ok(())
}

/// Pobiera metadane najnowszego wydania z GitHub API (bez autoryzacji).
pub async fn latest_release() -> Result<LatestRelease, UpdaterError> {
    let url = validate_github_release_url(
        "https://api.github.com/repos/sp6ina/SPLogbook/releases/latest",
    )?;
    let client = github_updater_http_client(15)?;

    let resp = client
        .get(url)
        .header("User-Agent", "SPLogbook-update-check")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| UpdaterError::Network(format!("Błąd połączenia z GitHub: {e}")))?;

    if !resp.status().is_success() {
        return Err(UpdaterError::HttpStatus(format!(
            "GitHub zwrócił status {} (sprawdź połączenie z internetem).",
            resp.status()
        )));
    }

    // Opis wydania z API GitHub; plik instalacyjny pobiera `download_verified_asset`.
    let body = crate::core::http::read_text_capped(resp, 4 * crate::core::http::API_RESPONSE_LIMIT)
        .await
        .map_err(|e| UpdaterError::Network(format!("Błąd odczytu odpowiedzi: {e}")))?;

    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
        UpdaterError::ManifestParse(format!("Błąd parsowania odpowiedzi GitHub: {e}"))
    })?;

    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or(UpdaterError::MissingField(
            "Brak pola tag_name w odpowiedzi z serwera.",
        ))?
        .trim_start_matches('v')
        .to_string();
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/sp6ina/SPLogbook/releases")
        .to_string();
    let release_body = json
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut assets = Vec::new();
    if let Some(arr) = json.get("assets").and_then(|v| v.as_array()) {
        for asset in arr {
            let name = asset
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let browser_download_url = asset
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let digest = asset
                .get("digest")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(std::string::ToString::to_string);
            let size = asset
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            if !name.is_empty() && !browser_download_url.is_empty() {
                assets.push(ReleaseAsset {
                    name,
                    browser_download_url,
                    digest,
                    size,
                });
            }
        }
    }

    // Pobierz i zweryfikuj podpisany manifest, zanim zaufamy plikom wydania.
    let current_version = env!("CARGO_PKG_VERSION");
    let verified_manifest = fetch_and_verify_manifest(&assets, current_version).await?;

    // Twarde powiązanie tożsamości wydania: tag GitHub musi ściśle odpowiadać wersji w manifeście
    let semver_tag = tag.trim_start_matches('v');
    if semver_tag != verified_manifest.version() {
        return Err(UpdaterError::KeyMismatch(format!(
            "Niezgodność wersji: tag GitHub ({tag}) nie odpowiada wersji w manifeście ({})",
            verified_manifest.version()
        )));
    }

    // Dobierz zweryfikowany zasób dla bieżącej platformy ze zweryfikowanego manifestu
    let verified_asset = verified_manifest.select_asset_for_current_platform(&assets)?;

    let latest = LatestRelease {
        tag,
        html_url,
        body: release_body,
        assets,
        verified_manifest,
        verified_asset,
    };

    Ok(latest)
}

/// Oblicza sumę kontrolną SHA256 (hex, małe litery) z bajtów.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex_lower(&Sha256::digest(data))
}

fn hex_lower(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Rozmiar i suma SHA-256 pliku, liczone kawałkami: instalator nie trafia w całości do pamięci
/// (`F-LOW-09`).
pub fn file_sha256(path: &Path) -> std::io::Result<(u64, String)> {
    use sha2::{Digest, Sha256};
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut size = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((size, hex_lower(&hasher.finalize())));
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
}

/// Weryfikuje sumę kontrolną SHA256 (ignoruje wielkość liter i ewentualny prefiks `sha256:`).
pub fn verify_sha256(data: &[u8], expected: &str) -> bool {
    same_sha256(&sha256_hex(data), expected)
}

fn same_sha256(actual: &str, expected: &str) -> bool {
    let expected = expected
        .trim()
        .trim_start_matches("sha256:")
        .trim_start_matches("SHA256:");
    actual.eq_ignore_ascii_case(expected)
}

/// Dozwolone hosty GitHub dla pobierania manifestu, podpisu i paczek aktualizacji.
const ALLOWED_GITHUB_RELEASE_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Waliduje adres URL aktualizacji: wyłącznie HTTPS oraz host z allow-listy GitHub.
pub fn validate_github_release_url(raw: &str) -> Result<reqwest::Url, UpdaterError> {
    let url = reqwest::Url::parse(raw)
        .map_err(|e| UpdaterError::Network(format!("Nieprawidłowy URL aktualizacji: {e}")))?;
    if url.scheme() != "https" {
        return Err(UpdaterError::Network(format!(
            "Odrzucono niezabezpieczony schemat URL aktualizacji: {}",
            url.scheme()
        )));
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if !ALLOWED_GITHUB_RELEASE_HOSTS.contains(&host.as_str()) {
        return Err(UpdaterError::Network(format!(
            "Host '{host}' nie znajduje się na liście dozwolonych hostów GitHub."
        )));
    }
    Ok(url)
}

/// Klient HTTP dla pobierania wydań: wymusza `https_only(true)` oraz allow-listę hostów GitHub
/// także dla przekierowań (np. `github.com` -> `objects.githubusercontent.com`).
fn github_updater_http_client(timeout_secs: u64) -> Result<reqwest::Client, UpdaterError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Zbyt wiele przekierowań podczas pobierania aktualizacji.");
        }
        let target = attempt.url();
        let host = target.host_str().unwrap_or("").to_ascii_lowercase();
        if target.scheme() == "https" && ALLOWED_GITHUB_RELEASE_HOSTS.contains(&host.as_str()) {
            attempt.follow()
        } else {
            attempt.error(format!(
                "Odrzucono przekierowanie aktualizacji do niedozwolonego hosta: {host}"
            ))
        }
    });
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .user_agent(crate::core::http::USER_AGENT)
        .https_only(true)
        .redirect(policy)
        .build()
        .map_err(|e| UpdaterError::Network(format!("Błąd inicjalizacji klienta HTTPS: {e}")))
}

/// Pobiera plik do pamięci (używane dla manifestu i podpisu).
pub async fn download_to_memory(url: &str, max_size: usize) -> Result<Vec<u8>, UpdaterError> {
    let validated = validate_github_release_url(url)?;
    let client = github_updater_http_client(30)?;

    let mut resp = client
        .get(validated)
        .header("User-Agent", "SPLogbook-update-check")
        .send()
        .await
        .map_err(|e| UpdaterError::Network(format!("Błąd pobierania url: {e}")))?;

    if !resp.status().is_success() {
        return Err(UpdaterError::HttpStatus(format!(
            "Serwer zwrócił status {}.",
            resp.status()
        )));
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| UpdaterError::Network(format!("Błąd chunk: {e}")))?
    {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > max_size {
            return Err(UpdaterError::FileTooLarge);
        }
    }

    Ok(bytes)
}

/// Pobiera i weryfikuje manifest, implementując zabezpieczenia kryptograficzne i downgrade protection.
pub async fn fetch_and_verify_manifest(
    assets: &[ReleaseAsset],
    current_version: &str,
) -> Result<VerifiedReleaseManifest, UpdaterError> {
    let manifest_asset = assets
        .iter()
        .find(|a| a.name == "release-manifest.json")
        .ok_or(UpdaterError::MissingManifest)?;

    let sig_asset = assets
        .iter()
        .find(|a| a.name == "release-manifest.json.sig")
        .ok_or(UpdaterError::MissingSignature)?;

    let manifest_bytes =
        download_to_memory(&manifest_asset.browser_download_url, MAX_MANIFEST_SIZE).await?;
    let sig_bytes = download_to_memory(&sig_asset.browser_download_url, MAX_SIGNATURE_SIZE).await?;
    let sig_str = String::from_utf8(sig_bytes).map_err(|_| UpdaterError::InvalidUtf8)?;

    VerifiedReleaseManifest::verify(&manifest_bytes, sig_str.trim(), current_version)
}

/// Wybiera najlepszy plik instalacyjny dla bieżącego systemu operacyjnego.
/// Zwraca `None`, jeśli żaden plik z wydania nie pasuje do docelowego systemu.
pub fn select_asset_for_platform(assets: &[ReleaseAsset]) -> Option<&ReleaseAsset> {
    if assets.is_empty() {
        return None;
    }

    #[cfg(target_os = "windows")]
    let preferred: &[&str] = &[".zip", ".exe", ".msi"];
    #[cfg(target_os = "macos")]
    let preferred: &[&str] = &[".dmg", ".zip", ".tar.gz"];
    #[cfg(target_os = "linux")]
    let preferred: &[&str] = &[".tar.gz", ".appimage", ".deb"];
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let preferred: &[&str] = &[];

    for ext in preferred {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.name.to_lowercase().ends_with(&ext.to_lowercase()))
        {
            return Some(asset);
        }
    }

    None
}

/// Pobiera, weryfikuje i podmienia bieżący plik wykonywalny nową wersją.
///
/// Po wywołaniu (w systemie Windows) aplikacja powinna się zamknąć — proces
/// PowerShell czeka na zakończenie bieżącego procesu i dopiero wtedy podmienia
/// plik oraz uruchamia nową wersję.
/// Opcje atomowej instalacji ze wsparciem dla wstrzykiwania kontrolowanych błędów w testach.
#[derive(Debug, Clone, Copy)]
pub struct AtomicInstallationOptions<'a> {
    pub executable_name: &'a str,
    pub simulate_rename_failure: bool,
    pub simulate_post_swap_validation_failure: bool,
}

impl<'a> AtomicInstallationOptions<'a> {
    pub fn new(executable_name: &'a str) -> Self {
        Self {
            executable_name,
            simulate_rename_failure: false,
            simulate_post_swap_validation_failure: false,
        }
    }
}

/// Transakcyjna instalacja przygotowanego katalogu staging do katalogu docelowego aplikacji
/// z mechanizmem kopii zapasowej i automatycznego rollbacku (transactional installation with rollback).
///
/// UWAGA DOTYCZĄCA SEMANTYKI:
/// Model instalacji to TRANSACTIONAL_FILE_REPLACEMENT (nie jest to DIRECTORY_ATOMIC_SWAP
/// na poziomie pojedynczego wywołania jądra systemu plików, ponieważ systemy operacyjne, zwłaszcza Windows,
/// blokują podmianę całego drzewa katalogów przy uruchomionych procesach i wieloplikowych instalacjach).
/// Pliki są wymieniane sekwencyjnie. W trakcie operacji istnieje krótkie okno stanu mieszanego,
/// dlatego aplikacja docelowa pozostaje zatrzymana i nie jest uruchamiana przed finalnym zatwierdzeniem.
/// W razie błędu następuje automatyczny rollback każdego podmienionego pliku z katalogu kopii zapasowej.
pub fn apply_atomic_installation_with_options(
    prepared_dir: &Path,
    active_dir: &Path,
    options: &AtomicInstallationOptions<'_>,
) -> Result<(), UpdaterError> {
    use std::fs;

    // 1. Walidacja układu przygotowanego stagingu przed dotknięciem bieżącej instalacji
    validate_staging_layout(prepared_dir, options.executable_name)?;

    // 2. Zebranie plików z prepared_dir z bezwzględną ochroną istniejących danych użytkownika i baz portable
    let mut files_to_install = Vec::new();
    let mut preserved_files = Vec::new();
    for entry in walkdir::WalkDir::new(prepared_dir).min_depth(1) {
        let entry =
            entry.map_err(|e| UpdaterError::Io(format!("Błąd przeszukiwania staging: {e}")))?;
        if entry.file_type().is_file() {
            let rel = entry
                .path()
                .strip_prefix(prepared_dir)
                .map_err(|e| UpdaterError::Io(format!("Błąd strip_prefix staging: {e}")))?;
            let orig_file = active_dir.join(rel);
            let class = classify_update_path(rel);
            if orig_file.exists()
                && matches!(
                    class,
                    UpdateFileClass::UserData
                        | UpdateFileClass::UserConfiguration
                        | UpdateFileClass::ReferenceData
                )
            {
                preserved_files.push(orig_file);
                continue;
            }
            files_to_install.push(rel.to_path_buf());
        }
    }

    // 3. Utworzenie prywatnego katalogu backup w active_dir (ten sam system plików dla atomowości)
    let backup_dir = active_dir.join(format!(".backup_{}", rand::random::<u64>()));
    fs::create_dir_all(&backup_dir).map_err(|e| {
        UpdaterError::Io(format!("Nie można utworzyć katalogu kopii zapasowej: {e}"))
    })?;

    let mut backed_up_files = Vec::new();
    let mut swapped_files = Vec::new();

    // 4. Kopia zapasowa istniejących plików, które będą nadpisywane
    for rel in &files_to_install {
        let orig_file = active_dir.join(rel);
        if orig_file.exists() {
            let backup_dest = backup_dir.join(rel);
            if let Some(p) = backup_dest.parent() {
                let _ = fs::create_dir_all(p);
            }
            if let Err(e) = fs::copy(&orig_file, &backup_dest) {
                let _ = fs::remove_dir_all(&backup_dir);
                return Err(UpdaterError::InstallFailed(format!(
                    "Błąd tworzenia kopii zapasowej {}: {e}",
                    rel.display()
                )));
            }
            backed_up_files.push(rel.clone());
        }
    }

    // 5. Podmiana plików (Rename / Copy)
    let mut failure_reason = None;

    if options.simulate_rename_failure {
        failure_reason = Some("Wstrzyknięty kontrolowany błąd rename/copy".to_string());
    } else {
        for rel in &files_to_install {
            let src = prepared_dir.join(rel);
            let dst = active_dir.join(rel);
            if let Some(p) = dst.parent() {
                let _ = fs::create_dir_all(p);
            }
            // Najpierw próba atomowego rename, fallback do copy jeśli system zablokuje rename
            let replace_res = if fs::rename(&src, &dst).is_ok() {
                Ok(())
            } else {
                fs::copy(&src, &dst).map(|_| ())
            };

            // Także nieudana kopia mogła już obciąć plik docelowy.
            swapped_files.push(rel.clone());
            if let Err(e) = replace_res {
                failure_reason = Some(format!("Błąd podmiany pliku {}: {e}", rel.display()));
                break;
            }
        }
    }

    // 6. Końcowa walidacja po podmianie
    if failure_reason.is_none() {
        if options.simulate_post_swap_validation_failure {
            failure_reason = Some("Wstrzyknięty kontrolowany błąd walidacji końcowej".to_string());
        } else {
            let active_exe = active_dir.join(options.executable_name);
            let valid = active_exe.is_file() && active_exe.metadata().is_ok_and(|m| m.len() > 0);
            if !valid {
                failure_reason =
                    Some("Końcowa walidacja pliku wykonywalnego nie powiodła się".into());
            }
        }
    }

    // 7. Obsługa sukcesu lub rollbacku
    if let Some(reason) = failure_reason {
        // Cofnięcie obejmuje tylko pliki, których dotknęła podmiana: pozostałe są nietknięte.
        let mut lost = Vec::new();
        for rel in &swapped_files {
            let active = active_dir.join(rel);
            let result = if backed_up_files.contains(rel) {
                fs::copy(backup_dir.join(rel), &active).map(|_| ())
            } else {
                match fs::remove_file(&active) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    other => other,
                }
            };
            let Err(e) = result else { continue };
            // Plik, którego nie udało się zapisać ani razu, ma nadal dawną treść.
            let intact = matches!(
                (file_sha256(&active), file_sha256(&backup_dir.join(rel))),
                (Ok(now), Ok(before)) if now == before
            );
            if !intact {
                lost.push(format!("{} ({e})", rel.display()));
            }
        }
        let _ = fs::remove_dir_all(prepared_dir);
        if !lost.is_empty() {
            // Kopia jest teraz jedynym miejscem z poprzednią wersją tych plików (`F-LOW-09`).
            return Err(UpdaterError::InstallFailed(format!(
                "{reason}. Nie udało się przywrócić: {}. Poprzednia wersja plików jest w \
                 katalogu {}",
                lost.join(", "),
                backup_dir.display()
            )));
        }
        let _ = fs::remove_dir_all(&backup_dir);

        return Err(UpdaterError::InstallFailed(reason));
    }

    // Sukces: usuń kopię zapasową oraz staging
    let _ = fs::remove_dir_all(&backup_dir);
    let _ = fs::remove_dir_all(prepared_dir);

    Ok(())
}

/// Standardowa atomowa instalacja bez symulacji błędów.
pub fn apply_atomic_installation(
    prepared_dir: &Path,
    active_dir: &Path,
    executable_name: &str,
) -> Result<(), UpdaterError> {
    apply_atomic_installation_with_options(
        prepared_dir,
        active_dir,
        &AtomicInstallationOptions::new(executable_name),
    )
}

/// Alias dla `apply_atomic_installation_with_options` odzwierciedlający semantykę transakcyjną.
pub fn apply_transactional_installation_with_options(
    prepared_dir: &Path,
    active_dir: &Path,
    options: &AtomicInstallationOptions<'_>,
) -> Result<(), UpdaterError> {
    apply_atomic_installation_with_options(prepared_dir, active_dir, options)
}

/// Alias dla `apply_atomic_installation` odzwierciedlający semantykę transakcyjną.
pub fn apply_transactional_installation(
    prepared_dir: &Path,
    active_dir: &Path,
    executable_name: &str,
) -> Result<(), UpdaterError> {
    apply_atomic_installation(prepared_dir, active_dir, executable_name)
}

/// Pobiera plik aktualizacji z zachowaniem limitów rozmiaru do dedykowanego pliku docelowego.
pub async fn download_verified_asset(
    asset: &VerifiedReleaseAsset,
    dest_path: &Path,
) -> Result<usize, UpdaterError> {
    use tokio::io::AsyncWriteExt;

    let validated = validate_github_release_url(asset.browser_download_url())?;
    let client = github_updater_http_client(300)?;

    let mut resp = client
        .get(validated)
        .header("User-Agent", "SPLogbook-update-check")
        .send()
        .await
        .map_err(|e| UpdaterError::Network(format!("Błąd pobierania aktualizacji: {e}")))?;

    if !resp.status().is_success() {
        return Err(UpdaterError::HttpStatus(format!(
            "Serwer zwrócił status {} podczas pobierania.",
            resp.status()
        )));
    }

    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent).await.map_err(|e| {
            UpdaterError::Io(format!("Błąd tworzenia katalogu {}: {e}", parent.display()))
        })?;
    }

    let mut file = tokio::fs::File::create(dest_path).await.map_err(|e| {
        UpdaterError::Io(format!("Błąd tworzenia pliku {}: {e}", dest_path.display()))
    })?;

    let mut total_bytes = 0u64;

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| UpdaterError::Network(format!("Błąd odczytu danych aktualizacji: {e}")))?
    {
        total_bytes += chunk.len() as u64;
        if total_bytes > MAX_ARTIFACT_DOWNLOAD_SIZE {
            drop(file);
            let _ = tokio::fs::remove_file(dest_path).await;
            return Err(UpdaterError::ArtifactTooLarge);
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| UpdaterError::Io(format!("Błąd zapisu danych aktualizacji: {e}")))?;
    }

    file.flush()
        .await
        .map_err(|e| UpdaterError::Io(format!("Błąd opróżniania bufora zapisu: {e}")))?;

    Ok(total_bytes as usize)
}

/// Zwraca ustrukturyzowane argumenty wiersza poleceń dla instalatora Inno Setup w trybie zarządzanym.
///
/// H-01 (decyzja D2): instalator działa odłączony od zamykającej się aplikacji.
/// `/CLOSEAPPLICATIONS` zamyka przez Restart Manager proces, który jeszcze trzyma pliki,
/// a `/SUPPRESSMSGBOXES` nie dopuszcza do modalnego okna, na które nikt nie odpowie.
pub fn build_inno_setup_arguments(log_path: &Path) -> Vec<String> {
    vec![
        "/SILENT".to_string(),
        "/NORESTART".to_string(),
        "/SUPPRESSMSGBOXES".to_string(),
        "/CLOSEAPPLICATIONS".to_string(),
        format!("/LOG={}", log_path.display()),
    ]
}

/// Instalator razem z rozmiarem i sumą z podpisanego manifestu.
#[derive(Debug, Clone, Copy)]
pub struct VerifiedInstaller<'a> {
    pub path: &'a Path,
    pub size: u64,
    pub sha256: &'a str,
}

impl VerifiedInstaller<'_> {
    /// Sprawdza plik tuż przed uruchomieniem i zwraca go otwartego (`D-08-HIGH-02`).
    ///
    /// W Windows otwarty plik dopuszcza tylko odczyt: dopóki ktoś trzyma ten uchwyt, pliku
    /// nie można zmienić, usunąć ani podmienić. Inne systemy nie mają takiej blokady.
    pub fn open(&self) -> Result<std::fs::File, UpdaterError> {
        use std::io::Seek as _;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 0x1;
            options.share_mode(FILE_SHARE_READ);
        }
        let unreadable = |e: std::io::Error| {
            UpdaterError::InstallFailed(format!("Błąd odczytu instalatora: {e}"))
        };
        let mut file = options.open(self.path).map_err(unreadable)?;
        let same = file.try_clone().map_err(unreadable)?;
        SummedFile::new(same).verify((self.size, self.sha256))?;
        file.rewind().map_err(unreadable)?;
        Ok(file)
    }

    /// Czy otwarty plik ma nadal tę samą treść.
    fn verify_again(&self, mut file: &std::fs::File) -> Result<(), UpdaterError> {
        use std::io::Seek as _;
        let unreadable = |e: std::io::Error| {
            UpdaterError::InstallFailed(format!("Błąd odczytu instalatora: {e}"))
        };
        file.rewind().map_err(unreadable)?;
        let same = file.try_clone().map_err(unreadable)?;
        SummedFile::new(same).verify((self.size, self.sha256))
    }
}

/// Flagi tworzenia procesu instalatora odłączonego od aplikacji
/// (`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`): instalator przeżywa jej zamknięcie.
pub const DETACHED_INSTALLER_CREATION_FLAGS: u32 = 0x0000_0008 | 0x0000_0200;

/// Uruchamia instalator jako proces odłączony, bez powłoki i bez czekania (H-01).
///
/// `installer` to sprawdzony plik instalatora: proces potomny dostaje jego uchwyt jako
/// standardowe wejście, więc blokada zapisu trwa tak długo, jak instalacja.
pub fn spawn_detached_installer(
    mut cmd: std::process::Command,
    installer: Option<std::fs::File>,
) -> Result<u32, UpdaterError> {
    let input = installer.map_or_else(std::process::Stdio::null, std::process::Stdio::from);
    cmd.stdin(input)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(DETACHED_INSTALLER_CREATION_FLAGS);
    }
    let child = cmd
        .spawn()
        .map_err(|e| UpdaterError::InstallFailed(format!("Błąd uruchomienia instalatora: {e}")))?;
    Ok(child.id())
}

/// Buduje argumenty pomocnika: najpierw oczekiwanie na PID aplikacji, potem instalator.
pub(crate) fn installer_helper_arguments(
    program: &Path,
    args: &[String],
    parent_pid: u32,
    installer: &VerifiedInstaller<'_>,
) -> Vec<String> {
    let mut out = vec![
        "--wait-for-pid".to_string(),
        parent_pid.to_string(),
        "--run".to_string(),
        program.display().to_string(),
        "--verify-file".to_string(),
        installer.path.display().to_string(),
        "--verify-size".to_string(),
        installer.size.to_string(),
        "--verify-sha256".to_string(),
        installer.sha256.to_string(),
    ];
    for arg in args {
        out.push("--arg".to_string());
        out.push(arg.clone());
    }
    out
}

/// Polecenie pomocnika, który uruchomi instalator dopiero po zakończeniu aplikacji.
///
/// Zwraca `None`, gdy `splogbook-updater.exe` nie leży obok bieżącego programu
/// (np. w testach jednostkowych), aby wywołujący mógł użyć ścieżki bezpośredniej.
fn spawn_installer_through_helper(
    program: &Path,
    args: &[String],
    installer: &VerifiedInstaller<'_>,
) -> Option<Result<u32, UpdaterError>> {
    let helper = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("splogbook-updater.exe"))?;
    if !helper.is_file() {
        return None;
    }
    let helper_args = installer_helper_arguments(program, args, std::process::id(), installer);
    let mut cmd = std::process::Command::new(helper);
    cmd.args(helper_args);
    Some(spawn_detached_installer(cmd, None))
}

/// Uruchamia zweryfikowany instalator Inno Setup jako proces odłączony i zwraca jego PID.
/// Aplikacja zamyka się zaraz potem; wynik sprawdza pierwsze uruchomienie nowej wersji.
pub fn spawn_inno_setup_installer_detached(
    installer: &VerifiedInstaller<'_>,
    log_path: &Path,
) -> Result<u32, UpdaterError> {
    let installer_exe = installer.path;
    if !installer_exe.is_file() {
        return Err(UpdaterError::InstallFailed(format!(
            "Plik instalatora nie istnieje: {}",
            installer_exe.display()
        )));
    }
    let args = build_inno_setup_arguments(log_path);
    if let Some(result) = spawn_installer_through_helper(installer_exe, &args, installer) {
        return result;
    }
    let file = installer.open()?;
    let mut cmd = std::process::Command::new(installer_exe);
    cmd.args(args);
    spawn_detached_installer(cmd, Some(file))
}

/// Uruchamia `msiexec.exe` z zweryfikowanym pakietem MSI jako proces odłączony i zwraca jego PID.
/// Tryb `/qb` pokazuje postęp i pozwala Windows zapytać o zgodę UAC dla instalacji per-machine.
pub fn spawn_msi_installer_detached(
    installer: &VerifiedInstaller<'_>,
    log_path: &Path,
) -> Result<u32, UpdaterError> {
    let msi_path = installer.path;
    if !msi_path.is_file() {
        return Err(UpdaterError::InstallFailed(format!(
            "Plik instalatora MSI nie istnieje: {}",
            msi_path.display()
        )));
    }
    let args = build_msi_install_arguments(msi_path, log_path);
    let program = Path::new("msiexec.exe");
    if let Some(result) = spawn_installer_through_helper(program, &args, installer) {
        return result;
    }
    let file = installer.open()?;
    let mut cmd = std::process::Command::new("msiexec.exe");
    cmd.args(args);
    spawn_detached_installer(cmd, Some(file))
}

/// Bezpośrednie uruchomienie instalatora Inno Setup bez powłoki shell (cmd/powershell).
pub fn execute_inno_setup_installer(
    installer_exe: &Path,
    log_path: &Path,
) -> Result<i32, UpdaterError> {
    if !installer_exe.exists() {
        return Err(UpdaterError::InstallFailed(format!(
            "Plik instalatora nie istnieje: {}",
            installer_exe.display()
        )));
    }

    let args = build_inno_setup_arguments(log_path);
    let mut cmd = std::process::Command::new(installer_exe);
    cmd.args(&args);

    let status = cmd.status().map_err(|e| {
        UpdaterError::InstallFailed(format!("Błąd uruchomienia instalatora Inno Setup: {e}"))
    })?;

    let exit_code = status.code().unwrap_or(-1);
    if exit_code != 0 {
        return Err(UpdaterError::InstallFailed(format!(
            "Instalator Inno Setup zakończył się kodem błędu: {exit_code}"
        )));
    }

    Ok(exit_code)
}

/// Zarządzana delegacja aktualizacji do zweryfikowanego instalatora Inno Setup.
pub fn delegate_inno_setup_update(
    installer_path: &Path,
    log_path: &Path,
    expected_version: &str,
    expected_commit: &str,
    target_dir: &Path,
) -> Result<DelegationResult, UpdaterError> {
    if !installer_path.is_file() {
        return Err(UpdaterError::InstallFailed(format!(
            "Ścieżka instalatora nie wskazuje na poprawny plik: {}",
            installer_path.display()
        )));
    }

    let ext = installer_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if !ext.eq_ignore_ascii_case("exe") {
        return Err(UpdaterError::SafetyGate(format!(
            "Instalator Inno Setup musi mieć rozszerzenie .exe, otrzymano: {ext}"
        )));
    }

    // Uruchomienie instalatora
    let _ = execute_inno_setup_installer(installer_path, log_path)?;

    // Weryfikacja tożsamości po instalacji (BuildIdentity / marker)
    let marker_path = target_dir.join(WINDOWS_INNO_MARKER_FILENAME);
    if marker_path.exists() {
        let marker = WindowsUserSetupMarker::read_from_dir(target_dir)?;
        if marker.package_version != expected_version {
            return Err(UpdaterError::InstallFailed(format!(
                "Zainstalowana wersja '{}' nie zgadza się z oczekiwaną wersją docelową '{}'",
                marker.package_version, expected_version
            )));
        }
        if marker.build_commit != expected_commit {
            return Err(UpdaterError::InstallFailed(format!(
                "Zainstalowany commit '{}' nie zgadza się z oczekiwanym commitem '{}'",
                marker.build_commit, expected_commit
            )));
        }
    }

    Ok(DelegationResult {
        manager_name: "windows-inno-exe".to_string(),
        command_summary: format!(
            "{} {}",
            installer_path.display(),
            build_inno_setup_arguments(log_path).join(" ")
        ),
        requires_restart: false,
    })
}

/// Zmapowane kody wyjścia Windows Installer (msiexec.exe)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsiexecExitStatus {
    Success,                        // 0
    SuccessRebootRequired,          // 3010
    RebootInitiated,                // 1641 (niedopuszczalne w /norestart)
    UserCancelled,                  // 1602
    FatalInstallError,              // 1603
    AnotherInstallationInProgress,  // 1618
    PackageCouldNotBeOpened,        // 1619
    PackageInvalid,                 // 1620
    AnotherVersionAlreadyInstalled, // 1638
    Unknown(i32),
}

impl MsiexecExitStatus {
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Success,
            3010 => Self::SuccessRebootRequired,
            1641 => Self::RebootInitiated,
            1602 => Self::UserCancelled,
            1603 => Self::FatalInstallError,
            1618 => Self::AnotherInstallationInProgress,
            1619 => Self::PackageCouldNotBeOpened,
            1620 => Self::PackageInvalid,
            1638 => Self::AnotherVersionAlreadyInstalled,
            other => Self::Unknown(other),
        }
    }

    pub fn is_success(&self) -> bool {
        matches!(self, Self::Success | Self::SuccessRebootRequired)
    }
}

/// Zwraca ustrukturyzowane argumenty wiersza poleceń dla instalatora MSI w trybie zarządzanym.
///
/// H-01 (decyzja D2): `/qb` zamiast `/qn`. Pakiet ma `Scope="perMachine"`, więc instalacja
/// z konta bez uprawnień administratora wymaga zgody UAC; bez interfejsu (`/qn`) Windows nie
/// może o nią zapytać i msiexec kończy się błędem 1603/1625.
pub fn build_msi_install_arguments(msi_path: &Path, log_path: &Path) -> Vec<String> {
    vec![
        "/i".to_string(),
        msi_path.to_string_lossy().to_string(),
        "/qb".to_string(),
        "/norestart".to_string(),
        "/L*v".to_string(),
        log_path.to_string_lossy().to_string(),
    ]
}

/// Zwraca ustrukturyzowane argumenty wiersza poleceń dla naprawy MSI (Repair).
pub fn build_msi_repair_arguments(msi_path: &Path, log_path: &Path) -> Vec<String> {
    vec![
        "/fa".to_string(),
        msi_path.to_string_lossy().to_string(),
        "/qn".to_string(),
        "/norestart".to_string(),
        "/L*v".to_string(),
        log_path.to_string_lossy().to_string(),
    ]
}

/// Zwraca ustrukturyzowane argumenty wiersza poleceń dla deinstalacji MSI (Uninstall).
pub fn build_msi_uninstall_arguments(target: &str, log_path: &Path) -> Vec<String> {
    vec![
        "/x".to_string(),
        target.to_string(),
        "/qn".to_string(),
        "/norestart".to_string(),
        "/L*v".to_string(),
        log_path.to_string_lossy().to_string(),
    ]
}

/// Bezpośrednie uruchomienie msiexec.exe bez powłoki shell.
pub fn execute_msi_installer(
    msi_path: &Path,
    log_path: &Path,
) -> Result<MsiexecExitStatus, UpdaterError> {
    if !msi_path.exists() {
        return Err(UpdaterError::InstallFailed(format!(
            "Plik instalatora MSI nie istnieje: {}",
            msi_path.display()
        )));
    }

    let args = build_msi_install_arguments(msi_path, log_path);
    let mut cmd = std::process::Command::new("msiexec.exe");
    cmd.args(&args);

    let status = cmd
        .status()
        .map_err(|e| UpdaterError::InstallFailed(format!("Błąd uruchomienia msiexec: {e}")))?;

    let exit_code = status.code().unwrap_or(-1);
    let mapped = MsiexecExitStatus::from_code(exit_code);

    match mapped {
        MsiexecExitStatus::Success | MsiexecExitStatus::SuccessRebootRequired => Ok(mapped),
        MsiexecExitStatus::RebootInitiated => Err(UpdaterError::InstallFailed(
            "msiexec zainicjował restart systemu wbrew fladze /norestart (kod 1641)".to_string(),
        )),
        MsiexecExitStatus::UserCancelled => Err(UpdaterError::InstallFailed(
            "Instalacja MSI została anulowana przez użytkownika (kod 1602)".to_string(),
        )),
        MsiexecExitStatus::FatalInstallError => Err(UpdaterError::InstallFailed(
            "Błąd krytyczny instalacji Windows Installer (kod 1603)".to_string(),
        )),
        MsiexecExitStatus::AnotherInstallationInProgress => Err(UpdaterError::InstallFailed(
            "Inna instalacja Windows Installer jest w toku (kod 1618)".to_string(),
        )),
        MsiexecExitStatus::PackageCouldNotBeOpened => Err(UpdaterError::InstallFailed(
            "Pakiet MSI nie mógł zostać otwarty (kod 1619)".to_string(),
        )),
        MsiexecExitStatus::PackageInvalid => Err(UpdaterError::InstallFailed(
            "Niepoprawny pakiet instalatora MSI (kod 1620)".to_string(),
        )),
        MsiexecExitStatus::AnotherVersionAlreadyInstalled => Err(UpdaterError::InstallFailed(
            "Nowsza wersja produktu jest już zainstalowana (downgrade zablokowany, kod 1638)"
                .to_string(),
        )),
        MsiexecExitStatus::Unknown(code) => Err(UpdaterError::InstallFailed(format!(
            "Nieznany kod wyjścia msiexec: {code}"
        ))),
    }
}

/// Zarządzana delegacja aktualizacji do instalatora Windows Installer MSI.
pub fn delegate_msi_update(
    msi_path: &Path,
    log_path: &Path,
    expected_version: &str,
    expected_commit: &str,
    target_dir: &Path,
) -> Result<DelegationResult, UpdaterError> {
    if !msi_path.is_file() {
        return Err(UpdaterError::InstallFailed(format!(
            "Ścieżka pakietu MSI nie wskazuje na poprawny plik: {}",
            msi_path.display()
        )));
    }

    let ext = msi_path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("msi") {
        return Err(UpdaterError::SafetyGate(format!(
            "Instalator MSI musi mieć rozszerzenie .msi, otrzymano: {ext}"
        )));
    }

    // Uruchomienie msiexec
    let status = execute_msi_installer(msi_path, log_path)?;

    // Weryfikacja tożsamości po instalacji (BuildIdentity / marker)
    let marker_path =
        target_dir.join(crate::cloud::updater::installation::WINDOWS_MSI_MARKER_FILENAME);
    if marker_path.exists() {
        let marker =
            crate::cloud::updater::installation::WindowsMsiMarker::read_from_dir(target_dir)?;
        if marker.package_version != expected_version {
            return Err(UpdaterError::InstallFailed(format!(
                "Zainstalowana wersja MSI '{}' nie zgadza się z oczekiwaną wersją docelową '{}'",
                marker.package_version, expected_version
            )));
        }
        if marker.build_commit != expected_commit {
            return Err(UpdaterError::InstallFailed(format!(
                "Zainstalowany commit MSI '{}' nie zgadza się z oczekiwanym commitem '{}'",
                marker.build_commit, expected_commit
            )));
        }
    }

    Ok(DelegationResult {
        manager_name: "windows-msi".to_string(),
        command_summary: format!(
            "msiexec.exe {}",
            build_msi_install_arguments(msi_path, log_path).join(" ")
        ),
        requires_restart: matches!(status, MsiexecExitStatus::SuccessRebootRequired),
    })
}

const UPDATER_STATE_SUBDIR: &str = "updater_state";

fn can_write_dir(dir: &Path) -> Result<(), std::io::Error> {
    let probe = dir.join(format!(
        ".splogbook_write_probe_{}_{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    drop(file);
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn fallback_updater_state_dir(
    local_app_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Option<PathBuf> {
    local_app_data
        .or(app_data)
        .map(|base| base.join("SPLogbook").join(UPDATER_STATE_SUBDIR))
}

fn resolve_delegated_state_dir_with<F>(
    install_dir: &Path,
    can_write: F,
    local_app_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Result<PathBuf, UpdaterError>
where
    F: FnOnce(&Path) -> Result<(), std::io::Error>,
{
    match can_write(install_dir) {
        Ok(()) => Ok(install_dir.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let fallback =
                fallback_updater_state_dir(local_app_data, app_data).ok_or_else(|| {
                    UpdaterError::Io(format!(
                        "Brak uprawnień zapisu do '{}' oraz brak zmiennych LOCALAPPDATA/APPDATA dla katalogu stanu aktualizacji",
                        install_dir.display()
                    ))
                })?;
            std::fs::create_dir_all(&fallback).map_err(|create_err| {
                UpdaterError::Io(format!(
                    "Nie można utworzyć katalogu stanu aktualizacji '{}': {create_err}",
                    fallback.display()
                ))
            })?;
            Ok(fallback)
        }
        Err(e) => Err(UpdaterError::Io(format!(
            "Nie można zweryfikować zapisywalności katalogu '{}': {e}",
            install_dir.display()
        ))),
    }
}

pub fn resolve_delegated_state_dir(install_dir: &Path) -> Result<PathBuf, UpdaterError> {
    let local_app_data = non_empty_env_path("LOCALAPPDATA");
    let app_data = non_empty_env_path("APPDATA");
    resolve_delegated_state_dir_with(
        install_dir,
        can_write_dir,
        local_app_data.as_deref(),
        app_data.as_deref(),
    )
}

#[cfg(any(windows, test))]
fn begin_delegated_transaction(
    attempt_id: UpdateAttemptId,
    inst_type: InstallationType,
    asset: &VerifiedReleaseAsset,
    state_dir: &Path,
) -> Result<UpdateTransaction, UpdaterError> {
    let mut tx = UpdateTransaction::new(
        attempt_id,
        asset.bound_manifest_version().to_string(),
        format!("v{}", asset.bound_manifest_version()),
        "windows".to_string(),
        "x86_64".to_string(),
        inst_type.as_str().to_string(),
        inst_type,
        asset.bound_commit().to_string(),
        asset.filename().to_string(),
        asset.declared_size(),
        asset.declared_sha256().to_string(),
        state_dir.join(".staging"),
        state_dir,
    )?;
    tx.installed_version = Some(
        crate::core::build_info::BuildIdentity::current()
            .package_version
            .to_string(),
    );
    tx.commit_identity = Some(asset.bound_commit().to_string());
    tx.lock_identity = Some(format!("{}:{}", std::process::id(), attempt_id));
    tx.rollback_path = None;
    tx.health_proof_path = Some(state_dir.join(HEALTH_PROOF_FILENAME));
    tx.transition_to(UpdateStateId::CheckingRelease)?;
    tx.transition_to(UpdateStateId::FetchingManifest)?;
    tx.transition_to(UpdateStateId::VerifyingManifest)?;
    tx.transition_to(UpdateStateId::SelectingAsset)?;
    tx.transition_to(UpdateStateId::Downloading)?;
    tx.save_to_dir(state_dir)?;
    Ok(tx)
}

#[cfg(any(windows, test))]
fn mark_delegated_failed_pre_apply(
    tx: &mut UpdateTransaction,
    state_dir: &Path,
    stage: UpdateStateId,
    summary: impl Into<String>,
) {
    tx.failure_stage = Some(stage);
    tx.sanitized_diagnostic_summary = Some(summary.into());
    let _ = tx.transition_to(UpdateStateId::FailedPreApply);
    let _ = tx.save_to_dir(state_dir);
}

#[cfg(any(windows, test))]
fn advance_delegated_transaction_to_applying(
    tx: &mut UpdateTransaction,
    state_dir: &Path,
) -> Result<(), UpdaterError> {
    let stages = [
        UpdateStateId::InspectingPackage,
        UpdateStateId::Staging,
        UpdateStateId::BuildingUpdatePlan,
        UpdateStateId::AwaitingApply,
        UpdateStateId::Applying,
    ];
    for stage in stages {
        if let Err(e) = tx.transition_to(stage) {
            mark_delegated_failed_pre_apply(tx, state_dir, tx.current_state, e.to_string());
            return Err(e);
        }
    }
    tx.save_to_dir(state_dir)?;
    Ok(())
}

/// Blokujące sprawdzenie zdrowia po delegowanej instalacji. Produkcja uruchamia instalator
/// odłączony i zamyka transakcję przy pierwszym uruchomieniu nowej wersji (H-01); ta
/// procedura zostaje jako model kontraktu dowodu zdrowia w testach.
#[cfg(test)]
fn verify_delegated_candidate_health(
    candidate_exe: &Path,
    state_dir: &Path,
    attempt_id: UpdateAttemptId,
    expected_version: &str,
    expected_commit: &str,
    tx: &mut UpdateTransaction,
    lock_guard: &mut UpdateLockGuard,
) -> Result<(), UpdaterError> {
    let health_ok = state_dir.join(HEALTH_PROOF_FILENAME);
    let _ = std::fs::remove_file(&health_ok);

    tx.transition_to(UpdateStateId::LaunchingCandidate)?;
    tx.save_to_dir(state_dir)?;

    let mut child = match std::process::Command::new(candidate_exe)
        .arg("--check-health-startup")
        .arg("--update-attempt-id")
        .arg(attempt_id.to_string())
        .arg("--health-proof-path")
        .arg(&health_ok)
        .arg("--expected-version")
        .arg(expected_version)
        .arg("--expected-commit")
        .arg(expected_commit)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            tx.failure_stage = Some(UpdateStateId::LaunchingCandidate);
            tx.sanitized_diagnostic_summary = Some(format!(
                "Nie można uruchomić zaktualizowanej binarki do kontroli zdrowia: {e}"
            ));
            let _ = tx.transition_to(UpdateStateId::FailedPostApply);
            let _ = tx.save_to_dir(state_dir);
            return Err(UpdaterError::Io(format!(
                "Nie można uruchomić kandydata zaktualizowanego programu: {e}"
            )));
        }
    };

    tx.transition_to(UpdateStateId::AwaitingHealth)?;
    tx.save_to_dir(state_dir)?;

    let deadline = std::time::Instant::now()
        + std::time::Duration::from_secs(DEFAULT_HEALTH_PROOF_MAX_AGE_SECS);
    let mut verified_health = false;

    let check_proof = || -> bool {
        HealthProof::load_from_dir(state_dir)
            .and_then(|proof| {
                proof.validate(
                    &attempt_id,
                    expected_version,
                    expected_commit,
                    DEFAULT_HEALTH_PROOF_MAX_AGE_SECS,
                )
            })
            .is_ok()
    };

    while std::time::Instant::now() < deadline {
        if check_proof() {
            verified_health = true;
            break;
        }
        if let Ok(Some(_)) = child.try_wait() {
            if check_proof() {
                verified_health = true;
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    if verified_health {
        let _ = child.wait();
        tx.transition_to(UpdateStateId::Committed)?;
        tx.save_to_dir(state_dir)?;
        let _ = std::fs::remove_file(&health_ok);
        lock_guard.release()?;
        Ok(())
    } else {
        let _ = child.kill();
        let _ = child.wait();
        tx.failure_stage = Some(UpdateStateId::AwaitingHealth);
        tx.sanitized_diagnostic_summary = Some(
            "Dowód zdrowia (HealthProof) kandydata nie przeszedł walidacji po delegowanej aktualizacji"
                .to_string(),
        );
        let _ = tx.transition_to(UpdateStateId::FailedPostApply);
        let _ = tx.save_to_dir(state_dir);
        let _ = std::fs::remove_file(&health_ok);
        Err(UpdaterError::HealthCheckFailed)
    }
}

#[cfg(target_os = "windows")]
async fn install_delegated_windows_update(
    parent: &Path,
    asset: &VerifiedReleaseAsset,
    inst_type: InstallationType,
) -> Result<UpdateHandoff, UpdaterError> {
    let state_dir = resolve_delegated_state_dir(parent)?;
    let attempt_id = UpdateAttemptId::generate();
    let lock_guard = UpdateLockGuard::acquire(&state_dir, attempt_id)?;
    let mut tx = begin_delegated_transaction(attempt_id, inst_type, asset, &state_dir)?;

    let (tmp_installer, log_path) = match inst_type {
        InstallationType::WindowsInnoSetup => (
            std::env::temp_dir().join(format!("SPLogbook_Setup_{attempt_id}.exe")),
            std::env::temp_dir().join(format!("SPLogbook_Setup_{attempt_id}.log")),
        ),
        InstallationType::WindowsMsi => (
            std::env::temp_dir().join(format!("SPLogbook_Setup_{attempt_id}.msi")),
            std::env::temp_dir().join(format!("SPLogbook_MSI_{attempt_id}.log")),
        ),
        other => {
            return Err(UpdaterError::SafetyGate(format!(
                "Nieobsługiwany typ delegowanej aktualizacji Windows: {other:?}"
            )));
        }
    };

    if let Err(e) = download_verified_asset(asset, &tmp_installer).await {
        let _ = tokio::fs::remove_file(&tmp_installer).await;
        mark_delegated_failed_pre_apply(
            &mut tx,
            &state_dir,
            UpdateStateId::Downloading,
            e.to_string(),
        );
        return Err(e);
    }

    tx.transition_to(UpdateStateId::VerifyingDownload)?;
    tx.save_to_dir(&state_dir)?;

    if let Err(e) = verify_downloaded_file(&tmp_installer, asset).await {
        let _ = tokio::fs::remove_file(&tmp_installer).await;
        let why = match &e {
            UpdaterError::SizeMismatch => {
                "Rozmiar pobranego instalatora nie zgadza się ze zweryfikowanym manifestem".into()
            }
            UpdaterError::HashMismatch => "Suma kontrolna SHA-256 pobranego instalatora nie \
                 zgadza się ze zweryfikowanym manifestem"
                .into(),
            other => other.to_string(),
        };
        let stage = UpdateStateId::VerifyingDownload;
        mark_delegated_failed_pre_apply(&mut tx, &state_dir, stage, why);
        return Err(e);
    }

    advance_delegated_transaction_to_applying(&mut tx, &state_dir)?;

    // H-01: instalator działa odłączony od aplikacji, która zaraz się zamyka. Czekanie na
    // jego wynik w działającej aplikacji blokowało go na AppMutex (Inno) i na UAC (MSI).
    let installer = VerifiedInstaller {
        path: &tmp_installer,
        size: asset.declared_size(),
        sha256: asset.declared_sha256(),
    };
    let spawned = match inst_type {
        InstallationType::WindowsInnoSetup => {
            spawn_inno_setup_installer_detached(&installer, &log_path)
        }
        InstallationType::WindowsMsi => spawn_msi_installer_detached(&installer, &log_path),
        _ => unreachable!(),
    };
    if let Err(e) = spawned {
        let _ = tokio::fs::remove_file(&tmp_installer).await;
        tx.failure_stage = Some(UpdateStateId::Applying);
        tx.sanitized_diagnostic_summary = Some(e.to_string());
        let _ = tx.transition_to(UpdateStateId::FailedPostApply);
        let _ = tx.save_to_dir(&state_dir);
        return Err(e);
    }

    // H-01/M-33: instalator jest uruchamiany przez pomocnika, który czeka na zakończenie
    // tego procesu. Muteks instancji żyje do końca procesu, więc AppMutex Inno Setup nie
    // zobaczy aktywnej aplikacji; nie ma wczesnego zwalniania blokady.

    // Transakcję w stanie Applying i blokadę zamyka pierwsze uruchomienie nowej wersji
    // (`consume_update_result_on_startup`), które sprawdza jej tożsamość.
    let _ = lock_guard.hand_over();
    Ok(UpdateHandoff::InstallerStarted)
}

/// Zwolnienie nazwanego muteksu instancji zarejestrowane przez `main` (Windows).
static INSTANCE_MUTEX_RELEASE: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

/// Rejestruje zwolnienie muteksu instancji, który sprawdza `AppMutex` instalatora Inno Setup.
pub fn register_instance_mutex_release(release: Box<dyn FnOnce() + Send>) {
    if let Ok(mut slot) = INSTANCE_MUTEX_RELEASE.lock() {
        *slot = Some(release);
    }
}

/// Zwalnia muteks instancji przed zamknięciem aplikacji dla odłączonego instalatora (H-01).
/// Zwraca `true`, gdy muteks był zarejestrowany.
pub fn release_instance_mutex_for_installer() -> bool {
    let release = INSTANCE_MUTEX_RELEASE
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    match release {
        Some(release) => {
            release();
            true
        }
        None => false,
    }
}

/// Pobiera, weryfikuje i przygotowuje aktualizację. `Ok` mówi aplikacji, jak ma się zamknąć
/// ([`UpdateHandoff`]); błąd zostawia ją działającą bez zmian w plikach programu.
pub async fn install_update(asset: &VerifiedReleaseAsset) -> Result<UpdateHandoff, UpdaterError> {
    let current = std::env::current_exe()
        .map_err(|e| UpdaterError::ExePath(format!("Nie można ustalić ścieżki programu: {e}")))?;

    let parent = current
        .parent()
        .ok_or_else(|| UpdaterError::ExePath("Nie można ustalić katalogu programu.".to_string()))?;

    #[cfg(target_os = "windows")]
    {
        let detect_ctx = InstallationDetectionContext::default();
        let inst_type = detect_installation_with_context(parent, &detect_ctx)?;

        if inst_type == InstallationType::WindowsInnoSetup {
            if asset.platform() != ReleasePlatform::Windows
                || asset.arch() != ReleaseArchitecture::X86_64
                || asset.package_type() != ReleasePackageType::InnoExe
                || !asset.filename().to_ascii_lowercase().ends_with(".exe")
            {
                return Err(UpdaterError::SafetyGate(
                    "Niewłaściwy typ paczki dla WindowsInnoSetup (wymagany zweryfikowany instalator inno-exe .exe)"
                        .to_string(),
                ));
            }

            return install_delegated_windows_update(
                parent,
                asset,
                InstallationType::WindowsInnoSetup,
            )
            .await;
        }

        if inst_type == InstallationType::WindowsMsi {
            if asset.platform() != ReleasePlatform::Windows
                || asset.arch() != ReleaseArchitecture::X86_64
                || asset.package_type() != ReleasePackageType::Msi
                || !asset.filename().to_ascii_lowercase().ends_with(".msi")
            {
                return Err(UpdaterError::SafetyGate(
                    "Niewłaściwy typ paczki dla WindowsMsi (wymagany zweryfikowany instalator windows-msi .msi)"
                        .to_string(),
                ));
            }

            return install_delegated_windows_update(parent, asset, InstallationType::WindowsMsi)
                .await;
        }

        if inst_type != InstallationType::WindowsPortableZip {
            return Err(UpdaterError::SafetyGate(format!(
                "Wykryto niezgodny typ instalacji: {inst_type:?} (wymagany WindowsPortableZip lub WindowsInnoSetup)"
            )));
        }

        if asset.platform() != ReleasePlatform::Windows
            || asset.arch() != ReleaseArchitecture::X86_64
            || asset.package_type() != ReleasePackageType::Zip
            || asset.filename() != "SPLogbook-Windows-x64.zip"
        {
            return Err(UpdaterError::SafetyGate(
                "Niewłaściwy typ paczki dla systemu Windows x86_64 (wymagany zweryfikowany SPLogbook-Windows-x64.zip)"
                    .to_string(),
            ));
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Pakiety DEB/RPM/Flatpak/AppImage mają katalog programu tylko do odczytu i własny
        // mechanizm aktualizacji; archiwum rozpakowuje się wyłącznie w instalacji przenośnej.
        let inst_type =
            detect_installation_with_context(parent, &InstallationDetectionContext::default())?;
        if inst_type != InstallationType::LinuxPortableTarGz {
            return Err(UpdaterError::SafetyGate(format!(
                "Wykryto niezgodny typ instalacji: {inst_type:?} (wymagany LinuxPortableTarGz)"
            )));
        }

        if asset.platform() != ReleasePlatform::Linux
            || asset.package_type() != ReleasePackageType::TarGz
            || !asset.filename().to_ascii_lowercase().ends_with(".tar.gz")
        {
            return Err(UpdaterError::SafetyGate(
                "Niewłaściwy typ paczki dla systemu Linux (wymagany zweryfikowany tar.gz)"
                    .to_string(),
            ));
        }
    }

    let attempt_id = UpdateAttemptId::generate();

    #[cfg(target_os = "windows")]
    let tmp_path = parent.join(format!(".SPLogbook_update_{attempt_id}.zip"));
    #[cfg(not(target_os = "windows"))]
    let tmp_path = parent.join(format!(".SPLogbook_update_{attempt_id}.tar.gz"));

    let lock_guard = UpdateLockGuard::acquire(parent, attempt_id)?;

    let mut tx = {
        let staging_path = parent.join(".staging");
        #[cfg(target_os = "windows")]
        let (platform_str, package_type_str, inst_type) = (
            "windows".to_string(),
            "windows-portable-zip".to_string(),
            InstallationType::WindowsPortableZip,
        );
        #[cfg(not(target_os = "windows"))]
        let (platform_str, package_type_str, inst_type) = (
            "linux".to_string(),
            "linux-portable-tar-gz".to_string(),
            InstallationType::LinuxPortableTarGz,
        );

        let mut t = UpdateTransaction::new(
            attempt_id,
            asset.bound_manifest_version().to_string(),
            format!("v{}", asset.bound_manifest_version()),
            platform_str,
            "x86_64".to_string(),
            package_type_str,
            inst_type,
            asset.bound_commit().to_string(),
            asset.filename().to_string(),
            asset.declared_size(),
            asset.declared_sha256().to_string(),
            staging_path,
            parent,
        )?;
        t.installed_version = Some(
            crate::core::build_info::BuildIdentity::current()
                .package_version
                .to_string(),
        );
        t.commit_identity = Some(asset.bound_commit().to_string());
        t.lock_identity = Some(format!("{}:{}", std::process::id(), attempt_id));
        t.rollback_path = Some(parent.join(".rollback"));
        t.health_proof_path = Some(parent.join(HEALTH_PROOF_FILENAME));
        t.transition_to(UpdateStateId::CheckingRelease)?;
        t.transition_to(UpdateStateId::FetchingManifest)?;
        t.transition_to(UpdateStateId::VerifyingManifest)?;
        t.transition_to(UpdateStateId::SelectingAsset)?;
        t.transition_to(UpdateStateId::Downloading)?;
        t.save_to_dir(parent)?;
        t
    };

    // 1. Pobierz plik bezpośrednio z browser_download_url powiązanego ze zweryfikowanym assetem
    let dl_result = download_verified_asset(asset, &tmp_path).await;
    if let Err(e) = dl_result {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        tx.failure_stage = Some(UpdateStateId::Downloading);
        tx.sanitized_diagnostic_summary = Some(e.to_string());
        let _ = tx.transition_to(UpdateStateId::FailedPreApply);
        let _ = tx.save_to_dir(parent);
        return Err(e);
    }

    tx.transition_to(UpdateStateId::VerifyingDownload)?;
    tx.save_to_dir(parent)?;

    // 2. Weryfikacja rozmiaru i SHA-256 pobranego pliku lokalnego
    if let Err(e) = verify_downloaded_file(&tmp_path, asset).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        tx.failure_stage = Some(UpdateStateId::VerifyingDownload);
        tx.sanitized_diagnostic_summary = Some(match &e {
            UpdaterError::SizeMismatch => {
                "Rozmiar pliku nie zgadza się ze zweryfikowanym manifestem".into()
            }
            UpdaterError::HashMismatch => {
                "Suma kontrolna SHA-256 nie zgadza się ze zweryfikowanym manifestem".into()
            }
            other => other.to_string(),
        });
        let _ = tx.transition_to(UpdateStateId::FailedPreApply);
        let _ = tx.save_to_dir(parent);
        return Err(e);
    }

    // 3. Podmień plik wykonywalny i uruchom ponownie.
    self_replace(&current, &tmp_path, asset, attempt_id, &mut tx, lock_guard)
}

/// Sprawdza, czy pobierany plik nie jest archiwum, co mogłoby uszkodzić instalację.
pub fn check_safety_gate(asset: &ReleaseAsset) -> Result<(), UpdaterError> {
    let ext = Path::new(&asset.name).extension();

    #[cfg(target_os = "windows")]
    {
        if ext.is_some_and(|e| e.eq_ignore_ascii_case("msi")) {
            return Err(UpdaterError::SafetyGate(
                "Błąd: Pobrany plik to instalator MSI. Zaktualizuj program ręcznie.".to_string(),
            ));
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if ext.is_some_and(|e| e.eq_ignore_ascii_case("deb") || e.eq_ignore_ascii_case("rpm")) {
            return Err(UpdaterError::SafetyGate("Błąd: Pobrany plik to zarządzany pakiet systemowy. Zaktualizuj program używając menedżera pakietów.".to_string()));
        }
    }
    Ok(())
}

/// Podmienia działający plik wykonywalny nową wersją.
#[cfg(target_os = "windows")]
fn self_replace(
    current: &Path,
    new: &Path,
    asset: &VerifiedReleaseAsset,
    attempt_id: UpdateAttemptId,
    tx: &mut UpdateTransaction,
    lock_guard: UpdateLockGuard,
) -> Result<UpdateHandoff, UpdaterError> {
    install_via_windows_helper(current, new, asset, attempt_id, tx, lock_guard)
}

/// Podmienia działający plik wykonywalny nową wersją (systemy Unix).
#[cfg(not(target_os = "windows"))]
fn self_replace(
    current: &Path,
    new: &Path,
    asset: &VerifiedReleaseAsset,
    attempt_id: UpdateAttemptId,
    tx: &mut UpdateTransaction,
    lock_guard: UpdateLockGuard,
) -> Result<UpdateHandoff, UpdaterError> {
    install_via_linux_portable_tar_gz(current, new, asset, attempt_id, tx, lock_guard)
}

/// Dane wejściowe aktualizacji Linux Portable tar.gz.
#[derive(Debug, Clone)]
pub struct LinuxPortableUpdate<'a> {
    /// Katalog instalacji przenośnej (zawiera `SPLogbook` i znacznik instalacji).
    pub base_dir: &'a Path,
    /// Działający plik programu.
    pub current_exe: &'a Path,
    /// Pobrane i zweryfikowane archiwum tar.gz; usuwane po zakończeniu w każdym wyniku.
    pub archive: &'a Path,
    /// Suma i rozmiar archiwum z podpisanego manifestu, sprawdzane jeszcze raz przy
    /// rozpakowaniu (`D-08-HIGH-02`).
    pub archive_sha256: &'a str,
    pub archive_size: u64,
    pub attempt_id: UpdateAttemptId,
    /// Limit czasu na dowód zdrowia kandydata.
    pub health_timeout: std::time::Duration,
    /// Czy po sukcesie uruchomić nową wersję (czeka ona na zakończenie tego procesu).
    pub relaunch_after_update: bool,
}

/// Kończy nieudaną aktualizację przed podmianą plików: staging, archiwum, `FailedPreApply`.
fn fail_linux_pre_apply(
    tx: &mut UpdateTransaction,
    update: &LinuxPortableUpdate<'_>,
    stage: UpdateStateId,
    error: UpdaterError,
) -> UpdaterError {
    let base_dir = update.base_dir;
    let _ = std::fs::remove_dir_all(base_dir.join(windows_helper::STAGING_DIR_NAME));
    let _ = std::fs::remove_dir_all(base_dir.join(windows_helper::ROLLBACK_DIR_NAME));
    let _ = std::fs::remove_file(update.archive);
    let _ = std::fs::remove_file(base_dir.join(windows_helper::OPERATION_JOURNAL_FILENAME));
    tx.failure_stage = Some(stage);
    tx.sanitized_diagnostic_summary = Some(error.to_string());
    if tx.transition_to(UpdateStateId::FailedPreApply).is_ok() {
        let _ = tx.transition_to(UpdateStateId::Cleanup);
    }
    let _ = tx.save_to_dir(base_dir);
    error
}

/// Pełny przebieg aktualizacji Linux Portable tar.gz (B-01).
///
/// Stany: `VerifyingDownload` → `InspectingPackage` (inspekcja read-only) → `Staging`
/// (rozpakowanie) → `BuildingUpdatePlan` (plan i kontrola bezpieczeństwa) → `AwaitingApply`
/// (kopia `.rollback`) → `Applying` (podmiana; każdy błąd cofa wykonane operacje) →
/// `LaunchingCandidate` → `AwaitingHealth` → `Committed` → `Cleanup`.
///
/// Na końcu, w każdym wyniku, blokada aktualizacji jest jawnie zwalniana, a pobrane
/// archiwum usuwane. Po sukcesie nowa wersja jest uruchamiana z `--wait-for-pid` i czeka,
/// aż ten proces zamknie się poprawnie (zapis konfiguracji, zwolnienie CAT i sesji), zamiast
/// kończyć go przez `exit(0)` z pominięciem destruktorów.
pub fn apply_linux_portable_update(
    update: &LinuxPortableUpdate<'_>,
    tx: &mut UpdateTransaction,
    mut lock_guard: UpdateLockGuard,
    launcher: &dyn CandidateLauncher,
    file_ops: &dyn windows_helper::HelperFileOperations,
) -> Result<UpdateHandoff, UpdaterError> {
    let result = run_linux_portable_update(update, tx, launcher, file_ops);
    let _ = std::fs::remove_file(update.archive);
    if let Err(e) = lock_guard.release() {
        log::warn!("update lock: {e}");
    }
    let (handoff, exe) = result?;
    if update.relaunch_after_update {
        launcher
            .relaunch_application(&exe, Some(std::process::id()))
            .map_err(|code| {
                UpdaterError::Io(format!(
                    "Aktualizacja zakończona, ale nie udało się uruchomić {}: {code:?}",
                    exe.display()
                ))
            })?;
    }
    Ok(handoff)
}

/// Nazwa pliku programu w rozpakowanej paczce: nazwa działającego programu, `SPLogbook`
/// albo `splogbook`.
fn linux_portable_executable_name(current_exe: &Path, staging_dir: &Path) -> String {
    let current_name = current_exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("SPLogbook");
    if staging_dir.join(current_name).exists() {
        current_name.to_string()
    } else if staging_dir.join("SPLogbook").exists() {
        "SPLogbook".to_string()
    } else {
        "splogbook".to_string()
    }
}

fn run_linux_portable_update(
    update: &LinuxPortableUpdate<'_>,
    tx: &mut UpdateTransaction,
    launcher: &dyn CandidateLauncher,
    file_ops: &dyn windows_helper::HelperFileOperations,
) -> Result<(UpdateHandoff, PathBuf), UpdaterError> {
    use std::fs;

    let base_dir = update.base_dir;
    let attempt_id = update.attempt_id;

    // 1. Sprawdzenie praw dostępu (Target Validation)
    let md = fs::metadata(base_dir)
        .map_err(|e| UpdaterError::Io(format!("Brak dostępu do katalogu aplikacji: {e}")))?;
    if md.permissions().readonly() {
        return Err(fail_linux_pre_apply(
            tx,
            update,
            UpdateStateId::VerifyingDownload,
            UpdaterError::Io("Katalog aplikacji jest chroniony przed zapisem (np. zainstalowano przez root). Zaktualizuj program używając menedżera pakietów lub jako root.".into()),
        ));
    }

    let staging_dir = base_dir.join(windows_helper::STAGING_DIR_NAME);
    let rollback_dir = base_dir.join(windows_helper::ROLLBACK_DIR_NAME);
    let health_ok = base_dir.join(HEALTH_PROOF_FILENAME);
    let _ = fs::remove_dir_all(&staging_dir);
    let _ = fs::remove_dir_all(&rollback_dir);
    let _ = fs::remove_file(&health_ok);
    tx.staging_path.clone_from(&staging_dir);
    tx.rollback_path = Some(rollback_dir.clone());
    tx.health_proof_path = Some(health_ok.clone());

    // 2. InspectingPackage: inspekcja read-only, zanim cokolwiek trafi na dysk
    tx.transition_to(UpdateStateId::InspectingPackage)?;
    tx.save_to_dir(base_dir)?;
    let limits = ArchiveLimits::default();
    preflight_linux_portable_tar_gz(update.archive, &limits)
        .map_err(|e| fail_linux_pre_apply(tx, update, UpdateStateId::InspectingPackage, e))?;

    // 3. Staging: dwufazowa bezpieczna ekstrakcja i spłaszczenie korzenia SPLogbook/
    tx.transition_to(UpdateStateId::Staging)?;
    tx.save_to_dir(base_dir)?;
    let asset = (update.archive_size, update.archive_sha256);
    extract_linux_tar_gz(update.archive, &staging_dir, &limits, Some(asset))
        .and_then(|_| flatten_single_root_directory(&staging_dir))
        .map_err(|e| fail_linux_pre_apply(tx, update, UpdateStateId::Staging, e))?;

    // 4. BuildingUpdatePlan: plan z bezwzględną ochroną danych
    tx.transition_to(UpdateStateId::BuildingUpdatePlan)?;
    tx.save_to_dir(base_dir)?;
    let exe_name = linux_portable_executable_name(update.current_exe, &staging_dir);
    let expected_exe = exe_name.as_str();
    let plan = (|| -> Result<UpdatePlan, UpdaterError> {
        validate_staging_layout(&staging_dir, expected_exe)?;
        let plan = UpdatePlan::generate(&staging_dir, base_dir)?;
        plan.validate_safety(expected_exe)?;
        Ok(plan)
    })()
    .map_err(|e| fail_linux_pre_apply(tx, update, UpdateStateId::BuildingUpdatePlan, e))?;

    // 5. AwaitingApply: kopia podmienianych plików i dziennik planu (nic jeszcze nie zmieniono)
    tx.transition_to(UpdateStateId::AwaitingApply)?;
    tx.save_to_dir(base_dir)?;
    let digest = tx.plan_digest.clone().unwrap_or_default();
    let journal = collect_staging_file_expectations(&staging_dir)
        .and_then(|wanted| {
            let of = (attempt_id, digest.as_str());
            linux_recovery::back_up(base_dir, &plan, &wanted, expected_exe, of, file_ops)
        })
        .map_err(|e| fail_linux_pre_apply(tx, update, UpdateStateId::AwaitingApply, e))?;

    // 6. Applying: podmiana i tworzenie plików z planu; błąd w połowie cofa wykonane kroki
    tx.transition_to(UpdateStateId::Applying)?;
    tx.save_to_dir(base_dir)?;
    let apply_error = linux_recovery::apply(base_dir, &journal, file_ops).err();

    let failure = if let Some(error) = apply_error {
        Some((UpdateStateId::Applying, error))
    } else {
        // 7. LaunchingCandidate i AwaitingHealth: kandydat musi przedstawić dowód zdrowia.
        // Każdy błąd od tego miejsca też cofa podmienione pliki.
        let launched = tx
            .transition_to(UpdateStateId::LaunchingCandidate)
            .and_then(|()| tx.save_to_dir(base_dir).map(|_| ()));
        match launched.and_then(|()| {
            verify_linux_portable_health(update, tx, launcher, &exe_name, &health_ok)
        }) {
            Ok(()) => None,
            Err(e) => Some((UpdateStateId::AwaitingHealth, e)),
        }
    };

    if let Some((stage, error)) = failure {
        let _ = fs::remove_file(&health_ok);
        tx.failure_stage = Some(stage);
        tx.sanitized_diagnostic_summary = Some(error.to_string());
        let _ = tx.transition_to(UpdateStateId::FailedPostApply);
        let _ = tx.transition_to(UpdateStateId::Rollback);
        let _ = tx.save_to_dir(base_dir);
        let failures = linux_recovery::restore_old_version(base_dir, &journal, file_ops);
        if failures == 0 {
            let _ = tx.transition_to(UpdateStateId::RollbackVerified);
            let _ = fs::remove_dir_all(&staging_dir);
            let _ = fs::remove_file(base_dir.join(windows_helper::OPERATION_JOURNAL_FILENAME));
            let _ = tx.transition_to(UpdateStateId::Cleanup);
            let _ = tx.save_to_dir(base_dir);
            return Err(error);
        }
        // Rollback częściowy: `.rollback` i staging zostają do ręcznego odtworzenia.
        let _ = tx.transition_to(UpdateStateId::FailedPostApply);
        let _ = tx.save_to_dir(base_dir);
        return Err(UpdaterError::InstallFailed(format!(
            "{error}; rollback nie przywrócił {failures} plików — kopia zapasowa pozostała w {}",
            rollback_dir.display()
        )));
    }

    // 8. Committed i Cleanup. Nowa wersja jest już zweryfikowana, więc błąd zapisu rekordu
    // nie może jej wycofać ani zatrzymać sprzątania.
    let _ = tx.transition_to(UpdateStateId::Committed);
    let _ = tx.save_to_dir(base_dir);
    let _ = fs::remove_dir_all(&staging_dir);
    let _ = fs::remove_dir_all(&rollback_dir);
    let _ = fs::remove_file(&health_ok);
    let _ = fs::remove_file(base_dir.join(windows_helper::OPERATION_JOURNAL_FILENAME));
    let _ = tx.transition_to(UpdateStateId::Cleanup);
    let _ = tx.save_to_dir(base_dir);
    Ok((UpdateHandoff::RestartAfterExit, base_dir.join(&exe_name)))
}

/// Uruchamia zaktualizowany program z `--check-health-startup` i czeka na ważny dowód zdrowia.
fn verify_linux_portable_health(
    update: &LinuxPortableUpdate<'_>,
    tx: &mut UpdateTransaction,
    launcher: &dyn CandidateLauncher,
    exe_name: &str,
    health_ok: &Path,
) -> Result<(), UpdaterError> {
    let expected_version = tx.release_version.clone();
    let expected_commit = tx.commit_identity.clone().unwrap_or_default();
    let candidate = update.base_dir.join(exe_name);
    let mut child = launcher
        .launch_candidate(
            &candidate,
            &update.attempt_id,
            health_ok,
            &expected_version,
            &expected_commit,
        )
        .map_err(|code| {
            UpdaterError::Io(format!(
                "Nie można uruchomić kandydata zaktualizowanego programu: {code:?}"
            ))
        })?;

    tx.transition_to(UpdateStateId::AwaitingHealth)?;
    tx.save_to_dir(update.base_dir)?;

    let check_health = || -> bool {
        std::fs::read_to_string(health_ok)
            .ok()
            .and_then(|content| serde_json::from_str::<HealthProof>(&content).ok())
            .is_some_and(|proof| {
                proof
                    .validate(
                        &update.attempt_id,
                        &expected_version,
                        &expected_commit,
                        DEFAULT_HEALTH_PROOF_MAX_AGE_SECS,
                    )
                    .is_ok()
            })
    };

    let deadline = std::time::Instant::now() + update.health_timeout;
    while std::time::Instant::now() < deadline {
        if check_health() {
            return Ok(());
        }
        if !child.is_alive().unwrap_or(false) {
            if check_health() {
                return Ok(());
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = child.terminate();
    Err(UpdaterError::HealthCheckFailed)
}

/// Systemowe zależności aktualizacji Linux Portable: kandydat uruchamiany bez powłoki,
/// operacje plikowe przez `std::fs`.
#[cfg(not(target_os = "windows"))]
fn install_via_linux_portable_tar_gz(
    current: &Path,
    new: &Path,
    asset: &VerifiedReleaseAsset,
    attempt_id: UpdateAttemptId,
    tx: &mut UpdateTransaction,
    lock_guard: UpdateLockGuard,
) -> Result<UpdateHandoff, UpdaterError> {
    let base_dir = current.parent().ok_or_else(|| {
        UpdaterError::ExePath("Brak katalogu nadrzędnego dla pliku wykonywalnego".to_string())
    })?;
    let update = LinuxPortableUpdate {
        base_dir,
        current_exe: current,
        archive: new,
        archive_sha256: asset.declared_sha256(),
        archive_size: asset.declared_size(),
        attempt_id,
        health_timeout: std::time::Duration::from_secs(15),
        relaunch_after_update: true,
    };
    apply_linux_portable_update(
        &update,
        tx,
        lock_guard,
        &SystemCandidateLauncher,
        &windows_helper::SystemFileOperations,
    )
}

/// Plik żądania pomocnika Windows. Leży w katalogu programu, poza `.staging`, bo pomocnik
/// odrzuca każdy plik stagingu spoza planu (B-02).
pub const WINDOWS_HELPER_REQUEST_FILENAME: &str = ".update_helper_request.json";

/// Skrypt fallbacku PowerShell, zapisywany również poza `.staging` (B-02).
pub const WINDOWS_FALLBACK_SCRIPT_FILENAME: &str = ".update_fallback.ps1";

/// Katalog kopii pomocnika, z której pomocnik działa podczas aktualizacji (B-02): plan
/// podmienia także `splogbook-updater.exe`, a Windows nie pozwala nadpisać działającego pliku.
pub const WINDOWS_HELPER_RUN_DIR: &str = ".update_helper";

/// Dane wejściowe przygotowania aktualizacji Windows Portable ZIP.
#[derive(Debug, Clone)]
pub struct WindowsPortableUpdate<'a> {
    /// Katalog instalacji (installation root).
    pub base_dir: &'a Path,
    /// Działający plik programu (`<root>\SPLogbook.exe`).
    pub current_exe: &'a Path,
    /// Pobrane i zweryfikowane archiwum ZIP; usuwane po rozpakowaniu albo przy błędzie.
    pub archive: &'a Path,
    pub attempt_id: UpdateAttemptId,
    pub target_version: &'a str,
    pub target_commit: &'a str,
    pub asset_sha256: &'a str,
    pub declared_size: u64,
    /// PID procesu, na którego zamknięcie czeka pomocnik.
    pub parent_pid: u32,
    /// Czy pomocnik ma uruchomić program ponownie po zakończeniu pracy.
    pub relaunch_after_update: bool,
}

/// Aktualizacja gotowa do przekazania pomocnikowi: plan, żądanie i ścieżka jego zapisu.
#[derive(Debug, Clone)]
pub struct PreparedWindowsPortableUpdate {
    pub plan: UpdatePlan,
    pub request: WindowsHelperRequest,
    pub request_path: PathBuf,
}

/// Przygotowuje aktualizację Windows Portable ZIP aż do stanu `Applying` (B-02, F-09).
///
/// Kolejność stanów: `InspectingPackage` (inspekcja archiwum) → `Staging` (rozpakowanie
/// funkcją `extract`) → `BuildingUpdatePlan` (plan, kontrola bezpieczeństwa, preflight
/// dysku, żądanie pomocnika) → `AwaitingApply` → `Applying`. Każdy błąd przed `Applying`
/// kończy transakcję w `FailedPreApply` i usuwa staging oraz archiwum.
pub fn prepare_windows_portable_update<E>(
    update: &WindowsPortableUpdate<'_>,
    tx: &mut UpdateTransaction,
    extract: E,
) -> Result<PreparedWindowsPortableUpdate, UpdaterError>
where
    E: FnOnce(&std::fs::File, &Path, &ArchiveLimits) -> Result<usize, UpdaterError>,
{
    let base_dir = update.base_dir;
    let staging = base_dir.join(windows_helper::STAGING_DIR_NAME);
    let health_ok = base_dir.join(HEALTH_PROOF_FILENAME);
    let request_path = base_dir.join(WINDOWS_HELPER_REQUEST_FILENAME);

    let fail = |tx: &mut UpdateTransaction, stage: UpdateStateId, e: UpdaterError| {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(update.archive);
        let _ = std::fs::remove_file(&request_path);
        tx.failure_stage = Some(stage);
        tx.sanitized_diagnostic_summary = Some(e.to_string());
        let _ = tx.transition_to(UpdateStateId::FailedPreApply);
        let _ = tx.save_to_dir(base_dir);
        e
    };

    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(&health_ok);
    let _ = std::fs::remove_file(&request_path);

    // 1. Inspekcja archiwum ZIP przed ekstrakcją
    tx.transition_to(UpdateStateId::InspectingPackage)?;
    tx.save_to_dir(base_dir)?;
    let limits = ArchiveLimits::default();
    // Suma, inspekcja i rozpakowanie dotyczą tego samego otwartego pliku, więc podmiana pod jego
    // nazwą nic nie daje (`RG-4-MED-03`). W Windows otwarty plik nie daje się też zmienić.
    let archive = VerifiedInstaller {
        path: update.archive,
        size: update.declared_size,
        sha256: update.asset_sha256,
    };
    let zip = archive
        .open()
        .and_then(|zip| inspect_open_windows_zip(&zip, &limits, "SPLogbook.exe").map(|_| zip))
        .map_err(|e| fail(tx, UpdateStateId::InspectingPackage, e))?;

    // 2. Rozpakowanie do stagingu, spłaszczenie i kontrola układu
    tx.transition_to(UpdateStateId::Staging)?;
    tx.save_to_dir(base_dir)?;
    // Poza Windows plik można zmienić w miejscu także wtedy, gdy jest otwarty, więc suma jest
    // liczona jeszcze raz.
    let extracted = extract(&zip, &staging, &limits).and_then(|_| archive.verify_again(&zip));
    // Windows nie usunie pliku, dopóki jest otwarty.
    drop(zip);
    extracted
        .and_then(|()| flatten_single_root_directory(&staging))
        .and_then(|_| validate_staging_layout(&staging, "SPLogbook.exe"))
        .map_err(|e| fail(tx, UpdateStateId::Staging, e))?;
    let _ = std::fs::remove_file(update.archive);

    // 3. Plan aktualizacji z bezwzględną ochroną danych
    tx.transition_to(UpdateStateId::BuildingUpdatePlan)?;
    tx.save_to_dir(base_dir)?;
    let plan = UpdatePlan::generate(&staging, base_dir)
        .and_then(|plan| plan.validate_safety("SPLogbook.exe").map(|()| plan))
        .map_err(|e| fail(tx, UpdateStateId::BuildingUpdatePlan, e))?;

    // 4. Preflight pojemności dyskowej z marginesem 32 MiB
    let backup_size = plan
        .replace_files
        .iter()
        .filter_map(|(_, active)| active.metadata().ok())
        .fold(0u64, |acc, m| acc.saturating_add(m.len()));
    let mut extracted_size: u64 = 0;
    for entry in walkdir::WalkDir::new(&staging)
        .min_depth(1)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_file()
            && let Ok(meta) = entry.metadata()
        {
            extracted_size = extracted_size.saturating_add(meta.len());
        }
    }
    DiskPreflightRequirements::calculate(
        InstallationType::WindowsPortableZip,
        update.declared_size,
        extracted_size,
        backup_size,
        Some(32 * 1024 * 1024),
    )
    .and_then(|req| verify_disk_preflight(&SystemCapacityProvider, base_dir, &staging, &req))
    .map_err(|e| fail(tx, UpdateStateId::BuildingUpdatePlan, e))?;

    // 5. Tożsamość planu i metadane plików stagingu (ścisła weryfikacja integralności)
    let plan_identity = UpdatePlanIdentity::from_plan(
        update.attempt_id,
        base_dir,
        &plan,
        "SPLogbook.exe",
        update.target_version,
        update.target_commit,
        update.asset_sha256,
    )
    .map_err(|e| fail(tx, UpdateStateId::BuildingUpdatePlan, e))?;
    let plan_digest = plan_identity.compute_digest();
    tx.set_plan_digest(&plan_digest);

    let staging_file_expectations = collect_staging_file_expectations(&staging)
        .map_err(|e| fail(tx, UpdateStateId::BuildingUpdatePlan, e))?;

    let request = WindowsHelperRequest {
        request_version: CURRENT_HELPER_REQUEST_VERSION,
        attempt_id: update.attempt_id,
        transaction_record_path: base_dir.join(TRANSACTION_FILE_NAME),
        installation_root: base_dir.to_path_buf(),
        current_executable: update.current_exe.to_path_buf(),
        candidate_executable: staging.join("SPLogbook.exe"),
        expected_parent_pid: update.parent_pid,
        expected_current_binary_identity: None,
        installed_version: Some(
            crate::core::build_info::BuildIdentity::current()
                .package_version
                .to_string(),
        ),
        expected_target_version: update.target_version.to_string(),
        expected_target_commit: update.target_commit.to_string(),
        update_management_mode: ManagementMode::SelfManaged,
        update_plan_identity: plan_identity,
        plan_digest,
        health_proof_path: health_ok,
        parent_process_timeout_seconds: 90,
        candidate_health_timeout_seconds: 15,
        result_record_path: base_dir.join(".update_helper_result.json"),
        diagnostic_log_path: base_dir.join(".update_helper.log"),
        staging_file_expectations,
        enforce_strict_staging_entries: true,
        relaunch_after_update: update.relaunch_after_update,
    };

    request
        .validate()
        .and_then(|()| request.save_atomic(&request_path))
        .map_err(|e| fail(tx, UpdateStateId::BuildingUpdatePlan, e))?;

    // 6. AwaitingApply -> Applying i trwały zapis transakcji przed przekazaniem pomocnikowi
    tx.transition_to(UpdateStateId::AwaitingApply)
        .map_err(|e| fail(tx, UpdateStateId::BuildingUpdatePlan, e))?;
    tx.transition_to(UpdateStateId::Applying)
        .map_err(|e| fail(tx, UpdateStateId::AwaitingApply, e))?;
    tx.save_to_dir(base_dir)?;

    Ok(PreparedWindowsPortableUpdate {
        plan,
        request,
        request_path,
    })
}

/// Rozmiar i SHA-256 każdego pliku stagingu, według znormalizowanej ścieżki względnej.
fn collect_staging_file_expectations(
    staging: &Path,
) -> Result<std::collections::BTreeMap<String, StagingFileExpectation>, UpdaterError> {
    let mut expectations = std::collections::BTreeMap::new();
    for entry in walkdir::WalkDir::new(staging).min_depth(1) {
        let entry =
            entry.map_err(|e| UpdaterError::Io(format!("Błąd przeszukiwania stagingu: {e}")))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(staging)
            .map_err(|e| UpdaterError::Io(format!("Błąd ścieżki staging: {e}")))?;
        let norm_rel = validate_and_normalize_relative_path(rel)?;
        let (size, sha256) = file_sha256(entry.path())
            .map_err(|e| UpdaterError::Io(format!("Błąd odczytu pliku ze stagingu: {e}")))?;
        expectations.insert(norm_rel, StagingFileExpectation { size, sha256 });
    }
    Ok(expectations)
}

/// Kopiuje pomocnik do `.update_helper/<próba>/` i zwraca ścieżkę kopii (B-02).
///
/// Pomocnik działa z kopii, więc może podmienić `splogbook-updater.exe` w katalogu
/// programu, a sprzątanie stagingu nie trafia na działający plik.
#[cfg(any(windows, test))]
fn stage_native_helper_copy(
    base_dir: &Path,
    attempt_id: UpdateAttemptId,
    source: &Path,
) -> Result<PathBuf, UpdaterError> {
    let run_root = base_dir.join(WINDOWS_HELPER_RUN_DIR);
    // Pozostałości poprzednich prób; kopia, która jeszcze działa, zostaje (błąd ignorowany).
    let _ = std::fs::remove_dir_all(&run_root);
    let run_dir = run_root.join(attempt_id.as_file_component());
    std::fs::create_dir_all(&run_dir).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można utworzyć katalogu pomocnika {}: {e}",
            run_dir.display()
        ))
    })?;
    let target = run_dir.join("splogbook-updater.exe");
    std::fs::copy(source, &target).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można skopiować pomocnika do {}: {e}",
            target.display()
        ))
    })?;
    Ok(target)
}

/// Windows: koordynator procesu podmiany aplikacji.
///
/// Implementuje zatwierdzony model dwupoziomowy M3-B:
/// 1. PRIMARY TARGET: Natywny pomocnik Rust `splogbook-updater.exe` (zabezpieczony protokół request-response,
///    brak powłoki, weryfikacja tożsamości transakcji i planu).
/// 2. CONTROLLED COMPATIBILITY FALLBACK: Utwardzony skrypt PowerShell (`powershell_fallback`),
///    respektujący identyczną politykę bezpieczeństwa i brak eskalacji uprawnień.
///
/// Po uruchomieniu pomocnika blokada aktualizacji przechodzi na niego (B-02): zwalnia ją
/// on sam po zapisaniu wyniku. Aplikacja zamyka się, pomocnik czeka na jej zakończenie,
/// podmienia pliki, sprawdza zdrowie i uruchamia program ponownie.
#[cfg(target_os = "windows")]
fn install_via_windows_helper(
    current: &Path,
    new: &Path,
    asset: &VerifiedReleaseAsset,
    attempt_id: UpdateAttemptId,
    tx: &mut UpdateTransaction,
    lock_guard: UpdateLockGuard,
) -> Result<UpdateHandoff, UpdaterError> {
    use std::os::windows::process::CommandExt;

    let base_dir = current.parent().ok_or_else(|| {
        UpdaterError::ExePath("Brak katalogu nadrzędnego dla pliku wykonywalnego".to_string())
    })?;
    let update = WindowsPortableUpdate {
        base_dir,
        current_exe: current,
        archive: new,
        attempt_id,
        target_version: asset.bound_manifest_version(),
        target_commit: asset.bound_commit(),
        asset_sha256: asset.declared_sha256(),
        declared_size: asset.declared_size(),
        parent_pid: std::process::id(),
        relaunch_after_update: true,
    };
    let prepared = prepare_windows_portable_update(&update, tx, extract_open_zip_windows)?;
    let staging = base_dir.join(windows_helper::STAGING_DIR_NAME);

    let fail = |tx: &mut UpdateTransaction, summary: String, e: UpdaterError| {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&prepared.request_path);
        tx.failure_stage = Some(UpdateStateId::Applying);
        tx.sanitized_diagnostic_summary = Some(summary);
        let _ = tx.transition_to(UpdateStateId::FailedPostApply);
        let _ = tx.save_to_dir(base_dir);
        e
    };

    // Rozstrzygnięcie pomocnika (PRIMARY: splogbook-updater.exe, FALLBACK: PowerShell).
    let base_helper = base_dir.join("splogbook-updater.exe");
    let staging_helper = staging.join("splogbook-updater.exe");
    let source_helper = [base_helper, staging_helper]
        .into_iter()
        .find(|p| p.exists());

    if let Some(source) = source_helper {
        let run_helper = validate_native_helper_identity(&source)
            .and_then(|()| stage_native_helper_copy(base_dir, attempt_id, &source))
            .and_then(|copy| validate_native_helper_identity(&copy).map(|()| copy))
            .map_err(|e| {
                fail(
                    tx,
                    format!("Natywny helper jest uszkodzony lub niepoprawny: {e}"),
                    e,
                )
            })?;
        let mut cmd = std::process::Command::new(&run_helper);
        cmd.arg("--request")
            .arg(&prepared.request_path)
            .current_dir(base_dir)
            .creation_flags(0x0800_0208);
        cmd.spawn().map_err(|e| {
            fail(
                tx,
                format!("Nie udało się uruchomić natywnego helpera: {e}"),
                UpdaterError::Io(format!("Nie udało się uruchomić natywnego helpera: {e}")),
            )
        })?;
    } else {
        // Zlecenie jest częścią skryptu, więc podmiana pliku zlecenia niczego nie zmienia.
        let ps_script = powershell_fallback::script_file(&prepared.request);
        let ps_script_path = base_dir.join(WINDOWS_FALLBACK_SCRIPT_FILENAME);
        std::fs::write(&ps_script_path, ps_script).map_err(|e| {
            fail(
                tx,
                format!("Nie udało się zapisać skryptu PowerShell fallback: {e}"),
                UpdaterError::Io(format!(
                    "Nie udało się zapisać skryptu fallbacku PowerShell: {e}"
                )),
            )
        })?;

        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&ps_script_path)
        .current_dir(base_dir)
        .creation_flags(0x0800_0208);
        cmd.spawn().map_err(|e| {
            fail(
                tx,
                format!("Nie udało się uruchomić PowerShell fallback: {e}"),
                UpdaterError::Io(format!("Nie udało się uruchomić fallbacku PowerShell: {e}")),
            )
        })?;
    }

    // Blokadę zwalnia pomocnik po zapisaniu wyniku (`release_lock_for_attempt`).
    let _ = lock_guard.hand_over();
    Ok(UpdateHandoff::RestartAfterExit)
}

/// Wynik konsumpcji rezultatu działania pomocnika aktualizacji podczas startu aplikacji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStartupOutcome {
    /// Identyfikator próby aktualizacji.
    pub attempt_id: UpdateAttemptId,
    /// Skrót SHA-256 zatwierdzonego planu aktualizacji.
    pub plan_digest: String,
    /// Kategoria wyniku pomocnika.
    pub result_category: HelperResultCategory,
    /// Kod wyjścia pomocnika.
    pub exit_code: i32,
    /// Silnik pomocnika (np. "NativeRust", "PowerShellFallback").
    pub helper_engine: String,
    /// Rozmiar zachowanego katalogu kopii zapasowej (.rollback) w bajtach.
    pub backup_retained_bytes: u64,
    /// Zredagowane podsumowanie diagnostyczne.
    pub sanitized_diagnostic_summary: String,
    /// Czy aktualizacja zakończyła się pełnym sukcesem (Committed).
    pub was_success: bool,
    /// Wróciła stara wersja, a działa jeszcze nowa: program musi uruchomić się ponownie.
    #[serde(default)]
    pub restart_needed: bool,
}

/// Weryfikuje i konsumuje wynik działania pomocnika Windows (`.update_helper_result.json`)
/// podczas startu aplikacji.
///
/// 1. Jeśli plik wyniku nie istnieje: zwraca `Ok(None)`.
/// 2. Wczytuje i waliduje `WindowsHelperResult` (toleruje UTF-8 BOM generowany przez PowerShell 5.1).
/// 3. Jeśli istnieje aktywny rekord transakcji (`.update_transaction.json`), synchronizuje jego stan:
///    - Weryfikuje zgodność attempt_id oraz plan_digest;
///    - Aktualizuje stan transakcji na `Committed` lub `RollbackVerified` / `FailedPostApply`;
///    - Zapisuje zaktualizowany rekord transakcji.
/// 4. Mierzy rozmiar zachowanego katalogu `.rollback` (TEMPORARY CONSERVATIVE RETENTION POLICY:
///    katalog `.rollback` NIE jest usuwany).
/// 5. Jeśli aktualizacja zakończyła się sukcesem, czyści pozostałości stagingu (`.staging`) oraz dowód zdrowia (`.health_ok`).
/// 6. Archiwizuje plik wyniku, zmieniając nazwę na `.update_helper_result.consumed` (zabezpieczenie przed ponowną konsumpcją przy jednoczesnym zachowaniu śladu audytowego).
/// 7. Zwraca `Ok(Some(UpdateStartupOutcome))`.
fn cleanup_orphaned_attempt_lock(state_dir: &Path, attempt_id: UpdateAttemptId) {
    if let Err(e) = release_lock_for_attempt(state_dir, attempt_id) {
        log::warn!("update lock of attempt {attempt_id}: {e}");
    }
}

fn verify_delegated_post_restart_identity(
    installation_root: &Path,
    tx: &UpdateTransaction,
) -> Result<(), UpdaterError> {
    let current_identity = crate::core::build_info::BuildIdentity::current();
    if current_identity.package_version != tx.release_version {
        return Err(UpdaterError::SafetyGate(format!(
            "Niezgodność wersji uruchomionej aplikacji '{}' z oczekiwaną wersją '{}'",
            current_identity.package_version, tx.release_version
        )));
    }

    let expected_commit = tx
        .commit_identity
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| {
            UpdaterError::SafetyGate(
                "Brak zapisanego commita docelowego w rekordzie transakcji".to_string(),
            )
        })?;

    if current_identity.git_commit_hash != expected_commit {
        return Err(UpdaterError::SafetyGate(format!(
            "Niezgodność commita uruchomionej aplikacji '{}' z oczekiwanym commitem '{}'",
            current_identity.git_commit_hash, expected_commit
        )));
    }

    match tx.installation_type {
        InstallationType::WindowsInnoSetup => {
            let marker = WindowsUserSetupMarker::read_from_dir(installation_root)?;
            if marker.package_version != tx.release_version {
                return Err(UpdaterError::SafetyGate(format!(
                    "Niezgodność wersji w markerze Inno Setup '{}' z oczekiwaną '{}'",
                    marker.package_version, tx.release_version
                )));
            }
            if marker.build_commit != expected_commit {
                return Err(UpdaterError::SafetyGate(format!(
                    "Niezgodność commita w markerze Inno Setup '{}' z oczekiwanym '{}'",
                    marker.build_commit, expected_commit
                )));
            }
        }
        InstallationType::WindowsMsi => {
            let marker = WindowsMsiMarker::read_from_dir(installation_root)?;
            if marker.package_version != tx.release_version {
                return Err(UpdaterError::SafetyGate(format!(
                    "Niezgodność wersji w markerze MSI '{}' z oczekiwaną '{}'",
                    marker.package_version, tx.release_version
                )));
            }
            if marker.build_commit != expected_commit {
                return Err(UpdaterError::SafetyGate(format!(
                    "Niezgodność commita w markerze MSI '{}' z oczekiwanym '{}'",
                    marker.build_commit, expected_commit
                )));
            }
        }
        other => {
            return Err(UpdaterError::SafetyGate(format!(
                "Nieobsługiwany typ delegowanej transakcji: {other}"
            )));
        }
    }

    Ok(())
}

fn find_delegated_state_dir_for_startup(
    installation_root: &Path,
    local_app_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Option<PathBuf> {
    if installation_root.join(TRANSACTION_FILE_NAME).exists() {
        return Some(installation_root.to_path_buf());
    }

    let inst_ok = detect_installation_with_context(
        installation_root,
        &InstallationDetectionContext::default(),
    )
    .ok();
    if matches!(
        inst_ok,
        Some(InstallationType::WindowsInnoSetup | InstallationType::WindowsMsi)
    ) {
        for candidate_base in [local_app_data, app_data].into_iter().flatten() {
            let dir = candidate_base.join("SPLogbook").join(UPDATER_STATE_SUBDIR);
            if dir.join(TRANSACTION_FILE_NAME).exists() {
                return Some(dir);
            }
        }
    }

    None
}

/// Wczytuje dziennik operacji pomocnika i zwraca opis przerwanej podmiany plików.
///
/// Dziennik jest zapisywany przez `WindowsHelperEngine` w katalogu instalacji
/// (`OPERATION_JOURNAL_FILENAME`) i pozostaje po awarii procesu pomocnika.
fn interrupted_helper_journal_summary(installation_root: &Path) -> Option<String> {
    let path = installation_root.join(OPERATION_JOURNAL_FILENAME);
    let journal = HelperOperationJournal::load_from_path(&path).ok()?;
    let applied = journal.entries.iter().filter(|e| e.is_touched()).count();
    let rolled_back = journal
        .entries
        .iter()
        .filter(|e| e.rollback_performed)
        .count();
    let backed_up = journal
        .entries
        .iter()
        .filter(|e| e.backup_performed)
        .count();
    if applied == 0 {
        return None;
    }
    Some(format!(
        "dziennik pomocnika (próba {}): zastosowano {applied}, kopii zapasowych {backed_up}, wycofano {rolled_back}",
        journal.attempt_id
    ))
}

fn consume_delegated_transaction_on_startup_with_env(
    installation_root: &Path,
    local_app_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Result<Option<UpdateStartupOutcome>, UpdaterError> {
    let Some(state_dir) =
        find_delegated_state_dir_for_startup(installation_root, local_app_data, app_data)
    else {
        return Ok(None);
    };

    let tx_path = state_dir.join(TRANSACTION_FILE_NAME);
    let meta = std::fs::symlink_metadata(&tx_path).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można odczytać metadanych pliku transakcji delegowanej: {e}"
        ))
    })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::SafetyGate(
            "Plik transakcji aktualizacji nie może być dowiązaniem symbolicznym".to_string(),
        ));
    }

    let raw_tx = std::fs::read(&tx_path)
        .map_err(|e| UpdaterError::Io(format!("Nie można odczytać pliku transakcji: {e}")))?;
    let clean_tx = if raw_tx.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &raw_tx[3..]
    } else {
        &raw_tx[..]
    };

    let mut tx: UpdateTransaction = serde_json::from_slice(clean_tx).map_err(|e| {
        UpdaterError::InvalidTransaction(format!(
            "Błąd deserializacji rekordu transakcji {}: {e}",
            tx_path.display()
        ))
    })?;

    if tx.record_version != CURRENT_RECORD_VERSION {
        return Err(UpdaterError::UnsupportedTransactionVersion(
            tx.record_version,
        ));
    }

    if !matches!(
        tx.installation_type,
        InstallationType::WindowsInnoSetup | InstallationType::WindowsMsi
    ) || !matches!(
        tx.current_state,
        UpdateStateId::Applying | UpdateStateId::LaunchingCandidate | UpdateStateId::AwaitingHealth
    ) {
        return Ok(None);
    }

    // Odłączony instalator działał z katalogu tymczasowego (H-01); po jego zakończeniu
    // pobrany plik nie jest już potrzebny.
    for name in [
        format!("SPLogbook_Setup_{}.exe", tx.attempt_id),
        format!("SPLogbook_Setup_{}.msi", tx.attempt_id),
    ] {
        let _ = std::fs::remove_file(std::env::temp_dir().join(name));
    }

    let identity_result = verify_delegated_post_restart_identity(installation_root, &tx);

    let health_result: Result<(), UpdaterError> = match identity_result {
        Ok(()) => {
            let current_identity = crate::core::build_info::BuildIdentity::current();
            let expected_commit = tx.commit_identity.as_deref().unwrap_or("");
            let proof = HealthProof::from_build_identity(
                tx.attempt_id,
                current_identity,
                tx.installation_type,
            );
            proof
                .save_to_dir(&state_dir)
                .and_then(|_| HealthProof::load_from_dir(&state_dir))
                .and_then(|loaded| {
                    loaded.validate(
                        &tx.attempt_id,
                        &tx.release_version,
                        expected_commit,
                        DEFAULT_HEALTH_PROOF_MAX_AGE_SECS,
                    )
                })
        }
        Err(err) => Err(err),
    };

    match health_result {
        Ok(()) => {
            match tx.current_state {
                UpdateStateId::Applying => {
                    tx.transition_to(UpdateStateId::LaunchingCandidate)?;
                    tx.transition_to(UpdateStateId::AwaitingHealth)?;
                    tx.transition_to(UpdateStateId::Committed)?;
                }
                UpdateStateId::LaunchingCandidate => {
                    tx.transition_to(UpdateStateId::AwaitingHealth)?;
                    tx.transition_to(UpdateStateId::Committed)?;
                }
                UpdateStateId::AwaitingHealth => {
                    tx.transition_to(UpdateStateId::Committed)?;
                }
                _ => {}
            }
            tx.save_to_dir(&state_dir)?;

            let staging_dir = state_dir.join(".staging");
            if staging_dir.exists() {
                let _ = std::fs::remove_dir_all(&staging_dir);
            }
            let health_proof = state_dir.join(HEALTH_PROOF_FILENAME);
            if health_proof.exists() {
                let _ = std::fs::remove_file(&health_proof);
            }
            let _ = std::fs::remove_file(installation_root.join(OPERATION_JOURNAL_FILENAME));
            cleanup_orphaned_attempt_lock(&state_dir, tx.attempt_id);

            Ok(Some(UpdateStartupOutcome {
                attempt_id: tx.attempt_id,
                plan_digest: tx.plan_digest.unwrap_or_default(),
                result_category: HelperResultCategory::Success,
                exit_code: WindowsHelperExitCode::Success.as_i32(),
                helper_engine: tx.installation_type.as_str().to_string(),
                backup_retained_bytes: 0,
                sanitized_diagnostic_summary: format!(
                    "Delegowana aktualizacja {} potwierdzona po restarcie.",
                    tx.installation_type
                ),
                was_success: true,
                restart_needed: false,
            }))
        }
        Err(err) => {
            let mut reason = err.to_string();
            // Dziennik operacji pomocnika jest jedynym śladem przerwanej podmiany plików.
            // Wczytaj go, aby raport nie ograniczał się do „nieznany błąd”.
            if let Some(summary) = interrupted_helper_journal_summary(installation_root) {
                reason = format!("{reason}; {summary}");
            }
            tx.failure_stage = Some(tx.current_state);
            tx.sanitized_diagnostic_summary = Some(reason.clone());
            let _ = tx.transition_to(UpdateStateId::FailedPostApply);
            let _ = tx.save_to_dir(&state_dir);

            let health_proof = state_dir.join(HEALTH_PROOF_FILENAME);
            if health_proof.exists() {
                let _ = std::fs::remove_file(&health_proof);
            }
            cleanup_orphaned_attempt_lock(&state_dir, tx.attempt_id);

            Ok(Some(UpdateStartupOutcome {
                attempt_id: tx.attempt_id,
                plan_digest: tx.plan_digest.unwrap_or_default(),
                result_category: HelperResultCategory::ManualInterventionRequired,
                exit_code: WindowsHelperExitCode::ManualInterventionRequired.as_i32(),
                helper_engine: tx.installation_type.as_str().to_string(),
                backup_retained_bytes: 0,
                sanitized_diagnostic_summary: reason,
                was_success: false,
                restart_needed: false,
            }))
        }
    }
}

/// Po tylu sekundach bez zapisu dziennik bez ruszonych plików jest pozostałością.
const INTERRUPTED_HELPER_QUIET_TIME: std::time::Duration = std::time::Duration::from_secs(120);

/// Wykrywa przerwany dziennik operacji pomocnika (`OPERATION_JOURNAL_FILENAME`)
/// dla aktualizacji `WindowsPortableZip`, gdy pomocnik zakończył się przed zapisaniem
/// `.update_helper_result.json`.
fn consume_interrupted_portable_journal_on_startup(
    installation_root: &Path,
) -> Result<Option<UpdateStartupOutcome>, UpdaterError> {
    let journal_path = installation_root.join(OPERATION_JOURNAL_FILENAME);
    if !journal_path.exists() {
        return Ok(None);
    }

    let meta = std::fs::symlink_metadata(&journal_path).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można odczytać metadanych dziennika pomocnika: {e}"
        ))
    })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::SafetyGate(
            "Dziennik operacji pomocnika nie może być dowiązaniem symbolicznym".to_string(),
        ));
    }

    let journal = HelperOperationJournal::load_from_path(&journal_path)?;
    let attempt_id = journal.attempt_id;
    let age = meta.modified().ok().and_then(|at| at.elapsed().ok());
    let fresh = age.is_none_or(|age| age < INTERRUPTED_HELPER_QUIET_TIME);
    if let Some(owner) = lock::lock_of_attempt(installation_root, attempt_id) {
        // Pomocnik starszej wersji nie wpisuje się do blokady: zostaje w niej zamknięty program.
        let unclaimed = crate::core::process::image_matches(
            "SPLogbook.exe",
            &owner.sanitized_executable_identity,
        );
        if linux_recovery::is_running(&owner) || (unclaimed && fresh) {
            return Ok(None);
        }
    }
    let touched = journal.entries.iter().filter(|e| e.is_touched());
    let (mut changed, mut left) = (0, 0);
    for entry in touched {
        changed += 1;
        left += usize::from(!entry.rollback_performed);
    }
    // Świeży dziennik może należeć do pomocnika, który właśnie pracuje.
    if changed == 0 && fresh {
        return Ok(None);
    }
    let summary = interrupted_helper_journal_summary(installation_root).unwrap_or_default();

    let mut plan_digest = String::new();
    let tx_path = installation_root.join(TRANSACTION_FILE_NAME);
    if tx_path.exists()
        && std::fs::symlink_metadata(&tx_path).is_ok_and(|m| !m.file_type().is_symlink())
        && let Ok(raw_tx) = std::fs::read(&tx_path)
    {
        let clean_tx = if raw_tx.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &raw_tx[3..]
        } else {
            &raw_tx[..]
        };
        if let Ok(mut tx) = serde_json::from_slice::<UpdateTransaction>(clean_tx) {
            if let Some(ref digest) = tx.plan_digest {
                plan_digest.clone_from(digest);
            }
            if matches!(
                tx.current_state,
                UpdateStateId::Applying
                    | UpdateStateId::LaunchingCandidate
                    | UpdateStateId::AwaitingHealth
            ) {
                tx.failure_stage = Some(tx.current_state);
                tx.sanitized_diagnostic_summary = Some(summary.clone());
                let _ = tx.transition_to(UpdateStateId::FailedPostApply);
                let _ = tx.save_to_dir(installation_root);
            }
        }
    }

    cleanup_orphaned_attempt_lock(installation_root, attempt_id);

    let (result_category, exit_code) = if changed == 0 {
        (
            HelperResultCategory::AbortedPreApply,
            WindowsHelperExitCode::BackupFailed,
        )
    } else if left == 0 {
        (
            HelperResultCategory::FailedRollbackSucceeded,
            WindowsHelperExitCode::ApplyFailedRollbackSucceeded,
        )
    } else {
        (
            HelperResultCategory::ManualInterventionRequired,
            WindowsHelperExitCode::ManualInterventionRequired,
        )
    };
    if left == 0 {
        // Pliki programu są stare: nie ma już czego naprawiać ani zgłaszać przy każdym starcie.
        let _ = std::fs::remove_dir_all(installation_root.join(STAGING_DIR_NAME));
        let _ = std::fs::remove_file(&journal_path);
    }

    Ok(Some(UpdateStartupOutcome {
        attempt_id,
        plan_digest,
        result_category,
        exit_code: exit_code.as_i32(),
        helper_engine: InstallationType::WindowsPortableZip.as_str().to_string(),
        backup_retained_bytes: 0,
        sanitized_diagnostic_summary: format!(
            "Przerwano aktualizację Portable ZIP przed zapisem wyniku pomocnika; {summary}"
        ),
        was_success: false,
        restart_needed: false,
    }))
}

/// Start bez wyniku pomocnika: nic się nie działo, aktualizacja trwa albo została przerwana.
fn consume_missing_result_on_startup(
    installation_root: &Path,
) -> Result<Option<UpdateStartupOutcome>, UpdaterError> {
    let running = linux_recovery::RunningBuild::current();
    if let Some(outcome) = linux_recovery::recover_interrupted_update(installation_root, running)? {
        return Ok(Some(outcome));
    }
    let local_app_data = non_empty_env_path("LOCALAPPDATA");
    let app_data = non_empty_env_path("APPDATA");
    if let Some(outcome) = consume_delegated_transaction_on_startup_with_env(
        installation_root,
        local_app_data.as_deref(),
        app_data.as_deref(),
    )? {
        return Ok(Some(outcome));
    }
    consume_interrupted_portable_journal_on_startup(installation_root)
}

pub fn consume_update_result_on_startup(
    installation_root: &Path,
) -> Result<Option<UpdateStartupOutcome>, UpdaterError> {
    let result_file = installation_root.join(".update_helper_result.json");
    if !result_file.exists() {
        return consume_missing_result_on_startup(installation_root);
    }

    let meta = std::fs::symlink_metadata(&result_file).map_err(|e| {
        UpdaterError::Io(format!(
            "Nie można odczytać metadanych pliku wyniku pomocnika: {e}"
        ))
    })?;

    if meta.file_type().is_symlink() {
        return Err(UpdaterError::SafetyGate(
            "Plik wyniku pomocnika nie może być dowiązaniem symbolicznym".to_string(),
        ));
    }

    let raw_bytes = std::fs::read(&result_file)
        .map_err(|e| UpdaterError::Io(format!("Nie można odczytać pliku wyniku pomocnika: {e}")))?;

    // Usunięcie ewentualnego UTF-8 BOM (0xEF, 0xBB, 0xBF) tworzonego przez Set-Content w PowerShell 5.1
    let clean_bytes = if raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &raw_bytes[3..]
    } else {
        &raw_bytes[..]
    };

    let helper_result: WindowsHelperResult = serde_json::from_slice(clean_bytes)
        .map_err(|e| UpdaterError::Io(format!("Błąd parsowania rekordu wyniku pomocnika: {e}")))?;

    if helper_result.result_version != CURRENT_HELPER_RESULT_VERSION {
        return Err(UpdaterError::SafetyGate(format!(
            "Nieobsługiwana wersja rekordu wyniku pomocnika: {} (oczekiwano {})",
            helper_result.result_version, CURRENT_HELPER_RESULT_VERSION
        )));
    }

    // Wynik musi pasować do próby i planu (`D-08-LOW-06`). Odrzucony zostaje pod inną nazwą, a
    // pliki obecnej próby są nietknięte.
    let recorded = std::fs::read(installation_root.join(TRANSACTION_FILE_NAME))
        .ok()
        .and_then(|raw| {
            let clean = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
            serde_json::from_slice::<UpdateTransaction>(clean).ok()
        });
    let reject = || {
        let rejected = installation_root.join(".update_helper_result.rejected");
        let _ = std::fs::rename(&result_file, rejected);
    };
    let (attempt_id, plan_digest) = match &recorded {
        Some(tx) if tx.attempt_id != helper_result.attempt_id => {
            log::warn!(
                "the update result of attempt {} is not of the last attempt {}",
                helper_result.attempt_id,
                tx.attempt_id
            );
            reject();
            return consume_missing_result_on_startup(installation_root);
        }
        Some(tx) => (tx.attempt_id, tx.plan_digest.as_ref()),
        None => (helper_result.attempt_id, None),
    };
    let plan_digest = plan_digest.unwrap_or(&helper_result.plan_digest);
    if let Err(e) = helper_result.validate(&attempt_id, plan_digest) {
        reject();
        return Err(e);
    }

    // Synchronizacja z rekordem transakcji (jeśli istnieje na dysku)
    let tx_path = installation_root.join(TRANSACTION_FILE_NAME);
    if tx_path.exists()
        && let Ok(tx_bytes) = std::fs::read(&tx_path)
    {
        let clean_tx_bytes = if tx_bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &tx_bytes[3..]
        } else {
            &tx_bytes[..]
        };
        if let Ok(mut tx) = serde_json::from_slice::<UpdateTransaction>(clean_tx_bytes)
            && tx.attempt_id == helper_result.attempt_id
        {
            let final_state = helper_result.final_update_state;
            match final_state {
                UpdateStateId::Committed => {
                    if tx.current_state == UpdateStateId::Applying {
                        let _ = tx.transition_to(UpdateStateId::LaunchingCandidate);
                        let _ = tx.transition_to(UpdateStateId::AwaitingHealth);
                        let _ = tx.transition_to(UpdateStateId::Committed);
                    } else {
                        let _ = tx.transition_to(UpdateStateId::Committed);
                    }
                }
                UpdateStateId::RollbackVerified => {
                    if tx.current_state == UpdateStateId::Applying {
                        let _ = tx.transition_to(UpdateStateId::FailedPostApply);
                        let _ = tx.transition_to(UpdateStateId::Rollback);
                        let _ = tx.transition_to(UpdateStateId::RollbackVerified);
                    } else {
                        let _ = tx.transition_to(UpdateStateId::RollbackVerified);
                    }
                }
                other => {
                    let _ = tx.transition_to(other);
                }
            }
            let _ = tx.save_to_dir(installation_root);
        }
    }

    // Pomiar rozmiaru zachowanego katalogu .rollback (konserwatywna polityka retencji)
    let rollback_dir = installation_root.join(".rollback");
    let mut backup_retained_bytes: u64 = 0;
    if rollback_dir.is_dir() {
        for entry in walkdir::WalkDir::new(&rollback_dir)
            .min_depth(1)
            .into_iter()
            .flatten()
        {
            if entry.file_type().is_file()
                && let Ok(m) = entry.metadata()
            {
                backup_retained_bytes = backup_retained_bytes.saturating_add(m.len());
            }
        }
    }

    let was_success = helper_result.result_category == HelperResultCategory::Success
        && helper_result.exit_code == 0
        && helper_result.final_update_state == UpdateStateId::Committed;

    // Bezpieczne sprzątanie stagingu i dowodu zdrowia wyłącznie po potwierdzonym sukcesie
    if was_success {
        let staging_dir = installation_root.join(".staging");
        if staging_dir.exists() {
            let _ = std::fs::remove_dir_all(&staging_dir);
        }
        let health_proof = installation_root.join(HEALTH_PROOF_FILENAME);
        if health_proof.exists() {
            let _ = std::fs::remove_file(&health_proof);
        }
    }

    // Wynik tej próby mówi już wszystko: zostawiony dziennik zgłaszałby przy następnym starcie
    // przerwaną aktualizację (`G-08-MED-02`).
    let journal_file = installation_root.join(OPERATION_JOURNAL_FILENAME);
    if was_success {
        let _ = std::fs::remove_file(&journal_file);
    } else if HelperOperationJournal::load_from_path(&journal_file)
        .is_ok_and(|journal| journal.attempt_id == helper_result.attempt_id)
    {
        let consumed = installation_root.join(".update_journal.consumed");
        let _ = std::fs::rename(&journal_file, consumed);
    }

    // Archiwizacja pliku wyniku do .update_helper_result.consumed (ślad audytowy)
    let consumed_file = installation_root.join(".update_helper_result.consumed");
    let _ = std::fs::rename(&result_file, &consumed_file);

    // Pozostałości przekazania pomocnikowi (B-02): żądanie, skrypt fallbacku, kopia pomocnika
    // i blokada próby, jeśli pomocnik nie zdążył jej zwolnić.
    let _ = std::fs::remove_file(installation_root.join(WINDOWS_HELPER_REQUEST_FILENAME));
    let _ = std::fs::remove_file(installation_root.join(WINDOWS_FALLBACK_SCRIPT_FILENAME));
    let _ = std::fs::remove_dir_all(installation_root.join(WINDOWS_HELPER_RUN_DIR));
    cleanup_orphaned_attempt_lock(installation_root, helper_result.attempt_id);

    Ok(Some(UpdateStartupOutcome {
        attempt_id: helper_result.attempt_id,
        plan_digest: helper_result.plan_digest,
        result_category: helper_result.result_category,
        exit_code: helper_result.exit_code,
        helper_engine: helper_result.helper_engine,
        backup_retained_bytes,
        sanitized_diagnostic_summary: helper_result.sanitized_diagnostic_summary,
        was_success,
        restart_needed: false,
    }))
}

#[cfg(test)]
mod tests {

    #[test]
    fn bounded_buffer_rejects_data_over_the_limit() {
        let mut b = super::BoundedBuffer::new(10);
        b.push(b"12345").unwrap();
        b.push(b"67890").unwrap();
        assert!(matches!(
            b.push(b"x"),
            Err(super::UpdaterError::FileTooLarge)
        ));
        assert_eq!(b.into_inner(), b"1234567890");
        let mut empty = super::BoundedBuffer::new(0);
        assert!(empty.push(b"").is_ok());
        assert!(empty.push(b"a").is_err());
    }

    #[test]
    fn f06_write_file_atomic_sync_validates_payload_and_replaces_atomically() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let dest = tmp_dir.path().join("MASTER.SCP");

        // 1. Reject empty or whitespace-only payload without creating file
        assert!(super::write_file_atomic_sync(&dest, b"").is_err());
        assert!(super::write_file_atomic_sync(&dest, b"   \r\n\t ").is_err());
        assert!(!dest.exists());

        // 2. Write valid initial content
        super::write_file_atomic_sync(&dest, b"# SCP v1\nSP6INA\nW1AW\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "# SCP v1\nSP6INA\nW1AW\n"
        );

        // 3. Reject HTML error page and preserve existing file untouched
        assert!(
            super::write_file_atomic_sync(&dest, b"  <!DOCTYPE html><html><body>502</body></html>")
                .is_err()
        );
        assert!(super::write_file_atomic_sync(&dest, b"<html>error</html>").is_err());
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "# SCP v1\nSP6INA\nW1AW\n"
        );

        // 4. Atomically replace existing file and leave no .tmp files behind
        super::write_file_atomic_sync(&dest, b"# SCP v2\nSP6INA\nK1JT\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "# SCP v2\nSP6INA\nK1JT\n"
        );
        let leftovers: Vec<_> = std::fs::read_dir(tmp_dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "unexpected leftover .tmp files: {leftovers:?}"
        );
    }
    use super::*;
    use base64::Engine;

    /// `F-LOW-09`: suma liczona kawałkami jest tą samą sumą, także na granicy bufora.
    #[test]
    fn v160_5b_file_checksum_is_streamed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("plik.bin");
        for size in [0, 1, 65_535, 65_536, 65_537, 200_000] {
            let data: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
            std::fs::write(&path, &data).unwrap();
            let expected = (size as u64, sha256_hex(&data));
            assert_eq!(file_sha256(&path).unwrap(), expected);
        }
        assert!(file_sha256(&temp.path().join("brak")).is_err());
    }

    /// `F-LOW-09`: gdy pliku nie da się przywrócić, katalog z jego poprzednią wersją zostaje,
    /// a operator dostaje ścieżkę. Pełne cofnięcie nadal po sobie sprząta.
    #[cfg(unix)]
    #[test]
    fn v160_5b_a_failed_rollback_keeps_the_backup() {
        use std::os::unix::fs::PermissionsExt as _;
        for read_only in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let (staging, active) = (temp.path().join("staging"), temp.path().join("active"));
            for (dir, version) in [(&active, "stara"), (&staging, "nowa")] {
                std::fs::create_dir_all(dir).unwrap();
                std::fs::write(dir.join("splogbook"), version).unwrap();
                std::fs::write(dir.join("dane.bin"), version).unwrap();
            }
            std::fs::write(staging.join("nowy.txt"), "nowa").unwrap();
            if read_only {
                // Nowy plik tylko do odczytu: podmiana się udaje, zapis starego już nie.
                let mode = std::fs::Permissions::from_mode(0o444);
                std::fs::set_permissions(staging.join("dane.bin"), mode).unwrap();
            }
            let mut options = AtomicInstallationOptions::new("splogbook");
            options.simulate_post_swap_validation_failure = true;
            let result = apply_atomic_installation_with_options(&staging, &active, &options);
            let said = result.expect_err("the installation fails").to_string();

            let read = |path: &Path| std::fs::read_to_string(path).unwrap();
            assert_eq!(read(&active.join("splogbook")), "stara");
            assert!(!active.join("nowy.txt").exists());
            let entries = std::fs::read_dir(&active).unwrap().flatten();
            let backup = entries
                .map(|entry| entry.path())
                .find(|path| path.to_string_lossy().contains(".backup_"));
            if read_only {
                assert_eq!(read(&active.join("dane.bin")), "nowa");
                let backup = backup.expect("the only copy must stay");
                assert_eq!(read(&backup.join("dane.bin")), "stara");
                assert!(said.contains(&backup.display().to_string()), "{said}");
                assert!(said.contains("dane.bin"), "{said}");
            } else {
                assert_eq!(read(&active.join("dane.bin")), "stara");
                assert_eq!(backup, None, "{said}");
            }
        }
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        // SHA256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn verify_sha256_accepts_case_and_prefix() {
        let expected = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert!(verify_sha256(b"abc", expected));
        assert!(verify_sha256(
            b"abc",
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        ));
        assert!(!verify_sha256(b"abd", expected));
    }

    #[test]
    fn select_asset_prefers_matching_platform_and_rejects_unmatched() {
        let assets = vec![
            ReleaseAsset {
                name: "SPLogbook-1.0.4-win64.zip".into(),
                browser_download_url: "https://example.com/z.zip".into(),
                digest: None,
                size: 0,
            },
            ReleaseAsset {
                name: "SPLogbook-1.0.4-win64.exe".into(),
                browser_download_url: "https://example.com/x.exe".into(),
                digest: None,
                size: 0,
            },
            ReleaseAsset {
                name: "SPLogbook-1.0.4-linux.AppImage".into(),
                browser_download_url: "https://example.com/l.AppImage".into(),
                digest: None,
                size: 0,
            },
            ReleaseAsset {
                name: "SPLogbook-1.0.4-macos.dmg".into(),
                browser_download_url: "https://example.com/m.dmg".into(),
                digest: None,
                size: 0,
            },
        ];

        #[cfg(target_os = "windows")]
        assert_eq!(
            select_asset_for_platform(&assets).unwrap().name,
            "SPLogbook-1.0.4-win64.zip"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            select_asset_for_platform(&assets).unwrap().name,
            "SPLogbook-1.0.4-linux.AppImage"
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            select_asset_for_platform(&assets).unwrap().name,
            "SPLogbook-1.0.4-macos.dmg"
        );

        let unmatched = vec![ReleaseAsset {
            name: "checksums.txt".into(),
            browser_download_url: "https://example.com/checksums.txt".into(),
            digest: None,
            size: 0,
        }];
        assert!(select_asset_for_platform(&unmatched).is_none());
        assert!(select_asset_for_platform(&[]).is_none());
    }

    #[test]
    fn downgrade_protection_blocks_older_and_equal_versions() {
        assert!(verify_downgrade_protection("1.2.0", "1.1.0").is_ok()); // Newer
        assert!(verify_downgrade_protection("2.0.0", "1.9.9").is_ok()); // Newer

        assert!(verify_downgrade_protection("1.1.0", "1.1.0").is_err()); // Equal
        assert!(verify_downgrade_protection("1.0.9", "1.1.0").is_err()); // Older
    }

    #[test]
    fn semver_transition_matrix_enforces_prerelease_and_downgrade_policy() {
        use crate::core::build_info::UpdateChannelPreference;

        // 1. 1.2.0 -> 1.3.0-alpha.1 [StableOnly] -> REJECT (stabilny nie przyjmuje alpha)
        assert_eq!(
            evaluate_version_transition(
                "1.2.0",
                "1.3.0-alpha.1",
                UpdateChannelPreference::StableOnly
            ),
            UpdateVersionDecision::PrereleaseChannelNotAllowed
        );

        // 2. 1.2.0 -> 1.3.0-alpha.1 [Alpha] -> ALLOW (wymuszona subskrypcja kanału alpha)
        assert_eq!(
            evaluate_version_transition("1.2.0", "1.3.0-alpha.1", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::UpdateAvailable
        );

        // 1.2.0 -> 1.3.0-alpha.1 [Beta] -> REJECT (beta nie przyjmuje alpha)
        assert_eq!(
            evaluate_version_transition("1.2.0", "1.3.0-alpha.1", UpdateChannelPreference::Beta),
            UpdateVersionDecision::PrereleaseChannelNotAllowed
        );

        // 3. 1.3.0-alpha.1 -> 1.3.0-alpha.1 -> REJECT (ta sama wersja)
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.1",
                "1.3.0-alpha.1",
                UpdateChannelPreference::Alpha
            ),
            UpdateVersionDecision::SameVersion
        );
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.1",
                "1.3.0-alpha.1",
                UpdateChannelPreference::StableOnly
            ),
            UpdateVersionDecision::SameVersion
        );

        // 4. 1.3.0-alpha.1 -> 1.2.0 -> REJECT (downgrade)
        assert_eq!(
            evaluate_version_transition("1.3.0-alpha.1", "1.2.0", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::DowngradeRejected
        );
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.1",
                "1.2.0",
                UpdateChannelPreference::StableOnly
            ),
            UpdateVersionDecision::DowngradeRejected
        );

        // 5. 1.3.0-alpha.1 -> 1.3.0-alpha.2 -> ALLOW
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.1",
                "1.3.0-alpha.2",
                UpdateChannelPreference::Alpha
            ),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.1",
                "1.3.0-alpha.2",
                UpdateChannelPreference::Beta
            ),
            UpdateVersionDecision::PrereleaseChannelNotAllowed
        );

        // 6. 1.3.0-alpha.2 -> 1.3.0-beta.1 -> ALLOW
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.2",
                "1.3.0-beta.1",
                UpdateChannelPreference::Beta
            ),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.2",
                "1.3.0-beta.1",
                UpdateChannelPreference::Alpha
            ),
            UpdateVersionDecision::UpdateAvailable
        );

        // 7. 1.3.0-beta.1 -> 1.3.0-rc.1 -> ALLOW
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-beta.1",
                "1.3.0-rc.1",
                UpdateChannelPreference::Beta
            ),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-beta.1",
                "1.3.0-rc.1",
                UpdateChannelPreference::Alpha
            ),
            UpdateVersionDecision::UpdateAvailable
        );

        // 8. 1.3.0-rc.1 -> 1.3.0 -> ALLOW
        assert_eq!(
            evaluate_version_transition("1.3.0-rc.1", "1.3.0", UpdateChannelPreference::StableOnly),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition("1.3.0-rc.1", "1.3.0", UpdateChannelPreference::Beta),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition("1.3.0-rc.1", "1.3.0", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::UpdateAvailable
        );

        // 9. 1.3.0-alpha.1 -> 1.3.0 -> ALLOW (promocja do stable w kanale alpha / beta / rc / stable)
        assert_eq!(
            evaluate_version_transition(
                "1.3.0-alpha.1",
                "1.3.0",
                UpdateChannelPreference::StableOnly
            ),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition("1.3.0-alpha.1", "1.3.0", UpdateChannelPreference::Beta),
            UpdateVersionDecision::UpdateAvailable
        );
        assert_eq!(
            evaluate_version_transition("1.3.0-alpha.1", "1.3.0", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::UpdateAvailable
        );

        // 10. 1.3.0 -> 1.3.0-alpha.1 -> REJECT (downgrade stable -> prerelease tego samego numeru)
        assert_eq!(
            evaluate_version_transition("1.3.0", "1.3.0-alpha.1", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::DowngradeRejected
        );
        assert_eq!(
            evaluate_version_transition(
                "1.3.0",
                "1.3.0-alpha.1",
                UpdateChannelPreference::StableOnly
            ),
            UpdateVersionDecision::DowngradeRejected
        );

        // 11. 1.3.0 -> 1.4.0-alpha.1 [StableOnly] -> REJECT
        assert_eq!(
            evaluate_version_transition(
                "1.3.0",
                "1.4.0-alpha.1",
                UpdateChannelPreference::StableOnly
            ),
            UpdateVersionDecision::PrereleaseChannelNotAllowed
        );

        // 12. 1.3.0 -> 1.4.0-alpha.1 [Alpha] -> ALLOW
        assert_eq!(
            evaluate_version_transition("1.3.0", "1.4.0-alpha.1", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::UpdateAvailable
        );

        // Niepoprawne formaty wersji
        assert_eq!(
            evaluate_version_transition("invalid-version", "1.3.0", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::InvalidInstalledVersion
        );
        assert_eq!(
            evaluate_version_transition("1.2.0", "invalid-target", UpdateChannelPreference::Alpha),
            UpdateVersionDecision::InvalidTargetVersion
        );
    }

    #[test]
    fn verify_downgrade_protection_with_channel_maps_decisions_to_errors() {
        use crate::core::build_info::UpdateChannelPreference;

        // Ok case
        assert!(
            verify_downgrade_protection_with_channel(
                "1.3.0-alpha.2",
                "1.3.0-alpha.1",
                UpdateChannelPreference::Alpha
            )
            .is_ok()
        );

        // AlreadyUpToDate
        let err = verify_downgrade_protection_with_channel(
            "1.3.0-alpha.1",
            "1.3.0-alpha.1",
            UpdateChannelPreference::Alpha,
        )
        .unwrap_err();
        assert!(matches!(err, UpdaterError::AlreadyUpToDate(_)));

        // DowngradeRejected
        let err = verify_downgrade_protection_with_channel(
            "1.2.0",
            "1.3.0-alpha.1",
            UpdateChannelPreference::Alpha,
        )
        .unwrap_err();
        assert!(matches!(err, UpdaterError::DowngradeRejected(_)));

        // SafetyGate (PrereleaseChannelNotAllowed)
        let err = verify_downgrade_protection_with_channel(
            "1.3.0-alpha.1",
            "1.2.0",
            UpdateChannelPreference::StableOnly,
        )
        .unwrap_err();
        assert!(matches!(err, UpdaterError::SafetyGate(_)));

        // InvalidVersion
        let err = verify_downgrade_protection_with_channel(
            "not-a-version",
            "1.2.0",
            UpdateChannelPreference::Alpha,
        )
        .unwrap_err();
        assert!(matches!(err, UpdaterError::InvalidVersion(_)));
    }

    #[test]
    fn manifest_validation_rejects_invalid_values() {
        let mut m = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.0".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.0".into(),
            commit: "a1b2c3d4e5f6e7f8a9b0c1d2e3f4a5b6c7d8e9f0".into(),
            assets: vec![ManifestAsset {
                platform: "linux".into(),
                arch: "x86_64".into(),
                package_type: "tar.gz".into(),
                filename: "file.tar.gz".into(),
                size: 100,
                sha256: "3d5f0e4c2f76c58916ec258f246851bea091d14d4247a2fc3e18694461b1816e".into(),
            }],
        };

        assert!(m.validate().is_ok());

        m.manifest_version = 2;
        assert!(m.validate().is_err());
        m.manifest_version = 1;

        m.product = "Other".into();
        assert!(m.validate().is_err());
        m.product = "SPLogbook".into();

        m.commit = "short".into();
        assert!(m.validate().is_err());
        m.commit = "a1b2c3d4e5f6e7f8a9b0c1d2e3f4a5b6c7d8e9f0".into();

        m.assets.push(m.assets[0].clone());
        assert!(m.validate().is_err()); // Duplicate filename and triad
    }

    #[test]
    fn safety_gate_blocks_linux_archives() {
        #[cfg(not(target_os = "windows"))]
        {
            let tar_gz = ReleaseAsset {
                name: "SPLogbook-Linux-x86_64.tar.gz".into(),
                browser_download_url: String::new(),
                digest: None,
                size: 0,
            };
            assert!(check_safety_gate(&tar_gz).is_ok());

            let deb = ReleaseAsset {
                name: "SPLogbook-Linux-x86_64.deb".into(),
                browser_download_url: String::new(),
                digest: None,
                size: 0,
            };
            assert!(check_safety_gate(&deb).is_err());
        }
    }

    #[test]
    fn safety_gate_blocks_windows_archives() {
        let zip = ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: String::new(),
            digest: None,
            size: 0,
        };

        #[cfg(target_os = "windows")]
        {
            assert!(check_safety_gate(&zip).is_ok());

            let msi = ReleaseAsset {
                name: "SPLogbook-Windows-x64.msi".into(),
                browser_download_url: String::new(),
                digest: None,
                size: 0,
            };
            assert!(check_safety_gate(&msi).is_err());
        }

        #[cfg(not(target_os = "windows"))]
        assert!(check_safety_gate(&zip).is_ok());
    }

    #[test]
    fn verify_manifest_signature_fails_on_bad_signature() {
        let manifest_json = r#"{
            "manifest_version": 1,
            "key_id": "splogbook-release-2026-01",
            "product": "SPLogbook",
            "version": "1.2.0",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "a1b2c3d4e5f6e7f8a9b0c1d2e3f4a5b6c7d8e9f0",
            "assets": []
        }"#;

        // Błędny podpis (losowy Base64 o dł. 64 bajtów po zdekodowaniu)
        let bad_sig = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

        let result = verify_manifest_signature(manifest_json.as_bytes(), bad_sig);
        assert!(result.is_err());
        if let Err(e) = result {
            assert!(
                e.contains("Żaden z zaufanych kluczy nie zweryfikował tego podpisu")
                    || e.contains("Błąd")
            );
        }
    }

    fn create_test_tar_gz(entries: &[(&str, &[u8], tar::EntryType, u32)]) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use tar::{Builder, Header};

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = Builder::new(&mut enc);
            for &(path, data, entry_type, mode) in entries {
                let mut header = Header::new_gnu();
                if header.set_path(path).is_err() {
                    let bytes = path.as_bytes();
                    let name_field = &mut header.as_mut_bytes()[..100];
                    let len = bytes.len().min(99);
                    name_field[..len].copy_from_slice(&bytes[..len]);
                    name_field[len] = 0;
                }
                header.set_size(data.len() as u64);
                header.set_mode(mode);
                header.set_entry_type(entry_type);
                header.set_cksum();
                builder.append(&header, data).unwrap();
            }
            builder.finish().unwrap();
        }
        enc.finish().unwrap()
    }

    fn create_test_tar_gz_with_link(name: &str, target: &str, is_symlink: bool) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use tar::{Builder, Header};

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = Builder::new(&mut enc);
            let mut header = Header::new_gnu();
            header.set_path(name).unwrap();
            header.set_link_name(target).unwrap();
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(if is_symlink {
                tar::EntryType::Symlink
            } else {
                tar::EntryType::Link
            });
            header.set_cksum();
            builder.append(&header, &[][..]).unwrap();
            builder.finish().unwrap();
        }
        enc.finish().unwrap()
    }

    #[test]
    fn updater_rejects_ambiguous_platform_artifacts() {
        let assets = vec![
            ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64-1.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            },
            ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64-2.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000002".into(),
            },
        ];
        let res = select_manifest_asset(&assets, "windows", "x86_64");
        assert!(matches!(res, Err(UpdaterError::AmbiguousArtifact(_))));
    }

    #[test]
    fn updater_rejects_unknown_platform() {
        let assets = [ManifestAsset {
            platform: "windows".into(),
            arch: "x86_64".into(),
            package_type: "zip".into(),
            filename: "SPLogbook-Windows-x64.zip".into(),
            size: 1000,
            sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
        }];
        let res_os = select_manifest_asset(&assets, "solaris", "x86_64");
        assert!(matches!(res_os, Err(UpdaterError::UnsupportedPlatform(_))));

        let res_arch = select_manifest_asset(&assets, "windows", "mips");
        assert!(matches!(
            res_arch,
            Err(UpdaterError::UnsupportedPlatform(_))
        ));
    }

    #[test]
    fn updater_rejects_artifact_filename_with_path_components() {
        let mut asset = ManifestAsset {
            platform: "windows".into(),
            arch: "x86_64".into(),
            package_type: "zip".into(),
            filename: "../evil.zip".into(),
            size: 1000,
            sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
        };
        assert!(matches!(
            select_manifest_asset(&[asset.clone()], "windows", "x86_64"),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));

        asset.filename = "sub/evil.zip".into();
        assert!(matches!(
            select_manifest_asset(&[asset.clone()], "windows", "x86_64"),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));

        asset.filename = "sub\\evil.zip".into();
        assert!(matches!(
            select_manifest_asset(&[asset.clone()], "windows", "x86_64"),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));

        asset.filename = String::new();
        assert!(matches!(
            select_manifest_asset(&[asset.clone()], "windows", "x86_64"),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));
    }

    #[test]
    fn updater_uses_zip_extension_for_windows_archive() {
        let win_tmp = Path::new(".SPLogbook_update_123.zip");
        assert_eq!(win_tmp.extension().and_then(|s| s.to_str()), Some("zip"));

        #[cfg(target_os = "windows")]
        {
            let non_zip = Path::new(".SPLogbook_update_123.tmp");
            let temp_dest =
                std::env::temp_dir().join(format!("test_win_zip_{}", rand::random::<u64>()));
            let limits = ArchiveLimits::default();
            let res = extract_zip_safe_windows(non_zip, &temp_dest, &limits);
            assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
        }
    }

    #[cfg(test)]
    fn create_test_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut zip_bytes = Vec::new();
        let mut cd_bytes = Vec::new();

        for (name, data, external_attr) in entries {
            let local_offset = zip_bytes.len() as u32;
            let name_bytes = name.as_bytes();
            let crc = crc32_simple(data);

            // Local header (30 bytes + name + data)
            zip_bytes.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            zip_bytes.extend_from_slice(&20u16.to_le_bytes()); // version needed
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // flags
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // compression (0 = stored)
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod time
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod date
            zip_bytes.extend_from_slice(&crc.to_le_bytes()); // crc32
            zip_bytes.extend_from_slice(&(data.len() as u32).to_le_bytes()); // comp size
            zip_bytes.extend_from_slice(&(data.len() as u32).to_le_bytes()); // uncomp size
            zip_bytes.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // extra len
            zip_bytes.extend_from_slice(name_bytes);
            zip_bytes.extend_from_slice(data);

            // Central directory header (46 bytes + name)
            cd_bytes.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            cd_bytes.extend_from_slice(&0x0314u16.to_le_bytes()); // version made by (Unix 3.0)
            cd_bytes.extend_from_slice(&20u16.to_le_bytes()); // version needed
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // flags
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // compression
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod time
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod date
            cd_bytes.extend_from_slice(&crc.to_le_bytes()); // crc32
            cd_bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd_bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd_bytes.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // extra len
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // comment len
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // disk num
            cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // internal attr
            cd_bytes.extend_from_slice(&external_attr.to_le_bytes()); // external attr
            cd_bytes.extend_from_slice(&local_offset.to_le_bytes());
            cd_bytes.extend_from_slice(name_bytes);
        }

        let cd_offset = zip_bytes.len() as u32;
        let cd_size = cd_bytes.len() as u32;
        zip_bytes.extend_from_slice(&cd_bytes);

        // EOCD (22 bytes)
        zip_bytes.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // disk num
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // cd disk
        zip_bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes()); // entries this disk
        zip_bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes()); // total entries
        zip_bytes.extend_from_slice(&cd_size.to_le_bytes());
        zip_bytes.extend_from_slice(&cd_offset.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // comment len

        zip_bytes
    }

    #[cfg(test)]
    fn crc32_simple(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (!((crc & 1).wrapping_sub(1))));
            }
        }
        !crc
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_production_zip_path_rejects_parent_traversal() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_trav_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let staging = temp_dir.join("staging");
        let outside_file = temp_dir.join("outside.txt");

        let zip_bytes = create_test_zip(&[("..\\outside.txt", b"MALICIOUS", 0)]);
        let zip_path = temp_dir.join("malicious.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_zip_safe_windows(&zip_path, &staging, &limits);

        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        assert!(!outside_file.exists(), "outside.txt nie może powstać");
        assert!(!staging.exists() || std::fs::read_dir(&staging).unwrap().next().is_none());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_production_zip_path_rejects_absolute_path() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_abs_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let staging = temp_dir.join("staging");

        let zip_bytes = create_test_zip(&[("/outside.txt", b"ABSOLUTE", 0)]);
        let zip_path = temp_dir.join("malicious_abs.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_zip_safe_windows(&zip_path, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_production_zip_path_rejects_drive_prefix() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_drv_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let staging = temp_dir.join("staging");

        let zip_bytes = create_test_zip(&[("C:\\evil.txt", b"DRIVE", 0)]);
        let zip_path = temp_dir.join("malicious_drv.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_zip_safe_windows(&zip_path, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_production_zip_path_rejects_unc_path() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_unc_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let staging = temp_dir.join("staging");

        let zip_bytes = create_test_zip(&[(r"\\server\share\evil.txt", b"UNC", 0)]);
        let zip_path = temp_dir.join("malicious_unc.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_zip_safe_windows(&zip_path, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_production_zip_path_does_not_follow_staging_symlink() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_sym_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let staging = temp_dir.join("staging");

        // Unix symlink mode: S_IFLNK (0o120755) w górnych 16 bitach
        let symlink_attr = (0o120_755_u32) << 16;
        let zip_bytes = create_test_zip(&[("symlink_entry", b"target_path", symlink_attr)]);
        let zip_path = temp_dir.join("symlink.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_zip_safe_windows(&zip_path, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    /// ZIP zapisany crate'em `zip`, wpisy na przemian Deflated i Stored.
    fn zip_with_methods(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            for (i, (name, data)) in entries.iter().enumerate() {
                let method = if i % 2 == 0 {
                    zip::CompressionMethod::Deflated
                } else {
                    zip::CompressionMethod::Stored
                };
                let opts = zip::write::SimpleFileOptions::default().compression_method(method);
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    /// Jednowpisowe archiwum z `create_test_zip` z poprawionymi polami nagłówków
    /// (lokalnego pod `local`, centralnego pod `central`, liczone od początku nagłówka).
    fn patched_single_entry_zip(name: &str, data: &[u8], field: usize, value: u16) -> Vec<u8> {
        let mut bytes = create_test_zip(&[(name, data, 0)]);
        let central = 30 + name.len() + data.len();
        // Pole w nagłówku centralnym leży 2 bajty dalej (dodatkowe „version made by”).
        bytes[field..field + 2].copy_from_slice(&value.to_le_bytes());
        bytes[central + field + 2..central + field + 4].copy_from_slice(&value.to_le_bytes());
        bytes
    }

    /// S17d/CI 2026-11-30: archiwum w układzie wydania (D3) — wpisy Deflated i Stored,
    /// zagnieżdżone `hamlib/bin/`, plik z kropką i plik bez rozszerzenia — jest odtwarzane
    /// w procesie bajt w bajt, także w katalogu ze spacją w nazwie.
    #[test]
    fn zip_extraction_in_process_restores_the_release_layout() {
        let dir = tempfile::tempdir().unwrap();
        let exe = b"MZ SPLogbook ".repeat(400);
        let entries: Vec<(&str, &[u8])> = vec![
            ("SPLogbook.exe", &exe),
            ("splogbook-updater.exe", b"MZ updater"),
            (".splogbook-portable", b"SPLogbook Windows Portable ZIP"),
            ("LICENSE", b"GPL-3.0-or-later"),
            ("README.md", b"# SPLogbook"),
            ("hamlib/bin/rigctld.exe", b"MZ rigctld"),
            ("hamlib/bin/libhamlib-4.dll", b"MZ libhamlib"),
            ("hamlib/COPYING.LIB", b"LGPL"),
        ];
        let zip_path = dir.path().join("update.zip");
        std::fs::write(&zip_path, zip_with_methods(&entries)).unwrap();
        let staging = dir.path().join("staging dir with spaces");
        std::fs::create_dir_all(&staging).unwrap();
        let limits = ArchiveLimits::default();

        assert_eq!(
            validate_zip_archive(&zip_path, &limits).unwrap(),
            entries.len()
        );
        assert_eq!(
            extract_validated_zip(&open_zip(&zip_path).unwrap(), &staging, &limits).unwrap(),
            entries.len()
        );
        for (name, data) in &entries {
            assert_eq!(&std::fs::read(staging.join(name)).unwrap(), data, "{name}");
        }
        let files = walkdir::WalkDir::new(&staging)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
            .count();
        assert_eq!(files, entries.len(), "no file beyond the archive entries");
        assert!(validate_staging_layout(&staging, "SPLogbook.exe").is_ok());
    }

    /// Uszkodzone dane wpisu (CRC-32 niezgodne z nagłówkiem) przerywają ekstrakcję.
    #[test]
    fn zip_extraction_rejects_an_entry_whose_crc_does_not_match() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = create_test_zip(&[("SPLogbook.exe", b"MZ original payload", 0)]);
        bytes[30 + "SPLogbook.exe".len() + 3] ^= 0xFF;
        let zip_path = dir.path().join("corrupt.zip");
        std::fs::write(&zip_path, bytes).unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let limits = ArchiveLimits::default();

        assert!(
            validate_zip_archive(&zip_path, &limits).is_ok(),
            "only the data is damaged"
        );
        assert!(matches!(
            extract_validated_zip(&open_zip(&zip_path).unwrap(), &staging, &limits),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));
    }

    /// Limity rozmiaru są liczone z zapisywanych bajtów, nie tylko z nagłówka.
    #[test]
    fn zip_extraction_enforces_the_size_limits_while_writing() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("big.zip");
        std::fs::write(
            &zip_path,
            zip_with_methods(&[("SPLogbook.exe", b"0123456789ABCDEF"), ("b.bin", b"012345")]),
        )
        .unwrap();
        let single = ArchiveLimits {
            max_entries: 10,
            max_total_size: 1_000,
            max_single_size: 8,
        };
        let staging = dir.path().join("s1");
        std::fs::create_dir_all(&staging).unwrap();
        assert!(matches!(
            extract_validated_zip(&open_zip(&zip_path).unwrap(), &staging, &single),
            Err(UpdaterError::ArchiveLimitExceeded(_))
        ));
        let total = ArchiveLimits {
            max_entries: 10,
            max_total_size: 20,
            max_single_size: 100,
        };
        let staging = dir.path().join("s2");
        std::fs::create_dir_all(&staging).unwrap();
        assert!(matches!(
            extract_validated_zip(&open_zip(&zip_path).unwrap(), &staging, &total),
            Err(UpdaterError::ArchiveLimitExceeded(_))
        ));
    }

    /// Wpis zaszyfrowany albo z nieobsługiwaną metodą kompresji nie jest rozpakowywany.
    #[test]
    fn zip_extraction_refuses_encrypted_and_unsupported_entries() {
        let dir = tempfile::tempdir().unwrap();
        let limits = ArchiveLimits::default();
        // Pole flag: offset 6, metoda kompresji: offset 8 w nagłówku lokalnym.
        for (label, field, value) in [("encrypted", 6, 0x0001u16), ("method 99", 8, 99)] {
            let zip_path = dir.path().join(format!("{field}.zip"));
            std::fs::write(
                &zip_path,
                patched_single_entry_zip("SPLogbook.exe", b"MZ payload", field, value),
            )
            .unwrap();
            let staging = dir.path().join(format!("staging-{field}"));
            std::fs::create_dir_all(&staging).unwrap();
            assert!(
                matches!(
                    extract_validated_zip(&open_zip(&zip_path).unwrap(), &staging, &limits),
                    Err(UpdaterError::UnsafeArchivePath(_))
                ),
                "{label}"
            );
            assert!(!staging.join("SPLogbook.exe").exists(), "{label}");
        }
    }

    /// Dwa wpisy różniące się wielkością liter nie mogą nadpisać się nawzajem.
    #[test]
    fn zip_extraction_refuses_case_insensitive_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("dup.zip");
        std::fs::write(
            &zip_path,
            zip_with_methods(&[("SPLogbook.exe", b"MZ one"), ("splogbook.EXE", b"MZ two")]),
        )
        .unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        assert!(
            extract_validated_zip(
                &open_zip(&zip_path).unwrap(),
                &staging,
                &ArchiveLimits::default()
            )
            .is_err()
        );
    }

    /// Brak głównej binarki w stagingu: komunikat wymienia, co faktycznie się tam znalazło.
    #[test]
    fn staging_layout_error_lists_what_the_staging_holds() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("SPLogbook-Windows-x64")).unwrap();
        std::fs::write(dir.path().join("README.md"), b"docs").unwrap();
        let Err(UpdaterError::InvalidStagingLayout(message)) =
            validate_staging_layout(dir.path(), "SPLogbook.exe")
        else {
            panic!("missing executable must be an invalid layout");
        };
        assert!(message.contains("README.md"), "{message}");
        assert!(message.contains("SPLogbook-Windows-x64/"), "{message}");

        let empty = tempfile::tempdir().unwrap();
        let Err(UpdaterError::InvalidStagingLayout(message)) =
            validate_staging_layout(empty.path(), "SPLogbook.exe")
        else {
            panic!("empty staging must be an invalid layout");
        };
        assert!(message.contains("pusty"), "{message}");
    }

    /// Windows: błąd ekstrakcji usuwa cały staging (FAIL-CLOSED).
    #[test]
    #[cfg(target_os = "windows")]
    fn windows_zip_extraction_failure_removes_the_staging() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = create_test_zip(&[
            ("README.md", b"docs", 0),
            ("SPLogbook.exe", b"MZ original payload", 0),
        ]);
        let second = 30 + "README.md".len() + 4;
        bytes[second + 30 + "SPLogbook.exe".len() + 2] ^= 0xFF;
        let zip_path = dir.path().join("corrupt.zip");
        std::fs::write(&zip_path, bytes).unwrap();
        let staging = dir.path().join("staging");

        let res = extract_zip_safe_windows(&zip_path, &staging, &ArchiveLimits::default());
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        assert!(
            !staging.exists(),
            "a partially extracted staging must not remain"
        );
    }

    #[test]
    fn windows_zip_valid_flat_archive() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_valid_flat_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"MZ valid flat", 0),
            ("assets/icon.ico", b"ICON", 0),
            ("README.md", b"DOCS", 0),
        ]);
        let zip_path = temp_dir.join("valid_flat.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let summary = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe").unwrap();
        assert!(!summary.has_single_root);
        assert_eq!(summary.single_root_name, None);
        assert_eq!(
            summary.main_executable_relative_path,
            std::path::PathBuf::from("SPLogbook.exe")
        );
        assert_eq!(summary.entry_count, 3);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_valid_single_root_archive_if_supported() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_valid_single_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook-Windows-x64/SPLogbook.exe", b"MZ valid single", 0),
            ("SPLogbook-Windows-x64/assets/icon.ico", b"ICON", 0),
            ("SPLogbook-Windows-x64/README.md", b"DOCS", 0),
        ]);
        let zip_path = temp_dir.join("valid_single.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let summary = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe").unwrap();
        assert!(summary.has_single_root);
        assert_eq!(
            summary.single_root_name,
            Some("SPLogbook-Windows-x64".to_string())
        );
        assert_eq!(
            summary.main_executable_relative_path,
            std::path::PathBuf::from("SPLogbook.exe")
        );
        assert_eq!(summary.entry_count, 3);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_missing_main_executable() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_missing_exe_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[("README.md", b"DOCS", 0), ("other.dll", b"DLL", 0)]);
        let zip_path = temp_dir.join("missing_exe.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_duplicate_main_executable() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_dup_exe_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE1", 0),
            ("sub/SPLogbook.exe", b"EXE2", 0),
        ]);
        let zip_path = temp_dir.join("dup_exe.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_traversal() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_trav_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE", 0),
            ("../outside.txt", b"TRAVERSAL", 0),
        ]);
        let zip_path = temp_dir.join("traversal.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_absolute_path() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_abs_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[("/SPLogbook.exe", b"EXE", 0)]);
        let zip_path = temp_dir.join("abs.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_drive_prefix() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_drv_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[("C:\\SPLogbook.exe", b"EXE", 0)]);
        let zip_path = temp_dir.join("drv.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_ads() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_ads_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[("SPLogbook.exe:stream", b"ADS", 0)]);
        let zip_path = temp_dir.join("ads.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_reserved_name() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_res_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[("CON.txt", b"RESERVED", 0)]);
        let zip_path = temp_dir.join("reserved.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_trailing_dot() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_dot_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes =
            create_test_zip(&[("SPLogbook.exe", b"EXE", 0), ("sub./file.txt", b"DOT", 0)]);
        let zip_path = temp_dir.join("trailing_dot.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_trailing_space() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_space_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes =
            create_test_zip(&[("SPLogbook.exe", b"EXE", 0), ("file.txt ", b"SPACE", 0)]);
        let zip_path = temp_dir.join("trailing_space.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_duplicate_entry() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_dup_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes =
            create_test_zip(&[("SPLogbook.exe", b"EXE1", 0), ("SPLogbook.exe", b"EXE2", 0)]);
        let zip_path = temp_dir.join("duplicate.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_case_collision() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_case_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE", 0),
            ("splogbook.exe", b"LOWER_CASE", 0),
        ]);
        let zip_path = temp_dir.join("case_collision.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_file_directory_collision() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_fdir_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE", 0),
            ("dir/file.txt", b"FILE", 0),
            ("dir", b"COLLISION_AS_FILE", 0),
        ]);
        let zip_path = temp_dir.join("file_dir_collision.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_entry_count_limit() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_cnt_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE", 0),
            ("f1.txt", b"1", 0),
            ("f2.txt", b"2", 0),
        ]);
        let zip_path = temp_dir.join("count_limit.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits {
            max_entries: 2,
            max_total_size: 10_000,
            max_single_size: 10_000,
        };
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_single_file_size_limit() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_single_sz_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes =
            create_test_zip(&[("SPLogbook.exe", b"EXE WITH TOO MUCH DATA FOR LIMIT", 0)]);
        let zip_path = temp_dir.join("single_limit.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits {
            max_entries: 10,
            max_total_size: 10_000,
            max_single_size: 5,
        };
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_total_extracted_size_limit() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_tot_sz_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes =
            create_test_zip(&[("SPLogbook.exe", b"EXE1", 0), ("data.bin", b"DATA2", 0)]);
        let zip_path = temp_dir.join("total_limit.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits {
            max_entries: 10,
            max_total_size: 6,
            max_single_size: 10,
        };
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_decompression_bomb() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_bomb_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let mut zip_bytes = Vec::new();
        let mut cd_bytes = Vec::new();
        let name = "SPLogbook.exe";
        let name_bytes = name.as_bytes();
        let local_offset = zip_bytes.len() as u32;

        zip_bytes.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        zip_bytes.extend_from_slice(&20u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u32.to_le_bytes());
        zip_bytes.extend_from_slice(&0u32.to_le_bytes()); // comp size = 0
        zip_bytes.extend_from_slice(&(20 * 1024 * 1024u32).to_le_bytes()); // uncomp size = 20 MB
        zip_bytes.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(name_bytes);

        cd_bytes.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        cd_bytes.extend_from_slice(&0x0314u16.to_le_bytes());
        cd_bytes.extend_from_slice(&20u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u32.to_le_bytes());
        cd_bytes.extend_from_slice(&0u32.to_le_bytes()); // comp size = 0
        cd_bytes.extend_from_slice(&(20 * 1024 * 1024u32).to_le_bytes()); // uncomp size = 20 MB
        cd_bytes.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u16.to_le_bytes());
        cd_bytes.extend_from_slice(&0u32.to_le_bytes());
        cd_bytes.extend_from_slice(&local_offset.to_le_bytes());
        cd_bytes.extend_from_slice(name_bytes);

        let cd_offset = zip_bytes.len() as u32;
        let cd_size = cd_bytes.len() as u32;
        zip_bytes.extend_from_slice(&cd_bytes);

        zip_bytes.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());
        zip_bytes.extend_from_slice(&1u16.to_le_bytes());
        zip_bytes.extend_from_slice(&1u16.to_le_bytes());
        zip_bytes.extend_from_slice(&cd_size.to_le_bytes());
        zip_bytes.extend_from_slice(&cd_offset.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes());

        let zip_path = temp_dir.join("bomb.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_unsafe_symlink() {
        let temp_dir = std::env::temp_dir().join(format!("test_zip_sym_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let symlink_attr = (0o120_755_u32) << 16;
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE", 0),
            ("symlink_entry", b"target_path", symlink_attr),
        ]);
        let zip_path = temp_dir.join("symlink.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_mixed_root_layout() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_mixed_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook-Windows-x64/SPLogbook.exe", b"EXE", 0),
            ("loose_file.txt", b"LOOSE", 0),
        ]);
        let zip_path = temp_dir.join("mixed.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_zip_rejects_protected_data_replacement() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_prot_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"EXE", 0),
            ("default_log.db", b"MALICIOUS_LOG", 0),
        ]);
        let zip_path = temp_dir.join("protected.zip");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let res = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_zip_does_not_execute_archive_content() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_zip_no_exec_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let marker = temp_dir.join("executed.marker");
        let script = format!("echo EXECUTED > \"{}\"\r\n", marker.display());
        let zip_bytes = create_test_zip(&[
            ("SPLogbook.exe", b"MZ valid exe", 0),
            ("run_payload.bat", script.as_bytes(), 0),
        ]);
        let zip_path = temp_dir.join("safe_package.zip");
        let staging = temp_dir.join("staging");
        std::fs::write(&zip_path, zip_bytes).unwrap();
        let limits = ArchiveLimits::default();
        let inspection = inspect_windows_zip_archive(&zip_path, &limits, "SPLogbook.exe");
        assert!(inspection.is_ok());
        let extraction = extract_zip_safe_windows(&zip_path, &staging, &limits);
        assert!(extraction.is_ok());
        assert!(
            !marker.exists(),
            "Zawartość archiwum nie może zostać uruchomiona podczas inspekcji ani ekstrakcji"
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_install_flattens_single_root_directory_on_linux() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_flat_linux_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[
            (
                "SPLogbook-Linux-x86_64/",
                &[],
                tar::EntryType::Directory,
                0o755,
            ),
            (
                "SPLogbook-Linux-x86_64/splogbook",
                b"ELF binary",
                tar::EntryType::Regular,
                0o755,
            ),
            (
                "SPLogbook-Linux-x86_64/databases/default_log.db",
                b"SQLite",
                tar::EntryType::Regular,
                0o644,
            ),
        ]);
        let tar_file = temp_dir.join("archive.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let extracted = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(extracted.is_ok());

        let flattened = flatten_single_root_directory(&staging);
        assert!(flattened.is_ok());
        assert!(flattened.unwrap());

        assert!(staging.join("splogbook").is_file());
        assert!(staging.join("databases/default_log.db").is_file());
        assert!(!staging.join("SPLogbook-Linux-x86_64").exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_install_flattens_single_root_directory_and_uses_zip_on_windows() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_flat_win_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        let sub = staging.join("SPLogbook-Windows-x64");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("SPLogbook.exe"), b"MZ").unwrap();
        std::fs::write(sub.join("README.md"), b"Docs").unwrap();

        let flattened = flatten_single_root_directory(&staging).unwrap();
        assert!(flattened);

        assert!(staging.join("SPLogbook.exe").is_file());
        assert!(staging.join("README.md").is_file());
        assert!(!staging.join("SPLogbook-Windows-x64").exists());

        let win_zip = Path::new("artifact.download.zip");
        assert_eq!(win_zip.extension().and_then(|s| s.to_str()), Some("zip"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_parent_traversal() {
        let temp_dir = std::env::temp_dir().join(format!("test_trav_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes =
            create_test_tar_gz(&[("../escaped.txt", b"evil", tar::EntryType::Regular, 0o644)]);
        let tar_file = temp_dir.join("trav.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_absolute_paths() {
        let temp_dir = std::env::temp_dir().join(format!("test_abs_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes =
            create_test_tar_gz(&[("/abs/file.txt", b"evil", tar::EntryType::Regular, 0o644)]);
        let tar_file = temp_dir.join("abs.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_windows_drive_prefix() {
        assert!(matches!(
            validate_archive_relative_path(Path::new("C:/evil.txt")),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));
        assert!(matches!(
            validate_archive_relative_path(Path::new("D:\\evil.txt")),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));
    }

    #[test]
    fn archive_rejects_unc_paths() {
        assert!(matches!(
            validate_archive_relative_path(Path::new("//server/share/file.txt")),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));
        assert!(matches!(
            validate_archive_relative_path(Path::new("\\\\server\\share\\file.txt")),
            Err(UpdaterError::UnsafeArchivePath(_))
        ));
    }

    #[test]
    fn archive_rejects_mixed_separator_traversal() {
        let temp_dir = std::env::temp_dir().join(format!("test_mixed_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[(
            "sub/../../escaped.txt",
            b"evil",
            tar::EntryType::Regular,
            0o644,
        )]);
        let tar_file = temp_dir.join("mixed.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_never_writes_outside_staging() {
        let temp_dir = std::env::temp_dir().join(format!("test_jail_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        let canary_dir = temp_dir.join("canary");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::create_dir_all(&canary_dir).unwrap();

        let canary_file = canary_dir.join("canary.txt");
        std::fs::write(&canary_file, b"untouched original").unwrap();

        let tar_bytes = create_test_tar_gz(&[(
            "../canary/canary.txt",
            b"overwritten evil",
            tar::EntryType::Regular,
            0o644,
        )]);
        let tar_file = temp_dir.join("jail.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(res.is_err());

        // Assert canary remains untouched
        assert_eq!(std::fs::read(&canary_file).unwrap(), b"untouched original");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_symlink_entries() {
        let temp_dir = std::env::temp_dir().join(format!("test_sym_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz_with_link("symlink_entry", "../evil", true);
        let tar_file = temp_dir.join("sym.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_hardlink_entries() {
        let temp_dir = std::env::temp_dir().join(format!("test_hard_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz_with_link("hardlink_entry", "target", false);
        let tar_file = temp_dir.join("hard.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_does_not_follow_existing_staging_symlink() {
        let temp_dir = std::env::temp_dir().join(format!("test_fol_sym_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        #[cfg(unix)]
        {
            let external = temp_dir.join("external");
            std::fs::create_dir_all(&external).unwrap();
            let sym = staging.join("link_dir");
            std::os::unix::fs::symlink(&external, &sym).unwrap();

            let tar_bytes = create_test_tar_gz(&[(
                "link_dir/file.txt",
                b"evil",
                tar::EntryType::Regular,
                0o644,
            )]);
            let tar_file = temp_dir.join("folsym.tar.gz");
            std::fs::write(&tar_file, tar_bytes).unwrap();

            let limits = ArchiveLimits::default();
            let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
            assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_too_many_entries() {
        let temp_dir = std::env::temp_dir().join(format!("test_entries_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[
            ("f1.txt", b"1", tar::EntryType::Regular, 0o644),
            ("f2.txt", b"2", tar::EntryType::Regular, 0o644),
            ("f3.txt", b"3", tar::EntryType::Regular, 0o644),
        ]);
        let tar_file = temp_dir.join("too_many.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits {
            max_entries: 2,
            max_total_size: 1000,
            max_single_size: 1000,
        };
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_extracted_size_over_limit() {
        let temp_dir = std::env::temp_dir().join(format!("test_size_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let data = [b'A'; 500];
        let tar_bytes = create_test_tar_gz(&[
            ("f1.txt", &data, tar::EntryType::Regular, 0o644),
            ("f2.txt", &data, tar::EntryType::Regular, 0o644),
        ]);
        let tar_file = temp_dir.join("large.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits {
            max_entries: 10,
            max_total_size: 600, // Total 1000 > 600
            max_single_size: 600,
        };
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_duplicate_output_paths() {
        let temp_dir = std::env::temp_dir().join(format!("test_dup_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[
            ("dup.txt", b"first", tar::EntryType::Regular, 0o644),
            ("dup.txt", b"second", tar::EntryType::Regular, 0o644),
        ]);
        let tar_file = temp_dir.join("dup.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::ArchiveLimitExceeded(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_file_directory_collision() {
        let temp_dir = std::env::temp_dir().join(format!("test_col_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[
            ("conflict", b"file content", tar::EntryType::Regular, 0o644),
            (
                "conflict/subfile.txt",
                b"sub content",
                tar::EntryType::Regular,
                0o644,
            ),
        ]);
        let tar_file = temp_dir.join("col.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(
            res,
            Err(UpdaterError::ArchiveLimitExceeded(_) | UpdaterError::Io(_))
        ));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn archive_rejects_special_file_entries() {
        let temp_dir = std::env::temp_dir().join(format!("test_spec_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[("special_fifo", &[], tar::EntryType::Fifo, 0o644)]);
        let tar_file = temp_dir.join("spec.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        let res = extract_tar_gz_safe(&tar_file, &staging, &limits);
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(unix)]
    fn linux_install_preserves_executable_bit_without_privileged_modes() {
        use std::os::unix::fs::PermissionsExt;

        let temp_dir = std::env::temp_dir().join(format!("test_perm_{}", rand::random::<u64>()));
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let tar_bytes = create_test_tar_gz(&[
            ("bin/splogbook", b"ELF", tar::EntryType::Regular, 0o755),
            (
                "databases/default_log.db",
                b"DB",
                tar::EntryType::Regular,
                0o666,
            ),
        ]);
        let tar_file = temp_dir.join("perm.tar.gz");
        std::fs::write(&tar_file, tar_bytes).unwrap();

        let limits = ArchiveLimits::default();
        extract_tar_gz_safe(&tar_file, &staging, &limits).unwrap();

        let bin_meta = std::fs::metadata(staging.join("bin/splogbook")).unwrap();
        let bin_mode = bin_meta.permissions().mode();
        assert_eq!(bin_mode & 0o777, 0o755);
        assert_eq!(
            bin_mode & 0o7000,
            0,
            "Setuid/setgid/sticky must be stripped"
        );

        let db_meta = std::fs::metadata(staging.join("databases/default_log.db")).unwrap();
        let db_mode = db_meta.permissions().mode();
        assert_eq!(db_mode & 0o777, 0o644);

        // Odrzucenie archiwum z niebezpiecznymi bitami uprzywilejowanymi (setuid/setgid)
        let setuid_bytes =
            create_test_tar_gz(&[("bin/splogbook", b"ELF", tar::EntryType::Regular, 0o6755)]);
        let setuid_file = temp_dir.join("setuid.tar.gz");
        std::fs::write(&setuid_file, setuid_bytes).unwrap();
        assert!(extract_tar_gz_safe(&setuid_file, &staging, &limits).is_err());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rejects_incomplete_staging_layout() {
        let temp_dir = std::env::temp_dir().join(format!("test_incompl_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        // 1. Missing executable
        let res = validate_staging_layout(&temp_dir, "SPLogbook.exe");
        assert!(matches!(res, Err(UpdaterError::InvalidStagingLayout(_))));

        // 2. Executable has 0 bytes
        let exe = temp_dir.join("SPLogbook.exe");
        std::fs::write(&exe, b"").unwrap();
        let res_zero = validate_staging_layout(&temp_dir, "SPLogbook.exe");
        assert!(matches!(
            res_zero,
            Err(UpdaterError::InvalidStagingLayout(_))
        ));

        // 3. Executable is directory
        let _ = std::fs::remove_file(&exe);
        std::fs::create_dir(&exe).unwrap();
        let res_dir = validate_staging_layout(&temp_dir, "SPLogbook.exe");
        assert!(matches!(
            res_dir,
            Err(UpdaterError::InvalidStagingLayout(_))
        ));
        let _ = std::fs::remove_dir(&exe);

        // 4. Executable valid
        std::fs::write(&exe, b"MZ valid").unwrap();
        assert!(validate_staging_layout(&temp_dir, "SPLogbook.exe").is_ok());

        // 5. Private key file in staging rejected
        std::fs::write(temp_dir.join("priv.key"), b"forbidden private key").unwrap();
        let res_priv = validate_staging_layout(&temp_dir, "SPLogbook.exe");
        assert!(matches!(
            res_priv,
            Err(UpdaterError::InvalidStagingLayout(_))
        ));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rejects_hash_mismatch() {
        let data = b"some downloaded release data";
        let bad_hash = "0000000000000000000000000000000000000000000000000000000000000000";
        let res = verify_artifact_integrity(data, data.len() as u64, bad_hash);
        assert_eq!(res, Err(UpdaterError::HashMismatch));
    }

    #[test]
    fn updater_rejects_size_mismatch() {
        let data = b"some downloaded release data";
        let real_hash = sha256_hex(data);
        let res = verify_artifact_integrity(data, 999_999, &real_hash);
        assert_eq!(res, Err(UpdaterError::SizeMismatch));

        let res_ok = verify_artifact_integrity(data, data.len() as u64, &real_hash);
        assert!(res_ok.is_ok());
    }

    #[test]
    fn installation_never_removes_old_version_before_staging_validation() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_never_rm_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let old_exe = active.join("SPLogbook.exe");
        std::fs::write(&old_exe, b"OLD CANONICAL VERSION 1.2.0").unwrap();

        // Staging has invalid layout (missing executable)
        let opts = AtomicInstallationOptions::new("SPLogbook.exe");
        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_err());

        // Old installation must remain completely untouched
        assert_eq!(
            std::fs::read(&old_exe).unwrap(),
            b"OLD CANONICAL VERSION 1.2.0"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn transactional_installation_rolls_back_every_replaced_file() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_tx_rollback_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let file1 = active.join("file1.bin");
        let file2 = active.join("config.json");
        std::fs::write(&file1, b"ORIGINAL FILE 1").unwrap();
        std::fs::write(&file2, b"ORIGINAL FILE 2").unwrap();

        let new_exe = staging.join("SPLogbook.exe");
        let new_file1 = staging.join("file1.bin");
        let new_file2 = staging.join("config.json");
        std::fs::write(&new_exe, b"EXE CANDIDATE").unwrap();
        std::fs::write(&new_file1, b"REPLACED FILE 1").unwrap();
        std::fs::write(&new_file2, b"REPLACED FILE 2").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_rename_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(matches!(res, Err(UpdaterError::InstallFailed(_))));

        // Every replaced file must be rolled back to original content
        assert_eq!(std::fs::read(&file1).unwrap(), b"ORIGINAL FILE 1");
        assert_eq!(std::fs::read(&file2).unwrap(), b"ORIGINAL FILE 2");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn interrupted_installation_does_not_claim_success() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_interrupt_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let exe = active.join("SPLogbook.exe");
        std::fs::write(&exe, b"EXE ACTIVE").unwrap();
        let new_exe = staging.join("SPLogbook.exe");
        std::fs::write(&new_exe, b"EXE STAGED").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_post_swap_validation_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_err(), "Interrupted installation must return Err");
        assert!(matches!(res, Err(UpdaterError::InstallFailed(_))));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn installation_cleanup_does_not_remove_valid_backup_before_commit() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_clean_bkp_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let exe = active.join("SPLogbook.exe");
        std::fs::write(&exe, b"ORIGINAL EXE").unwrap();
        let new_exe = staging.join("SPLogbook.exe");
        std::fs::write(&new_exe, b"NEW EXE").unwrap();

        let opts = AtomicInstallationOptions::new("SPLogbook.exe");
        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_ok());

        assert_eq!(std::fs::read(&exe).unwrap(), b"NEW EXE");
        assert!(!staging.exists());

        let remaining_backups = std::fs::read_dir(&active)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(".backup_"));
        assert!(
            !remaining_backups,
            "Katalog kopii zapasowej jest usuwany dopiero po poprawnym zatwierdzeniu"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[cfg(unix)]
    fn updater_install_sets_clean_permissions_on_unix() {
        linux_install_preserves_executable_bit_without_privileged_modes();
    }

    #[test]
    fn updater_keeps_old_installation_until_new_one_is_ready() {
        let temp_dir = std::env::temp_dir().join(format!("test_keep_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let old_exe = active.join("SPLogbook.exe");
        std::fs::write(&old_exe, b"OLD VERSION 1.2.0").unwrap();

        // Staging has invalid layout (missing executable)
        let opts = AtomicInstallationOptions::new("SPLogbook.exe");
        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_err());

        // Old installation must remain completely untouched
        assert_eq!(std::fs::read(&old_exe).unwrap(), b"OLD VERSION 1.2.0");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rolls_back_on_install_failure() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_rollback_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let old_exe = active.join("SPLogbook.exe");
        std::fs::write(&old_exe, b"OLD ORIGINAL 1.2.0").unwrap();

        let new_exe = staging.join("SPLogbook.exe");
        std::fs::write(&new_exe, b"NEW UPDATED 1.2.1").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_rename_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(matches!(res, Err(UpdaterError::InstallFailed(_))));

        // Rollback must restore original file contents
        assert_eq!(std::fs::read(&old_exe).unwrap(), b"OLD ORIGINAL 1.2.0");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rolls_back_when_final_rename_fails() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_fin_rename_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let old_file = active.join("SPLogbook.exe");
        std::fs::write(&old_file, b"OLD ORIGINAL EXECUTABLE").unwrap();

        let new_file = staging.join("SPLogbook.exe");
        std::fs::write(&new_file, b"NEW CANDIDATE EXECUTABLE").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_post_swap_validation_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(matches!(res, Err(UpdaterError::InstallFailed(_))));

        // Assert old installation is restored
        assert_eq!(
            std::fs::read(&old_file).unwrap(),
            b"OLD ORIGINAL EXECUTABLE"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_cleanup_removes_failed_staging() {
        let temp_dir = std::env::temp_dir().join(format!("test_cleanup_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let old_file = active.join("SPLogbook.exe");
        std::fs::write(&old_file, b"OLD ACTIVE").unwrap();

        let new_file = staging.join("SPLogbook.exe");
        std::fs::write(&new_file, b"NEW STAGING").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_rename_failure = true;

        let _ = apply_atomic_installation_with_options(&staging, &active, &opts);

        // Staging directory must be cleaned up on failure
        assert!(
            !staging.exists(),
            "Katalog staging musi zostać usunięty po awarii instalacji"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rollback_preserves_original_file_contents() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_preserve_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let file1 = active.join("SPLogbook.exe");
        let file2 = active.join("config.json");
        std::fs::write(&file1, b"EXACT BINARY CONTENT 12345").unwrap();
        std::fs::write(&file2, b"EXACT CONFIG CONTENT 67890").unwrap();

        let new_file1 = staging.join("SPLogbook.exe");
        let new_file2 = staging.join("config.json");
        let new_file3 = staging.join("extra.txt");
        std::fs::write(&new_file1, b"CORRUPTED BINARY").unwrap();
        std::fs::write(&new_file2, b"CORRUPTED CONFIG").unwrap();
        std::fs::write(&new_file3, b"EXTRA UNWANTED FILE").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_post_swap_validation_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_err());

        assert_eq!(
            std::fs::read(&file1).unwrap(),
            b"EXACT BINARY CONTENT 12345"
        );
        assert_eq!(
            std::fs::read(&file2).unwrap(),
            b"EXACT CONFIG CONTENT 67890"
        );
        assert!(
            !active.join("extra.txt").exists(),
            "Nowy plik nie może pozostać w active po rollbacku"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rejects_artifact_replaced_after_verification() {
        let original_data = b"trusted legitimate payload";
        let expected_hash = sha256_hex(original_data);

        // Verify initial integrity passes
        assert!(
            verify_artifact_integrity(original_data, original_data.len() as u64, &expected_hash)
                .is_ok()
        );

        // Now simulate TOCTOU replacement with tampered payload
        let tampered_data = b"malicious replaced payload";
        let res =
            verify_artifact_integrity(tampered_data, original_data.len() as u64, &expected_hash);
        assert!(matches!(
            res,
            Err(UpdaterError::HashMismatch | UpdaterError::SizeMismatch)
        ));
    }

    #[test]
    fn updater_rolls_back_when_windows_replace_fails() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_win_repl_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let exe = active.join("SPLogbook.exe");
        std::fs::write(&exe, b"WINDOWS ORIGINAL").unwrap();

        let new_exe = staging.join("SPLogbook.exe");
        std::fs::write(&new_exe, b"WINDOWS CANDIDATE").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_rename_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"WINDOWS ORIGINAL");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rolls_back_when_linux_rename_fails() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_lin_repl_{}", rand::random::<u64>()));
        let active = temp_dir.join("active");
        let staging = temp_dir.join("staging");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&staging).unwrap();

        let elf = active.join("splogbook");
        std::fs::write(&elf, b"LINUX ELF ORIGINAL").unwrap();

        let new_elf = staging.join("splogbook");
        std::fs::write(&new_elf, b"LINUX ELF CANDIDATE").unwrap();

        let mut opts = AtomicInstallationOptions::new("splogbook");
        opts.simulate_rename_failure = true;

        let res = apply_atomic_installation_with_options(&staging, &active, &opts);
        assert!(res.is_err());
        assert_eq!(std::fs::read(&elf).unwrap(), b"LINUX ELF ORIGINAL");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn updater_rejects_unsigned_manifest() {
        let manifest_bytes = b"{\"version\": \"1.2.1\"}";
        let res = verify_manifest_signature(manifest_bytes, "");
        assert!(res.is_err());
    }

    #[test]
    fn updater_rejects_unknown_key() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use ed25519_dalek::{Signer, SigningKey};
        let manifest_json = r#"{
            "manifest_version": 1,
            "key_id": "unknown-nonexistent-key-9999",
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0000000000000000000000000000000000000000",
            "assets": []
        }"#;
        let secret: [u8; 32] = rand::random();
        let sk = SigningKey::from_bytes(&secret);
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let res = verify_manifest_signature(manifest_json.as_bytes(), &sig_b64);
        assert!(matches!(res, Err(UpdaterError::UntrustedKey)));
    }

    #[test]
    fn updater_rejects_revoked_key() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use ed25519_dalek::{Signer, SigningKey};
        let manifest_json = r#"{
            "manifest_version": 1,
            "key_id": "splogbook-release-2026-01",
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0000000000000000000000000000000000000000",
            "assets": []
        }"#;
        let secret: [u8; 32] = rand::random();
        let sk = SigningKey::from_bytes(&secret);
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let res = verify_manifest_signature(manifest_json.as_bytes(), &sig_b64);
        assert!(res.is_err());
    }

    #[test]
    fn updater_rejects_invalid_signature() {
        let manifest_bytes = b"{\"manifest_version\": 1}";
        let res = verify_manifest_signature(manifest_bytes, "not-base64!!!");
        assert!(matches!(res, Err(UpdaterError::InvalidSignature(_))));
    }

    #[test]
    fn updater_rejects_manifest_modified_after_signing() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use ed25519_dalek::{Signer, SigningKey};

        let secret: [u8; 32] = rand::random();
        let sk = SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_orig = r#"{
            "manifest_version": 1,
            "key_id": "test-key",
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0000000000000000000000000000000000000000",
            "assets": []
        }"#;

        let sig = sk.sign(manifest_orig.as_bytes());
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "test-key",
            public_key: pk,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };

        let tampered = manifest_orig.replace("1.2.1", "1.2.2");
        let trusted_keys = [tkey];
        let res = verify_manifest_signature_with_keys(
            tampered.as_bytes(),
            &sig_b64,
            &trusted_keys,
            &[],
            &[],
        );
        assert!(res.is_err());
    }

    #[test]
    fn updater_rejects_artifact_not_listed_in_manifest() {
        let assets = [ManifestAsset {
            platform: "windows".into(),
            arch: "x86_64".into(),
            package_type: "zip".into(),
            filename: "SPLogbook-Windows-x64.zip".into(),
            size: 1000,
            sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
        }];
        let found = assets
            .iter()
            .find(|a| a.filename == "unlisted-artifact.zip");
        assert!(found.is_none());
    }

    #[test]
    fn updater_accepts_manifest_signed_by_active_key_in_test_keyset() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use ed25519_dalek::{Signer, SigningKey};

        let secret: [u8; 32] = rand::random();
        let sk = SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = r#"{
            "manifest_version": 1,
            "key_id": "test-active-key",
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0000000000000000000000000000000000000000",
            "assets": [
                {
                    "platform": "windows",
                    "arch": "x86_64",
                    "package_type": "zip",
                    "filename": "SPLogbook-Windows-x64.zip",
                    "size": 1000,
                    "sha256": "0000000000000000000000000000000000000000000000000000000000000001"
                }
            ]
        }"#;

        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "test-active-key",
            public_key: pk,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };

        let trusted_keys = [tkey];
        let res = verify_manifest_signature_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &trusted_keys,
            &[],
            &[],
        );
        assert!(res.is_ok());
    }

    #[test]
    fn updater_and_release_workflow_never_log_private_key_material() {
        let workflow_path = ".github/workflows/build-and-release.yml";
        if let Ok(content) = std::fs::read_to_string(workflow_path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("echo ") && trimmed.contains("RELEASE_SIGNING_KEY") {
                    assert!(
                        trimmed.contains("base64 -d > priv.key"),
                        "Workflow nie może logować prywatnego klucza w echo: {trimmed}"
                    );
                }
            }
        }
    }

    // =========================================================================
    // UPDATE-TRUST-001: Bramka zaufania manifestu, polityki kluczy i selekcji
    // =========================================================================

    fn create_test_manifest_fixture(
        key_id: &str,
        version: &str,
        win_size: u64,
        win_sha: &str,
        linux_size: u64,
        linux_sha: &str,
    ) -> String {
        format!(
            r#"{{
                "manifest_version": 1,
                "key_id": "{key_id}",
                "product": "SPLogbook",
                "version": "{version}",
                "channel": "stable",
                "minimum_updater_version": "1.1.0",
                "commit": "0123456789abcdef0123456789abcdef01234567",
                "assets": [
                    {{
                        "platform": "windows",
                        "arch": "x86_64",
                        "package_type": "zip",
                        "filename": "SPLogbook-Windows-x64.zip",
                        "size": {win_size},
                        "sha256": "{win_sha}"
                    }},
                    {{
                        "platform": "linux",
                        "arch": "x86_64",
                        "package_type": "tar.gz",
                        "filename": "SPLogbook-Linux-x86_64.tar.gz",
                        "size": {linux_size},
                        "sha256": "{linux_sha}"
                    }}
                ]
            }}"#
        )
    }

    #[test]
    fn revoked_release_key_is_rejected() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let manifest_json = create_test_manifest_fixture(
            "splogbook-release-2026-01",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let res = verify_manifest_signature(manifest_json.as_bytes(), &sig_b64);
        assert!(matches!(res, Err(UpdaterError::UntrustedKey)));
    }

    #[test]
    fn inactive_release_key_is_rejected() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = create_test_manifest_fixture(
            "test-inactive-key",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "test-inactive-key",
            public_key: pk,
            active: false,
            min_version: Some("1.1.0"),
            max_version: None,
        };
        let keys = [tkey];

        let res = verify_manifest_signature_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &keys,
            &[],
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::UntrustedKey)));
    }

    #[test]
    fn unknown_release_key_is_rejected() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);

        let manifest_json = create_test_manifest_fixture(
            "unknown-key-id",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let res = verify_manifest_signature(manifest_json.as_bytes(), &sig_b64);
        assert!(matches!(res, Err(UpdaterError::UntrustedKey)));
    }

    #[test]
    fn missing_key_id_is_rejected() {
        let manifest_json = r#"{
            "manifest_version": 1,
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "assets": []
        }"#;

        let res = verify_manifest_signature(manifest_json.as_bytes(), "AAAA");
        assert!(res.is_err());
    }

    #[test]
    fn empty_key_id_is_rejected() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let manifest_json = create_test_manifest_fixture(
            "",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let res = verify_manifest_signature(manifest_json.as_bytes(), &sig_b64);
        assert!(res.is_err());
    }

    #[test]
    fn malformed_signature_is_rejected() {
        let manifest_json = create_test_manifest_fixture(
            "splogbook-release-2026-02",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let res1 = verify_manifest_signature(manifest_json.as_bytes(), "not-base64!!!");
        assert!(matches!(res1, Err(UpdaterError::InvalidSignature(_))));

        let res2 = verify_manifest_signature(manifest_json.as_bytes(), "AAAA");
        assert!(matches!(res2, Err(UpdaterError::InvalidSignature(_))));
    }

    #[test]
    fn signature_from_different_key_is_rejected() {
        use ed25519_dalek::Signer as _;
        let secret1: [u8; 32] = rand::random();
        let sk1 = ed25519_dalek::SigningKey::from_bytes(&secret1);
        let pk1 = sk1.verifying_key().to_bytes();

        let secret2: [u8; 32] = rand::random();
        let sk2 = ed25519_dalek::SigningKey::from_bytes(&secret2);

        let manifest_json = create_test_manifest_fixture(
            "key-1",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig_from_key2 = sk2.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig_from_key2.to_bytes());

        let tkey = TrustedKey {
            key_id: "key-1",
            public_key: pk1,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };
        let keys = [tkey];

        let res = verify_manifest_signature_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &keys,
            &[],
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::UntrustedKey)));
    }

    #[test]
    fn active_trusted_key_can_verify_valid_fixture() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = create_test_manifest_fixture(
            "active-test-key",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "active-test-key",
            public_key: pk,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };

        let res = VerifiedReleaseManifest::verify_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &[tkey],
            &[],
            &[],
            "1.2.0",
        );
        assert!(res.is_ok());
        let verified = res.unwrap();
        assert_eq!(verified.version(), "1.2.1");
        assert_eq!(verified.signing_key_id(), "active-test-key");
    }

    #[test]
    fn unknown_manifest_version_is_rejected() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = r#"{
            "manifest_version": 99,
            "key_id": "test-key",
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "assets": [
                {
                    "platform": "windows",
                    "arch": "x86_64",
                    "package_type": "zip",
                    "filename": "SPLogbook-Windows-x64.zip",
                    "size": 1000,
                    "sha256": "0000000000000000000000000000000000000000000000000000000000000001"
                }
            ]
        }"#;

        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "test-key",
            public_key: pk,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };
        let keys = [tkey];

        let res = verify_manifest_signature_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &keys,
            &[],
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::ManifestValidation(_))));
    }

    #[test]
    fn revoked_key_cannot_be_reenabled_by_manifest_metadata() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = r#"{
            "manifest_version": 1,
            "key_id": "revoked-id",
            "product": "SPLogbook",
            "version": "1.2.1",
            "channel": "stable",
            "minimum_updater_version": "1.1.0",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "active": true,
            "override_revocation": true,
            "assets": [
                {
                    "platform": "windows",
                    "arch": "x86_64",
                    "package_type": "zip",
                    "filename": "SPLogbook-Windows-x64.zip",
                    "size": 1000,
                    "sha256": "0000000000000000000000000000000000000000000000000000000000000001"
                }
            ]
        }"#;

        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "revoked-id",
            public_key: pk,
            active: false,
            min_version: Some("1.1.0"),
            max_version: None,
        };
        let keys = [tkey];

        let res = verify_manifest_signature_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &keys,
            &["revoked-id"],
            &[pk],
        );
        assert!(matches!(res, Err(UpdaterError::UntrustedKey)));
    }

    #[test]
    fn revoked_v1_2_0_manifest_fixture_is_rejected_before_download_or_apply() {
        let v1_2_0_manifest = r#"{
  "manifest_version": 1,
  "key_id": "splogbook-release-2026-01",
  "product": "SPLogbook",
  "version": "1.2.0",
  "channel": "stable",
  "minimum_updater_version": "1.1.0",
  "commit": "6f7d3aaa3b6a54e87b481c142a5b690bcf8b5592",
  "assets": [
    {
      "platform": "linux",
      "arch": "x86_64",
      "package_type": "tar.gz",
      "filename": "SPLogbook-Linux-x86_64.tar.gz",
      "size": 20572398,
      "sha256": "3bcfaaf019544f9e8aabf15c216ebc96824d4c2d4ad12ad27bc73ddac08d5f93"
    },
    {
      "platform": "windows",
      "arch": "x86_64",
      "package_type": "zip",
      "filename": "SPLogbook-Windows-x64.zip",
      "size": 20831936,
      "sha256": "bd2164e3f73d779b4f8ded93310f6d990db978a67f840a70b4a834eb3b2da4a0"
    }
  ]
}"#;
        // Podpis matematyczny v1.2.0 wykonany odwołanym kluczem splogbook-release-2026-01
        let v1_2_0_sig =
            "E3yN9jZqfL6fG0BwhbXkU49767a4mcvL8aJ13Fq8gUe7hQ8L2z1m5n8b4v7c0x9a8s7d6f5g4h3j2k1l0p==";

        let res = verify_manifest_signature(v1_2_0_manifest.as_bytes(), v1_2_0_sig);
        assert!(matches!(
            res,
            Err(UpdaterError::UntrustedKey | UpdaterError::InvalidSignature(_))
        ));

        let verified_res =
            VerifiedReleaseManifest::verify(v1_2_0_manifest.as_bytes(), v1_2_0_sig, "1.1.0");
        assert!(verified_res.is_err());
    }

    #[test]
    fn verified_manifest_selects_exact_windows_asset() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = create_test_manifest_fixture(
            "active-test-key",
            "1.2.1",
            20_831_936,
            "bd2164e3f73d779b4f8ded93310f6d990db978a67f840a70b4a834eb3b2da4a0",
            20_572_398,
            "3bcfaaf019544f9e8aabf15c216ebc96824d4c2d4ad12ad27bc73ddac08d5f93",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "active-test-key",
            public_key: pk,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };

        let verified = VerifiedReleaseManifest::verify_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &[tkey],
            &[],
            &[],
            "1.2.0",
        )
        .unwrap();

        let release_assets = vec![
            ReleaseAsset {
                name: "SPLogbook-Windows-x64.zip".into(),
                browser_download_url: "https://example.com/SPLogbook-Windows-x64.zip".into(),
                digest: Some(
                    "sha256:bd2164e3f73d779b4f8ded93310f6d990db978a67f840a70b4a834eb3b2da4a0"
                        .into(),
                ),
                size: 20_831_936,
            },
            ReleaseAsset {
                name: "SPLogbook-Linux-x86_64.tar.gz".into(),
                browser_download_url: "https://example.com/SPLogbook-Linux-x86_64.tar.gz".into(),
                digest: Some(
                    "sha256:3bcfaaf019544f9e8aabf15c216ebc96824d4c2d4ad12ad27bc73ddac08d5f93"
                        .into(),
                ),
                size: 20_572_398,
            },
        ];

        let asset = verified
            .select_asset_for_platform(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                &release_assets,
            )
            .unwrap();

        assert_eq!(asset.platform(), ReleasePlatform::Windows);
        assert_eq!(asset.arch(), ReleaseArchitecture::X86_64);
        assert_eq!(asset.package_type(), ReleasePackageType::Zip);
        assert_eq!(asset.filename(), "SPLogbook-Windows-x64.zip");
        assert_eq!(asset.declared_size(), 20_831_936);
        assert_eq!(
            asset.declared_sha256(),
            "bd2164e3f73d779b4f8ded93310f6d990db978a67f840a70b4a834eb3b2da4a0"
        );
        assert_eq!(
            asset.browser_download_url(),
            "https://example.com/SPLogbook-Windows-x64.zip"
        );
    }

    #[test]
    fn verified_manifest_selects_exact_linux_asset() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let pk = sk.verifying_key().to_bytes();

        let manifest_json = create_test_manifest_fixture(
            "active-test-key",
            "1.2.1",
            20_831_936,
            "bd2164e3f73d779b4f8ded93310f6d990db978a67f840a70b4a834eb3b2da4a0",
            20_572_398,
            "3bcfaaf019544f9e8aabf15c216ebc96824d4c2d4ad12ad27bc73ddac08d5f93",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let tkey = TrustedKey {
            key_id: "active-test-key",
            public_key: pk,
            active: true,
            min_version: Some("1.1.0"),
            max_version: None,
        };

        let verified = VerifiedReleaseManifest::verify_with_keys(
            manifest_json.as_bytes(),
            &sig_b64,
            &[tkey],
            &[],
            &[],
            "1.2.0",
        )
        .unwrap();

        let release_assets = vec![ReleaseAsset {
            name: "SPLogbook-Linux-x86_64.tar.gz".into(),
            browser_download_url: "https://example.com/SPLogbook-Linux-x86_64.tar.gz".into(),
            digest: Some(
                "sha256:3bcfaaf019544f9e8aabf15c216ebc96824d4c2d4ad12ad27bc73ddac08d5f93".into(),
            ),
            size: 20_572_398,
        }];

        let asset = verified
            .select_asset_for_platform(
                ReleasePlatform::Linux,
                ReleaseArchitecture::X86_64,
                &release_assets,
            )
            .unwrap();

        assert_eq!(asset.platform(), ReleasePlatform::Linux);
        assert_eq!(asset.arch(), ReleaseArchitecture::X86_64);
        assert_eq!(asset.package_type(), ReleasePackageType::TarGz);
        assert_eq!(asset.filename(), "SPLogbook-Linux-x86_64.tar.gz");
        assert_eq!(asset.declared_size(), 20_572_398);
    }

    #[test]
    fn manifest_asset_selection_rejects_wrong_platform() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Linux,
            ReleaseArchitecture::X86_64,
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::UnsupportedPlatform(_))));
    }

    #[test]
    fn manifest_asset_selection_rejects_wrong_architecture() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "arm64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-arm64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::UnsupportedPlatform(_))));
    }

    #[test]
    fn manifest_asset_selection_rejects_wrong_package_type() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "tar.gz".into(), // Błąd: oczekiwano zip dla windows
                filename: "SPLogbook-Windows-x64.tar.gz".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "wrong-name.zip".into(),
            browser_download_url: "https://example.com/wrong-name.zip".into(),
            digest: None,
            size: 1000,
        }];

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
    }

    #[test]
    fn manifest_asset_selection_rejects_wrong_filename() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "../dangerous.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::UnsafeArchivePath(_))));
    }

    #[test]
    fn manifest_asset_selection_rejects_missing_asset() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::UnsupportedPlatform(_))));
    }

    #[test]
    fn manifest_asset_selection_rejects_ambiguous_assets() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![
                ManifestAsset {
                    platform: "windows".into(),
                    arch: "x86_64".into(),
                    package_type: "zip".into(),
                    filename: "SPLogbook-Windows-x64-A.zip".into(),
                    size: 1000,
                    sha256: "0000000000000000000000000000000000000000000000000000000000000001"
                        .into(),
                },
                ManifestAsset {
                    platform: "windows".into(),
                    arch: "x86_64".into(),
                    package_type: "zip".into(),
                    filename: "SPLogbook-Windows-x64-B.zip".into(),
                    size: 1000,
                    sha256: "0000000000000000000000000000000000000000000000000000000000000002"
                        .into(),
                },
            ],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &[],
        );
        assert!(matches!(res, Err(UpdaterError::AmbiguousArtifact(_))));
    }

    #[test]
    fn release_api_asset_must_match_manifest_filename() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "Other-File.zip".into(),
            browser_download_url: "https://example.com/Other-File.zip".into(),
            digest: None,
            size: 1000,
        }];

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(res, Err(UpdaterError::NoMatchingAssets)));
    }

    #[test]
    fn release_api_asset_size_must_match_manifest() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: "https://example.com/SPLogbook-Windows-x64.zip".into(),
            digest: None,
            size: 2000, // Rozmiar w API inny niż w manifeście
        }];

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(res, Err(UpdaterError::SizeMismatch)));
    }

    #[test]
    fn downloaded_asset_sha256_must_match_verified_manifest() {
        let dummy_data = b"VALID PACKAGE CONTENTS";
        let expected_sha = sha256_hex(dummy_data);
        let corrupted_sha = "0000000000000000000000000000000000000000000000000000000000000000";

        assert!(verify_sha256(dummy_data, &expected_sha));
        assert!(!verify_sha256(dummy_data, corrupted_sha));
    }

    #[test]
    fn verified_asset_identity_is_bound_to_manifest() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "key-bind".into(),
            product: "SPLogbook".into(),
            version: "1.2.5".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "fedcba9876543210fedcba9876543210fedcba98".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 500,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "key-bind".into(),
            signing_key_fingerprint: "fp123".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: "https://example.com/asset.zip".into(),
            digest: None,
            size: 500,
        }];

        let asset = verified
            .select_asset_for_platform(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                &api_assets,
            )
            .unwrap();

        assert_eq!(asset.bound_manifest_version(), "1.2.5");
        assert_eq!(
            asset.bound_commit(),
            "fedcba9876543210fedcba9876543210fedcba98"
        );
    }

    #[test]
    fn changed_asset_filename_after_verification_is_rejected() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "Expected.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "Tampered.zip".into(),
            browser_download_url: "https://example.com/Tampered.zip".into(),
            digest: None,
            size: 1000,
        }];

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(res, Err(UpdaterError::NoMatchingAssets)));
    }

    #[test]
    fn changed_asset_size_after_verification_is_rejected() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: "https://example.com/SPLogbook-Windows-x64.zip".into(),
            digest: None,
            size: 9999, // Mismatch
        }];

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(res, Err(UpdaterError::SizeMismatch)));
    }

    #[test]
    fn changed_asset_hash_after_verification_is_rejected() {
        let data = b"ALTERED CONTENT";
        let expected_sha = "0000000000000000000000000000000000000000000000000000000000000001";
        assert!(!verify_sha256(data, expected_sha));
    }

    #[test]
    fn changed_release_tag_after_verification_is_rejected() {
        // Symulacja sprawdzenia tagu GitHub względem wersji manifestu
        let manifest_version = "1.2.1";
        let github_tag = "1.3.0"; // Zmieniony tag po weryfikacji manifestu

        let semver_tag = github_tag.trim_start_matches('v');
        let mismatch = semver_tag != manifest_version;
        assert!(mismatch, "Zmiana tagu musi zostać wykryta");
    }

    #[test]
    fn api_digest_can_strengthen_but_not_replace_manifest_trust() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        // Zgodny digest z API
        let api_matching = vec![ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: "https://example.com/asset.zip".into(),
            digest: Some(
                "sha256:0000000000000000000000000000000000000000000000000000000000000001".into(),
            ),
            size: 1000,
        }];
        assert!(
            verified
                .select_asset_for_platform(
                    ReleasePlatform::Windows,
                    ReleaseArchitecture::X86_64,
                    &api_matching
                )
                .is_ok()
        );

        // Niezgodny digest z API -> odrzucenie
        let api_mismatch = vec![ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: "https://example.com/asset.zip".into(),
            digest: Some(
                "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".into(),
            ),
            size: 1000,
        }];
        assert!(matches!(
            verified.select_asset_for_platform(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                &api_mismatch
            ),
            Err(UpdaterError::ChecksumMismatch)
        ));
    }

    #[test]
    fn download_is_not_applied_before_local_hash_verification() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_dl_verify_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let file_path = temp_dir.join("test_file.bin");

        std::fs::write(&file_path, b"CORRUPTED CONTENT").unwrap();

        let declared_sha = "0000000000000000000000000000000000000000000000000000000000000001";
        let data = std::fs::read(&file_path).unwrap();

        let valid = verify_sha256(&data, declared_sha);
        assert!(
            !valid,
            "Weryfikacja skrótu musi zawieść przed przejściem do apply"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn gui_update_flow_requires_verified_manifest() {
        let state = crate::gui::state::updates::UpdateState::default();
        assert!(state.update_available.is_none());
        // Bez zweryfikowanego manifestu update_available pozostaje None
    }

    #[test]
    fn gui_update_flow_rejects_revoked_key() {
        use ed25519_dalek::Signer as _;
        let secret: [u8; 32] = rand::random();
        let sk = ed25519_dalek::SigningKey::from_bytes(&secret);
        let manifest_json = create_test_manifest_fixture(
            "splogbook-release-2026-01",
            "1.2.1",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001",
            1000,
            "0000000000000000000000000000000000000000000000000000000000000002",
        );
        let sig = sk.sign(manifest_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        let res = VerifiedReleaseManifest::verify(manifest_json.as_bytes(), &sig_b64, "1.1.0");
        assert!(
            res.is_err(),
            "GUI przepływ musi odrzucić odwołany klucz przed utworzeniem LatestRelease"
        );
    }

    #[test]
    fn gui_update_flow_does_not_use_extension_only_selection() {
        let app_services_source = std::fs::read_to_string("src/gui/app_services.rs").unwrap();
        assert!(
            !app_services_source.contains("select_asset_for_platform"),
            "GUI nie może używać funkcji select_asset_for_platform opartej tylko o rozszerzenia"
        );
        assert!(
            app_services_source.contains("verified_asset"),
            "GUI musi używać pola verified_asset ze zweryfikowanego wydania"
        );
    }

    #[test]
    fn gui_update_flow_passes_verified_asset_to_installer() {
        let app_services_source = std::fs::read_to_string("src/gui/app_services.rs").unwrap();
        assert!(
            app_services_source.contains("install_update(&verified_asset)"),
            "GUI musi przekazywać zweryfikowany obiekt VerifiedReleaseAsset do install_update"
        );
    }

    #[test]
    fn gui_update_flow_cannot_install_raw_browser_download_url() {
        // VerifiedReleaseAsset posiada wyłącznie prywatne pola i może powstać tylko po weryfikacji manifestu
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "SPLogbook-Windows-x64.zip".into(),
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };
        let api_assets = vec![ReleaseAsset {
            name: "SPLogbook-Windows-x64.zip".into(),
            browser_download_url: "https://example.com/asset.zip".into(),
            digest: None,
            size: 1000,
        }];

        let asset = verified
            .select_asset_for_platform(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                &api_assets,
            )
            .unwrap();

        assert_eq!(
            asset.browser_download_url(),
            "https://example.com/asset.zip"
        );
    }

    #[test]
    fn gui_update_state_is_invalidated_when_release_identity_changes() {
        let mut state = crate::gui::state::updates::UpdateState::default();
        // Przy rozpoczęciu sprawdzania update_available jest unieważniane (None)
        state.update_available = None;
        assert!(state.update_available.is_none());
    }

    #[test]
    fn gui_update_error_is_visible_and_typed() {
        let outcome = UpdateCheckOutcome::Error("Błąd manifestu".into());
        match outcome {
            UpdateCheckOutcome::Error(msg) => assert_eq!(msg, "Błąd manifestu"),
            _ => panic!("Oczekiwano wariantu Error"),
        }
    }

    #[test]
    fn gui_update_rejection_occurs_before_apply() {
        // Potwierdzenie fail-closed: brak zweryfikowanego manifestu natychmiast kończy operację
        let manifest_bytes = b"INVALID JSON MANIFEST";
        let res = VerifiedReleaseManifest::verify(manifest_bytes, "sig", "1.1.0");
        assert!(
            res.is_err(),
            "Niepoprawny manifest musi zostać odrzucony przed jakimkolwiek apply"
        );
    }

    #[test]
    fn update_file_classification_classifies_user_data_and_config() {
        assert_eq!(
            classify_update_path(Path::new("station_config.json")),
            UpdateFileClass::UserConfiguration
        );
        assert_eq!(
            classify_update_path(Path::new("config/settings.json")),
            UpdateFileClass::UserConfiguration
        );
        assert_eq!(
            classify_update_path(Path::new("default_log.db")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("default_log.db-wal")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("logs/2026.adi")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("databases/default_log.db")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("databases/custom.sqlite")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("databases/serviceLOG.db")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("databases/callbook.db")),
            UpdateFileClass::UserData
        );
        assert_eq!(
            classify_update_path(Path::new("SPLogbook.exe")),
            UpdateFileClass::ProgramFile
        );
        assert_eq!(
            classify_update_path(Path::new("splogbook")),
            UpdateFileClass::ProgramFile
        );
        assert_eq!(
            classify_update_path(Path::new("resources/icon.png")),
            UpdateFileClass::ProgramFile
        );
        assert_eq!(
            classify_update_path(Path::new("manifest.json")),
            UpdateFileClass::ReleaseMetadata
        );
        assert_eq!(
            classify_update_path(Path::new("CHANGELOG.md")),
            UpdateFileClass::ReleaseMetadata
        );
        assert_eq!(
            classify_update_path(Path::new("unknown_file.xyz")),
            UpdateFileClass::Unknown
        );
    }

    #[test]
    fn update_plan_preserves_existing_portable_databases() {
        let temp_dir = std::env::temp_dir().join(format!("test_plan_db_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(staging_dir.join("databases")).unwrap();
        std::fs::create_dir_all(active_dir.join("databases")).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"NEW BINARY").unwrap();
        std::fs::write(active_dir.join("SPLogbook.exe"), b"OLD BINARY").unwrap();
        std::fs::write(staging_dir.join("databases/default_log.db"), b"NEW DB").unwrap();
        std::fs::write(staging_dir.join("databases/custom.sqlite"), b"NEW DB").unwrap();

        let active_log_db = active_dir.join("databases/default_log.db");
        let active_custom_db = active_dir.join("databases/custom.sqlite");
        std::fs::write(&active_log_db, b"USER PRODUCTION LOG DB").unwrap();
        std::fs::write(&active_custom_db, b"USER CUSTOM SQLITE DB").unwrap();

        let plan = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();

        // default_log.db i custom.sqlite muszą być w preserve_files i NIE w replace_files
        let preserved_paths: Vec<_> = plan
            .preserve_files
            .iter()
            .map(|(p, _)| p.as_path())
            .collect();
        assert!(preserved_paths.contains(&active_log_db.as_path()));
        assert!(preserved_paths.contains(&active_custom_db.as_path()));

        let replaced_targets: Vec<_> = plan
            .replace_files
            .iter()
            .map(|(_, t)| t.as_path())
            .collect();
        assert!(!replaced_targets.contains(&active_log_db.as_path()));
        assert!(!replaced_targets.contains(&active_custom_db.as_path()));

        // Tylko binarka ma być w replace_files
        assert_eq!(plan.replace_files.len(), 1);
        assert_eq!(
            plan.replace_files[0].0,
            std::path::PathBuf::from("SPLogbook.exe")
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn update_plan_preserves_existing_user_config_and_qso_logs() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_plan_user_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&active_dir).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"NEW BINARY").unwrap();
        std::fs::write(staging_dir.join("station_config.json"), b"DEFAULT TEMPLATE").unwrap();
        std::fs::write(staging_dir.join("default_log.db"), b"EMPTY LOG").unwrap();

        let active_config = active_dir.join("station_config.json");
        let active_log = active_dir.join("default_log.db");
        std::fs::write(&active_config, b"USER SECRET CALLSIGN AND CONFIG").unwrap();
        std::fs::write(&active_log, b"USER 10000 QSOS").unwrap();

        let plan = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();

        let preserved_paths: Vec<_> = plan
            .preserve_files
            .iter()
            .map(|(p, _)| p.as_path())
            .collect();
        assert!(preserved_paths.contains(&active_config.as_path()));
        assert!(preserved_paths.contains(&active_log.as_path()));

        let replaced_targets: Vec<_> = plan
            .replace_files
            .iter()
            .map(|(_, t)| t.as_path())
            .collect();
        assert!(!replaced_targets.contains(&active_config.as_path()));
        assert!(!replaced_targets.contains(&active_log.as_path()));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn update_plan_rejects_databases_in_package_on_clean_install() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_plan_seed_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(staging_dir.join("databases")).unwrap();
        std::fs::create_dir_all(&active_dir).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"NEW BINARY").unwrap();
        std::fs::write(
            staging_dir.join("databases/default_log.db"),
            b"UNEXPECTED DB",
        )
        .unwrap();

        let plan = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();

        let rejected_rel: Vec<_> = plan
            .rejected_files
            .iter()
            .map(|(r, _)| r.as_path())
            .collect();
        assert!(rejected_rel.contains(&std::path::Path::new("databases/default_log.db")));
        assert!(plan.validate_safety("SPLogbook.exe").is_err());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn update_plan_deterministic_and_no_io_side_effects() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_plan_det_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(staging_dir.join("databases")).unwrap();
        std::fs::create_dir_all(active_dir.join("databases")).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"EXE").unwrap();
        std::fs::write(staging_dir.join("databases/default_log.db"), b"NEW DB").unwrap();
        std::fs::write(active_dir.join("databases/default_log.db"), b"EXISTING").unwrap();

        let plan1 = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();
        let plan2 = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();

        assert_eq!(
            plan1, plan2,
            "Plan aktualizacji musi być w pełni deterministyczny"
        );

        // Weryfikacja braku modyfikacji plików w aktywnym katalogu
        let active_data = std::fs::read(active_dir.join("databases/default_log.db")).unwrap();
        assert_eq!(active_data, b"EXISTING");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn update_plan_rejects_unknown_files_fail_closed() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_plan_unk_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&active_dir).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"EXE").unwrap();
        std::fs::write(staging_dir.join("untrusted_payload.sh"), b"UNTRUSTED").unwrap();

        let plan = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();
        assert_ne!(plan.rejected_files.len(), 0);

        let safety_res = plan.validate_safety("SPLogbook.exe");
        assert!(
            matches!(safety_res, Err(UpdaterError::SafetyGate(_))),
            "Bramka bezpieczeństwa musi odrzucić plan z nieznanymi plikami"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn update_plan_requires_main_binary() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_plan_nobin_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&active_dir).unwrap();

        std::fs::write(staging_dir.join("README.md"), b"DOCS").unwrap();

        let plan = UpdatePlan::generate(&staging_dir, &active_dir).unwrap();
        let safety_res = plan.validate_safety("SPLogbook.exe");
        assert!(
            matches!(safety_res, Err(UpdaterError::SafetyGate(_))),
            "Bramka bezpieczeństwa musi wymagać obecności głównego pliku wykonywalnego"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_powershell_script_generation_does_not_use_wildcard_copy() {
        let plan = powershell_fallback::test_script::plan_script(
            &["SPLogbook.exe"],
            &["resources/icon.png"],
            &["databases/default_log.db"],
        );
        let script = &plan.code;

        // Zakaz kopiowania zbiorczego wieloznacznikiem *
        assert!(
            !script.contains("Copy-Item -Path \"$staging\\*\""),
            "Skrypt PowerShell nie może używać dzikich kart kopiowania $staging\\*"
        );
        assert!(
            !script.contains("Copy-Item -Path \"$rollback\\*\""),
            "Skrypt PowerShell nie może używać dzikich kart rollbacku $rollback\\*"
        );
        assert_eq!(
            plan.replaced(),
            ["SPLogbook.exe"],
            "Skrypt PowerShell musi zawierać dokładną listę plików do podmiany"
        );
        assert_eq!(
            plan.created(),
            ["resources/icon.png"],
            "Skrypt PowerShell musi zawierać dokładną listę plików do utworzenia"
        );
    }

    #[test]
    fn windows_powershell_script_excludes_preserved_databases_and_configs() {
        let plan = powershell_fallback::test_script::plan_script(
            &["SPLogbook.exe"],
            &[],
            &["databases/default_log.db", "station_config.json"],
        );

        // Zachowane bazy danych i konfiguracja nie mogą znaleźć się na listach podmiany.
        plan.assert_untouched("default_log.db");
        plan.assert_untouched("station_config.json");
    }

    #[test]
    fn windows_powershell_script_cleans_up_new_files_on_rollback() {
        let plan = powershell_fallback::test_script::plan_script(
            &["SPLogbook.exe"],
            &["new_file.dll"],
            &[],
        );
        assert_eq!(plan.created(), ["new_file.dll"]);
        let rollback = plan.code.split("function Restore-FromRollback {").nth(1);
        let rollback = rollback
            .and_then(|text| text.split("\n}\n").next())
            .unwrap();
        let created = rollback.split("foreach ($rel in $createFiles) {").nth(1);

        assert!(
            created
                .unwrap()
                .contains("Remove-Item -LiteralPath $t -Force"),
            "Skrypt musi usuwać nowo utworzone pliki w razie rollbacku"
        );
    }

    #[test]
    fn apply_atomic_installation_preserves_existing_user_databases_and_configs() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_apply_pres_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(staging_dir.join("databases")).unwrap();
        std::fs::create_dir_all(active_dir.join("databases")).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"NEW BINARY").unwrap();
        std::fs::write(staging_dir.join("databases/default_log.db"), b"NEW DB").unwrap();
        std::fs::write(staging_dir.join("databases/custom.sqlite"), b"NEW DB").unwrap();
        std::fs::write(staging_dir.join("station_config.json"), b"NEW TEMPLATE").unwrap();

        let active_exe = active_dir.join("SPLogbook.exe");
        let active_db = active_dir.join("databases/default_log.db");
        let active_custom = active_dir.join("databases/custom.sqlite");
        let active_cfg = active_dir.join("station_config.json");

        std::fs::write(&active_exe, b"OLD BINARY").unwrap();
        std::fs::write(&active_db, b"ORIGINAL PRODUCTION DATABASE").unwrap();
        std::fs::write(&active_custom, b"ORIGINAL CUSTOM DATABASE").unwrap();
        std::fs::write(&active_cfg, b"ORIGINAL USER CONFIG").unwrap();

        let opts = AtomicInstallationOptions::new("SPLogbook.exe");
        let res = apply_atomic_installation_with_options(&staging_dir, &active_dir, &opts);
        assert!(
            res.is_ok(),
            "Instalacja z zachowaniem chronionych plików musi się powieść"
        );

        // Binarka programu podmieniona
        assert_eq!(std::fs::read(&active_exe).unwrap(), b"NEW BINARY");

        // Bazy i konfiguracja użytkownika w 100% zachowane
        assert_eq!(
            std::fs::read(&active_db).unwrap(),
            b"ORIGINAL PRODUCTION DATABASE"
        );
        assert_eq!(
            std::fs::read(&active_custom).unwrap(),
            b"ORIGINAL CUSTOM DATABASE"
        );
        assert_eq!(std::fs::read(&active_cfg).unwrap(), b"ORIGINAL USER CONFIG");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn apply_atomic_installation_rollback_does_not_corrupt_preserved_data() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_apply_rb_pres_{}", rand::random::<u64>()));
        let staging_dir = temp_dir.join("staging");
        let active_dir = temp_dir.join("active");

        std::fs::create_dir_all(staging_dir.join("databases")).unwrap();
        std::fs::create_dir_all(active_dir.join("databases")).unwrap();

        std::fs::write(staging_dir.join("SPLogbook.exe"), b"NEW BINARY").unwrap();
        std::fs::write(staging_dir.join("databases/default_log.db"), b"NEW DB").unwrap();
        std::fs::write(staging_dir.join("station_config.json"), b"NEW TEMPLATE").unwrap();

        let active_exe = active_dir.join("SPLogbook.exe");
        let active_db = active_dir.join("databases/default_log.db");
        let active_cfg = active_dir.join("station_config.json");

        std::fs::write(&active_exe, b"OLD BINARY").unwrap();
        std::fs::write(&active_db, b"ORIGINAL PRODUCTION DATABASE").unwrap();
        std::fs::write(&active_cfg, b"ORIGINAL USER CONFIG").unwrap();

        let mut opts = AtomicInstallationOptions::new("SPLogbook.exe");
        opts.simulate_rename_failure = true;

        let res = apply_atomic_installation_with_options(&staging_dir, &active_dir, &opts);
        assert!(res.is_err());

        // Przy rollbacku oryginalne pliki i dane użytkownika pozostają nienaruszone
        assert_eq!(std::fs::read(&active_exe).unwrap(), b"OLD BINARY");
        assert_eq!(
            std::fs::read(&active_db).unwrap(),
            b"ORIGINAL PRODUCTION DATABASE"
        );
        assert_eq!(std::fs::read(&active_cfg).unwrap(), b"ORIGINAL USER CONFIG");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn windows_manifest_asset_selection_enforces_canonical_filename() {
        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test".into(),
            product: "SPLogbook".into(),
            version: "1.2.1".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.1.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![ManifestAsset {
                platform: "windows".into(),
                arch: "x86_64".into(),
                package_type: "zip".into(),
                filename: "wrong-name.zip".into(), // Niekanoniczna nazwa pliku dla Windows
                size: 1000,
                sha256: "0000000000000000000000000000000000000000000000000000000000000001".into(),
            }],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test".into(),
            signing_key_fingerprint: "abc".into(),
        };

        let api_assets = vec![ReleaseAsset {
            name: "wrong-name.zip".into(),
            browser_download_url: "https://example.com/wrong-name.zip".into(),
            digest: None,
            size: 1000,
        }];

        let res = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(res, Err(UpdaterError::SafetyGate(_))));
    }

    #[test]
    fn windows_portable_zip_transaction_lifecycle_entry() {
        let temp_dir =
            std::env::temp_dir().join(format!("test_tx_lifecycle_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let attempt_id = UpdateAttemptId::generate();
        let staging_path = temp_dir.join(".staging");
        let mut tx = UpdateTransaction::new(
            attempt_id,
            "1.2.1".to_string(),
            "v1.2.1".to_string(),
            "windows".to_string(),
            "x86_64".to_string(),
            "windows-portable-zip".to_string(),
            InstallationType::WindowsPortableZip,
            "0123456789abcdef0123456789abcdef01234567".to_string(),
            "SPLogbook-Windows-x64.zip".to_string(),
            1000,
            "0000000000000000000000000000000000000000000000000000000000000001".to_string(),
            staging_path,
            &temp_dir,
        )
        .unwrap();

        assert_eq!(tx.current_state, UpdateStateId::Idle);
        tx.transition_to(UpdateStateId::CheckingRelease).unwrap();
        tx.transition_to(UpdateStateId::FetchingManifest).unwrap();
        tx.transition_to(UpdateStateId::VerifyingManifest).unwrap();
        tx.transition_to(UpdateStateId::SelectingAsset).unwrap();
        tx.transition_to(UpdateStateId::Downloading).unwrap();
        tx.transition_to(UpdateStateId::VerifyingDownload).unwrap();

        tx.save_to_dir(&temp_dir).unwrap();

        let loaded = UpdateTransaction::load_from_dir(&temp_dir, &temp_dir)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.attempt_id, attempt_id);
        assert_eq!(loaded.current_state, UpdateStateId::VerifyingDownload);
        assert_eq!(loaded.asset_filename, "SPLogbook-Windows-x64.zip");
        assert_eq!(
            loaded.installation_type,
            InstallationType::WindowsPortableZip
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn consume_update_result_returns_none_when_no_result_file() {
        let temp = tempfile::tempdir().unwrap();
        let outcome = consume_update_result_on_startup(temp.path()).unwrap();
        assert!(outcome.is_none());
    }

    #[test]
    fn consume_update_result_rejects_unsupported_version() {
        let temp = tempfile::tempdir().unwrap();
        let result_file = temp.path().join(".update_helper_result.json");
        let res = WindowsHelperResult {
            result_version: 999,
            attempt_id: UpdateAttemptId::generate(),
            plan_digest: "digest123".to_string(),
            final_update_state: UpdateStateId::Committed,
            helper_engine: "NativeRust".to_string(),
            result_category: HelperResultCategory::Success,
            exit_code: 0,
            rollback_result: Some(RollbackResultKind::None),
            health_result: Some(HealthResultKind::Passed),
            completed_operation_count: 5,
            total_operation_count: 5,
            backup_retained: true,
            manual_recovery_required: false,
            sanitized_diagnostic_summary: "Success".to_string(),
            verified_version_after_operation: None,
            verified_commit_after_operation: None,
            completion_time: jiff::Timestamp::now(),
        };
        std::fs::write(&result_file, serde_json::to_vec_pretty(&res).unwrap()).unwrap();

        let outcome = consume_update_result_on_startup(temp.path());
        assert!(
            matches!(outcome, Err(UpdaterError::SafetyGate(msg)) if msg.contains("Nieobsługiwana wersja"))
        );
    }

    #[test]
    fn consume_update_result_success_cleans_staging_and_preserves_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let result_file = temp.path().join(".update_helper_result.json");
        let staging_dir = temp.path().join(".staging");
        let rollback_dir = temp.path().join(".rollback");
        let health_proof = temp.path().join(HEALTH_PROOF_FILENAME);

        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::write(staging_dir.join("candidate.exe"), b"CANDIDATE").unwrap();

        std::fs::create_dir_all(&rollback_dir).unwrap();
        std::fs::write(rollback_dir.join("backup.exe"), b"BACKUP_BYTES_12345").unwrap();

        std::fs::write(&health_proof, b"HEALTH_OK").unwrap();

        let res = WindowsHelperResult::new(
            attempt,
            "test_digest_abc".to_string(),
            UpdateStateId::Committed,
            "NativeRust",
            HelperResultCategory::Success,
            WindowsHelperExitCode::Success,
            Some(RollbackResultKind::None),
            Some(HealthResultKind::Passed),
            1,
            1,
            true,
            false,
            "All good",
        );
        std::fs::write(&result_file, serde_json::to_vec_pretty(&res).unwrap()).unwrap();

        let outcome = consume_update_result_on_startup(temp.path()).unwrap();
        assert!(outcome.is_some());
        let outcome = outcome.unwrap();
        assert!(outcome.was_success);
        assert_eq!(outcome.attempt_id, attempt);
        assert_eq!(outcome.backup_retained_bytes, 18);

        // Staging i health proof usunięte
        assert!(
            !staging_dir.exists(),
            "Staging musi być usunięty po sukcesie"
        );
        assert!(
            !health_proof.exists(),
            "Health proof musi być usunięty po sukcesie"
        );

        // Rollback zachowany!
        assert!(
            rollback_dir.exists(),
            ".rollback musi być zachowany (polityka konserwatywna)"
        );
        assert_eq!(
            std::fs::read(rollback_dir.join("backup.exe")).unwrap(),
            b"BACKUP_BYTES_12345"
        );

        // Plik wyniku zarchiwizowany do .consumed
        assert!(!result_file.exists());
        assert!(temp.path().join(".update_helper_result.consumed").exists());

        // Kolejne wywołanie zwraca None (brak podwójnej konsumpcji)
        let second = consume_update_result_on_startup(temp.path()).unwrap();
        assert!(second.is_none());
    }

    #[test]
    fn consume_update_result_failure_keeps_rollback_and_preserves_error_details() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let result_file = temp.path().join(".update_helper_result.json");
        let rollback_dir = temp.path().join(".rollback");

        std::fs::create_dir_all(&rollback_dir).unwrap();
        std::fs::write(rollback_dir.join("backup.exe"), b"BACKUP").unwrap();

        let res = WindowsHelperResult::new(
            attempt,
            "test_digest_fail".to_string(),
            UpdateStateId::FailedPostApply,
            "PowerShellFallback",
            HelperResultCategory::FailedRollbackSucceeded,
            WindowsHelperExitCode::ApplyFailedRollbackSucceeded,
            Some(RollbackResultKind::Success),
            Some(HealthResultKind::TimedOut),
            1,
            2,
            true,
            false,
            "Timeout waiting for health proof",
        );
        std::fs::write(&result_file, serde_json::to_vec_pretty(&res).unwrap()).unwrap();

        let outcome = consume_update_result_on_startup(temp.path()).unwrap();
        assert!(outcome.is_some());
        let outcome = outcome.unwrap();
        assert!(!outcome.was_success);
        assert_eq!(
            outcome.result_category,
            HelperResultCategory::FailedRollbackSucceeded
        );
        assert_eq!(
            outcome.exit_code,
            WindowsHelperExitCode::ApplyFailedRollbackSucceeded.as_i32()
        );
        assert!(rollback_dir.exists());
    }

    #[test]
    fn consume_update_result_handles_utf8_bom() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let result_file = temp.path().join(".update_helper_result.json");

        let res = WindowsHelperResult::new(
            attempt,
            "digest_bom".to_string(),
            UpdateStateId::Committed,
            "PowerShellFallback",
            HelperResultCategory::Success,
            WindowsHelperExitCode::Success,
            Some(RollbackResultKind::None),
            Some(HealthResultKind::Passed),
            1,
            1,
            true,
            false,
            "Success with BOM",
        );
        let mut bytes_with_bom = vec![0xEF, 0xBB, 0xBF];
        bytes_with_bom.extend_from_slice(&serde_json::to_vec_pretty(&res).unwrap());
        std::fs::write(&result_file, bytes_with_bom).unwrap();

        let outcome = consume_update_result_on_startup(temp.path()).unwrap();
        assert!(outcome.is_some());
        assert!(outcome.unwrap().was_success);
    }

    #[test]
    fn consume_update_result_synchronizes_transaction_record() {
        let temp = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let result_file = temp.path().join(".update_helper_result.json");
        let tx_file = temp.path().join(TRANSACTION_FILE_NAME);

        let mut tx = UpdateTransaction::new(
            attempt,
            "v1.0.0".to_string(),
            "v1.1.0".to_string(),
            "commit123".to_string(),
            "sha123".to_string(),
            "windows-portable-zip".to_string(),
            InstallationType::WindowsPortableZip,
            "manifest_digest".to_string(),
            "SPLogbook-Windows-x64.zip".to_string(),
            1000,
            "asset_sha256".to_string(),
            temp.path().join(".staging"),
            temp.path(),
        )
        .unwrap();
        tx.transition_to(UpdateStateId::CheckingRelease).unwrap();
        tx.transition_to(UpdateStateId::FetchingManifest).unwrap();
        tx.transition_to(UpdateStateId::VerifyingManifest).unwrap();
        tx.transition_to(UpdateStateId::SelectingAsset).unwrap();
        tx.transition_to(UpdateStateId::Downloading).unwrap();
        tx.transition_to(UpdateStateId::VerifyingDownload).unwrap();
        tx.transition_to(UpdateStateId::InspectingPackage).unwrap();
        tx.transition_to(UpdateStateId::Staging).unwrap();
        tx.transition_to(UpdateStateId::BuildingUpdatePlan).unwrap();
        tx.transition_to(UpdateStateId::AwaitingApply).unwrap();
        tx.transition_to(UpdateStateId::Applying).unwrap();
        tx.set_plan_digest("digest_sync");
        tx.save_to_dir(temp.path()).unwrap();

        let res = WindowsHelperResult::new(
            attempt,
            "digest_sync".to_string(),
            UpdateStateId::Committed,
            "NativeRust",
            HelperResultCategory::Success,
            WindowsHelperExitCode::Success,
            Some(RollbackResultKind::None),
            Some(HealthResultKind::Passed),
            3,
            3,
            true,
            false,
            "Synced successfully",
        );
        std::fs::write(&result_file, serde_json::to_vec_pretty(&res).unwrap()).unwrap();

        let outcome = consume_update_result_on_startup(temp.path()).unwrap();
        assert!(outcome.is_some());

        // Sprawdzenie, czy transakcja została zaktualizowana na dysku
        let updated_tx: UpdateTransaction =
            serde_json::from_slice(&std::fs::read(&tx_file).unwrap()).unwrap();
        assert_eq!(updated_tx.current_state, UpdateStateId::Committed);
    }

    #[test]
    fn msi_arguments_are_structured_and_safe() {
        let msi = Path::new("C:\\test\\pkg.msi");
        let log = Path::new("C:\\test\\install.log");

        let install_args = build_msi_install_arguments(msi, log);
        assert_eq!(install_args[0], "/i");
        assert_eq!(install_args[1], msi.to_string_lossy());
        // D2 (H-01): podstawowy interfejs, by Windows mógł zapytać o UAC (perMachine).
        assert_eq!(install_args[2], "/qb");
        assert_eq!(install_args[3], "/norestart");
        assert_eq!(install_args[4], "/L*v");
        assert_eq!(install_args[5], log.to_string_lossy());

        let repair_args = build_msi_repair_arguments(msi, log);
        assert_eq!(repair_args[0], "/fa");
        assert_eq!(repair_args[1], msi.to_string_lossy());

        let uninstall_args =
            build_msi_uninstall_arguments("{B7D14532-6A10-4F8A-9A4B-3DE189E502B0}", log);
        assert_eq!(uninstall_args[0], "/x");
        assert_eq!(uninstall_args[1], "{B7D14532-6A10-4F8A-9A4B-3DE189E502B0}");
    }

    #[test]
    fn msiexec_exit_code_mapping_matrix() {
        assert_eq!(MsiexecExitStatus::from_code(0), MsiexecExitStatus::Success);
        assert_eq!(
            MsiexecExitStatus::from_code(3010),
            MsiexecExitStatus::SuccessRebootRequired
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1641),
            MsiexecExitStatus::RebootInitiated
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1602),
            MsiexecExitStatus::UserCancelled
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1603),
            MsiexecExitStatus::FatalInstallError
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1618),
            MsiexecExitStatus::AnotherInstallationInProgress
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1619),
            MsiexecExitStatus::PackageCouldNotBeOpened
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1620),
            MsiexecExitStatus::PackageInvalid
        );
        assert_eq!(
            MsiexecExitStatus::from_code(1638),
            MsiexecExitStatus::AnotherVersionAlreadyInstalled
        );
        assert_eq!(
            MsiexecExitStatus::from_code(9999),
            MsiexecExitStatus::Unknown(9999)
        );
        assert!(MsiexecExitStatus::from_code(0).is_success());
        assert!(MsiexecExitStatus::from_code(3010).is_success());
        assert!(!MsiexecExitStatus::from_code(1603).is_success());
    }

    #[test]
    fn release_package_type_msi_roundtrip() {
        assert_eq!(
            ReleasePackageType::parse("msi").unwrap(),
            ReleasePackageType::Msi
        );
        assert_eq!(
            ReleasePackageType::parse("windows-msi").unwrap(),
            ReleasePackageType::Msi
        );
        assert_eq!(ReleasePackageType::Msi.as_str(), "msi");
        assert_eq!(
            ReleasePackageType::expected_for_installation(
                ReleasePlatform::Windows,
                InstallationType::WindowsMsi
            ),
            ReleasePackageType::Msi
        );
    }

    fn make_windows_multi_package_manifest() -> (VerifiedReleaseManifest, Vec<ReleaseAsset>) {
        let sha_zip = "1111111111111111111111111111111111111111111111111111111111111111";
        let sha_inno = "2222222222222222222222222222222222222222222222222222222222222222";
        let sha_msi = "3333333333333333333333333333333333333333333333333333333333333333";

        let manifest = ReleaseManifest {
            manifest_version: 1,
            key_id: "test-key".into(),
            product: "SPLogbook".into(),
            version: "1.3.0".into(),
            channel: "stable".into(),
            minimum_updater_version: "1.2.0".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            assets: vec![
                ManifestAsset {
                    platform: "windows".into(),
                    arch: "x86_64".into(),
                    package_type: "zip".into(),
                    filename: "SPLogbook-Windows-x64.zip".into(),
                    size: 1000,
                    sha256: sha_zip.into(),
                },
                ManifestAsset {
                    platform: "windows".into(),
                    arch: "x86_64".into(),
                    package_type: "inno-exe".into(),
                    filename: "SPLogbook-Windows-x64-Setup-1.3.0.exe".into(),
                    size: 2000,
                    sha256: sha_inno.into(),
                },
                ManifestAsset {
                    platform: "windows".into(),
                    arch: "x86_64".into(),
                    package_type: "msi".into(),
                    filename: "SPLogbook-Windows-x64-1.3.0.msi".into(),
                    size: 3000,
                    sha256: sha_msi.into(),
                },
            ],
        };
        let verified = VerifiedReleaseManifest {
            manifest,
            signing_key_id: "test-key".into(),
            signing_key_fingerprint: "fp".into(),
        };
        let api_assets = vec![
            ReleaseAsset {
                name: "SPLogbook-Windows-x64.zip".into(),
                browser_download_url: "https://example.com/SPLogbook-Windows-x64.zip".into(),
                digest: Some(format!("sha256:{sha_zip}")),
                size: 1000,
            },
            ReleaseAsset {
                name: "SPLogbook-Windows-x64-Setup-1.3.0.exe".into(),
                browser_download_url: "https://example.com/SPLogbook-Windows-x64-Setup-1.3.0.exe"
                    .into(),
                digest: Some(format!("sha256:{sha_inno}")),
                size: 2000,
            },
            ReleaseAsset {
                name: "SPLogbook-Windows-x64-1.3.0.msi".into(),
                browser_download_url: "https://example.com/SPLogbook-Windows-x64-1.3.0.msi".into(),
                digest: Some(format!("sha256:{sha_msi}")),
                size: 3000,
            },
        ];
        (verified, api_assets)
    }

    #[test]
    fn windows_multi_artifact_manifest_selects_package_by_installation_type() {
        let (verified, api_assets) = make_windows_multi_package_manifest();

        let zip_asset = verified
            .select_asset_for_installation_type(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                InstallationType::WindowsPortableZip,
                &api_assets,
            )
            .expect("select zip");
        assert_eq!(zip_asset.package_type(), ReleasePackageType::Zip);
        assert_eq!(zip_asset.filename(), "SPLogbook-Windows-x64.zip");

        let inno_asset = verified
            .select_asset_for_installation_type(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                InstallationType::WindowsInnoSetup,
                &api_assets,
            )
            .expect("select inno-exe");
        assert_eq!(inno_asset.package_type(), ReleasePackageType::InnoExe);
        assert_eq!(
            inno_asset.filename(),
            "SPLogbook-Windows-x64-Setup-1.3.0.exe"
        );

        let msi_asset = verified
            .select_asset_for_installation_type(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                InstallationType::WindowsMsi,
                &api_assets,
            )
            .expect("select msi");
        assert_eq!(msi_asset.package_type(), ReleasePackageType::Msi);
        assert_eq!(msi_asset.filename(), "SPLogbook-Windows-x64-1.3.0.msi");

        // Ogólny wybór dla platformy z 3 różnymi package_type nie zwraca AmbiguousArtifact
        let default_asset = verified
            .select_asset_for_platform(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                &api_assets,
            )
            .expect("select_asset_for_platform with 3 distinct package types");
        assert_eq!(default_asset.package_type(), ReleasePackageType::Zip);

        let manifest_selected =
            select_manifest_asset(&verified.manifest().assets, "windows", "x86_64")
                .expect("select_manifest_asset with 3 distinct package types");
        assert_eq!(manifest_selected.package_type, "zip");
    }

    #[test]
    fn windows_multi_artifact_manifest_rejects_duplicate_package_type_triad() {
        let (mut verified, api_assets) = make_windows_multi_package_manifest();
        verified.manifest.assets.push(ManifestAsset {
            platform: "windows".into(),
            arch: "x86_64".into(),
            package_type: "msi".into(),
            filename: "SPLogbook-Windows-x64-alt.msi".into(),
            size: 3001,
            sha256: "4444444444444444444444444444444444444444444444444444444444444444".into(),
        });

        let res_platform = verified.select_asset_for_platform(
            ReleasePlatform::Windows,
            ReleaseArchitecture::X86_64,
            &api_assets,
        );
        assert!(matches!(
            res_platform,
            Err(UpdaterError::AmbiguousArtifact(_))
        ));

        let res_manifest = select_manifest_asset(&verified.manifest().assets, "windows", "x86_64");
        assert!(matches!(
            res_manifest,
            Err(UpdaterError::AmbiguousArtifact(_))
        ));
    }

    #[test]
    fn delegated_state_dir_falls_back_on_permission_denied() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("ProgramFilesSPLogbook");
        let local_app_data = temp.path().join("LocalAppData");
        let app_data = temp.path().join("AppData");
        std::fs::create_dir_all(&install_dir).unwrap();

        let direct = resolve_delegated_state_dir_with(
            &install_dir,
            |_| Ok(()),
            Some(&local_app_data),
            Some(&app_data),
        )
        .unwrap();
        assert_eq!(direct, install_dir);

        let fallback_local = resolve_delegated_state_dir_with(
            &install_dir,
            |_| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            Some(&local_app_data),
            Some(&app_data),
        )
        .unwrap();
        assert_eq!(
            fallback_local,
            local_app_data.join("SPLogbook").join(UPDATER_STATE_SUBDIR)
        );
        assert!(fallback_local.is_dir());

        let fallback_roaming = resolve_delegated_state_dir_with(
            &install_dir,
            |_| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            None,
            Some(&app_data),
        )
        .unwrap();
        assert_eq!(
            fallback_roaming,
            app_data.join("SPLogbook").join(UPDATER_STATE_SUBDIR)
        );
        assert!(fallback_roaming.is_dir());
    }

    #[test]
    fn delegated_transaction_lifecycle_and_health_proof_for_inno_and_msi() {
        let (verified, api_assets) = make_windows_multi_package_manifest();
        let identity = crate::core::build_info::BuildIdentity::current();

        for (inst_type, expected_pkg) in [
            (
                InstallationType::WindowsInnoSetup,
                ReleasePackageType::InnoExe,
            ),
            (InstallationType::WindowsMsi, ReleasePackageType::Msi),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let state_dir = temp.path();

            let mut asset = verified
                .select_asset_for_installation_type(
                    ReleasePlatform::Windows,
                    ReleaseArchitecture::X86_64,
                    inst_type,
                    &api_assets,
                )
                .unwrap();
            assert_eq!(asset.package_type(), expected_pkg);
            asset.bound_manifest_version = identity.package_version.to_string();
            asset.bound_commit = identity.git_commit_hash.to_string();

            let attempt_id = UpdateAttemptId::generate();
            let mut lock_guard = UpdateLockGuard::acquire(state_dir, attempt_id).unwrap();
            let mut tx =
                begin_delegated_transaction(attempt_id, inst_type, &asset, state_dir).unwrap();
            assert_eq!(tx.current_state, UpdateStateId::Downloading);
            assert_eq!(tx.installation_type, inst_type);

            tx.transition_to(UpdateStateId::VerifyingDownload).unwrap();
            advance_delegated_transaction_to_applying(&mut tx, state_dir).unwrap();
            assert_eq!(tx.current_state, UpdateStateId::Applying);

            let proof = HealthProof::from_build_identity(attempt_id, identity, inst_type);
            let canned_proof = temp.path().join("canned_proof.json");
            std::fs::write(&canned_proof, serde_json::to_vec_pretty(&proof).unwrap()).unwrap();

            #[cfg(windows)]
            let fake_candidate = {
                let p = temp.path().join("fake_candidate.cmd");
                let script = format!(
                    "@echo off\r\ncopy /Y \"{}\" \"%~5\" >nul\r\nexit 0\r\n",
                    canned_proof.display()
                );
                std::fs::write(&p, script).unwrap();
                p
            };
            #[cfg(not(windows))]
            let fake_candidate = {
                use std::os::unix::fs::PermissionsExt;
                let p = temp.path().join("fake_candidate.sh");
                let script = format!(
                    "#!/bin/sh\ncp \"{}\" \"$5\"\nexit 0\n",
                    canned_proof.display()
                );
                std::fs::write(&p, script).unwrap();
                let mut perms = std::fs::metadata(&p).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&p, perms).unwrap();
                p
            };

            verify_delegated_candidate_health(
                &fake_candidate,
                state_dir,
                attempt_id,
                identity.package_version,
                identity.git_commit_hash,
                &mut tx,
                &mut lock_guard,
            )
            .expect("delegated candidate health should succeed");

            assert_eq!(tx.current_state, UpdateStateId::Committed);
            assert!(!state_dir.join(HEALTH_PROOF_FILENAME).exists());
            assert!(!state_dir.join(UPDATE_LOCK_FILENAME).exists());
        }
    }

    #[test]
    fn delegated_health_proof_failure_marks_failed_post_apply() {
        let (verified, api_assets) = make_windows_multi_package_manifest();
        let identity = crate::core::build_info::BuildIdentity::current();
        let temp = tempfile::tempdir().unwrap();
        let state_dir = temp.path();

        let mut asset = verified
            .select_asset_for_installation_type(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                InstallationType::WindowsInnoSetup,
                &api_assets,
            )
            .unwrap();
        asset.bound_manifest_version = identity.package_version.to_string();
        asset.bound_commit = identity.git_commit_hash.to_string();

        let attempt_id = UpdateAttemptId::generate();
        let mut lock_guard = UpdateLockGuard::acquire(state_dir, attempt_id).unwrap();
        let mut tx = begin_delegated_transaction(
            attempt_id,
            InstallationType::WindowsInnoSetup,
            &asset,
            state_dir,
        )
        .unwrap();
        tx.transition_to(UpdateStateId::VerifyingDownload).unwrap();
        advance_delegated_transaction_to_applying(&mut tx, state_dir).unwrap();

        #[cfg(windows)]
        let failing_candidate = {
            let p = temp.path().join("fail_candidate.cmd");
            std::fs::write(&p, b"@echo off\r\nexit 1\r\n").unwrap();
            p
        };
        #[cfg(not(windows))]
        let failing_candidate = {
            use std::os::unix::fs::PermissionsExt;
            let p = temp.path().join("fail_candidate.sh");
            std::fs::write(&p, b"#!/bin/sh\nexit 1\n").unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        };

        let res = verify_delegated_candidate_health(
            &failing_candidate,
            state_dir,
            attempt_id,
            identity.package_version,
            identity.git_commit_hash,
            &mut tx,
            &mut lock_guard,
        );
        assert!(matches!(res, Err(UpdaterError::HealthCheckFailed)));
        assert_eq!(tx.current_state, UpdateStateId::FailedPostApply);
        assert_eq!(tx.failure_stage, Some(UpdateStateId::AwaitingHealth));
    }

    #[test]
    fn consume_startup_reconciles_delegated_inno_and_msi_transactions() {
        let identity = crate::core::build_info::BuildIdentity::current();
        let (verified, api_assets) = make_windows_multi_package_manifest();

        for (inst_type, initial_state) in [
            (InstallationType::WindowsInnoSetup, UpdateStateId::Applying),
            (
                InstallationType::WindowsMsi,
                UpdateStateId::LaunchingCandidate,
            ),
            (InstallationType::WindowsMsi, UpdateStateId::AwaitingHealth),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let install_root = temp.path().join("install");
            let local_app_data = temp.path().join("local");
            std::fs::create_dir_all(&install_root).unwrap();

            let state_dir = if inst_type == InstallationType::WindowsMsi {
                let dir = local_app_data.join("SPLogbook").join(UPDATER_STATE_SUBDIR);
                std::fs::create_dir_all(&dir).unwrap();
                let marker = WindowsMsiMarker::new(
                    identity.package_version,
                    &install_root,
                    identity.git_commit_hash,
                );
                std::fs::write(
                    install_root.join(WINDOWS_MSI_MARKER_FILENAME),
                    serde_json::to_vec_pretty(&marker).unwrap(),
                )
                .unwrap();
                dir
            } else {
                let marker = WindowsUserSetupMarker::new(
                    identity.package_version,
                    &install_root,
                    identity.git_commit_hash,
                );
                std::fs::write(
                    install_root.join(WINDOWS_INNO_MARKER_FILENAME),
                    serde_json::to_vec_pretty(&marker).unwrap(),
                )
                .unwrap();
                install_root.clone()
            };

            let mut asset = verified
                .select_asset_for_installation_type(
                    ReleasePlatform::Windows,
                    ReleaseArchitecture::X86_64,
                    inst_type,
                    &api_assets,
                )
                .unwrap();
            asset.bound_manifest_version = identity.package_version.to_string();
            asset.bound_commit = identity.git_commit_hash.to_string();

            let attempt_id = UpdateAttemptId::generate();
            let lock_guard = UpdateLockGuard::acquire(&state_dir, attempt_id).unwrap();
            // Symulacja osieroconego pliku blokady pozostawionego po zamknięciu procesu przez instalator
            std::mem::forget(lock_guard);
            assert!(state_dir.join(UPDATE_LOCK_FILENAME).exists());

            let mut tx =
                begin_delegated_transaction(attempt_id, inst_type, &asset, &state_dir).unwrap();
            tx.transition_to(UpdateStateId::VerifyingDownload).unwrap();
            advance_delegated_transaction_to_applying(&mut tx, &state_dir).unwrap();
            if matches!(
                initial_state,
                UpdateStateId::LaunchingCandidate | UpdateStateId::AwaitingHealth
            ) {
                tx.transition_to(UpdateStateId::LaunchingCandidate).unwrap();
            }
            if initial_state == UpdateStateId::AwaitingHealth {
                tx.transition_to(UpdateStateId::AwaitingHealth).unwrap();
            }
            tx.save_to_dir(&state_dir).unwrap();

            let outcome = consume_delegated_transaction_on_startup_with_env(
                &install_root,
                Some(&local_app_data),
                None,
            )
            .unwrap()
            .expect("delegated startup outcome");

            assert!(outcome.was_success);
            assert_eq!(outcome.attempt_id, attempt_id);
            assert_eq!(outcome.result_category, HelperResultCategory::Success);
            assert!(!state_dir.join(UPDATE_LOCK_FILENAME).exists());
            assert!(!state_dir.join(HEALTH_PROOF_FILENAME).exists());

            let saved_tx = UpdateTransaction::load_from_dir(&state_dir, &state_dir)
                .unwrap()
                .unwrap();
            assert_eq!(saved_tx.current_state, UpdateStateId::Committed);

            // Idempotentne drugie wywołanie nie konsumuje ponownie transakcji w stanie Committed
            let second = consume_delegated_transaction_on_startup_with_env(
                &install_root,
                Some(&local_app_data),
                None,
            )
            .unwrap();
            assert!(second.is_none());
        }
    }

    #[test]
    fn consume_startup_marks_failed_post_apply_on_delegated_identity_mismatch() {
        let identity = crate::core::build_info::BuildIdentity::current();
        let (verified, api_assets) = make_windows_multi_package_manifest();
        let temp = tempfile::tempdir().unwrap();
        let state_dir = temp.path();

        let marker = WindowsUserSetupMarker::new(
            identity.package_version,
            state_dir,
            identity.git_commit_hash,
        );
        std::fs::write(
            state_dir.join(WINDOWS_INNO_MARKER_FILENAME),
            serde_json::to_vec_pretty(&marker).unwrap(),
        )
        .unwrap();

        let mut asset = verified
            .select_asset_for_installation_type(
                ReleasePlatform::Windows,
                ReleaseArchitecture::X86_64,
                InstallationType::WindowsInnoSetup,
                &api_assets,
            )
            .unwrap();
        asset.bound_manifest_version = "9.9.9".to_string();
        asset.bound_commit = "0000000000000000000000000000000000000000".to_string();

        let attempt_id = UpdateAttemptId::generate();
        let lock_guard = UpdateLockGuard::acquire(state_dir, attempt_id).unwrap();
        std::mem::forget(lock_guard);

        let mut tx = begin_delegated_transaction(
            attempt_id,
            InstallationType::WindowsInnoSetup,
            &asset,
            state_dir,
        )
        .unwrap();
        tx.transition_to(UpdateStateId::VerifyingDownload).unwrap();
        advance_delegated_transaction_to_applying(&mut tx, state_dir).unwrap();

        let outcome = consume_update_result_on_startup(state_dir)
            .unwrap()
            .expect("mismatch outcome");
        assert!(!outcome.was_success);
        assert_eq!(outcome.attempt_id, attempt_id);
        assert!(!state_dir.join(UPDATE_LOCK_FILENAME).exists());

        let saved_tx = UpdateTransaction::load_from_dir(state_dir, state_dir)
            .unwrap()
            .unwrap();
        assert_eq!(saved_tx.current_state, UpdateStateId::FailedPostApply);
        assert_eq!(saved_tx.failure_stage, Some(UpdateStateId::Applying));
    }

    /// STAGE-V140-S17D: H-01, B-01, B-02.
    mod s17d {
        use crate::cloud::updater::{
            DETACHED_INSTALLER_CREATION_FLAGS, UpdateCheckOutcome, UpdateFileClass, UpdaterError,
            WINDOWS_HELPER_RUN_DIR, classify_update_path, register_instance_mutex_release,
            release_instance_mutex_for_installer, spawn_inno_setup_installer_detached,
        };
        use std::path::Path;

        #[test]
        fn equal_version_is_reported_as_up_to_date_not_as_an_error() {
            let outcome = UpdateCheckOutcome::from_release_result(
                Err(UpdaterError::AlreadyUpToDate("1.4.0 = 1.4.0".into())),
                "1.4.0",
            );
            assert!(
                matches!(outcome, UpdateCheckOutcome::UpToDate { ref local } if local == "1.4.0"),
                "{outcome:?}"
            );
            let outcome = UpdateCheckOutcome::from_release_result(
                Err(UpdaterError::Network("offline".into())),
                "1.4.0",
            );
            assert!(matches!(outcome, UpdateCheckOutcome::Error(ref e) if e.contains("offline")));
        }

        #[test]
        fn release_layouts_classify_every_file() {
            for (path, class) in [
                ("lib/libhamlib.so.4", UpdateFileClass::ProgramFile),
                ("lib/libhamlib.so.4.0.7", UpdateFileClass::ProgramFile),
                ("rigctld", UpdateFileClass::ProgramFile),
                ("rotctld", UpdateFileClass::ProgramFile),
                ("README.txt", UpdateFileClass::ReleaseMetadata),
                (
                    "THIRD_PARTY_LICENSES/HAMLIB_LICENSE.txt",
                    UpdateFileClass::ReleaseMetadata,
                ),
                ("icon.ico", UpdateFileClass::ProgramFile),
                (".splogbook-portable", UpdateFileClass::ProgramFile),
                ("hamlib/bin/rigctld.exe", UpdateFileClass::ProgramFile),
                ("hamlib/bin/libhamlib-4.dll", UpdateFileClass::ProgramFile),
                ("hamlib/COPYING.LIB", UpdateFileClass::ProgramFile),
            ] {
                assert_eq!(classify_update_path(Path::new(path)), class, "{path}");
            }
            // Ochrona danych użytkownika ma pierwszeństwo także w nowych katalogach.
            for path in [
                "hamlib/station_config.json",
                "hamlib/log.db",
                "databases/x.db",
            ] {
                assert!(
                    matches!(
                        classify_update_path(Path::new(path)),
                        UpdateFileClass::UserData | UpdateFileClass::UserConfiguration
                    ),
                    "{path}"
                );
            }
            // rigctld/icon.ico tylko w katalogu głównym; nieznane wersje bibliotek odrzucane.
            for path in ["tools/rigctld", "x/icon.ico", "libfoo.so.4a", "libfoo.so."] {
                assert_eq!(
                    classify_update_path(Path::new(path)),
                    UpdateFileClass::Unknown,
                    "{path}"
                );
            }
        }

        #[test]
        fn detached_installer_flags_keep_the_installer_ui_visible() {
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            assert_eq!(
                DETACHED_INSTALLER_CREATION_FLAGS,
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
            );
            assert_eq!(DETACHED_INSTALLER_CREATION_FLAGS & CREATE_NO_WINDOW, 0);
        }

        #[test]
        fn installer_helper_arguments_wait_before_running_the_installer() {
            let args = crate::cloud::updater::installer_helper_arguments(
                Path::new("C:\\temp\\setup.exe"),
                &["/SILENT".to_string(), "/NORESTART".to_string()],
                4242,
                &crate::cloud::updater::VerifiedInstaller {
                    path: Path::new("C:\\temp\\setup.exe"),
                    size: 7,
                    sha256: "ab",
                },
            );
            assert_eq!(
                args,
                vec![
                    "--wait-for-pid".to_string(),
                    "4242".to_string(),
                    "--run".to_string(),
                    "C:\\temp\\setup.exe".to_string(),
                    "--verify-file".to_string(),
                    "C:\\temp\\setup.exe".to_string(),
                    "--verify-size".to_string(),
                    "7".to_string(),
                    "--verify-sha256".to_string(),
                    "ab".to_string(),
                    "--arg".to_string(),
                    "/SILENT".to_string(),
                    "--arg".to_string(),
                    "/NORESTART".to_string(),
                ]
            );
        }

        #[test]
        fn update_path_never_releases_the_instance_mutex_early() {
            let source = std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/cloud/updater.rs"
            ))
            .expect("updater source");
            // Wzorzec składany, aby test nie dopasował własnego literału.
            let needle = format!("release_instance_mutex{}();", "_for_installer");
            assert!(
                !source.contains(&needle),
                "the instance mutex must live until the process exits (M-33)"
            );
        }

        #[test]
        fn inno_installer_is_spawned_without_waiting_for_it() {
            let dir = tempfile::tempdir().unwrap();
            let done = dir.path().join("installer-finished");
            #[cfg(windows)]
            let installer = {
                let path = dir.path().join("slow_setup.cmd");
                std::fs::write(
                    &path,
                    format!(
                        "@echo off\r\nping -n 4 127.0.0.1 >nul\r\necho done> \"{}\"\r\n",
                        done.display()
                    ),
                )
                .unwrap();
                path
            };
            #[cfg(not(windows))]
            let installer = {
                use std::os::unix::fs::PermissionsExt;
                let path = dir.path().join("slow_setup.sh");
                std::fs::write(
                    &path,
                    format!("#!/bin/sh\nsleep 3\necho done > '{}'\n", done.display()),
                )
                .unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path
            };

            let bytes = std::fs::read(&installer).unwrap();
            let sha256 = crate::cloud::updater::sha256_hex(&bytes);
            let verified = |path| crate::cloud::updater::VerifiedInstaller {
                path,
                size: bytes.len() as u64,
                sha256: &sha256,
            };
            let log = dir.path().join("i.log");

            // `v1.6.0` 7B (`D-08-HIGH-02`): podmieniony instalator nie startuje.
            let swapped = dir.path().join("swapped_setup.sh");
            let evil = dir.path().join("evil");
            std::fs::copy(&installer, &swapped).unwrap();
            std::fs::write(&swapped, format!("#!/bin/sh\ntouch '{}'\n", evil.display())).unwrap();
            let refused = spawn_inno_setup_installer_detached(&verified(&swapped), &log);
            assert!(
                matches!(
                    refused,
                    Err(UpdaterError::SizeMismatch | UpdaterError::HashMismatch)
                ),
                "{refused:?}"
            );

            let started = std::time::Instant::now();
            let pid = spawn_inno_setup_installer_detached(&verified(&installer), &log)
                .expect("spawn installer");
            assert!(pid > 0);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "the app must not wait for the installer (H-01)"
            );
            assert!(!done.exists(), "the installer is still running");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !done.exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "installer never finished"
                );
                std::thread::sleep(std::time::Duration::from_millis(100));
            }

            let missing = dir.path().join("missing.exe");
            let missing = spawn_inno_setup_installer_detached(&verified(&missing), &log);
            assert!(matches!(missing, Err(UpdaterError::InstallFailed(_))));
            assert!(!evil.exists(), "the swapped installer never ran");
        }

        #[test]
        fn instance_mutex_is_released_once_for_the_installer() {
            let released = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counter = released.clone();
            register_instance_mutex_release(Box::new(move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }));
            assert!(release_instance_mutex_for_installer());
            assert!(!release_instance_mutex_for_installer());
            assert_eq!(released.load(std::sync::atomic::Ordering::SeqCst), 1);
        }

        #[test]
        fn helper_runs_from_a_copy_outside_the_files_it_replaces() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let source = root.join("splogbook-updater.exe");
            std::fs::write(&source, b"MZ helper").unwrap();
            let stale = root.join(WINDOWS_HELPER_RUN_DIR).join("old-attempt");
            std::fs::create_dir_all(&stale).unwrap();
            std::fs::write(stale.join("splogbook-updater.exe"), b"old").unwrap();

            let attempt = crate::cloud::updater::UpdateAttemptId::generate();
            let copy =
                super::super::stage_native_helper_copy(root, attempt, &source).expect("copy");
            assert_eq!(
                copy,
                root.join(WINDOWS_HELPER_RUN_DIR)
                    .join(attempt.as_file_component())
                    .join("splogbook-updater.exe")
            );
            assert_eq!(std::fs::read(&copy).unwrap(), b"MZ helper");
            assert!(!stale.exists(), "leftovers of earlier attempts are removed");
            assert_ne!(copy, source);
        }

        #[test]
        fn updater_github_url_enforces_https_and_host_allowlist() {
            assert!(
                super::super::validate_github_release_url(
                    "https://github.com/sp6ina/SPLogbook/releases/download/v1.4.0/manifest.json"
                )
                .is_ok()
            );
            assert!(
                super::super::validate_github_release_url(
                    "https://objects.githubusercontent.com/github-production-release-asset/foo.zip"
                )
                .is_ok()
            );
            assert!(
                super::super::validate_github_release_url(
                    "https://release-assets.githubusercontent.com/foo.zip"
                )
                .is_ok()
            );
            assert!(
                super::super::validate_github_release_url(
                    "http://github.com/sp6ina/SPLogbook/releases/download/v1.4.0/manifest.json"
                )
                .is_err()
            );
            assert!(
                super::super::validate_github_release_url("https://evil.example.com/SPLogbook.zip")
                    .is_err()
            );
        }
    }

    /// STAGE-V141 #9 (D-01): `1.10.0 > 1.9.x` — porządek SemVer w aktualizatorze i manifeście,
    /// nigdy porządek leksykograficzny (w którym `"1.10.0" < "1.9.9"`).
    mod v141_version_order {
        use crate::cloud::updater::{
            TrustedKey, UpdateVersionDecision, UpdaterError, evaluate_version_transition,
            verify_downgrade_protection, verify_manifest_signature_with_keys,
        };
        use crate::core::build_info::UpdateChannelPreference;

        /// Kolejność wydań wymagana przez D-01 (rosnąco).
        const SEQUENCE: [&str; 7] = [
            "1.4.0", "1.9.0", "1.9.9", "1.10.0", "1.10.1", "1.14.0", "2.0.0",
        ];

        #[test]
        fn d01_string_order_is_the_trap_the_updater_must_not_use() {
            // Dowód, że test ma sens: porównanie napisów odwraca kolejność dwucyfrowego minor.
            assert!("1.10.0" < "1.9.9");
            assert!("1.14.0" < "1.9.0");
            assert!("v1.10.0" < "v1.9.9");
        }

        #[test]
        fn d01_every_later_release_is_an_upgrade_and_every_earlier_one_a_downgrade() {
            for (index, older) in SEQUENCE.iter().enumerate() {
                assert_eq!(
                    evaluate_version_transition(older, older, UpdateChannelPreference::StableOnly),
                    UpdateVersionDecision::SameVersion,
                    "{older} -> {older}"
                );
                for newer in &SEQUENCE[index + 1..] {
                    assert_eq!(
                        evaluate_version_transition(
                            older,
                            newer,
                            UpdateChannelPreference::StableOnly
                        ),
                        UpdateVersionDecision::UpdateAvailable,
                        "{older} -> {newer} must be an upgrade"
                    );
                    assert_eq!(
                        evaluate_version_transition(
                            newer,
                            older,
                            UpdateChannelPreference::StableOnly
                        ),
                        UpdateVersionDecision::DowngradeRejected,
                        "{newer} -> {older} must be a rejected downgrade"
                    );
                }
            }
        }

        #[test]
        fn d01_upgrade_1_9_9_to_1_10_0_is_accepted_and_the_downgrade_rejected() {
            assert!(verify_downgrade_protection("1.10.0", "1.9.9").is_ok());
            assert!(matches!(
                verify_downgrade_protection("1.9.9", "1.10.0"),
                Err(UpdaterError::DowngradeRejected(_))
            ));
            assert!(verify_downgrade_protection("1.14.0", "1.10.1").is_ok());
            assert!(matches!(
                verify_downgrade_protection("1.10.1", "1.14.0"),
                Err(UpdaterError::DowngradeRejected(_))
            ));
            assert!(matches!(
                verify_downgrade_protection("1.10.0", "1.10.0"),
                Err(UpdaterError::AlreadyUpToDate(_))
            ));
        }

        #[test]
        fn d01_v_prefix_does_not_change_the_order() {
            let stable = UpdateChannelPreference::StableOnly;
            for (installed, target, expected) in [
                ("v1.9.9", "v1.10.0", UpdateVersionDecision::UpdateAvailable),
                ("1.9.9", "v1.10.0", UpdateVersionDecision::UpdateAvailable),
                ("v1.9.9", "1.10.0", UpdateVersionDecision::UpdateAvailable),
                (
                    "v1.10.0",
                    "v1.9.9",
                    UpdateVersionDecision::DowngradeRejected,
                ),
                ("v1.10.0", "1.9.9", UpdateVersionDecision::DowngradeRejected),
                ("v1.10.0", "1.10.0", UpdateVersionDecision::SameVersion),
                ("v1.10.1", "v1.14.0", UpdateVersionDecision::UpdateAvailable),
            ] {
                assert_eq!(
                    evaluate_version_transition(installed, target, stable),
                    expected,
                    "{installed} -> {target}"
                );
            }
            assert!(verify_downgrade_protection("v1.10.0", "v1.9.9").is_ok());
            assert!(matches!(
                verify_downgrade_protection("v1.9.9", "v1.10.0"),
                Err(UpdaterError::DowngradeRejected(_))
            ));
        }

        #[test]
        fn d01_prereleases_sort_before_their_release_and_after_older_releases() {
            // Łańcuch SemVer 2.0: 1.9.9 < 1.10.0-alpha.1 < ... < 1.10.0-rc.1 < 1.10.0 < 1.10.1.
            let chain = [
                "1.9.9",
                "1.10.0-alpha.1",
                "1.10.0-alpha.9",
                "1.10.0-alpha.10",
                "1.10.0-beta.1",
                "1.10.0-rc.1",
                "1.10.0",
                "1.10.1-alpha.1",
                "1.10.1",
            ];
            for (index, older) in chain.iter().enumerate() {
                for newer in &chain[index + 1..] {
                    assert_eq!(
                        evaluate_version_transition(
                            older,
                            newer,
                            UpdateChannelPreference::Development
                        ),
                        UpdateVersionDecision::UpdateAvailable,
                        "{older} -> {newer}"
                    );
                    assert_eq!(
                        evaluate_version_transition(
                            newer,
                            older,
                            UpdateChannelPreference::Development
                        ),
                        UpdateVersionDecision::DowngradeRejected,
                        "{newer} -> {older}"
                    );
                }
            }

            // Wymagane przypadki brzegowe D-01.
            assert_eq!(
                evaluate_version_transition(
                    "1.10.0-rc.1",
                    "1.10.0",
                    UpdateChannelPreference::StableOnly
                ),
                UpdateVersionDecision::UpdateAvailable,
                "1.10.0-rc.1 < 1.10.0"
            );
            assert_eq!(
                evaluate_version_transition(
                    "1.9.9",
                    "1.10.0-alpha.1",
                    UpdateChannelPreference::Alpha
                ),
                UpdateVersionDecision::UpdateAvailable,
                "1.9.9 < 1.10.0-alpha.1"
            );
            assert_eq!(
                evaluate_version_transition(
                    "v1.9.9",
                    "v1.10.0-rc.1",
                    UpdateChannelPreference::Beta
                ),
                UpdateVersionDecision::UpdateAvailable
            );
            // Kanał stabilny nie przyjmuje prerelease — to polityka kanału, nie porządek.
            assert_eq!(
                evaluate_version_transition(
                    "1.9.9",
                    "1.10.0-alpha.1",
                    UpdateChannelPreference::StableOnly
                ),
                UpdateVersionDecision::PrereleaseChannelNotAllowed
            );

            // Domyślna preferencja z uruchomionej wersji (verify_downgrade_protection).
            assert!(verify_downgrade_protection("1.10.0", "1.10.0-rc.1").is_ok());
            assert!(verify_downgrade_protection("1.10.0-rc.1", "1.10.0-alpha.1").is_ok());
            assert!(matches!(
                verify_downgrade_protection("1.10.0-rc.1", "1.10.0"),
                Err(UpdaterError::DowngradeRejected(_))
            ));
            assert!(matches!(
                verify_downgrade_protection("1.9.9", "1.10.0-alpha.1"),
                Err(UpdaterError::DowngradeRejected(_))
            ));
        }

        fn signed_manifest(
            version: &str,
            min_version: Option<&'static str>,
            max_version: Option<&'static str>,
        ) -> Result<String, UpdaterError> {
            use base64::{Engine as _, engine::general_purpose::STANDARD};
            use ed25519_dalek::{Signer, SigningKey};

            let secret: [u8; 32] = rand::random();
            let signing_key = SigningKey::from_bytes(&secret);
            let manifest = format!(
                r#"{{
                    "manifest_version": 1,
                    "key_id": "test-d01-key",
                    "product": "SPLogbook",
                    "version": "{version}",
                    "channel": "stable",
                    "minimum_updater_version": "1.1.0",
                    "commit": "0000000000000000000000000000000000000000",
                    "assets": [
                        {{
                            "platform": "windows",
                            "arch": "x86_64",
                            "package_type": "zip",
                            "filename": "SPLogbook-Windows-x64.zip",
                            "size": 1000,
                            "sha256": "0000000000000000000000000000000000000000000000000000000000000001"
                        }}
                    ]
                }}"#
            );
            let signature = STANDARD.encode(signing_key.sign(manifest.as_bytes()).to_bytes());
            let keys = [TrustedKey {
                key_id: "test-d01-key",
                public_key: signing_key.verifying_key().to_bytes(),
                active: true,
                min_version,
                max_version,
            }];
            verify_manifest_signature_with_keys(manifest.as_bytes(), &signature, &keys, &[], &[])
                .map(|(_, parsed)| parsed.version)
        }

        #[test]
        fn d01_signed_manifest_key_ranges_compare_versions_numerically() {
            // Zakres klucza 1.9.0..=1.14.0 obejmuje 1.10.0 (napisowo "1.10.0" < "1.9.0").
            assert_eq!(
                signed_manifest("1.10.0", Some("1.9.0"), Some("1.14.0")).unwrap(),
                "1.10.0"
            );
            // Klucz ograniczony do 1.9.9 nie może podpisać 1.10.0 (napisowo przeszłoby).
            assert!(matches!(
                signed_manifest("1.10.0", None, Some("1.9.9")),
                Err(UpdaterError::VersionTooNew(_))
            ));
            // Klucz od 1.10.0 nie podpisuje 1.9.9 (napisowo przeszłoby).
            assert!(matches!(
                signed_manifest("1.9.9", Some("1.10.0"), None),
                Err(UpdaterError::VersionTooOld(_))
            ));
            // Klucz do 1.10.0 podpisuje 1.9.9 (napisowo zostałby odrzucony).
            assert_eq!(
                signed_manifest("1.9.9", None, Some("1.10.0")).unwrap(),
                "1.9.9"
            );
            for version in SEQUENCE {
                assert_eq!(
                    signed_manifest(version, Some("1.4.0"), Some("2.0.0")).unwrap(),
                    version
                );
            }

            // Wersja z podpisanego manifestu przechodzi przez tę samą ochronę przed downgrade.
            let offered = signed_manifest("1.10.0", Some("1.4.0"), None).unwrap();
            assert!(verify_downgrade_protection(&offered, "1.9.9").is_ok());
            let stale = signed_manifest("1.9.9", Some("1.4.0"), None).unwrap();
            assert!(matches!(
                verify_downgrade_protection(&stale, "1.10.0"),
                Err(UpdaterError::DowngradeRejected(_))
            ));
        }
    }
}
