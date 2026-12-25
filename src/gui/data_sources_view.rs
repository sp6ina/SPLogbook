// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Źródła danych”: z czym program łączy się w tle, co wysyła i kiedy.

use crate::cloud::psk_reporter::SOFTWARE;
use crate::core::data_sources::DataSource;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::solar_panel::age_text;
use crate::gui::state::SyncTab;
use crate::gui::theme::ThemeExt;
use eframe::egui;

const WINDOW_ID: &str = "data_sources_window";

/// Nazwa wiersza; PSK Reporter ma dwa kierunki.
fn title(source: DataSource, lang: Language) -> String {
    let what = match source {
        DataSource::Noaa => tr(key::DATA_SOURCES_NOAA, lang),
        DataSource::Wwff => tr(key::DATA_SOURCES_WWFF, lang),
        DataSource::Pota | DataSource::Sota => tr(key::DATA_SOURCES_SPOTS, lang),
        DataSource::PskReception => tr(key::DATA_SOURCES_PSK_RECEPTION, lang),
        DataSource::PskSending => tr(key::DATA_SOURCES_PSK_SENDING, lang),
        DataSource::Rbn => tr(key::DATA_SOURCES_RBN, lang),
    };
    format!("{}: {what}", source.label())
}

/// Co wychodzi z komputera, gdy źródło jest włączone.
fn goes_out(app: &SpLogApp, source: DataSource, lang: Language) -> String {
    let call = app.config.station.callsign.trim();
    let call = if call.is_empty() { "—" } else { call };
    match source {
        DataSource::Noaa | DataSource::Wwff | DataSource::Pota => {
            tr(key::DATA_SOURCES_OUT_NOTHING, lang).to_string()
        }
        DataSource::PskReception => Msg::new(key::DATA_SOURCES_OUT_CALL)
            .arg("call", call)
            .text(lang),
        DataSource::PskSending => Msg::new(key::DATA_SOURCES_OUT_QSO)
            .arg("call", call)
            .arg("program", SOFTWARE)
            .text(lang),
        DataSource::Rbn => Msg::new(key::DATA_SOURCES_OUT_CLUSTER)
            .arg("call", call)
            .text(lang),
        DataSource::Sota => tr(key::CLUSTER_AWARD_SOTA_RETIRED, lang).to_string(),
    }
}

pub fn render_data_sources_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.feeds.window {
        return;
    }
    let lang = app.lang();
    let title = tr(key::DATA_SOURCES_TITLE, lang);
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([620.0, 560.0])
        .min_size([420.0, 300.0])
        .resizable(true)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| render_body(app, ui));
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if !open {
        app.feeds.window = false;
    }
    // Wiek i czas do następnego zapytania zmieniają się bez ruchu myszy.
    ctx.request_repaint_after(std::time::Duration::from_secs(30));
}

pub(crate) fn render_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    ui.label(tr(key::DATA_SOURCES_INTRO, lang));
    if ui.button(tr(key::DATA_SOURCES_TURN_OFF, lang)).clicked() {
        app.turn_off_background_queries();
    }
    let note = egui::RichText::new(tr(key::DATA_SOURCES_TURN_OFF_HINT, lang)).small();
    ui.colored_label(palette.text_muted, note);
    let mut changed = false;
    for source in DataSource::ALL {
        ui.separator();
        ui.push_id(source, |ui| changed |= render_source(app, ui, source));
    }
    ui.separator();
    let other = egui::RichText::new(tr(key::DATA_SOURCES_OTHER, lang)).small();
    ui.colored_label(palette.text_muted, other);
    if changed {
        app.save_station_config();
    }
}

fn render_source(app: &mut SpLogApp, ui: &mut egui::Ui, source: DataSource) -> bool {
    let lang = app.lang();
    let palette = ui.palette();
    let state = app.source_state(source);
    let name = title(source, lang);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        if let Some(switch) = source.switch(&mut app.config) {
            changed = ui
                .checkbox(switch, egui::RichText::new(name).strong())
                .changed();
        } else {
            ui.strong(name);
        }
        let (text, color) = if state.on {
            (key::DATA_SOURCES_ON, palette.success)
        } else {
            (key::DATA_SOURCES_OFF, palette.text_muted)
        };
        ui.colored_label(color, tr(text, lang));
        if source == DataSource::PskSending
            && ui.button(tr(key::DATA_SOURCES_OPEN_PSK, lang)).clicked()
        {
            app.online.show_online_sync_window = true;
            app.online.active_tab = SyncTab::PskReporter;
        }
    });
    ui.label(goes_out(app, source, lang));
    if source == DataSource::Sota {
        return changed;
    }
    ui.horizontal_wrapped(|ui| {
        let last = match state.last_success {
            Some(at) => {
                let age = age_text(app.feeds.clock.now().unix - at, lang);
                let name = if source == DataSource::PskSending {
                    key::DATA_SOURCES_LAST_SENT
                } else {
                    key::HEARING_LAST_READ
                };
                Msg::new(name).arg("age", age).text(lang)
            }
            None => tr(key::DATA_SOURCES_NEVER, lang).to_string(),
        };
        ui.label(last);
        if let Some(secs) = state.next_secs {
            let next = Msg::new(key::FEED_NEXT_QUERY).arg("min", secs.div_ceil(60));
            ui.label(next.text(lang));
        }
        if source == DataSource::Rbn && !app.cluster.status_text.is_empty() {
            ui.label(&app.cluster.status_text);
        }
    });
    if let Some(error) = state.error {
        let text = Msg::new(key::DATA_SOURCES_LAST_ERROR).arg("error", error);
        ui.colored_label(palette.warning, text.text(lang));
    }
    changed
}
