// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Silnik wykonawczy pomocnika aktualizacji Windows (M3-B).
//!
//! Realizuje deterministyczną procedurę aktualizacji dla natywnego pomocnika Rust:
//! 1. Walidacja żądania `WindowsHelperRequest` i tożsamości planu;
//! 2. Bezpieczne oczekiwanie na zakończenie procesu macierzystego SPLogbook;
//! 3. Kopia zapasowa (`backup`) wyłącznie dla plików `replace_files`;
//! 4. Prowadzenie dziennika operacji (`HelperOperationJournal`);
//! 5. Zastosowanie zmian (`apply`) w trybie pojedynczych, literalnych operacji;
//! 6. Uruchomienie kandydata bez powłoki (no-shell) z parametrami `--check-health-startup` oraz `--update-attempt-id`;
//! 7. Weryfikacja dowodu zdrowia `HealthProof`;
//! 8. Deterministyczny i idempotentny `rollback` w razie niepowodzenia;
//! 9. Sprzątanie (`cleanup`) artefaktów z zachowaniem kopii zapasowej do czasu decyzji retencyjnej;
//! 10. Zapis wersjonowanego rekordu wyniku `WindowsHelperResult` i typowany kod wyjścia.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::cloud::updater::UpdaterError;
use crate::cloud::updater::attempt_id::UpdateAttemptId;
use crate::cloud::updater::file_sha256;
use crate::cloud::updater::health::{DEFAULT_HEALTH_PROOF_MAX_AGE_SECS, HealthProof};
use crate::cloud::updater::helper_protocol::validate_and_normalize_relative_path;
use crate::cloud::updater::helper_protocol::{
    HealthResultKind, HelperResultCategory, RollbackResultKind, WindowsHelperExitCode,
    WindowsHelperRequest, WindowsHelperResult,
};
use crate::cloud::updater::is_protected_user_path;
use crate::cloud::updater::lock::{claim_lock_for_attempt, release_lock_for_attempt};
use crate::cloud::updater::process::{ProcessState, image_matches, process_state};
use crate::cloud::updater::state::UpdateStateId;
use crate::cloud::updater::transaction::UpdateTransaction;

/// Nazwa podkatalogu kopii zapasowej wewnątrz installation root.
pub const ROLLBACK_DIR_NAME: &str = ".rollback";

/// Nazwa podkatalogu stagingu wewnątrz installation root.
pub const STAGING_DIR_NAME: &str = ".staging";

/// Nazwa pliku dziennika operacji pomocnika.
pub const OPERATION_JOURNAL_FILENAME: &str = ".update_journal.json";

/// Typ operacji na plikach w planie aktualizacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationType {
    /// Podmiana istniejącego pliku programu.
    Replace,
    /// Utworzenie nowego pliku programu / zasobu.
    Create,
}

/// Wpis w dzienniku operacji pomocnika.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationJournalEntry {
    /// Indeks kolejności operacji.
    pub index: usize,
    /// Rodzaj operacji.
    pub op_type: OperationType,
    /// Znormalizowana ścieżka względna pliku.
    pub relative_path: String,
    /// Czy utworzono kopię zapasową pliku oryginalnego.
    pub backup_performed: bool,
    /// Suma kontrolna SHA-256 kopii zapasowej (jeśli dotyczy).
    pub backup_sha256: Option<String>,
    /// Zamiar zapisany przed zmianą pliku: od tej chwili plik mógł zostać ruszony.
    #[serde(default)]
    pub apply_started: bool,
    /// Suma kontrolna SHA-256 nowej wersji pliku (Linux Portable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_sha256: Option<String>,
    /// Czy operacja podmiany/utworzenia została pomyślnie wykonana.
    pub apply_performed: bool,
    /// Czy operacja została wycofana w ramach procedury rollbacku.
    pub rollback_performed: bool,
    /// Znacznik czasu operacji.
    pub timestamp: Timestamp,
}

impl OperationJournalEntry {
    fn new(index: usize, op_type: OperationType, rel_path: &str) -> Self {
        Self {
            index,
            op_type,
            relative_path: rel_path.to_string(),
            backup_performed: false,
            backup_sha256: None,
            apply_started: false,
            new_sha256: None,
            apply_performed: false,
            rollback_performed: false,
            timestamp: Timestamp::now(),
        }
    }

    /// Czy plik mógł zostać zmieniony i wymaga cofnięcia.
    #[must_use]
    pub fn is_touched(&self) -> bool {
        self.apply_started || self.apply_performed
    }
}

/// Dziennik operacji pomocnika umożliwiający precyzyjny i idempotentny rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperOperationJournal {
    /// Identyfikator próby aktualizacji.
    pub attempt_id: UpdateAttemptId,
    /// Skrót SHA-256 planu aktualizacji.
    pub plan_digest: String,
    /// Zarejestrowane operacje w kolejności wykonania.
    pub entries: Vec<OperationJournalEntry>,
}

impl HelperOperationJournal {
    /// Tworzy nowy pusty dziennik powiązany z próbą.
    #[must_use]
    pub fn new(attempt_id: UpdateAttemptId, plan_digest: String) -> Self {
        Self {
            attempt_id,
            plan_digest,
            entries: Vec::new(),
        }
    }

    /// Rejestruje wykonanie kopii zapasowej pliku do podmienienia.
    pub fn record_backup(&mut self, rel_path: &str, sha: &str) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.relative_path == rel_path)
        {
            existing.backup_performed = true;
            existing.backup_sha256 = Some(sha.to_string());
        } else {
            self.entries.push(OperationJournalEntry {
                backup_performed: true,
                backup_sha256: Some(sha.to_string()),
                ..OperationJournalEntry::new(self.entries.len(), OperationType::Replace, rel_path)
            });
        }
    }

    /// Zapisuje plik planu przed podmianą pierwszego pliku: sumę starej i nowej wersji.
    pub(super) fn record_plan(
        &mut self,
        rel_path: &str,
        op_type: OperationType,
        old_sha256: Option<&str>,
        new_sha256: &str,
    ) {
        self.entries.push(OperationJournalEntry {
            backup_performed: old_sha256.is_some(),
            backup_sha256: old_sha256.map(str::to_string),
            apply_started: true,
            new_sha256: Some(new_sha256.to_string()),
            ..OperationJournalEntry::new(self.entries.len(), op_type, rel_path)
        });
    }

    /// Rejestruje zamiar podmiany albo utworzenia pliku, zanim plik zostanie ruszony.
    pub fn record_intent(&mut self, rel_path: &str, op_type: OperationType) {
        let found = self
            .entries
            .iter()
            .position(|e| e.relative_path == rel_path);
        let index = found.unwrap_or_else(|| {
            let index = self.entries.len();
            self.entries
                .push(OperationJournalEntry::new(index, op_type, rel_path));
            index
        });
        self.entries[index].apply_started = true;
        self.entries[index].timestamp = Timestamp::now();
    }

    /// Rejestruje wykonanie operacji apply (podmiany lub utworzenia pliku).
    pub fn record_apply(&mut self, rel_path: &str, op_type: OperationType) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.relative_path == rel_path)
        {
            existing.apply_performed = true;
            existing.timestamp = Timestamp::now();
        } else {
            self.entries.push(OperationJournalEntry {
                apply_performed: true,
                ..OperationJournalEntry::new(self.entries.len(), op_type, rel_path)
            });
        }
    }

    /// Rejestruje pomyślne wycofanie operacji.
    pub fn record_rollback(&mut self, rel_path: &str) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.relative_path == rel_path)
        {
            existing.rollback_performed = true;
            existing.timestamp = Timestamp::now();
        }
    }

    /// Zapisuje dziennik operacji atomowo do pliku JSON.
    pub fn save_atomic(&self, path: &Path) -> Result<(), UpdaterError> {
        let parent = path.parent().ok_or_else(|| {
            UpdaterError::Io("Brak katalogu nadrzędnego dla dziennika operacji".to_string())
        })?;

        let json = serde_json::to_string_pretty(self).map_err(|e| {
            UpdaterError::Io(format!("Błąd serializacji HelperOperationJournal: {e}"))
        })?;

        let temp_filename = format!(
            ".journal_{}_{}.tmp",
            self.attempt_id.as_file_component(),
            std::process::id()
        );
        let temp_path = parent.join(temp_filename);

        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)
            .map_err(|e| {
                UpdaterError::Io(format!(
                    "Nie można utworzyć pliku tymczasowego dziennika {}: {e}",
                    temp_path.display()
                ))
            })?;

        file.write_all(json.as_bytes()).map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            UpdaterError::Io(format!("Błąd zapisu pliku dziennika pomocnika: {e}"))
        })?;

        file.sync_all().map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            UpdaterError::Io(format!(
                "Błąd synchronizacji pliku dziennika pomocnika: {e}"
            ))
        })?;

        drop(file);

        fs::rename(&temp_path, path).map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            UpdaterError::Io(format!(
                "Błąd atomowego przeniesienia pliku dziennika do {}: {e}",
                path.display()
            ))
        })?;

        Ok(())
    }

    /// Odczytuje dziennik z pliku JSON.
    pub fn load_from_path(path: &Path) -> Result<Self, UpdaterError> {
        if !path.exists() {
            return Err(UpdaterError::Io(format!(
                "Plik dziennika operacji nie istnieje: {}",
                path.display()
            )));
        }

        let content = fs::read_to_string(path).map_err(|e| {
            UpdaterError::Io(format!(
                "Nie można odczytać dziennika operacji {}: {e}",
                path.display()
            ))
        })?;

        let journal: Self = serde_json::from_str(&content).map_err(|e| {
            UpdaterError::Io(format!(
                "Błąd deserializacji dziennika operacji {}: {e}",
                path.display()
            ))
        })?;

        Ok(journal)
    }
}

/// Abstrakcja monitora procesów pozwalająca na niezależne testowanie i izolację.
pub trait ProcessMonitor: Send + Sync {
    /// Sprawdza, czy proces o danym PID nadal działa i czy odpowiada oczekiwanej tożsamości.
    fn is_process_running(
        &self,
        pid: u32,
        expected_image: &str,
    ) -> Result<bool, WindowsHelperExitCode>;
}

/// Standardowy monitor procesów oparty na API systemu (B-02).
///
/// Na Windows: `OpenProcess` / `GetExitCodeProcess` / `QueryFullProcessImageNameW`, bez
/// `tasklist.exe` i bez parsowania tekstu zależnego od języka systemu. Proces, który działa
/// pod oczekiwanym PID z inną nazwą programu albo którego nie da się zbadać, oznacza ponownie
/// użyty PID: wynik `ParentProcessIdentityMismatch` (fail-closed).
#[derive(Debug, Default)]
pub struct SystemProcessMonitor;

impl ProcessMonitor for SystemProcessMonitor {
    fn is_process_running(
        &self,
        pid: u32,
        expected_image: &str,
    ) -> Result<bool, WindowsHelperExitCode> {
        match process_state(pid) {
            Ok(ProcessState::Exited) => Ok(false),
            Ok(ProcessState::Running {
                image_name: Some(image),
            }) if image_matches(&image, expected_image) => Ok(true),
            Ok(ProcessState::Running { .. }) | Err(_) => {
                Err(WindowsHelperExitCode::ParentProcessIdentityMismatch)
            }
        }
    }
}

/// Abstrakcja uchwytu do uruchomionego kandydata.
pub trait HelperCandidateChild: Send + Sync {
    /// Sprawdza, czy proces kandydata nadal działa.
    fn is_alive(&mut self) -> Result<bool, WindowsHelperExitCode>;
    /// Zatrzymuje proces kandydata (force stop przy awarii testu zdrowia).
    fn terminate(&mut self) -> Result<(), WindowsHelperExitCode>;
}

/// Natywny uchwyt procesu kandydata `std::process::Child`.
pub struct SystemCandidateChild(pub Child);

impl HelperCandidateChild for SystemCandidateChild {
    fn is_alive(&mut self) -> Result<bool, WindowsHelperExitCode> {
        match self.0.try_wait() {
            Ok(None) => Ok(true),
            Ok(Some(_)) => Ok(false),
            Err(_) => Err(WindowsHelperExitCode::PersistenceFailed),
        }
    }

    fn terminate(&mut self) -> Result<(), WindowsHelperExitCode> {
        let _ = self.0.kill();
        let _ = self.0.wait();
        Ok(())
    }
}

/// Abstrakcja mechanizmu uruchamiania kandydata aktualizacji.
pub trait CandidateLauncher: Send + Sync {
    /// Uruchamia kandydata bez powłoki (no-shell) z parametrami diagnostycznymi.
    fn launch_candidate(
        &self,
        candidate_exe: &Path,
        attempt_id: &UpdateAttemptId,
        health_proof_path: &Path,
        expected_version: &str,
        expected_commit: &str,
    ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode>;

    /// Uruchamia program ponownie po zakończeniu aktualizacji (B-01, B-02), bez argumentów
    /// diagnostycznych. `wait_for_pid` każe nowej instancji poczekać na zakończenie procesu
    /// o tym PID. Domyślnie nic nie robi: testy nie uruchamiają GUI.
    fn relaunch_application(
        &self,
        executable: &Path,
        wait_for_pid: Option<u32>,
    ) -> Result<(), WindowsHelperExitCode> {
        let _ = (executable, wait_for_pid);
        Ok(())
    }
}

/// Standardowy launcher procesów kandydata.
#[derive(Debug, Default)]
pub struct SystemCandidateLauncher;

impl CandidateLauncher for SystemCandidateLauncher {
    fn launch_candidate(
        &self,
        candidate_exe: &Path,
        attempt_id: &UpdateAttemptId,
        health_proof_path: &Path,
        expected_version: &str,
        expected_commit: &str,
    ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode> {
        if !candidate_exe.exists() {
            return Err(WindowsHelperExitCode::CandidateLaunchFailedRollbackSucceeded);
        }

        let child = Command::new(candidate_exe)
            .arg("--check-health-startup")
            .arg("--update-attempt-id")
            .arg(attempt_id.to_string())
            .arg("--health-proof-path")
            .arg(health_proof_path)
            .arg("--expected-version")
            .arg(expected_version)
            .arg("--expected-commit")
            .arg(expected_commit)
            .spawn()
            .map_err(|_| WindowsHelperExitCode::CandidateLaunchFailedRollbackSucceeded)?;

        Ok(Box::new(SystemCandidateChild(child)))
    }

    fn relaunch_application(
        &self,
        executable: &Path,
        wait_for_pid: Option<u32>,
    ) -> Result<(), WindowsHelperExitCode> {
        let mut cmd = Command::new(executable);
        if let Some(pid) = wait_for_pid {
            cmd.arg(crate::cloud::updater::WAIT_FOR_PID_ARG)
                .arg(pid.to_string());
        }
        if let Some(dir) = executable.parent() {
            cmd.current_dir(dir);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::cloud::updater::DETACHED_INSTALLER_CREATION_FLAGS);
        }
        cmd.spawn()
            .map(|_| ())
            .map_err(|_| WindowsHelperExitCode::CandidateLaunchFailedRollbackSucceeded)
    }
}

/// Abstrakcja operacji plikowych pomocnika umożliwiająca wstrzykiwanie awarii w testach (fault injection).
pub trait HelperFileOperations: Send + Sync {
    /// Kopiuje plik z `from` do `to`.
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64>;
    /// Usuwa plik `path`.
    fn remove_file(&self, path: &Path) -> std::io::Result<()>;
}

/// Domyślne operacje plikowe oparte na systemowym `std::fs`.
#[derive(Debug, Default)]
pub struct SystemFileOperations;

/// Ścieżka pliku tymczasowego obok docelowego (`.<nazwa>.new`).
pub(super) fn replacement_temp_path(target: &Path) -> std::path::PathBuf {
    let file_name = target.file_name().map_or_else(
        || "update".to_string(),
        |name| name.to_string_lossy().to_string(),
    );
    target.with_file_name(format!(".{file_name}.new"))
}

#[cfg(target_os = "windows")]
fn replace_file_atomically(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    let existing: Vec<u16> = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let new: Vec<u16> = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: oba wskaźniki wskazują na zakończone NUL-em ciągi UTF-16, ważne do końca wywołania.
    let ok = unsafe {
        MoveFileExW(
            existing.as_ptr(),
            new.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
fn replace_file_atomically(source: &Path, target: &Path) -> std::io::Result<()> {
    fs::rename(source, target)
}

impl HelperFileOperations for SystemFileOperations {
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
        // Kopia trafia najpierw do pliku `.new` w tym samym katalogu, jest synchronizowana
        // i dopiero potem atomowo zastępuje cel (MoveFileExW na Windows). Przerwanie
        // w połowie kopiowania nie zostawia więc uciętego pliku programu.
        let staged = replacement_temp_path(to);
        let _ = fs::remove_file(&staged);
        let bytes = fs::copy(from, &staged)?;
        let file = fs::OpenOptions::new().write(true).open(&staged)?;
        file.sync_all()?;
        drop(file);
        replace_file_atomically(&staged, to)?;
        Ok(bytes)
    }

    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        fs::remove_file(path)
    }
}

static DEFAULT_FILE_OPS: SystemFileOperations = SystemFileOperations;

/// Główny silnik wykonawczy pomocnika Windows (`WindowsHelperEngine`).
pub struct WindowsHelperEngine<'a> {
    request: &'a WindowsHelperRequest,
    process_monitor: &'a dyn ProcessMonitor,
    candidate_launcher: &'a dyn CandidateLauncher,
    file_ops: &'a dyn HelperFileOperations,
    journal: HelperOperationJournal,
    parent_exited: bool,
}

impl<'a> WindowsHelperEngine<'a> {
    /// Inicjuje silnik z podanym żądaniem i zależnościami monitora i launchera.
    pub fn new(
        request: &'a WindowsHelperRequest,
        process_monitor: &'a dyn ProcessMonitor,
        candidate_launcher: &'a dyn CandidateLauncher,
    ) -> Self {
        Self::with_file_ops(
            request,
            process_monitor,
            candidate_launcher,
            &DEFAULT_FILE_OPS,
        )
    }

    /// Inicjuje silnik z opcjonalnym wstrzykiwaniem operacji plikowych (do testów fault injection).
    pub fn with_file_ops(
        request: &'a WindowsHelperRequest,
        process_monitor: &'a dyn ProcessMonitor,
        candidate_launcher: &'a dyn CandidateLauncher,
        file_ops: &'a dyn HelperFileOperations,
    ) -> Self {
        let journal = HelperOperationJournal::new(request.attempt_id, request.plan_digest.clone());
        Self {
            request,
            process_monitor,
            candidate_launcher,
            file_ops,
            journal,
            parent_exited: false,
        }
    }

    /// Wykonuje pełny bezpieczny cykl aktualizacji pomocnika Windows.
    ///
    /// Po zapisaniu wyniku pomocnik zwalnia przekazaną mu blokadę aktualizacji (B-02), a gdy
    /// żądanie tego chce, uruchamia program ponownie: po sukcesie oraz po zweryfikowanym
    /// rollbacku, zawsze dopiero po zamknięciu procesu macierzystego.
    pub fn execute(&mut self) -> (WindowsHelperExitCode, WindowsHelperResult) {
        let (code, result) = self.execute_steps();
        self.finish(&result);
        (code, result)
    }

    /// Zwalnia blokadę próby i uruchamia program ponownie, jeśli to bezpieczne.
    fn finish(&self, result: &WindowsHelperResult) {
        let root = &self.request.installation_root;
        match release_lock_for_attempt(root, self.request.attempt_id) {
            Ok(true) => self.log_diagnostic("Zwolniono blokadę aktualizacji tej próby"),
            Ok(false) => {}
            Err(e) => self.log_diagnostic(&format!("Nie zwolniono blokady aktualizacji: {e}")),
        }

        if !self.request.relaunch_after_update
            || !self.parent_exited
            || result.manual_recovery_required
        {
            return;
        }
        let executable = &self.request.current_executable;
        match self
            .candidate_launcher
            .relaunch_application(executable, None)
        {
            Ok(()) => {
                self.log_diagnostic(&format!("Uruchomiono ponownie {}", executable.display()));
            }
            Err(code) => self.log_diagnostic(&format!(
                "Nie udało się uruchomić ponownie {}: {code:?}",
                executable.display()
            )),
        }
    }

    fn execute_steps(&mut self) -> (WindowsHelperExitCode, WindowsHelperResult) {
        self.log_diagnostic("Rozpoczęcie procedury pomocnika Windows M3-B");

        // 1. Walidacja żądania
        if let Err(err) = self.request.validate() {
            let msg = format!("Błąd walidacji żądania pomocnika: {err}");
            self.log_diagnostic(&msg);
            let code = match &err {
                UpdaterError::SafetyGate(s) if s.contains("wersja rekordu") => {
                    WindowsHelperExitCode::UnsupportedRequestVersion
                }
                UpdaterError::SafetyGate(s) if s.contains("attempt_id") => {
                    WindowsHelperExitCode::InvalidAttemptId
                }
                UpdaterError::SafetyGate(s) if s.contains("plan_digest") => {
                    WindowsHelperExitCode::PlanDigestMismatch
                }
                UpdaterError::SafetyGate(s) if s.contains("Ścieżka") || s.contains("katalogu") => {
                    WindowsHelperExitCode::UnsafePath
                }
                _ => WindowsHelperExitCode::InvalidArguments,
            };
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                msg,
            );
        }

        // 2. Weryfikacja powiązanej transakcji
        if let Err(code) = self.verify_transaction_binding() {
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                format!("Błąd tożsamości transakcji: {}", code.description()),
            );
        }

        // 3. Weryfikacja tożsamości bieżącej binarki (jeśli podano)
        if let Err(code) = self.verify_current_binary_identity() {
            let msg = format!(
                "Niezgodność tożsamości bieżącej binarki: {}",
                code.description()
            );
            self.log_diagnostic(&msg);
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                msg,
            );
        }

        // 4. Wczesna weryfikacja warunków pre-apply (sprawdzenie źródeł stagingu i celów)
        if let Err(code) = self.validate_pre_apply_conditions() {
            let msg = format!("Naruszenie warunków pre-apply: {}", code.description());
            self.log_diagnostic(&msg);
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                msg,
            );
        }

        // 5. Oczekiwanie na normalne zakończenie procesu macierzystego
        self.log_diagnostic("Oczekiwanie na zamknięcie procesu macierzystego");
        if let Err(code) = self.wait_for_parent_exit() {
            self.log_diagnostic(&format!(
                "Awaria oczekiwania na proces macierzysty: {code:?}"
            ));
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                format!(
                    "Proces macierzysty nie zakończył się poprawnie: {}",
                    code.description()
                ),
            );
        }
        self.parent_exited = true;
        if let Err(e) =
            claim_lock_for_attempt(&self.request.installation_root, self.request.attempt_id)
        {
            self.log_diagnostic(&format!("Blokada bez nowego właściciela: {e}"));
        }

        // Czekanie trwa do 90 s, więc staging i cele są sprawdzane jeszcze raz (`G-08-MED-07`).
        if let Err(code) = self.validate_pre_apply_conditions() {
            let msg = format!(
                "Pliki zmieniły się podczas oczekiwania na program: {}",
                code.description()
            );
            self.log_diagnostic(&msg);
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                msg,
            );
        }

        // 4. Kopia zapasowa plików replace_files przed modyfikacją
        self.log_diagnostic("Tworzenie kopii zapasowej podmienianych plików programu w .rollback");
        if let Err(code) = self.create_backup() {
            self.log_diagnostic(&format!("Błąd tworzenia kopii zapasowej: {code:?}"));
            return self.build_result(
                UpdateStateId::FailedPreApply,
                HelperResultCategory::AbortedPreApply,
                code,
                None,
                None,
                0,
                0,
                false,
                false,
                "Nie udało się utworzyć kopii zapasowej podmienianych plików".to_string(),
            );
        }

        // 5. Zastosowanie zmian (apply)
        self.log_diagnostic("Rozpoczęcie podmiany plików (Applying)");
        let total_ops = self
            .request
            .update_plan_identity
            .ordered_replace_entries
            .len()
            + self
                .request
                .update_plan_identity
                .ordered_create_entries
                .len();

        let mut completed_ops = 0;
        if let Err(err_code) = self.apply_plan_operations(&mut completed_ops) {
            self.log_diagnostic(&format!(
                "Awaria podczas fazy apply: {err_code:?}. Rozpoczęcie procedury rollback."
            ));
            let rollback_kind = self.execute_rollback();
            let exit_code = match rollback_kind {
                RollbackResultKind::Success => WindowsHelperExitCode::ApplyFailedRollbackSucceeded,
                RollbackResultKind::Partial => WindowsHelperExitCode::ApplyFailedRollbackPartial,
                _ => WindowsHelperExitCode::ApplyFailedRollbackFailed,
            };
            let category = match rollback_kind {
                RollbackResultKind::Success => HelperResultCategory::FailedRollbackSucceeded,
                RollbackResultKind::Partial => HelperResultCategory::FailedRollbackPartial,
                _ => HelperResultCategory::FailedRollbackFailed,
            };
            return self.build_result(
                UpdateStateId::FailedPostApply,
                category,
                exit_code,
                Some(rollback_kind),
                None,
                completed_ops,
                total_ops,
                true,
                rollback_kind != RollbackResultKind::Success,
                "Błąd podczas podmiany plików; wykonano rollback".to_string(),
            );
        }

        // 6. Uruchomienie kandydata i weryfikacja zdrowia (Health Check)
        self.log_diagnostic("Uruchomienie kandydata aktualizacji (LaunchingCandidate)");
        let (health_result, exit_code) = self.verify_candidate_health();
        if health_result != HealthResultKind::Passed {
            self.log_diagnostic(&format!(
                "Awaria testu zdrowia kandydata: {health_result:?}. Rozpoczęcie procedury rollback."
            ));
            let rollback_kind = self.execute_rollback();
            let final_exit_code = match exit_code {
                WindowsHelperExitCode::HealthTimeoutRollbackSucceeded => {
                    if rollback_kind == RollbackResultKind::Success {
                        WindowsHelperExitCode::HealthTimeoutRollbackSucceeded
                    } else {
                        WindowsHelperExitCode::ApplyFailedRollbackFailed
                    }
                }
                WindowsHelperExitCode::HealthRejectedRollbackSucceeded => {
                    if rollback_kind == RollbackResultKind::Success {
                        WindowsHelperExitCode::HealthRejectedRollbackSucceeded
                    } else {
                        WindowsHelperExitCode::ApplyFailedRollbackFailed
                    }
                }
                _ => {
                    if rollback_kind == RollbackResultKind::Success {
                        WindowsHelperExitCode::CandidateLaunchFailedRollbackSucceeded
                    } else {
                        WindowsHelperExitCode::ApplyFailedRollbackFailed
                    }
                }
            };
            let category = if rollback_kind == RollbackResultKind::Success {
                HelperResultCategory::FailedRollbackSucceeded
            } else {
                HelperResultCategory::FailedRollbackFailed
            };

            return self.build_result(
                UpdateStateId::FailedPostApply,
                category,
                final_exit_code,
                Some(rollback_kind),
                Some(health_result),
                completed_ops,
                total_ops,
                true,
                rollback_kind != RollbackResultKind::Success,
                format!(
                    "Niepowodzenie testu zdrowia kandydata ({health_result:?}); wykonano rollback"
                ),
            );
        }

        // 7. Sukces i czyszczenie
        self.log_diagnostic("Weryfikacja zdrowia kandydata zakończona sukcesem (Committed)");
        self.cleanup_on_success();

        self.build_result(
            UpdateStateId::Committed,
            HelperResultCategory::Success,
            WindowsHelperExitCode::Success,
            Some(RollbackResultKind::None),
            Some(HealthResultKind::Passed),
            completed_ops,
            total_ops,
            true, // Backup zachowany zgodnie z polityką retencji ADR-03
            false,
            "Aktualizacja i weryfikacja zdrowia kandydata zakończona pełnym sukcesem".to_string(),
        )
    }

    /// Weryfikuje zgodność powiązania z rekordem transakcji.
    fn verify_transaction_binding(&self) -> Result<(), WindowsHelperExitCode> {
        let trans_path = &self.request.transaction_record_path;
        if !trans_path.exists() {
            return Err(WindowsHelperExitCode::TransactionMismatch);
        }

        let bytes = fs::read(trans_path).map_err(|_| WindowsHelperExitCode::TransactionMismatch)?;
        let trans: UpdateTransaction = serde_json::from_slice(&bytes)
            .map_err(|_| WindowsHelperExitCode::TransactionMismatch)?;

        if trans.attempt_id != self.request.attempt_id {
            return Err(WindowsHelperExitCode::TransactionMismatch);
        }

        if let Some(ref trans_digest) = trans.plan_digest
            && trans_digest != &self.request.plan_digest
        {
            return Err(WindowsHelperExitCode::PlanDigestMismatch);
        }

        Ok(())
    }

    /// Weryfikuje tożsamość bieżącej binarki SPLogbook.exe przed rozpoczęciem modyfikacji.
    fn verify_current_binary_identity(&self) -> Result<(), WindowsHelperExitCode> {
        if let Some(ref expected_identity) = self.request.expected_current_binary_identity {
            let current = &self.request.current_executable;
            if !current.exists() {
                return Err(WindowsHelperExitCode::ParentProcessIdentityMismatch);
            }
            let (_, sha) =
                file_sha256(current).map_err(|_| WindowsHelperExitCode::PersistenceFailed)?;
            if sha != *expected_identity && !expected_identity.is_empty() {
                return Err(WindowsHelperExitCode::ParentProcessIdentityMismatch);
            }
        }
        Ok(())
    }

    /// Waliduje warunki filesystemu przed jakąkolwiek modyfikacją instalacji (fail-closed pre-apply).
    fn validate_pre_apply_conditions(&self) -> Result<(), WindowsHelperExitCode> {
        let root = &self.request.installation_root;
        let staging_dir = root.join(STAGING_DIR_NAME);

        // 1. Sprawdzenie, czy wszystkie pliki do podmiany (replace) istnieją w katalogu aktywnym
        for rel in &self.request.update_plan_identity.ordered_replace_entries {
            let active_path = root.join(rel);
            if !active_path.exists() {
                return Err(WindowsHelperExitCode::BackupFailed);
            }
            if is_protected_user_path(&active_path) {
                return Err(WindowsHelperExitCode::UnsafePath);
            }
        }

        // 2. Sprawdzenie, czy żaden plik do utworzenia (create) nie istnieje jeszcze w katalogu aktywnym (fail-closed)
        for rel in &self.request.update_plan_identity.ordered_create_entries {
            let active_path = root.join(rel);
            if active_path.exists() {
                return Err(WindowsHelperExitCode::UnsafePath);
            }
            if is_protected_user_path(&active_path) {
                return Err(WindowsHelperExitCode::UnsafePath);
            }
        }

        // 3. Sprawdzenie, czy wszystkie pliki źródłowe ze stagingu istnieją
        for rel in &self.request.update_plan_identity.ordered_replace_entries {
            let src = staging_dir.join(rel);
            if !src.exists() {
                return Err(WindowsHelperExitCode::InvalidArguments);
            }
        }
        for rel in &self.request.update_plan_identity.ordered_create_entries {
            let src = staging_dir.join(rel);
            if !src.exists() {
                return Err(WindowsHelperExitCode::InvalidArguments);
            }
        }

        // 4. Weryfikacja metadanych stagingu (rozmiar, sha256) pod kątem tamperingu
        for (rel, exp) in &self.request.staging_file_expectations {
            let src = staging_dir.join(rel);
            if !src.exists() {
                return Err(WindowsHelperExitCode::InvalidArguments);
            }
            let (size, sha) =
                file_sha256(&src).map_err(|_| WindowsHelperExitCode::PersistenceFailed)?;
            if size != exp.size || sha != exp.sha256 {
                return Err(WindowsHelperExitCode::InvalidArguments);
            }
        }

        // 5. Ścisła kontrola stagingu (B-02): każdy plik, także w podkatalogach, musi należeć
        // do planu. Kopie plików zachowywanych (Preserve, np. README.md, LICENSE) leżą w
        // stagingu legalnie; żądanie pomocnika leży poza stagingiem.
        if self.request.enforce_strict_staging_entries && staging_dir.exists() {
            let identity = &self.request.update_plan_identity;
            let planned: std::collections::BTreeSet<&str> = identity
                .ordered_replace_entries
                .iter()
                .chain(&identity.ordered_create_entries)
                .chain(&identity.ordered_preserve_entries)
                .map(String::as_str)
                .chain(std::iter::once(identity.candidate_executable.as_str()))
                .collect();
            for entry in walkdir::WalkDir::new(&staging_dir).min_depth(1) {
                let entry = entry.map_err(|_| WindowsHelperExitCode::UnsafePath)?;
                if entry.path_is_symlink() {
                    return Err(WindowsHelperExitCode::UnsafePath);
                }
                if !entry.file_type().is_file() {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(&staging_dir)
                    .map_err(|_| WindowsHelperExitCode::UnsafePath)?;
                let norm = validate_and_normalize_relative_path(rel)
                    .map_err(|_| WindowsHelperExitCode::UnsafePath)?;
                if !planned.contains(norm.as_str()) {
                    return Err(WindowsHelperExitCode::UnsafePath);
                }
            }
        }

        Ok(())
    }

    /// Oczekuje na normalne zamknięcie procesu macierzystego z limitem czasu.
    fn wait_for_parent_exit(&self) -> Result<(), WindowsHelperExitCode> {
        let pid = self.request.expected_parent_pid;
        let expected_image = self
            .request
            .current_executable
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("SPLogbook.exe");

        let timeout = Duration::from_secs(self.request.parent_process_timeout_seconds);
        let start = Instant::now();

        while start.elapsed() < timeout {
            match self.process_monitor.is_process_running(pid, expected_image) {
                Ok(true) => {
                    // Proces nadal działa - krótki sen bez busy loop
                    sleep(Duration::from_millis(250));
                }
                Ok(false) => {
                    // Proces zakończony! Krótka pauza na zwolnienie blokad plików NTFS
                    sleep(Duration::from_millis(100));
                    return Ok(());
                }
                Err(code) => {
                    return Err(code);
                }
            }
        }

        Err(WindowsHelperExitCode::ParentProcessTimeout)
    }

    /// Tworzy kopię zapasową wyłącznie dla plików `replace_files` w podkatalogu `.rollback`.
    fn create_backup(&mut self) -> Result<(), WindowsHelperExitCode> {
        let root = &self.request.installation_root;
        let rollback_dir = root.join(ROLLBACK_DIR_NAME);

        if rollback_dir.exists() {
            let _ = fs::remove_dir_all(&rollback_dir);
        }
        fs::create_dir_all(&rollback_dir).map_err(|_| WindowsHelperExitCode::BackupFailed)?;

        for rel in &self.request.update_plan_identity.ordered_replace_entries {
            let src = root.join(rel);
            let dst = rollback_dir.join(rel);

            if !src.exists() {
                // Plik do podmiany musi istnieć w aktywnej instalacji
                return Err(WindowsHelperExitCode::BackupFailed);
            }

            if let Some(parent) = dst.parent()
                && !parent.exists()
            {
                fs::create_dir_all(parent).map_err(|_| WindowsHelperExitCode::BackupFailed)?;
            }

            self.file_ops
                .copy(&src, &dst)
                .map_err(|_| WindowsHelperExitCode::BackupFailed)?;

            // Weryfikacja rozmiaru i SHA-256 kopii zapasowej
            let original = file_sha256(&src).map_err(|_| WindowsHelperExitCode::BackupFailed)?;
            let copy = file_sha256(&dst).map_err(|_| WindowsHelperExitCode::BackupFailed)?;
            if original != copy {
                return Err(WindowsHelperExitCode::BackupFailed);
            }

            self.journal.record_backup(rel, &original.1);
        }

        // Zapis stanu dziennika po wykonaniu kopii
        let journal_path = root.join(OPERATION_JOURNAL_FILENAME);
        let _ = self.journal.save_atomic(&journal_path);

        Ok(())
    }

    /// Zapisuje zamiar w dzienniku, kopiuje plik ze stagingu i sprawdza jego sumę.
    ///
    /// Zamiar trafia na dysk przed zmianą pliku: cofnięcie obejmuje też plik, po którego
    /// podmianie coś zawiodło (`D-08-MED-05`).
    fn apply_file(&mut self, rel: &str, op: OperationType) -> Result<(), WindowsHelperExitCode> {
        const FAILED: WindowsHelperExitCode = WindowsHelperExitCode::ApplyFailedRollbackSucceeded;
        let root = &self.request.installation_root;
        let (src, dst) = (root.join(STAGING_DIR_NAME).join(rel), root.join(rel));
        let journal_path = root.join(OPERATION_JOURNAL_FILENAME);

        self.journal.record_intent(rel, op);
        self.journal
            .save_atomic(&journal_path)
            .map_err(|_| WindowsHelperExitCode::PersistenceFailed)?;
        self.file_ops.copy(&src, &dst).map_err(|_| FAILED)?;

        let expected = self.request.staging_file_expectations.get(rel);
        let wanted = match expected {
            Some(file) => (file.size, file.sha256.clone()),
            None => file_sha256(&src).map_err(|_| FAILED)?,
        };
        if file_sha256(&dst).map_err(|_| FAILED)? != wanted {
            return Err(FAILED);
        }
        if let Ok(f) = OpenOptions::new().read(true).write(true).open(&dst) {
            let _ = f.sync_all();
        }
        self.journal.record_apply(rel, op);
        let _ = self.journal.save_atomic(&journal_path);
        Ok(())
    }

    /// Wykonuje operacje podmiany (`replace`) oraz utworzenia (`create`) plików.
    fn apply_plan_operations(
        &mut self,
        completed_ops: &mut usize,
    ) -> Result<(), WindowsHelperExitCode> {
        let request = self.request;
        let root = &request.installation_root;
        let staging_dir = root.join(STAGING_DIR_NAME);

        // 1. Podmiana plików `replace_files`
        for rel in &request.update_plan_identity.ordered_replace_entries {
            let src = staging_dir.join(rel);
            let dst = root.join(rel);

            if !src.exists() {
                return Err(WindowsHelperExitCode::ApplyFailedRollbackSucceeded);
            }

            if is_protected_user_path(&dst) {
                return Err(WindowsHelperExitCode::UnsafePath);
            }

            self.apply_file(rel, OperationType::Replace)?;
            *completed_ops += 1;
        }

        // 2. Utworzenie nowych plików `create_files`
        for rel in &request.update_plan_identity.ordered_create_entries {
            let src = staging_dir.join(rel);
            let dst = root.join(rel);

            if !src.exists() {
                return Err(WindowsHelperExitCode::ApplyFailedRollbackSucceeded);
            }

            if dst.exists() {
                // Plik create nie może istnieć przed utworzeniem (zasada fail-closed)
                return Err(WindowsHelperExitCode::UnsafePath);
            }

            if is_protected_user_path(&dst) {
                return Err(WindowsHelperExitCode::UnsafePath);
            }

            if let Some(parent) = dst.parent()
                && !parent.exists()
            {
                let _ = fs::create_dir_all(parent);
            }

            self.apply_file(rel, OperationType::Create)?;
            *completed_ops += 1;
        }

        Ok(())
    }

    /// Dowód zdrowia pod `path`: `Some(true)` — poprawny dla tej próby, `Some(false)` —
    /// odczytany, lecz odrzucony, `None` — brak albo w trakcie zapisu (krótka pauza).
    fn read_health_proof(&self, path: &std::path::Path) -> Option<bool> {
        if !path.exists() {
            return None;
        }
        let proof = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<HealthProof>(&bytes).ok());
        let Some(proof) = proof else {
            sleep(Duration::from_millis(100));
            return None;
        };
        Some(
            proof
                .validate(
                    &self.request.attempt_id,
                    &self.request.expected_target_version,
                    &self.request.expected_target_commit,
                    DEFAULT_HEALTH_PROOF_MAX_AGE_SECS,
                )
                .is_ok(),
        )
    }

    /// Uruchamia kandydata i czeka na zweryfikowany dowód zdrowia `HealthProof`.
    fn verify_candidate_health(&mut self) -> (HealthResultKind, WindowsHelperExitCode) {
        let root = &self.request.installation_root;
        let candidate_exe = root.join(&self.request.update_plan_identity.candidate_executable);
        let health_proof_path = &self.request.health_proof_path;

        // Przed startem kandydata usuwamy wyłącznie własny stary dowód zdrowia
        if health_proof_path.exists() {
            let _ = fs::remove_file(health_proof_path);
        }

        let mut child_handle = match self.candidate_launcher.launch_candidate(
            &candidate_exe,
            &self.request.attempt_id,
            health_proof_path,
            &self.request.expected_target_version,
            &self.request.expected_target_commit,
        ) {
            Ok(handle) => handle,
            Err(code) => return (HealthResultKind::Crash, code),
        };

        let timeout = Duration::from_secs(self.request.candidate_health_timeout_seconds);
        let start = Instant::now();

        while start.elapsed() < timeout {
            match self.read_health_proof(health_proof_path) {
                Some(true) => return (HealthResultKind::Passed, WindowsHelperExitCode::Success),
                Some(false) => {
                    // Dowód odrzucony
                    let _ = child_handle.terminate();
                    return (
                        HealthResultKind::Rejected,
                        WindowsHelperExitCode::HealthRejectedRollbackSucceeded,
                    );
                }
                None => {}
            }

            // Sprawdzamy czy kandydat nie uległ awarii (crash/exit)
            match child_handle.is_alive() {
                Ok(false) => {
                    // `10B.1h` (`F-MED-17`): kandydat mógł zapisać dowód tuż przed wyjściem —
                    // sprawdzamy go raz jeszcze, zanim uznamy wyjście za awarię (jak fallback).
                    return match self.read_health_proof(health_proof_path) {
                        Some(true) => (HealthResultKind::Passed, WindowsHelperExitCode::Success),
                        Some(false) => (
                            HealthResultKind::Rejected,
                            WindowsHelperExitCode::HealthRejectedRollbackSucceeded,
                        ),
                        None => (
                            HealthResultKind::Crash,
                            WindowsHelperExitCode::CandidateLaunchFailedRollbackSucceeded,
                        ),
                    };
                }
                Err(code) => {
                    let _ = child_handle.terminate();
                    return (HealthResultKind::Crash, code);
                }
                Ok(true) => {}
            }

            sleep(Duration::from_millis(200));
        }

        // Limit czasu upłynął
        let _ = child_handle.terminate();
        (
            HealthResultKind::TimedOut,
            WindowsHelperExitCode::HealthTimeoutRollbackSucceeded,
        )
    }

    /// Wykonuje deterministyczną i idempotentną procedurę rollbacku.
    pub fn execute_rollback(&mut self) -> RollbackResultKind {
        self.log_diagnostic("Rozpoczęcie procedury wycofywania zmian (Rollback)");
        let root = &self.request.installation_root;
        let rollback_dir = root.join(ROLLBACK_DIR_NAME);
        let journal_path = root.join(OPERATION_JOURNAL_FILENAME);

        let mut errors_encountered = 0;

        // 1. Usunięcie wszystkich utworzonych plików `create_files`
        for entry in self.journal.entries.iter_mut().filter(|e| {
            e.op_type == OperationType::Create && e.is_touched() && !e.rollback_performed
        }) {
            let target = root.join(&entry.relative_path);
            if target.exists() {
                if is_protected_user_path(&target) {
                    errors_encountered += 1;
                    continue;
                }
                if self.file_ops.remove_file(&target).is_ok() && !target.exists() {
                    entry.rollback_performed = true;
                } else {
                    errors_encountered += 1;
                }
            } else {
                entry.rollback_performed = true;
            }
        }

        // 2. Przywrócenie podmienionych plików `replace_files` z katalogu `.rollback`
        for entry in self.journal.entries.iter_mut().filter(|e| {
            e.op_type == OperationType::Replace && e.is_touched() && !e.rollback_performed
        }) {
            let bkp = rollback_dir.join(&entry.relative_path);
            let dst = root.join(&entry.relative_path);

            if !bkp.exists() {
                errors_encountered += 1;
                continue;
            }

            if is_protected_user_path(&dst) {
                errors_encountered += 1;
                continue;
            }

            if self.file_ops.copy(&bkp, &dst).is_ok() {
                // Plik jest przywrócony dopiero wtedy, gdy zgadza się jego suma.
                let restored = file_sha256(&dst).ok().map(|(_, sha)| sha);
                if restored.is_some() && restored == entry.backup_sha256 {
                    entry.rollback_performed = true;
                } else {
                    errors_encountered += 1;
                }
            } else {
                errors_encountered += 1;
            }
        }

        let _ = self.journal.save_atomic(&journal_path);

        if errors_encountered == 0 {
            self.log_diagnostic("Rollback zakończony pełnym sukcesem");
            RollbackResultKind::Success
        } else {
            self.log_diagnostic(&format!(
                "Rollback częściowy: wystąpiło {errors_encountered} błędów"
            ));
            RollbackResultKind::Partial
        }
    }

    /// Bezpieczne czyszczenie po pomyślnej aktualizacji.
    fn cleanup_on_success(&self) {
        let root = &self.request.installation_root;
        let staging_dir = root.join(STAGING_DIR_NAME);
        let health_proof_path = &self.request.health_proof_path;

        // Nowe pliki są sprawdzone. Zostawiony dziennik mówiłby po nieudanym zapisie wyniku, że
        // pliki są pomieszane (`RD-4-LOW-02`).
        let _ = fs::remove_file(root.join(OPERATION_JOURNAL_FILENAME));

        // Usuwamy staging
        if staging_dir.exists() {
            let _ = fs::remove_dir_all(&staging_dir);
        }

        // Usuwamy plik dowodu zdrowia
        if health_proof_path.exists() {
            let _ = fs::remove_file(health_proof_path);
        }

        // Zgodnie z ADR-03 katalog `.rollback` jest zachowywany zgodnie z konserwatywną polityką retencji
        self.log_diagnostic("Katalog .rollback zachowany zgodnie z otwartą polityką retencji");
    }

    /// Buduje, trwale zapisuje i zwraca rekord wyniku `WindowsHelperResult`.
    #[allow(clippy::too_many_arguments)]
    fn build_result(
        &self,
        final_state: UpdateStateId,
        category: HelperResultCategory,
        exit_code: WindowsHelperExitCode,
        rollback: Option<RollbackResultKind>,
        health: Option<HealthResultKind>,
        completed_ops: usize,
        total_ops: usize,
        backup_retained: bool,
        manual_recovery_required: bool,
        summary: String,
    ) -> (WindowsHelperExitCode, WindowsHelperResult) {
        let mut res = WindowsHelperResult::new(
            self.request.attempt_id,
            self.request.plan_digest.clone(),
            final_state,
            "NativeRust",
            category,
            exit_code,
            rollback,
            health,
            completed_ops,
            total_ops,
            backup_retained,
            manual_recovery_required,
            summary,
        );

        if final_state == UpdateStateId::Committed {
            res.verified_version_after_operation =
                Some(self.request.expected_target_version.clone());
            res.verified_commit_after_operation = Some(self.request.expected_target_commit.clone());
        } else if let Some(ref inst_ver) = self.request.installed_version {
            res.verified_version_after_operation = Some(inst_ver.clone());
        }

        // Plik bywa chwilę zajęty przez program ochronny.
        for attempt in 1..=5 {
            match res.save_atomic(&self.request.result_record_path) {
                Ok(()) => break,
                Err(e) => self.log_diagnostic(&format!("Wynik niezapisany (próba {attempt}): {e}")),
            }
            std::thread::sleep(std::time::Duration::from_millis(100 * attempt));
        }
        (exit_code, res)
    }

    /// Zapisuje zredagowany log diagnostyczny do wskazanego pliku.
    fn log_diagnostic(&self, message: &str) {
        let log_path = &self.request.diagnostic_log_path;
        let now = Timestamp::now().to_string();
        let attempt = self.request.attempt_id;
        let line = format!("[{now}] [{attempt}] {message}\n");

        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Dokonuje weryfikacji tożsamości i integralności natywnego pomocnika Windows (`splogbook-updater.exe`).
/// Sprawdza istnienie pliku, brak dowiązań symbolicznych, obecność prawidłowego nagłówka DOS MZ,
/// prawidłowego nagłówka PE oraz sygnatury architektury x86_64 (`IMAGE_FILE_MACHINE_AMD64 = 0x8664`).
pub fn validate_native_helper_identity(helper_path: &Path) -> Result<(), UpdaterError> {
    if !helper_path.exists() {
        return Err(UpdaterError::SafetyGate(format!(
            "Plik pomocnika Windows nie istnieje: {}",
            helper_path.display()
        )));
    }

    let meta = fs::symlink_metadata(helper_path)
        .map_err(|e| UpdaterError::Io(format!("Nie można odczytać metadanych pomocnika: {e}")))?;

    if meta.file_type().is_symlink() {
        return Err(UpdaterError::SafetyGate(
            "Plik pomocnika Windows nie może być dowiązaniem symbolicznym".to_string(),
        ));
    }

    if !meta.file_type().is_file() {
        return Err(UpdaterError::SafetyGate(
            "Ścieżka pomocnika Windows nie wskazuje na zwykły plik".to_string(),
        ));
    }

    let len = meta.len();
    if !(64..=100 * 1024 * 1024).contains(&len) {
        return Err(UpdaterError::SafetyGate(format!(
            "Rozmiar pomocnika Windows ({len} bajtów) poza bezpiecznym zakresem"
        )));
    }

    let bytes = fs::read(helper_path)
        .map_err(|e| UpdaterError::Io(format!("Nie można odczytać pliku pomocnika: {e}")))?;

    // 1. Sprawdzenie sygnatury DOS MZ (0x4D, 0x5A)
    if bytes.len() < 64 || bytes[0] != 0x4D || bytes[1] != 0x5A {
        return Err(UpdaterError::SafetyGate(
            "Brak prawidłowej sygnatury DOS MZ w pomocniku Windows".to_string(),
        ));
    }

    // 2. Odczyt offsetu nagłówka PE (e_lfanew) z offsetu 0x3C (4 bajty little-endian)
    let e_lfanew =
        u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    if e_lfanew < 64 || e_lfanew + 24 > bytes.len() {
        return Err(UpdaterError::SafetyGate(
            "Nieprawidłowy offset nagłówka PE (e_lfanew) w pomocniku Windows".to_string(),
        ));
    }

    // 3. Sprawdzenie sygnatury PE (0x50, 0x45, 0x00, 0x00 -> "PE\0\0")
    if bytes[e_lfanew] != 0x50
        || bytes[e_lfanew + 1] != 0x45
        || bytes[e_lfanew + 2] != 0x00
        || bytes[e_lfanew + 3] != 0x00
    {
        return Err(UpdaterError::SafetyGate(
            "Brak prawidłowej sygnatury PE w pomocniku Windows".to_string(),
        ));
    }

    // 4. Sprawdzenie architektury COFF (IMAGE_FILE_MACHINE_AMD64 = 0x8664)
    let machine = u16::from_le_bytes([bytes[e_lfanew + 4], bytes[e_lfanew + 5]]);
    if machine != 0x8664 {
        return Err(UpdaterError::SafetyGate(format!(
            "Nieobsługiwana architektura pomocnika Windows: 0x{machine:04x} (oczekiwano 0x8664 AMD64)"
        )));
    }

    Ok(())
}

// ============================================================================
// Testy jednostkowe silnika pomocnika
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::updater::ManagementMode;
    use crate::cloud::updater::UpdatePlan;
    use crate::cloud::updater::helper_protocol::{
        CURRENT_HELPER_REQUEST_VERSION, StagingFileExpectation, UpdatePlanIdentity,
    };
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tempfile::tempdir;

    struct MockMonitor {
        call_count: Arc<AtomicU32>,
        terminate_after_polls: u32,
    }

    impl ProcessMonitor for MockMonitor {
        fn is_process_running(
            &self,
            _pid: u32,
            _expected_image: &str,
        ) -> Result<bool, WindowsHelperExitCode> {
            let cnt = self.call_count.fetch_add(1, Ordering::SeqCst);
            if cnt >= self.terminate_after_polls {
                Ok(false)
            } else {
                Ok(true)
            }
        }
    }

    struct MockCandidateChild;
    impl HelperCandidateChild for MockCandidateChild {
        fn is_alive(&mut self) -> Result<bool, WindowsHelperExitCode> {
            Ok(true)
        }
        fn terminate(&mut self) -> Result<(), WindowsHelperExitCode> {
            Ok(())
        }
    }

    /// Kandydat, który zapisuje dowód zdrowia i kończy pracę między dwoma sprawdzeniami.
    struct ExitingCandidate(Option<(PathBuf, HealthProof)>);
    impl HelperCandidateChild for ExitingCandidate {
        fn is_alive(&mut self) -> Result<bool, WindowsHelperExitCode> {
            if let Some((path, proof)) = self.0.take() {
                fs::write(path, serde_json::to_string(&proof).unwrap()).unwrap();
            }
            Ok(false)
        }
        fn terminate(&mut self) -> Result<(), WindowsHelperExitCode> {
            Ok(())
        }
    }

    struct MockLauncher {
        create_valid_proof: bool,
    }

    impl CandidateLauncher for MockLauncher {
        fn launch_candidate(
            &self,
            _candidate_exe: &Path,
            attempt_id: &UpdateAttemptId,
            health_proof_path: &Path,
            expected_version: &str,
            expected_commit: &str,
        ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode> {
            if self.create_valid_proof {
                let proof = HealthProof::new(
                    *attempt_id,
                    expected_version,
                    expected_commit,
                    "windows-x86_64",
                    crate::cloud::updater::InstallationType::WindowsPortableZip,
                );
                let json = serde_json::to_string_pretty(&proof).unwrap();
                fs::write(health_proof_path, json).unwrap();
            }
            Ok(Box::new(MockCandidateChild))
        }
    }

    struct ExitingLauncher;
    impl CandidateLauncher for ExitingLauncher {
        fn launch_candidate(
            &self,
            _candidate_exe: &Path,
            attempt_id: &UpdateAttemptId,
            health_proof_path: &Path,
            expected_version: &str,
            expected_commit: &str,
        ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode> {
            let proof = HealthProof::new(
                *attempt_id,
                expected_version,
                expected_commit,
                "windows-x86_64",
                crate::cloud::updater::InstallationType::WindowsPortableZip,
            );
            Ok(Box::new(ExitingCandidate(Some((
                health_proof_path.to_path_buf(),
                proof,
            )))))
        }
    }

    /// `10B.1h` (`F-MED-17`): dowód zapisany tuż przed wyjściem kandydata nie wywołuje rollbacku.
    #[test]
    fn f_med_17_proof_written_just_before_exit_is_accepted() {
        let (_dir, req) = setup_test_environment();
        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = ExitingLauncher;
        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let (exit_code, result) = engine.execute();
        assert_eq!(exit_code, WindowsHelperExitCode::Success);
        assert_eq!(result.result_category, HelperResultCategory::Success);
    }

    fn setup_test_environment() -> (tempfile::TempDir, WindowsHelperRequest) {
        let dir = tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let staging = root.join(STAGING_DIR_NAME);
        fs::create_dir_all(&staging).unwrap();

        // Aktywne pliki
        fs::write(root.join("SPLogbook.exe"), b"OLD_BIN").unwrap();
        fs::write(root.join("lib.dll"), b"OLD_LIB").unwrap();

        // Pliki w stagingu
        fs::write(staging.join("SPLogbook.exe"), b"NEW_BIN").unwrap();
        fs::write(staging.join("lib.dll"), b"NEW_LIB").unwrap();
        fs::create_dir_all(staging.join("resources")).unwrap();
        fs::write(staging.join("resources/new.dat"), b"NEW_RES").unwrap();

        let attempt = UpdateAttemptId::generate();
        let plan = UpdatePlan {
            replace_files: vec![
                (PathBuf::from("SPLogbook.exe"), root.join("SPLogbook.exe")),
                (PathBuf::from("lib.dll"), root.join("lib.dll")),
            ],
            create_files: vec![(
                PathBuf::from("resources/new.dat"),
                root.join("resources/new.dat"),
            )],
            preserve_files: Vec::new(),
            rejected_files: Vec::new(),
        };

        let plan_identity = UpdatePlanIdentity::from_plan(
            attempt,
            &root,
            &plan,
            "SPLogbook.exe",
            "1.2.1",
            "commit123",
            "0000000000000000000000000000000000000000000000000000000000000000",
        )
        .unwrap();

        let plan_digest = plan_identity.compute_digest();

        // Trwały rekord transakcji
        let mut trans = UpdateTransaction::new(
            attempt,
            "1.2.1".to_string(),
            "v1.2.1".to_string(),
            "windows".to_string(),
            "x86_64".to_string(),
            "windows-portable-zip".to_string(),
            crate::cloud::updater::InstallationType::WindowsPortableZip,
            "manifest_digest".to_string(),
            "SPLogbook-Windows-x64.zip".to_string(),
            1000,
            "asset_sha".to_string(),
            staging.clone(),
            &root,
        )
        .unwrap();
        trans.set_plan_digest(&plan_digest);
        trans.save_to_dir(&root).unwrap();

        let req = WindowsHelperRequest {
            request_version: CURRENT_HELPER_REQUEST_VERSION,
            attempt_id: attempt,
            transaction_record_path: root.join(".update_transaction.json"),
            installation_root: root.clone(),
            current_executable: root.join("SPLogbook.exe"),
            candidate_executable: root.join("SPLogbook.exe"),
            expected_parent_pid: 12345,
            expected_current_binary_identity: None,
            installed_version: Some("1.2.0".to_string()),
            expected_target_version: "1.2.1".to_string(),
            expected_target_commit: "commit123".to_string(),
            update_management_mode: ManagementMode::SelfManaged,
            update_plan_identity: plan_identity,
            plan_digest,
            health_proof_path: root.join(".health_ok"),
            parent_process_timeout_seconds: 5,
            candidate_health_timeout_seconds: 5,
            result_record_path: root.join(".update_helper_result.json"),
            diagnostic_log_path: root.join("helper_test.log"),
            staging_file_expectations: std::collections::BTreeMap::new(),
            enforce_strict_staging_entries: false,
            relaunch_after_update: false,
        };

        (dir, req)
    }

    #[test]
    fn helper_engine_full_success_flow() {
        let (dir, req) = setup_test_environment();
        let root = dir.path();

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = MockLauncher {
            create_valid_proof: true,
        };

        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let (exit_code, result) = engine.execute();

        assert_eq!(exit_code, WindowsHelperExitCode::Success);
        assert_eq!(result.result_category, HelperResultCategory::Success);

        // Weryfikacja podmiany
        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"NEW_BIN");
        assert_eq!(fs::read(root.join("lib.dll")).unwrap(), b"NEW_LIB");
        assert_eq!(
            fs::read(root.join("resources/new.dat")).unwrap(),
            b"NEW_RES"
        );

        // Kopia zapasowa zachowana zgodnie z polityką ADR-03
        assert!(root.join(ROLLBACK_DIR_NAME).exists());
        assert_eq!(
            fs::read(root.join(ROLLBACK_DIR_NAME).join("SPLogbook.exe")).unwrap(),
            b"OLD_BIN"
        );
        assert_eq!(
            fs::read(root.join(ROLLBACK_DIR_NAME).join("lib.dll")).unwrap(),
            b"OLD_LIB"
        );

        // Log diagnostyczny powstał
        assert!(root.join("helper_test.log").exists());
    }

    #[test]
    fn helper_engine_health_timeout_triggers_deterministic_rollback() {
        let (dir, req) = setup_test_environment();
        let root = dir.path();

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        // Nie tworzymy dowodu zdrowia, symulując timeout
        let launcher = MockLauncher {
            create_valid_proof: false,
        };

        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let (exit_code, result) = engine.execute();

        assert_eq!(
            exit_code,
            WindowsHelperExitCode::HealthTimeoutRollbackSucceeded
        );
        assert_eq!(
            result.result_category,
            HelperResultCategory::FailedRollbackSucceeded
        );
        assert_eq!(result.rollback_result, Some(RollbackResultKind::Success));

        // Pliki oryginalne zostały przywrócone!
        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"OLD_BIN");
        assert_eq!(fs::read(root.join("lib.dll")).unwrap(), b"OLD_LIB");

        // Nowo utworzony plik create_files został usunięty!
        assert!(!root.join("resources/new.dat").exists());
    }

    #[test]
    fn helper_rollback_is_idempotent() {
        let (dir, req) = setup_test_environment();
        let root = dir.path();

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = MockLauncher {
            create_valid_proof: false,
        };

        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let _ = engine.execute();

        // Pierwszy rollback przywrócił pliki. Powtórny rollback na tym samym dzienniku jest bezpieczny:
        let second_rollback = engine.execute_rollback();
        assert_eq!(second_rollback, RollbackResultKind::Success);

        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"OLD_BIN");
        assert_eq!(fs::read(root.join("lib.dll")).unwrap(), b"OLD_LIB");
    }

    #[test]
    fn helper_engine_rejects_missing_staging_source_pre_apply() {
        let (dir, req) = setup_test_environment();
        let root = dir.path();

        // Usuwamy jedno ze źródeł stagingu
        fs::remove_file(root.join(STAGING_DIR_NAME).join("lib.dll")).unwrap();

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = MockLauncher {
            create_valid_proof: true,
        };

        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let (exit_code, result) = engine.execute();

        assert_eq!(exit_code, WindowsHelperExitCode::InvalidArguments);
        assert_eq!(
            result.result_category,
            HelperResultCategory::AbortedPreApply
        );
        assert_eq!(result.final_update_state, UpdateStateId::FailedPreApply);

        // Żadne pliki w root nie zostały zmodyfikowane
        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"OLD_BIN");
        assert_eq!(fs::read(root.join("lib.dll")).unwrap(), b"OLD_LIB");
        assert!(!root.join("resources/new.dat").exists());
    }

    #[test]
    fn helper_engine_rejects_existing_create_target_pre_apply() {
        let (dir, req) = setup_test_environment();
        let root = dir.path();

        // Plik create już istnieje w katalogu docelowym przed operacją
        fs::create_dir_all(root.join("resources")).unwrap();
        fs::write(root.join("resources/new.dat"), b"ALREADY_EXISTS").unwrap();

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = MockLauncher {
            create_valid_proof: true,
        };

        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let (exit_code, result) = engine.execute();

        assert_eq!(exit_code, WindowsHelperExitCode::UnsafePath);
        assert_eq!(
            result.result_category,
            HelperResultCategory::AbortedPreApply
        );
        assert_eq!(result.final_update_state, UpdateStateId::FailedPreApply);

        // Istniejący plik nie został nadpisany
        assert_eq!(
            fs::read(root.join("resources/new.dat")).unwrap(),
            b"ALREADY_EXISTS"
        );
        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"OLD_BIN");
    }

    #[test]
    fn helper_engine_rejects_staging_hash_mismatch_pre_apply() {
        let (dir, mut req) = setup_test_environment();
        let root = dir.path();

        // Dodajemy oczekiwanie na poprawny hash, a plik ma inną zawartość
        req.staging_file_expectations.insert(
            "SPLogbook.exe".to_string(),
            StagingFileExpectation {
                size: 7,
                sha256: "0000000000000000000000000000000000000000000000000000000000000000"
                    .to_string(),
            },
        );

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = MockLauncher {
            create_valid_proof: true,
        };

        let mut engine = WindowsHelperEngine::new(&req, &monitor, &launcher);
        let (exit_code, result) = engine.execute();

        assert_eq!(exit_code, WindowsHelperExitCode::InvalidArguments);
        assert_eq!(
            result.result_category,
            HelperResultCategory::AbortedPreApply
        );
        assert_eq!(result.final_update_state, UpdateStateId::FailedPreApply);

        // Żadne pliki nie zostały naruszone
        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"OLD_BIN");
    }

    struct FaultyFileOps {
        fail_copy_on_target_substring: &'static str,
    }

    impl HelperFileOperations for FaultyFileOps {
        fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
            if from.to_string_lossy().contains(".staging")
                && to
                    .to_string_lossy()
                    .contains(self.fail_copy_on_target_substring)
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Injected fault during apply copy",
                ));
            }
            fs::copy(from, to)
        }

        fn remove_file(&self, path: &Path) -> std::io::Result<()> {
            fs::remove_file(path)
        }
    }

    #[test]
    fn helper_engine_fault_injection_interrupted_apply_triggers_rollback() {
        let (dir, req) = setup_test_environment();
        let root = dir.path();

        let monitor = MockMonitor {
            call_count: Arc::new(AtomicU32::new(0)),
            terminate_after_polls: 1,
        };
        let launcher = MockLauncher {
            create_valid_proof: true,
        };

        // Wstrzyknięcie błędu podczas kopiowania lib.dll (druga operacja replace)
        let faulty_ops = FaultyFileOps {
            fail_copy_on_target_substring: "lib.dll",
        };

        let mut engine = WindowsHelperEngine::with_file_ops(&req, &monitor, &launcher, &faulty_ops);
        let (exit_code, result) = engine.execute();

        assert_eq!(
            exit_code,
            WindowsHelperExitCode::ApplyFailedRollbackSucceeded
        );
        assert_eq!(
            result.result_category,
            HelperResultCategory::FailedRollbackSucceeded
        );
        assert_eq!(result.rollback_result, Some(RollbackResultKind::Success));

        // Plik SPLogbook.exe (który zdążył być podmieniony) został przywrócony z kopii zapasowej
        assert_eq!(fs::read(root.join("SPLogbook.exe")).unwrap(), b"OLD_BIN");
        assert_eq!(fs::read(root.join("lib.dll")).unwrap(), b"OLD_LIB");
    }

    fn create_mock_pe(machine: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 128];
        buf[0] = 0x4D; // 'M'
        buf[1] = 0x5A; // 'Z'
        // e_lfanew at 0x3C = 64 (0x40)
        buf[0x3C] = 0x40;
        // PE\0\0 at 0x40
        buf[0x40] = 0x50; // 'P'
        buf[0x41] = 0x45; // 'E'
        buf[0x42] = 0x00;
        buf[0x43] = 0x00;
        // Machine at 0x44 (e_lfanew + 4)
        let m_bytes = machine.to_le_bytes();
        buf[0x44] = m_bytes[0];
        buf[0x45] = m_bytes[1];
        buf
    }

    #[test]
    fn validate_native_helper_identity_accepts_valid_pe_x86_64() {
        let temp = tempfile::tempdir().unwrap();
        let helper = temp.path().join("splogbook-updater.exe");
        let pe_data = create_mock_pe(0x8664);
        fs::write(&helper, pe_data).unwrap();

        let res = validate_native_helper_identity(&helper);
        assert!(res.is_ok());
    }

    #[test]
    fn validate_native_helper_identity_rejects_missing_file() {
        let temp = tempfile::tempdir().unwrap();
        let helper = temp.path().join("non_existent_helper.exe");

        let res = validate_native_helper_identity(&helper);
        assert!(matches!(res, Err(UpdaterError::SafetyGate(msg)) if msg.contains("nie istnieje")));
    }

    #[test]
    fn validate_native_helper_identity_rejects_non_mz_header() {
        let temp = tempfile::tempdir().unwrap();
        let helper = temp.path().join("splogbook-updater.exe");
        let mut pe_data = create_mock_pe(0x8664);
        pe_data[0] = 0x7F;
        pe_data[1] = b'E'; // ELF header
        fs::write(&helper, pe_data).unwrap();

        let res = validate_native_helper_identity(&helper);
        assert!(matches!(res, Err(UpdaterError::SafetyGate(msg)) if msg.contains("DOS MZ")));
    }

    #[test]
    fn validate_native_helper_identity_rejects_invalid_pe_header() {
        let temp = tempfile::tempdir().unwrap();
        let helper = temp.path().join("splogbook-updater.exe");
        let mut pe_data = create_mock_pe(0x8664);
        pe_data[0x40] = b'N';
        pe_data[0x41] = b'E'; // NE header instead of PE
        fs::write(&helper, pe_data).unwrap();

        let res = validate_native_helper_identity(&helper);
        assert!(matches!(res, Err(UpdaterError::SafetyGate(msg)) if msg.contains("sygnatury PE")));
    }

    #[test]
    fn validate_native_helper_identity_rejects_wrong_architecture() {
        let temp = tempfile::tempdir().unwrap();
        let helper = temp.path().join("splogbook-updater.exe");
        // i386 machine type 0x014c
        let pe_data = create_mock_pe(0x014c);
        fs::write(&helper, pe_data).unwrap();

        let res = validate_native_helper_identity(&helper);
        assert!(
            matches!(res, Err(UpdaterError::SafetyGate(msg)) if msg.contains("Nieobsługiwana architektura"))
        );
    }

    #[test]
    fn validate_native_helper_identity_rejects_corrupted_e_lfanew() {
        let temp = tempfile::tempdir().unwrap();
        let helper = temp.path().join("splogbook-updater.exe");
        let mut pe_data = create_mock_pe(0x8664);
        pe_data[0x3C] = 0x10; // offset too small (< 64)
        fs::write(&helper, pe_data).unwrap();

        let res = validate_native_helper_identity(&helper);
        assert!(matches!(res, Err(UpdaterError::SafetyGate(msg)) if msg.contains("e_lfanew")));
    }

    #[test]
    fn system_process_monitor_reads_process_state_from_the_os() {
        let monitor = SystemProcessMonitor;
        let exe = std::env::current_exe().unwrap();
        let own_name = exe.file_name().unwrap().to_string_lossy().into_owned();

        assert_eq!(
            monitor.is_process_running(std::process::id(), &own_name),
            Ok(true)
        );
        // Ten sam PID z inną nazwą programu = PID użyty ponownie przez obcy proces.
        assert_eq!(
            monitor.is_process_running(std::process::id(), "SPLogbook.exe"),
            Err(WindowsHelperExitCode::ParentProcessIdentityMismatch)
        );
        assert_eq!(
            monitor.is_process_running(0xFFFF_FFFE, "SPLogbook.exe"),
            Ok(false)
        );
    }
}
