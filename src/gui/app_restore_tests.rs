// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Baza i kopie bez utraty QSO (`v1.6.0`, `7B`): przywracanie w tle, praca na tymczasowej bazie,
//! usunięcie z kopią w tej samej transakcji i kopia ADIF, która nie zatrzymuje zapisu.

use super::change_history::{settle, start, station};
use super::*;
use crate::core::backup::BackupManager;
use crate::core::database::delta::BATCH_DELTA_LIMIT;
use crate::core::i18n::Language;
use crate::gui::state::ToastSeverity;
use crate::gui::state::runtime::LogStorage;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Kopia pliku dziennika zrobiona teraz, poza katalogiem kopii programu.
fn copy_of(app: &SpLogApp, dir: &Path) -> PathBuf {
    let copy =
        BackupManager::backup_database(&app.paths.active_db_path, &dir.join("archive")).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    copy
}

fn calls_in(path: &Path) -> HashSet<String> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut read = conn.prepare("SELECT callsign FROM qso_records").unwrap();
    let calls = read.query_map([], |row| row.get(0)).unwrap();
    calls.collect::<Result<_, _>>().unwrap()
}

fn latest(app: &SpLogApp) -> Option<ToastSeverity> {
    s17c_latest_toast(app).map(|toast| toast.0)
}

/// Przywracanie dużego dziennika trwa, a okno dalej się rysuje.
#[test]
fn v160_7b_a_restore_does_not_stop_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(dir.path());
    let copy = copy_of(&app, dir.path());
    s17c_insert(&app, "DL1ABC").unwrap();
    let begun = Instant::now();
    app.restore_from_backup_with(&copy, |path| {
        std::thread::sleep(Duration::from_millis(600));
        LogDatabase::open(path)
    });
    let blocked = begun.elapsed();
    s5_settle_restore(&mut app);
    assert!(blocked < Duration::from_millis(300), "{blocked:?}");
    assert_eq!(latest(&app), Some(ToastSeverity::Info));
    assert_eq!(s17c_count_qsos(&app), 1);
}

/// QSO przyjęte w trakcie przywracania (WSJT-X, REST, LAN) jest w kopii sprzed przywrócenia albo
/// w nowej bazie; jeśli nie, nadawca dostał odmowę.
#[test]
fn v160_7b_a_qso_accepted_during_a_restore_is_never_lost() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(dir.path());
    let copy = copy_of(&app, dir.path());
    let stop = Arc::new(AtomicBool::new(false));
    let (db, stopped) = (app.services.db.clone(), Arc::clone(&stop));
    let sender = std::thread::spawn(move || {
        let mut accepted = Vec::new();
        for n in 0.. {
            if stopped.load(Ordering::Relaxed) {
                break;
            }
            let call = format!("SP1N{n}");
            let qso = QsoRecord::new(call.as_str(), "40m", "FT8");
            if db.write_blocking(move |db| db.insert_qso(&qso)).is_ok() {
                accepted.push(call);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        accepted
    });
    std::thread::sleep(Duration::from_millis(50));
    app.restore_from_backup(&copy);
    s5_settle_restore(&mut app);
    std::thread::sleep(Duration::from_millis(50));
    stop.store(true, Ordering::Relaxed);
    let accepted = sender.join().unwrap();
    let mut known = calls_in(&app.paths.active_db_path);
    for saved in s17c_pre_restore(dir.path()) {
        known.extend(calls_in(&saved));
    }
    let lost: Vec<_> = accepted
        .iter()
        .filter(|call| !known.contains(*call))
        .collect();
    assert_eq!(lost, Vec::<&String>::new(), "of {}", accepted.len());
}

/// Trwająca „Kontrola dziennika” pisałaby do podmienionej bazy, więc przywracanie czeka.
#[test]
fn v160_7b_a_running_log_check_holds_off_a_restore() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(dir.path());
    let copy = copy_of(&app, dir.path());
    app.open_log_check();
    assert!(!app.gui.dialogs.log_check_work.is_idle());
    app.restore_from_backup(&copy);
    s5_settle_restore(&mut app);
    assert_eq!(latest(&app), Some(ToastSeverity::Warning));
    assert_eq!(s17c_pre_restore(dir.path()), Vec::<PathBuf>::new());

    let begun = Instant::now();
    while !app.gui.dialogs.log_check_work.is_idle() {
        app.poll_log_check();
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(app.gui.dialogs.log_check.check.is_some());
    app.restore_from_backup(&copy);
    s5_settle_restore(&mut app);
    assert_eq!(latest(&app), Some(ToastSeverity::Info));
    assert!(
        app.gui.dialogs.log_check.check.is_none(),
        "the preview of the former log is gone"
    );
}

/// Tymczasowa baza w pamięci nie udaje dziennika z dysku: stały pasek, bez kopii i bez
/// znacznika sesji pliku, którego nie używa.
#[test]
fn v160_7b_a_temporary_log_says_so_and_leaves_the_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    drop(s5_file_backed_app(dir.path()));
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: dir.path().join("station_config.json"),
        active_db_path: dir.path().join("log.db"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, test_deps());
    app.start_held_session(None);
    assert_eq!(app.runtime.backup.storage, LogStorage::MemoryOnly);
    assert!(app.runtime.backup.session_marker.is_none());
    app.config.backup.on_exit = true;
    app.config.backup.with_adif = true;
    app.backup_on_exit();
    assert!(!dir.path().join("backups").exists());
}

/// Zapis QSO nie czeka na kopię ADIF: kopia czyta osobnym połączeniem.
#[test]
fn v160_7b_an_adif_copy_does_not_hold_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(dir.path());
    app.config.backup.with_adif = true;
    let writer = app.services.log_db.clone();
    let held = writer.lock().unwrap();
    app.run_manual_backup();
    let begun = Instant::now();
    let done = loop {
        if !app.runtime.backup.in_flight.load(Ordering::Acquire) {
            break true;
        }
        if begun.elapsed() > Duration::from_secs(5) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    drop(held);
    assert!(done, "the copy waits for the connection that writes QSOs");
    assert_eq!(s5_backups(dir.path(), "SPLogbook_backup_").len(), 1);
}

/// Cofnięcie dużego usunięcia oddaje QSO w stanie z chwili usunięcia, a nie sprzed niej.
#[test]
fn v160_7b_a_large_delete_keeps_a_change_made_just_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let rows: Vec<QsoRecord> = (0..BATCH_DELTA_LIMIT + 5)
        .map(|n| {
            let mut qso = station(&format!("SP{}X{n}", n % 7), "20m", 269);
            qso.time_on = format!("{:02}{:02}{:02}", n / 3600, n / 60 % 60, n % 60);
            qso
        })
        .collect();
    let db = LogDatabase::open(dir.path().join("SPLogbook.db")).unwrap();
    db.batch_insert_qsos(&rows).unwrap();
    drop(db);
    let mut app = start(dir.path());
    let mut ids: Vec<i64> = {
        let db = app.services.log_db.lock().unwrap();
        let all = db.get_all_qsos_for_journal("DEFAULT").unwrap();
        all.iter().filter_map(|qso| qso.id).collect()
    };
    ids.sort_unstable();
    let first = ids[0];
    // Potwierdzenie z serwisu czeka w kolejce zapisu tuż przed usunięciem.
    let (db, (queued, ready)) = (app.services.db.clone(), std::sync::mpsc::channel());
    let service = std::thread::spawn(move || {
        db.write_blocking(move |db| {
            queued.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(700));
            let mut qso = db.get_qso_by_id(first)?.unwrap();
            qso.lotw_qsl_rcvd = "Y".into();
            db.update_qso(first, &qso)
        })
        .unwrap();
    });
    ready.recv().unwrap();
    assert_eq!(app.delete_qsos(&ids).unwrap(), ids.len());
    service.join().unwrap();
    settle(&mut app);
    app.perform_undo();
    settle(&mut app);
    let db = app.services.log_db.lock().unwrap();
    let back = db.get_qso_by_id(first).unwrap().unwrap();
    assert_eq!(back.lotw_qsl_rcvd, "Y");
}

/// Cofnięcie dużego usunięcia pisze w tle, więc okno nie czeka na kolejkę zapisu.
#[test]
fn v160_7b_a_large_undo_does_not_stop_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let db = LogDatabase::open(dir.path().join("SPLogbook.db")).unwrap();
    let rows: Vec<QsoRecord> = (0..BATCH_DELTA_LIMIT + 5)
        .map(|n| {
            let mut qso = station(&format!("SP{}X{n}", n % 7), "20m", 269);
            qso.time_on = format!("{:02}{:02}{:02}", n / 3600, n / 60 % 60, n % 60);
            qso
        })
        .collect();
    db.batch_insert_qsos(&rows).unwrap();
    drop(db);
    let mut app = start(dir.path());
    let ids: Vec<i64> = (1..=rows.len() as i64).collect();
    assert_eq!(app.delete_qsos(&ids).unwrap(), ids.len());
    settle(&mut app);
    let (db, (queued, ready)) = (app.services.db.clone(), std::sync::mpsc::channel());
    let busy = std::thread::spawn(move || {
        db.write_blocking(move |_| {
            queued.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            Ok(())
        })
        .unwrap();
    });
    ready.recv().unwrap();
    let begun = Instant::now();
    app.perform_undo();
    let blocked = begun.elapsed();
    busy.join().unwrap();
    settle(&mut app);
    assert!(blocked < Duration::from_millis(700), "{blocked:?}");
    assert_eq!(s17c_count_qsos(&app), rows.len() as i64);
}

/// Jedna klatka okna pytania; `closing`: operator zamyka program. Zwraca nazwy przycisków
/// (alfabetycznie) i to, czy program ma się zamknąć.
fn close_frame(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    closing: bool,
    click: Option<&str>,
) -> (Vec<String>, bool) {
    ctx.enable_accesskit();
    let mut raw = egui::RawInput::default();
    if closing {
        let root = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
    }
    if let Some(text) = click {
        let tree = crate::gui::a11y::audit::capture(ctx, Vec::new(), |ui| {
            app.ask_about_temporary_log(ui.ctx());
        });
        raw.events = tree.click_events(text);
    }
    let mut out = ctx.run_ui(raw, |ui| app.ask_about_temporary_log(ui.ctx()));
    out.textures_delta.clear();
    let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
    let stays = commands.contains(&egui::ViewportCommand::CancelClose);
    let asked_to_close = commands.contains(&egui::ViewportCommand::Close);
    let tree = crate::gui::a11y::audit::capture(ctx, Vec::new(), |ui| {
        app.ask_about_temporary_log(ui.ctx());
    });
    let mut buttons = tree.names_with_role(egui::accesskit::Role::Button);
    buttons.sort_unstable();
    (buttons, asked_to_close || (closing && !stays))
}

/// Program z QSO tylko w pamięci nie zamyka się bez pytania; zapis do ADIF ma wszystkie QSO.
#[test]
fn v160_7b_a_temporary_log_is_not_closed_without_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = s2_app();
    app.start_held_session(None);
    app.gui.appearance.language = Language::En;
    let ctx = egui::Context::default();
    let (buttons, closes) = close_frame(&ctx, &mut app, true, None);
    assert!(
        closes && buttons.is_empty(),
        "an empty log is not worth a question"
    );

    s17c_insert(&app, "SP1AA").unwrap();
    let mut other = QsoRecord::new("SP2BB", "20m", "CW");
    other.journal_id = Some("DX".to_string());
    app.services
        .db
        .write_blocking(move |db| {
            db.create_journal(&Journal {
                id: "DX".into(),
                name: "DX".into(),
                ..Default::default()
            })?;
            db.insert_qso(&other)
        })
        .unwrap();
    let (buttons, closes) = close_frame(&ctx, &mut app, true, None);
    assert!(!closes);
    assert_eq!(
        buttons,
        ["Cancel", "Close without saving", "Save to ADIF and close"]
    );

    let file = dir.path().join("saved.adi");
    app.save_temporary_log(file.clone());
    let begun = Instant::now();
    // Każda klatka jest sprawdzana: zapis może skończyć się w dowolnej.
    let mut closed = || {
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.ask_about_temporary_log(ui.ctx());
        });
        let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
        commands.contains(&egui::ViewportCommand::Close)
    };
    while !closed() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(
        saved.contains("SP1AA") && saved.contains("SP2BB"),
        "{saved}"
    );
    assert!(close_frame(&ctx, &mut app, true, None).1);
}

/// Operator może zamknąć program bez zapisu albo wrócić do pracy.
#[test]
fn v160_7b_the_operator_decides_about_a_temporary_log() {
    let mut app = s2_app();
    app.start_held_session(None);
    app.gui.appearance.language = Language::En;
    s17c_insert(&app, "SP1AA").unwrap();
    let ctx = egui::Context::default();
    assert!(!close_frame(&ctx, &mut app, true, None).1);
    let (buttons, closes) = close_frame(&ctx, &mut app, false, Some("Cancel"));
    assert!(!closes && buttons.is_empty(), "{buttons:?}");
    assert!(!close_frame(&ctx, &mut app, true, None).1);
    assert!(close_frame(&ctx, &mut app, false, Some("Close without saving")).1);
    assert!(close_frame(&ctx, &mut app, true, None).1);
}
