// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Napisy okna: każdy znak ma rysunek w czcionkach wbudowanych, a przycisk z samą ikoną ma
//! nazwę dla czytnika ekranu (`v1.6.0`, `F-LOW-02`, ustalenie L).

use eframe::egui;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// Pliki okna: `src/gui/**` bez testów i katalog wtyczek, którego dane trafiają na ekran.
fn window_sources() -> Vec<PathBuf> {
    let mut found = sources("src/gui");
    found.push(Path::new(ROOT).join("src/plugins/marketplace.rs"));
    found.sort();
    found
}

/// Pliki programu z katalogu, bez testów.
fn sources(dir: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "tests" {
                    walk(&path, found);
                }
            } else if path.extension().is_some_and(|kind| kind == "rs")
                && !name.ends_with("tests.rs")
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(&Path::new(ROOT).join(dir), &mut found);
    found.sort();
    found
}

/// Źródło bez modułów testowych na końcu pliku.
fn production(path: &Path) -> String {
    let source = std::fs::read_to_string(path).unwrap().replace('\r', "");
    let tests = source.find("\n#[cfg(test)]\nmod ").unwrap_or(source.len());
    source[..tests].to_string()
}

/// Napisy w cudzysłowach z numerem wiersza; komentarze i znaki `'…'` są pominięte.
fn literals(source: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = source.chars().collect();
    let (mut found, mut line, mut i) = (Vec::new(), 1, 0);
    while i < chars.len() {
        match chars[i] {
            '\n' => line += 1,
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '\'' if chars.get(i + 1) == Some(&'\\') => {
                i += 2;
                while chars.get(i + 1).is_some_and(|c| *c != '\'') {
                    i += 1;
                }
                i += 1;
            }
            '\'' if chars.get(i + 2) == Some(&'\'') => {
                found.push((line, chars[i + 1].to_string()));
                i += 2;
            }
            '"' => {
                let hashes = chars[..i].iter().rev().take_while(|c| **c == '#').count();
                let raw = i > hashes && chars[i - hashes - 1] == 'r';
                let (start, mut text) = (line, String::new());
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    if raw {
                        let closed = (1..=hashes).all(|n| chars.get(i + n) == Some(&'#'));
                        if chars[i] == '"' && closed {
                            break;
                        }
                    } else if chars[i] == '"' {
                        break;
                    } else if chars[i] == '\\' {
                        let escaped: String = chars[i + 1..].iter().take(9).collect();
                        if let Some(code) = escaped.strip_prefix("u{") {
                            let code = code.split('}').next().unwrap();
                            let code = u32::from_str_radix(code, 16).unwrap();
                            text.extend(char::from_u32(code));
                            i += escaped.find('}').unwrap();
                        }
                        i += 2;
                        continue;
                    }
                    text.push(chars[i]);
                    i += 1;
                }
                found.push((start, text));
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// Znak → miejsca, w których trafia na ekran.
fn characters_on_screen() -> BTreeMap<char, BTreeSet<String>> {
    let mut used: BTreeMap<char, BTreeSet<String>> = BTreeMap::new();
    let mut add = |text: &str, place: &str| {
        for c in text.chars().filter(|c| !c.is_ascii() && !c.is_control()) {
            used.entry(c).or_default().insert(place.to_string());
        }
    };
    // Teksty okien i podręcznika.
    for dir in ["locales", "locales/manual"] {
        for entry in std::fs::read_dir(Path::new(ROOT).join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|kind| kind != "json") {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            add(
                &std::fs::read_to_string(&path).unwrap(),
                &format!("{dir}/{name}"),
            );
        }
    }
    for path in window_sources() {
        let name = path.strip_prefix(ROOT).unwrap().display().to_string();
        for (line, text) in literals(&production(&path)) {
            add(&text, &format!("{name}:{line}"));
        }
    }
    used
}

/// Znaki z listy, których wbudowane czcionki nie rysują: dostają ten sam obraz co znak spoza
/// Unicode.
fn without_glyph(chars: &[char]) -> Vec<char> {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::gui::app::app_fonts::built_in());
    let mut missing = Vec::new();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let glyph = |c: char| {
            let font = egui::FontId::proportional(14.0);
            let color = ui.visuals().text_color();
            let galley = ui.painter().layout_no_wrap(c.to_string(), font, color);
            let glyph = galley.rows[0].glyphs[0];
            (glyph.uv_rect.min, glyph.uv_rect.max)
        };
        // `has_glyphs` nie wystarcza: myli się dla znaków z czcionki ze znakiem zastępczym.
        let absent = glyph('\u{E123}');
        for &c in chars {
            // Spacje i znaki łączące nie mają własnego obrazu.
            if !c.is_whitespace() && glyph(c) == absent {
                missing.push(c);
            }
        }
    });
    output.textures_delta.clear();
    missing
}

/// Ustalenie L: żaden napis nie zależy od czcionek systemu.
#[test]
fn v160_5b_every_character_on_screen_has_a_glyph() {
    let used = characters_on_screen();
    assert!(used.len() > 200, "the scan reads the texts: {}", used.len());
    let missing: Vec<String> = without_glyph(&used.keys().copied().collect::<Vec<_>>())
        .into_iter()
        .filter(|c| !NOT_DRAWN.contains(c))
        .map(|c| {
            let places: Vec<&str> = used[&c].iter().take(3).map(String::as_str).collect();
            format!("U+{:04X} {c}: {}", u32::from(c), places.join(", "))
        })
        .collect();
    assert!(missing.is_empty(), "\n{}", missing.join("\n"));
}

/// Dane, które nie są napisem okna: znaki, które `state/toast.rs` zdejmuje z początku komunikatu.
const NOT_DRAWN: &[char] = &['✓', '✘'];

/// Kontrola strażnika: znaki, od których zaczęło się ustalenie L, są wykrywane.
#[test]
fn v160_5b_the_glyph_check_sees_missing_characters() {
    let old: Vec<char> = "🎙🧭✓🎛🧩🏝✕🩺🏔🌪🛒🪟🧮⛰🛰🟢⤓🖨🟡✦⧉🗂🧹🟠🤖🧙🛑⏎✗"
        .chars()
        .collect();
    assert_eq!(without_glyph(&old), old);
    assert_eq!(
        without_glyph(&['a', 'ż', '✔', '🎤', '📂']),
        Vec::<char>::new()
    );
    let read = literals("let a = \"\\u{2713} b\"; // \"✕\"\nlet c = r#\"⏎\"#; let d = '✗';");
    let texts: Vec<&str> = read.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["✓ b", "⏎", "✗"]);
}

/// Początek argumentów przycisku i tekst do nawiasu zamykającego.
fn button_calls(source: &str) -> Vec<(usize, String)> {
    const CALLS: &[&str] = &[
        ".button(",
        ".small_button(",
        ".selectable_label(",
        ".menu_button(",
        ".toggle_value(",
        ".checkbox(",
        ".radio(",
        ".radio_value(",
        ".selectable_value(",
        "Button::new(",
        "Button::selectable(",
        "Checkbox::new(",
        "primary_button(",
        "danger_button(",
    ];
    let mut found = Vec::new();
    for call in CALLS {
        for (at, _) in source.match_indices(call) {
            let line = source[..at].matches('\n').count() + 1;
            if source
                .lines()
                .nth(line - 1)
                .is_some_and(|l| l.trim_start().starts_with("//"))
            {
                continue;
            }
            let (mut depth, mut quoted, mut last) = (1, false, ' ');
            let arguments = source[at + call.len()..].chars().take_while(|c| {
                match c {
                    '"' if last != '\\' => quoted = !quoted,
                    '(' if !quoted => depth += 1,
                    ')' if !quoted => depth -= 1,
                    _ => {}
                }
                last = *c;
                depth > 0
            });
            found.push((line, arguments.collect()));
        }
    }
    found.sort();
    found
}

/// Przycisk pokazuje samą ikonę: w argumentach są tylko napisy bez liter i cyfr albo stałe z
/// `icons`, a żaden tekst nie jest składany ani tłumaczony.
fn only_an_icon(arguments: &str) -> bool {
    let arguments = &arguments.replace(".as_str()", "");
    let texts = literals(arguments);
    let icon = arguments.contains("icons::");
    let composed = ["tr(", "Msg::", ".text(", "label(", "to_string()", "clone()"];
    (icon || !texts.is_empty())
        && !composed.iter().any(|call| arguments.contains(call))
        && texts
            .iter()
            .all(|(_, text)| !text.contains('{') && !text.chars().any(char::is_alphanumeric))
}

/// `F-LOW-02`: przycisk, pole wyboru i zakładka bez litery i cyfry w napisie mają nazwę dla
/// czytnika ekranu (`a11y::named` albo `a11y::named_with` przy wywołaniu).
#[test]
fn v160_5b_a_button_with_only_an_icon_has_a_name() {
    let (mut icons, mut unnamed) = (0, Vec::new());
    for path in window_sources() {
        let source = production(&path);
        let lines: Vec<&str> = source.lines().collect();
        for (line, arguments) in button_calls(&source) {
            if !only_an_icon(&arguments) {
                continue;
            }
            icons += 1;
            let near = lines[line.saturating_sub(5)..(line + 14).min(lines.len())].join("\n");
            if !near.contains("named(") && !near.contains("named_with(") {
                let name = path.strip_prefix(ROOT).unwrap().display();
                unnamed.push(format!("{name}:{line}: {}", arguments.trim()));
            }
        }
    }
    assert!(icons > 20, "the scan reads the buttons: {icons}");
    assert!(unnamed.is_empty(), "\n{}", unnamed.join("\n"));
}

/// Kontrola strażnika nazw.
#[test]
fn v160_5b_the_name_check_tells_an_icon_from_a_text() {
    for icon in [
        "\"✖\"",
        "icons::EDIT.as_str()",
        "RichText::new(\"▶ \").strong()",
        "&mut on, \"\"",
    ] {
        assert!(only_an_icon(icon), "{icon}");
    }
    for text in [
        "\"OK\"",
        "tr(key::BTN_SAVE, lang)",
        "format!(\"✖ {name}\")",
        "\"✖ 73\"",
        "label",
    ] {
        assert!(!only_an_icon(text), "{text}");
    }
    let calls =
        button_calls("ui.button(f(\")\", 1)).clicked();\n// ui.button(\"✖\")\nButton::new(\"a\")");
    assert_eq!(
        calls,
        [(1, "f(\")\", 1)".to_string()), (3, "\"a\"".to_string())]
    );
}

/// Flaga z emoji: dwie litery regionu albo flaga z dopisanymi znakami. Czcionki programu nie
/// składają ich w obrazek, więc na ekranie zostałyby same litery.
fn is_flag(c: char) -> bool {
    matches!(u32::from(c), 0x1_F1E6..=0x1_F1FF | 0x1_F3F3 | 0x1_F3F4 | 0xE_0020..=0xE_007F)
}

/// Żaden napis programu, tłumaczenie ani rozdział podręcznika nie ma flagi kraju.
#[test]
fn v160_6_1_no_text_has_a_flag_emoji() {
    let mut found = BTreeSet::new();
    for (c, places) in characters_on_screen() {
        if is_flag(c) {
            found.extend(places);
        }
    }
    let files = sources("src");
    assert!(
        files.len() > 200,
        "the scan reads the program: {}",
        files.len()
    );
    for path in files {
        let name = path.strip_prefix(ROOT).unwrap().display().to_string();
        for (line, text) in literals(&production(&path)) {
            if text.chars().any(is_flag) {
                found.insert(format!("{name}:{line}"));
            }
        }
    }
    let found: Vec<String> = found.into_iter().collect();
    assert!(found.is_empty(), "\n{}", found.join("\n"));
}

/// Kontrola strażnika flag.
#[test]
fn v160_6_1_the_flag_check_tells_a_flag_from_other_signs() {
    for flag in ["\u{1F1F5}\u{1F1F1}", "\u{1F3F4}\u{E0067}", "\u{1F3F3}"] {
        assert!(flag.chars().all(is_flag), "{flag}");
    }
    // Chorągiewka mety i znaki mnożnika to nie flagi krajów.
    for other in ["🏁", "⚑", "⚐", "📍", "PL"] {
        assert!(!other.chars().any(is_flag), "{other}");
    }
    let hidden = literals("let a = \"\\u{1F1FA}\\u{1F1E6} UK\";");
    assert!(hidden[0].1.chars().any(is_flag));
}

/// Słowo „Host” albo „Port” w napisie wpisanym w kod.
fn names_an_address(text: &str) -> bool {
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    words.any(|word| matches!(word, "Host" | "Port"))
}

/// Etykiety pól z adresem i portem oraz ich nazwy dla czytnika ekranu są w plikach językowych.
#[test]
fn v160_6_1_address_labels_come_from_the_translations() {
    assert!(names_an_address("K4 Host TCP:") && names_an_address("Port"));
    assert!(!names_an_address("Portable") && !names_an_address("rotor_host"));
    let mut found = Vec::new();
    for path in window_sources() {
        let name = path.strip_prefix(ROOT).unwrap().display().to_string();
        for (line, text) in literals(&production(&path)) {
            if names_an_address(&text) {
                found.push(format!("{name}:{line}: {text}"));
            }
        }
    }
    assert!(found.is_empty(), "\n{}", found.join("\n"));
}
