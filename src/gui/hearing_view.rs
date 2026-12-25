// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zakładka PSK Reporter: kto słyszy stację operatora.

use crate::cloud::psk_reporter::query_call;
use crate::core::geo::{distance_text, locator_to_coordinates};
use crate::core::hearing::map::{Direction, SECTOR_NAMES, sector_azimuth};
use crate::core::hearing::{
    BandSummary, HeardColumn, HeardRow, HeardSource, HeardView, HeardWindow,
};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::map_layers::heard_shape;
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
        HeardColumn::Distance => {
            let distance = row.distance_km.map(|km| distance_text(km, unit));
            distance.map_or_else(empty, |text| about(row, text, lang))
        }
        HeardColumn::Azimuth => {
            let azimuth = row.azimuth_deg.map(|deg| format!("{deg:.0}°"));
            azimuth.map_or_else(empty, |text| about(row, text, lang))
        }
        HeardColumn::Band if row.band.is_empty() => empty(),
        HeardColumn::Band => row.band.to_string(),
        HeardColumn::Mode if row.heard.mode.is_empty() => empty(),
        HeardColumn::Mode => row.heard.mode.clone(),
        HeardColumn::Snr => (row.heard.snr_db).map_or_else(empty, |snr| format!("{snr} dB")),
        HeardColumn::Time => age_text(now - row.heard.at, lang),
        HeardColumn::Source => row.heard.source.label().to_string(),
    }
}

/// Wartość z „ok.”, gdy miejsce odbiorcy to tylko środek kraju z prefiksu.
fn about(row: &HeardRow, value: String, lang: Language) -> String {
    if !row.is_approximate() {
        return value;
    }
    Msg::new(key::HEARING_ABOUT).arg("value", value).text(lang)
}

/// Zgłoszenie w jednej linii (podpowiedź na mapie).
pub(crate) fn row_text(row: &HeardRow, now: i64, unit: &str, lang: Language) -> String {
    let columns = [
        HeardColumn::Receiver,
        HeardColumn::Band,
        HeardColumn::Mode,
        HeardColumn::Snr,
        HeardColumn::Distance,
        HeardColumn::Time,
        HeardColumn::Source,
    ];
    let cells = columns.map(|column| cell_text(row, column, now, unit, lang));
    cells.join(" · ")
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
    render_filters(app, ui);
    app.refresh_hearing_rows();
    for band in &app.hearing.bands {
        ui.label(band_text(band, &app.config.distance_unit, lang));
    }
    let title = tr(key::HEARING_MAP, lang);
    egui::CollapsingHeader::new(title)
        .id_salt("hearing_map")
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| legend(ui, app.hearing.lost, lang));
            crate::gui::world_map::render_hearing_map(app, ui, 260.0);
        });
    egui::CollapsingHeader::new(tr(key::HEARING_DIRECTIONS, lang))
        .id_salt("hearing_directions")
        .default_open(true)
        .show(ui, |ui| render_directions(app, ui));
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
    let bands = &state.band_names;
    let modes: Vec<&str> = state.modes.iter().map(String::as_str).collect();
    let HeardView {
        band, mode, window, ..
    } = &mut state.view;
    ui.horizontal_wrapped(|ui| {
        filter(ui, tr(key::QSO_BAND, lang), band, bands, lang);
        filter(ui, tr(key::QSO_MODE, lang), mode, &modes, lang);
        window_switch(ui, window, lang);
        let count = Msg::new(key::HEARING_COUNT).arg("n", state.picked.len());
        ui.label(count.text(lang));
    });
}

fn window_switch(ui: &mut egui::Ui, window: &mut HeardWindow, lang: Language) {
    for choice in HeardWindow::ALL {
        let name = match choice {
            HeardWindow::Quarter => key::HEARING_WINDOW_QUARTER,
            HeardWindow::Hour => key::HEARING_WINDOW_HOUR,
            HeardWindow::Day => key::HEARING_WINDOW_DAY,
        };
        ui.selectable_value(window, choice, tr(name, lang));
    }
}

/// Co znaczą kształty i ilu odbiorców nie ma na mapie.
fn legend(ui: &mut egui::Ui, lost: usize, lang: Language) {
    let palette = ui.palette();
    for (source, approximate, text) in [
        (
            HeardSource::PskReporter,
            false,
            HeardSource::PskReporter.label(),
        ),
        (HeardSource::Rbn, true, HeardSource::Rbn.label()),
        (
            HeardSource::PskReporter,
            true,
            tr(key::HEARING_APPROXIMATE, lang),
        ),
    ] {
        let size = egui::vec2(14.0, 14.0);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let (color, edge) = (palette.text_primary, palette.border);
        let mark = heard_shape(rect.center(), source, approximate, color, edge);
        ui.painter().add(mark);
        ui.label(egui::RichText::new(text).size(10.0));
    }
    if lost > 0 {
        let lost = Msg::new(key::HEARING_LOST).arg("n", lost).text(lang);
        ui.colored_label(palette.warning, egui::RichText::new(lost).size(10.0));
    }
}

/// Okno czasu, legenda i braki w pasku mapy świata. Filtr pasma i emisji jest przy liście.
pub(crate) fn map_controls(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    app.refresh_hearing_rows();
    window_switch(ui, &mut app.hearing.view.window, lang);
    app.refresh_hearing_rows();
    let state = &app.hearing;
    if state.picked.is_empty() {
        ui.label(tr(key::HEARING_NO_REPORTS, lang));
        return;
    }
    let HeardView { band, mode, .. } = &state.view;
    let filters: Vec<&str> = [band, mode]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    if !filters.is_empty() {
        ui.label(filters.join(" · "));
    }
    legend(ui, state.lost, lang);
}

/// Osiem kierunków na pasmo; zaznaczony kierunek jest podświetlony na mapach.
fn render_directions(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let muted = ui.palette().text_muted;
    if app.hearing.directions.is_empty() {
        let why = match locator_to_coordinates(&app.config.station.gridsquare) {
            Ok(_) => key::HEARING_DIRECTIONS_EMPTY,
            Err(_) => key::HEARING_DIRECTIONS_NO_LOCATOR,
        };
        ui.colored_label(muted, tr(why, lang));
        return;
    }
    ui.colored_label(muted, tr(key::HEARING_DIRECTIONS_HINT, lang));
    let now = app.feeds.clock.now().unix;
    let unit = &app.config.distance_unit;
    let state = &mut app.hearing;
    let cell = |sector: usize, band: &str| {
        let mut cells = state.directions.iter();
        cells.find(|cell| cell.sector == sector && cell.band == band)
    };
    let shown = |band: &&&str| state.directions.iter().any(|cell| cell.band == **band);
    let bands: Vec<&str> = state.band_names.iter().filter(shown).copied().collect();
    let (mut chosen, mut hovered) = (state.sector, None);
    egui::ScrollArea::horizontal()
        .id_salt("hearing_directions_scroll")
        .show(ui, |ui| {
            egui::Grid::new("hearing_directions_grid")
                .striped(true)
                .spacing([14.0, 2.0])
                .show(ui, |ui| {
                    ui.label("");
                    for band in &bands {
                        ui.strong(*band);
                    }
                    ui.end_row();
                    for (sector, name) in SECTOR_NAMES.into_iter().enumerate() {
                        let text = format!("{name} {:.0}°", sector_azimuth(sector));
                        let row = ui.selectable_label(chosen == Some(sector), text);
                        if row.clicked() {
                            chosen = (chosen != Some(sector)).then_some(sector);
                        }
                        if row.hovered() {
                            let root = egui::ViewportId::ROOT;
                            let frame = ui.ctx().cumulative_frame_nr_for(root);
                            hovered = Some((sector, frame));
                        }
                        for band in &bands {
                            let text = cell(sector, band).map_or_else(
                                || "—".to_string(),
                                |cell| direction_text(cell, now, unit, lang),
                            );
                            ui.label(text);
                        }
                        ui.end_row();
                    }
                });
        });
    (state.sector, state.hovered_sector) = (chosen, hovered);
}

/// Ilu odbiorców, najdalszy i kiedy ostatnio.
fn direction_text(cell: &Direction, now: i64, unit: &str, lang: Language) -> String {
    let farthest = (cell.farthest.as_ref()).map_or_else(
        || "—".to_string(),
        |(call, km)| format!("{call} {}", distance_text(*km, unit)),
    );
    let age = age_text(now - cell.last, lang);
    format!("{} · {farthest} · {age}", cell.receivers)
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
