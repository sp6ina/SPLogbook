// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub fn render_satellites_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_satellites.visible {
        return;
    }
    let lang = app.gui.appearance.language;

    if app.views.panel_satellites.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("satellites_viewport"),
            format!("📡 {} - SPLogbook", tr(key::SAT_WINDOW_TITLE, lang)),
            [400.0, 340.0],
            [280.0, 200.0],
            app.views.panel_satellites.saved_pos,
            app.views.panel_satellites.saved_size,
            |app, ui| {
                egui::Panel::top("satellites_vp_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let palette = ui.palette();
                        if crate::gui::theme::dock_button(
                            ui,
                            &palette,
                            tr(key::WINDOW_DOCK, lang),
                            tr(key::WINDOW_DOCK_TOOLTIP, lang),
                        )
                        .clicked()
                        {
                            dock_back = true;
                        }
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_satellites_content(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_satellites.saved_pos != Some(pos)
                || app.views.panel_satellites.saved_size != Some(size))
        {
            app.views.panel_satellites.saved_pos = Some(pos);
            app.views.panel_satellites.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("satellites");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_satellites.visible = false;
            app.views.panel_satellites.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut open = app.views.panel_satellites.visible;
    let screen = ctx.content_rect();
    let right_w = 360.0_f32.min((screen.width() - 500.0).max(200.0));
    let mid_w = (screen.width() - 488.0 - right_w - 20.0).max(380.0);
    let right_x = screen.min.x + 488.0 + mid_w + 10.0;

    let default_pos = [right_x, screen.min.y + 588.0];
    let default_size = [right_w.max(340.0), 300.0];

    let mut win = egui::Window::new(
        egui::RichText::new(format!("   📡 {}", tr(key::SAT_WINDOW_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .open(&mut open)
    .min_size([280.0, 200.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_satellites.saved_pos {
        let sz = app
            .views
            .panel_satellites
            .saved_size
            .unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }

    let win_res = win.show(ctx, |ui| {
        render_satellites_content(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "satellites_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_satellites.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_satellites.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            if app.views.panel_satellites.saved_pos != Some(new_pos)
                || app.views.panel_satellites.saved_size != Some(new_size)
            {
                app.views.panel_satellites.saved_pos = Some(new_pos);
                app.views.panel_satellites.saved_size = Some(new_size);
            }
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !open {
        app.views.panel_satellites.visible = false;
        app.satellites.show_window = false;
        app.save_station_config();
    }
}

pub fn render_satellites_content(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let palette = ui.palette();
    let lang = app.gui.appearance.language;
    let mut tune_clicked = false;
    let mut point_rotor_clicked = false;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(tr(key::SAT_SELECT, lang));
            egui::ComboBox::from_id_salt("sat_select")
                .selected_text(&app.satellites.selected_satellite)
                .show_ui(ui, |ui| {
                    for sat in &[
                        "ISS (ZARYA)",
                        "AO-91 (RadFxSat)",
                        "AO-92 (Fox-1D)",
                        "SO-50 (Saudisat 1C)",
                        "RS-44 (DOSAAF)",
                        "CAS-4A",
                        "JO-97 (JY1Sat)",
                    ] {
                        ui.selectable_value(
                            &mut app.satellites.selected_satellite,
                            sat.to_string(),
                            *sat,
                        );
                    }
                });
        });

        ui.separator();

        let fix = app.satellites.fix.clone();
        if let Some(fix) = &fix {
            ui.columns(2, |cols| {
                cols[0].group(|ui| {
                    ui.label(
                        egui::RichText::new(tr(key::SAT_POSITION, lang))
                            .strong()
                            .color(palette.accent),
                    );
                    ui.label(format!(
                        "{}: {:.1}°",
                        tr(key::SAT_AZIMUTH, lang),
                        fix.azimuth
                    ));
                    ui.label(format!(
                        "{}: {:.1}°",
                        tr(key::SAT_ELEVATION, lang),
                        fix.elevation
                    ));
                    ui.label(format!(
                        "{}: {:.0} km",
                        tr(key::SAT_SLANT_RANGE, lang),
                        fix.range_km
                    ));
                    ui.label(format!(
                        "{}: {:.0} km",
                        tr(key::SAT_ALTITUDE, lang),
                        fix.altitude_km
                    ));
                });

                cols[1].group(|ui| {
                    ui.label(
                        egui::RichText::new(tr(key::SAT_FREQUENCIES, lang))
                            .strong()
                            .color(palette.warning),
                    );
                    ui.label(format!(
                        "{}: {:.4} MHz",
                        tr(key::SAT_DOWNLINK, lang),
                        fix.downlink_mhz
                    ));
                    ui.label(format!("Doppler RX: {:+.2} kHz", fix.rx_doppler_khz));
                    ui.separator();
                    ui.label(format!(
                        "{}: {:.4} MHz",
                        tr(key::SAT_UPLINK, lang),
                        fix.uplink_mhz
                    ));
                    ui.label(format!("Doppler TX: {:+.2} kHz", fix.tx_doppler_khz));
                });
            });
        } else {
            let text = format!("⚠ {}", tr(key::GEO_LOCATOR_NEEDED, lang));
            let label = ui.colored_label(palette.warning, &text);
            a11y::live_text(&label, egui::accesskit::Live::Polite, &text);
        }

        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let unavailable_tip = tr(key::SAT_AUTO_TRACKING_UNAVAILABLE, lang);
            ui.add_enabled(
                false,
                egui::Checkbox::new(
                    &mut app.satellites.auto_track_rotator,
                    tr(key::SAT_AUTO_ROTOR, lang),
                ),
            )
            .on_disabled_hover_text(unavailable_tip);
            ui.add_enabled(
                false,
                egui::Checkbox::new(
                    &mut app.satellites.auto_tune_radio,
                    tr(key::SAT_AUTO_DOPPLER, lang),
                ),
            )
            .on_disabled_hover_text(unavailable_tip);
        });

        ui.separator();

        ui.horizontal(|ui| {
            let known = fix.is_some();
            let tune = format!("📡 {}", tr(key::SAT_SET_FREQUENCIES, lang));
            if ui.add_enabled(known, egui::Button::new(tune)).clicked() {
                tune_clicked = true;
            }
            let rotor = format!("⌖ {}", tr(key::SAT_POINT_ROTOR, lang));
            if ui.add_enabled(known, egui::Button::new(rotor)).clicked() {
                point_rotor_clicked = true;
            }
        });

        ui.separator();

        // Najbliższe przeloty + Doppler
        ui.label(
            egui::RichText::new(tr(key::SAT_UPCOMING_PASSES, lang))
                .strong()
                .size(11.0),
        );
        let now = crate::cloud::scheduler::now_unix() as f64;
        if let Some(np) = crate::core::satellite::next_pass(&app.satellites.passes, now) {
            let secs = np.aos_unix - now;
            if secs > 0.0 {
                ui.label(
                    Msg::new(key::SAT_NEXT_PASS_IN)
                        .arg("countdown", format_countdown(secs))
                        .text(lang),
                );
            } else {
                ui.label(
                    egui::RichText::new(tr(key::SAT_ABOVE_HORIZON, lang)).color(palette.success),
                );
            }
        } else if fix.is_some() {
            ui.label(
                egui::RichText::new(tr(key::SAT_NO_PASSES_24H, lang)).color(palette.text_muted),
            );
        }

        egui::ScrollArea::vertical()
            .max_height(140.0)
            .id_salt("sat_passes")
            .show(ui, |ui| {
                egui::Grid::new("sat_passes_grid")
                    .num_columns(4)
                    .spacing([10.0, 2.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("AOS").strong().small());
                        ui.label(
                            egui::RichText::new(tr(key::SAT_COL_MAX_EL, lang))
                                .strong()
                                .small(),
                        );
                        ui.label(
                            egui::RichText::new(tr(key::WSPR_COL_AZIMUTH, lang))
                                .strong()
                                .small(),
                        );
                        ui.label(
                            egui::RichText::new(tr(key::SAT_COL_DOPPLER_AOS, lang))
                                .strong()
                                .small(),
                        );
                        ui.end_row();

                        for pass in app.satellites.passes.iter().take(8) {
                            ui.label(
                                egui::RichText::new(format_local_time(pass.aos_unix))
                                    .small()
                                    .monospace(),
                            );
                            ui.label(
                                egui::RichText::new(format!("{:.0}°", pass.max_elevation_deg))
                                    .small(),
                            );
                            ui.label(
                                egui::RichText::new(format!("{:.0}°", pass.aos_azimuth_deg))
                                    .small(),
                            );
                            ui.label(
                                egui::RichText::new(format!("{:+.2} kHz", pass.aos_doppler_khz))
                                    .small()
                                    .color(if pass.aos_doppler_khz >= 0.0 {
                                        palette.success
                                    } else {
                                        palette.danger
                                    }),
                            );
                            ui.end_row();
                        }
                    });
            });
    });

    if tune_clicked {
        app.tune_satellite_frequencies();
    }
    if point_rotor_clicked {
        app.point_rotor_to_satellite();
    }
}

fn format_countdown(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn format_local_time(unix: f64) -> String {
    jiff::Timestamp::from_second(unix as i64).map_or_else(
        |_| "--:--".to_string(),
        |ts| {
            ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%H:%M")
                .to_string()
        },
    )
}
