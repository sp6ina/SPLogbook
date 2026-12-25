// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zakładka PSK Reporter: kto słyszy stację operatora.

use crate::cloud::psk_reporter::query_call;
use crate::core::geo::distance_text;
use crate::core::hearing::{BandSummary, HeardColumn, HeardRow, HeardView};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::solar_panel::age_text;
use crate::gui::theme::ThemeExt;
use eframe::egui;

const COLUMNS: [(HeardColumn, f32); 9] = [
    (HeardColumn::Receiver, 110.0),
    (HeardColumn::Country, 120.0),
    (HeardColumn::Distance, 75.0),
    (HeardColumn::Azimuth, 65.0),
    (HeardColumn::Band, 60.0),
    (HeardColumn::Mode, 60.0),
    (HeardColumn::Snr, 60.0),
    (HeardColumn::Time, 95.0),
    (HeardColumn::Source, 95.0),
];

fn column_name(column: HeardColumn, lang: Language) -> &'static str {
    match column {
        HeardColumn::Receiver => tr(key::HEARING_RECEIVER, lang),
        HeardColumn::Country => tr(key::GEO_COUNTRY, lang),
        HeardColumn::Distance => tr(key::WSPR_COL_DISTANCE, lang),
        HeardColumn::Azimuth => tr(key::WSPR_COL_AZIMUTH, lang),
        HeardColumn::Band => tr(key::QSO_BAND, lang),
        HeardColumn::Mode => tr(key::QSO_MODE, lang),
        HeardColumn::Snr => "SNR",
        HeardColumn::Time => tr(key::HEARING_AGE, lang),
        HeardColumn::Source => tr(key::HEARING_SOURCE, lang),
    }
}

fn cell_text(row: &HeardRow, column: HeardColumn, now: i64, unit: &str, lang: Language) -> String {
    let empty = || "—".to_string();
    match column {
        HeardColumn::Receiver => row.heard.receiver.clone(),
        HeardColumn::Country if row.country.is_empty() => empty(),
        HeardColumn::Country => row.country.clone(),
        HeardColumn::Distance => row
            .distance_km
            .map_or_else(empty, |km| distance_text(km, unit)),
        HeardColumn::Azimuth => row
            .azimuth_deg
            .map_or_else(empty, |deg| format!("{deg:.0}°")),
        HeardColumn::Band if row.band.is_empty() => empty(),
        HeardColumn::Band => row.band.to_string(),
        HeardColumn::Mode if row.heard.mode.is_empty() => empty(),
        HeardColumn::Mode => row.heard.mode.clone(),
        HeardColumn::Snr => (row.heard.snr_db).map_or_else(empty, |snr| format!("{snr} dB")),
        HeardColumn::Time => age_text(now - row.heard.at, lang),
        HeardColumn::Source => row.heard.source.label().to_string(),
    }
}

/// Jedno pasmo podsumowania.
fn band_text(band: &BandSummary, unit: &str, lang: Language) -> String {
    let line = match &band.farthest {
        Some((call, km)) => Msg::new(key::HEARING_BAND_LINE)
            .arg("call", call)
            .arg("distance", distance_text(*km, unit)),
        None => Msg::new(key::HEARING_BAND_LINE_NO_DISTANCE),
    };
    line.arg("band", band.band)
        .arg("receivers", band.receivers)
        .arg("countries", band.countries)
        .text(lang)
}

/// Zwraca `true`, gdy operator zmienił ustawienie.
pub(crate) fn render(app: &mut SpLogApp, ui: &mut egui::Ui) -> bool {
    let lang = app.gui.appearance.language;
    let changed = render_query(app, ui);
    ui.separator();
    app.refresh_hearing_rows();
    if app.hearing.rows.is_empty() {
        ui.colored_label(ui.palette().text_muted, tr(key::HEARING_EMPTY, lang));
        return changed;
    }
    for band in &app.hearing.bands {
        ui.label(band_text(band, &app.config.distance_unit, lang));
    }
    render_filters(app, ui);
    app.refresh_hearing_rows();
    render_table(app, ui);
    let hint = egui::RichText::new(tr(key::HEARING_SNR_HINT, lang)).small();
    ui.colored_label(ui.palette().text_muted, hint);
    changed
}

/// Przełącznik odbioru, co wychodzi na zewnątrz i „Sprawdź teraz”.
fn render_query(app: &mut SpLogApp, ui: &mut egui::Ui) -> bool {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let enabled = &mut app.config.data_sources.psk_reception;
    let changed = ui
        .checkbox(enabled, tr(key::HEARING_SWITCH, lang))
        .changed();
    let call = query_call(&app.config.station.callsign);
    let shown = call.as_deref().unwrap_or("—");
    let hint = Msg::new(key::HEARING_SWITCH_HINT).arg("call", shown);
    ui.colored_label(
        palette.text_muted,
        egui::RichText::new(hint.text(lang)).small(),
    );
    if !app.config.data_sources.psk_reception {
        return changed;
    }
    if call.is_none() {
        ui.colored_label(palette.warning, tr(key::HEARING_NO_CALL, lang));
        return changed;
    }
    let status = app.psk_query_status();
    ui.horizontal_wrapped(|ui| {
        let ready = status.wait_secs == 0 && !status.in_flight;
        let button = egui::Button::new(tr(key::HEARING_CHECK_NOW, lang));
        if ui.add_enabled(ready, button).clicked() {
            app.hearing.checks += 1;
        }
        if status.in_flight {
            ui.spinner();
        } else if !ready {
            let minutes = status.wait_secs.div_ceil(60);
            ui.label(
                Msg::new(key::FEED_NEXT_QUERY)
                    .arg("min", minutes)
                    .text(lang),
            );
            // Przycisk ma wrócić sam, także bez ruchu myszy.
            let next = std::time::Duration::from_secs(status.wait_secs.min(30));
            ui.ctx().request_repaint_after(next);
        }
        if let Some(at) = status.last_success {
            let age = age_text(app.feeds.clock.now().unix - at, lang);
            ui.label(Msg::new(key::HEARING_LAST_READ).arg("age", age).text(lang));
        }
    });
    if let Some(error) = &app.hearing.error {
        ui.colored_label(
            palette.danger,
            format!("PSK Reporter: {}", error.msg().text(lang)),
        );
    }
    changed
}

fn render_filters(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let state = &mut app.hearing;
    let bands: Vec<&str> = state.bands.iter().map(|band| band.band).collect();
    let modes: Vec<&str> = state.modes.iter().map(String::as_str).collect();
    let HeardView { band, mode, .. } = &mut state.view;
    ui.horizontal_wrapped(|ui| {
        filter(ui, tr(key::QSO_BAND, lang), band, &bands, lang);
        filter(ui, tr(key::QSO_MODE, lang), mode, &modes, lang);
        let count = Msg::new(key::HEARING_COUNT).arg("n", state.picked.len());
        ui.label(count.text(lang));
    });
}

fn filter(
    ui: &mut egui::Ui,
    name: &str,
    chosen: &mut Option<String>,
    values: &[&str],
    lang: Language,
) {
    let label = ui.label(name);
    let all = tr(key::HEARING_ALL, lang);
    let combo = egui::ComboBox::from_id_salt(("hearing_filter", name))
        .selected_text(chosen.as_deref().unwrap_or(all))
        .show_ui(ui, |ui| {
            ui.selectable_value(chosen, None, all);
            for value in values {
                ui.selectable_value(chosen, Some((*value).to_string()), *value);
            }
        });
    a11y::labelled(combo.response, &label);
}

fn render_table(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let now = app.feeds.clock.now().unix;
    let unit = &app.config.distance_unit;
    let state = &mut app.hearing;
    let height = ui.spacing().interact_size.y;
    let cell = |ui: &mut egui::Ui, width: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
        let size = egui::vec2(width, height);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            add(ui);
        });
    };
    egui::ScrollArea::both()
        .id_salt("hearing_table")
        .max_height(260.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, state.picked.len() + 1, |ui, shown| {
            for line in shown {
                ui.horizontal(|ui| {
                    // Wiersz 0 to nagłówek z sortowaniem.
                    let Some(index) = line.checked_sub(1) else {
                        for (column, width) in COLUMNS {
                            cell(ui, width, &mut |ui| {
                                header(ui, &mut state.view, column, lang);
                            });
                        }
                        return;
                    };
                    let row = state.picked.get(index).and_then(|&i| state.rows.get(i));
                    let Some(row) = row else { return };
                    for (column, width) in COLUMNS {
                        let text = cell_text(row, column, now, unit, lang);
                        cell(ui, width, &mut |ui| {
                            ui.add(egui::Label::new(text.as_str()).truncate());
                        });
                    }
                });
            }
        });
}

fn header(ui: &mut egui::Ui, view: &mut HeardView, column: HeardColumn, lang: Language) {
    let arrow = match (view.column == column, view.ascending) {
        (false, _) => "",
        (true, true) => " ▲",
        (true, false) => " ▼",
    };
    let text = format!("{}{arrow}", column_name(column, lang));
    let button = egui::Button::new(egui::RichText::new(text).strong()).frame(false);
    if ui.add(button).clicked() {
        view.ascending = view.column == column && !view.ascending;
        view.column = column;
    }
}
