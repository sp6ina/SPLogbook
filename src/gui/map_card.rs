// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Karta wskazanego punktu mapy: lokator, kraj, odległość, azymuty i oświetlenie. Otwarcie
//! karty niczego nie obraca; antenę obracają dopiero jej przyciski.

use crate::core::geo::{Coordinates, calculate_solar_position, locator_to_coordinates};
use crate::core::i18n::{Msg, key, tr};
use crate::core::map_point::{CountryGuess, Light, guess_country, locator_text};
use crate::core::map_projection::Route;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::map_layers::route_texts;
use crate::gui::state::world_map::MapCard;
use crate::gui::theme::ThemeExt;
use eframe::egui;

const CARD_WIDTH: f32 = 250.0;

impl SpLogApp {
    /// Otwiera kartę punktu `at`.
    pub(crate) fn open_map_card(&mut self, at: Coordinates, focus: bool) {
        let places = self.services.prefix_matcher.country_places();
        self.world_map.card = Some(MapCard {
            at,
            locator: locator_text(at),
            country: guess_country(at, &places),
            focus,
        });
    }

    /// Karta z klawiatury (paleta, `Enter` na mapie): korespondent, stacja albo środek mapy.
    pub(crate) fn open_map_card_from_keyboard(&mut self) {
        let station = locator_to_coordinates(&self.config.station.gridsquare).ok();
        let at = self.map_correspondent().or(station);
        self.open_map_card(at.unwrap_or(Coordinates::new(0.0, 0.0)), true);
    }

    /// Miejsce korespondenta: z lokatora, a bez niego środek kraju z prefiksu.
    pub(crate) fn map_correspondent(&self) -> Option<Coordinates> {
        if self.entry.grid.len() >= 4 {
            return locator_to_coordinates(&self.entry.grid).ok();
        }
        let info = self.entry.active_prefix_info.as_ref()?;
        Some(Coordinates::new(info.latitude, info.longitude))
    }
}

/// Rysuje otwartą kartę w lewym górnym rogu płótna.
pub fn render(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    canvas: egui::Rect,
    station: Option<Coordinates>,
    (day_of_year, utc_hours): (u32, f64),
) {
    let Some(mut card) = app.world_map.card.take() else {
        return;
    };
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let area = egui::Rect::from_min_size(
        canvas.min + egui::vec2(8.0, 8.0),
        egui::vec2(
            CARD_WIDTH.min(canvas.width() - 16.0),
            canvas.height() - 16.0,
        ),
    );
    let mut open = true;
    let mut turn = None;
    let builder = egui::UiBuilder::new()
        .id_salt("map_card")
        .max_rect(area)
        .sense(egui::Sense::click_and_drag());
    ui.scope_builder(builder, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(tr(key::MAP_CARD_TITLE, lang));
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(layout, |ui| {
                    let close = a11y::named(ui.small_button("✖"), tr(key::BTN_CLOSE, lang));
                    open = !close.clicked();
                });
            });
            ui.horizontal(|ui| {
                let label = ui.label(tr(key::GEO_LOCATOR, lang));
                let edit = egui::TextEdit::singleline(&mut card.locator).desired_width(80.0);
                let edit = a11y::labelled(ui.add(edit), &label);
                if std::mem::take(&mut card.focus) {
                    edit.request_focus();
                }
                if edit.changed()
                    && let Ok(at) = locator_to_coordinates(&card.locator)
                {
                    let places = app.services.prefix_matcher.country_places();
                    card.at = at;
                    card.country = guess_country(at, &places);
                }
            });
            ui.label(country_text(&card.country, lang));
            let light = calculate_solar_position(card.at, day_of_year, utc_hours);
            ui.label(tr(light_key(light.into()), lang));
            let Some(station) = station else {
                ui.colored_label(palette.text_muted, tr(key::MAP_NO_LOCATOR, lang));
                return;
            };
            let route = Route::between(station, card.at);
            for text in route_texts(&route, &app.config.distance_unit, lang) {
                ui.label(text);
            }
            ui.horizontal_wrapped(|ui| {
                for (text, bearing) in [
                    (key::MAP_TURN_SHORT, route.short_deg),
                    (key::MAP_TURN_LONG, route.long_deg),
                ] {
                    let label = Msg::new(text).arg("bearing", format!("{bearing:.0}"));
                    if ui.button(label.text(lang)).clicked() {
                        turn = Some(bearing);
                    }
                }
            });
        });
    });
    if open {
        app.world_map.card = Some(card);
    }
    if let Some(bearing) = turn {
        app.rotate_antenna_to(bearing as f32);
    }
}

const fn light_key(light: Light) -> crate::core::i18n::Key {
    match light {
        Light::Day => key::MAP_CARD_DAY,
        Light::Twilight => key::MAP_CARD_TWILIGHT,
        Light::Night => key::MAP_CARD_NIGHT,
    }
}

/// Program zna środki krajów, a nie granice, więc kraj jest zawsze z „ok.” albo nieznany.
fn country_text(country: &CountryGuess, lang: crate::core::i18n::Language) -> String {
    match country {
        CountryGuess::About(name) => Msg::new(key::MAP_CARD_COUNTRY)
            .arg("country", name)
            .text(lang),
        CountryGuess::NoData => tr(key::MAP_CARD_COUNTRY_NO_DATA, lang).to_string(),
        CountryGuess::Unknown(near) if near.is_empty() => {
            tr(key::MAP_CARD_COUNTRY_UNKNOWN, lang).to_string()
        }
        CountryGuess::Unknown(near) => Msg::new(key::MAP_CARD_COUNTRY_NEAR)
            .arg("countries", near.join(", "))
            .text(lang),
    }
}
