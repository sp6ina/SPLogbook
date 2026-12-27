// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{key, tr};
use crate::core::station::StationProfile;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub fn render_station_profiles_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.gui.windows.show_station_profiles_window {
        return;
    }

    let lang = app.gui.appearance.language;
    let mut is_open = app.gui.windows.show_station_profiles_window;
    let mut close_requested = false;
    let mut need_save = false;

    if app.config.station_profiles.is_empty() {
        let mut def = app.config.station.clone();
        if def.id.is_empty() {
            def.id = "default".to_string();
        }
        if def.name.is_empty() {
            def.name = tr(key::PROFILES_NEW_DEFAULT_NAME, lang).to_string();
        }
        app.config.station_profiles.push(def);
        app.config.active_profile_id = "default".to_string();
    }

    egui::Window::new(
        egui::RichText::new(tr(key::PROFILES_TITLE, lang))
            .size(14.0)
            .strong(),
    )
    .open(&mut is_open)
    .default_size([680.0, 480.0])
    .min_size([520.0, 360.0])
    .resizable(true)
    .show(ctx, |ui| {
        let palette = ui.palette();
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(tr(key::PROFILES_DESC, lang))
                    .small()
                    .color(palette.text_muted),
            );
            ui.separator();

            ui.columns(2, |cols| {
                cols[0].group(|ui| {
                    ui.label(egui::RichText::new(tr(key::PROFILES_AVAILABLE, lang)).strong());
                    ui.add_space(4.0);

                    let mut active_to_switch = None;
                    let mut delete_idx = None;
                    let mut clone_profile = None;

                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for (idx, prof) in app.config.station_profiles.iter().enumerate() {
                                let is_active = app.config.active_profile_id == prof.id;
                                ui.group(|ui| {
                                    ui.horizontal(|ui| {
                                        if is_active {
                                            ui.label(
                                                egui::RichText::new(tr(
                                                    key::PROFILES_ACTIVE_BADGE,
                                                    lang,
                                                ))
                                                .color(palette.success)
                                                .strong()
                                                .size(10.0),
                                            );
                                        } else if ui
                                            .button(
                                                egui::RichText::new(tr(
                                                    key::PROFILES_ACTIVATE_BTN,
                                                    lang,
                                                ))
                                                .size(10.0),
                                            )
                                            .clicked()
                                        {
                                            active_to_switch = Some(prof.id.clone());
                                        }

                                        let display_name = if prof.name.is_empty() {
                                            &prof.callsign
                                        } else {
                                            &prof.name
                                        };
                                        ui.label(egui::RichText::new(display_name).strong());
                                    });

                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{}: {} | QTH: {}",
                                                tr(key::STATION_CALLSIGN, lang),
                                                prof.callsign,
                                                prof.gridsquare
                                            ))
                                            .size(10.0)
                                            .color(palette.text_muted),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if app.config.station_profiles.len() > 1
                                                    && crate::gui::a11y::named_with(
                                                        ui.small_button("🗑"),
                                                        || {
                                                            format!(
                                                                "{}: {}",
                                                                tr(key::PROFILES_DELETE_TIP, lang),
                                                                prof.name
                                                            )
                                                        },
                                                    )
                                                    .on_hover_text(tr(
                                                        key::PROFILES_DELETE_TIP,
                                                        lang,
                                                    ))
                                                    .clicked()
                                                {
                                                    delete_idx = Some(idx);
                                                }
                                                if crate::gui::a11y::named_with(
                                                    ui.small_button("📋"),
                                                    || {
                                                        format!(
                                                            "{}: {}",
                                                            tr(key::PROFILES_CLONE_TIP, lang),
                                                            prof.name
                                                        )
                                                    },
                                                )
                                                .on_hover_text(tr(key::PROFILES_CLONE_TIP, lang))
                                                .clicked()
                                                {
                                                    clone_profile = Some(prof.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                                ui.add_space(2.0);
                            }
                        });

                    if let Some(new_id) = active_to_switch {
                        app.activate_station_profile(&new_id);
                    }

                    if let Some(idx) = delete_idx {
                        let was_active =
                            app.config.station_profiles[idx].id == app.config.active_profile_id;
                        app.config.station_profiles.remove(idx);
                        if was_active && !app.config.station_profiles.is_empty() {
                            let next_id = app.config.station_profiles[0].id.clone();
                            app.activate_station_profile(&next_id);
                        }
                        need_save = true;
                    }

                    if let Some(mut to_clone) = clone_profile {
                        let new_id = format!("prof-{}", jiff::Timestamp::now().as_millisecond());
                        to_clone.id = new_id;
                        to_clone.name = format!("{} (2)", to_clone.name);
                        app.config.station_profiles.push(to_clone);
                        need_save = true;
                    }

                    ui.separator();
                    if ui
                        .button(
                            egui::RichText::new(tr(key::PROFILES_ADD_BTN, lang))
                                .color(palette.accent)
                                .strong(),
                        )
                        .clicked()
                    {
                        let new_id = format!("prof-{}", jiff::Timestamp::now().as_millisecond());
                        let new_prof = StationProfile {
                            id: new_id,
                            name: tr(key::PROFILES_NEW_DEFAULT_NAME, lang).to_string(),
                            callsign: app.config.station.callsign.clone(),
                            operator: app.config.station.operator.clone(),
                            gridsquare: app.config.station.gridsquare.clone(),
                            city: app.config.station.city.clone(),
                            country: app.config.station.country.clone(),
                            itu_zone: app.config.station.itu_zone,
                            cq_zone: app.config.station.cq_zone,
                            pga_gmina: None,
                            sota_ref: None,
                            pota_ref: None,
                            wwff_ref: None,
                            power_watts: 100,
                            default_rig: None,
                            default_antenna: None,
                        };
                        app.config.station_profiles.push(new_prof);
                        need_save = true;
                    }
                });

                cols[1].group(|ui| {
                    let active_id = app.config.active_profile_id.clone();
                    if let Some(prof) = app
                        .config
                        .station_profiles
                        .iter_mut()
                        .find(|p| p.id == active_id)
                    {
                        ui.label(
                            egui::RichText::new(tr(key::PROFILES_EDIT_HEADER, lang))
                                .strong()
                                .color(palette.accent),
                        );
                        ui.add_space(4.0);

                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(tr(key::PROFILES_NAME_LABEL, lang));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut prof.name)
                                                .hint_text("Home QTH, /P, SOTA"),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.label(format!("{}:", tr(key::STATION_CALLSIGN, lang)));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut prof.callsign)
                                                .desired_width(120.0),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                    ui.label(format!("{}:", tr(key::QSO_NAME, lang)));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut prof.operator)
                                                .desired_width(120.0),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.label(format!("{}:", tr(key::QSO_LOCATOR, lang)));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut prof.gridsquare)
                                                .desired_width(90.0),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                    ui.label(format!("{}:", tr(key::QSO_POWER, lang)));
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut prof.power_watts)
                                                .range(1..=1500),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.label(format!("{}:", tr(key::QSO_QTH, lang)));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut prof.city)
                                                .desired_width(110.0),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                    ui.label(format!("{}:", tr(key::GEO_COUNTRY, lang)));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut prof.country)
                                                .desired_width(110.0),
                                        )
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.label(format!("{}:", tr(key::GEO_CQ_ZONE, lang)));
                                    if ui
                                        .add(egui::DragValue::new(&mut prof.cq_zone).range(1..=40))
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                    ui.label(format!("{}:", tr(key::GEO_ITU_ZONE, lang)));
                                    if ui
                                        .add(egui::DragValue::new(&mut prof.itu_zone).range(1..=90))
                                        .changed()
                                    {
                                        need_save = true;
                                    }
                                });

                                ui.separator();
                                ui.label(
                                    egui::RichText::new(tr(key::PROFILES_AWARDS_SECTION, lang))
                                        .small()
                                        .color(palette.warning),
                                );

                                ui.horizontal(|ui| {
                                    ui.label(format!("{}:", tr(key::QSO_PGA, lang)));
                                    let mut pga_str = prof.pga_gmina.clone().unwrap_or_default();
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut pga_str)
                                                .desired_width(80.0)
                                                .hint_text("OP01"),
                                        )
                                        .changed()
                                    {
                                        prof.pga_gmina = if pga_str.trim().is_empty() {
                                            None
                                        } else {
                                            Some(pga_str.trim().to_uppercase())
                                        };
                                        need_save = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.label(format!("{}:", tr(key::QSO_SOTA, lang)));
                                    let mut sota_str = prof.sota_ref.clone().unwrap_or_default();
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut sota_str)
                                                .desired_width(90.0)
                                                .hint_text("SP/BZ-001"),
                                        )
                                        .changed()
                                    {
                                        prof.sota_ref = if sota_str.trim().is_empty() {
                                            None
                                        } else {
                                            Some(sota_str.trim().to_uppercase())
                                        };
                                        need_save = true;
                                    }

                                    ui.label(format!("{}:", tr(key::QSO_POTA, lang)));
                                    let mut pota_str = prof.pota_ref.clone().unwrap_or_default();
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut pota_str)
                                                .desired_width(80.0)
                                                .hint_text("SP-0123"),
                                        )
                                        .changed()
                                    {
                                        prof.pota_ref = if pota_str.trim().is_empty() {
                                            None
                                        } else {
                                            Some(pota_str.trim().to_uppercase())
                                        };
                                        need_save = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    let name = tr(key::QSO_WWFF, lang);
                                    ui.label(format!("{}:", a11y::clean_name(name)));
                                    let mut area = prof.wwff_ref.clone().unwrap_or_default();
                                    let field =
                                        egui::TextEdit::singleline(&mut area).desired_width(90.0);
                                    if a11y::named(ui.add(field), name)
                                        .on_hover_text(tr(key::QSO_WWFF_HINT, lang))
                                        .changed()
                                    {
                                        let area = area.trim().to_uppercase();
                                        prof.wwff_ref = (!area.is_empty()).then_some(area);
                                        need_save = true;
                                    }
                                });
                            });
                    }
                });
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .button(egui::RichText::new(tr(key::BTN_SAVE_ITEM, lang)).strong())
                    .clicked()
                {
                    need_save = true;
                    close_requested = true;
                }
                if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                    close_requested = true;
                }
            });
        });
    });

    if close_requested {
        is_open = false;
    }
    app.gui.windows.show_station_profiles_window = is_open;

    if need_save {
        let active_id = app.config.active_profile_id.clone();
        if let Some(prof) = app
            .config
            .station_profiles
            .iter()
            .find(|p| p.id == active_id)
        {
            app.config.station = prof.clone();
        }
        app.save_station_config();
    }
}
