// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stopka okna z przyciskami, które mają być zawsze widoczne pod przewijaną treścią.

use eframe::egui;

/// Wysokość stopki, zanim okno ją zmierzy: jeden wiersz przycisków.
const FIRST_GUESS: f32 = 40.0;
/// Najmniejsza wysokość przewijanej treści.
const MIN_ROOM: f32 = 120.0;
/// Pasek tytułu i marginesy okna.
const WINDOW_FRAME: f32 = 64.0;

fn height_id(ui: &egui::Ui) -> egui::Id {
    ui.id().with("window_footer_height")
}

fn footer_height(ui: &egui::Ui) -> f32 {
    ui.data(|data| data.get_temp(height_id(ui)))
        .unwrap_or(FIRST_GUESS)
}

/// Ile miejsca zostaje na przewijaną treść w oknie o obecnej wysokości.
pub(crate) fn room(ui: &egui::Ui) -> f32 {
    (ui.available_height() - footer_height(ui)).max(MIN_ROOM)
}

/// To samo dla okna, które rośnie razem z treścią aż do wysokości ekranu.
pub(crate) fn room_on_screen(ui: &egui::Ui) -> f32 {
    let screen = ui.ctx().content_rect().height();
    (screen - WINDOW_FRAME - footer_height(ui)).max(MIN_ROOM)
}

/// Rysuje stopkę pod treścią i zapamiętuje jej wysokość dla [`room`]. Wołane w tym samym `ui`.
pub(crate) fn show<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = height_id(ui);
    let before = footer_height(ui);
    let footer = ui.vertical(|ui| {
        ui.separator();
        add(ui)
    });
    let height = footer.response.rect.height() + ui.spacing().item_spacing.y;
    if (height - before).abs() > 0.5 {
        ui.data_mut(|data| data.insert_temp(id, height));
        ui.ctx().request_repaint();
    }
    footer.inner
}
