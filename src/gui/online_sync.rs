// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cloud::lotw::detect_tqsl_path;
use crate::core::i18n::{Msg, key, tr};
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub use crate::gui::state::SyncTab;

/// Kompaktowe okno dialogowe synchronizacji z serwisami online i ARRL LoTW
pub fn render_online_sync_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.online.show_online_sync_window {
        return;
    }

    let lang = app.gui.appearance.language;
    let mut is_open = app.online.show_online_sync_window;
    let mut close_req = false;

    let screen_height = ctx.content_rect().height();
    let max_h = (screen_height * 0.82).min(520.0);

    let mut active_tab = app.online.active_tab;
    let mut plan_action: Option<InterruptedPlanAction> = None;

    egui::Window::new(format!("🌐 {}", tr(key::SYNC_TITLE, lang)))
        .open(&mut is_open)
        .default_size([640.0, 420.0])
        .max_height(max_h)
        .resizable(true)
        .show(ctx, |ui| {
            let palette = ui.palette();
            ui.vertical(|ui| {
                // Nagłówek i status
                ui.horizontal(|ui| {
                    ui.heading(egui::RichText::new(tr(key::SYNC_WINDOW_TITLE, lang)).size(15.0).color(palette.accent));
                });
                ui.separator();

                // Pasek zakładek (Tabs)
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut active_tab, SyncTab::Lotw, "🏆 LoTW");
                    ui.selectable_value(&mut active_tab, SyncTab::Eqsl, "📨 eQSL.cc");
                    ui.selectable_value(&mut active_tab, SyncTab::Clublog, "📡 Club Log");
                    ui.selectable_value(&mut active_tab, SyncTab::QrzHamqth, "📖 QRZ & HamQTH");
                    ui.selectable_value(&mut active_tab, SyncTab::CloudlogHrdlog, "☁ Cloudlog / HRDLog");
                    ui.selectable_value(&mut active_tab, SyncTab::Fldigi, "💻 FLDigi");
                    ui.selectable_value(&mut active_tab, SyncTab::Js8Call, "📻 JS8Call");
                    ui.selectable_value(&mut active_tab, SyncTab::PskReporter, "📡 PSK Reporter");
                    ui.selectable_value(&mut active_tab, SyncTab::N1mm, "📻 N1MM Broadcast");
                    ui.selectable_value(&mut active_tab, SyncTab::Databases, tr(key::SYNC_TAB_DATABASES, lang));
                    ui.selectable_value(&mut active_tab, SyncTab::Queue, tr(key::SYNC_TAB_QUEUE, lang));
                    ui.selectable_value(&mut active_tab, SyncTab::Logs, Msg::new(key::SYNC_TAB_LOGS).arg("count", app.online.online_sync_logs.len()).text(lang));
                });
                ui.separator();

                // Zawartość aktywnej zakładki w przewijanym obszarze o kontrolowanej wysokości
                egui::ScrollArea::vertical()
                    .max_height(max_h - 135.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match active_tab {
                            SyncTab::Lotw => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_LOTW, lang)).strong().size(13.0).color(palette.warning));
                                    ui.separator();

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_TQSL_PATH, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.lotw_tqsl_path).desired_width(260.0));
                                        if ui.button(tr(key::SYNC_DETECT_BTN, lang)).clicked() {
                                            if let Some(detected) = detect_tqsl_path() {
                                                app.config.lotw_tqsl_path = detected.to_string_lossy().to_string();
                                                app.online.online_sync_logs.push(Msg::new(key::SYNC_TQSL_DETECTED).arg("path", &app.config.lotw_tqsl_path).text(lang));
                                            } else {
                                                app.online.online_sync_logs.push(tr(key::SYNC_TQSL_NOT_FOUND, lang).to_string());
                                            }
                                        }
                                    });

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_STATION_LOCATION, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.lotw_station_name).desired_width(180.0));
                                    });

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_LOTW_LOGIN, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.lotw_username).desired_width(120.0));
                                        ui.add_space(10.0);
                                        ui.label(tr(key::SYNC_PASSWORD, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.lotw_password).password(true).desired_width(120.0));
                                    });

                                    ui.add_space(6.0);
                                    let lotw_busy = app.online.lotw_download_busy.load(std::sync::atomic::Ordering::SeqCst);
                                    if lotw_busy {
                                        crate::gui::theme::status_badge(ui, &palette, crate::gui::theme::StatusKind::Busy, tr(key::SYNC_IN_PROGRESS, lang));
                                    }
                                    ui.horizontal(|ui| {
                                        if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::Lotw, egui::RichText::new(format!("📤 {}", tr(key::SYNC_LOTW_TQSL, lang))).strong()) {
                                            if app.config.lotw_tqsl_path.trim().is_empty() {
                                                app.online.online_sync_logs.push(tr(key::SYNC_TQSL_NOT_FOUND, lang).to_string());
                                            } else {
                                                let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                                crate::gui::online_sync_upload::start_upload(
                                                    app,
                                                    crate::cloud::upload_plan::UploadTarget::Lotw,
                                                    crate::gui::online_sync_upload::Transport::Tqsl,
                                                    credentials,
                                                    lang,
                                                );
                                            }
                                        }

                                        if ui.add_enabled(!lotw_busy, egui::Button::new(egui::RichText::new(format!("📥 {}", tr(key::SYNC_LOTW_DOWNLOAD, lang))))).clicked() {
                                            if app.config.lotw_username.is_empty() || app.config.lotw_password.is_empty() {
                                                app.online.online_sync_logs.push(tr(key::SYNC_LOTW_MISSING_CREDS, lang).to_string());
                                            } else {
                                                let tx = app.online.sync_log_tx.clone();
                                                let busy_guard = app.online.begin_lotw_download();
                                                let user = app.config.lotw_username.clone();
                                                let pass = app.config.lotw_password.clone();
                                                let db = app.services.db.clone();
                                                let journal_id = app.active_journal.id.clone();
                                                tokio::spawn(async move {
                                                    let _busy_guard = busy_guard;
                                                    let _ = tx.send((tr(key::SYNC_LOTW_DOWNLOADING, lang).to_string(), false));
                                                    let lotw_client = crate::cloud::lotw::LotwClient::new(&user, &pass);
                                                    let report_res = lotw_client.fetch_confirmations(None)
                                                        .await
                                                        .map_err(|e| e.to_string());
                                                    match report_res {
                                                        Ok(adif) => {
                                                            // STAGE-V140-S1: paczki po QSL_MATCH_CHUNK_SIZE; `10B.1b` (B-03): każda
                                                            // paczka to zadanie pisarza `DbHandle` (SwapGuard), delty po COMMIT
                                                            // aktualizują indeks, dyplomy i strony — bez pełnej przebudowy.
                                                            let outcome = tokio::task::spawn_blocking(move || {
                                                                let confs = crate::cloud::lotw::parse_lotw_confirmations(&adif);
                                                                crate::core::database::qsl::apply_lotw_confirmations_via_handle(&db, &journal_id, &confs, |_| {})
                                                                    .map_err(|e| e.to_string())
                                                            })
                                                            .await
                                                            .map_err(|e| e.to_string())
                                                            .and_then(|result| result);
                                                            match outcome {
                                                                Ok(report) => {
                                                                    let _ = tx.send((Msg::new(key::SYNC_LOTW_DOWNLOAD_SUCCESS).arg("count", report.confirmations).arg("updated", report.matched).text(lang), true));
                                                                    if report.unmatched + report.ambiguous > 0 {
                                                                        let _ = tx.send((Msg::new(key::SYNC_QSL_MATCH_SKIPPED).arg("service", "LoTW").arg("unmatched", report.unmatched).arg("ambiguous", report.ambiguous).text(lang), false));
                                                                    }
                                                                }
                                                                Err(e) => {
                                                                    let _ = tx.send((Msg::new(key::SYNC_LOTW_ERROR).arg("err", &e).text(lang), false));
                                                                }
                                                            }
                                                        }
                                                        Err(e) => {
                                                            let _ = tx.send((Msg::new(key::SYNC_LOTW_ERROR).arg("err", &e).text(lang), false));
                                                        }
                                                    }
                                                });
                                            }
                                        }
                                    });
                                });
                            }
                            SyncTab::Eqsl => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_EQSL, lang)).strong().size(13.0).color(palette.accent));
                                    ui.separator();

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_EQSL_USER, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.eqsl_username).desired_width(120.0));
                                        ui.add_space(10.0);
                                        ui.label(tr(key::SYNC_EQSL_PASSWORD, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.eqsl_password).password(true).desired_width(120.0));
                                    });

                                    ui.add_space(6.0);
                                    let eqsl_busy = app.online.eqsl_download_busy.load(std::sync::atomic::Ordering::SeqCst);
                                    if eqsl_busy {
                                        crate::gui::theme::status_badge(ui, &palette, crate::gui::theme::StatusKind::Busy, tr(key::SYNC_IN_PROGRESS, lang));
                                    }
                                    ui.horizontal(|ui| {
                                        if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::Eqsl, format!("📤 {}", tr(key::SYNC_EQSL_UPLOAD, lang))) {
                                            if app.config.eqsl_username.is_empty() || app.config.eqsl_password.is_empty() {
                                                app.online.online_sync_logs.push(tr(key::SYNC_EQSL_MISSING_CREDS, lang).to_string());
                                            } else {
                                                let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                                crate::gui::online_sync_upload::start_upload(
                                                    app,
                                                    crate::cloud::upload_plan::UploadTarget::Eqsl,
                                                    crate::gui::online_sync_upload::Transport::Eqsl,
                                                    credentials,
                                                    lang,
                                                );
                                            }
                                        }
                                        if ui.add_enabled(!eqsl_busy, egui::Button::new(format!("📥 {}", tr(key::SYNC_EQSL_DOWNLOAD, lang)))).clicked() {
                                            if app.config.eqsl_username.is_empty() || app.config.eqsl_password.is_empty() {
                                                app.online.online_sync_logs.push(tr(key::SYNC_EQSL_MISSING_CREDS, lang).to_string());
                                            } else {
                                                let tx = app.online.sync_log_tx.clone();
                                                let busy_guard = app.online.begin_eqsl_download();
                                                let user = app.config.eqsl_username.clone();
                                                let pass = app.config.eqsl_password.clone();
                                                let db = app.services.db.clone();
                                                let journal_id = app.active_journal.id.clone();
                                                tokio::spawn(async move {
                                                    let _busy_guard = busy_guard;
                                                    let client = crate::cloud::eqsl::EqslClient::new(user, pass);
                                                    let _ = tx.send((tr(key::SYNC_EQSL_DOWNLOADING_INBOX, lang).to_string(), false));
                                                    match client.download_inbox_adif().await {
                                                        Ok(adif) => {
                                                            // STAGE-V140-S1: paczki po QSL_MATCH_CHUNK_SIZE; `10B.1b` (B-03): każda
                                                            // paczka to zadanie pisarza `DbHandle` (SwapGuard), delty po COMMIT
                                                            // aktualizują indeks, dyplomy i strony — bez pełnej przebudowy.
                                                            let outcome = tokio::task::spawn_blocking(move || {
                                                                let qsos = crate::core::adif::parse_adif(&adif);
                                                                crate::core::database::qsl::apply_eqsl_confirmations_via_handle(&db, &journal_id, &qsos, |_| {})
                                                                    .map_err(|e| e.to_string())
                                                            })
                                                            .await
                                                            .map_err(|e| e.to_string())
                                                            .and_then(|result| result);
                                                            match outcome {
                                                                Ok(report) => {
                                                                    let _ = tx.send((Msg::new(key::SYNC_EQSL_DOWNLOAD_SUCCESS).arg("count", report.confirmations).arg("updated", report.matched).text(lang), true));
                                                                    if report.unmatched + report.ambiguous > 0 {
                                                                        let _ = tx.send((Msg::new(key::SYNC_QSL_MATCH_SKIPPED).arg("service", "eQSL").arg("unmatched", report.unmatched).arg("ambiguous", report.ambiguous).text(lang), false));
                                                                    }
                                                                }
                                                                Err(e) => {
                                                                    let _ = tx.send((Msg::new(key::SYNC_EQSL_ERROR).arg("err", &e).text(lang), false));
                                                                }
                                                            }
                                                        }
                                                        Err(e) => {
                                                            let _ = tx.send((Msg::new(key::SYNC_EQSL_ERROR).arg("err", &e).text(lang), false));
                                                        }
                                                    }
                                                });
                                            }
                                        }
                                    });
                                });
                            }
                            SyncTab::Clublog => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_CLUBLOG, lang)).strong().size(13.0).color(palette.success));
                                    ui.separator();

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_CALLSIGN, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.clublog_callsign).desired_width(100.0));
                                        ui.add_space(10.0);
                                        ui.label(tr(key::WIZARD_EMAIL, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.clublog_email).desired_width(160.0));
                                    });

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_PASSWORD, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.clublog_password).password(true).desired_width(120.0));
                                        ui.add_space(10.0);
                                        ui.label(tr(key::SYNC_API_KEY_OPTIONAL, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.clublog_api_key).desired_width(140.0));
                                    });

                                    ui.add_space(4.0);
                                    ui.checkbox(&mut app.config.live_auto_upload_clublog, tr(key::SYNC_LIVE_AUTO_UPLOAD_CLUBLOG, lang));

                                    ui.add_space(6.0);
                                    if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::ClubLog, format!("📤 {}", tr(key::SYNC_CLUBLOG_UPLOAD, lang))) {
                                        if app.config.clublog_callsign.is_empty() || app.config.clublog_password.is_empty() {
                                            app.online.online_sync_logs.push(tr(key::SYNC_CLUBLOG_MISSING_CREDS, lang).to_string());
                                        } else {
                                            let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                            crate::gui::online_sync_upload::start_upload(
                                                app,
                                                crate::cloud::upload_plan::UploadTarget::ClubLog,
                                                crate::gui::online_sync_upload::Transport::AdifRequest,
                                                credentials,
                                                lang,
                                            );
                                        }
                                    }
                                });
                            }
                            SyncTab::QrzHamqth => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_QRZ, lang)).strong().size(13.0).color(palette.series(6)));
                                    ui.separator();

                                    ui.checkbox(&mut app.config.qrz_auto_lookup, tr(key::SYNC_AUTO_LOOKUP, lang));
                                    ui.checkbox(&mut app.config.live_auto_upload_qrz, tr(key::SYNC_LIVE_AUTO_UPLOAD_QRZ, lang));

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_QRZ_LOGIN, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.qrz_username).desired_width(120.0));
                                        ui.add_space(10.0);
                                        ui.label(tr(key::SYNC_QRZ_PASSWORD, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.qrz_password).password(true).desired_width(120.0));
                                    });

                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_QRZ_API_KEY, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.qrz_api_key).desired_width(220.0));
                                    });

                                    ui.add_space(4.0);
                                    if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::Qrz, format!("📤 {}", tr(key::SYNC_QRZ_UPLOAD, lang))) {
                                        if app.config.qrz_api_key.is_empty() {
                                            app.online.online_sync_logs.push(tr(key::SYNC_QRZ_MISSING_API_KEY, lang).to_string());
                                        } else {
                                            let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                            crate::gui::online_sync_upload::start_upload(
                                                app,
                                                crate::cloud::upload_plan::UploadTarget::Qrz,
                                                crate::gui::online_sync_upload::Transport::AdifRequest,
                                                credentials,
                                                lang,
                                            );
                                        }
                                    }
                                });

                                ui.add_space(6.0);

                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_HAMQTH, lang)).strong().size(13.0).color(palette.series(1)));
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_HAMQTH_LOGIN, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.hamqth_username).desired_width(120.0));
                                        ui.add_space(10.0);
                                        ui.label(tr(key::SYNC_HAMQTH_PASSWORD, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.hamqth_password).password(true).desired_width(120.0));
                                    });
                                    if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::HamQth, tr(key::SYNC_HAMQTH_UPLOAD_BTN, lang)) {
                                        if app.config.hamqth_username.is_empty() || app.config.hamqth_password.is_empty() {
                                            app.online.online_sync_logs.push(tr(key::SYNC_HAMQTH_MISSING_CREDS, lang).to_string());
                                        } else {
                                            let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                            crate::gui::online_sync_upload::start_upload(
                                                app,
                                                crate::cloud::upload_plan::UploadTarget::HamQth,
                                                crate::gui::online_sync_upload::Transport::PerQso,
                                                credentials,
                                                lang,
                                            );
                                        }
                                    }
                                });

                                ui.add_space(6.0);

                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_CALLBOOK_AGG, lang)).strong().size(13.0).color(palette.series(7)));
                                    ui.separator();
                                    let mut cache_changed = ui
                                        .checkbox(
                                            &mut app.config.callbook_cache_enabled,
                                            tr(key::SYNC_CACHE_ENABLE, lang),
                                        )
                                        .changed();
                                    if app.config.callbook_cache_enabled {
                                        ui.horizontal(|ui| {
                                            ui.label(tr(key::SYNC_CACHE_TTL_DAYS, lang));
                                            if ui
                                                .add(
                                                    egui::DragValue::new(
                                                        &mut app.config.callbook_cache_ttl_days,
                                                    )
                                                    .range(1..=365)
                                                    .speed(0.1),
                                                )
                                                .changed()
                                            {
                                                cache_changed = true;
                                            }
                                        });
                                    }
                                    if cache_changed {
                                        app.reload_local_callbook();
                                        app.save_station_config();
                                    }
                                    ui.add_space(4.0);
                                    ui.label(tr(key::SYNC_SOURCE_PRIORITY, lang));
                                    let mut move_up: Option<usize> = None;
                                    let mut move_down: Option<usize> = None;
                                    let len = app.config.callbook_priority.len();
                                    for (i, src) in app.config.callbook_priority.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(format!("{}. {}", i + 1, callbook_source_label(*src, lang)));
                                            if i > 0 && ui.small_button("▲").clicked() {
                                                move_up = Some(i);
                                            }
                                            if i + 1 < len && ui.small_button("▼").clicked() {
                                                move_down = Some(i);
                                            }
                                        });
                                    }
                                    if let Some(i) = move_up {
                                        app.config.callbook_priority.swap(i, i - 1);
                                    }
                                    if let Some(i) = move_down {
                                        app.config.callbook_priority.swap(i, i + 1);
                                    }
                                    if ui.button(tr(key::SYNC_RESET_PRIORITY_BTN, lang)).clicked() {
                                        app.config.callbook_priority = crate::core::callbook::default_callbook_priority();
                                    }
                                });
                            }
                            SyncTab::CloudlogHrdlog => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_CLOUDLOG, lang)).strong().size(13.0).color(palette.accent));
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_SERVER_URL, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.cloudlog_url).desired_width(220.0).hint_text("https://cloudlog.twojadomena.pl"));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_CLOUDLOG_API_KEY, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.cloudlog_api_key).password(true).desired_width(220.0));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_CLOUDLOG_STATION_ID, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.cloudlog_station_id).desired_width(80.0).hint_text("1"));
                                    });
                                    if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::Cloudlog, tr(key::SYNC_CLOUDLOG_UPLOAD_BTN, lang)) {
                                        if app.config.cloudlog_url.trim().is_empty() || app.config.cloudlog_api_key.trim().is_empty() {
                                            app.online.online_sync_logs.push(tr(key::SYNC_CLOUDLOG_MISSING_CREDS, lang).to_string());
                                        } else {
                                            let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                            crate::gui::online_sync_upload::start_upload(
                                                app,
                                                crate::cloud::upload_plan::UploadTarget::Cloudlog,
                                                crate::gui::online_sync_upload::Transport::PerQso,
                                                credentials,
                                                lang,
                                            );
                                        }
                                    }
                                });

                                ui.add_space(6.0);

                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_HRDLOG, lang)).strong().size(13.0).color(palette.warning));
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_CALLSIGN, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.hrdlog_username).desired_width(100.0));
                                        ui.add_space(10.0);
                                        ui.label("Upload Code:");
                                        ui.add(egui::TextEdit::singleline(&mut app.config.hrdlog_upload_code).password(true).desired_width(120.0));
                                    });
                                    if upload_button(ui, app, crate::cloud::upload_plan::UploadTarget::HrdLog, tr(key::SYNC_HRDLOG_UPLOAD_BTN, lang)) {
                                        if app.config.hrdlog_username.trim().is_empty() || app.config.hrdlog_upload_code.trim().is_empty() {
                                            app.online.online_sync_logs.push(tr(key::SYNC_HRDLOG_MISSING_CREDS, lang).to_string());
                                        } else {
                                            let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(app);
                                            crate::gui::online_sync_upload::start_upload(
                                                app,
                                                crate::cloud::upload_plan::UploadTarget::HrdLog,
                                                crate::gui::online_sync_upload::Transport::PerQso,
                                                credentials,
                                                lang,
                                            );
                                        }
                                    }
                                });
                            }
                            SyncTab::N1mm => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_N1MM, lang)).strong().size(13.0).color(palette.accent));
                                    ui.separator();
                                    if ui.checkbox(&mut app.config.n1mm_broadcast_enabled, tr(key::SYNC_N1MM_ENABLE, lang)).changed() {
                                        app.save_station_config();
                                    }
                                    ui.label(egui::RichText::new(tr(key::SYNC_N1MM_DESCRIPTION, lang)).small().color(palette.text_muted));
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::SYNC_LISTEN_ADDRESS, lang));
                                        ui.add(egui::TextEdit::singleline(&mut app.config.n1mm_broadcast_host).desired_width(140.0));
                                        ui.label("Port:");
                                        ui.add(egui::DragValue::new(&mut app.config.n1mm_broadcast_port).range(1..=65535));
                                    });
                        ui.label(egui::RichText::new(Msg::new(key::SYNC_N1MM_DEFAULT_HINT).arg("port", crate::digital::n1mm::N1MM_DEFAULT_PORT).text(lang)).small().color(palette.text_muted));
                                    ui.add_space(6.0);
                                    if ui.button(tr(key::SYNC_SAVE_SETTINGS_BTN, lang)).clicked() {
                                        app.save_station_config();
                                        app.online.online_sync_logs.push(tr(key::SYNC_N1MM_SAVED, lang).to_string());
                                    }
                                });
                            }
                            SyncTab::Databases => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_REFERENCE_DATA, lang)).strong().size(13.0).color(palette.success));
                                    ui.separator();
                                    ui.label(tr(key::SYNC_REF_DATA_DESC, lang));
                                    ui.add_space(4.0);
                                    if ui.button(egui::RichText::new(tr(key::SYNC_REF_DATA_UPDATE_BTN, lang)).strong()).clicked() {
                                        app.trigger_database_update();
                                        app.online.online_sync_logs.push(tr(key::SYNC_REF_DATA_STARTED, lang).to_string());
                                    }
                                });
                            }
                            SyncTab::Fldigi => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_FLDIGI, lang)).strong().size(13.0).color(palette.accent));
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        ui.label("Host FLDigi XML-RPC:");
                                        ui.add(egui::TextEdit::singleline(&mut app.config.fldigi_host).desired_width(120.0));
                                        ui.add_space(10.0);
                                        ui.label("Port XML-RPC:");
                                        let mut port_str = app.config.fldigi_port.to_string();
                                        if ui.add(egui::TextEdit::singleline(&mut port_str).desired_width(60.0)).changed()
                                            && let Ok(p) = port_str.trim().parse::<u16>() {
                                                app.config.fldigi_port = p;
                                            }
                                    });
                                    ui.add_space(6.0);
                                    if ui.button(tr(key::SYNC_FLDIGI_TEST_BTN, lang)).clicked() {
                                        let host = app.config.fldigi_host.clone();
                                        let port = app.config.fldigi_port;
                                        let sync_tx = app.online.sync_log_tx.clone();
                                        tokio::spawn(async move {
                                            let client = crate::digital::fldigi::FldigiClient::new(&host, port);
                                            match client.get_version().await {
                                                Ok(v) => {
                                                    log::info!("FLDigi connected: {v}");
                                                    let _ = sync_tx.send((Msg::new(key::SYNC_FLDIGI_CONNECTED).arg("version", &v).text(lang), false));
                                                }
                                                Err(e) => {
                                                    log::warn!("FLDigi error: {e}");
                                                    let _ = sync_tx.send((Msg::new(key::SYNC_FLDIGI_ERROR).arg("err", &e).text(lang), false));
                                                }
                                            }
                                        });
                                        app.save_station_config();
                                        app.restart_fldigi();
                                        app.digital.fldigi_test_result = Some(Msg::new(key::SYNC_FLDIGI_QUERY_SENT).arg("host", &app.config.fldigi_host).arg("port", app.config.fldigi_port).text(lang));
                                    }
                                    if let Some(ref res) = app.digital.fldigi_test_result {
                                        ui.colored_label(palette.accent, res);
                                    }
                                    ui.separator();
                                    crate::gui::fldigi_panel::settings(app, ui);
                                });
                            }
                            SyncTab::Js8Call => {
                                ui.group(|ui| {
                                    ui.label(
                                        egui::RichText::new(tr(key::WIZARD_ENABLE_JS8CALL, lang))
                                            .strong()
                                            .size(13.0)
                                            .color(palette.accent),
                                    );
                                    ui.separator();
                                    if ui
                                        .checkbox(
                                            &mut app.digital.js8call_enabled,
                                            tr(key::WIZARD_ENABLE_JS8CALL, lang),
                                        )
                                        .changed()
                                    {
                                        if app.digital.js8call_enabled {
                                            app.start_js8call_listener();
                                        } else {
                                            app.stop_js8call_listener();
                                        }
                                        app.save_station_config();
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label("Host:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut app.digital.js8call_host)
                                                .desired_width(140.0),
                                        );
                                        ui.label("Port:");
                                        ui.add(
                                            egui::DragValue::new(&mut app.digital.js8call_port)
                                                .range(1..=65535),
                                        );
                                    });
                                    if app.digital.js8call_enabled {
                                        ui.add_space(4.0);
                                        ui.label(app.digital.js8call_status_text(lang));
                                    }
                                    ui.separator();
                                    crate::gui::js8_panel::settings(app, ui);
                                    ui.add_space(6.0);
                                    if ui.button(tr(key::SYNC_SAVE_SETTINGS_BTN, lang)).clicked() {
                                        app.save_station_config();
                                        if app.digital.js8call_enabled {
                                            app.stop_js8call_listener();
                                            app.start_js8call_listener();
                                        }
                                    }
                                });
                            }
                            SyncTab::PskReporter => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_TAB_PSK_REPORTER, lang)).strong().size(13.0).color(palette.warning));
                                    ui.separator();
                                    let mut changed = crate::gui::hearing_view::render(app, ui);
                                    ui.separator();
                                    changed |= crate::gui::psk_send_view::render(app, ui);
                                    if changed {
                                        app.save_station_config();
                                    }
                                    ui.add_space(6.0);
                                    if ui.button(tr(key::SYNC_OPEN_PSK_MAP_BTN, lang)).clicked() {
                                        let url = format!("https://pskreporter.info/pskmap.html?callsign={}", app.config.station.callsign);
                                        let _ = open::that(url);
                                    }
                                });
                            }
                            SyncTab::Queue => {
                                ui.group(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_HEADING, lang)).strong().size(13.0).color(palette.accent));
                                    ui.separator();
                                    ui.label(egui::RichText::new(
                                        tr(key::SYNC_QUEUE_DESCRIPTION, lang)
                                    ).small().color(palette.text_muted));
                                    ui.add_space(6.0);

                                    let status = app.services.upload_scheduler.lock().map(|s| s.status_all()).unwrap_or_default();
                                    egui::Grid::new("upload_queue_grid")
                                        .num_columns(6)
                                        .striped(true)
                                        .spacing([12.0, 4.0])
                                        .show(ui, |ui| {
                                             ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_COL_SERVICE, lang)).strong());
                                             ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_STATUS_PENDING, lang)).strong());
                                             ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_STATUS_SENDING, lang)).strong());
                                             ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_STATUS_SENT, lang)).strong());
                                             ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_STATUS_ERRORS, lang)).strong());
                                             ui.label(egui::RichText::new(tr(key::SYNC_QUEUE_COL_LAST_ERROR, lang)).strong());
                                             ui.end_row();

                                             for svc in crate::cloud::scheduler::UploadService::all() {
                                                 let st = status.get(&svc).cloned().unwrap_or_default();
                                                 if svc == crate::cloud::scheduler::UploadService::Eqsl
                                                     && st.pending == 0
                                                     && st.in_flight == 0
                                                     && st.done == 0
                                                     && st.failed == 0
                                                 {
                                                     continue;
                                                 }
                                                 ui.label(svc.label());
                                                 ui.label(st.pending.to_string());
                                                 ui.label(st.in_flight.to_string());
                                                 ui.label(st.done.to_string());
                                                 ui.colored_label(
                                                     if st.failed > 0 { palette.danger } else { palette.text_muted },
                                                     st.failed.to_string(),
                                                 );
                                                 ui.label(st.last_error.clone().unwrap_or_else(|| "—".to_string()));
                                                 ui.end_row();
                                             }
                                         });

                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        if ui.button(tr(key::SYNC_UPLOAD_CANCEL_BTN, lang)).clicked() {
                                            app.online.request_upload_cancel();
                                            let msg = tr(key::SYNC_UPLOAD_CANCEL_REQUESTED, lang).to_string();
                                            app.online.online_sync_logs.push(msg);
                                        }
                                        if ui.button(tr(key::SYNC_RETRY_FAILED_BTN, lang)).clicked() {
                                            let now = crate::cloud::scheduler::now_unix();
                                            let retry_count = app.services.upload_scheduler.lock().map_or(0, |mut s| {
                                                let retried = s.retry_failed(now);
                                                s.save_to_disk();
                                                retried
                                            });
                                            if retry_count > 0 {
                        app.online.online_sync_logs.push(Msg::new(key::SYNC_RETRIED_TOAST).arg("count", retry_count).text(lang));
                                            }
                                        }
                                        if ui.button(tr(key::SYNC_CLEAR_SENT_BTN, lang)).clicked() {
                                            let purged_count = app.services.upload_scheduler.lock().map_or(0, |mut s| {
                                                let purged = s.purge_done();
                                                s.save_to_disk();
                                                purged
                                            });
                                            if purged_count > 0 {
                        app.online.online_sync_logs.push(Msg::new(key::SYNC_PURGED_TOAST).arg("count", purged_count).text(lang));
                                            }
                                        }
                                    });
                                    interrupted_plans_section(ui, app, lang, &mut plan_action);
                                });
                            }
                            SyncTab::Logs => {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(tr(key::SYNC_LOG_TITLE, lang)).strong());
                                    if ui.button(tr(key::SYNC_CLEAR_LOGS_BTN, lang)).clicked() {
                                        app.online.online_sync_logs.clear();
                                    }
                                });
                                ui.separator();
                                ui.group(|ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(200.0)
                                        .stick_to_bottom(true)
                                        .show(ui, |ui| {
                                            if app.online.online_sync_logs.is_empty() {
                                                ui.label(egui::RichText::new(tr(key::SYNC_NO_OPERATION_IDLE, lang)).italics().color(palette.text_muted));
                                            } else {
                                                for log_entry in &app.online.online_sync_logs {
                                                    ui.label(egui::RichText::new(log_entry).size(11.0).monospace());
                                                }
                                            }
                                        });
                                });
                            }
                        }
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(egui::RichText::new(tr(key::BTN_SAVE, lang)).strong()).clicked() {
                        app.save_station_config();
                        close_req = true;
                    }
                    if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                        close_req = true;
                    }
                });
            });
        });

    // F-07: przejście na zakładkę kolejki odświeża listę przerwanych wysyłek.
    let queue_opened = active_tab == SyncTab::Queue && app.online.active_tab != SyncTab::Queue;
    app.online.active_tab = active_tab;
    if queue_opened {
        crate::gui::online_sync_upload::refresh_interrupted_plans(app);
    }
    if let Some(action) = plan_action {
        handle_interrupted_plan_action(app, action, lang);
    }

    if close_req {
        is_open = false;
    }
    app.online.show_online_sync_window = is_open;
}

/// Przycisk wysyłki usługi (F-04): w trakcie wysyłki jest zablokowany, a obok są pasek postępu
/// paczek i przycisk anulowania tej wysyłki. Zwraca `true` po kliknięciu wysyłki.
fn upload_button(
    ui: &mut egui::Ui,
    app: &mut SpLogApp,
    target: crate::cloud::upload_plan::UploadTarget,
    label: impl Into<egui::WidgetText>,
) -> bool {
    let lang = app.gui.appearance.language;
    let progress = app.online.uploads.progress(target);
    let clicked = ui
        .add_enabled(progress.is_none(), egui::Button::new(label))
        .clicked();
    if let Some(progress) = progress {
        let fraction = if progress.total_batches == 0 {
            0.0
        } else {
            progress.done_batches as f32 / progress.total_batches as f32
        };
        ui.add(
            egui::ProgressBar::new(fraction).desired_width(110.0).text(
                Msg::new(key::SYNC_UPLOAD_PROGRESS)
                    .arg("done", progress.done_batches)
                    .arg("total", progress.total_batches)
                    .text(lang),
            ),
        );
        if ui
            .add_enabled(
                !progress.cancel_requested,
                egui::Button::new(tr(key::SYNC_UPLOAD_CANCEL_BTN, lang)),
            )
            .clicked()
            && app.online.uploads.cancel(target)
        {
            app.online
                .online_sync_logs
                .push(tr(key::SYNC_UPLOAD_CANCEL_REQUESTED, lang).to_string());
        }
    }
    clicked
}

/// Działanie operatora na liście przerwanych wysyłek (F-07).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InterruptedPlanAction {
    Refresh,
    Resume(String),
    AskDiscard(String),
    ConfirmDiscard(String),
    CancelDiscard,
}

/// Wykonuje działanie wybrane na liście przerwanych wysyłek — poza rysowaniem okna.
pub(crate) fn handle_interrupted_plan_action(
    app: &mut SpLogApp,
    action: InterruptedPlanAction,
    lang: crate::core::i18n::Language,
) {
    use crate::gui::online_sync_upload::{
        discard_interrupted_plan, refresh_interrupted_plans, resume_interrupted_plan,
    };
    match action {
        InterruptedPlanAction::Refresh => refresh_interrupted_plans(app),
        InterruptedPlanAction::Resume(plan_id) => resume_interrupted_plan(app, &plan_id, lang),
        InterruptedPlanAction::AskDiscard(plan_id) => app.online.pending_discard = Some(plan_id),
        InterruptedPlanAction::ConfirmDiscard(plan_id) => {
            discard_interrupted_plan(app, &plan_id, lang);
        }
        InterruptedPlanAction::CancelDiscard => app.online.pending_discard = None,
    }
}

/// Lista przerwanych wysyłek w zakładce kolejki (F-07): usługa, dziennik, paczki wysłane,
/// pozostałe i do sprawdzenia oraz przyciski „Wznów pozostałe partie” i „Odrzuć plan”.
/// Odczytuje wyłącznie listę zapamiętaną w stanie okna — bez blokady bazy przy rysowaniu.
fn interrupted_plans_section(
    ui: &mut egui::Ui,
    app: &SpLogApp,
    lang: crate::core::i18n::Language,
    action: &mut Option<InterruptedPlanAction>,
) {
    let palette = ui.palette();
    ui.add_space(8.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(tr(key::SYNC_INTERRUPTED_HEADING, lang))
                .strong()
                .size(13.0)
                .color(palette.accent),
        );
        if ui.small_button(tr(key::BTN_REFRESH, lang)).clicked() {
            *action = Some(InterruptedPlanAction::Refresh);
        }
    });
    ui.label(
        egui::RichText::new(tr(key::SYNC_INTERRUPTED_HINT, lang))
            .small()
            .color(palette.text_muted),
    );
    let plans = &app.online.interrupted_plans;
    if plans.is_empty() {
        ui.label(
            egui::RichText::new(tr(key::SYNC_INTERRUPTED_NONE, lang))
                .italics()
                .color(palette.text_muted),
        );
        return;
    }
    egui::Grid::new("interrupted_upload_plans")
        .num_columns(6)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for header in [
                key::SYNC_QUEUE_COL_SERVICE,
                key::SYNC_INTERRUPTED_COL_JOURNAL,
                key::SYNC_INTERRUPTED_COL_SENT,
                key::SYNC_INTERRUPTED_COL_REMAINING,
                key::SYNC_INTERRUPTED_COL_MANUAL,
            ] {
                ui.label(egui::RichText::new(tr(header, lang)).strong());
            }
            ui.label("");
            ui.end_row();
            for item in plans {
                let plan_id = &item.plan.plan_id;
                let busy = app.online.uploads.progress(item.plan.target).is_some();
                ui.label(item.plan.target.label())
                    .on_hover_text(plan_id.as_str());
                ui.label(item.plan.journal_id.as_str());
                ui.label(
                    Msg::new(key::SYNC_INTERRUPTED_BATCHES)
                        .arg("count", item.completed_batches)
                        .arg("qsos", item.completed_records)
                        .text(lang),
                );
                ui.label(
                    Msg::new(key::SYNC_INTERRUPTED_BATCHES)
                        .arg("count", item.remaining_batches)
                        .arg("qsos", item.remaining_records)
                        .text(lang),
                );
                let manual_color = if item.manual_batches > 0 {
                    palette.warning
                } else {
                    palette.text_muted
                };
                ui.colored_label(manual_color, item.manual_batches.to_string());
                ui.horizontal(|ui| {
                    if app.online.pending_discard.as_ref() == Some(plan_id) {
                        if ui.button(tr(key::SYNC_DISCARD_YES, lang)).clicked() {
                            *action = Some(InterruptedPlanAction::ConfirmDiscard(plan_id.clone()));
                        }
                        if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                            *action = Some(InterruptedPlanAction::CancelDiscard);
                        }
                    } else {
                        let resume = ui
                            .add_enabled(!busy, egui::Button::new(tr(key::SYNC_RESUME_BTN, lang)));
                        let discard = ui
                            .add_enabled(!busy, egui::Button::new(tr(key::SYNC_DISCARD_BTN, lang)));
                        if busy {
                            resume.on_disabled_hover_text(tr(key::SYNC_INTERRUPTED_BUSY, lang));
                        } else if resume.clicked() {
                            *action = Some(InterruptedPlanAction::Resume(plan_id.clone()));
                        } else if discard.clicked() {
                            *action = Some(InterruptedPlanAction::AskDiscard(plan_id.clone()));
                        }
                    }
                });
                ui.end_row();
            }
        });
    if let Some(plan_id) = &app.online.pending_discard {
        ui.colored_label(
            palette.warning,
            Msg::new(key::SYNC_DISCARD_CONFIRM)
                .arg("plan", plan_id)
                .text(lang),
        );
    }
}

/// Nazwa źródła callbooka w języku interfejsu; nazwy serwisów pozostają własne.
fn callbook_source_label(
    source: crate::core::callbook::CallbookSource,
    lang: crate::core::i18n::Language,
) -> &'static str {
    use crate::core::callbook::CallbookSource;
    match source {
        CallbookSource::Local => tr(key::CALLBOOK_SOURCE_LOCAL, lang),
        CallbookSource::Cache => tr(key::CALLBOOK_SOURCE_CACHE, lang),
        other => other.label(),
    }
}
