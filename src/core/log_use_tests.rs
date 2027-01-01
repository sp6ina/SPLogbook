// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Jeden dziennik w dwóch programach: podmiana pliku nigdy nie gubi QSO drugiego.

use crate::core::backup::BackupManager;
use crate::core::database::replace::{Replaced, replace_log};
use crate::core::database::{DbHandle, LogDatabase};
use crate::core::qso::QsoRecord;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn qso(call: &str) -> QsoRecord {
    QsoRecord::new(call, "40m", "CW")
}

fn has(path: &Path, call: &str) -> bool {
    let db = LogDatabase::open_reader(path).unwrap();
    let all = db.get_all_qsos().unwrap();
    all.iter().any(|qso| qso.callsign == call)
}

/// Dziennik z jednym QSO i jego kopia.
fn log_with_copy(dir: &Path) -> (PathBuf, PathBuf) {
    let path = dir.join("log.db");
    let db = LogDatabase::open(&path).unwrap();
    db.insert_qso(&qso("SP1AA")).unwrap();
    let copy = BackupManager::backup_database(&path, &dir.join("archive")).unwrap();
    (path, copy)
}

/// Pomocnik testów poniżej: drugi program otwiera dziennik, zapisuje QSO i czeka.
#[test]
fn v160_7c_second_program_process() {
    use std::io::Read as _;
    let Some(path) = std::env::var_os("SPLOG_TEST_OPEN_LOG") else {
        return;
    };
    let path = PathBuf::from(path);
    let db = LogDatabase::open(&path).unwrap();
    db.insert_qso(&qso("SP2BB")).unwrap();
    std::fs::write(path.with_extension("ready"), "1").unwrap();
    let _ = std::io::stdin().read(&mut [0_u8; 1]);
    db.insert_qso(&qso("SP3CC")).unwrap();
}

struct SecondProgram(Child);

impl SecondProgram {
    fn start(path: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "core::log_use::tests::v160_7c_second_program_process",
            ])
            .env("SPLOG_TEST_OPEN_LOG", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let ready = path.with_extension("ready");
        for _ in 0..3000 {
            if ready.exists() {
                return Self(child);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("the second program did not open the log");
    }

    /// Zapisuje jeszcze jedno QSO i kończy.
    fn finish(mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().unwrap().success());
    }
}

/// Drugi program ma dziennik, a pierwszy przywraca kopię: odmowa, a oba QSO drugiego zostają.
#[test]
fn v160_7c_a_restore_refuses_while_another_program_has_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let (path, copy) = log_with_copy(dir.path());
    let db = DbHandle::new(Arc::new(Mutex::new(LogDatabase::open(&path).unwrap())));
    let second = SecondProgram::start(&path);
    let end = replace_log(&db, &copy, &path, &dir.path().join("backups"), |path| {
        LogDatabase::open(path)
    });
    let Replaced::Kept { error, guard } = end else {
        panic!("the log of another program was replaced");
    };
    assert!(
        error.to_string().contains("another SPLogbook instance"),
        "{error}"
    );
    guard.unwrap().resume().unwrap();
    second.finish();
    assert!(has(&path, "SP2BB") && has(&path, "SP3CC"));
    // Odmowa nie zabiera dziennika: ten program pisze dalej, a sam już może go podmienić.
    db.write_blocking(|db| db.insert_qso(&qso("SP4DD")))
        .unwrap();
    assert!(has(&path, "SP4DD"));
    let end = replace_log(&db, &copy, &path, &dir.path().join("backups"), |path| {
        LogDatabase::open(path)
    });
    let Replaced::Done {
        committed,
        reopened,
        guard,
        ..
    } = end
    else {
        panic!("nobody else has the log");
    };
    guard.resume().unwrap();
    assert!(committed.is_ok() && reopened.is_ok());
    assert!(has(&path, "SP1AA") && !has(&path, "SP4DD"));
}

/// Program, który chce otworzyć dziennik w trakcie podmiany, czeka na nowy plik.
#[test]
fn v160_7c_a_log_is_not_opened_in_the_middle_of_a_swap() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = log_with_copy(dir.path());
    let alone = super::LogAlone::begin(&path).unwrap().unwrap();
    let late = path.clone();
    let second = std::thread::spawn(move || {
        let db = LogDatabase::open(&late).unwrap();
        db.insert_qso(&qso("SP5EE")).unwrap();
    });
    std::thread::sleep(Duration::from_millis(400));
    let waited = !second.is_finished();
    let other = dir.path().join("other.db");
    LogDatabase::open(&other)
        .unwrap()
        .insert_qso(&qso("SP6FF"))
        .unwrap();
    std::fs::rename(&other, &path).unwrap();
    drop(alone);
    second.join().unwrap();
    assert!(waited);
    assert!(has(&path, "SP6FF") && has(&path, "SP5EE"));
}

/// Ostatni użytkownik nie zostawia pliku blokady, a wcześniejszy go nie zabiera.
#[test]
fn v160_7c_the_last_user_removes_the_lock_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let lock = super::marker(&path);
    let first = LogDatabase::open(&path).unwrap();
    let second = LogDatabase::open(&path).unwrap();
    assert!(lock.exists());
    drop(first);
    assert!(lock.exists());
    assert!(super::LogAlone::begin(&path).is_err());
    drop(second);
    assert!(!lock.exists());
}

/// Starsza wersja programu podmieniła plik: QSO nie idzie po cichu do odłączonego pliku.
#[cfg(unix)]
#[test]
fn v160_7c_a_replaced_log_file_takes_no_more_contacts() {
    let dir = tempfile::tempdir().unwrap();
    let (path, copy) = log_with_copy(dir.path());
    let db = DbHandle::new(Arc::new(Mutex::new(LogDatabase::open(&path).unwrap())));
    assert!(!db.delta_hub().log_was_replaced());
    std::fs::rename(&copy, &path).unwrap();
    let refused = db.write_blocking(|db| db.insert_qso(&qso("SP7GG")));
    let refused = refused.expect_err("the file is no longer the log");
    assert!(refused.to_string().contains("replaced"), "{refused}");
    assert!(db.delta_hub().log_was_replaced());
}
