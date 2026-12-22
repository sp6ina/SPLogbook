// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Theme Guard: audytor zakazu bezpośrednich literałów i konstruktorów kolorów w `src/gui/`.
//! Wszystkie kolory UI muszą pochodzić ze scentralizowanej palety semantycznej (`ctx.palette()` / `ui.palette()`).

use std::fs;
use std::path::Path;

const FORBIDDEN_CONSTRUCTORS: &[&str] = &[
    "Color32::from_rgb",
    "Color32::from_rgba",
    "Color32::from_gray",
    "Color32::from_black_alpha",
    "Color32::from_white_alpha",
];

const FORBIDDEN_NAMED_COLORS: &[&str] = &[
    "Color32::WHITE",
    "Color32::BLACK",
    "Color32::RED",
    "Color32::GREEN",
    "Color32::BLUE",
    "Color32::YELLOW",
    "Color32::LIGHT_BLUE",
    "Color32::LIGHT_RED",
    "Color32::LIGHT_GREEN",
    "Color32::LIGHT_YELLOW",
    "Color32::LIGHT_GRAY",
    "Color32::DARK_GRAY",
    "Color32::GRAY",
    "Color32::BROWN",
    "Color32::GOLD",
    "Color32::KHAKI",
    "Color32::DEBUG_COLOR",
];

fn scan_dir(dir: &Path, files: &mut Vec<String>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan_dir(&path, files);
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                let norm = path.to_string_lossy().replace('\\', "/");
                files.push(norm);
            }
        }
    }
}

#[test]
fn test_theme_guard_no_forbidden_colors() {
    let mut files = Vec::new();
    let root = Path::new("src/gui");
    assert!(root.exists(), "src/gui must exist");
    scan_dir(root, &mut files);

    let mut violations = Vec::new();

    for file_path in &files {
        // Dozwolony katalog centralnego motywu
        if file_path.contains("/theme/") || file_path.ends_with("/theme.rs") {
            continue;
        }

        let content = fs::read_to_string(file_path).unwrap_or_else(|e| {
            panic!("Nie można odczytać pliku {file_path}: {e}");
        });

        let is_qsl_designer = file_path.ends_with("qsl_designer.rs");
        let mut in_qsl_colors_module = false;
        let mut qsl_colors_brace_depth: i32 = 0;

        for (line_idx, line) in content.lines().enumerate() {
            let line_num = line_idx + 1;
            let trimmed = line.trim();

            // Ignoruj komentarze jednoliniowe
            if trimmed.starts_with("//") {
                continue;
            }

            // Obsługa strukturalnego wyjątku qsl_colors wewnątrz qsl_designer.rs
            if is_qsl_designer {
                if trimmed.contains("mod qsl_colors") {
                    in_qsl_colors_module = true;
                }
                if in_qsl_colors_module {
                    qsl_colors_brace_depth += trimmed.chars().filter(|c| *c == '{').count() as i32;
                    qsl_colors_brace_depth -= trimmed.chars().filter(|c| *c == '}').count() as i32;
                    if qsl_colors_brace_depth <= 0 && trimmed.contains('}') {
                        in_qsl_colors_module = false;
                    }
                    continue; // Dozwolony moduł kolorów projektu karty QSL
                }
            }

            // Sprawdź niedozwolone konstruktory
            for constructor in FORBIDDEN_CONSTRUCTORS {
                if trimmed.contains(constructor) {
                    violations.push(format!(
                        "{file_path}:{line_num}: znaleziono konstruktor {constructor} -> {trimmed}"
                    ));
                }
            }

            // Sprawdź nazwane stałe kolorów
            for named in FORBIDDEN_NAMED_COLORS {
                if trimmed.contains(named) {
                    violations.push(format!(
                        "{file_path}:{line_num}: znaleziono stałą {named} -> {trimmed}"
                    ));
                }
            }

            // Sprawdź ukryte stałe LIGHT_* lub DARK_* typu Color32
            if (trimmed.starts_with("const LIGHT_") || trimmed.starts_with("const DARK_"))
                && trimmed.contains("Color32")
            {
                violations.push(format!(
                    "{file_path}:{line_num}: zdefiniowano lokalną stałą koloru -> {trimmed}"
                ));
            }
        }
    }

    if !violations.is_empty() {
        eprintln!("\n=== THEME GUARD VIOLATIONS ({}): ===", violations.len());
        for v in &violations {
            eprintln!("  {}", v);
        }
        panic!(
            "Znaleziono {} naruszeń centralnej palety kolorów! Skonwertuj użycia na tokeny z ctx.palette() lub ui.palette().",
            violations.len()
        );
    }
}

#[test]
fn pdf_export_embeds_unicode_ttf_for_diacritics_and_cyrillic() {
    use splogbook::core::qso::QsoRecord;
    use splogbook::gui::app::app_export::build_log_pdf_bytes;

    let mut q1 = QsoRecord::new("SP6INA", "20m", "CW");
    q1.qso_date = "20261114".to_string();
    q1.time_on = "120000".to_string();
    q1.country = Some("Wrocław — zażółć gęślą jaźń".to_string());

    let mut q2 = QsoRecord::new("DL1ABC", "40m", "SSB");
    q2.qso_date = "20261114".to_string();
    q2.time_on = "120500".to_string();
    q2.country = Some("München Straße / España / Français / Città".to_string());

    let mut q3 = QsoRecord::new("UA3ABC", "80m", "CW");
    q3.qso_date = "20261114".to_string();
    q3.time_on = "121000".to_string();
    q3.country = Some("Москва".to_string());

    let (pdf_bytes, font_name) = build_log_pdf_bytes("SP6INA", &[q1, q2, q3]);
    assert!(
        pdf_bytes.starts_with(b"%PDF-"),
        "PDF output must start with %PDF- header"
    );
    assert!(
        pdf_bytes.len() > 2048,
        "PDF with embedded TTF must be non-trivial"
    );
    assert_ne!(
        font_name, "Builtin-Helvetica",
        "PDF export must embed a TrueType Unicode font instead of ASCII Builtin fallback"
    );
    assert_eq!(font_name, "Ubuntu-Light");
}

#[test]
fn marketplace_download_url_enforces_https_allowlist() {
    use splogbook::plugins::marketplace::validate_download_url;

    assert!(
        validate_download_url(
            "https://github.com/sp6ina/SPLogbook/releases/download/v1.4.0/p.rhai"
        )
        .is_ok()
    );
    assert!(
        validate_download_url(
            "https://raw.githubusercontent.com/sp6ina/SPLogbook/main/plugins/catalog.json"
        )
        .is_ok()
    );
    // `10B.1h` (F-HIGH-16): the release-asset host only after a redirect from github.com.
    assert!(
        validate_download_url("https://objects.githubusercontent.com/some/asset.rhai").is_err()
    );
    assert!(
        splogbook::plugins::marketplace::validate_redirect_url(
            "https://objects.githubusercontent.com/some/asset.rhai"
        )
        .is_ok()
    );
    assert!(validate_download_url("https://splogbook.org/plugins/test.rhai").is_ok());

    for bad in [
        "",
        "http://github.com/sp6ina/SPLogbook/raw/main/test.rhai",
        "https://evil.example.com/plugin.rhai",
        "https://github.com@evil.example.com/plugin.rhai",
        "https://127.0.0.1/plugin.rhai",
        "https://[::1]/plugin.rhai",
        "https://github.com:8443/sp6ina/plugin.rhai",
        "file:///etc/passwd",
    ] {
        assert!(
            validate_download_url(bad).is_err(),
            "disallowed URL must be rejected: {bad}"
        );
    }
}
