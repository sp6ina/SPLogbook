// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Porównanie anten”: co jest teraz podłączone, które dwa stany porównać i wynik.

use crate::core::antenna_compare::{
    BandResult, Comparison, MAX_PAIR_MINUTES, MIN_RECEIVERS, Verdict,
};
use crate::core::hearing::HeardSource;
use crate::core::hearing::map::SECTOR_NAMES;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::station::{EquipmentCategory, TxState};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::solar_panel::age_text;
use crate::gui::theme::ThemeExt;
use eframe::egui;

const WINDOW_ID: &str = "antenna_compare_window";

pub fn render_antenna_compare_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.hearing.compare.window {
        return;
    }
    let title = tr(key::COMPARE_TITLE, app.lang());
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([600.0, 560.0])
        .min_size([400.0, 300.0])
        .resizable(true)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| render_body(app, ui));
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if !open {
        app.hearing.compare.window = false;
    }
}

pub(crate) fn render_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let small = |text: String| egui::RichText::new(text).small();
    ui.label(tr(key::COMPARE_INTRO, lang));
    let mut enabled = app.hearing.compare.enabled;
    if ui
        .checkbox(&mut enabled, tr(key::COMPARE_SWITCH, lang))
        .changed()
    {
        app.set_antenna_comparison(enabled);
    }
    let no_source = !app.config.data_sources.psk_reception && app.hearing.last_skimmer.is_none();
    if enabled && no_source {
        ui.colored_label(palette.warning, tr(key::COMPARE_NO_SOURCE, lang));
    }
    ui.separator();
    render_states(app, ui, lang);
    render_new_state(app, ui, lang);
    if enabled {
        render_rbn_hint(app, ui, lang);
    }
    ui.separator();
    render_choice(app, ui, lang);
    app.refresh_antenna_comparison();
    let state = &app.hearing.compare;
    if let [Some(a), Some(b)] = &state.pair {
        let result = state.result.value();
        let lines = comparison_lines(result, (a, b), lang);
        for (line, strong) in &lines {
            let text = egui::RichText::new(line);
            ui.label(if *strong { text.strong() } else { text });
        }
        if !result.bands.is_empty() && ui.button(tr(key::COMPARE_COPY, lang)).clicked() {
            ui.ctx().copy_text(comparison_text(result, (a, b), lang));
        }
    }
    ui.colored_label(palette.text_muted, tr(key::COMPARE_CAUTION, lang));
    ui.separator();
    let settings = &mut app.config.antenna_compare;
    let write = ui.checkbox(
        &mut settings.write_my_antenna,
        tr(key::COMPARE_MY_ANTENNA, lang),
    );
    let hint = small(tr(key::COMPARE_MY_ANTENNA_HINT, lang).to_string());
    ui.colored_label(palette.text_muted, hint);
    if write.changed() {
        app.save_station_config();
    }
}

/// „Teraz nadaję na”: jeden klik zmienia stan.
fn render_states(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    ui.strong(tr(key::COMPARE_NOW, lang));
    let state = &app.hearing.compare;
    let (enabled, current) = (state.enabled, state.timeline.current().map(str::to_string));
    let (mut chosen, mut removed) = (None, None);
    let names: Vec<String> = (app.config.antenna_compare.states.iter())
        .map(TxState::name)
        .collect();
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(enabled, |ui| {
            let unknown = ui.selectable_label(current.is_none(), tr(key::COMPARE_UNKNOWN, lang));
            if unknown.clicked() {
                chosen = Some(None);
            }
        });
        for (index, name) in names.iter().enumerate() {
            ui.add_enabled_ui(enabled, |ui| {
                let active = current.as_ref() == Some(name);
                if ui.selectable_label(active, name).clicked() {
                    chosen = Some(Some(name.clone()));
                }
            });
            let label = Msg::new(key::COMPARE_REMOVE).arg("name", name).text(lang);
            if a11y::named(ui.small_button("✖"), &label).clicked() {
                removed = Some(index);
            }
        }
    });
    if let Some(since) = state.timeline.since().filter(|_| current.is_some()) {
        let age = age_text(app.feeds.clock.now().unix - since, lang);
        ui.label(Msg::new(key::COMPARE_SINCE).arg("age", age).text(lang));
    }
    if let Some(name) = chosen {
        app.choose_tx_state(name);
    }
    if let Some(index) = removed {
        let name = Some(app.config.antenna_compare.states.remove(index).name());
        if app.hearing.compare.timeline.current() == name.as_deref() {
            app.choose_tx_state(None);
        }
        for slot in &mut app.hearing.compare.pair {
            if *slot == name {
                *slot = None;
            }
        }
        app.save_station_config();
    }
}

/// Nowy stan: antena z księgi stacji albo wpisana i opis (np. moc).
fn render_new_state(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let antennas: Vec<String> = (app.config.equipment.iter())
        .filter(|item| item.category == EquipmentCategory::Antenna)
        .map(|item| format!("{} {}", item.manufacturer.trim(), item.model.trim()))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    let state = &mut app.hearing.compare;
    let mut added = false;
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(tr(key::LEDGER_CAT_ANTENNA, lang));
        let field = egui::TextEdit::singleline(&mut state.new_antenna).desired_width(130.0);
        a11y::labelled(ui.add(field), &label);
        if !antennas.is_empty() {
            let name = tr(key::COMPARE_FROM_LEDGER, lang);
            let combo = egui::ComboBox::from_id_salt("compare_ledger")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for antenna in &antennas {
                        ui.selectable_value(&mut state.new_antenna, antenna.clone(), antenna);
                    }
                });
            a11y::named(combo.response, name);
        }
        let label = ui.label(tr(key::COMPARE_NOTE, lang));
        let field = egui::TextEdit::singleline(&mut state.new_note).desired_width(80.0);
        a11y::labelled(ui.add(field), &label);
        added = ui.button(tr(key::COMPARE_ADD, lang)).clicked();
    });
    if !added {
        return;
    }
    let new = TxState {
        antenna: state.new_antenna.trim().to_string(),
        note: state.new_note.trim().to_string(),
    };
    let name = new.name();
    let states = &mut app.config.antenna_compare.states;
    if !name.is_empty() && states.iter().all(|old| old.name() != name) {
        states.push(new);
        (state.new_antenna, state.new_note) = (String::new(), String::new());
        app.save_station_config();
    }
}

/// Skimmery RBN pomijają powtórzenie na tej samej częstotliwości. Program jej sam nie zmienia.
fn render_rbn_hint(app: &SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    ui.colored_label(palette.text_muted, tr(key::COMPARE_RBN_HINT, lang));
    if let Some(secs) = app.rbn_repeat_wait() {
        let time = format!("{}:{:02}", secs / 60, secs % 60);
        let text = Msg::new(key::COMPARE_RBN_WAIT).arg("time", time);
        ui.colored_label(palette.warning, text.text(lang));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
}

/// Które dwa stany porównać i jak daleko w czasie mogą być zgłoszenia pary.
fn render_choice(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let names: Vec<String> = (app.config.antenna_compare.states.iter())
        .map(TxState::name)
        .collect();
    let mut saved = false;
    ui.horizontal_wrapped(|ui| {
        for (slot, name) in app.hearing.compare.pair.iter_mut().zip(["A", "B"]) {
            let label = ui.label(name);
            let shown = slot.clone().unwrap_or_else(|| "—".to_string());
            let combo = egui::ComboBox::from_id_salt(("compare_state", name))
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for state in &names {
                        ui.selectable_value(slot, Some(state.clone()), state);
                    }
                });
            a11y::labelled(combo.response, &label);
        }
        let label = ui.label(tr(key::COMPARE_PAIR_MINUTES, lang));
        let minutes = &mut app.config.antenna_compare.pair_minutes;
        let edit = egui::DragValue::new(minutes).range(1..=MAX_PAIR_MINUTES);
        let edit = a11y::labelled(ui.add(edit), &label);
        saved = edit.drag_stopped() || edit.lost_focus();
    });
    if saved {
        app.save_station_config();
    }
}

/// Wynik linia po linii; `true` to werdykt.
fn comparison_lines(
    result: &Comparison,
    (a, b): (&str, &str),
    lang: Language,
) -> Vec<(String, bool)> {
    if a == b {
        return vec![(tr(key::COMPARE_SAME_STATE, lang).to_string(), false)];
    }
    let mut lines = Vec::new();
    if result.bands.is_empty() {
        lines.push((tr(key::COMPARE_NO_PAIRS, lang).to_string(), false));
    }
    for band in &result.bands {
        lines.extend(band_lines(band, (a, b), lang));
    }
    let skipped = Msg::new(key::COMPARE_SKIPPED)
        .arg("near", result.near_switch)
        .arg("snr", result.without_snr)
        .arg("unpaired", result.unpaired);
    lines.push((skipped.text(lang), false));
    lines
}

fn band_lines(band: &BandResult, (a, b): (&str, &str), lang: Language) -> Vec<(String, bool)> {
    let better = |name: &str| Msg::new(key::COMPARE_BETTER).arg("name", name).text(lang);
    let verdict = match band.verdict {
        Verdict::TooFewData => Msg::new(key::COMPARE_TOO_FEW)
            .arg("n", MIN_RECEIVERS)
            .text(lang),
        Verdict::NoClearDifference => tr(key::COMPARE_NO_CLEAR, lang).to_string(),
        Verdict::BetterA => better(a),
        Verdict::BetterB => better(b),
    };
    let numbers = Msg::new(key::COMPARE_NUMBERS)
        .arg("a", a)
        .arg("b", b)
        .arg("median", format!("{:+.1}", band.median_db))
        .arg("low", format!("{:+.1}", band.middle_db.0))
        .arg("high", format!("{:+.1}", band.middle_db.1))
        .arg("pairs", band.pairs)
        .arg("receivers", band.receivers);
    let split = Msg::new(key::COMPARE_SPLIT)
        .arg("a", a)
        .arg("b", b)
        .arg("better_a", band.better_a)
        .arg("better_b", band.better_b)
        .arg("equal", band.equal)
        .arg("p", format!("{:.3}", band.p_value));
    let directions: Vec<String> = (SECTOR_NAMES.iter().zip(&band.sectors))
        .filter_map(|(name, found)| {
            let found = found.as_ref()?;
            Some(format!(
                "{name} {:+.1} dB ({})",
                found.median_db, found.receivers
            ))
        })
        .collect();
    let directions = if directions.is_empty() {
        tr(key::COMPARE_NO_DIRECTIONS, lang).to_string()
    } else {
        let list = directions.join(", ");
        // RBN nie podaje lokatora skimmera, więc kierunek jest według środka kraju.
        let text = match band.source {
            HeardSource::PskReporter => key::COMPARE_DIRECTIONS,
            HeardSource::Rbn => key::COMPARE_DIRECTIONS_RBN,
        };
        Msg::new(text).arg("list", list).text(lang)
    };
    vec![
        (
            format!("{} · {}: {verdict}", band.band, band.source.label()),
            true,
        ),
        (numbers.text(lang), false),
        (split.text(lang), false),
        (directions, false),
    ]
}

/// Cały wynik do skopiowania, razem ze zdaniem o propagacji.
pub(crate) fn comparison_text(result: &Comparison, pair: (&str, &str), lang: Language) -> String {
    let mut lines = vec![format!(
        "{}: A = {}, B = {}",
        tr(key::COMPARE_TITLE, lang),
        pair.0,
        pair.1
    )];
    let shown = comparison_lines(result, pair, lang);
    lines.extend(shown.into_iter().map(|(line, _)| line));
    lines.push(tr(key::COMPARE_CAUTION, lang).to_string());
    lines.join("\n")
}
