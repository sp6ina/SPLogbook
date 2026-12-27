// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pomocnik testów układu: czy tekst mieści się w oknie i nie jest skrócony.

use crate::core::i18n::Language;
use crate::gui::theme::ThemePreset;
use eframe::egui;
use egui::epaint::{ClippedShape, TextShape};
use egui::{Pos2, Rect, Shape, Vec2};

/// Ekrany w punktach: 1024×600, 1366×768 przy tekście 150% i 1920×1080.
pub(crate) const SCREENS: [Vec2; 3] = [
    Vec2::new(1024.0, 600.0),
    Vec2::new(910.0, 512.0),
    Vec2::new(1920.0, 1080.0),
];

/// Kształty widoku po klatkach, w których okno ustala rozmiar: aż teksty przestaną się ruszać,
/// najwyżej osiem.
pub(crate) fn settled(screen: Vec2, mut view: impl FnMut(&mut egui::Ui)) -> Vec<ClippedShape> {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::gui::app::app_fonts::built_in());
    let mut shapes = Vec::new();
    let mut before = Vec::new();
    for frame in 0..8 {
        crate::gui::theme::ensure_applied(&ctx, ThemePreset::OperatorDark, 1.0);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| view(ui));
        output.textures_delta.clear();
        shapes = output.shapes;
        let mut now = Vec::new();
        each_text(&shapes, |text, clip| {
            now.push((text.galley.text().to_string(), place(text), clip));
        });
        if frame >= 3 && now == before {
            break;
        }
        before = now;
    }
    shapes
}

pub(crate) fn each_text(shapes: &[ClippedShape], mut found: impl FnMut(&TextShape, Rect)) {
    fn walk(shape: &Shape, clip: Rect, found: &mut impl FnMut(&TextShape, Rect)) {
        match shape {
            Shape::Text(text) if !text.galley.text().trim().is_empty() => found(text, clip),
            Shape::Vec(inner) => inner.iter().for_each(|shape| walk(shape, clip, found)),
            _ => {}
        }
    }
    for clipped in shapes {
        walk(&clipped.shape, clipped.clip_rect, &mut found);
    }
}

fn place(text: &TextShape) -> Rect {
    text.galley.rect.translate(text.pos.to_vec2())
}

/// Teksty w całości widoczne na ekranie.
pub(crate) fn visible_texts(shapes: &[ClippedShape], screen: Vec2) -> Vec<String> {
    let screen = Rect::from_min_size(Pos2::ZERO, screen);
    let mut out = Vec::new();
    each_text(shapes, |text, clip| {
        if screen
            .intersect(clip)
            .expand(0.5)
            .contains_rect(place(text))
        {
            out.push(text.galley.text().to_string());
        }
    });
    out
}

/// Teksty skrócone wielokropkiem albo wychodzące poza swoje okno.
///
/// Tekst pod dolną krawędzią przewijanej listy nie jest wadą: da się do niego przewinąć.
/// Wadą jest wyjście w bok oraz wyjście poza ekran tam, gdzie nie ma przewijania.
pub(crate) fn cut_texts(shapes: &[ClippedShape], screen: Vec2) -> Vec<String> {
    let screen = Rect::from_min_size(Pos2::ZERO, screen);
    let mut out = Vec::new();
    each_text(shapes, |text, clip| {
        let rect = place(text);
        let room = screen.intersect(clip).expand(1.0);
        let sideways = rect.left() < room.left() || rect.right() > room.right();
        let no_scroll = clip.bottom() >= screen.bottom() - 1.0;
        let below = no_scroll && rect.bottom() > room.bottom();
        let fault = if text.galley.elided {
            "shortened"
        } else if sideways {
            "too wide"
        } else if below {
            "below the screen"
        } else {
            return;
        };
        out.push(format!("{fault}: {:?}", text.galley.text()));
    });
    out
}

/// Ucięte teksty widoku na każdym ekranie i w każdym języku, z opisem miejsca.
pub(crate) fn cut_in_every_language(
    name: &str,
    mut view: impl FnMut(Language, &mut egui::Ui),
) -> Vec<String> {
    let mut faults = Vec::new();
    for screen in SCREENS {
        for lang in Language::ALL {
            let shapes = settled(screen, |ui| view(lang, ui));
            let place = format!("{name} {}x{} {}", screen.x, screen.y, lang.code());
            if visible_texts(&shapes, screen).is_empty() {
                faults.push(format!("{place}: nothing is shown"));
            }
            let cut = cut_texts(&shapes, screen);
            faults.extend(cut.into_iter().map(|text| format!("{place}: {text}")));
        }
    }
    faults
}

#[test]
fn v160_6_the_text_check_finds_cut_text() {
    let screen = Vec2::new(300.0, 200.0);
    let long = "A very long text that does not fit in one line of this small window";
    let button = "Save";
    let faults = |view: &dyn Fn(&mut egui::Ui)| cut_texts(&settled(screen, |ui| view(ui)), screen);
    let good = faults(&|ui| {
        ui.label(long);
    });
    assert_eq!(good, Vec::<String>::new());
    let shortened = faults(&|ui| {
        ui.add(egui::Label::new(long).truncate());
    });
    assert_eq!(shortened.len(), 1, "{shortened:?}");
    let wide = faults(&|ui| {
        ui.add(egui::Label::new(long).extend());
    });
    assert_eq!(wide.len(), 1, "{wide:?}");
    let low = faults(&|ui| {
        ui.add_space(190.0);
        ui.label(button);
    });
    assert_eq!(low.len(), 1, "{low:?}");
    let scrolled = faults(&|ui| {
        egui::ScrollArea::vertical()
            .max_height(100.0)
            .show(ui, |ui| {
                ui.add_space(190.0);
                ui.label(button);
            });
    });
    assert_eq!(scrolled, Vec::<String>::new());
}
