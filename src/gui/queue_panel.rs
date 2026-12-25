// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Widok „Do zawołania” okna WSJT-X (`v1.6.0` #4, `4A`): kolejka operatora.

use crate::core::i18n::{Language, Msg, key, tr};
use crate::digital::call_queue::Readiness;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::callers_panel::{EARLIER, LATER};
use crate::gui::state::call_queue::{Confirm, QueueRow};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::collections::HashMap;

/// Co operator kliknął.
enum Action {
    /// Numer stacji i czy to już drugie potwierdzenie.
    Call(u64, bool),
    Cancel,
    Remove(u64),
    Move(u64, bool),
    Select(u64),
    Add(String, String, String),
    Clear,
}

/// Wiek z sekundami, bo okres FT8 to ćwierć minuty.
fn age(secs: i64) -> String {
    crate::gui::callers_panel::short_age(secs)
}

pub(crate) fn render(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.lang();
    let palette = ui.palette();
    let now = app.feeds.clock.now().unix;
    let area = app.digital.wsjtx.queue.area;
    let held = area.is_some_and(|area| ui.rect_contains_pointer(area));
    let rows = app.queue_rows(now, held);
    let by_number: HashMap<u64, &QueueRow> = rows.iter().map(|row| (row.number, row)).collect();
    let order = app.digital.wsjtx.queue.order.clone();
    let mut action = None;

    ui.colored_label(palette.text_muted, tr(key::QUEUE_HINT, lang));
    if rows.iter().any(|row| row.readiness == Readiness::Fox) {
        ui.colored_label(palette.warning, tr(key::QUEUE_FOX_HINT, lang));
    }
    if rows.iter().any(|row| row.hound) {
        ui.colored_label(palette.warning, tr(key::QUEUE_HOUND_HINT, lang));
    }
    render_add(app, ui, now, lang, &mut action);

    let first_ready = || {
        let mut ready = order.iter().filter_map(|number| by_number.get(number));
        ready.find(|row| row.readiness.is_ready())
    };
    let next = first_ready();
    render_next(ui, next.copied(), lang, &mut action);
    if let Some(confirm) = app.digital.wsjtx.queue.confirm.clone() {
        let call = by_number.get(&confirm.number).map(|row| row.call.as_str());
        render_confirm(ui, &confirm, call.unwrap_or_default(), lang, &mut action);
    }
    let queue = &mut app.digital.wsjtx.queue;
    queue.next_shown = next.map(|row| row.number);
    queue.drawn_at = now;

    ui.separator();
    if rows.is_empty() {
        ui.colored_label(palette.text_muted, tr(key::QUEUE_EMPTY, lang));
        queue.area = None;
    } else {
        let (by_need, selected) = (queue.by_need, queue.selected);
        let drawn = egui::ScrollArea::both()
            .id_salt("call_queue")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("call_queue_grid")
                    .striped(true)
                    .show(ui, |ui| {
                        for number in &order {
                            if let Some(row) = by_number.get(number) {
                                let chosen = selected == Some(*number);
                                ui.push_id(*number, |ui| {
                                    row_buttons(ui, row, by_need, lang, &mut action);
                                });
                                render_row(app, ui, row, chosen, now, &mut action);
                            } else {
                                // Miejsce po usuniętej stacji: przyciski pod wskaźnikiem nie
                                // przeskakują.
                                ui.label(" ");
                            }
                            ui.end_row();
                        }
                    });
            });
        app.digital.wsjtx.queue.area = Some(crate::gui::callers_panel::rows_area(&drawn));
        // Świeżość CQ mija sama, bez nowych pakietów.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }

    let queue = &mut app.digital.wsjtx.queue;
    match action {
        Some(Action::Call(number, confirmed)) => app.call_queued(number, confirmed),
        Some(Action::Cancel) => queue.confirm = None,
        Some(Action::Remove(number)) => queue.list.remove(number),
        Some(Action::Move(number, later)) => queue.list.shift(number, later),
        Some(Action::Select(number)) => queue.selected = Some(number),
        Some(Action::Clear) => queue.list.clear(),
        Some(Action::Add(call, band, mode)) if app.enqueue_call(&call, &band, &mode) => {
            app.digital.wsjtx.queue.typed.clear();
        }
        Some(Action::Add(..)) | None => {}
    }
}

/// Pole znaku, kolejność i propozycje programu.
fn render_add(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    now: i64,
    lang: Language,
    action: &mut Option<Action>,
) {
    ui.horizontal_wrapped(|ui| {
        let queue = &mut app.digital.wsjtx.queue;
        let name = tr(key::WSPR_COL_CALLSIGN, lang);
        ui.label(name);
        let field = egui::TextEdit::singleline(&mut queue.typed)
            .desired_width(110.0)
            .char_limit(20);
        let field = a11y::named(ui.add(field), name);
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let add = ui
            .button(tr(key::QUEUE_ADD, lang))
            .on_hover_text(tr(key::QUEUE_ADD_HINT, lang));
        if add.clicked() || entered {
            let (band, mode) = (String::new(), String::new());
            *action = Some(Action::Add(queue.typed.clone(), band, mode));
        }
        ui.checkbox(&mut queue.by_need, tr(key::QUEUE_BY_NEED, lang));
        let any = !queue.list.items().is_empty();
        let clear = egui::Button::new(tr(key::BTN_CLEAR, lang));
        if ui.add_enabled(any, clear).clicked() {
            *action = Some(Action::Clear);
        }
    });
    let suggestions = app.queue_suggestions(now);
    if suggestions.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(key::QUEUE_SUGGESTED, lang));
        for wanted in suggestions {
            ui.push_id((&wanted.call, &wanted.band), |ui| {
                let text = format!("➕ {} · {}", wanted.call, wanted.band);
                let button = a11y::named_with(ui.small_button(text), || {
                    format!("{}, {}", tr(key::QUEUE_ADD, lang), wanted.call)
                });
                if button.clicked() {
                    let (call, band, mode) = (&wanted.call, &wanted.band, &wanted.mode);
                    *action = Some(Action::Add(call.clone(), band.clone(), mode.clone()));
                }
            });
        }
    });
}

/// „Zawołaj następną” ze znakiem stacji. Przycisk należy do tej stacji: zmiana kolejności między
/// wciśnięciem a puszczeniem nie jest kliknięciem.
fn render_next(
    ui: &mut egui::Ui,
    next: Option<&QueueRow>,
    lang: Language,
    action: &mut Option<Action>,
) {
    match next {
        Some(row) => {
            ui.push_id(("call next", row.number), |ui| {
                let text = Msg::new(key::QUEUE_CALL_NEXT).arg("call", &row.call);
                let text = egui::RichText::new(text.text(lang)).strong();
                let button = ui
                    .button(text)
                    .on_hover_text(tr(key::WSJTX_REPLY_HINT, lang));
                if a11y::clicked_once(&button) {
                    *action = Some(Action::Call(row.number, false));
                }
            });
        }
        None => {
            ui.add_enabled(false, egui::Button::new(tr(key::QUEUE_NOBODY_READY, lang)));
        }
    }
}

fn render_confirm(
    ui: &mut egui::Ui,
    confirm: &Confirm,
    call: &str,
    lang: Language,
    action: &mut Option<Action>,
) {
    let palette = ui.palette();
    ui.horizontal_wrapped(|ui| {
        let text = if confirm.running.is_empty() {
            Msg::new(key::QUEUE_CONFIRM_SENDING)
        } else {
            Msg::new(key::QUEUE_CONFIRM_RUNNING).arg("running", &confirm.running)
        };
        ui.colored_label(palette.warning, format!("⚠ {}", text.text(lang)));
        ui.push_id(("confirm", confirm.number), |ui| {
            let text = Msg::new(key::QUEUE_CALL_ANYWAY).arg("call", call);
            if a11y::clicked_once(&ui.button(text.text(lang))) {
                *action = Some(Action::Call(confirm.number, true));
            }
            if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                *action = Some(Action::Cancel);
            }
        });
    });
}

fn row_buttons(
    ui: &mut egui::Ui,
    row: &QueueRow,
    by_need: bool,
    lang: Language,
    action: &mut Option<Action>,
) {
    ui.horizontal(|ui| {
        let name = tr(key::QUEUE_CALL, lang);
        let call = egui::Button::new(name).small();
        let call = ui.add_enabled(row.readiness.is_ready(), call);
        let call = call.on_hover_text(tr(key::WSJTX_REPLY_HINT, lang));
        let call = a11y::named_with(call, || format!("{name}, {}", row.call));
        if a11y::clicked_once(&call) {
            *action = Some(Action::Call(row.number, false));
        }
        for (sign, text, enabled, chosen) in [
            (
                EARLIER,
                key::QUEUE_EARLIER,
                !by_need,
                Action::Move(row.number, false),
            ),
            (
                LATER,
                key::QUEUE_LATER,
                !by_need,
                Action::Move(row.number, true),
            ),
            ("✖", key::QUEUE_REMOVE, true, Action::Remove(row.number)),
        ] {
            let text = tr(text, lang);
            let button = ui.add_enabled(enabled, egui::Button::new(sign).small());
            let button = button.on_hover_text(text);
            if a11y::named_with(button, || format!("{text}, {}", row.call)).clicked() {
                *action = Some(chosen);
            }
        }
    });
}

fn render_row(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    row: &QueueRow,
    selected: bool,
    now: i64,
    action: &mut Option<Action>,
) {
    let lang = app.lang();
    let palette = ui.palette();
    let mark = row.rating.mark();
    let call = egui::RichText::new(format!("{}{}", row.call, mark.suffix()))
        .strong()
        .color(mark.color(&palette));
    let call = ui.push_id(("call", row.number), |ui| {
        ui.selectable_label(selected, call)
    });
    let call = a11y::named_with(call.inner, || format!("{}, {}", row.call, mark.name(lang)));
    if call
        .on_hover_text(tr(key::QUEUE_SELECT_HINT, lang))
        .clicked()
    {
        *action = Some(Action::Select(row.number));
    }
    ui.label(mark.name(lang));
    let place = [row.band.as_str(), row.mode.as_str()];
    ui.label(place.join(" ").trim());
    let heard = row.heard_at.map_or("—".to_string(), |at| age(now - at));
    ui.label(heard).on_hover_text(tr(key::HEARING_AGE, lang));
    let color = if row.readiness.is_ready() {
        palette.success
    } else {
        palette.text_muted
    };
    let sign = if row.readiness.is_ready() {
        "✔"
    } else {
        "–"
    };
    ui.colored_label(
        color,
        format!("{sign} {}", app.readiness_text(&row.readiness)),
    );
}
