// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czcionki okna: symbole z systemu i rodzina wybrana w ustawieniach.

use eframe::egui;

/// Zwraca ścieżkę do pliku czcionki dla wybranej rodziny (o ile istnieje w systemie).
fn resolve_font_path(family: &str) -> Option<std::path::PathBuf> {
    let win_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let win_fonts = std::path::Path::new(&win_dir).join("Fonts");
    let candidates: Vec<std::path::PathBuf> = match family {
        "Segoe UI" => vec![win_fonts.join("segoeui.ttf")],
        "Arial" => vec![win_fonts.join("arial.ttf")],
        "Consolas" => vec![win_fonts.join("consola.ttf")],
        "DejaVu Sans" => vec![
            std::path::PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/TTF/DejaVuSans.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf"),
        ],
        "Noto Sans" => vec![
            std::path::PathBuf::from("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/noto/NotoSans-Regular.ttf"),
        ],
        _ => return None,
    };
    candidates.into_iter().find(|p| p.exists())
}

/// Czcionki wbudowane w egui. Zwykły napis ma jako zapas także Hack (czcionkę stałej szerokości):
/// strzałki, kropki i znaki ramek są tylko w niej, więc nie zależą od czcionek systemu.
pub(crate) fn built_in() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let family = fonts.families.entry(egui::FontFamily::Proportional);
    family.or_default().push("Hack".to_owned());
    fonts
}

/// Zestaw czcionek egui z czcionką symboli systemu i wybraną rodziną (pusty tekst = domyślna).
pub(crate) fn font_definitions(custom_family: &str) -> egui::FontDefinitions {
    // Rejestracja czcionki symboli systemowych (seguisym na Windows, DejaVu/Noto na Linux)
    // dla pełnej obsługi znaków Unicode, symboli radiowych, strzałek, planet, satelitów i statusów
    let mut font_defs = built_in();
    let win_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let font_candidates = [
        std::path::Path::new(&win_dir)
            .join("Fonts")
            .join("seguisym.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/TTF/DejaVuSans.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/dejavu/DejaVuSans.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/truetype/freefont/FreeSans.ttf"),
    ];

    for path in &font_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            font_defs.font_data.insert(
                "symbol_font".to_owned(),
                egui::FontData::from_owned(bytes).into(),
            );
            if let Some(prop) = font_defs.families.get_mut(&egui::FontFamily::Proportional) {
                prop.push("symbol_font".to_owned());
            }
            if let Some(mono) = font_defs.families.get_mut(&egui::FontFamily::Monospace) {
                mono.push("symbol_font".to_owned());
            }
            break;
        }
    }

    // Wybrana przez użytkownika rodzina czcionek (zmiana wymaga ponownego uruchomienia).
    if !custom_family.is_empty()
        && let Some(path) = resolve_font_path(custom_family)
        && let Ok(bytes) = std::fs::read(&path)
    {
        font_defs.font_data.insert(
            "custom_ui_font".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        if let Some(prop) = font_defs.families.get_mut(&egui::FontFamily::Proportional) {
            prop.insert(0, "custom_ui_font".to_owned());
        }
        let mono_family = custom_family == "Consolas";
        if mono_family && let Some(mono) = font_defs.families.get_mut(&egui::FontFamily::Monospace)
        {
            mono.insert(0, "custom_ui_font".to_owned());
        }
    }

    font_defs
}
