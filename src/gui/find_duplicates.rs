// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::database::delta::BATCH_DELTA_LIMIT;
use crate::core::i18n::{Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::shortcuts::AppAction;
use crate::gui::state::duplicates::DuplicateGroups;
use crate::gui::theme::{ThemeExt, danger_button, secondary_button};
use eframe::egui;
use std::sync::mpsc::Receiver;

/// Szuka duplikatów w tle: w dużym dzienniku zapytanie trwa, a okno ma działać.
fn start_search(app: &mut SpLogApp) {
    // Jedno szukanie naraz; zmiana warunku w trakcie czeka na jego koniec (`RD-4-LOW-01`).
    if app.duplicates.search.is_some() {
        app.duplicates.search_again = true;
        return;
    }
    app.duplicates.search_again = false;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let (db, wake) = (app.services.db.clone(), app.repaint_waker());
    let (journal, match_date) = (app.active_journal.id.clone(), app.duplicates.match_date);
    app.duplicates.confirm_delete = false;
    let worker = std::thread::Builder::new().name("duplicates".to_string());
    let spawned = worker.spawn(move || {
        let found = db.read_blocking(move |db| db.find_duplicate_qsos(&journal, match_date));
        if sender.send(found).is_ok() {
            wake();
        }
    });
    match spawned {
        Ok(_) => app.duplicates.search = Some(receiver),
        Err(e) => search_failed(app, &e),
    }
}

fn poll_search(app: &mut SpLogApp) {
    use std::sync::mpsc::TryRecvError;
    let found = match app.duplicates.search.as_ref().map(Receiver::try_recv) {
        None | Some(Err(TryRecvError::Empty)) => return,
        Some(Ok(found)) => found,
        Some(Err(TryRecvError::Disconnected)) => {
            app.duplicates.search = None;
            search_failed(app, &"the search stopped");
            return;
        }
    };
    app.duplicates.search = None;
    if std::mem::take(&mut app.duplicates.search_again) {
        start_search(app);
        return;
    }
    finish_search(app, found);
}

fn finish_search(app: &mut SpLogApp, found: DuplicateGroups) {
    let groups = match found {
        Ok(groups) => groups,
        Err(e) => return search_failed(app, &e),
    };
    let records: usize = groups.iter().map(Vec::len).sum();
    let msg = Msg::new(key::DUPLICATES_FOUND)
        .arg("groups", groups.len())
        .arg("records", records);
    app.duplicates.groups = groups;
    app.duplicates.selected_ids.clear();
    app.duplicates.status = Some(msg.text(app.gui.appearance.language));
}

fn search_failed(app: &mut SpLogApp, error: &dyn std::fmt::Display) {
    let msg = Msg::new(key::DUPLICATES_SEARCH_FAILED).arg("err", error);
    app.duplicates.status = Some(msg.text(app.gui.appearance.language));
}

fn delete_selected(app: &mut SpLogApp) {
    let mut ids: Vec<i64> = app.duplicates.selected_ids.iter().copied().collect();
    ids.sort_unstable();
    match app.delete_qsos(&ids) {
        Ok(deleted) => {
            app.say(Msg::new(key::DUPLICATES_DELETED).arg("count", deleted));
            app.duplicates.selected_ids.clear();
            start_search(app);
        }
        Err(e) => {
            let msg = Msg::new(key::DUPLICATES_DELETE_FAILED).arg("err", e);
            app.duplicates.status = Some(msg.text(app.gui.appearance.language));
        }
    }
}

/// Pytanie przed usunięciem, takie samo jak w tabeli dziennika.
fn render_confirmation(app: &mut SpLogApp, ctx: &egui::Context) {
    let count = app.duplicates.selected_ids.len();
    if !app.duplicates.confirm_delete || count == 0 {
        app.duplicates.confirm_delete = false;
        return;
    }
    let lang = app.gui.appearance.language;
    let (mut open, mut delete, mut cancel) = (true, false, false);
    egui::Window::new(tr(key::QSO_DELETE, lang))
        .id(egui::Id::new("duplicates_confirm_delete"))
        .open(&mut open)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            let palette = ui.palette();
            let large = count > BATCH_DELTA_LIMIT;
            let body = if large {
                Msg::new(key::LOG_CONFIRM_LARGE_DELETE_BODY).arg("limit", BATCH_DELTA_LIMIT)
            } else {
                Msg::new(key::LOG_CONFIRM_BULK_DELETE_BODY)
                    .arg("key", app.shortcut_label(AppAction::Undo))
            };
            ui.label(body.arg("count", count).text(lang));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let button = danger_button(&palette, format!("🗑 {}", tr(key::QSO_DELETE, lang)));
                let yes = ui.add(button);
                let no = ui.add(secondary_button(&palette, tr(key::BTN_CANCEL, lang)));
                // Zaznaczenie robi zwykle jeden przycisk, więc `Enter` trafia na „Anuluj”.
                let ours = [yes.id, no.id];
                if !ctx.memory(|m| m.focused().is_some_and(|id| ours.contains(&id))) {
                    no.request_focus();
                }
                (delete, cancel) = (yes.clicked(), no.clicked());
            });
        });
    if delete || cancel || !open {
        app.duplicates.confirm_delete = false;
    }
    if delete {
        delete_selected(app);
    }
}

pub fn render_find_duplicates_window(app: &mut SpLogApp, ctx: &egui::Context) {
    poll_search(app);
    if !app.duplicates.show_window {
        app.duplicates.confirm_delete = false;
        return;
    }

    let lang = app.gui.appearance.language;
    let mut is_open = app.duplicates.show_window;
    let mut close_requested = false;
    let mut scan_requested = false;
    let searching = app.duplicates.search.is_some();

    egui::Window::new(
        egui::RichText::new(tr(key::DUPLICATES_TITLE, lang))
            .size(14.0)
            .strong(),
    )
    .open(&mut is_open)
    .default_size([720.0, 520.0])
    .min_size([500.0, 350.0])
    .resizable(true)
    .show(ctx, |ui| {
        let palette = ui.palette();
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(tr(key::DUPLICATES_CRITERIA, lang)).strong());
                if ui
                    .checkbox(
                        &mut app.duplicates.match_date,
                        tr(key::DUPLICATES_SAME_DAY, lang),
                    )
                    .changed()
                {
                    scan_requested = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(
                            egui::RichText::new(tr(key::DUPLICATES_SCAN_BTN, lang))
                                .color(palette.accent)
                                .strong(),
                        )
                        .clicked()
                    {
                        scan_requested = true;
                    }
                });
            });

            ui.separator();

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(tr(key::DUPLICATES_QUICK_SELECT, lang))
                        .size(11.0)
                        .color(palette.text_muted),
                );
                if ui.button(tr(key::DUPLICATES_KEEP_OLDEST, lang)).clicked() {
                    app.duplicates.selected_ids.clear();
                    for group in &app.duplicates.groups {
                        for qso in group.iter().skip(1) {
                            if let Some(id) = qso.id {
                                app.duplicates.selected_ids.insert(id);
                            }
                        }
                    }
                }

                if ui.button(tr(key::DUPLICATES_KEEP_NEWEST, lang)).clicked() {
                    app.duplicates.selected_ids.clear();
                    for group in &app.duplicates.groups {
                        let count = group.len();
                        for qso in group.iter().take(count.saturating_sub(1)) {
                            if let Some(id) = qso.id {
                                app.duplicates.selected_ids.insert(id);
                            }
                        }
                    }
                }

                if ui
                    .button(tr(key::DUPLICATES_KEEP_CONFIRMED, lang))
                    .clicked()
                {
                    app.duplicates.selected_ids.clear();
                    for group in &app.duplicates.groups {
                        let has_confirmed = group.iter().any(|q| {
                            q.lotw_qsl_rcvd == "Y"
                                || q.lotw_qsl_rcvd == "V"
                                || q.eqsl_qsl_rcvd == "Y"
                                || q.qsl_rcvd == "Y"
                        });
                        if has_confirmed {
                            for qso in group {
                                let is_conf = qso.lotw_qsl_rcvd == "Y"
                                    || qso.lotw_qsl_rcvd == "V"
                                    || qso.eqsl_qsl_rcvd == "Y"
                                    || qso.qsl_rcvd == "Y";
                                if !is_conf && let Some(id) = qso.id {
                                    app.duplicates.selected_ids.insert(id);
                                }
                            }
                        }
                    }
                }

                if ui.button(tr(key::DUPLICATES_CLEAR_SEL, lang)).clicked() {
                    app.duplicates.selected_ids.clear();
                }
            });

            if searching {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let text = tr(key::DUPLICATES_SEARCHING, lang);
                    a11y::live_text(&ui.label(text), egui::accesskit::Live::Polite, text);
                });
            } else if let Some(ref st) = app.duplicates.status {
                ui.add_space(2.0);
                ui.label(egui::RichText::new(st).size(11.0).color(palette.warning));
            }

            ui.separator();

            if app.duplicates.groups.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.label(egui::RichText::new("✨").size(24.0));
                });
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(340.0)
                    .show(ui, |ui| {
                        for (grp_idx, group) in app.duplicates.groups.iter().enumerate() {
                            if group.is_empty() {
                                continue;
                            }
                            let first = &group[0];
                            ui.group(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "#{}: {} | {} | {}",
                                            grp_idx + 1,
                                            first.callsign,
                                            first.band,
                                            first.mode
                                        ))
                                        .strong()
                                        .color(palette.accent),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("({} QSO)", group.len()))
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                });

                                egui::Grid::new(format!("dup_grid_{grp_idx}"))
                                    .striped(true)
                                    .spacing([10.0, 3.0])
                                    .show(ui, |ui| {
                                        ui.label(egui::RichText::new("✔").strong().size(11.0));
                                        ui.label(egui::RichText::new("ID").strong().size(11.0));
                                        ui.label(
                                            egui::RichText::new(tr(key::QSO_DATE, lang))
                                                .strong()
                                                .size(11.0),
                                        );
                                        ui.label(
                                            egui::RichText::new(tr(key::QSO_TIME, lang))
                                                .strong()
                                                .size(11.0),
                                        );
                                        ui.label(
                                            egui::RichText::new("RST S/R").strong().size(11.0),
                                        );
                                        ui.label(egui::RichText::new("QSL").strong().size(11.0));
                                        ui.label(
                                            egui::RichText::new(tr(key::QSO_COMMENT, lang))
                                                .strong()
                                                .size(11.0),
                                        );
                                        ui.end_row();

                                        for qso in group {
                                            if let Some(id) = qso.id {
                                                let mut checked =
                                                    app.duplicates.selected_ids.contains(&id);
                                                let tick = ui.checkbox(&mut checked, "");
                                                let tick =
                                                    crate::gui::a11y::named_with(tick, || {
                                                        format!("#{id} {}", qso.callsign)
                                                    });
                                                if tick.changed() {
                                                    if checked {
                                                        app.duplicates.selected_ids.insert(id);
                                                    } else {
                                                        app.duplicates.selected_ids.remove(&id);
                                                    }
                                                }
                                                ui.label(format!("#{id}"));
                                                ui.label(&qso.qso_date);
                                                ui.label(&qso.time_on);
                                                ui.label(format!(
                                                    "{}/{}",
                                                    qso.rst_sent, qso.rst_rcvd
                                                ));

                                                let qsl_info = format!(
                                                    "LoTW:{} eQSL:{} QSL:{}",
                                                    qso.lotw_qsl_rcvd,
                                                    qso.eqsl_qsl_rcvd,
                                                    qso.qsl_rcvd
                                                );
                                                let qsl_color = if qso.lotw_qsl_rcvd == "Y"
                                                    || qso.eqsl_qsl_rcvd == "Y"
                                                    || qso.qsl_rcvd == "Y"
                                                {
                                                    palette.success
                                                } else {
                                                    palette.text_muted
                                                };
                                                ui.label(
                                                    egui::RichText::new(qsl_info)
                                                        .color(qsl_color)
                                                        .size(11.0),
                                                );
                                                ui.label(
                                                    egui::RichText::new(
                                                        qso.comment.as_deref().unwrap_or(""),
                                                    )
                                                    .size(11.0),
                                                );
                                                ui.end_row();
                                            }
                                        }
                                    });
                            });
                            ui.add_space(2.0);
                        }
                    });
            }

            ui.separator();

            ui.horizontal(|ui| {
                let sel_count = app.duplicates.selected_ids.len();
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        tr(key::DUPLICATES_SELECTED_COUNT, lang),
                        sel_count
                    ))
                    .strong(),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                        close_requested = true;
                    }

                    if sel_count > 0 {
                        let btn_text =
                            format!("{} ({})", tr(key::DUPLICATES_DELETE_BTN, lang), sel_count);
                        let text = egui::RichText::new(btn_text).color(palette.danger).strong();
                        if ui
                            .add_enabled(!searching, egui::Button::new(text))
                            .clicked()
                        {
                            app.duplicates.confirm_delete = true;
                        }
                    }
                });
            });
        });
    });

    if close_requested {
        is_open = false;
    }
    app.duplicates.show_window = is_open;

    if scan_requested {
        start_search(app);
    }
    render_confirmation(app, ctx);
}
