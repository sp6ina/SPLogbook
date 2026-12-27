// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Import ADIF w tle (`F-MED-24`): okno działa dalej, a zapis QSO nie czeka na koniec.

use super::*;
use crate::core::database::Journal;
use crate::core::i18n::{Language, key, tr};
use crate::core::ingest::IMPORT_CHUNK;
use crate::core::ingest::adif_file::{AdifSource, ImportMarker, ImportStage};
use crate::gui::a11y::audit::A11yTree;

const SETTLE: std::time::Duration = std::time::Duration::from_secs(60);
const CHUNKS: usize = 6;

fn start(dir: &std::path::Path) -> SpLogApp {
    let mut app = file_backed_app(dir);
    app.paths.config_file_path = dir.join("station_config.json");
    app.gui.appearance.language = Language::En;
    assert!(app.settle_log(SETTLE));
    app
}

fn file_with(dir: &std::path::Path, count: usize) -> AdifSource {
    let qsos: Vec<QsoRecord> = (0..count)
        .map(|n| {
            let mut qso = QsoRecord::new(format!("DL{}AA{n}", n % 10), "20m", "CW");
            qso.qso_date = format!("202501{:02}", 1 + n / 1440 % 28);
            qso.time_on = format!("{:02}{:02}00", n / 60 % 24, n % 60);
            qso
        })
        .collect();
    let path = dir.join("duzy.adi");
    std::fs::write(&path, crate::core::adif::export_adif(&qsos)).unwrap();
    AdifSource::File(path)
}

fn frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<egui::Event>) -> A11yTree {
    ctx.enable_accesskit();
    let size = egui::vec2(1600.0, 1000.0);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| app.render_main_ui(ui));
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

fn stored(app: &SpLogApp, journal: &str) -> Vec<QsoRecord> {
    let db = app.services.log_db.lock().unwrap();
    db.get_all_qsos_for_journal_with_extras(journal).unwrap()
}

/// Rysuje klatki, aż `done`; zwraca ich liczbę.
fn frames_until(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    done: impl Fn(&SpLogApp) -> bool,
) -> usize {
    let deadline = std::time::Instant::now() + SETTLE;
    let mut frames = 0;
    while !done(app) {
        let _ = frame(ctx, app, Vec::new());
        frames += 1;
        assert!(std::time::Instant::now() < deadline, "the import goes on");
    }
    frames
}

fn storing(app: &SpLogApp) -> bool {
    let stage = app.runtime.adif_import.stage();
    matches!(stage, Some(ImportStage::Storing { stored, .. }) if stored > 0)
}

#[test]
fn v160_4b_the_window_and_the_form_work_during_an_import() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let ctx = egui::Context::default();
    let source = file_with(dir.path(), CHUNKS * IMPORT_CHUNK);
    app.start_adif_import(source.clone());
    frames_until(&ctx, &mut app, storing);

    app.start_adif_import(source);
    let toasts = format!("{:?}", app.gui.chrome.toasts);
    assert!(
        toasts.contains(tr(key::IMPORT_ALREADY_RUNNING, Language::En)),
        "{toasts}"
    );

    ready_to_save(&mut app, "SP9FORM");
    app.save_qso();
    assert_eq!(app.entry.callsign, "", "the QSO is saved");
    // Drugi dziennik w trakcie: reszta idzie do tego, w którym kliknięto import.
    let other = Journal {
        id: "TEREN".to_string(),
        name: "Teren".to_string(),
        is_default: false,
        ..Journal::default()
    };
    app.services
        .log_db
        .lock()
        .unwrap()
        .create_journal(&other)
        .unwrap();
    app.switch_active_journal(other);
    assert!(app.runtime.adif_import.is_running(), "still importing");

    let frames = frames_until(&ctx, &mut app, |app| !app.runtime.adif_import.is_running());
    assert!(frames > 1, "{frames}");
    let home = stored(&app, "DEFAULT");
    assert_eq!(home.len(), CHUNKS * IMPORT_CHUNK + 1);
    assert_eq!(stored(&app, "TEREN").len(), 0);
    let form = home.iter().find(|q| q.callsign == "SP9FORM").unwrap().id;
    assert!(home.iter().any(|q| q.id > form), "saved between two chunks");
    let status = app.gui.chrome.status_message.clone().unwrap();
    assert!(
        status.contains(&(CHUNKS * IMPORT_CHUNK).to_string()),
        "{status}"
    );
    assert!(status.contains("duzy.adi"), "{status}");
    // Import skończył się w innym dzienniku niż aktywny: nazwa w języku programu (`6.1`).
    assert!(status.contains("Main log"), "{status}");
}

#[test]
fn v160_4b_the_stop_button_ends_the_import_with_an_exact_count() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let ctx = egui::Context::default();
    app.start_adif_import(file_with(dir.path(), CHUNKS * IMPORT_CHUNK));
    frames_until(&ctx, &mut app, storing);
    let stop = tr(key::IMPORT_STOP, Language::En);
    let events = frame(&ctx, &mut app, Vec::new()).click_events(stop);
    let _ = frame(&ctx, &mut app, events);
    frames_until(&ctx, &mut app, |app| !app.runtime.adif_import.is_running());
    let count = stored(&app, "DEFAULT").len();
    assert!(count < CHUNKS * IMPORT_CHUNK, "{count}");
    let status = app.gui.chrome.status_message.clone().unwrap();
    let expected = format!("{count} of {}", CHUNKS * IMPORT_CHUNK);
    assert!(status.contains(&expected), "{status}");
}

#[test]
fn v160_4b_an_import_cut_by_closing_is_reported_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    app.watch_interrupted_imports(dir.path());
    let ctx = egui::Context::default();
    app.start_adif_import(file_with(dir.path(), CHUNKS * IMPORT_CHUNK));
    frames_until(&ctx, &mut app, storing);
    app.stop_adif_import();
    let count = stored(&app, "DEFAULT").len();
    drop(app);

    let mut app = start(dir.path());
    app.watch_interrupted_imports(dir.path());
    let marker = dir.path().join("adif_import.json");
    let left = ImportMarker::load(&marker).unwrap();
    assert_eq!((left.stored, left.total), (count, CHUNKS * IMPORT_CHUNK));
    let _ = frame(&ctx, &mut app, Vec::new());
    let texts = frame(&ctx, &mut app, Vec::new()).label_texts().join("\n");
    assert!(
        texts.contains(&format!("{count} of {}", left.total)),
        "{texts}"
    );
    let ok = tr(key::IMPORT_INTERRUPTED_OK, Language::En);
    let events = frame(&ctx, &mut app, Vec::new()).click_events(ok);
    let _ = frame(&ctx, &mut app, events);
    assert_eq!(app.runtime.adif_import.interrupted, None);
    assert!(!marker.exists());
}

#[test]
fn v160_4b_a_backup_is_not_restored_during_an_import() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let ctx = egui::Context::default();
    app.start_adif_import(file_with(dir.path(), CHUNKS * IMPORT_CHUNK));
    frames_until(&ctx, &mut app, storing);
    app.restore_from_backup(&dir.path().join("kopia.db"));
    let toasts = format!("{:?}", app.gui.chrome.toasts);
    let expected = tr(key::BACKUP_RESTORE_IMPORT_RUNNING, Language::En);
    assert!(toasts.contains(expected), "{toasts}");
    assert!(app.with_log_slot(|_| ()).is_err());
    app.runtime.adif_import.cancel();
    frames_until(&ctx, &mut app, |app| !app.runtime.adif_import.is_running());
}
