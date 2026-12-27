// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pole hasła albo klucza: ukryte, z przyciskiem „Pokaż” (`v1.6.0`, `F-LOW-03`).

use crate::core::i18n::{Language, Msg, key};
use crate::gui::a11y;
use eframe::egui;

/// Pole z tajną wartością. `name` to nazwa dla czytnika ekranu; odkryta wartość chowa się sama,
/// gdy okno z polem zniknie z ekranu.
pub fn secret_field(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut String,
    width: f32,
    lang: Language,
) -> egui::Response {
    let name = a11y::clean_name(name);
    let id = ui.id().with(("secret_field", name));
    let now = ui.ctx().cumulative_frame_nr();
    let last: Option<u64> = ui.data(|data| data.get_temp(id));
    let mut shown = last.is_some_and(|last| last + 1 >= now);
    let field = egui::TextEdit::singleline(value)
        .id(id.with("text"))
        .password(!shown)
        .desired_width(width);
    let field = a11y::named(ui.add(field), name);
    let (text, about) = if shown {
        (key::SECRET_HIDE, key::SECRET_HIDE_NAMED)
    } else {
        (key::SECRET_SHOW, key::SECRET_SHOW_NAMED)
    };
    let button = ui.button(Msg::new(text).text(lang));
    let about = Msg::new(about).arg("name", name).text(lang);
    if a11y::named(button, &about).clicked() {
        shown = !shown;
    }
    if shown {
        ui.data_mut(|data| data.insert_temp(id, now));
    } else {
        ui.data_mut(|data| data.remove_temp::<u64>(id));
    }
    field
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::a11y::audit::A11yTree;

    const SECRET: &str = "TESTSECRETabc123";

    /// Wszystko, co klatka narysowała i podała czytnikowi ekranu.
    fn frame(ctx: &egui::Context, events: Vec<egui::Event>, visible: bool) -> (A11yTree, String) {
        ctx.enable_accesskit();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 200.0),
            )),
            events,
            ..Default::default()
        };
        let mut value = SECRET.to_string();
        let mut output = ctx.run_ui(input, |ui| {
            if visible {
                secret_field(ui, "Hasło:", &mut value, 200.0, Language::En);
            }
        });
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.take().unwrap();
        let said = format!("{:?} {update:?}", output.shapes);
        (A11yTree::from_update(&update), said)
    }

    /// `F-LOW-03` i niezmiennik 5: wartość widać dopiero po „Pokaż”, a po zamknięciu okna znowu
    /// jest ukryta.
    #[test]
    fn v160_5b_a_secret_is_hidden_until_asked_for() {
        let ctx = egui::Context::default();
        for _ in 0..2 {
            assert!(!frame(&ctx, Vec::new(), true).1.contains(SECRET));
        }
        let (tree, _) = frame(&ctx, Vec::new(), true);
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
        frame(&ctx, tree.click_events("Show: Hasło"), true);
        let (tree, said) = frame(&ctx, Vec::new(), true);
        assert!(said.contains(SECRET));
        frame(&ctx, tree.click_events("Hide: Hasło"), true);
        let (tree, said) = frame(&ctx, Vec::new(), true);
        assert!(!said.contains(SECRET));

        frame(&ctx, tree.click_events("Show: Hasło"), true);
        assert!(frame(&ctx, Vec::new(), true).1.contains(SECRET));
        frame(&ctx, Vec::new(), false);
        frame(&ctx, Vec::new(), false);
        assert!(!frame(&ctx, Vec::new(), true).1.contains(SECRET));
    }
}
