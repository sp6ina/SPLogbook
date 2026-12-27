// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Miejsce na tekst, który w każdym języku ma inną długość.

use eframe::egui;

/// Marginesy pola tekstowego i kursor.
const FIELD_FRAME: f32 = 14.0;

fn text_width(ui: &egui::Ui, text: &str, style: &egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    galley.size().x
}

/// Szerokość pola: `least`, a gdy podpowiedź jest dłuższa — tyle, żeby było ją widać w całości.
pub(crate) fn field(ui: &egui::Ui, hint: &str, least: f32) -> f32 {
    least.max(text_width(ui, hint, &egui::TextStyle::Body) + FIELD_FRAME)
}
