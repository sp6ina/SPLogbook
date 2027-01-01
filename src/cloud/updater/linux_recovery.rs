// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Naprawa aktualizacji Linux Portable przerwanej w połowie (`D-08-HIGH-01`).
//!
//! Zanim aktualizator zmieni pierwszy plik, zapisuje w dzienniku wszystkie pliki planu razem
//! z sumami starej i nowej wersji. Przy starcie programu, przed otwarciem okna, dziennik
//! mówi więc dokładnie, co przywrócić; nie zależy to od chwili, w której proces zginął.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::helper_protocol::{
    HelperResultCategory, StagingFileExpectation, WindowsHelperExitCode, WindowsHelperResult,
    validate_and_normalize_relative_path,
};
use super::lock::{
    UPDATE_LOCK_FILENAME, UpdateLockGuard, UpdateLockRecord, release_lock_for_attempt,
};
use super::process::{ProcessState, image_matches, process_state};
use super::windows_helper::{
    HelperFileOperations, HelperOperationJournal, OPERATION_JOURNAL_FILENAME, OperationType,
    ROLLBACK_DIR_NAME, STAGING_DIR_NAME, SystemFileOperations,
};
use super::{
    CURRENT_RECORD_VERSION, HEALTH_PROOF_FILENAME, InstallationType, TRANSACTION_FILE_NAME,
    UpdateAttemptId, UpdateFileClass, UpdatePlan, UpdateStartupOutcome, UpdateStateId,
    UpdateTransaction, UpdaterError, classify_update_path, file_sha256,
};

/// Wersja i commit działającego programu.
#[derive(Debug, Clone, Copy)]
pub struct RunningBuild<'a> {
    pub version: &'a str,
    pub commit: &'a str,
}

impl RunningBuild<'static> {
    /// Ten program.
    #[must_use]
    pub fn current() -> Self {
        let identity = crate::core::build_info::BuildIdentity::current();
        Self {
            version: identity.package_version,
            commit: identity.git_commit_hash,
        }
    }
}

impl RunningBuild<'_> {
    /// Ani stara, ani nowa wersja: operator sam wgrał inną.
    fn is_foreign_to(&self, tx: &UpdateTransaction) -> bool {
        let old = tx.installed_version.as_deref();
        !self.is_target_of(tx) && old.is_some_and(|old| old != self.version)
    }

    fn is_target_of(&self, tx: &UpdateTransaction) -> bool {
        self.version == tx.release_version && tx.commit_identity.as_deref() == Some(self.commit)
    }
}

/// Plik tymczasowy, z którego powstaje `target`.
fn temporary(target: &Path, attempt: UpdateAttemptId) -> PathBuf {
    let name = target
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    target.with_file_name(format!(".{name}.{}.new", attempt.as_file_component()))
}

/// Nazwa katalogu w systemie plików przetrwa brak prądu dopiero po jego zapisaniu.
fn sync_directory(path: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(path) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Kopiuje `src` obok `dst`, sprawdza sumę kopii i podmienia `dst` atomowym `rename`.
///
/// Tak podmieniony plik może być działającą binarką (Linux nie pozwala do niej pisać, ale
/// pozwala zastąpić wpis katalogu). Przerwanie ani uszkodzona kopia nie zmieniają `dst`.
pub(super) fn replace_file(
    file_ops: &dyn HelperFileOperations,
    src: &Path,
    dst: &Path,
    attempt: UpdateAttemptId,
    sha256: &str,
) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let copy = temporary(dst, attempt);
    let _ = std::fs::remove_file(&copy);
    let replaced = file_ops
        .copy(src, &copy)
        .and_then(|_| file_sha256(&copy))
        .and_then(|(_, written)| {
            if written == sha256 {
                std::fs::rename(&copy, dst)
            } else {
                Err(std::io::Error::other("SHA-256 mismatch after copying"))
            }
        });
    if replaced.is_err() {
        let _ = std::fs::remove_file(&copy);
    } else if let Some(parent) = dst.parent() {
        sync_directory(parent);
    }
    replaced
}

/// Kopiuje podmieniane pliki do `.rollback` i zapisuje dziennik całego planu.
///
/// Kolejność wpisów jest kolejnością podmiany: nowe pliki, pozostałe pliki, na końcu program.
/// Dopóki program jest stary, przerwaną aktualizację cofnie on sam.
pub(super) fn back_up(
    root: &Path,
    plan: &UpdatePlan,
    wanted: &BTreeMap<String, StagingFileExpectation>,
    executable: &str,
    plan_of: (UpdateAttemptId, &str),
    file_ops: &dyn HelperFileOperations,
) -> Result<HelperOperationJournal, UpdaterError> {
    let rollback = root.join(ROLLBACK_DIR_NAME);
    std::fs::create_dir_all(&rollback).map_err(|e| {
        UpdaterError::Io(format!("Nie można utworzyć katalogu kopii zapasowej: {e}"))
    })?;
    let new_sum = |rel: &Path| -> Result<(String, String), UpdaterError> {
        let rel = validate_and_normalize_relative_path(rel)?;
        let sum = wanted.get(&rel).map(|file| file.sha256.clone());
        let sum = sum.ok_or_else(|| UpdaterError::Io(format!("Brak sumy pliku {rel}")))?;
        Ok((rel, sum))
    };
    let (attempt, digest) = plan_of;
    let mut journal = HelperOperationJournal::new(attempt, digest.to_string());
    for (rel, _) in &plan.create_files {
        let (rel, sum) = new_sum(rel)?;
        journal.record_plan(&rel, OperationType::Create, None, &sum);
    }
    let (program, others): (Vec<_>, Vec<_>) = plan
        .replace_files
        .iter()
        .partition(|(rel, _)| rel.as_path() == Path::new(executable));
    for (rel, original) in others.into_iter().chain(program) {
        let copy = rollback.join(rel);
        if let Some(parent) = copy.parent() {
            std::fs::create_dir_all(parent).map_err(|e| UpdaterError::Io(e.to_string()))?;
        }
        let saved = file_ops.copy(original, &copy).and_then(|_| {
            let (original, copy) = (file_sha256(original)?, file_sha256(&copy)?);
            if original == copy {
                Ok(copy.1)
            } else {
                Err(std::io::Error::other("SHA-256 mismatch after copying"))
            }
        });
        let old = saved.map_err(|e| {
            UpdaterError::Io(format!(
                "Nie można utworzyć kopii zapasowej {}: {e}",
                rel.display()
            ))
        })?;
        if let Some(parent) = copy.parent() {
            sync_directory(parent);
        }
        let (rel, sum) = new_sum(rel)?;
        journal.record_plan(&rel, OperationType::Replace, Some(&old), &sum);
    }
    journal.save_atomic(&root.join(OPERATION_JOURNAL_FILENAME))?;
    sync_directory(root);
    Ok(journal)
}

/// Podmienia pliki z dziennika w jego kolejności; suma każdego pliku jest sprawdzana.
pub(super) fn apply(
    root: &Path,
    journal: &HelperOperationJournal,
    file_ops: &dyn HelperFileOperations,
) -> Result<(), UpdaterError> {
    let staging = root.join(STAGING_DIR_NAME);
    for entry in &journal.entries {
        let rel = &entry.relative_path;
        let sum = entry.new_sha256.as_deref().unwrap_or_default();
        let target = root.join(rel);
        replace_file(
            file_ops,
            &staging.join(rel),
            &target,
            journal.attempt_id,
            sum,
        )
        .map_err(|e| UpdaterError::Io(format!("Błąd podmiany pliku {rel}: {e}")))?;
    }
    Ok(())
}

fn sum_of(path: &Path) -> Option<String> {
    file_sha256(path).ok().map(|(_, sha256)| sha256)
}

/// Przywraca starą wersję i sprawdza sumy. Zwraca liczbę plików, których nie przywrócono.
///
/// Liczy się treść plików, a nie zapis postępu, więc powtórzenie niczego nie psuje. Program
/// wraca jako pierwszy: przerwane cofanie dokończy stara wersja.
pub(super) fn restore_old_version(
    root: &Path,
    journal: &HelperOperationJournal,
    file_ops: &dyn HelperFileOperations,
) -> usize {
    let rollback = root.join(ROLLBACK_DIR_NAME);
    let restored = |rel: &str, op: OperationType, old: Option<&str>, new: Option<&str>| {
        let Ok(rel) = validate_and_normalize_relative_path(Path::new(rel)) else {
            return false;
        };
        let target = root.join(&rel);
        let class = classify_update_path(Path::new(&rel));
        if matches!(
            class,
            UpdateFileClass::UserData | UpdateFileClass::UserConfiguration
        ) {
            return false;
        }
        let copy = temporary(&target, journal.attempt_id);
        let _ = std::fs::remove_file(super::windows_helper::replacement_temp_path(&copy));
        let _ = std::fs::remove_file(copy);
        let now = sum_of(&target);
        if op == OperationType::Create {
            return match now.as_deref() {
                // Plik o innej treści nie pochodzi z tej aktualizacji.
                Some(now) if Some(now) != new => true,
                Some(_) => file_ops.remove_file(&target).is_ok() && !target.exists(),
                None => !target.exists(),
            };
        }
        let Some(old) = old else { return false };
        if now.as_deref() == Some(old) {
            return true;
        }
        let back = replace_file(
            file_ops,
            &rollback.join(&rel),
            &target,
            journal.attempt_id,
            old,
        );
        back.is_ok() && sum_of(&target).as_deref() == Some(old)
    };
    let entries = journal.entries.iter().rev();
    let failed = entries.filter(|entry| {
        let (old, new) = (&entry.backup_sha256, &entry.new_sha256);
        let ok = restored(
            &entry.relative_path,
            entry.op_type,
            old.as_deref(),
            new.as_deref(),
        );
        if !ok {
            log::error!("update: {} was not restored", entry.relative_path);
        }
        !ok
    });
    failed.count()
}

/// Czy wszystkie pliki planu mają już treść nowej wersji.
fn is_complete(root: &Path, journal: &HelperOperationJournal) -> bool {
    !journal.entries.is_empty()
        && journal.entries.iter().all(|entry| {
            entry.new_sha256.is_some()
                && sum_of(&root.join(&entry.relative_path)) == entry.new_sha256
        })
}

/// Dziennik aktualizacji, którą prowadziła wersja bez dziennika: to, co leży w `.rollback`,
/// było podmieniane, a nowe pliki programu są w `.staging`.
fn journal_from_directories(
    root: &Path,
    attempt: UpdateAttemptId,
) -> Result<HelperOperationJournal, UpdaterError> {
    let files = |name: &str| -> Result<BTreeMap<String, String>, UpdaterError> {
        let dir = root.join(name);
        let mut sums = BTreeMap::new();
        if !dir.is_dir() {
            return Ok(sums);
        }
        for entry in walkdir::WalkDir::new(&dir).min_depth(1) {
            let entry = entry.map_err(|e| UpdaterError::Io(e.to_string()))?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(&dir).unwrap_or(entry.path());
            let rel = validate_and_normalize_relative_path(rel)?;
            let sum = file_sha256(entry.path()).map_err(|e| UpdaterError::Io(e.to_string()))?;
            sums.insert(rel, sum.1);
        }
        Ok(sums)
    };
    let (old, new) = (files(ROLLBACK_DIR_NAME)?, files(STAGING_DIR_NAME)?);
    if old.is_empty() {
        return Err(UpdaterError::RollbackFailed(
            "Brak kopii zapasowej przerwanej aktualizacji".into(),
        ));
    }
    let mut journal = HelperOperationJournal::new(attempt, String::new());
    for (rel, sum) in &new {
        // Zachowane pliki wydania mogły istnieć wcześniej; usuwane są tylko pliki programu.
        let program = classify_update_path(Path::new(rel)) == UpdateFileClass::ProgramFile;
        if program && !old.contains_key(rel) {
            journal.record_plan(rel, OperationType::Create, None, sum);
        }
    }
    for (rel, sum) in &old {
        let new = new.get(rel).map_or("", String::as_str);
        journal.record_plan(rel, OperationType::Replace, Some(sum), new);
    }
    Ok(journal)
}

pub(super) fn is_running(owner: &UpdateLockRecord) -> bool {
    owner.pid != std::process::id()
        && match process_state(owner.pid) {
            Ok(ProcessState::Running { image_name }) => image_name.is_none_or(|image| {
                let image = image.trim_end_matches(" (deleted)");
                image_matches(image, &owner.sanitized_executable_identity)
            }),
            Ok(ProcessState::Exited) => false,
            Err(_) => true,
        }
}

/// Przejmuje blokadę po procesie, który zginął. `None`: aktualizacja właśnie trwa.
fn take_over_lock(
    root: &Path,
    attempt: UpdateAttemptId,
) -> Result<Option<UpdateLockGuard>, UpdaterError> {
    if let Ok(bytes) = std::fs::read(root.join(UPDATE_LOCK_FILENAME)) {
        match serde_json::from_slice::<UpdateLockRecord>(&bytes) {
            Ok(owner) if is_running(&owner) => return Ok(None),
            Ok(owner) => {
                release_lock_for_attempt(root, owner.attempt_id)?;
            }
            // Nieczytelna blokada: inny proces może ją właśnie zapisywać.
            Err(_) => return Ok(None),
        }
    }
    match UpdateLockGuard::acquire(root, attempt) {
        Ok(guard) => Ok(Some(guard)),
        Err(UpdaterError::LockContended(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

fn clean_up(root: &Path, attempt: UpdateAttemptId) {
    for dir in [STAGING_DIR_NAME, ROLLBACK_DIR_NAME] {
        let _ = std::fs::remove_dir_all(root.join(dir));
    }
    let archive = format!(".SPLogbook_update_{attempt}.tar.gz");
    for file in [HEALTH_PROOF_FILENAME, OPERATION_JOURNAL_FILENAME, &archive] {
        let _ = std::fs::remove_file(root.join(file));
    }
}

/// Rekord przerwanej aktualizacji Linux Portable z katalogu programu.
fn interrupted(root: &Path) -> Result<Option<UpdateTransaction>, UpdaterError> {
    let path = root.join(TRANSACTION_FILE_NAME);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Err(UpdaterError::SafetyGate(
            "Plik transakcji aktualizacji nie jest zwykłym plikiem".into(),
        ));
    }
    // Ścieżki z rekordu nie są używane: katalog programu przenośnego można było przenieść.
    let bytes = std::fs::read(&path).map_err(|e| UpdaterError::Io(e.to_string()))?;
    let tx: UpdateTransaction = serde_json::from_slice(&bytes)
        .map_err(|e| UpdaterError::InvalidTransaction(e.to_string()))?;
    if tx.record_version != CURRENT_RECORD_VERSION {
        return Err(UpdaterError::UnsupportedTransactionVersion(
            tx.record_version,
        ));
    }
    let finished = matches!(
        tx.current_state,
        UpdateStateId::Idle | UpdateStateId::Cleanup | UpdateStateId::FailedPreApply
    );
    let ours = tx.installation_type == InstallationType::LinuxPortableTarGz;
    Ok((ours && !finished).then_some(tx))
}

/// Kończy przerwaną aktualizację Linux Portable: stara wersja wraca albo nowa jest kompletna.
///
/// Wywoływane przy starcie, przed otwarciem okna. `None`: nie ma czego naprawiać albo
/// aktualizacja trwa w innym procesie.
pub fn recover_interrupted_update(
    root: &Path,
    running: RunningBuild<'_>,
) -> Result<Option<UpdateStartupOutcome>, UpdaterError> {
    let Some(tx) = interrupted(root)? else {
        return Ok(None);
    };
    let Some(mut lock) = take_over_lock(root, tx.attempt_id)? else {
        return Ok(None);
    };
    // Inna instancja mogła skończyć naprawę, zanim ta dostała blokadę.
    let outcome = interrupted(root)?.and_then(|mut tx| {
        if running.is_foreign_to(&tx) {
            log::info!("update: another version was installed by hand");
            abandon(root, &mut tx);
            return None;
        }
        Some(finish(root, tx, running))
    });
    lock.release()?;
    Ok(outcome)
}

/// Zamyka rekord bez zmiany plików programu.
fn abandon(root: &Path, tx: &mut UpdateTransaction) {
    use UpdateStateId as S;
    let states = [
        S::FailedPreApply,
        S::FailedPostApply,
        S::Rollback,
        S::RollbackVerified,
        S::Cleanup,
    ];
    for state in states {
        let _ = tx.transition_to(state);
    }
    if let Err(e) = tx.save_to_dir(root) {
        log::warn!("update record: {e}");
    }
    clean_up(root, tx.attempt_id);
}

/// Zostawia wynik dla przywróconej wersji: to ona pokaże go operatorowi.
fn leave_result(root: &Path, outcome: &UpdateStartupOutcome) {
    let result = WindowsHelperResult::new(
        outcome.attempt_id,
        outcome.plan_digest.clone(),
        UpdateStateId::RollbackVerified,
        outcome.helper_engine.clone(),
        outcome.result_category,
        WindowsHelperExitCode::ApplyFailedRollbackSucceeded,
        None,
        None,
        0,
        0,
        false,
        false,
        outcome.sanitized_diagnostic_summary.clone(),
    );
    let saved = serde_json::to_vec(&result)
        .map_err(std::io::Error::other)
        .and_then(|json| std::fs::write(root.join(".update_helper_result.json"), json));
    if let Err(e) = saved {
        log::warn!("update result: {e}");
    }
}

fn finish(
    root: &Path,
    mut tx: UpdateTransaction,
    running: RunningBuild<'_>,
) -> UpdateStartupOutcome {
    use UpdateStateId as S;
    let stage = tx.current_state;
    let attempt = tx.attempt_id;
    let mut outcome = UpdateStartupOutcome {
        attempt_id: attempt,
        plan_digest: tx.plan_digest.clone().unwrap_or_default(),
        result_category: HelperResultCategory::Success,
        exit_code: WindowsHelperExitCode::Success.as_i32(),
        helper_engine: tx.installation_type.as_str().to_string(),
        backup_retained_bytes: 0,
        sanitized_diagnostic_summary: format!("Aktualizację przerwano w kroku {stage}"),
        was_success: false,
        restart_needed: false,
    };
    let close = |tx: &mut UpdateTransaction, states: &[S]| {
        for state in states {
            let _ = tx.transition_to(*state);
        }
        if let Err(e) = tx.save_to_dir(root) {
            log::warn!("update record: {e}");
        }
    };
    let changing = matches!(
        stage,
        S::Applying
            | S::LaunchingCandidate
            | S::AwaitingHealth
            | S::Committed
            | S::FailedPostApply
            | S::Rollback
            | S::RollbackVerified
    );
    if !changing {
        tx.failure_stage = Some(stage);
        close(&mut tx, &[S::FailedPreApply, S::Cleanup]);
        clean_up(root, attempt);
        outcome.result_category = HelperResultCategory::AbortedPreApply;
        outcome.exit_code = WindowsHelperExitCode::ManualInterventionRequired.as_i32();
        return outcome;
    }

    let saved = HelperOperationJournal::load_from_path(&root.join(OPERATION_JOURNAL_FILENAME));
    let journal = match saved {
        Ok(journal) if journal.attempt_id == attempt => Ok(journal),
        _ => journal_from_directories(root, attempt),
    };
    let started_new = !matches!(
        stage,
        S::FailedPostApply | S::Rollback | S::RollbackVerified
    ) && running.is_target_of(&tx)
        && journal
            .as_ref()
            .is_ok_and(|journal| is_complete(root, journal));
    if stage == S::Committed || started_new {
        // Kompletna nowa wersja właśnie działa: to ten sam dowód, co kontrola po podmianie.
        close(
            &mut tx,
            &[
                S::LaunchingCandidate,
                S::AwaitingHealth,
                S::Committed,
                S::Cleanup,
            ],
        );
        clean_up(root, attempt);
        outcome.was_success = true;
        return outcome;
    }

    let failures = match &journal {
        Ok(journal) => restore_old_version(root, journal, &SystemFileOperations),
        Err(e) => {
            log::error!("update: {e}");
            1
        }
    };
    tx.failure_stage = Some(stage);
    if failures == 0 {
        close(
            &mut tx,
            &[
                S::FailedPostApply,
                S::Rollback,
                S::RollbackVerified,
                S::Cleanup,
            ],
        );
        clean_up(root, attempt);
        outcome.result_category = HelperResultCategory::FailedRollbackSucceeded;
        outcome.exit_code = WindowsHelperExitCode::ApplyFailedRollbackSucceeded.as_i32();
        outcome.restart_needed = running.is_target_of(&tx);
        if outcome.restart_needed {
            leave_result(root, &outcome);
        }
    } else {
        // Kopia zostaje; następny start próbuje jeszcze raz.
        close(&mut tx, &[S::FailedPostApply]);
        outcome.result_category = HelperResultCategory::ManualInterventionRequired;
        outcome.exit_code = WindowsHelperExitCode::ManualInterventionRequired.as_i32();
    }
    outcome
}
