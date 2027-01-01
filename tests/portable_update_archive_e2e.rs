// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Pełny przebieg samoaktualizacji instalacji przenośnych na archiwach o układzie z CI
//! (STAGE-V140-S17D: B-01, B-02).
//!
//! * Linux Portable tar.gz — układ `scripts/build_linux_portable_tar_gz.sh`
//!   (`lib/libhamlib.so.4`, `rigctld`, `rotctld`, `README.txt`, `THIRD_PARTY_LICENSES/`).
//! * Windows Portable ZIP — układ joba `build-windows` (`.splogbook-portable`,
//!   `splogbook-updater.exe`, `icon.ico`, Hamlib w `hamlib/bin/`).
//!
//! Testy przechodzą przez produkcyjny kod: inspekcję archiwum, ekstrakcję, `UpdatePlan`,
//! przejścia automatu stanów, podmianę z rollbackiem oraz `WindowsHelperEngine`.
//! Kandydat i ponowne uruchomienie są atrapami, więc żaden test nie uruchamia GUI.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use splogbook::cloud::updater::helper_protocol::WindowsHelperExitCode;
use splogbook::cloud::updater::windows_helper::{
    CandidateLauncher, HelperCandidateChild, HelperFileOperations, ProcessMonitor,
    WindowsHelperEngine,
};
use splogbook::cloud::updater::{
    ArchiveLimits, HealthProof, HelperResultCategory, InstallationType, LinuxPortableUpdate,
    TRANSACTION_FILE_NAME, UPDATE_LOCK_FILENAME, UpdateAttemptId, UpdateFileClass, UpdateHandoff,
    UpdateLockGuard, UpdatePlan, UpdateStateId, UpdateTransaction, UpdaterError,
    WINDOWS_HELPER_REQUEST_FILENAME, WindowsHelperRequest, WindowsPortableUpdate,
    apply_linux_portable_update, classify_update_path, consume_update_result_on_startup,
    prepare_windows_portable_update, sha256_hex,
};

const VERSION: &str = "1.4.1";
const COMMIT: &str = "1111111111111111111111111111111111111111";
const SHA: &str = "2222222222222222222222222222222222222222222222222222222222222222";

// ---------------------------------------------------------------------------
// Atrapy kandydata, ponownego uruchomienia i operacji plikowych
// ---------------------------------------------------------------------------

struct ExitedChild;

impl HelperCandidateChild for ExitedChild {
    fn is_alive(&mut self) -> Result<bool, WindowsHelperExitCode> {
        Ok(false)
    }
    fn terminate(&mut self) -> Result<(), WindowsHelperExitCode> {
        Ok(())
    }
}

/// Kandydat zapisuje dowód zdrowia z podanym commitem; ponowne uruchomienia są zapisywane.
struct FakeLauncher {
    proof_commit: Option<&'static str>,
    relaunches: Mutex<Vec<(PathBuf, Option<u32>)>>,
}

impl FakeLauncher {
    fn healthy() -> Self {
        Self {
            proof_commit: Some(COMMIT),
            relaunches: Mutex::new(Vec::new()),
        }
    }

    fn reporting_commit(commit: &'static str) -> Self {
        Self {
            proof_commit: Some(commit),
            relaunches: Mutex::new(Vec::new()),
        }
    }

    fn relaunches(&self) -> Vec<(PathBuf, Option<u32>)> {
        self.relaunches.lock().unwrap().clone()
    }
}

impl CandidateLauncher for FakeLauncher {
    fn launch_candidate(
        &self,
        candidate_exe: &Path,
        attempt_id: &UpdateAttemptId,
        health_proof_path: &Path,
        expected_version: &str,
        _expected_commit: &str,
    ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode> {
        assert!(
            candidate_exe.is_file(),
            "candidate {} must be the updated program in the installation root",
            candidate_exe.display()
        );
        assert!(
            !candidate_exe.to_string_lossy().contains(".staging"),
            "the health check must run the installed binary, not the staging copy"
        );
        if let Some(commit) = self.proof_commit {
            let proof = HealthProof::new(
                *attempt_id,
                expected_version,
                commit,
                "test-x86_64",
                InstallationType::LinuxPortableTarGz,
            );
            fs::write(health_proof_path, serde_json::to_vec(&proof).unwrap()).unwrap();
        }
        Ok(Box::new(ExitedChild))
    }

    fn relaunch_application(
        &self,
        executable: &Path,
        wait_for_pid: Option<u32>,
    ) -> Result<(), WindowsHelperExitCode> {
        self.relaunches
            .lock()
            .unwrap()
            .push((executable.to_path_buf(), wait_for_pid));
        Ok(())
    }
}

/// Operacje plikowe z błędem kopiowania ze stagingu do pliku o nazwie zawierającej `needle`.
struct FailingCopy {
    needle: &'static str,
}

impl HelperFileOperations for FailingCopy {
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
        let to_name = to.file_name().unwrap().to_string_lossy().into_owned();
        if from.to_string_lossy().contains(".staging") && to_name.contains(self.needle) {
            return Err(std::io::Error::other("injected failure while replacing"));
        }
        fs::copy(from, to)
    }
    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        fs::remove_file(path)
    }
}

struct NoParent;

impl ProcessMonitor for NoParent {
    fn is_process_running(
        &self,
        _pid: u32,
        _expected_image: &str,
    ) -> Result<bool, WindowsHelperExitCode> {
        Ok(false)
    }
}

// ---------------------------------------------------------------------------
// Wspólne pomocniki
// ---------------------------------------------------------------------------

fn write_tree(root: &Path, files: &[(&str, &[u8])]) {
    for (rel, data) in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
}

fn transaction_in_verifying_download(
    root: &Path,
    attempt: UpdateAttemptId,
    installation_type: InstallationType,
    package_type: &str,
    asset: &str,
) -> UpdateTransaction {
    let mut tx = UpdateTransaction::new(
        attempt,
        VERSION.into(),
        format!("v{VERSION}"),
        "test".into(),
        "x86_64".into(),
        package_type.into(),
        installation_type,
        COMMIT.into(),
        asset.into(),
        1,
        SHA.into(),
        root.join(".staging"),
        root,
    )
    .unwrap();
    tx.commit_identity = Some(COMMIT.into());
    for state in [
        UpdateStateId::CheckingRelease,
        UpdateStateId::FetchingManifest,
        UpdateStateId::VerifyingManifest,
        UpdateStateId::SelectingAsset,
        UpdateStateId::Downloading,
        UpdateStateId::VerifyingDownload,
    ] {
        tx.transition_to(state).unwrap();
    }
    tx.save_to_dir(root).unwrap();
    tx
}

fn saved_transaction(root: &Path) -> UpdateTransaction {
    serde_json::from_slice(&fs::read(root.join(TRANSACTION_FILE_NAME)).unwrap()).unwrap()
}

/// Każdy plik paczki ma znaną klasę (fail-closed: `Unknown` blokuje aktualizację).
fn assert_no_unknown_files(staging_like: &Path) {
    for entry in walkdir::WalkDir::new(staging_like).min_depth(1) {
        let entry = entry.unwrap();
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(staging_like).unwrap();
            assert_ne!(
                classify_update_path(rel),
                UpdateFileClass::Unknown,
                "{} has no update class",
                rel.display()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Linux Portable tar.gz
// ---------------------------------------------------------------------------

fn linux_marker(version: &str) -> Vec<u8> {
    format!(
        r#"{{
  "marker_version": "1.0",
  "installation_type": "LinuxPortableTarGz",
  "management_mode": "SelfManaged",
  "package_version": "{version}",
  "installation_root": ".",
  "build_commit": "{COMMIT}",
  "target_os": "linux",
  "target_arch": "x86_64",
  "libc_family": "glibc",
  "archive_format": "tar.gz",
  "resolved_minimum_kernel": "7.0",
  "build_rust_version": "rustc 1.99.0",
  "created_by": "scripts/build_linux_portable_tar_gz.sh"
}}
"#
    )
    .into_bytes()
}

/// Pliki pakietu Linux Portable w układzie `scripts/build_linux_portable_tar_gz.sh`.
fn linux_payload(tag: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "SPLogbook".into(),
            format!("ELF SPLogbook {tag}").into_bytes(),
        ),
        (
            "splogbook-updater".into(),
            format!("ELF updater {tag}").into_bytes(),
        ),
        (
            "lib/libhamlib.so.4".into(),
            format!("ELF libhamlib {tag}").into_bytes(),
        ),
        ("rigctld".into(), format!("ELF rigctld {tag}").into_bytes()),
        ("rotctld".into(), format!("ELF rotctld {tag}").into_bytes()),
        ("README.txt".into(), format!("README {tag}").into_bytes()),
        ("LICENSE".into(), b"GPL-3.0-or-later".to_vec()),
        (
            "THIRD_PARTY_LICENSES/HAMLIB_LICENSE.txt".into(),
            format!("LGPL {tag}").into_bytes(),
        ),
        (
            "assets/splogbook.desktop".into(),
            format!("[Desktop Entry] {tag}").into_bytes(),
        ),
        ("assets/icon.png".into(), format!("PNG {tag}").into_bytes()),
        (".splogbook-linux-portable-marker".into(), linux_marker(tag)),
    ]
}

/// Buduje archiwum z jednym korzeniem `SPLogbook/`, jak skrypt wydania (z pustym `locales/`).
fn build_linux_tar_gz(path: &Path, payload: &[(String, Vec<u8>)]) {
    let file = fs::File::create(path).unwrap();
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for dir in [
        "SPLogbook/",
        "SPLogbook/lib/",
        "SPLogbook/assets/",
        "SPLogbook/locales/",
        "SPLogbook/THIRD_PARTY_LICENSES/",
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_mode(0o755);
        header.set_size(0);
        header.set_cksum();
        builder
            .append_data(&mut header, dir, std::io::empty())
            .unwrap();
    }
    for (rel, data) in payload {
        let executable = matches!(
            rel.as_str(),
            "SPLogbook" | "splogbook-updater" | "rigctld" | "rotctld" | "lib/libhamlib.so.4"
        );
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(if executable { 0o755 } else { 0o644 });
        header.set_size(data.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("SPLogbook/{rel}"), data.as_slice())
            .unwrap();
    }
    builder
        .into_inner()
        .unwrap()
        .finish()
        .unwrap()
        .flush()
        .unwrap();
}

struct LinuxFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    archive: PathBuf,
    attempt: UpdateAttemptId,
    old: Vec<(String, Vec<u8>)>,
    new: Vec<(String, Vec<u8>)>,
}

fn linux_fixture() -> LinuxFixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("SPLogbook");
    let old = linux_payload("1.4.0");
    let new = linux_payload("1.4.1");
    let files: Vec<(&str, &[u8])> = old
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    write_tree(&root, &files);
    fs::create_dir_all(root.join("locales")).unwrap();
    let attempt = UpdateAttemptId::generate();
    let archive = root.join(format!(".SPLogbook_update_{attempt}.tar.gz"));
    build_linux_tar_gz(&archive, &new);
    LinuxFixture {
        _dir: dir,
        root,
        archive,
        attempt,
        old,
        new,
    }
}

fn run_linux(
    fx: &LinuxFixture,
    launcher: &dyn CandidateLauncher,
    file_ops: &dyn HelperFileOperations,
) -> Result<UpdateHandoff, UpdaterError> {
    let bytes = fs::read(&fx.archive).unwrap();
    run_linux_declared(fx, launcher, file_ops, &sha256_hex(&bytes), bytes.len())
}

/// Aktualizacja, w której manifest podaje archiwum o sumie `sha256` i rozmiarze `size`.
fn run_linux_declared(
    fx: &LinuxFixture,
    launcher: &dyn CandidateLauncher,
    file_ops: &dyn HelperFileOperations,
    sha256: &str,
    size: usize,
) -> Result<UpdateHandoff, UpdaterError> {
    let mut tx = transaction_in_verifying_download(
        &fx.root,
        fx.attempt,
        InstallationType::LinuxPortableTarGz,
        "linux-portable-tar-gz",
        "SPLogbook-Linux-x86_64.tar.gz",
    );
    let lock = UpdateLockGuard::acquire(&fx.root, fx.attempt).unwrap();
    let current_exe = fx.root.join("SPLogbook");
    let update = LinuxPortableUpdate {
        base_dir: &fx.root,
        current_exe: &current_exe,
        archive: &fx.archive,
        archive_sha256: sha256,
        archive_size: size as u64,
        attempt_id: fx.attempt,
        health_timeout: std::time::Duration::from_secs(5),
        relaunch_after_update: true,
    };
    apply_linux_portable_update(&update, &mut tx, lock, launcher, file_ops)
}

fn assert_linux_files(
    root: &Path,
    expected: &[(String, Vec<u8>)],
    preserved: &[(String, Vec<u8>)],
) {
    for (rel, data) in expected {
        let preserved_data = preserved.iter().find(|(p, _)| p == rel).map(|(_, d)| d);
        let want = preserved_data.unwrap_or(data);
        assert_eq!(&fs::read(root.join(rel)).unwrap(), want, "{rel}");
    }
}

/// Metadane wydania istniejące w instalacji są zachowywane (zasada fail-closed planu).
fn linux_preserved(old: &[(String, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
    old.iter()
        .filter(|(p, _)| classify_update_path(Path::new(p)) == UpdateFileClass::ReleaseMetadata)
        .cloned()
        .collect()
}

#[test]
fn linux_tar_gz_with_release_layout_updates_and_cleans_up() {
    let fx = linux_fixture();
    let launcher = FakeLauncher::healthy();
    let handoff = run_linux(
        &fx,
        &launcher,
        &splogbook::cloud::updater::SystemFileOperations,
    )
    .expect("the official tar.gz layout must update");
    assert_eq!(handoff, UpdateHandoff::RestartAfterExit);

    assert_linux_files(&fx.root, &fx.new, &linux_preserved(&fx.old));
    let tx = saved_transaction(&fx.root);
    assert_eq!(tx.current_state, UpdateStateId::Cleanup);
    assert!(
        !fx.root.join(UPDATE_LOCK_FILENAME).exists(),
        "lock released"
    );
    assert!(!fx.archive.exists(), "downloaded tar.gz removed");
    assert!(!fx.root.join(".staging").exists());
    assert!(!fx.root.join(".rollback").exists());
    assert!(!fx.root.join(".health_ok").exists());
    assert_eq!(
        launcher.relaunches(),
        vec![(fx.root.join("SPLogbook"), Some(std::process::id()))],
        "the new version is started once and waits for this process"
    );
    // Kolejna aktualizacja nie wpada w LockContended.
    UpdateLockGuard::acquire(&fx.root, UpdateAttemptId::generate()).expect("lock free");
}

#[test]
fn linux_tar_gz_failure_in_the_middle_of_replacing_rolls_back() {
    let fx = linux_fixture();
    let launcher = FakeLauncher::healthy();
    let err = run_linux(
        &fx,
        &launcher,
        &FailingCopy {
            needle: "libhamlib",
        },
    )
    .expect_err("injected failure");
    assert!(matches!(err, UpdaterError::Io(_)), "{err:?}");

    // Znacznik został podmieniony przed `lib/`, więc rollback musiał go cofnąć.
    assert_linux_files(&fx.root, &fx.old, &[]);
    let tx = saved_transaction(&fx.root);
    assert_eq!(tx.current_state, UpdateStateId::Cleanup);
    assert_eq!(tx.failure_stage, Some(UpdateStateId::Applying));
    assert!(
        !fx.root.join(UPDATE_LOCK_FILENAME).exists(),
        "lock released"
    );
    assert!(!fx.archive.exists());
    assert!(
        launcher.relaunches().is_empty(),
        "no restart after a rollback"
    );
}

#[test]
fn linux_tar_gz_rejected_health_proof_rolls_back() {
    let fx = linux_fixture();
    let launcher = FakeLauncher::reporting_commit("0000000");
    let err = run_linux(
        &fx,
        &launcher,
        &splogbook::cloud::updater::SystemFileOperations,
    )
    .expect_err("health proof of another commit");
    assert!(matches!(err, UpdaterError::HealthCheckFailed), "{err:?}");
    assert_linux_files(&fx.root, &fx.old, &[]);
    let tx = saved_transaction(&fx.root);
    assert_eq!(tx.current_state, UpdateStateId::Cleanup);
    assert_eq!(tx.failure_stage, Some(UpdateStateId::AwaitingHealth));
    assert!(!fx.root.join(UPDATE_LOCK_FILENAME).exists());
    assert!(launcher.relaunches().is_empty());
}

#[test]
fn linux_tar_gz_release_layout_has_no_unknown_files() {
    let dir = tempfile::tempdir().unwrap();
    let payload = linux_payload("1.4.1");
    let files: Vec<(&str, &[u8])> = payload
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    write_tree(dir.path(), &files);
    assert_no_unknown_files(dir.path());
    let plan = UpdatePlan::generate(dir.path(), &dir.path().join("empty-install")).unwrap();
    assert!(plan.rejected_files.is_empty(), "{:?}", plan.rejected_files);
    plan.validate_safety("SPLogbook").unwrap();
}

// ---------------------------------------------------------------------------
// Aktualizacja Linux Portable przerwana śmiercią procesu (`v1.6.0` 7B, `D-08-HIGH-01`)
// ---------------------------------------------------------------------------

use splogbook::cloud::updater::OPERATION_JOURNAL_FILENAME;
use splogbook::cloud::updater::linux_recovery::{RunningBuild, recover_interrupted_update};

const OLD_VERSION: &str = "1.4.0";
const OLD_COMMIT: &str = "3333333333333333333333333333333333333333";
/// Plik, którego stara wersja nie ma.
const ADDED: &str = "lib/libadded.so.1";
/// Kod wyjścia procesu potomnego, który „zginął” w wyznaczonym kroku.
const KILLED: i32 = 77;

/// Instalacja, w której nowa wersja ma dodatkowy plik.
fn crash_fixture(dir: &Path, attempt: UpdateAttemptId) -> (Vec<(String, Vec<u8>)>, PathBuf) {
    let root = dir.join("SPLogbook");
    let old = linux_payload(OLD_VERSION);
    let files: Vec<(&str, &[u8])> = old
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    write_tree(&root, &files);
    let mut new = linux_payload(VERSION);
    new.push((ADDED.into(), b"ELF added 1.4.1".to_vec()));
    build_linux_tar_gz(
        &root.join(format!(".SPLogbook_update_{attempt}.tar.gz")),
        &new,
    );
    (new, root)
}

/// Kończy proces bez sprzątania przy operacji numer `at` (kopiowanie, usuwanie, start
/// kandydata, pytanie o kandydata, ponowne uruchomienie).
struct Killer {
    step: std::sync::atomic::AtomicUsize,
    at: usize,
    /// Kandydat nie daje dowodu zdrowia, więc aktualizacja jest cofana.
    sick: bool,
}

impl Killer {
    fn step(&self) {
        let step = self.step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if step == self.at {
            std::process::exit(KILLED);
        }
    }
}

impl HelperFileOperations for &'static Killer {
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
        self.step();
        // Śmierć w połowie pisania: cel ma dopiero początek pliku.
        let data = fs::read(from)?;
        fs::write(to, &data[..data.len() / 2])?;
        self.step();
        fs::copy(from, to)
    }
    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        self.step();
        fs::remove_file(path)
    }
}

struct KillerChild(&'static Killer);

impl HelperCandidateChild for KillerChild {
    fn is_alive(&mut self) -> Result<bool, WindowsHelperExitCode> {
        self.0.step();
        Ok(false)
    }
    fn terminate(&mut self) -> Result<(), WindowsHelperExitCode> {
        Ok(())
    }
}

impl CandidateLauncher for &'static Killer {
    fn launch_candidate(
        &self,
        _candidate_exe: &Path,
        attempt_id: &UpdateAttemptId,
        health_proof_path: &Path,
        expected_version: &str,
        _expected_commit: &str,
    ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode> {
        self.step();
        if !self.sick {
            let proof = HealthProof::new(
                *attempt_id,
                expected_version,
                COMMIT,
                "test-x86_64",
                InstallationType::LinuxPortableTarGz,
            );
            fs::write(health_proof_path, serde_json::to_vec(&proof).unwrap()).unwrap();
        }
        self.step();
        Ok(Box::new(KillerChild(self)))
    }

    fn relaunch_application(
        &self,
        _executable: &Path,
        _wait_for_pid: Option<u32>,
    ) -> Result<(), WindowsHelperExitCode> {
        self.step();
        Ok(())
    }
}

/// Proces potomny testu `v160_7b_killed_linux_update_*`; bez zmiennych nic nie robi.
#[test]
fn killed_update_child() {
    let Ok(root) = std::env::var("SPLOGBOOK_TEST_KILL_ROOT") else {
        return;
    };
    let var = |name: &str| std::env::var(name).unwrap();
    let root = PathBuf::from(root);
    let attempt: UpdateAttemptId = var("SPLOGBOOK_TEST_KILL_ATTEMPT").parse().unwrap();
    let killer: &'static Killer = Box::leak(Box::new(Killer {
        step: std::sync::atomic::AtomicUsize::new(0),
        at: var("SPLOGBOOK_TEST_KILL_AT").parse().unwrap(),
        sick: var("SPLOGBOOK_TEST_KILL_SICK") == "1",
    }));
    let fx = LinuxFixture {
        _dir: tempfile::tempdir().unwrap(),
        archive: root.join(format!(".SPLogbook_update_{attempt}.tar.gz")),
        root,
        attempt,
        old: Vec::new(),
        new: Vec::new(),
    };
    let result = run_linux(&fx, &killer, &killer);
    std::process::exit(i32::from(result.is_err() != killer.sick));
}

/// Uruchamia aktualizację w osobnym procesie, który ginie w kroku `at`.
fn run_killed(root: &Path, attempt: UpdateAttemptId, at: usize, sick: bool) -> i32 {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "killed_update_child", "--nocapture"])
        .env("SPLOGBOOK_TEST_KILL_ROOT", root)
        .env("SPLOGBOOK_TEST_KILL_ATTEMPT", attempt.to_string())
        .env("SPLOGBOOK_TEST_KILL_AT", at.to_string())
        .env("SPLOGBOOK_TEST_KILL_SICK", if sick { "1" } else { "0" })
        .output()
        .unwrap();
    output.status.code().expect("the child ends by itself")
}

/// Program, który uruchomiłby teraz operator: ten, którego plik leży w katalogu programu.
fn build_on_disk(root: &Path) -> RunningBuild<'static> {
    let program = fs::read(root.join("SPLogbook")).unwrap();
    if program == format!("ELF SPLogbook {VERSION}").into_bytes() {
        RunningBuild {
            version: VERSION,
            commit: COMMIT,
        }
    } else {
        assert_eq!(program, format!("ELF SPLogbook {OLD_VERSION}").into_bytes());
        RunningBuild {
            version: OLD_VERSION,
            commit: OLD_COMMIT,
        }
    }
}

/// Jedna wersja w całości, bez resztek aktualizacji. Zwraca `true` dla nowej.
fn assert_one_version(root: &Path, new: &[(String, Vec<u8>)], context: &str) -> bool {
    let old = linux_payload(OLD_VERSION);
    let is_new = build_on_disk(root).version == VERSION;
    if is_new {
        assert_linux_files(root, new, &linux_preserved(&old));
    } else {
        assert_linux_files(root, &old, &[]);
        assert!(!root.join(ADDED).exists(), "{context}: new file left");
    }
    let mut left: Vec<String> = Vec::new();
    for entry in walkdir::WalkDir::new(root).min_depth(1) {
        let entry = entry.unwrap();
        let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy();
        let known = new.iter().any(|(p, _)| *p == rel) || rel == TRANSACTION_FILE_NAME;
        if entry.file_type().is_file() && !known {
            left.push(rel.into_owned());
        }
    }
    assert!(left.is_empty(), "{context}: leftovers {left:?}");
    is_new
}

/// Zabija aktualizację w każdym kroku i sprawdza, co zostaje po następnym starcie.
/// Zwraca liczbę prób zakończonych starą i nową wersją.
fn kill_at_every_step(sick: bool) -> (usize, usize) {
    let (mut old_kept, mut new_kept) = (0, 0);
    for at in 0..400 {
        let dir = tempfile::tempdir().unwrap();
        let attempt = UpdateAttemptId::generate();
        let (new, root) = crash_fixture(dir.path(), attempt);
        let context = format!("killed at step {at}");
        let code = run_killed(&root, attempt, at, sick);
        if code == 0 {
            assert!(at > 30, "the update has many steps, not {at}");
            return (old_kept, new_kept);
        }
        assert_eq!(code, KILLED, "{context}");
        if saved_transaction(&root).current_state == UpdateStateId::Cleanup {
            // Zginął dopiero przy ponownym uruchomieniu programu: praca jest skończona.
            assert!(!root.join(UPDATE_LOCK_FILENAME).exists(), "{context}: lock");
            let again = recover_interrupted_update(&root, build_on_disk(&root)).unwrap();
            assert!(again.is_none(), "{context}: {again:?}");
            assert_eq!(build_on_disk(&root).version == VERSION, !sick, "{context}");
            continue;
        }
        assert!(root.join(UPDATE_LOCK_FILENAME).exists(), "{context}: lock");

        let outcome = recover_interrupted_update(&root, build_on_disk(&root))
            .unwrap_or_else(|e| panic!("{context}: {e}"))
            .unwrap_or_else(|| panic!("{context}: not recognised"));
        // Nowa wersja, która przywróciła starą, zostawia jej wynik do pokazania.
        let result = root.join(".update_helper_result.json");
        assert_eq!(result.exists(), outcome.restart_needed, "{context}");
        if outcome.restart_needed {
            let shown = consume_update_result_on_startup(&root).unwrap().unwrap();
            assert_eq!(
                shown.result_category,
                HelperResultCategory::FailedRollbackSucceeded,
                "{context}"
            );
            fs::remove_file(root.join(".update_helper_result.consumed")).unwrap();
        }
        let is_new = assert_one_version(&root, &new, &context);
        assert_eq!(outcome.was_success, is_new, "{context}: {outcome:?}");
        assert_eq!(
            saved_transaction(&root).current_state,
            UpdateStateId::Cleanup,
            "{context}"
        );
        // Następny start nie ma już nic do naprawy, a nowa aktualizacja może się zacząć.
        let again = recover_interrupted_update(&root, build_on_disk(&root)).unwrap();
        assert!(again.is_none(), "{context}: {again:?}");
        UpdateLockGuard::acquire(&root, UpdateAttemptId::generate()).expect("lock free");
        if is_new {
            new_kept += 1;
        } else {
            old_kept += 1;
        }
    }
    panic!("the update never finished");
}

#[test]
fn v160_7b_killed_linux_update_leaves_one_complete_version() {
    let (old_kept, new_kept) = kill_at_every_step(false);
    println!("old {old_kept}, new {new_kept}");
    assert!(old_kept > 25, "{old_kept}");
    assert!(new_kept >= 2, "{new_kept}");
}

#[test]
fn v160_7b_killed_linux_rollback_is_finished_by_the_next_start() {
    let (old_kept, new_kept) = kill_at_every_step(true);
    println!("old {old_kept}, new {new_kept}");
    assert!(old_kept > 40, "{old_kept}");
    // Kandydat bez dowodu zdrowia zostaje tylko wtedy, gdy sam się uruchomi w całości.
    assert!(new_kept <= 3, "{new_kept}");
}

/// Przerwana aktualizacja w połowie podmiany: część plików jest nowa, program stary.
fn half_replaced(dir: &Path) -> (Vec<(String, Vec<u8>)>, PathBuf) {
    for at in 0..400 {
        let attempt = UpdateAttemptId::generate();
        let (new, root) = crash_fixture(&dir.join(at.to_string()), attempt);
        assert_eq!(run_killed(&root, attempt, at, false), KILLED);
        if fs::read(root.join("rigctld")).unwrap() == b"ELF rigctld 1.4.1" {
            assert_eq!(build_on_disk(&root).version, OLD_VERSION, "program last");
            return (new, root);
        }
    }
    panic!("rigctld never replaced");
}

/// Aktualizację mogła prowadzić wersja `1.5.0`, która dziennika nie zapisuje.
#[test]
fn v160_7b_interrupted_update_without_a_journal_is_rolled_back() {
    let dir = tempfile::tempdir().unwrap();
    let (new, root) = half_replaced(dir.path());
    fs::remove_file(root.join(OPERATION_JOURNAL_FILENAME)).unwrap();
    let outcome = recover_interrupted_update(&root, build_on_disk(&root))
        .unwrap()
        .expect("recognised");
    assert_eq!(
        outcome.result_category,
        HelperResultCategory::FailedRollbackSucceeded
    );
    assert!(!assert_one_version(&root, &new, "no journal"));
}

/// Uszkodzona kopia: nic nie jest ogłaszane jako przywrócone, kopia zostaje, a po jej
/// naprawieniu następny start kończy pracę.
#[test]
fn v160_7b_damaged_backup_is_never_reported_as_restored() {
    let dir = tempfile::tempdir().unwrap();
    let (new, root) = half_replaced(dir.path());
    let backup = root.join(".rollback").join("rigctld");
    let good = fs::read(&backup).unwrap();
    fs::write(&backup, b"damaged").unwrap();
    for _ in 0..2 {
        let outcome = recover_interrupted_update(&root, build_on_disk(&root))
            .unwrap()
            .expect("still broken");
        assert_eq!(
            outcome.result_category,
            HelperResultCategory::ManualInterventionRequired
        );
        assert!(!outcome.was_success);
        assert!(backup.exists(), "the backup is kept");
        assert_ne!(fs::read(root.join("rigctld")).unwrap(), b"damaged");
        assert!(!root.join(UPDATE_LOCK_FILENAME).exists());
    }
    fs::write(&backup, good).unwrap();
    let outcome = recover_interrupted_update(&root, build_on_disk(&root))
        .unwrap()
        .expect("repaired");
    assert_eq!(
        outcome.result_category,
        HelperResultCategory::FailedRollbackSucceeded
    );
    assert!(!assert_one_version(&root, &new, "repaired backup"));
}

/// Aktualizacja, którą prowadzi inny żywy proces, zostaje nietknięta.
#[test]
fn v160_7b_recovery_leaves_a_running_update_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (_, root) = half_replaced(dir.path());
    let lock = root.join(UPDATE_LOCK_FILENAME);
    let mut owner = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&lock).unwrap()).unwrap();
    record["pid"] = owner.id().into();
    record["sanitized_executable_identity"] = "sleep".into();
    fs::write(&lock, serde_json::to_vec(&record).unwrap()).unwrap();
    let outcome = recover_interrupted_update(&root, build_on_disk(&root)).unwrap();
    assert!(outcome.is_none(), "{outcome:?}");
    assert_eq!(
        fs::read(root.join("rigctld")).unwrap(),
        b"ELF rigctld 1.4.1"
    );
    owner.kill().unwrap();
    owner.wait().unwrap();
    let outcome = recover_interrupted_update(&root, build_on_disk(&root)).unwrap();
    assert!(outcome.is_some(), "the owner is gone");
}

/// Operator sam wgrał inną wersję: jej pliki nie są zastępowane kopią sprzed aktualizacji.
#[test]
fn v160_7b_recovery_never_overwrites_a_version_installed_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let (_, root) = half_replaced(dir.path());
    let mut tx = saved_transaction(&root);
    tx.installed_version = Some(OLD_VERSION.into());
    tx.save_to_dir(&root).unwrap();
    let by_hand = linux_payload("1.9.0");
    for (rel, data) in &by_hand {
        fs::write(root.join(rel), data).unwrap();
    }
    let running = RunningBuild {
        version: "1.9.0",
        commit: OLD_COMMIT,
    };
    assert!(
        recover_interrupted_update(&root, running)
            .unwrap()
            .is_none()
    );
    assert_linux_files(&root, &by_hand, &[]);
    assert!(!root.join(".rollback").exists());
    assert!(!root.join(UPDATE_LOCK_FILENAME).exists());
}

/// `D-08-HIGH-02`: archiwum podmienione po sprawdzeniu nie jest instalowane.
#[test]
fn v160_7b_swapped_linux_archive_is_refused() {
    let fx = linux_fixture();
    let declared = fs::read(&fx.archive).unwrap();
    build_linux_tar_gz(&fx.archive, &linux_payload("6.6.6"));
    let launcher = FakeLauncher::healthy();
    let err = run_linux_declared(
        &fx,
        &launcher,
        &splogbook::cloud::updater::SystemFileOperations,
        &sha256_hex(&declared),
        declared.len(),
    )
    .expect_err("another archive");
    let refused = matches!(err, UpdaterError::HashMismatch | UpdaterError::SizeMismatch);
    assert!(refused, "{err:?}");
    assert_linux_files(&fx.root, &fx.old, &[]);
    assert!(!fx.root.join(".staging").exists());
    assert!(!fx.root.join(UPDATE_LOCK_FILENAME).exists());
}

/// `D-08-HIGH-02`: podmieniony ZIP nie dochodzi do pomocnika.
#[test]
fn v160_7b_swapped_windows_archive_is_refused() {
    let fx = windows_fixture();
    let declared = fs::read(&fx.archive).unwrap();
    build_zip(&fx.archive, &windows_payload("6.6.6"));
    let mut tx = transaction_in_verifying_download(
        &fx.root,
        fx.attempt,
        InstallationType::WindowsPortableZip,
        "windows-portable-zip",
        "SPLogbook-Windows-x64.zip",
    );
    let lock = UpdateLockGuard::acquire(&fx.root, fx.attempt).unwrap();
    let update = WindowsPortableUpdate {
        base_dir: &fx.root,
        current_exe: &fx.root.join("SPLogbook.exe"),
        archive: &fx.archive,
        attempt_id: fx.attempt,
        target_version: VERSION,
        target_commit: COMMIT,
        asset_sha256: &sha256_hex(&declared),
        declared_size: declared.len() as u64,
        parent_pid: 4242,
        relaunch_after_update: true,
    };
    let result = prepare_windows_portable_update(&update, &mut tx, extract_zip);
    let Err(err) = result else {
        panic!("another archive was accepted");
    };
    let refused = matches!(err, UpdaterError::HashMismatch | UpdaterError::SizeMismatch);
    assert!(refused, "{err:?}");
    assert!(!fx.root.join(WINDOWS_HELPER_REQUEST_FILENAME).exists());
    drop(lock);
}

/// `RG-4-MED-03`: rozpakowany jest ten sam plik, który był sprawdzony, także gdy w tej chwili
/// pod jego nazwą leży już inny. W Windows podmiana w ogóle się nie udaje.
#[test]
fn v160_7c_the_checked_zip_is_the_one_that_is_unpacked() {
    let fx = windows_fixture();
    let declared = fs::read(&fx.archive).unwrap();
    let mut tx = transaction_in_verifying_download(
        &fx.root,
        fx.attempt,
        InstallationType::WindowsPortableZip,
        "windows-portable-zip",
        "SPLogbook-Windows-x64.zip",
    );
    let lock = UpdateLockGuard::acquire(&fx.root, fx.attempt).unwrap();
    let update = WindowsPortableUpdate {
        base_dir: &fx.root,
        current_exe: &fx.root.join("SPLogbook.exe"),
        archive: &fx.archive,
        attempt_id: fx.attempt,
        target_version: VERSION,
        target_commit: COMMIT,
        asset_sha256: &sha256_hex(&declared),
        declared_size: declared.len() as u64,
        parent_pid: 4242,
        relaunch_after_update: true,
    };
    let other = fx.root.join("other.zip");
    build_zip(&other, &windows_payload("6.6.6"));
    let prepared = prepare_windows_portable_update(&update, &mut tx, |zip, staging, limits| {
        let swapped = fs::rename(&other, &fx.archive);
        assert_eq!(swapped.is_ok(), cfg!(not(windows)));
        extract_zip(zip, staging, limits)
    });
    assert!(prepared.is_ok(), "{:?}", prepared.err());
    for (name, data) in &fx.new {
        assert_eq!(
            &fs::read(fx.root.join(".staging").join(name)).unwrap(),
            data,
            "{name}"
        );
    }
    drop(lock);
}

// ---------------------------------------------------------------------------
// Windows Portable ZIP
// ---------------------------------------------------------------------------

/// Pliki ZIP w układzie joba `build-windows` (decyzja D3).
fn windows_payload(tag: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "SPLogbook.exe".into(),
            format!("MZ SPLogbook {tag}").into_bytes(),
        ),
        (
            "splogbook-updater.exe".into(),
            format!("MZ updater {tag}").into_bytes(),
        ),
        ("icon.ico".into(), format!("ICO {tag}").into_bytes()),
        (
            "README.md".into(),
            format!("# SPLogbook {tag}").into_bytes(),
        ),
        ("LICENSE".into(), b"GPL-3.0-or-later".to_vec()),
        (
            ".splogbook-portable".into(),
            b"SPLogbook Windows Portable ZIP".to_vec(),
        ),
        (
            "hamlib/bin/rigctld.exe".into(),
            format!("MZ rigctld {tag}").into_bytes(),
        ),
        (
            "hamlib/bin/rotctld.exe".into(),
            format!("MZ rotctld {tag}").into_bytes(),
        ),
        (
            "hamlib/bin/libhamlib-4.dll".into(),
            format!("MZ libhamlib {tag}").into_bytes(),
        ),
        (
            "hamlib/README.w64-bin.txt".into(),
            format!("Hamlib {tag}").into_bytes(),
        ),
        (
            "hamlib/COPYING.LIB".into(),
            format!("LGPL {tag}").into_bytes(),
        ),
    ]
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

/// Data DOS 2026-11-28 (poprawna data, jak w archiwach wydania).
const DOS_DATE: u16 = (46 << 9) | (11 << 5) | 28;

/// ZIP bez kompresji (stored), płaski jak `Compress-Archive -Path "$pkgDir\*"`.
fn build_zip(path: &Path, payload: &[(String, Vec<u8>)]) {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in payload {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let n = name.as_bytes();
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(n.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(n);
        out.extend_from_slice(data);

        central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&DOS_DATE.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(n.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 8]);
        central.extend_from_slice(&0x20u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(n);
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    fs::write(path, out).unwrap();
}

/// Ekstrakcja ZIP z `build_zip` (wpisy stored, bez deskryptorów) dla platform innych niż
/// Windows, gdzie produkcyjna `extract_zip_safe_windows` nie jest kompilowana.
fn extract_stored_zip(
    mut zip: &fs::File,
    staging: &Path,
    _limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    use std::io::{Read as _, Seek as _};
    let mut bytes = Vec::new();
    zip.rewind()
        .and_then(|()| zip.read_to_end(&mut bytes))
        .map_err(|e| UpdaterError::Io(e.to_string()))?;
    let mut pos = 0;
    let mut count = 0;
    fs::create_dir_all(staging).unwrap();
    while bytes[pos..pos + 4] == [0x50, 0x4b, 0x03, 0x04] {
        let size = u32::from_le_bytes(bytes[pos + 18..pos + 22].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes(bytes[pos + 26..pos + 28].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let name = std::str::from_utf8(&bytes[pos + 30..pos + 30 + name_len]).unwrap();
        let data_start = pos + 30 + name_len + extra_len;
        let target = staging.join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, &bytes[data_start..data_start + size]).unwrap();
        pos = data_start + size;
        count += 1;
    }
    Ok(count)
}

#[cfg(windows)]
fn extract_zip(
    zip: &fs::File,
    staging: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    splogbook::cloud::updater::extract_open_zip_windows(zip, staging, limits)
}

#[cfg(not(windows))]
fn extract_zip(
    zip: &fs::File,
    staging: &Path,
    limits: &ArchiveLimits,
) -> Result<usize, UpdaterError> {
    extract_stored_zip(zip, staging, limits)
}

struct WindowsFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    archive: PathBuf,
    attempt: UpdateAttemptId,
    old: Vec<(String, Vec<u8>)>,
    new: Vec<(String, Vec<u8>)>,
}

fn windows_fixture() -> WindowsFixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("SPLogbook Portable");
    let old = windows_payload("1.4.0");
    let mut new = windows_payload("1.4.1");
    // Nowa biblioteka w nowej wersji: ścieżka create.
    new.push((
        "hamlib/bin/libusb-1.0.dll".into(),
        b"MZ libusb 1.4.1".to_vec(),
    ));
    let files: Vec<(&str, &[u8])> = old
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    write_tree(&root, &files);
    let attempt = UpdateAttemptId::generate();
    let archive = root.join(format!(".SPLogbook_update_{attempt}.zip"));
    build_zip(&archive, &new);
    WindowsFixture {
        _dir: dir,
        root,
        archive,
        attempt,
        old,
        new,
    }
}

fn prepare_windows(fx: &WindowsFixture, relaunch: bool) -> (WindowsHelperRequest, UpdateLockGuard) {
    let mut tx = transaction_in_verifying_download(
        &fx.root,
        fx.attempt,
        InstallationType::WindowsPortableZip,
        "windows-portable-zip",
        "SPLogbook-Windows-x64.zip",
    );
    let lock = UpdateLockGuard::acquire(&fx.root, fx.attempt).unwrap();
    let current_exe = fx.root.join("SPLogbook.exe");
    let update = WindowsPortableUpdate {
        base_dir: &fx.root,
        current_exe: &current_exe,
        archive: &fx.archive,
        attempt_id: fx.attempt,
        target_version: VERSION,
        target_commit: COMMIT,
        asset_sha256: &sha256_hex(&fs::read(&fx.archive).unwrap()),
        declared_size: fs::metadata(&fx.archive).unwrap().len(),
        parent_pid: 4242,
        relaunch_after_update: relaunch,
    };
    let prepared = prepare_windows_portable_update(&update, &mut tx, extract_zip)
        .expect("the official ZIP layout must pass the plan");
    assert!(prepared.plan.rejected_files.is_empty());
    assert_eq!(tx.current_state, UpdateStateId::Applying);
    assert_eq!(
        prepared.request_path,
        fx.root.join(WINDOWS_HELPER_REQUEST_FILENAME),
        "the helper request lives outside .staging"
    );
    assert!(!fx.archive.exists(), "the ZIP is removed after extraction");
    // Helper czyta żądanie z dysku, tak jak w produkcji.
    let request = WindowsHelperRequest::load_from_path(&prepared.request_path).unwrap();
    assert!(request.enforce_strict_staging_entries);
    (request, lock)
}

#[test]
fn windows_zip_with_release_layout_updates_through_the_helper() {
    let fx = windows_fixture();
    let (request, lock) = prepare_windows(&fx, true);
    let _ = lock.hand_over();

    let launcher = FakeLauncher::healthy();
    let mut engine = WindowsHelperEngine::new(&request, &NoParent, &launcher);
    let (code, result) = engine.execute();
    assert_eq!(code, WindowsHelperExitCode::Success, "{result:?}");
    assert_eq!(result.result_category, HelperResultCategory::Success);

    for (rel, data) in &fx.new {
        let class = classify_update_path(Path::new(rel));
        let old = fx.old.iter().find(|(p, _)| p == rel).map(|(_, d)| d);
        let want = match (class, old) {
            // README.md i LICENSE istniały: plan je zachowuje.
            (UpdateFileClass::ReleaseMetadata, Some(old)) => old,
            _ => data,
        };
        assert_eq!(&fs::read(fx.root.join(rel)).unwrap(), want, "{rel}");
    }
    assert!(
        !fx.root.join(UPDATE_LOCK_FILENAME).exists(),
        "the helper releases the handed-over lock"
    );
    assert_eq!(
        launcher.relaunches(),
        vec![(fx.root.join("SPLogbook.exe"), None)],
        "the helper starts the updated program once, after the parent exited"
    );

    let outcome = consume_update_result_on_startup(&fx.root)
        .unwrap()
        .expect("startup sees the helper result");
    assert!(outcome.was_success);
    assert!(!fx.root.join(WINDOWS_HELPER_REQUEST_FILENAME).exists());
    assert!(!fx.root.join(".staging").exists());
}

#[test]
fn windows_zip_helper_without_relaunch_request_never_starts_the_program() {
    let fx = windows_fixture();
    let (request, lock) = prepare_windows(&fx, false);
    let _ = lock.hand_over();
    let launcher = FakeLauncher::healthy();
    let (code, _) = WindowsHelperEngine::new(&request, &NoParent, &launcher).execute();
    assert_eq!(code, WindowsHelperExitCode::Success);
    assert!(launcher.relaunches().is_empty());
}

#[test]
fn windows_zip_unplanned_file_deep_in_staging_is_refused() {
    let fx = windows_fixture();
    let (request, lock) = prepare_windows(&fx, true);
    let _ = lock.hand_over();
    fs::write(fx.root.join(".staging/hamlib/bin/payload.dll"), b"MZ extra").unwrap();

    let launcher = FakeLauncher::healthy();
    let (code, result) = WindowsHelperEngine::new(&request, &NoParent, &launcher).execute();
    assert_eq!(code, WindowsHelperExitCode::UnsafePath);
    assert_eq!(
        result.result_category,
        HelperResultCategory::AbortedPreApply
    );
    assert_eq!(
        fs::read(fx.root.join("SPLogbook.exe")).unwrap(),
        b"MZ SPLogbook 1.4.0",
        "nothing was replaced"
    );
    assert!(
        !fx.root.join(UPDATE_LOCK_FILENAME).exists(),
        "the lock is released on every helper outcome"
    );
    assert!(
        launcher.relaunches().is_empty(),
        "the parent never exited, so the helper must not start a second instance"
    );
}

#[test]
fn windows_zip_release_layout_has_no_unknown_files() {
    let dir = tempfile::tempdir().unwrap();
    let payload = windows_payload("1.4.1");
    let files: Vec<(&str, &[u8])> = payload
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    write_tree(dir.path(), &files);
    assert_no_unknown_files(dir.path());
}

#[test]
fn stored_zip_extractor_matches_the_built_archive() {
    let dir = tempfile::tempdir().unwrap();
    let payload = windows_payload("x");
    let zip = dir.path().join("a.zip");
    build_zip(&zip, &payload);
    let staging = dir.path().join("s");
    let n = extract_stored_zip(
        &fs::File::open(&zip).unwrap(),
        &staging,
        &ArchiveLimits::default(),
    )
    .unwrap();
    assert_eq!(n, payload.len());
    for (rel, data) in &payload {
        assert_eq!(&fs::read(staging.join(rel)).unwrap(), data);
    }
}

#[test]
fn windows_zip_rejected_health_proof_rolls_back_and_restarts_the_old_program() {
    let fx = windows_fixture();
    let (request, lock) = prepare_windows(&fx, true);
    let _ = lock.hand_over();
    let launcher = FakeLauncher::reporting_commit("0000000");
    let (code, result) = WindowsHelperEngine::new(&request, &NoParent, &launcher).execute();
    assert_eq!(code, WindowsHelperExitCode::HealthRejectedRollbackSucceeded);
    assert!(!result.manual_recovery_required);
    for (rel, data) in &fx.old {
        assert_eq!(&fs::read(fx.root.join(rel)).unwrap(), data, "{rel}");
    }
    assert!(!fx.root.join("hamlib/bin/libusb-1.0.dll").exists());
    assert!(!fx.root.join(UPDATE_LOCK_FILENAME).exists());
    assert_eq!(
        launcher.relaunches(),
        vec![(fx.root.join("SPLogbook.exe"), None)],
        "after a verified rollback the restored program starts again"
    );
}

// ---------------------------------------------------------------------------
// B-03: --check-health-startup w prawdziwej binarce
// ---------------------------------------------------------------------------

fn run_health_check(dir: &Path, extra: &[&str]) -> (std::process::ExitStatus, PathBuf) {
    let proof = dir.join("proof.json");
    let attempt = UpdateAttemptId::generate();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_SPLogbook"))
        .args(["--check-health-startup", "--update-attempt-id"])
        .arg(attempt.to_string())
        .arg("--health-proof-path")
        .arg(&proof)
        .args(extra)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("run SPLogbook --check-health-startup");
    (status, proof)
}

#[test]
fn check_health_startup_refuses_spoofed_expected_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (status, proof) = run_health_check(
        dir.path(),
        &[
            "--expected-version",
            "9.9.9",
            "--expected-commit",
            "0000000",
        ],
    );
    assert_eq!(
        status.code(),
        Some(3),
        "mismatch must end with a non-zero code"
    );
    assert!(
        !proof.exists(),
        "no proof for an identity the binary does not have"
    );
}

#[test]
fn check_health_startup_proof_carries_only_the_binary_identity() {
    let identity = splogbook::core::build_info::BuildIdentity::current();
    let dir = tempfile::tempdir().unwrap();
    let (status, proof_path) = run_health_check(
        dir.path(),
        &[
            "--expected-version",
            identity.package_version,
            "--expected-commit",
            identity.git_commit_hash,
        ],
    );
    assert!(status.success());
    let proof: HealthProof = serde_json::from_slice(&fs::read(&proof_path).unwrap()).unwrap();
    assert_eq!(proof.target_version, identity.package_version);
    assert_eq!(proof.target_commit, identity.git_commit_hash);
    assert!(
        proof
            .validate(&proof.attempt_id, "9.9.9", identity.git_commit_hash, 15)
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// F-09: prawdziwe archiwa wydania (opt-in, job CI `verify-portable-self-update`)
// ---------------------------------------------------------------------------

/// Kandydat to prawdziwa binarka z archiwum uruchomiona z `--check-health-startup`;
/// ponowne uruchomienie GUI jest tylko zapisywane.
struct RealHealthCheck {
    relaunches: Mutex<Vec<PathBuf>>,
}

impl CandidateLauncher for RealHealthCheck {
    fn launch_candidate(
        &self,
        candidate_exe: &Path,
        attempt_id: &UpdateAttemptId,
        health_proof_path: &Path,
        expected_version: &str,
        expected_commit: &str,
    ) -> Result<Box<dyn HelperCandidateChild>, WindowsHelperExitCode> {
        splogbook::cloud::updater::SystemCandidateLauncher.launch_candidate(
            candidate_exe,
            attempt_id,
            health_proof_path,
            expected_version,
            expected_commit,
        )
    }

    fn relaunch_application(
        &self,
        executable: &Path,
        _wait_for_pid: Option<u32>,
    ) -> Result<(), WindowsHelperExitCode> {
        self.relaunches
            .lock()
            .unwrap()
            .push(executable.to_path_buf());
        Ok(())
    }
}

/// Wersja i commit, które musi zgłosić binarka z archiwum: z `SPLOG_EXPECTED_BUILD_COMMIT`
/// (job CI) albo z tej kompilacji testów (ten sam checkout).
fn expected_release_identity() -> (String, String) {
    let identity = splogbook::core::build_info::BuildIdentity::current();
    let commit = std::env::var("SPLOG_EXPECTED_BUILD_COMMIT")
        .ok()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| identity.git_commit_hash.to_string());
    (identity.package_version.to_string(), commit)
}

fn real_transaction(
    root: &Path,
    attempt: UpdateAttemptId,
    installation_type: InstallationType,
    package_type: &str,
    asset: &str,
    version: &str,
    commit: &str,
) -> UpdateTransaction {
    let mut tx = UpdateTransaction::new(
        attempt,
        version.into(),
        format!("v{version}"),
        "ci".into(),
        "x86_64".into(),
        package_type.into(),
        installation_type,
        commit.into(),
        asset.into(),
        1,
        SHA.into(),
        root.join(".staging"),
        root,
    )
    .unwrap();
    tx.commit_identity = Some(commit.into());
    for state in [
        UpdateStateId::CheckingRelease,
        UpdateStateId::FetchingManifest,
        UpdateStateId::VerifyingManifest,
        UpdateStateId::SelectingAsset,
        UpdateStateId::Downloading,
        UpdateStateId::VerifyingDownload,
    ] {
        tx.transition_to(state).unwrap();
    }
    tx.save_to_dir(root).unwrap();
    tx
}

/// Linux: instalacja = rozpakowane archiwum; aktualizacja tym samym archiwum przez
/// produkcyjny przebieg z prawdziwym `--check-health-startup` binarki z paczki.
fn real_linux_tar_gz(archive: &Path) {
    let (version, commit) = expected_release_identity();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("SPLogbook");
    let limits = ArchiveLimits::default();
    splogbook::cloud::updater::extract_linux_portable_tar_gz_two_phase(archive, &root, &limits)
        .expect("FAIL-CLOSED: the release tar.gz must unpack");
    splogbook::cloud::updater::flatten_single_root_directory(&root).unwrap();
    assert_no_unknown_files(&root);

    let attempt = UpdateAttemptId::generate();
    let download = root.join(format!(".SPLogbook_update_{attempt}.tar.gz"));
    fs::copy(archive, &download).unwrap();
    let mut tx = real_transaction(
        &root,
        attempt,
        InstallationType::LinuxPortableTarGz,
        "linux-portable-tar-gz",
        "SPLogbook-Linux-x86_64.tar.gz",
        &version,
        &commit,
    );
    let lock = UpdateLockGuard::acquire(&root, attempt).unwrap();
    let current_exe = root.join("SPLogbook");
    let launcher = RealHealthCheck {
        relaunches: Mutex::new(Vec::new()),
    };
    let update = LinuxPortableUpdate {
        base_dir: &root,
        current_exe: &current_exe,
        archive: &download,
        archive_sha256: &sha256_hex(&fs::read(archive).unwrap()),
        archive_size: fs::metadata(archive).unwrap().len(),
        attempt_id: attempt,
        health_timeout: std::time::Duration::from_secs(30),
        relaunch_after_update: true,
    };
    let handoff = apply_linux_portable_update(
        &update,
        &mut tx,
        lock,
        &launcher,
        &splogbook::cloud::updater::SystemFileOperations,
    )
    .expect("FAIL-CLOSED: the release tar.gz must update itself");
    assert_eq!(handoff, UpdateHandoff::RestartAfterExit);
    assert_eq!(
        saved_transaction(&root).current_state,
        UpdateStateId::Cleanup
    );
    assert!(!root.join(UPDATE_LOCK_FILENAME).exists());
    assert!(!download.exists());
    assert_eq!(*launcher.relaunches.lock().unwrap(), vec![current_exe]);
    eprintln!("REAL LINUX TAR.GZ SELF-UPDATE VERIFIED ({version}, {commit})");
}

/// Windows: instalacja = rozpakowany ZIP; aktualizacja tym samym ZIP przez produkcyjną
/// ekstrakcję (`extract_zip_safe_windows`), plan, żądanie pomocnika i `WindowsHelperEngine`
/// z prawdziwym `--check-health-startup` binarki z paczki.
#[cfg(windows)]
fn real_windows_zip(archive: &Path) {
    let (version, commit) = expected_release_identity();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("SPLogbook Portable");
    let limits = ArchiveLimits::default();
    splogbook::cloud::updater::extract_zip_safe_windows(archive, &root, &limits)
        .expect("FAIL-CLOSED: the release ZIP must unpack");
    splogbook::cloud::updater::flatten_single_root_directory(&root).unwrap();
    assert_no_unknown_files(&root);
    for required in [
        "SPLogbook.exe",
        "splogbook-updater.exe",
        ".splogbook-portable",
        "hamlib/bin/rigctld.exe",
    ] {
        assert!(
            root.join(required).is_file(),
            "FAIL-CLOSED: ZIP lacks {required}"
        );
    }
    splogbook::cloud::updater::validate_native_helper_identity(&root.join("splogbook-updater.exe"))
        .expect("FAIL-CLOSED: the helper in the ZIP must be an x86_64 PE");
    assert_eq!(
        splogbook::cloud::updater::detect_installation_with_context(
            &root,
            &splogbook::cloud::updater::InstallationDetectionContext::default()
        )
        .unwrap(),
        InstallationType::WindowsPortableZip,
        "FAIL-CLOSED: an unpacked ZIP must be recognised as a portable installation"
    );

    let attempt = UpdateAttemptId::generate();
    let download = root.join(format!(".SPLogbook_update_{attempt}.zip"));
    fs::copy(archive, &download).unwrap();
    let mut tx = real_transaction(
        &root,
        attempt,
        InstallationType::WindowsPortableZip,
        "windows-portable-zip",
        "SPLogbook-Windows-x64.zip",
        &version,
        &commit,
    );
    let lock = UpdateLockGuard::acquire(&root, attempt).unwrap();
    let current_exe = root.join("SPLogbook.exe");
    let update = WindowsPortableUpdate {
        base_dir: &root,
        current_exe: &current_exe,
        archive: &download,
        attempt_id: attempt,
        target_version: &version,
        target_commit: &commit,
        asset_sha256: &sha256_hex(&fs::read(archive).unwrap()),
        declared_size: fs::metadata(archive).unwrap().len(),
        parent_pid: 4242,
        relaunch_after_update: true,
    };
    let prepared = prepare_windows_portable_update(
        &update,
        &mut tx,
        splogbook::cloud::updater::extract_open_zip_windows,
    )
    .expect("FAIL-CLOSED: the release ZIP must pass the update plan");
    let _ = lock.hand_over();
    let request = WindowsHelperRequest::load_from_path(&prepared.request_path).unwrap();

    let launcher = RealHealthCheck {
        relaunches: Mutex::new(Vec::new()),
    };
    let (code, result) = WindowsHelperEngine::new(&request, &NoParent, &launcher).execute();
    assert_eq!(
        code,
        WindowsHelperExitCode::Success,
        "FAIL-CLOSED: helper result {result:?}"
    );
    assert!(!root.join(UPDATE_LOCK_FILENAME).exists());
    assert_eq!(*launcher.relaunches.lock().unwrap(), vec![current_exe]);
    let outcome = consume_update_result_on_startup(&root).unwrap().unwrap();
    assert!(outcome.was_success);
    eprintln!("REAL WINDOWS ZIP SELF-UPDATE VERIFIED ({version}, {commit})");
}

#[cfg(not(windows))]
fn real_windows_zip(_archive: &Path) {
    panic!("FAIL-CLOSED: the Windows ZIP is verified on Windows (production ZIP extraction)");
}

/// Opt-in: `SPLOG_RUN_PORTABLE_ARCHIVE_E2E=1` i `SPLOG_PORTABLE_ARCHIVE_PATH=<archiwum>`.
/// Bez opt-in test jest jawnie niewykonany; z opt-in każdy brak lub błąd kończy go porażką.
#[test]
fn real_release_archive_self_update() {
    if std::env::var("SPLOG_RUN_PORTABLE_ARCHIVE_E2E").as_deref() != Ok("1") {
        eprintln!("REAL PORTABLE ARCHIVE E2E NOT REQUESTED (SPLOG_RUN_PORTABLE_ARCHIVE_E2E != 1)");
        return;
    }
    let archive = PathBuf::from(
        std::env::var("SPLOG_PORTABLE_ARCHIVE_PATH")
            .expect("FAIL-CLOSED: SPLOG_PORTABLE_ARCHIVE_PATH must name the release archive"),
    );
    assert!(
        archive.is_file() && fs::metadata(&archive).unwrap().len() > 0,
        "FAIL-CLOSED: release archive {} is missing or empty",
        archive.display()
    );
    let name = archive
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    if name.ends_with(".zip") {
        real_windows_zip(&archive);
    } else if name.ends_with(".tar.gz") {
        real_linux_tar_gz(&archive);
    } else {
        panic!("FAIL-CLOSED: unknown release archive type: {name}");
    }
}

#[test]
fn portable_zip_interrupted_journal_is_reported_and_cleared_on_success() {
    use splogbook::cloud::updater::{
        HelperOperationJournal, HelperResultCategory, OPERATION_JOURNAL_FILENAME, OperationType,
        UpdateAttemptId, UpdateStateId, WindowsHelperExitCode, WindowsHelperResult,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let attempt_id = UpdateAttemptId::generate();

    let mut journal = HelperOperationJournal::new(attempt_id, "deadbeef".to_string());
    journal.record_backup("SPLogbook.exe", "abc123");
    journal.record_apply("SPLogbook.exe", OperationType::Replace);
    fs::write(
        root.join(OPERATION_JOURNAL_FILENAME),
        serde_json::to_vec(&journal).unwrap(),
    )
    .expect("save interrupted journal");

    // Brak .update_helper_result.json: przerwany dziennik Portable ZIP musi być wykryty.
    let outcome = consume_update_result_on_startup(root)
        .expect("consume interrupted journal")
        .expect("must report interrupted portable update");
    assert!(!outcome.was_success);
    assert_eq!(outcome.attempt_id, attempt_id);
    assert_eq!(
        outcome.result_category,
        HelperResultCategory::ManualInterventionRequired
    );
    assert_eq!(
        outcome.exit_code,
        WindowsHelperExitCode::ManualInterventionRequired.as_i32()
    );
    assert!(
        outcome
            .sanitized_diagnostic_summary
            .contains(&attempt_id.to_string()),
        "summary must include attempt id: {}",
        outcome.sanitized_diagnostic_summary
    );

    // Po potwierdzonym sukcesie dziennik musi zostać usunięty.
    let result = WindowsHelperResult::new(
        attempt_id,
        "deadbeef".to_string(),
        UpdateStateId::Committed,
        "NativeRust",
        HelperResultCategory::Success,
        WindowsHelperExitCode::Success,
        None,
        None,
        1,
        1,
        false,
        false,
        "ok",
    );
    fs::write(
        root.join(".update_helper_result.json"),
        serde_json::to_vec(&result).unwrap(),
    )
    .unwrap();

    let ok_outcome = consume_update_result_on_startup(root)
        .expect("consume success result")
        .expect("must return success outcome");
    assert!(ok_outcome.was_success);
    assert!(
        !root.join(OPERATION_JOURNAL_FILENAME).exists(),
        "stale update journal must be removed after a successful update"
    );
}
