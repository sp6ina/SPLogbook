// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ustawienia i stan FLDigi oraz okno pytań o pola formularza.

use crate::core::i18n::{Language, Msg, key, tr};
use crate::digital::fldigi::FldigiError;
use crate::digital::fldigi_link::FldigiTrx;
use crate::gui::app::SpLogApp;
use crate::gui::state::fldigi::FldigiState;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Stan połączenia jednym zdaniem.
pub(crate) fn status_text(state: &FldigiState, lang: Language) -> String {
    let reading = &state.reading;
    let unknown = || tr(key::JS8_UNKNOWN, lang).to_string();
    if state.reader.is_none() {
        return tr(key::FLDIGI_READ_OFF, lang).to_string();
    }
    if !reading.connected {
        return match &reading.problem {
            None => tr(key::FLDIGI_CONNECTING, lang).to_string(),
            Some(FldigiError::ConnectionRefused | FldigiError::Timeout) => {
                tr(key::FLDIGI_NO_ANSWER, lang).to_string()
            }
            Some(problem) => Msg::new(key::SYNC_FLDIGI_ERROR)
                .arg("err", problem)
                .text(lang),
        };
    }
    let trx = match reading.trx {
        Some(FldigiTrx::Receiving) => tr(key::FLDIGI_RECEIVES, lang).to_string(),
        Some(FldigiTrx::Transmitting) => tr(key::FLDIGI_TRANSMITS, lang).to_string(),
        Some(FldigiTrx::Tuning) => tr(key::FLDIGI_TUNES, lang).to_string(),
        None => unknown(),
    };
    let frequency = reading
        .frequency_hz
        .map_or_else(unknown, |hz| format!("{:.3} MHz", hz as f64 / 1e6));
    Msg::new(key::FLDIGI_STATUS)
        .arg("version", reading.version.as_deref().unwrap_or("?"))
        .arg("freq", frequency)
        .arg("mode", reading.mode.clone().unwrap_or_else(unknown))
        .arg("trx", trx)
        .text(lang)
}

/// Przełączniki, port i stan w ustawieniach FLDigi.
pub(crate) fn settings(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let before = app.config.fldigi.clone();
    let settings = &mut app.config.fldigi;
    ui.checkbox(&mut settings.read, tr(key::FLDIGI_READ, lang));
    ui.checkbox(&mut settings.log, tr(key::FLDIGI_LOG, lang));
    let mut port_done = true;
    ui.add_enabled_ui(settings.log, |ui| {
        ui.horizontal(|ui| {
            let label = ui.label(tr(key::FLDIGI_LOG_PORT, lang));
            let port = egui::DragValue::new(&mut settings.log_port).range(1..=65_535);
            let port = ui.add(port).labelled_by(label.id);
            port_done = !port.has_focus() && !port.dragged();
        });
    });
    ui.label(egui::RichText::new(tr(key::FLDIGI_LOG_HINT, lang)).small());
    // Port zmieniany z klawiatury albo przeciąganiem zaczyna działać dopiero po skończeniu.
    let settings = &app.config.fldigi;
    let switched = (settings.read, settings.log) != (before.read, before.log);
    let tried = app.digital.fldigi.log_port;
    let moved = port_done && tried.is_some_and(|port| port != settings.log_port);
    if switched || moved {
        app.save_station_config();
        app.restart_fldigi();
    }
    ui.label(status_text(&app.digital.fldigi, lang));
    let state = &app.digital.fldigi;
    if let Some(problem) = &state.log_problem {
        let text = Msg::new(key::FLDIGI_LOG_PROBLEM)
            .arg("port", app.config.fldigi.log_port)
            .arg("e", problem);
        ui.colored_label(palette.danger, text.text(lang));
    } else if let Some(log) = &state.log {
        let text = Msg::new(key::FLDIGI_LOG_WAITS).arg("address", log.address);
        ui.label(text.text(lang));
    }
    fetch_button(app, ui);
}

/// „Pobierz do formularza”; bez połączenia nieczynny.
pub(crate) fn fetch_button(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let connected = app.digital.fldigi.reading.connected;
    let button = egui::Button::new(tr(key::FLDIGI_FETCH, lang));
    let response = ui
        .add_enabled(connected, button)
        .on_hover_text(tr(key::FLDIGI_FETCH_HINT, lang))
        .on_disabled_hover_text(tr(key::FLDIGI_NOT_CONNECTED, lang));
    if response.clicked() {
        app.fetch_from_fldigi();
    }
}

/// Okno pytań o pola, które operator wypełnił inaczej.
pub(crate) fn render_questions(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(fetch) = app.digital.fldigi.fetch.clone() else {
        return;
    };
    let lang = app.lang();
    let mut answers = Vec::new();
    let mut open = true;
    egui::Window::new(tr(key::FLDIGI_QUESTIONS, lang))
        .id(egui::Id::new("fldigi_questions"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            for (field, value) in &fetch.questions {
                let name = tr(field.name(), lang);
                let text = Msg::new(key::FLDIGI_QUESTION)
                    .arg("field", name)
                    .arg("form", app.form_field(*field))
                    .arg("fldigi", value);
                ui.label(text.text(lang));
                ui.horizontal(|ui| {
                    for (label, replace) in [(key::FLDIGI_REPLACE, true), (key::FLDIGI_KEEP, false)]
                    {
                        let button = ui.button(tr(label, lang));
                        let spoken = format!("{}: {name}", tr(label, lang));
                        if crate::gui::a11y::named(button, &spoken).clicked() {
                            answers.push((*field, replace));
                        }
                    }
                });
            }
        });
    for (field, replace) in answers {
        app.answer_fldigi(field, replace);
    }
    if !open {
        app.digital.fldigi.fetch = None;
    }
}
