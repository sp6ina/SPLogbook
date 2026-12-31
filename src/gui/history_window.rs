// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Historia zmian” i pytanie o pola zmienione w międzyczasie (`v1.6.0` #2, `2B`).

use crate::core::database::ChangeOrigin;
use crate::core::database::history::{HistoryOp, RecordConflict};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::qso_change::{FieldChange, OnConflict, is_confirmation_field};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_history::{field_name, shown_value};
use crate::gui::app::app_large_delete::LargeAnswer;
use crate::gui::state::history::{HistoryEntry, HistoryLine, HistoryState, LargeStep, LogChange};
use crate::gui::theme::ThemeExt;
use eframe::egui;

const WINDOW_ID: &str = "change_history_window";
const CONFLICT_ID: &str = "change_conflict_window";
const LARGE_ID: &str = "large_undo_window";
/// Ile QSO ze sprzecznymi polami pokazać; reszta jest policzona.
const SHOWN_CONFLICTS: usize = 20;

/// Skąd przyszła zmiana, słownie.
#[must_use]
pub fn origin_name(origin: ChangeOrigin, lang: Language) -> String {
    let name = match origin {
        ChangeOrigin::Unknown => key::HISTORY_FROM_UNKNOWN,
        ChangeOrigin::Form => key::HISTORY_FROM_FORM,
        ChangeOrigin::Edit => key::HISTORY_FROM_EDIT,
        ChangeOrigin::BulkEdit => key::HISTORY_FROM_BULK_EDIT,
        ChangeOrigin::Delete => key::HISTORY_FROM_DELETE,
        ChangeOrigin::Import => key::HISTORY_FROM_IMPORT,
        ChangeOrigin::Api => return "REST API".to_string(),
        ChangeOrigin::Lan => key::HISTORY_FROM_LAN,
        ChangeOrigin::Wsjtx => return "WSJT-X".to_string(),
        ChangeOrigin::Js8call => return "JS8Call".to_string(),
        ChangeOrigin::Fldigi => return "FLDigi".to_string(),
        ChangeOrigin::Confirmation => key::HISTORY_FROM_QSL,
        ChangeOrigin::Journal => key::HISTORY_FROM_JOURNAL,
        ChangeOrigin::Version(_) => key::HISTORY_FROM_VERSION,
        ChangeOrigin::Undo(_) => key::HISTORY_FROM_UNDO,
        ChangeOrigin::Repair(_) => key::HISTORY_FROM_REPAIR,
        ChangeOrigin::RepairBack(_) | ChangeOrigin::RepairUndone(_) => {
            key::HISTORY_FROM_REPAIR_UNDO
        }
        ChangeOrigin::Redo(_) => key::HISTORY_FROM_REDO,
    };
    tr(name, lang).to_string()
}

fn change_text(change: &FieldChange, lang: Language) -> String {
    format!(
        "{}: {} → {}",
        field_name(&change.field, lang),
        shown_value(&change.before, lang),
        shown_value(&change.after, lang)
    )
}

fn line_text(line: &HistoryLine, lang: Language) -> String {
    let op = match line.op {
        HistoryOp::Added => key::HISTORY_OP_ADDED,
        HistoryOp::Changed => key::HISTORY_OP_CHANGED,
        HistoryOp::Deleted => key::HISTORY_OP_DELETED,
        HistoryOp::Batch => {
            return Msg::new(key::HISTORY_OP_BATCH)
                .arg("count", line.batch_count)
                .text(lang);
        }
    };
    format!("{}: {} · {}", tr(op, lang), line.callsign, line.qso_time)
}

pub fn render_history_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.log_view.history.window.is_open {
        return;
    }
    let lang = app.gui.appearance.language;
    let title = tr(key::HISTORY_TITLE, lang);
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .default_size([680.0, 520.0])
        .min_size([420.0, 260.0])
        .resizable(true)
        .show(ctx, |ui| render_history(app, ui, lang));
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if !open {
        app.log_view.history.window.is_open = false;
    }
}

fn render_history(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    let HistoryState { window, copies, .. } = &mut app.log_view.history;
    ui.horizontal_wrapped(|ui| {
        if let Some((_, call)) = &window.qso {
            ui.strong(Msg::new(key::HISTORY_OF_QSO).arg("call", call).text(lang));
            if ui.button(tr(key::HISTORY_WHOLE_JOURNAL, lang)).clicked() {
                window.open(None);
            }
        } else {
            let label = ui.label(tr(key::QSO_CALLSIGN, lang));
            let field = egui::TextEdit::singleline(&mut window.call)
                .id(egui::Id::new("change_history_call"))
                .char_limit(20)
                .desired_width(120.0);
            if a11y::labelled(ui.add(field), &label).changed() {
                window.pages.clear();
            }
        }
    });
    ui.separator();

    let mut restore_copy = None;
    let journal = &app.active_journal.id;
    let mut copies = copies
        .iter()
        .rev()
        .filter(|copy| window.qso.is_none() && copy.journal_id == *journal)
        .peekable();
    if copies.peek().is_some() {
        ui.label(tr(key::HISTORY_COPIES, lang));
        egui::ScrollArea::vertical()
            .id_salt("large_delete_copies")
            .max_height(96.0)
            .show(ui, |ui| {
                for copy in copies {
                    let title = Msg::new(key::HISTORY_COPY_LINE)
                        .arg("time", &copy.time)
                        .arg("count", copy.records.len())
                        .text(lang);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&title);
                        let label = tr(key::HISTORY_COPY_RESTORE, lang);
                        if a11y::named_with(ui.small_button(label), || format!("{label}: {title}"))
                            .clicked()
                        {
                            restore_copy = Some(copy.target);
                        }
                    });
                }
            });
        ui.separator();
    }

    let mut restore = None;
    let mut show_qso = None;
    let mut older_from = None;
    match &window.view {
        None => {
            ui.label(tr(key::HISTORY_LOADING, lang));
        }
        Some((_, Err(e))) => {
            let text = Msg::new(key::HISTORY_READ_ERROR).arg("err", e).text(lang);
            ui.colored_label(palette.danger, text);
        }
        Some((_, Ok(view))) => {
            older_from = view.older_from;
            if view.entries.is_empty() {
                ui.label(tr(key::HISTORY_EMPTY, lang));
            }
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - 36.0).max(120.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for entry in &view.entries {
                        render_entry(ui, entry, lang, &mut restore, &mut show_qso);
                    }
                });
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        let newer = egui::Button::new(tr(key::HISTORY_NEWER, lang));
        if ui.add_enabled(!window.pages.is_empty(), newer).clicked() {
            window.pages.pop();
        }
        let older = egui::Button::new(tr(key::HISTORY_OLDER, lang));
        if ui.add_enabled(older_from.is_some(), older).clicked()
            && let Some(from) = older_from
        {
            window.pages.push(from);
        }
        ui.label(
            Msg::new(key::HISTORY_PAGE)
                .arg("page", window.pages.len() + 1)
                .text(lang),
        );
    });

    if let Some(target) = restore_copy {
        app.change_large_delete(target, LargeStep::Restore, false);
    }
    if let Some((seq, after)) = restore {
        app.run_change(LogChange::Version { seq, after }, OnConflict::Ask);
    }
    if let Some(qso) = show_qso {
        app.log_view.history.window.open(Some(qso));
    }
}

fn render_entry(
    ui: &mut egui::Ui,
    entry: &HistoryEntry,
    lang: Language,
    restore: &mut Option<(i64, bool)>,
    show_qso: &mut Option<(i64, String)>,
) {
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.strong(format!(
            "{} UTC · {}",
            entry.time,
            origin_name(entry.origin, lang)
        ));
        for line in &entry.lines {
            let title = line_text(line, lang);
            ui.label(&title);
            for change in &line.changes {
                ui.indent(("history_change", line.seq, &change.field), |ui| {
                    ui.label(change_text(change, lang));
                });
            }
            if !line.has_before && !line.has_after {
                continue;
            }
            // Przywrócenie wersji nie rusza potwierdzeń ani oznaczeń wysyłki.
            let kept = line
                .changes
                .iter()
                .filter(|change| is_confirmation_field(&change.field))
                .count();
            let restorable = kept == 0 || kept < line.changes.len();
            if kept > 0 {
                ui.weak(tr(key::HISTORY_KEEPS_CONFIRMATIONS, lang));
            }
            ui.horizontal_wrapped(|ui| {
                for (shown, label, after) in [
                    (
                        line.has_before && restorable,
                        key::HISTORY_RESTORE_BEFORE,
                        false,
                    ),
                    (
                        line.has_after && restorable,
                        key::HISTORY_RESTORE_AFTER,
                        true,
                    ),
                ] {
                    let label = tr(label, lang);
                    if shown
                        && a11y::named_with(ui.small_button(label), || format!("{label}: {title}"))
                            .clicked()
                    {
                        *restore = Some((line.seq, after));
                    }
                }
                let label = tr(key::HISTORY_ONLY_THIS, lang);
                if a11y::named_with(ui.small_button(label), || {
                    format!("{label}: {}", line.callsign)
                })
                .clicked()
                {
                    *show_qso = Some((line.qso_id, line.callsign.clone()));
                }
            });
        }
        if entry.total > entry.lines.len() {
            let more = entry.total - entry.lines.len();
            ui.label(
                Msg::new(key::HISTORY_MORE_ROWS)
                    .arg("count", more)
                    .text(lang),
            );
        }
    });
}

/// Pytanie o pola, które zmieniły się w międzyczasie: obie wartości i jawna decyzja.
pub fn render_conflict_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(pending) = &app.log_view.history.conflict else {
        return;
    };
    let lang = app.gui.appearance.language;
    let title = tr(key::CONFLICT_TITLE, lang);
    let mut open = true;
    let mut answer = None;
    egui::Window::new(title)
        .id(egui::Id::new(CONFLICT_ID))
        .open(&mut open)
        .collapsible(false)
        .order(egui::Order::Foreground)
        .default_size([520.0, 320.0])
        .show(ctx, |ui| {
            ui.label(tr(key::CONFLICT_BODY, lang));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for conflict in pending.conflicts.iter().take(SHOWN_CONFLICTS) {
                        render_record_conflict(ui, conflict, lang);
                    }
                    let more = pending.conflicts.len().saturating_sub(SHOWN_CONFLICTS);
                    if more > 0 {
                        ui.label(
                            Msg::new(key::HISTORY_MORE_ROWS)
                                .arg("count", more)
                                .text(lang),
                        );
                    }
                });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(key::CONFLICT_USE_MINE, lang)).clicked() {
                    answer = Some(Some(OnConflict::Overwrite));
                }
                if ui.button(tr(key::CONFLICT_KEEP_CURRENT, lang)).clicked() {
                    answer = Some(Some(OnConflict::Keep));
                }
                if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    answer = Some(None);
                }
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(CONFLICT_ID), title);
    if !open {
        answer = Some(None);
    }
    if let Some(answer) = answer {
        app.answer_conflict(answer);
    }
}

/// Duże usunięcie, którego nie udało się cofnąć albo ponowić: powód i jawna decyzja.
pub fn render_large_question(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(question) = &app.log_view.history.large else {
        return;
    };
    let lang = app.gui.appearance.language;
    let title = tr(key::LARGE_UNDO_TITLE, lang);
    let mut open = true;
    let mut answer = None;
    egui::Window::new(title)
        .id(egui::Id::new(LARGE_ID))
        .open(&mut open)
        .collapsible(false)
        .order(egui::Order::Foreground)
        .default_width(520.0)
        .show(ctx, |ui| {
            ui.label(&question.reason);
            ui.label(tr(key::LARGE_UNDO_COPY_STAYS, lang));
            // Z okna historii nie ma czego pomijać: polecenie nie dotyczy stosu.
            let on_stack = question.step != LargeStep::Restore;
            if on_stack {
                ui.label(tr(key::LARGE_UNDO_SKIP_HINT, lang));
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (shown, label, choice) in [
                    (
                        question.rest > 0,
                        key::LARGE_UNDO_RESTORE_REST,
                        LargeAnswer::RestoreRest,
                    ),
                    (true, key::LARGE_UNDO_LEAVE, LargeAnswer::Leave),
                    (on_stack, key::LARGE_UNDO_SKIP, LargeAnswer::Skip),
                ] {
                    if shown && ui.button(tr(label, lang)).clicked() {
                        answer = Some(choice);
                    }
                }
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(LARGE_ID), title);
    if !open {
        answer = Some(LargeAnswer::Leave);
    }
    if let Some(answer) = answer {
        app.answer_large_question(answer);
    }
}

fn render_record_conflict(ui: &mut egui::Ui, conflict: &RecordConflict, lang: Language) {
    ui.strong(&conflict.callsign);
    for field in &conflict.fields {
        let text = Msg::new(key::CONFLICT_FIELD)
            .arg("field", field_name(&field.field, lang))
            .arg("base", shown_value(&field.base, lang))
            .arg("mine", shown_value(&field.wanted, lang))
            .arg("current", shown_value(&field.current, lang));
        ui.label(text.text(lang));
    }
}
