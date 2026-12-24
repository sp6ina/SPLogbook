// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolory statusów spotów w oknie wyglądu (`v1.6.0` #1, `1C.3`): zestaw, własny kolor statusu
//! z podglądem, reset i ostrzeżenia.

use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::station::{SpotColorSet, SpotColors};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::state::spot_mark::SpotMark;
use crate::gui::theme::spot_colors::{
    MIN_STATUS_CONTRAST, chosen_color, is_readable, similar_colors, spot_palette, used_color,
};
use crate::gui::theme::{SpotPalette, ThemeExt, ThemePreset, accent_contrast};
use eframe::egui;

const fn set_texts(set: SpotColorSet) -> (Key, Key) {
    match set {
        SpotColorSet::Theme => (key::THEME_SPOTS_SET_THEME, key::THEME_SPOTS_SET_THEME_HINT),
        SpotColorSet::ColorBlind => (
            key::THEME_SPOTS_SET_COLOR_BLIND,
            key::THEME_SPOTS_SET_COLOR_BLIND_HINT,
        ),
        SpotColorSet::N1mm => (key::THEME_SPOTS_SET_N1MM, key::THEME_SPOTS_SET_N1MM_HINT),
    }
}

impl SpLogApp {
    /// Kolory statusów spotów dla bieżącego motywu.
    pub(crate) fn spot_palette(&self) -> SpotPalette {
        spot_palette(&self.config.spot_colors, self.gui.appearance.theme_preset)
    }

    /// Kolor spotu na panoramie SDR: wybrany przez operatora, a bez niego stały kolor statusu.
    pub(crate) fn sdr_spot_color(&self, mark: SpotMark) -> u32 {
        let preset = self.gui.appearance.theme_preset;
        used_color(&self.config.spot_colors, preset, mark).map_or_else(
            || mark.sdr_color(),
            |color| u32::from_be_bytes([0xFF, color.r(), color.g(), color.b()]),
        )
    }
}

/// Sekcja okna wyglądu. Zmienia `colors`; zapis należy do okna.
pub(crate) fn render(
    ui: &mut egui::Ui,
    colors: &mut SpotColors,
    preset: ThemePreset,
    lang: Language,
) {
    ui.strong(tr(key::THEME_SPOTS_TITLE, lang));
    ui.horizontal_wrapped(|ui| {
        for set in SpotColorSet::ALL {
            let (name, hint) = set_texts(set);
            ui.radio_value(&mut colors.set, set, tr(name, lang))
                .on_hover_text(tr(hint, lang));
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("spot_colors")
        .max_height(220.0)
        .show(ui, |ui| {
            egui::Grid::new("spot_colors_grid")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    for (title, contest) in [
                        (key::THEME_SPOTS_AWARDS, false),
                        (key::THEME_SPOTS_CONTEST, true),
                    ] {
                        ui.label(egui::RichText::new(tr(title, lang)).weak());
                        ui.end_row();
                        for mark in SpotMark::all()
                            .filter(|mark| matches!(mark, SpotMark::Contest { .. }) == contest)
                        {
                            render_row(ui, colors, preset, mark, lang);
                            ui.end_row();
                        }
                    }
                });
        });
    let warning = ui.palette().warning;
    let mut warn = |text: String| {
        ui.label(egui::RichText::new(text).small().color(warning));
    };
    for mark in SpotMark::all() {
        let Some(rgb) = chosen_color(colors, preset, mark) else {
            continue;
        };
        if !is_readable(preset, rgb) {
            warn(
                Msg::new(key::THEME_SPOTS_REJECTED)
                    .arg("status", mark.name(lang))
                    .arg("ratio", format!("{:.1}", accent_contrast(preset, rgb)))
                    .arg("min", format!("{MIN_STATUS_CONTRAST:.1}"))
                    .text(lang),
            );
        }
    }
    for (first, second) in similar_colors(colors, preset) {
        warn(
            Msg::new(key::THEME_SPOTS_SIMILAR)
                .arg("first", first.label(lang))
                .arg("second", second.label(lang))
                .text(lang),
        );
    }
    let reset = egui::Button::new(tr(key::THEME_SPOTS_RESET_ALL, lang));
    if ui.add_enabled(!colors.own.is_empty(), reset).clicked() {
        colors.own.clear();
    }
}

/// Podgląd z symbolem w używanym kolorze, próbka do zmiany i reset.
fn render_row(
    ui: &mut egui::Ui,
    colors: &mut SpotColors,
    preset: ThemePreset,
    mark: SpotMark,
    lang: Language,
) {
    let mut palette = ui.palette();
    palette.spots = spot_palette(colors, preset);
    let used = mark.color(&palette);
    ui.colored_label(used, mark.label(lang));
    let shown = chosen_color(colors, preset, mark);
    let mut rgb = shown.unwrap_or([used.r(), used.g(), used.b()]);
    let edit = ui.color_edit_button_srgb(&mut rgb);
    let edit = a11y::named_with(edit, || {
        Msg::new(key::THEME_SPOTS_COLOR_OF)
            .arg("status", mark.name(lang))
            .text(lang)
    });
    if edit.changed() {
        colors.own.insert(mark.id().to_string(), rgb);
    }
    let reset = egui::Button::new(tr(key::THEME_SPOTS_RESET, lang)).small();
    let reset = ui.add_enabled(colors.own.contains_key(mark.id()), reset);
    let reset = a11y::named_with(reset, || {
        Msg::new(key::THEME_SPOTS_RESET_OF)
            .arg("status", mark.name(lang))
            .text(lang)
    });
    if reset.clicked() {
        colors.own.remove(mark.id());
    }
}
