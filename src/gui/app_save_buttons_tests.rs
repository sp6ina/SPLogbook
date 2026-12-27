// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Zapisz” i „Zamknij” są widoczne w każdym oknie, także na małym ekranie i przy większym tekście.

use super::*;
use crate::core::i18n::{Key, Language, key, tr};
use crate::core::station::VoiceKeyerMessage;
use crate::gui::journal_manager::JournalForm;

type Draw = fn(&mut SpLogApp, &mut egui::Ui);

struct Case {
    name: &'static str,
    /// Przyciski, bez których okna nie da się bezpiecznie użyć.
    buttons: &'static [Key],
    open: fn(&mut SpLogApp),
    draw: Draw,
}

fn open_journal_form(app: &mut SpLogApp) {
    app.gui.dialogs.journal_dialog.is_open = true;
    let journal = app.active_journal.clone();
    app.gui.dialogs.journal_dialog.form =
        Some(JournalForm::edit(&journal, app.gui.appearance.language));
}

fn open_edited_qso(app: &mut SpLogApp) {
    let mut qso = QsoRecord::new("K0TST", "20m", "CW");
    for n in 0..12 {
        qso.extra_fields.push((format!("APP_TEST_{n}"), "x".into()));
    }
    app.log_view.editing_qso = Some(qso);
}

fn open_voice_keyer(app: &mut SpLogApp) {
    app.voice_keyer.show_window = true;
    app.config.voice_keyer_messages = vec![VoiceKeyerMessage::default(); 8];
}

/// Pytanie o znak starych QSO, policzone w tle jak w programie.
fn open_own_call_question(app: &mut SpLogApp) {
    let prepared = app.services.db.write_blocking(|db| {
        let mut home = db.get_active_journal()?;
        home.station_callsign = "SP6IN".into();
        db.update_journal(&home)?;
        let mut qso = QsoRecord::new("K0TST", "20m", "CW");
        qso.journal_id = Some(home.id);
        db.insert_qso(&qso)
    });
    prepared.unwrap();
    app.find_open_calls("SP6INA");
    app.ask_about_open_call(None);
    let ctx = egui::Context::default();
    let start = std::time::Instant::now();
    while app.open_question().is_none() {
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        app.poll_open_calls(&ctx);
        assert!(start.elapsed().as_secs() < 20, "own calls: busy");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

const CASES: &[Case] = &[
    Case {
        name: "own call question",
        buttons: &[key::OPEN_CALL_LATER, key::OPEN_CALL_LOOK],
        open: open_own_call_question,
        draw: |app, ui| app.render_open_call(ui.ctx()),
    },
    Case {
        name: "journals",
        buttons: &[key::BTN_SAVE_ITEM, key::BTN_CANCEL, key::BTN_CLOSE],
        open: open_journal_form,
        draw: |app, ui| app.render_journal_manager(ui.ctx()),
    },
    Case {
        name: "edited QSO",
        buttons: &[key::BTN_SAVE_ITEM, key::BTN_CANCEL],
        open: open_edited_qso,
        draw: |app, ui| crate::gui::logbook_table::render_edit_qso_dialog(app, ui.ctx()),
    },
    Case {
        name: "voice keyer",
        buttons: &[key::VOICE_STOP_LOOP, key::VOICE_SAVE_SETTINGS],
        open: open_voice_keyer,
        draw: |app, ui| crate::gui::voice_keyer::render_voice_keyer_window(app, ui.ctx()),
    },
    Case {
        name: "station profiles",
        buttons: &[key::BTN_SAVE_ITEM, key::BTN_CLOSE],
        open: |app| app.gui.windows.show_station_profiles_window = true,
        draw: |app, ui| crate::gui::station_profiles::render_station_profiles_window(app, ui.ctx()),
    },
    Case {
        name: "multi-op",
        buttons: &[key::BTN_SAVE, key::BTN_CLOSE],
        open: |app| app.gui.windows.show_multi_op_window = true,
        draw: |app, ui| crate::gui::multi_op_window::render_multi_op_window(app, ui.ctx()),
    },
    Case {
        name: "online sync",
        buttons: &[key::BTN_SAVE, key::BTN_CLOSE],
        open: |app| app.online.show_online_sync_window = true,
        draw: |app, ui| crate::gui::online_sync::render_online_sync_window(app, ui.ctx()),
    },
    Case {
        name: "log columns",
        buttons: &[key::BTN_SAVE_ITEM, key::BTN_CLOSE],
        open: |app| app.gui.windows.show_column_settings = true,
        draw: |app, ui| crate::gui::logbook_table::render_column_settings(app, ui.ctx()),
    },
    Case {
        name: "own contest",
        buttons: &[key::BTN_SAVE_ITEM],
        open: |app| app.contest.show_custom_editor = true,
        draw: |app, ui| crate::gui::contest::render_custom_contest_editor(app, ui.ctx()),
    },
];

/// Czy cały napis przycisku mieści się na ekranie i w swoim obszarze rysowania.
fn is_visible(shapes: &[egui::epaint::ClippedShape], screen: egui::Rect, label: &str) -> bool {
    shapes.iter().any(|clipped| match &clipped.shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            let place = text.galley.rect.translate(text.pos.to_vec2());
            screen.intersect(clipped.clip_rect).contains_rect(place)
        }
        _ => false,
    })
}

/// Ekrany w punktach: 1024×600, 1366×768 przy tekście 150% i 1920×1080.
const SCREENS: [[f32; 2]; 3] = [[1024.0, 600.0], [910.0, 512.0], [1920.0, 1080.0]];

#[tokio::test]
async fn v160_5b_the_save_button_is_visible_in_every_window() {
    let mut hidden = Vec::new();
    for case in CASES {
        for [width, height] in SCREENS {
            for lang in Language::ALL {
                let mut app = qso_form_test_app();
                app.gui.appearance.language = lang;
                (case.open)(&mut app);
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
                let ctx = egui::Context::default();
                let mut shapes = Vec::new();
                for _ in 0..6 {
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| (case.draw)(&mut app, ui));
                    output.textures_delta.clear();
                    shapes = output.shapes;
                }
                for button in case.buttons {
                    if !is_visible(&shapes, screen, tr(*button, lang)) {
                        hidden.push(format!(
                            "{} {width}x{height} {lang:?} {button:?}",
                            case.name
                        ));
                    }
                }
            }
        }
    }
    assert!(hidden.is_empty(), "{}", hidden.join("\n"));
}
