// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! `v1.6.0` 7B: wynik i resztki aktualizacji przy starcie, instalator sprawdzany tuż przed
//! uruchomieniem, najstarsza dozwolona wersja aktualizatora i plik klucza z `keygen`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use splogbook::cloud::updater::helper_protocol::{
    HelperResultCategory, RollbackResultKind, WindowsHelperExitCode, WindowsHelperResult,
};
use splogbook::cloud::updater::{
    HelperOperationJournal, OPERATION_JOURNAL_FILENAME, OperationType, TrustedKey, UpdateAttemptId,
    UpdateStateId, UpdaterError, VerifiedReleaseManifest, consume_update_result_on_startup,
    sha256_hex,
};

fn journal_path(root: &Path) -> PathBuf {
    root.join(OPERATION_JOURNAL_FILENAME)
}

/// Dziennik pomocnika z jednym podmienianym plikiem.
fn save_journal(root: &Path, attempt: UpdateAttemptId, touched: bool, rolled_back: bool) {
    let mut journal = HelperOperationJournal::new(attempt, "digest".into());
    journal.record_backup("SPLogbook.exe", &"a".repeat(64));
    if touched {
        journal.record_intent("SPLogbook.exe", OperationType::Replace);
    }
    journal.entries[0].rollback_performed = rolled_back;
    journal.save_atomic(&journal_path(root)).unwrap();
}

/// `G-08-MED-02`: wynik nieudanej aktualizacji jest zgłaszany raz; dziennik tej samej próby
/// nie udaje przy następnym starcie przerwanej aktualizacji.
#[test]
fn v160_7b_a_failed_update_is_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let attempt = UpdateAttemptId::generate();
    save_journal(root, attempt, true, false);
    let result = WindowsHelperResult::new(
        attempt,
        "digest".into(),
        UpdateStateId::RollbackVerified,
        "NativeRust",
        HelperResultCategory::FailedRollbackSucceeded,
        WindowsHelperExitCode::ApplyFailedRollbackSucceeded,
        Some(RollbackResultKind::Success),
        None,
        0,
        1,
        true,
        false,
        "the disk went away",
    );
    fs::write(
        root.join(".update_helper_result.json"),
        serde_json::to_vec(&result).unwrap(),
    )
    .unwrap();
    let first = consume_update_result_on_startup(root).unwrap().unwrap();
    assert_eq!(
        first.result_category,
        HelperResultCategory::FailedRollbackSucceeded
    );
    let second = consume_update_result_on_startup(root).unwrap();
    assert!(second.is_none(), "{second:?}");
}

/// Dziennik po przerwanym pomocniku: plik z samym zamiarem liczy się jako ruszony, wszystko
/// cofnięte to powrót starej wersji, a nic nieruszone to przerwanie przed podmianą.
#[test]
fn v160_7b_an_interrupted_helper_journal_is_described_truthfully() {
    let attempt = UpdateAttemptId::generate();

    let dir = tempfile::tempdir().unwrap();
    save_journal(dir.path(), attempt, true, false);
    let outcome = consume_update_result_on_startup(dir.path()).unwrap();
    assert_eq!(
        outcome.expect("touched").result_category,
        HelperResultCategory::ManualInterventionRequired
    );
    assert!(journal_path(dir.path()).exists(), "the evidence is kept");

    let dir = tempfile::tempdir().unwrap();
    save_journal(dir.path(), attempt, true, true);
    let outcome = consume_update_result_on_startup(dir.path()).unwrap();
    assert_eq!(
        outcome.expect("rolled back").result_category,
        HelperResultCategory::FailedRollbackSucceeded
    );
    assert!(
        consume_update_result_on_startup(dir.path())
            .unwrap()
            .is_none()
    );

    let dir = tempfile::tempdir().unwrap();
    save_journal(dir.path(), attempt, false, false);
    // Świeży dziennik może należeć do pomocnika, który właśnie pracuje.
    assert!(
        consume_update_result_on_startup(dir.path())
            .unwrap()
            .is_none()
    );
    assert!(journal_path(dir.path()).exists());
    let old = fs::File::options()
        .write(true)
        .open(journal_path(dir.path()))
        .unwrap();
    old.set_modified(SystemTime::now() - Duration::from_secs(600))
        .unwrap();
    let outcome = consume_update_result_on_startup(dir.path()).unwrap();
    assert_eq!(
        outcome.expect("abandoned").result_category,
        HelperResultCategory::AbortedPreApply
    );
    assert!(
        consume_update_result_on_startup(dir.path())
            .unwrap()
            .is_none()
    );
}

/// `D-08-HIGH-02`: pomocnik sprawdza instalator po czekaniu na program i podmieniony odrzuca.
#[cfg(unix)]
#[test]
fn v160_7b_helper_refuses_a_swapped_installer() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let installer = dir.path().join("setup.sh");
    let started = dir.path().join("started");
    let script = format!("#!/bin/sh\ntouch '{}'\n", started.display());
    fs::write(&installer, &script).unwrap();
    fs::set_permissions(&installer, fs::Permissions::from_mode(0o755)).unwrap();
    let mut gone = Command::new("true").spawn().unwrap();
    gone.wait().unwrap();

    let run = |sha256: &str| {
        let status = Command::new(env!("CARGO_BIN_EXE_splogbook-updater"))
            .args(["--wait-for-pid", &gone.id().to_string(), "--run"])
            .arg(&installer)
            .arg("--verify-file")
            .arg(&installer)
            .args(["--verify-size", &script.len().to_string()])
            .args(["--verify-sha256", sha256])
            .output()
            .unwrap()
            .status;
        status.code()
    };
    let refused = WindowsHelperExitCode::PlanDigestMismatch.as_i32();
    assert_eq!(run(&"0".repeat(64)), Some(refused));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!started.exists(), "the swapped installer never ran");

    assert_eq!(run(&sha256_hex(script.as_bytes())), Some(0));
    for _ in 0..100 {
        if started.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the verified installer did not run");
}

/// `G-08-MED-06`: wydanie, które wymaga nowszego aktualizatora, nie jest instalowane.
#[test]
fn v160_7b_release_for_a_newer_updater_is_refused() {
    use base64::Engine as _;
    use ed25519_dalek::{Signer as _, SigningKey};
    let key = SigningKey::from_bytes(&[7; 32]);
    let trusted = [TrustedKey {
        key_id: "test",
        public_key: key.verifying_key().to_bytes(),
        active: true,
        min_version: None,
        max_version: None,
    }];
    let verify = |needed: &str, current: &str| {
        let manifest = serde_json::json!({
            "manifest_version": 1,
            "key_id": "test",
            "product": "SPLogbook",
            "version": "2.0.0",
            "channel": "stable",
            "minimum_updater_version": needed,
            "commit": "a".repeat(40),
            "assets": [{
                "platform": "linux", "arch": "x86_64", "package_type": "tar.gz",
                "filename": "x.tar.gz", "size": 1, "sha256": "b".repeat(64),
            }],
        })
        .to_string();
        let signature = base64::engine::general_purpose::STANDARD
            .encode(key.sign(manifest.as_bytes()).to_bytes());
        let bytes = manifest.as_bytes();
        VerifiedReleaseManifest::verify_with_keys(bytes, &signature, &trusted, &[], &[], current)
    };
    assert!(verify("1.1.0", "1.6.0").is_ok());
    assert!(verify("1.6.0", "1.6.0").is_ok());
    assert_eq!(
        verify("1.7.0", "1.6.0"),
        Err(UpdaterError::UpdaterTooOld("1.7.0".into()))
    );
    assert!(matches!(
        verify("newest", "1.6.0"),
        Err(UpdaterError::InvalidVersion(_))
    ));
}

/// `D-08-MED-08`: klucz prywatny czyta tylko właściciel, a istniejący nie jest nadpisywany.
#[test]
fn v160_7b_keygen_writes_a_private_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("release.key");
    let keygen = || {
        Command::new(env!("CARGO_BIN_EXE_splogbook-signer"))
            .arg("keygen")
            .arg(&path)
            .output()
            .unwrap()
            .status
    };
    assert!(keygen().success());
    let key = fs::read(&path).unwrap();
    assert_eq!(key.len(), 32);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(!keygen().success(), "an existing key is kept");
    assert_eq!(fs::read(&path).unwrap(), key);
}

/// `D-14-LOW-11`: argument spoza Unicode (np. nazwa pliku) nie kończy programu awarią.
#[cfg(unix)]
#[test]
fn v160_7c_an_argument_outside_unicode_is_ignored() {
    use std::os::unix::ffi::OsStrExt;
    let strange = std::ffi::OsStr::from_bytes(b"log-\xff.adi");
    let profile = tempfile::tempdir().unwrap();
    for program in [
        env!("CARGO_BIN_EXE_SPLogbook"),
        env!("CARGO_BIN_EXE_splogbook-updater"),
    ] {
        let run = Command::new(program)
            .args([strange, "--version".as_ref()])
            .env("HOME", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_DATA_HOME", profile.path())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stderr).into_owned();
        assert!(!said.contains("panicked"), "{program}: {said}");
    }
}

fn transaction(
    root: &Path,
    attempt: UpdateAttemptId,
    kind: splogbook::cloud::updater::InstallationType,
) -> splogbook::cloud::updater::UpdateTransaction {
    splogbook::cloud::updater::UpdateTransaction::new(
        attempt,
        "1.6.0".into(),
        "v1.6.0".into(),
        "windows".into(),
        "x86_64".into(),
        "windows-portable-zip".into(),
        kind,
        "a".repeat(40),
        "SPLogbook-Windows-x64.zip".into(),
        1,
        "a".repeat(64),
        root.join(".staging"),
        root,
    )
    .unwrap()
}

/// Blokada próby: PID i nazwa programu, który ją prowadzi.
fn save_lock(root: &Path, attempt: UpdateAttemptId, pid: u32, image: &str) {
    let record = serde_json::json!({
        "record_version": 1,
        "attempt_id": attempt,
        "pid": pid,
        "process_start_identity": null,
        "installation_identity": "test",
        "creation_time": "2026-12-31T10:00:00Z",
        "sanitized_executable_identity": image,
    });
    fs::write(root.join(".update.lock"), record.to_string()).unwrap();
}

/// `RG-4-MED-04`: start programu w trakcie podmiany plików niczego nie rusza i niczego nie
/// zgłasza. Gdy pomocnik zginął, mówi o tym od razu.
#[cfg(target_os = "linux")]
#[test]
fn v160_7c_a_start_during_the_update_touches_nothing() {
    let attempt = UpdateAttemptId::generate();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut helper = Command::new("sleep").arg("60").spawn().unwrap();
    save_journal(root, attempt, true, false);
    save_lock(root, attempt, helper.id(), "sleep");
    let during = consume_update_result_on_startup(root);
    let (lock, journal) = (
        root.join(".update.lock").exists(),
        journal_path(root).exists(),
    );
    helper.kill().unwrap();
    helper.wait().unwrap();
    assert!(during.unwrap().is_none());
    assert!(lock && journal);

    let after = consume_update_result_on_startup(root)
        .unwrap()
        .expect("the helper is dead");
    assert_eq!(
        after.result_category,
        HelperResultCategory::ManualInterventionRequired
    );
    assert!(!root.join(".update.lock").exists());

    // Starszy pomocnik nie wpisuje się do blokady: liczy się czas ostatniego zapisu dziennika.
    save_lock(root, attempt, helper.id(), "SPLogbook.exe");
    assert!(consume_update_result_on_startup(root).unwrap().is_none());
    assert!(root.join(".update.lock").exists());
    let old = SystemTime::now() - Duration::from_secs(600);
    fs::File::options()
        .write(true)
        .open(journal_path(root))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert!(consume_update_result_on_startup(root).unwrap().is_some());
}

/// `D-08-LOW-06`: wynik innej próby albo innego planu nie kończy obecnej aktualizacji.
#[test]
fn v160_7c_a_result_of_another_attempt_or_plan_is_rejected() {
    use splogbook::cloud::updater::{InstallationType, UpdateTransaction};
    for same_attempt in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let attempt = UpdateAttemptId::generate();
        let mut tx = transaction(root, attempt, InstallationType::WindowsPortableZip);
        tx.plan_digest = Some("digest".into());
        tx.save_to_dir(root).unwrap();
        fs::write(root.join(".update_helper_request.json"), "{}").unwrap();
        let (of, digest) = if same_attempt {
            (attempt, "another plan")
        } else {
            (UpdateAttemptId::generate(), "digest")
        };
        let result = WindowsHelperResult::new(
            of,
            digest.into(),
            UpdateStateId::Committed,
            "NativeRust",
            HelperResultCategory::Success,
            WindowsHelperExitCode::Success,
            Some(RollbackResultKind::None),
            None,
            1,
            1,
            true,
            false,
            "",
        );
        let file = root.join(".update_helper_result.json");
        fs::write(&file, serde_json::to_vec(&result).unwrap()).unwrap();
        let first = consume_update_result_on_startup(root);
        if same_attempt {
            assert!(first.is_err(), "{first:?}");
        } else {
            assert!(first.unwrap().is_none());
        }
        assert!(root.join(".update_helper_request.json").exists());
        let saved: UpdateTransaction = serde_json::from_slice(
            &fs::read(root.join(splogbook::cloud::updater::TRANSACTION_FILE_NAME)).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.current_state, tx.current_state);
        assert!(!file.exists(), "told once");
        assert!(consume_update_result_on_startup(root).unwrap().is_none());
    }
}
