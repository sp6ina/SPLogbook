// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wybór języka: kreator i menu na małym ekranie, z klawiatury i dla czytnika ekranu.

use super::*;
use crate::core::i18n::{Language, key, tr};
use crate::gui::a11y::audit::capture;
use crate::gui::text_fit::{SCREENS, cut_texts};

fn wizard_app(lang: Language, tab: u8) -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = lang;
    app.gui.chrome.show_welcome_wizard = true;
    app.gui.chrome.wizard_tab = tab;
    app
}

fn draw_wizard(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::welcome_wizard::render_welcome_wizard(app, ui.ctx());
}

/// Każda zakładka kreatora na każdym ekranie: nic nie jest ucięte, a „Zapisz i uruchom”
/// i przyciski wszystkich języków są widoczne.
#[test]
fn v160_6_the_wizard_fits_on_small_screens_in_every_language() {
    let mut faults = Vec::new();
    for screen in SCREENS {
        for lang in Language::ALL {
            for tab in 0..=4 {
                let mut app = wizard_app(lang, tab);
                let shapes = crate::gui::text_fit::settled(screen, |ui| draw_wizard(&mut app, ui));
                let place = format!("{screen:?} {lang:?} tab {tab}");
                for text in cut_texts(&shapes, screen) {
                    faults.push(format!("{place}: {text}"));
                }
                let mut wanted = vec![
                    tr(key::WIZARD_SAVE_AND_START, lang).to_string(),
                    tr(key::BTN_CANCEL, lang).to_string(),
                ];
                for language in Language::ALL {
                    let code = language.code().to_uppercase();
                    wanted.push(format!("{} {code}", language.flag()));
                }
                let shown = crate::gui::text_fit::visible_texts(&shapes, screen);
                for text in wanted {
                    if !shown.iter().any(|shown| shown.trim().starts_with(&text)) {
                        faults.push(format!("{place}: {text:?} is not visible"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// Język da się wybrać samą klawiaturą: `Tab` dochodzi do każdego przycisku, Enter wybiera,
/// a kreator zostaje otwarty.
#[test]
fn v160_6_the_wizard_language_is_chosen_with_the_keyboard() {
    for wanted in Language::ALL {
        let start = if wanted == Language::Pl {
            Language::En
        } else {
            Language::Pl
        };
        let mut app = wizard_app(start, 0);
        let ctx = egui::Context::default();
        let mut reached = false;
        for _ in 0..40 {
            let tab = vec![key_press(egui::Key::Tab, egui::Modifiers::NONE)];
            capture(&ctx, tab, |ui| draw_wizard(&mut app, ui));
            let tree = capture(&ctx, Vec::new(), |ui| draw_wizard(&mut app, ui));
            let focused = ctx.memory(egui::Memory::focused);
            if focused.is_some_and(|id| tree.name(id) == wanted.menu_name()) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab nie dochodzi do {wanted:?}");
        let enter = vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)];
        capture(&ctx, enter, |ui| draw_wizard(&mut app, ui));
        assert_eq!(app.gui.appearance.language, wanted);
        assert!(app.gui.chrome.show_welcome_wizard);
    }
}

/// Kreator i menu mówią czytnikowi ekranu pełną nazwę języka, a przy tłumaczeniu próbnym
/// także `beta`; znak widać też na ekranie.
#[test]
fn v160_6_beta_is_shown_and_spoken_for_every_beta_language() {
    let ctx = egui::Context::default();
    let mut app = wizard_app(Language::En, 0);
    capture(&ctx, Vec::new(), |ui| draw_wizard(&mut app, ui));
    let tree = capture(&ctx, Vec::new(), |ui| draw_wizard(&mut app, ui));
    for language in Language::ALL {
        assert!(tree.has_label(&language.menu_name()), "{language:?}");
        assert_eq!(
            language.menu_name().contains(Language::BETA),
            language.is_beta()
        );
    }
    let mut app = wizard_app(Language::En, 4);
    let screen = SCREENS[2];
    let shapes = crate::gui::text_fit::settled(screen, |ui| draw_wizard(&mut app, ui));
    let shown = crate::gui::text_fit::visible_texts(&shapes, screen);
    let marks = shown.iter().filter(|text| text.contains(Language::BETA));
    // Rząd przycisków w nagłówku i lista w zakładce wyglądu.
    let expected = 2 * Language::ALL.iter().filter(|lang| lang.is_beta()).count();
    assert_eq!(marks.count(), expected, "{shown:?}");
}

/// Menu języka ma pod językami „Zgłoś błąd w tłumaczeniu…”: otwiera formularz w przeglądarce,
/// a język programu i ustawienia zostają bez zmian.
#[test]
fn v160_6_the_language_menu_opens_the_translation_form() {
    for lang in [Language::En, Language::Uk] {
        let ctx = egui::Context::default();
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let mut opened = Vec::new();
        for label in [
            key::MENU_SETTINGS,
            key::SETTINGS_LANGUAGE,
            key::SETTINGS_REPORT_TRANSLATION,
        ] {
            let mut tree = None;
            for _ in 0..4 {
                tree = Some(capture(&ctx, Vec::new(), |ui| app.render_chrome_bars(ui)));
            }
            let tree = tree.unwrap();
            // Nazwa przycisku podmenu ma jeszcze ikonę i strzałkę.
            let buttons = tree.names_with_role(egui::accesskit::Role::Button);
            let button = buttons.iter().find(|name| name.contains(tr(label, lang)));
            let button = button.unwrap_or_else(|| panic!("{label:?}: {buttons:?}"));
            let input = egui::RawInput {
                events: tree.click_events(button),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.render_chrome_bars(ui));
            output.textures_delta.clear();
            opened.extend(output.platform_output.commands);
        }
        let addresses: Vec<&str> = opened
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            addresses,
            [crate::gui::translation_report::report_url(lang)]
        );
        assert_eq!(app.gui.appearance.language, lang);
    }
}
