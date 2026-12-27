// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Miejsce na tekst, który w każdym języku ma inną długość: podpowiedź w polu, tytuł okna
//! i kontrolka z etykietą w zawijanym wierszu.

use eframe::egui;

/// Marginesy pola tekstowego i kursor.
const FIELD_FRAME: f32 = 14.0;
/// Odstępy pomiędzy tytułem okna, strzałką zwijania i przyciskiem zamknięcia.
const TITLE_GAPS: f32 = 4.0;
/// Ramka okna i odstęp od krawędzi ekranu.
const WINDOW_FRAME: f32 = 40.0;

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

/// Najmniejszy rozmiar pola w siatce. Siatka daje polu szerokość kolumny z poprzedniej klatki,
/// więc sama zwykła szerokość nie poszerza kolumny.
pub(crate) fn in_grid(ui: &egui::Ui, hint: &str) -> egui::Vec2 {
    egui::vec2(field(ui, hint, 160.0), 0.0)
}

/// Szerokość przycisku z tekstem.
pub(crate) fn button(ui: &egui::Ui, text: &str) -> f32 {
    text_width(ui, text, &egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.x + 2.0
}

/// Poszerza okno, w którym treść jest węższa od tytułu.
pub(crate) fn title(ui: &mut egui::Ui, title: &str) {
    let heading = egui::TextStyle::Heading;
    let buttons = 2.0 * ui.text_style_height(&heading) + TITLE_GAPS * ui.spacing().item_spacing.x;
    let width = text_width(ui, title, &heading) + buttons + 2.0;
    ui.set_min_width(width.min(ui.ctx().content_rect().width() - WINDOW_FRAME));
}

/// Zaczyna nowy wiersz zawijanego paska, gdy tekst z kontrolką szerokości `control` wyszedłby
/// poza pasek. Sam pasek przenosi tylko pojedyncze przyciski i etykiety.
pub(crate) fn wrap_before(ui: &mut egui::Ui, text: &str, control: f32) {
    let spacing = ui.spacing();
    let gaps = spacing.item_spacing.x + spacing.icon_width + spacing.button_padding.x * 2.0;
    let width = text_width(ui, text, &egui::TextStyle::Body) + control + gaps;
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
}

/// Etykieta suwaka w zawijanym pasku: zostaje w jednym wierszu ze swoim suwakiem.
pub(crate) fn slider(ui: &mut egui::Ui, label: &str) {
    let spacing = ui.spacing();
    let slider = spacing.slider_width + spacing.interact_size.x * 2.0;
    wrap_before(ui, label, slider);
    ui.label(label);
}
