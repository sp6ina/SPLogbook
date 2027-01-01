// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Kalendarz i zapowiedzi”: zdarzenia z plików `.ics` i zapowiedzi WWFF.

use crate::core::calendar::store::Outcome;
use crate::core::calendar::{Doubt, Entry, Range, Reminders, When};
use crate::core::geo::distance_text;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::spot_need::SpotNeed;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::removal::Removal;
use crate::gui::state::calendar::{CalendarTab, CallFacts};
use crate::gui::state::cluster::SpotBadgeKind;
use crate::gui::theme::ThemeExt;
use eframe::egui;
use jiff::ToSpan;
use std::fmt::Write as _;

const WINDOW_ID: &str = "calendar_window";
/// Strony, z których operator sam pobiera pliki. Program ich nie odpytuje.
const SOURCES: [(&str, &str); 2] = [
    (
        "WA7BNM Contest Calendar",
        "https://www.contestcalendar.com/",
    ),
    ("NG3K ADXO", "https://www.ng3k.com/Misc/adxo.html"),
];

/// Data albo chwila UTC; godzina w nieznanej strefie ma znak zapytania.
pub(crate) fn when_text(when: &When) -> String {
    match when {
        When::Day(date) => date.to_string(),
        When::At(at, _) => at.strftime("%Y-%m-%d %H:%M UTC").to_string(),
        When::Local(time) => format!("{} (?)", time.strftime("%Y-%m-%d %H:%M")),
    }
}

/// Termin od – do. Koniec w pliku jest wyłączny, a na ekranie widać ostatni dzień.
fn term_text(entry: &Entry) -> String {
    let start = when_text(&entry.start);
    let end = match &entry.end {
        When::Day(date) => when_text(&When::Day(date.saturating_sub(1.day()))),
        other => when_text(other),
    };
    if start == end {
        start
    } else {
        format!("{start} – {end}")
    }
}

fn doubt_text(doubt: Doubt, lang: Language) -> &'static str {
    match doubt {
        Doubt::NoZone => tr(key::CALENDAR_DOUBT_NO_ZONE, lang),
        Doubt::UnknownZone => tr(key::CALENDAR_DOUBT_UNKNOWN_ZONE, lang),
        Doubt::Recurrence => tr(key::CALENDAR_DOUBT_RECURRENCE, lang),
    }
}

fn range_text(range: Range, lang: Language) -> &'static str {
    match range {
        Range::Now => tr(key::CALENDAR_RANGE_NOW, lang),
        Range::Today => tr(key::CALENDAR_RANGE_TODAY, lang),
        Range::Week => tr(key::CALENDAR_RANGE_WEEK, lang),
        Range::All => tr(key::CALENDAR_RANGE_ALL, lang),
    }
}

/// Pasma pogrupowane według oceny, w kolejności od najważniejszej.
fn needs_text(facts: &CallFacts, lang: Language) -> Vec<String> {
    let mut lines = Vec::new();
    for need in SpotNeed::ALL {
        let bands: Vec<&str> = facts
            .needs
            .iter()
            .filter(|(_, band_need)| *band_need == need)
            .map(|(band, _)| *band)
            .collect();
        if !bands.is_empty() {
            let label = SpotBadgeKind::from(need).label(lang);
            lines.push(format!("{label}: {}", bands.join(", ")));
        }
    }
    lines
}

/// Najważniejsza ocena ze wszystkich pasm.
fn best_need(facts: &CallFacts) -> Option<SpotNeed> {
    let has = |need: &SpotNeed| facts.needs.iter().any(|(_, other)| other == need);
    SpotNeed::ALL.into_iter().find(has)
}

pub fn render_calendar_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.calendar.open {
        return;
    }
    let lang = app.lang();
    let title = tr(key::CALENDAR_TITLE, lang);
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([720.0, 560.0])
        .min_size([460.0, 320.0])
        .resizable(true)
        .vscroll(false)
        .show(ctx, |ui| render_body(app, ui));
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if !open {
        app.calendar.open = false;
    }
}

pub(crate) fn render_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    ui.horizontal_wrapped(|ui| {
        for (tab, name) in [
            (CalendarTab::Events, key::CALENDAR_TAB_EVENTS),
            (CalendarTab::Agendas, key::CALENDAR_TAB_AGENDAS),
        ] {
            ui.selectable_value(&mut app.calendar.tab, tab, tr(name, lang));
        }
        ui.separator();
        for range in Range::ALL {
            ui.selectable_value(&mut app.calendar.range, range, range_text(range, lang));
        }
    });
    ui.separator();
    match app.calendar.tab {
        CalendarTab::Events => render_events(app, ui),
        CalendarTab::Agendas => render_agendas(app, ui),
    }
}

fn render_events(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    render_files(app, ui);
    ui.separator();
    let now = app.feeds.clock.now().unix;
    let state = &mut app.calendar;
    let picked_for = (state.range, now / 60, state.entries.len());
    if state.picked_for != Some(picked_for) {
        let shown = |i: &usize| state.range.holds(&state.entries[*i], now);
        state.picked = (0..state.entries.len()).filter(shown).collect();
        state.picked_for = Some(picked_for);
    }
    if state.picked.is_empty() {
        let text = if state.files.is_empty() {
            key::CALENDAR_NO_FILES
        } else {
            key::CALENDAR_NO_EVENTS
        };
        ui.colored_label(palette.text_muted, tr(text, lang));
        return;
    }
    let details = 210.0;
    let height = (ui.available_height() - details).max(120.0);
    let row_height = ui.spacing().interact_size.y;
    let picked = std::mem::take(&mut app.calendar.picked);
    let entries = std::sync::Arc::clone(&app.calendar.entries);
    egui::ScrollArea::vertical()
        .id_salt("calendar_events")
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, picked.len(), |ui, rows| {
            for entry in rows.filter_map(|row| entries.get(*picked.get(row)?)) {
                render_row(app, ui, entry, now);
            }
        });
    app.calendar.picked = picked;
    ui.separator();
    let selected = app.calendar.selected.take();
    match &selected {
        Some(entry) => {
            egui::ScrollArea::vertical()
                .id_salt("calendar_details")
                .auto_shrink([false, true])
                .show(ui, |ui| render_details(app, ui, entry));
        }
        None => {
            ui.colored_label(palette.text_muted, tr(key::CALENDAR_SELECT_HINT, lang));
        }
    }
    app.calendar.selected = selected;
}

fn render_row(app: &mut SpLogApp, ui: &mut egui::Ui, entry: &Entry, now: i64) {
    let lang = app.lang();
    let palette = ui.palette();
    ui.horizontal(|ui| {
        let selected = app.calendar.selected.as_ref();
        let selected = selected.is_some_and(|selected| selected.key == entry.key);
        if ui.selectable_label(selected, &entry.title).clicked() {
            app.calendar.selected = Some(entry.clone());
        }
        ui.colored_label(palette.text_muted, term_text(entry));
        if entry.is_on(now) {
            ui.colored_label(palette.success, tr(key::CALENDAR_ON_NOW, lang));
        }
        if entry.doubt.is_some() {
            let text = tr(key::CALENDAR_UNCERTAIN, lang);
            ui.colored_label(palette.warning, format!("⚠ {text}"));
        }
        if app.calendar.reminders.chosen.contains(&entry.key) {
            ui.label(tr(key::CALENDAR_REMINDER_SET, lang));
        }
        if let Some(call) = entry.calls.first() {
            let facts = app.calendar_facts(call);
            let need = best_need(&facts).filter(|need| *need != SpotNeed::Standard);
            if let Some(need) = need {
                ui.strong(SpotBadgeKind::from(need).label(lang));
            }
        }
    });
}

fn render_details(app: &mut SpLogApp, ui: &mut egui::Ui, entry: &Entry) {
    let lang = app.lang();
    let palette = ui.palette();
    ui.strong(&entry.title);
    let mut files = app.calendar.files.iter().map(|file| &file.info);
    let source = files.find(|info| info.number == entry.calendar);
    let file = source.map_or("", |info| info.name.as_str());
    ui.label(format!("{}  ({file})", term_text(entry)));
    if let Some(doubt) = entry.doubt {
        ui.colored_label(palette.warning, doubt_text(doubt, lang));
    }
    if !entry.description.is_empty() {
        ui.label(&entry.description);
    }
    let unit = app.config.distance_unit.clone();
    for call in &entry.calls {
        let facts = app.calendar_facts(call);
        let mut line = format!("{call}: {}", facts.country);
        if let (Some(km), Some(deg)) = (facts.distance_km, facts.azimuth_deg) {
            let _ = write!(line, ", {}, {deg:.0}°", distance_text(km, &unit));
        }
        ui.label(line);
        for need in needs_text(&facts, lang) {
            ui.label(need);
        }
    }
    if let Some(contest) = entry.contest {
        let text = Msg::new(key::CALENDAR_CONTEST_RULES).arg("name", contest);
        ui.label(text.text(lang));
    }
    ui.horizontal_wrapped(|ui| {
        if !entry.calls.is_empty() && ui.button(tr(key::CALENDAR_MAKE_ALERT, lang)).clicked() {
            app.propose_alert_rule(&entry.title, &entry.calls);
        }
        if entry.contest.is_some() && ui.button(tr(key::CALENDAR_OPEN_CONTEST, lang)).clicked() {
            app.open_tile(crate::gui::state::Tile::Contest);
        }
        if let Some(url) = &entry.url
            && ui.button(tr(key::CALENDAR_OPEN_PAGE, lang)).clicked()
        {
            let _ = open::that(url);
        }
    });
    ui.horizontal_wrapped(|ui| {
        // Bez znanej chwili nie ma kiedy przypomnieć, a po początku jest za późno.
        let now = app.feeds.clock.now().unix;
        let mut chosen = app.calendar.reminders.chosen.contains(&entry.key);
        let known = chosen || entry.starts_at().is_some_and(|start| start > now);
        let switch = egui::Checkbox::new(&mut chosen, tr(key::CALENDAR_REMIND, lang));
        if ui.add_enabled(known, switch).changed() {
            app.toggle_reminder(&entry.key);
        }
        let mut minutes = app.calendar.reminders.lead_minutes;
        let field = egui::DragValue::new(&mut minutes).range(0..=Reminders::MAX_LEAD_MINUTES);
        let label = ui.label(tr(key::CALENDAR_REMIND_MINUTES, lang));
        let field = a11y::labelled(ui.add(field), &label);
        app.calendar.reminders.lead_minutes = minutes;
        if field.drag_stopped() || field.lost_focus() {
            app.calendar.checked = 0;
            app.save_reminders();
        }
    });
}

fn render_files(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let now = app.feeds.clock.now().unix;
    ui.horizontal_wrapped(|ui| {
        let ready = app.calendar.worker.is_some();
        let button = egui::Button::new(tr(key::CALENDAR_ADD, lang));
        if ui.add_enabled(ready, button).clicked() {
            app.add_calendar_files();
        }
        for (name, url) in SOURCES {
            ui.hyperlink_to(name, url);
        }
    });
    let hint = egui::RichText::new(tr(key::CALENDAR_SOURCE_HINT, lang)).small();
    ui.colored_label(palette.text_muted, hint);
    let mut removed = None;
    for file in &app.calendar.files {
        ui.horizontal_wrapped(|ui| {
            let line = Msg::new(key::CALENDAR_FILE_LINE)
                .arg("name", &file.info.name)
                .arg("n", file.events)
                .arg("days", ((now - file.info.dated) / 86_400).max(0));
            ui.label(line.text(lang));
            if file.info.is_stale(now) {
                let text = tr(key::CALENDAR_FILE_STALE, lang);
                ui.colored_label(palette.warning, format!("⚠ {text}"));
            }
            if file.skipped > 0 {
                let text = Msg::new(key::CALENDAR_FILE_SKIPPED).arg("n", file.skipped);
                ui.colored_label(palette.warning, text.text(lang));
            }
            if let Some(error) = file.error {
                ui.colored_label(palette.danger, error.msg().text(lang));
            }
            let remove = Msg::new(key::CALENDAR_FILE_REMOVE).arg("name", &file.info.name);
            if ui.button(remove.text(lang)).clicked() {
                removed = Some((file.info.number, file.info.name.clone()));
            }
        });
    }
    if let Some((number, name)) = removed {
        app.ask_removal(Removal::CalendarFile(number), name);
    }
    if let Some(outcome) = &app.calendar.outcome {
        let (text, bad) = outcome_text(outcome, lang);
        let color = if bad {
            palette.danger
        } else {
            palette.text_primary
        };
        ui.colored_label(color, text);
    }
}

fn outcome_text(outcome: &Outcome, lang: Language) -> (String, bool) {
    let list = |titles: &[String]| {
        let shown = titles
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        match titles.len() {
            0 => "0".to_string(),
            n if n > 5 => format!("{n} ({shown}, …)"),
            n => format!("{n} ({shown})"),
        }
    };
    let msg = match outcome {
        Outcome::Added { name, events } => Msg::new(key::CALENDAR_ADDED)
            .arg("name", name)
            .arg("n", events),
        Outcome::Replaced { name, changes } if changes.is_empty() => {
            Msg::new(key::CALENDAR_NO_CHANGES).arg("name", name)
        }
        Outcome::Replaced { name, changes } => Msg::new(key::CALENDAR_CHANGES)
            .arg("name", name)
            .arg("added", list(&changes.added))
            .arg("removed", list(&changes.removed))
            .arg("changed", list(&changes.changed)),
        Outcome::TooManyFiles => Msg::new(key::CALENDAR_TOO_MANY_FILES),
        Outcome::Failed { file, error } => Msg::new(key::CALENDAR_NOT_READ)
            .arg("file", file)
            .arg("error", error.msg().text(lang)),
    };
    let bad = matches!(outcome, Outcome::TooManyFiles | Outcome::Failed { .. });
    (msg.text(lang), bad)
}

/// Zapowiedzi WWFF: plany aktywacji, a nie stacje na paśmie.
fn render_agendas(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    ui.colored_label(palette.text_muted, tr(key::CALENDAR_AGENDA_HINT, lang));
    if !app.config.cluster_spots.wwff_spots {
        ui.colored_label(palette.warning, tr(key::CALENDAR_AGENDA_OFF, lang));
        return;
    }
    let now = app.feeds.clock.now().unix;
    let agendas = std::sync::Arc::clone(&app.cluster.awards.agendas);
    let state = &mut app.calendar;
    let fresh = state
        .agendas_for
        .as_ref()
        .is_some_and(|(range, minute, list)| {
            *range == state.range && *minute == now / 60 && std::sync::Arc::ptr_eq(list, &agendas)
        });
    if !fresh {
        let shown = |i: &usize| {
            state
                .range
                .holds_span(agendas[*i].start, agendas[*i].end, now)
        };
        state.agendas = (0..agendas.len()).filter(shown).collect();
        state.agendas_for = Some((state.range, now / 60, std::sync::Arc::clone(&agendas)));
    }
    let shown = std::mem::take(&mut state.agendas);
    if shown.is_empty() {
        ui.colored_label(palette.text_muted, tr(key::CALENDAR_NO_AGENDAS, lang));
        return;
    }
    let row_height = ui.spacing().interact_size.y;
    egui::ScrollArea::both()
        .id_salt("calendar_agendas")
        .auto_shrink([false, true])
        .show_rows(ui, row_height, shown.len(), |ui, rows| {
            for agenda in rows.filter_map(|row| agendas.get(*shown.get(row)?)) {
                ui.horizontal(|ui| {
                    let utc = |at: i64| {
                        jiff::Timestamp::from_second(at)
                            .map(|at| at.strftime("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_default()
                    };
                    let alert = Msg::new(key::CALENDAR_ALERT_FOR).arg("call", &agenda.call);
                    if ui.button(alert.text(lang)).clicked() {
                        let name = format!("{} {}", agenda.call, agenda.reference);
                        app.propose_alert_rule(&name, std::slice::from_ref(&agenda.call));
                    }
                    ui.strong(&agenda.reference);
                    ui.label(format!("{} – {} UTC", utc(agenda.start), utc(agenda.end)));
                    if agenda.is_on(now) {
                        ui.colored_label(palette.success, tr(key::CALENDAR_ON_NOW, lang));
                    }
                    ui.label(agenda.bands.join(" "));
                    ui.label(agenda.modes.join(" "));
                    ui.label(&agenda.remarks);
                });
            }
        });
    app.calendar.agendas = shown;
}
