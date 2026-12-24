// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zmiana jednego pola w zaznaczonych QSO z podglądem (`v1.6.0` #2, `2B`).

use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::log_cells::{BulkPlan, CellField};
use crate::core::qso::QsoRecord;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::{Palette, ThemeExt, primary_button, secondary_button};
use eframe::egui;
use egui::accesskit::Live;

const WINDOW_ID: &str = "bulk_edit_window";
/// Ile QSO z każdej listy pokazać; liczniki obejmują wszystkie.
const SHOWN_ROWS: usize = 200;

fn describe(qso: &QsoRecord) -> String {
    format!("{} · {} {}", qso.callsign, qso.qso_date, qso.time_on)
}

fn shown(text: String, lang: Language) -> String {
    if text.is_empty() {
        tr(key::HISTORY_NO_VALUE, lang).to_string()
    } else {
        text
    }
}

pub fn render_bulk_edit(app: &mut SpLogApp, ctx: &egui::Context) {
    app.poll_bulk_edit();
    let lang = app.gui.appearance.language;
    let Some(bulk) = &mut app.log_view.grid.bulk else {
        return;
    };
    let title = tr(key::BULK_TITLE, lang);
    let (mut open, mut save, mut cancel) = (true, false, false);
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([560.0, 420.0])
        .min_size([360.0, 220.0])
        .collapsible(false)
        .show(ctx, |ui| {
            let palette = ui.palette();
            let mut entered = false;
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(tr(key::BULK_FIELD, lang));
                let combo = egui::ComboBox::from_id_salt("bulk_edit_field")
                    .selected_text(tr(bulk.field.name(), lang))
                    .show_ui(ui, |ui| {
                        for field in CellField::ALL {
                            ui.selectable_value(&mut bulk.field, field, tr(field.name(), lang));
                        }
                    });
                a11y::link_label(&combo.response, &label);
                let label = ui.label(tr(key::BULK_VALUE, lang));
                let field = egui::TextEdit::singleline(&mut bulk.text)
                    .char_limit(500)
                    .desired_width(200.0);
                let value = a11y::labelled(ui.add(field), &label);
                if std::mem::take(&mut bulk.focus) {
                    value.request_focus();
                }
                entered = value.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            ui.separator();
            // Zapis tylko tego, co widać: podgląd musi dotyczyć bieżącego pola i wartości.
            let current = bulk.preview.as_ref().filter(|(request, _)| {
                bulk.pending.is_none() && request.field == bulk.field && request.text == bulk.text
            });
            let mut ready = 0;
            match current {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr(key::BULK_CHECKING, lang));
                    });
                }
                Some((_, Err(e))) => {
                    let text = Msg::new(key::HISTORY_READ_ERROR).arg("err", e).text(lang);
                    ui.colored_label(palette.danger, text);
                }
                Some((request, Ok(plan))) => {
                    ready = plan.accepted.len();
                    render_plan(ui, plan, request.field, &palette, lang);
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                let label = Msg::new(key::BULK_SAVE).arg("count", ready).text(lang);
                let button = ui.add_enabled(ready > 0, primary_button(&palette, label));
                // `Enter` w polu wartości przenosi do przycisku, więc zapis jest osobną decyzją.
                if entered && ready > 0 {
                    button.request_focus();
                }
                save = button.clicked();
                cancel = ui
                    .add(secondary_button(&palette, tr(key::BTN_CANCEL, lang)))
                    .clicked();
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if save {
        app.apply_bulk_edit();
    } else if cancel || !open {
        app.log_view.grid.bulk = None;
    }
}

fn render_plan(
    ui: &mut egui::Ui,
    plan: &BulkPlan,
    field: CellField,
    palette: &Palette,
    lang: Language,
) {
    let counts = Msg::new(key::BULK_COUNTS)
        .arg("accepted", plan.accepted.len())
        .arg("unchanged", plan.unchanged)
        .arg("rejected", plan.rejected.len())
        .text(lang);
    let summary = ui.strong(&counts);
    a11y::live_text(&summary, Live::Polite, &counts);
    let hidden = |all: usize| all.saturating_sub(SHOWN_ROWS);
    egui::ScrollArea::vertical()
        .max_height(260.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (qso, issue) in plan.rejected.iter().take(SHOWN_ROWS) {
                let text = format!("⚠ {}: {}", describe(qso), issue.msg().text(lang));
                ui.colored_label(palette.danger, text);
            }
            for (before, after) in plan.accepted.iter().take(SHOWN_ROWS) {
                let (old, new) = (field.text(before), field.text(after));
                let (old, new) = (shown(old, lang), shown(new, lang));
                ui.label(format!("{}: {old} → {new}", describe(before)));
            }
            let more = hidden(plan.rejected.len()) + hidden(plan.accepted.len());
            if more > 0 {
                ui.label(
                    Msg::new(key::HISTORY_MORE_ROWS)
                        .arg("count", more)
                        .text(lang),
                );
            }
        });
}
