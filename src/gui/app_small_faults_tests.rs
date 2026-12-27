// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Drobne usterki okien z audytu (`F-LOW-13`, `F-LOW-14`, `R3-LOW-05`, `R3-LOW-09`).

use super::*;
use crate::core::i18n::{Language, key, tr};
use crate::gui::state::ToastSeverity;
use crate::media::audio_recorder::AudioRecorderError;
use std::path::PathBuf;

fn call_has_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(egui::Id::new("qso_entry_callsign")))
}

fn enter() -> Vec<egui::Event> {
    vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)]
}

#[tokio::test]
async fn v160_5b_every_entry_to_the_mini_hud_puts_the_cursor_in_the_callsign_field() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| app.render_main_ui(ui);
    for entry in 1..=2 {
        app.config.compact_hud_mode = true;
        for _ in 0..3 {
            s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        }
        assert!(call_has_focus(&ctx), "entry {entry}");

        app.config.compact_hud_mode = false;
        s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        app.entry.focus_callsign_requested = false;
        ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("qso_entry_callsign")));
        s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        assert!(!call_has_focus(&ctx), "after entry {entry}");
    }
}

#[test]
fn v160_5b_a_refused_qso_keeps_its_recording_for_the_next_attempt() {
    let mut app = qso_form_test_app();
    let saved = |app: &SpLogApp, call: &str| {
        let call = call.to_string();
        let rows = app
            .services
            .db
            .read_blocking(LogDatabase::get_all_qsos)
            .unwrap();
        rows.into_iter()
            .find(|q| q.callsign == call)
            .and_then(|q| q.audio_file)
    };
    let finished = || {
        Some(Ok::<PathBuf, AudioRecorderError>(PathBuf::from(
            "rec/first.wav",
        )))
    };

    ready_to_save(&mut app, "SP9REC");
    app.save_qso_recorded(|_| None);
    assert_eq!(saved(&app, "SP9REC"), None);

    // Duplikat: nagranie zostaje i trafia do poprawionego QSO.
    ready_to_save(&mut app, "SP9REC");
    app.save_qso_recorded(|_| finished());
    assert_eq!(app.entry.callsign, "SP9REC", "refused");
    app.entry.callsign = "SP9RED".to_string();
    app.save_qso_recorded(|_| None);
    assert_eq!(saved(&app, "SP9RED").as_deref(), Some("rec/first.wav"));

    // Zapisane nagranie nie przechodzi na kolejną łączność, porzucone też nie.
    ready_to_save(&mut app, "SP9REE");
    app.save_qso_recorded(|_| None);
    assert_eq!(saved(&app, "SP9REE"), None);
    ready_to_save(&mut app, "SP9REE");
    app.save_qso_recorded(|_| finished());
    app.wipe_qso_form();
    ready_to_save(&mut app, "SP9REF");
    app.save_qso_recorded(|_| None);
    assert_eq!(saved(&app, "SP9REF"), None);

    // Nieudane nagranie jest widoczne, a QSO i tak się zapisuje.
    ready_to_save(&mut app, "SP9REG");
    app.save_qso_recorded(|_| Some(Err(AudioRecorderError::NotRecording)));
    let toasts: Vec<_> = app.gui.chrome.toasts.iter().map(|t| t.severity).collect();
    assert!(toasts.contains(&ToastSeverity::Error), "{toasts:?}");
    assert_eq!(app.entry.callsign, "", "saved");
}

#[test]
fn v160_5b_a_recording_that_cannot_be_played_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = qso_form_test_app();
    let missing = dir.path().join("missing.wav");
    crate::gui::log_grid::play_recording(&mut app, &missing.to_string_lossy());
    let toast = app.gui.chrome.toasts.latest().map(|t| t.severity);
    assert_eq!(toast, Some(ToastSeverity::Error));
}

#[test]
fn v160_5b_the_duplicate_frame_stays_on_the_callsign_field() {
    fn frames(shape: &egui::Shape, color: egui::Color32, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Rect(r) if r.stroke.color == color && r.stroke.width == 2.0 => {
                out.push(r.rect);
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| frames(s, color, out)),
            _ => {}
        }
    }
    let mut app = qso_form_test_app();
    app.open_tile(crate::gui::state::Tile::Contest);
    app.contest.name = "Etap2 Test Contest".to_string();
    ready_to_save(&mut app, "SP9DUP");
    let mut worked = QsoRecord::new("SP9DUP", &app.entry.band, &app.entry.mode);
    worked.id = Some(1);
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.contest.cache.session_qsos = vec![worked.clone()];
        crate::gui::contest::render_contest_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    let dupe = {
        use crate::gui::theme::ThemeExt as _;
        ctx.palette().dupe
    };
    let mut found = Vec::new();
    for shape in &shapes {
        frames(&shape.shape, dupe, &mut found);
    }
    assert_eq!(found.len(), 1, "{found:?}");
}

/// Zapytanie widoku zawodzi: opis i „Ponów”, bez wierszy poprzedniego filtra i bez wiecznego
/// ładowania; po usunięciu przyczyny „Ponów” przywraca listę.
#[test]
fn v160_5b_a_failed_log_query_shows_the_reason_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    app.gui.appearance.language = Language::En;
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.log_view_total(), 5);
    let rename = |app: &SpLogApp, from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        app.services
            .db
            .write_blocking(move |db| db.execute_batch_for_test(&sql))
            .unwrap();
    };
    rename(&app, "qso_records", "hidden_records");
    // Krótszy niż trzy znaki tekst jest szukany w samej tabeli QSO.
    app.log_view.search_query = "T3".to_string();
    assert!(app.settle_log(SETTLE));
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.poll_log_pipeline();
        crate::gui::logbook_table::render_logbook_body(app, ui);
    };
    let retry = tr(key::COMMON_RETRY, Language::En);
    let texts = b10_texts_until(&mut app, retry, &mut draw);
    assert!(texts.contains("qso_records"), "the reason: {texts}");
    assert_eq!(app.log_view_total(), 0, "no rows of another filter");
    assert_ne!(
        app.startup_status(),
        crate::gui::state::StartupStatus::LoadingLog
    );

    rename(&app, "hidden_records", "qso_records");
    let ctx = egui::Context::default();
    s17g_click_text(&ctx, &mut app, retry, 0, &mut draw);
    assert!(app.settle_log(SETTLE));
    assert!(app.log.view_error.is_none());
    assert_eq!(app.log_view_total(), 1);
}

/// Po błędzie katalog pobiera się tylko na polecenie. Test nie ma środowiska `tokio`, więc każda
/// próba pobrania kończy się paniką.
#[test]
fn v160_5b_a_failed_catalog_is_not_fetched_again_by_itself() {
    let mut app = qso_form_test_app();
    app.marketplace.show_window = true;
    app.marketplace.error = Some("503".to_string());
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        let ctx = ui.ctx().clone();
        crate::gui::marketplace::render_marketplace(app, &ctx);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(v141_frame_texts(&shapes).contains("503"));
    assert!(!app.marketplace.loading);
}

#[test]
fn v160_5b_a_renamed_desktop_profile_has_a_clean_short_name() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.gui.windows.show_workspace_profiles_window = true;
    let profile = crate::gui::workspace_profiles::capture_profile(&app, "Before");
    app.config.workspace_profiles = vec![profile];
    let ctx = egui::Context::default();
    let long = "x".repeat(200);
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("workspace_rename_idx"), Some(0usize));
        d.insert_temp(
            egui::Id::new("workspace_rename_text"),
            format!(" \u{7}A\nB\u{1b}{long}"),
        );
    });
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        let ctx = ui.ctx().clone();
        crate::gui::workspace_profiles::render_workspace_profiles_window(app, &ctx);
    };
    let apply = tr(key::WORKSPACE_PAGE_RENAME_APPLY, Language::En);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, apply, 0, &mut draw);
    let name = &app.config.workspace_profiles[0].name;
    assert_eq!(*name, format!("AB{}", "x".repeat(62)));
}

/// `R3-LOW-05`: `Enter` zapasowy nie działa za oknem modalnym, które nie przejęło fokusu.
#[tokio::test]
async fn v160_5b_enter_behind_a_modal_does_not_tune_or_send() {
    let mut app = qso_form_test_app();
    app.cat.set_known_frequency(14_074_000);
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::vfo_panel::render_vfo_body(app, ui);
    };
    let field = egui::Id::new("vfo_freq_khz_input");
    for (modal, expected) in [(true, 14_074_000), (false, 7_030_000)] {
        s17g_warm_up(&ctx, &mut app, &mut draw);
        ctx.memory_mut(|m| m.request_focus(field));
        s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        ctx.data_mut(|d| d.insert_temp(field, "7030".to_string()));
        app.log_view.confirm_bulk_delete = modal;
        s17g_frame(&ctx, &mut app, enter(), &mut draw);
        app.log_view.confirm_bulk_delete = false;
        assert_eq!(app.cat.rig_state.frequency_hz, expected, "modal={modal}");
    }

    for (modal, left) in [(true, "TEST"), (false, "")] {
        let mut terminal = crate::gui::cw_terminal::CwTerminalDialog {
            is_open: true,
            ..Default::default()
        };
        terminal.input_text = "TEST".to_string();
        let mut keyer = app.config.cw.keyer.clone();
        let ctx = egui::Context::default();
        let field = egui::Id::new("cw_text_input");
        let mut sent = 0;
        for events in [Vec::new(), Vec::new(), enter()] {
            ctx.memory_mut(|m| m.request_focus(field));
            let mut output = ctx.run_ui(s17g_input(events), |ui| {
                let actions =
                    terminal.render(&ui.ctx().clone(), &mut keyer, &[], Language::En, modal);
                sent += actions.len();
            });
            output.textures_delta.clear();
        }
        assert_eq!(terminal.input_text, left, "modal={modal}");
        assert_eq!(sent, usize::from(!modal), "modal={modal}");
    }
}

/// `R3-LOW-09`: krok w dół poniżej 100 kHz nie podnosi częstotliwości.
#[tokio::test]
async fn v160_5b_a_step_below_100_khz_goes_down() {
    let mut app = qso_form_test_app();
    app.cat.set_known_frequency(60_000);
    app.step_vfo(-1_000);
    assert_eq!(app.cat.rig_state.frequency_hz, 59_000);
    app.step_vfo(-1_000_000);
    assert_eq!(app.cat.rig_state.frequency_hz, 1_000);
    app.cat.set_known_frequency(136_000);
    app.step_vfo(-100_000);
    assert_eq!(app.cat.rig_state.frequency_hz, 100_000);
}

/// Podpisy pól w oknie edycji QSO: bez podwójnego dwukropka i bez powtórzonego słowa.
#[test]
fn v160_5b_the_edit_window_repeats_no_word_in_its_labels() {
    for lang in Language::ALL {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        app.log_view.editing_qso = Some(QsoRecord::new("K0TST", "20m", "CW"));
        let ctx = egui::Context::default();
        let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
            crate::gui::logbook_table::render_edit_qso_dialog(app, ui.ctx());
        };
        let mut texts = Vec::new();
        for _ in 0..4 {
            texts.clear();
            for shape in &s17g_frame(&ctx, &mut app, Vec::new(), &mut draw) {
                collect_text_shapes(&shape.shape, &mut texts);
            }
        }
        let labels: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
        for own in ["LoTW", "eQSL"] {
            assert!(labels.iter().any(|label| label.starts_with(own)), "{own}");
        }
        for label in labels {
            let words: Vec<&str> = label.split_whitespace().collect();
            let twice = words.windows(2).any(|pair| pair[0] == pair[1]);
            assert!(!label.contains("::") && !twice, "{lang:?}: {label}");
        }
    }
}
