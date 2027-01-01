// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Okno kalkulatora pozycji Księżyca i Słońca (EME / Doppler / Rotor)

use crate::cat::rotor::{EmeRotorCommand, RotatorId};
use crate::core::astronomy::AstronomyEngine;
use crate::core::geo::locator_to_coordinates;
use crate::gui::a11y;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub struct AstronomyDialog {
    pub is_open: bool,
}

impl Default for AstronomyDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl AstronomyDialog {
    pub fn new() -> Self {
        Self { is_open: false }
    }

    pub fn open(&mut self) {
        self.is_open = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        my_gridsquare: &str,
        lang: crate::core::i18n::Language,
    ) -> Option<EmeRotorCommand> {
        use crate::core::i18n::{key, tr};
        if !self.is_open {
            return None;
        }

        let mut open = self.is_open;
        let mut close_requested = false;

        let station = locator_to_coordinates(my_gridsquare).ok();
        let now = jiff::Timestamp::now();
        let mut turn_rotor = None;

        egui::Window::new(tr(key::EME_WINDOW_TITLE, lang))
            .open(&mut open)
            .default_width(520.0)
            .default_height(400.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                if let Some(station) = station {
                    let (lat, lon) = (station.latitude, station.longitude);
                    let eme = AstronomyEngine::calculate_eme(lat, lon, now);
                    let (moon, sun) = (&eme.moon, &eme.sun);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {} ({:.2}°, {:.2}°) | {} {}",
                                tr(key::EME_LOCATION, lang),
                                my_gridsquare,
                                lat,
                                lon,
                                tr(key::EME_TIME, lang),
                                now.strftime("%H:%M:%S UTC")
                            ))
                            .small()
                            .color(palette.text_muted),
                        );
                    });
                    ui.separator();

                    ui.columns(2, |cols| {
                        // Kolumna 1: Księżyc (Moon / EME)
                        cols[0].group(|ui| {
                            ui.heading(
                                egui::RichText::new(tr(key::EME_MOON_HEADING, lang))
                                    .color(palette.accent),
                            );
                            ui.separator();
                            ui.label(format!(
                                "{} {:.1}°",
                                tr(key::EME_AZIMUTH, lang),
                                moon.azimuth_deg
                            ));
                            ui.label(format!(
                                "{} {:.1}°",
                                tr(key::EME_ELEVATION, lang),
                                moon.elevation_deg
                            ));
                            ui.label(format!(
                                "{} {:.0} km",
                                tr(key::EME_DISTANCE, lang),
                                moon.distance_km
                            ));
                            ui.label(format!(
                                "{} {:.2} h",
                                tr(key::EME_RA, lang),
                                moon.right_ascension_hours
                            ));
                            ui.label(format!(
                                "{} {:.1}°",
                                tr(key::EME_DEC, lang),
                                moon.declination_deg
                            ));
                            ui.add_space(4.0);

                            let visible_txt = if moon.is_visible {
                                tr(key::EME_ABOVE_HORIZON, lang)
                            } else {
                                tr(key::EME_BELOW_HORIZON, lang)
                            };
                            ui.label(egui::RichText::new(visible_txt).strong().color(
                                if moon.is_visible {
                                    palette.success
                                } else {
                                    palette.text_muted
                                },
                            ));

                            ui.add_space(8.0);
                            if ui.button(tr(key::EME_POINT_ROTOR_MOON, lang)).clicked() {
                                turn_rotor = Some((moon.azimuth_deg, moon.elevation_deg));
                            }
                        });

                        // Kolumna 2: Słońce (Sun)
                        cols[1].group(|ui| {
                            ui.heading(
                                egui::RichText::new(tr(key::EME_SUN_HEADING, lang))
                                    .color(palette.warning),
                            );
                            ui.separator();
                            ui.label(format!(
                                "{} {:.1}°",
                                tr(key::EME_AZIMUTH, lang),
                                sun.azimuth_deg
                            ));
                            ui.label(format!(
                                "{} {:.1}°",
                                tr(key::EME_ELEVATION, lang),
                                sun.elevation_deg
                            ));
                            ui.label(format!(
                                "{} {:.3} AU",
                                tr(key::EME_DISTANCE, lang),
                                sun.distance_km / 149_597_870.7
                            ));
                            ui.label(format!(
                                "{} {:.2} h",
                                tr(key::EME_RA, lang),
                                sun.right_ascension_hours
                            ));
                            ui.label(format!(
                                "{} {:.1}°",
                                tr(key::EME_DEC, lang),
                                sun.declination_deg
                            ));
                            ui.add_space(4.0);

                            let visible_txt = if sun.is_visible {
                                tr(key::EME_DAY_ABOVE_HORIZON, lang)
                            } else {
                                tr(key::EME_NIGHT_BELOW_HORIZON, lang)
                            };
                            ui.label(egui::RichText::new(visible_txt).strong().color(
                                if sun.is_visible {
                                    palette.warning
                                } else {
                                    palette.text_muted
                                },
                            ));

                            ui.add_space(8.0);
                            if ui.button(tr(key::EME_POINT_ROTOR_SUN, lang)).clicked() {
                                turn_rotor = Some((sun.azimuth_deg, sun.elevation_deg));
                            }
                        });
                    });

                    ui.add_space(10.0);

                    // Parametry łączności odbiciowej od Księżyca (EME)
                    ui.group(|ui| {
                        ui.label(
                            egui::RichText::new(tr(key::EME_PARAMS_HEADING, lang))
                                .strong()
                                .color(palette.success),
                        );
                        ui.separator();
                        ui.label(format!(
                            "{} {:.1} dB",
                            tr(key::EME_PATH_LOSS, lang),
                            eme.path_loss_144_db
                        ));
                        ui.separator();
                        ui.label(format!(
                            "{} {:+.1} Hz",
                            tr(key::EME_DOPPLER_144, lang),
                            eme.doppler_144_hz
                        ));
                        ui.label(format!(
                            "{} {:+.1} Hz",
                            tr(key::EME_DOPPLER_432, lang),
                            eme.doppler_432_hz
                        ));
                        ui.label(format!(
                            "{} {:+.1} Hz",
                            tr(key::EME_DOPPLER_1296, lang),
                            eme.doppler_1296_hz
                        ));
                    });
                } else {
                    // Kierunków nie da się policzyć, więc nie ma też czym obracać anteny.
                    let text = format!("⚠ {}", tr(key::GEO_LOCATOR_NEEDED, lang));
                    let label = ui.colored_label(palette.warning, &text);
                    a11y::live_text(&label, egui::accesskit::Live::Polite, &text);
                }

                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                        close_requested = true;
                    }
                });
            });

        // Położenie anteny zmienia dopiero odczyt z rotora, a nie samo polecenie.
        let command_rotation = turn_rotor.and_then(|(azimuth, elevation)| {
            let id = RotatorId::new("primary_eme");
            EmeRotorCommand::new(id, azimuth as f32, elevation.max(0.0) as f32).ok()
        });

        if close_requested || !open {
            self.is_open = false;
        }
        command_rotation
    }
}
