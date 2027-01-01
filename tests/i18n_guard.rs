// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use splogbook::core::i18n::Language;

/// Kody z jedynej listy języków programu.
fn language_codes() -> impl Iterator<Item = &'static str> {
    Language::ALL.into_iter().map(Language::code)
}

/// Języki, których teksty nie mogą być kopią angielskich.
fn translated_codes() -> impl Iterator<Item = &'static str> {
    language_codes().filter(|code| !matches!(*code, "pl" | "en"))
}

fn extract_params(file: &str, key: &str, text: &str) -> BTreeSet<String> {
    let mut params = BTreeSet::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' {
            let mut param_name = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '}' {
                    closed = true;
                    break;
                }
                assert!(
                    inner != '{',
                    "File '{file}', key '{key}': unescaped or nested open brace '{{' in value: {text}"
                );
                param_name.push(inner);
            }
            assert!(
                closed,
                "File '{file}', key '{key}': unbalanced brace in value: {text}"
            );
            assert!(
                !param_name.is_empty(),
                "File '{file}', key '{key}': empty parameter placeholder '{{}}' in value: {text}"
            );
            let mut chars_iter = param_name.chars();
            let Some(first) = chars_iter.next() else {
                panic!("File '{file}', key '{key}': parameter name is empty");
            };
            assert!(
                first.is_ascii_lowercase(),
                "File '{file}', key '{key}': invalid parameter name '{{{param_name}}}', must start with [a-z]"
            );
            assert!(
                chars_iter.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_'),
                "File '{file}', key '{key}': invalid parameter name '{{{param_name}}}', must match [a-z][a-z0-9_]*"
            );
            params.insert(param_name);
        } else {
            assert!(
                c != '}',
                "File '{file}', key '{key}': unexpected closing brace '}}' in value: {text}"
            );
        }
    }
    params
}

#[test]
fn catalog_languages_have_identical_keys() {
    let locales_dir = Path::new("locales");
    assert!(
        locales_dir.is_dir(),
        "Katalog locales/ nie istnieje w bieżącym katalogu roboczym"
    );

    let mut key_sets: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    let mut param_maps: BTreeMap<&'static str, BTreeMap<String, BTreeSet<String>>> =
        BTreeMap::new();

    for lang in language_codes() {
        let file_path = locales_dir.join(format!("{lang}.json"));
        assert!(
            file_path.is_file(),
            "Brak wymaganego pliku katalogu: {}",
            file_path.display()
        );

        let content = fs::read_to_string(&file_path)
            .unwrap_or_else(|e| panic!("Nie można odczytać pliku {}: {e}", file_path.display()));

        let json_val: serde_json::Value = serde_json::from_str(&content).unwrap_or_else(|e| {
            panic!(
                "Plik {} zawiera niepoprawny format JSON: {e}",
                file_path.display()
            )
        });

        let serde_json::Value::Object(map) = json_val else {
            panic!(
                "Plik {} musi być obiektem JSON (string -> string)",
                file_path.display()
            );
        };

        let mut keys = BTreeSet::new();
        let mut params = BTreeMap::new();

        for (k, v) in map {
            let serde_json::Value::String(text) = v else {
                panic!(
                    "Plik {}, klucz '{}': wartość musi być typu string",
                    file_path.display(),
                    k
                );
            };

            assert!(
                !text.is_empty(),
                "Plik {}, klucz '{}': wartość nie może być pusta",
                file_path.display(),
                k
            );

            let parts: Vec<&str> = k.split('.').collect();
            assert!(
                parts.len() >= 2
                    && parts.iter().all(|part| {
                        !part.is_empty()
                            && part
                                .chars()
                                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    }),
                "Plik {}, klucz '{}': klucz musi spełniać wzorzec ^[a-z0-9_]+(\\.[a-z0-9_]+)+$",
                file_path.display(),
                k
            );

            let key_params = extract_params(&format!("{lang}.json"), &k, &text);
            params.insert(k.clone(), key_params);
            keys.insert(k);
        }

        key_sets.insert(lang, keys);
        param_maps.insert(lang, params);
    }

    let ref_lang = "pl";
    let ref_keys = &key_sets[ref_lang];

    for lang in language_codes() {
        if lang == ref_lang {
            continue;
        }
        let current_keys = &key_sets[lang];

        let missing_in_current: Vec<&String> = ref_keys.difference(current_keys).collect();
        assert!(
            missing_in_current.is_empty(),
            "W pliku '{lang}.json' brakuje kluczy obecnych w '{ref_lang}.json': {:?}",
            missing_in_current
        );

        let extra_in_current: Vec<&String> = current_keys.difference(ref_keys).collect();
        assert!(
            extra_in_current.is_empty(),
            "Plik '{lang}.json' zawiera nadmiarowe klucze nieobecne w '{ref_lang}.json': {:?}",
            extra_in_current
        );
    }

    for key in ref_keys {
        let ref_params = &param_maps[ref_lang][key];
        for lang in language_codes() {
            if lang == ref_lang {
                continue;
            }
            let current_params = &param_maps[lang][key];
            assert_eq!(
                ref_params, current_params,
                "Klucz '{key}' ma rozbieżne parametry między '{ref_lang}' ({ref_params:?}) a '{lang}' ({current_params:?})"
            );
        }
    }
}

const ALLOWED_EXACT_TOKENS: &[&str] = &[
    "",
    " ",
    "-",
    "+",
    "?",
    "✓",
    "●",
    "○",
    "■",
    "▶",
    "◀",
    "✕",
    "|",
    "·",
    "CW",
    "SSB",
    "AM",
    "FM",
    "RTTY",
    "FT8",
    "FT4",
    "PSK31",
    "160m",
    "80m",
    "60m",
    "40m",
    "30m",
    "20m",
    "17m",
    "15m",
    "12m",
    "10m",
    "6m",
    "4m",
    "2m",
    "70cm",
    "23cm",
    "ONLINE",
    "OFFLINE",
    "SPLIT ON",
    "SPLIT OFF",
    "TX ON",
    "TX OFF",
    "QSY 📻",
    "🗑",
    "✨",
    "📋",
    "↗",
    "—",
    "RST S/R",
    "Home QTH, /P, SOTA",
    "SP/BZ-001",
    "SP-0123",
    "| wspr.live API",
    "DUPE!",
    "◐",
    "🔍",
    "•",
    "◦",
    "TRANSCEIVER VFO",
    "● CAT ONLINE",
    "○ CAT OFFLINE",
    "● ONLINE",
    "○ OFFLINE",
    "🔄",
    "📢 Spot",
    "📢 Spot DX",
    "➕",
    "SP, W1, POTA",
    "✏",
    "🔊",
    "⬆",
    "⬇",
    "↩",
    "plugins",
    "W1AW, SP6INA, DL1ABC",
    "🔍 QRZ",
    "⚠ DUPE!",
    "EU-001",
    "● REC",
    "⚙",
    "VFO A:",
    "VFO B (TX):",
    "SPLIT",
    "+1k",
    "+5k",
    "-1k",
    "-10k",
    "+10k",
    "⇄ A/B",
    "MHz",
    "kHz:",
    "FIL1 (3k)",
    "FIL2 (2.4k)",
    "FIL3 (500Hz)",
    "NB/NR",
    "S-METER:",
    "S1     S3     S5     S7     S9    +20   +40   +60dB",
    "…",
    "📻 TX",
    "HamQTH",
    "K-Index",
    "A-Index",
    "✔ C",
    "● W",
    "1",
    "E",
    "L",
    "N",
    "Q",
    "R",
    "S",
    "V",
    "W",
    "Y",
    "SP",
    "7300, FT-891, TS-590, G90, K4",
    "COM3, /dev/ttyUSB0",
    "◀ -1k",
    "▶ +1k",
    "SPLogbook",
    "CAT / Hamlib (rigctld):",
    "JS8Call:",
    "LoTW (ARRL):",
    "QRZ.com XML API:",
    "Club Log:",
    "LoTW",
    "v{}",
    "({})",
    "https://cloudlog.twojadomena.pl",
    "Upload Code:",
    "🏆 LoTW",
    "📨 eQSL.cc",
    "📡 Club Log",
    "📖 QRZ & HamQTH",
    "☁ Cloudlog / HRDLog",
    "💻 FLDigi",
    "📡 PSK Reporter",
    "📻 N1MM Broadcast",
    "● CAT",
    "○ CAT",
    "● CLUSTER",
    "○ CLUSTER",
    "📻 SPLogbook",
    "E-mail: contact@splogbook.org",
];

const POLISH_DIACRITICS: &[char] = &[
    'ą', 'ć', 'ę', 'ł', 'ń', 'ó', 'ś', 'ź', 'ż', 'Ą', 'Ć', 'Ę', 'Ł', 'Ń', 'Ó', 'Ś', 'Ź', 'Ż',
];

fn is_allowed_ui_literal(s: &str) -> bool {
    let trimmed = s.trim();
    if ALLOWED_EXACT_TOKENS.contains(&trimmed) {
        return true;
    }
    // Czyste znaki interpunkcyjne / formaty / liczby / symbole niealfabetyczne
    if trimmed.chars().all(|c| {
        c.is_ascii_digit() || c.is_ascii_punctuation() || c.is_whitespace() || !c.is_alphabetic()
    }) {
        return true;
    }
    // Krótkie kody / formaty wielkimi literami
    if trimmed.len() <= 4
        && trimmed
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c.is_ascii_punctuation())
    {
        return true;
    }
    false
}

fn collect_rs_files(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, files);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                files.push(path);
            }
        }
    }
}

fn check_file_for_hardcoded_text(
    _path_str: &str,
    content: &str,
) -> Vec<(usize, &'static str, String)> {
    let mut violations = Vec::new();
    let mut in_test = false;

    let widget_prefixes = [
        ".label(",
        ".heading(",
        ".button(",
        ".small_button(",
        ".on_hover_text(",
        ".hint_text(",
        ".checkbox(",
        ".colored_label(",
        "Button::new(",
        "RichText::new(",
        "Window::new(",
    ];

    for (line_idx, line) in content.lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = line.trim();

        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            continue;
        }

        if trimmed.contains("#[cfg(test)]") || trimmed.contains("mod tests {") {
            in_test = true;
        }
        if in_test {
            continue;
        }

        // 1. Sprawdź obecność polskich znaków w literałach stringowych
        let mut rest = trimmed;
        while let Some(start) = rest.find('"') {
            let after_quote = &rest[start + 1..];
            let mut end_idx = None;
            let mut escaped = false;
            for (idx, ch) in after_quote.char_indices() {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    end_idx = Some(idx);
                    break;
                }
            }
            let Some(end) = end_idx else {
                break;
            };
            let lit = &after_quote[..end];
            if lit.chars().any(|c| POLISH_DIACRITICS.contains(&c)) {
                violations.push((
                    line_no,
                    "Polski znak w literale stringowym",
                    lit.to_string(),
                ));
                break;
            }
            rest = &after_quote[end + 1..];
        }

        // 2. Sprawdź niezlokalizowane wywołania metod widżetowych egui
        for prefix in &widget_prefixes {
            if let Some(pos) = line.find(prefix) {
                let call_tail = &line[pos + prefix.len()..];
                if let Some(q_start) = call_tail.find('"') {
                    // upewnij się, że cudzysłów jest w argumentach tego wywołania
                    let between = call_tail[..q_start].trim();
                    if between.is_empty() || between.ends_with(',') {
                        let after_quote = &call_tail[q_start + 1..];
                        if let Some(q_end) = after_quote.find('"') {
                            let lit = &after_quote[..q_end];
                            if !is_allowed_ui_literal(lit) {
                                violations.push((
                                    line_no,
                                    "Niezlokalizowany literał w wywołaniu widżetu",
                                    lit.to_string(),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    violations
}

#[test]
fn gui_has_no_hardcoded_text() {
    let gui_dir = Path::new("src/gui");
    assert!(gui_dir.is_dir(), "Katalog src/gui/ nie istnieje");

    let mut files = Vec::new();
    collect_rs_files(gui_dir, &mut files);
    files.sort();

    let mut total_violations = Vec::new();

    for file_path in &files {
        let rel_path = file_path.to_string_lossy().replace('\\', "/");

        let content = fs::read_to_string(file_path).unwrap_or_else(|e| {
            panic!("Nie można odczytać pliku {rel_path}: {e}");
        });

        let viols = check_file_for_hardcoded_text(&rel_path, &content);
        if !viols.is_empty() {
            total_violations.push((rel_path, viols));
        }
    }

    if !total_violations.is_empty() {
        let mut msg = String::from("Wykryto niezlokalizowane teksty UI w plikach src/gui:\n");
        for (f, vs) in total_violations {
            msg.push_str(&format!("Plik: {f}\n"));
            for (line, desc, lit) in vs {
                msg.push_str(&format!("  L{line}: {desc} -> {lit:?}\n"));
            }
        }
        panic!("{msg}");
    }
}

fn check_file_for_string_errors(content: &str) -> Vec<(usize, String)> {
    let mut violations = Vec::new();
    let mut in_test = false;

    for (line_idx, line) in content.lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = line.trim();

        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            continue;
        }

        if trimmed.contains("#[cfg(test)]") || trimmed.contains("mod tests {") {
            in_test = true;
        }
        if in_test {
            continue;
        }

        let mut idx = 0;
        while let Some(pos) = line[idx..].find("Result<") {
            let actual_pos = idx + pos;
            let sub = &line[actual_pos + 7..];
            let mut depth_angle = 1;
            let mut depth_paren = 0;
            let mut depth_bracket = 0;
            let mut err_type = String::new();
            let mut found_comma = false;

            for ch in sub.chars() {
                match ch {
                    '<' => depth_angle += 1,
                    '>' => {
                        depth_angle -= 1;
                        if depth_angle == 0 {
                            break;
                        }
                    }
                    '(' => depth_paren += 1,
                    ')' => depth_paren -= 1,
                    '[' => depth_bracket += 1,
                    ']' => depth_bracket += 1,
                    ',' if depth_angle == 1 && depth_paren == 0 && depth_bracket == 0 => {
                        found_comma = true;
                        continue;
                    }
                    _ => {}
                }

                if found_comma {
                    err_type.push(ch);
                }
            }

            let err = err_type.trim();
            if err == "String" || err == "std::string::String" {
                violations.push((line_no, line.trim().to_string()));
            }

            idx = actual_pos + 7;
        }
    }

    violations
}

#[test]
fn no_string_errors_in_domain() {
    let src_dir = Path::new("src");
    assert!(src_dir.is_dir(), "Katalog src/ nie istnieje");

    let mut files = Vec::new();
    collect_rs_files(src_dir, &mut files);
    files.sort();

    let mut violations_found = Vec::new();

    for file_path in &files {
        let rel_path = file_path.to_string_lossy().replace('\\', "/");
        if rel_path.starts_with("src/bin/") {
            continue;
        }

        let content = fs::read_to_string(file_path).unwrap_or_else(|e| {
            panic!("Nie można odczytać pliku {rel_path}: {e}");
        });

        let viols = check_file_for_string_errors(&content);
        if !viols.is_empty() {
            violations_found.push((rel_path, viols));
        }
    }

    if !violations_found.is_empty() {
        let mut failure_msg = String::from("Wykryto Result<..., String> w modułach domenowych:\n");
        for (m, viols) in violations_found {
            failure_msg.push_str(&format!("Plik: {m}\n"));
            for (line, txt) in viols {
                failure_msg.push_str(&format!("  L{line}: {txt}\n"));
            }
        }
        panic!("{failure_msg}");
    }
}

/// Wyjątek dla nazwy albo skrótu, które są takie same w każdym języku.
const EVERY_LANGUAGE: &str = "*";

/// Dopuszczalne wyjątki dla tekstów identycznych między językiem angielskim a pozostałymi.
/// Najwyżej 40 kluczy: nazwy własne, skróty, jednostki i słowa, które w danym języku pisze się
/// tak samo. Wpis: klucz, języki po spacji, powód; wyjątek działa
/// tylko w podanych językach.
const IDENTICAL_ALLOWED: &[(&str, &str, &str)] = &[
    (
        "qso.dok",
        EVERY_LANGUAGE,
        "Skrót używany przez DARC i w nazwie pola ADIF, taki sam w każdym języku",
    ),
    (
        "entry_cmd.operator",
        "de",
        "Po niemiecku operator stacji to też „Operator”; tak samo nazywa się pole ADIF",
    ),
    (
        "suggest.from_history",
        EVERY_LANGUAGE,
        "Nazwa funkcji i pliku z N1MM+, używana przez zawodników w każdym języku",
    ),
    (
        "worked_grid.station",
        "de fr",
        "Po niemiecku i francusku stacja to też „Station”",
    ),
    (
        "alerts.toast",
        "de fr es it cs sk",
        "Same parametry i jednostka kHz; po rosyjsku jednostka jest przetłumaczona",
    ),
    (
        "app.author",
        EVERY_LANGUAGE,
        "Nazwisko autora programu i znak krótkofalarski",
    ),
    (
        "app.name",
        EVERY_LANGUAGE,
        "Nazwa własna programu komputerowego",
    ),
    (
        "awards.tab_dxcc",
        EVERY_LANGUAGE,
        "Międzynarodowa nazwa własna dyplomu DX Century Club",
    ),
    (
        "awards.total_qsos_count",
        "de fr es",
        "Zmienna z uniwersalnym skrótem łączności krótkofalarskiej",
    ),
    (
        "cat_settings.backend_flrig",
        EVERY_LANGUAGE,
        "Nazwa oprogramowania zewnętrznego i protokołu XML-RPC",
    ),
    (
        "cat_settings.backend_hamlib",
        EVERY_LANGUAGE,
        "Nazwa biblioteki zewnętrznej i demona rigctld",
    ),
    (
        "cat_settings.backend_tci",
        EVERY_LANGUAGE,
        "Nazwa protokołu sieciowego i linii urządzeń SDR",
    ),
    (
        "cat_settings.cap_rit",
        "de fr es it",
        "Uniwersalne międzynarodowe skróty radiowe RIT/XIT",
    ),
    (
        "cmd.psk_reporter",
        EVERY_LANGUAGE,
        "Nazwa własna globalnego serwisu PSK Reporter",
    ),
    (
        "cw.macro_f1_label",
        EVERY_LANGUAGE,
        "Klawisz funkcyjny i międzynarodowe wywołanie ogólne CQ",
    ),
    (
        "cw.macro_f3_label",
        EVERY_LANGUAGE,
        "Klawisz funkcyjny i międzynarodowe telegraficzne kody pożegnalne TU/73",
    ),
    (
        "hud.window_title",
        EVERY_LANGUAGE,
        "Nazwa programu i skrót techniczny Head-Up Display",
    ),
    (
        "statusbar.utc",
        "de fr es ru cs sk uk",
        "Uniwersalny standard czasu koordynowanego UTC",
    ),
    (
        "sync.tab_clublog",
        EVERY_LANGUAGE,
        "Nazwa własna serwisu Club Log i terminologia klastra",
    ),
    (
        "sync.tab_hamqth",
        EVERY_LANGUAGE,
        "Nazwa własna serwisu HamQTH i znak założyciela OK1RR",
    ),
    (
        "sync.tab_hrdlog",
        EVERY_LANGUAGE,
        "Nazwa domenowa serwisu HRDLog.net",
    ),
    (
        "sync.tab_lotw",
        EVERY_LANGUAGE,
        "Nazwa własna usługi ARRL Logbook of the World",
    ),
    (
        "sync.tab_psk_reporter",
        EVERY_LANGUAGE,
        "Nazwa własna serwisu PSK Reporter i adres URL",
    ),
    (
        "sync.tab_qrz",
        EVERY_LANGUAGE,
        "Nazwa własna i domena internetowa serwisu QRZ.COM",
    ),
    (
        "tab.vfo",
        EVERY_LANGUAGE,
        "Międzynarodowe skróty radiotechniczne VFO / CAT",
    ),
    (
        "toolbar.lotw",
        EVERY_LANGUAGE,
        "Międzynarodowy skrót usługi Logbook of the World",
    ),
    (
        "toolbar.vfo",
        EVERY_LANGUAGE,
        "Uniwersalny skrót Variable Frequency Oscillator",
    ),
    (
        "wspr.col_snr",
        "de fr es it cs sk",
        "Naukowe oznaczenie stosunku sygnału do szumu SNR i jednostka decybeli dB",
    ),
    (
        "cat_settings.model",
        "cs sk",
        "Model to po czesku i słowacku też „model”",
    ),
    (
        "cluster.add_port",
        "cs sk",
        "Port to po czesku i słowacku też „port”",
    ),
    (
        "cluster.server_label",
        "cs sk",
        "Serwer to po czesku i słowacku też „server”",
    ),
    (
        "cluster.status_offline",
        "cs sk",
        "„Offline” i „online” są w słownikach czeskim i słowackim",
    ),
    (
        "cluster.status_online",
        "cs sk",
        "„Offline” i „online” są w słownikach czeskim i słowackim",
    ),
    (
        "cluster.title",
        "cs sk",
        "Po czesku i słowacku mówi się „DX cluster”",
    ),
    (
        "csv.col_srx_string",
        "cs sk",
        "Nazwa pola ADIF; tekst to po czesku i słowacku „text”",
    ),
    (
        "csv.col_stx_string",
        "cs sk",
        "Nazwa pola ADIF; tekst to po czesku i słowacku „text”",
    ),
    (
        "ledger.cat_transceiver",
        "cs sk",
        "Transceiver to po czesku i słowacku też „transceiver”",
    ),
    (
        "ledger.col_model",
        "cs sk",
        "Model to po czesku i słowacku też „model”",
    ),
    (
        "menu.export_sota",
        "cs sk",
        "Eksport to po czesku i słowacku „export”",
    ),
    (
        "multiop.port",
        "cs sk",
        "Port to po czesku i słowacku też „port”",
    ),
    (
        "qso.qsl_via",
        "cs sk uk",
        "Zwrot krótkofalarski „QSL via”, używany bez tłumaczenia",
    ),
    (
        "ref.filter_table",
        "cs",
        "Dane w plikach to po czesku „data”",
    ),
    (
        "sat.downlink",
        "cs sk uk",
        "Terminy łączności satelitarnej, używane bez tłumaczenia",
    ),
    (
        "sat.uplink",
        "cs sk uk",
        "Terminy łączności satelitarnej, używane bez tłumaczenia",
    ),
    (
        "tab.dx_cluster",
        "cs sk",
        "Po czesku i słowacku mówi się „DX cluster”",
    ),
    (
        "toolbar.cluster",
        "cs sk",
        "Po czesku i słowacku mówi się „DX cluster”",
    ),
    (
        "view.panel_cluster",
        "cs sk",
        "Po czesku i słowacku mówi się „DX cluster”",
    ),
    (
        "wizard.transceiver",
        "cs sk",
        "Transceiver to po czesku i słowacku też „transceiver”",
    ),
    (
        "wol.port_label",
        "cs sk",
        "Port to po czesku i słowacku też „port”",
    ),
    ("awards.tab_sp_dx", "cs sk uk", "Nazwa własna dyplomu"),
    ("awards.wae_title", "cs sk uk", "Nazwa własna dyplomu"),
    (
        "iota.col_prefix",
        "cs sk",
        "Prefiks to po czesku i słowacku „prefix”",
    ),
    ("sat.col_doppler_aos", "cs sk", "Nazwisko i skrót AOS"),
    (
        "cw.macro_f2_label",
        "cs sk",
        "Raport to po czesku i słowacku „report”",
    ),
    (
        "voice.text_label",
        "cs sk",
        "Tekst to po czesku i słowacku „text”",
    ),
    (
        "qsl.limit_label",
        "cs sk",
        "Limit to po czesku i słowacku też „limit”",
    ),
    (
        "qso.rec_stop",
        "cs sk",
        "STOP to po czesku i słowacku też „stop”; TX to skrót radiowy",
    ),
    (
        "contest_spots.mult.prefix",
        "cs sk",
        "Prefiks to po czesku i słowacku „prefix”",
    ),
    (
        "cluster.col_program_ref",
        "cs sk",
        "Program to po czesku i słowacku też „program”, a „ref.” skraca „reference” i „referencia”",
    ),
    (
        "waterfall.start_btn",
        "cs",
        "Start to po czesku też „start”",
    ),
    (
        "alerts.source_cluster",
        "cs sk",
        "Po czesku i słowacku mówi się „DX cluster”",
    ),
    ("entry_cmd.preview", "cs sk uk", "Nazwa klawisza i parametr"),
    (
        "tx_stop.button",
        "cs sk",
        "STOP to po czesku i słowacku też „stop”; TX to skrót radiowy",
    ),
    ("clubs.filter", "sk", "Filtr to po słowacku „filter”"),
    (
        "stats.drilldown_filter",
        "sk",
        "Filtr to po słowacku „filter”",
    ),
    ("toolbar.filter", "sk", "Filtr to po słowacku „filter”"),
    (
        "toolbar.bandmap",
        "de",
        "Panorama pasma to po niemiecku „Bandmap”; „Bandplan” to plan pasm",
    ),
    (
        "iota.col_action",
        "fr",
        "Działanie to po francusku też „action”",
    ),
    (
        "states.col_action",
        "fr",
        "Działanie to po francusku też „action”",
    ),
    (
        "qsl_mgr.col_action",
        "fr",
        "Działanie to po francusku też „action”",
    ),
    ("qso.date", "fr", "Data to po francusku też „date”"),
    ("manual_time.date", "fr", "Data to po francusku też „date”"),
    ("qso.btn_photo", "fr", "Zdjęcie to po francusku też „photo”"),
    (
        "theme.preview_danger",
        "es",
        "Błąd to po hiszpańsku też „error”",
    ),
];

fn identical_allowed(key: &str, lang: &str) -> bool {
    IDENTICAL_ALLOWED.iter().any(|(allowed, languages, _)| {
        *allowed == key && (*languages == EVERY_LANGUAGE || languages.split(' ').any(|l| l == lang))
    })
}

/// Ile tekstów może być takich samych jak po angielsku. Czeski i słowacki mają więcej słów
/// wspólnych z angielskim („server”, „port”, „text”, „model”, „report”).
fn identical_limit(lang: &str) -> usize {
    match lang {
        "cs" | "sk" => 60,
        _ => 40,
    }
}

#[test]
fn identical_allowed_is_bounded() {
    for lang in translated_codes() {
        let keys = IDENTICAL_ALLOWED.iter().map(|(key, _, _)| *key);
        let count = keys.filter(|key| identical_allowed(key, lang)).count();
        assert!(
            count <= identical_limit(lang),
            "IDENTICAL_ALLOWED przekracza limit {} dla języka '{lang}': {count}",
            identical_limit(lang)
        );
    }
    let keys: BTreeSet<&str> = IDENTICAL_ALLOWED.iter().map(|(key, _, _)| *key).collect();
    assert_eq!(keys.len(), IDENTICAL_ALLOWED.len(), "powtórzony klucz");
}

#[test]
fn identical_allowed_entries_are_used() {
    let locales_dir = Path::new("locales");
    let en_path = locales_dir.join("en.json");
    let en_content = fs::read_to_string(&en_path).unwrap();
    let en_json: serde_json::Value = serde_json::from_str(&en_content).unwrap();
    let en_map = en_json.as_object().unwrap();

    let mut non_en_maps = Vec::new();
    for lang in translated_codes() {
        let p = locales_dir.join(format!("{lang}.json"));
        let c = fs::read_to_string(&p).unwrap();
        let j: serde_json::Value = serde_json::from_str(&c).unwrap();
        non_en_maps.push((lang, j.as_object().unwrap().clone()));
    }

    for &(key, languages, reason) in IDENTICAL_ALLOWED {
        assert!(
            !reason.trim().is_empty(),
            "Wpis '{key}' w IDENTICAL_ALLOWED musi posiadać uzasadnienie"
        );
        let en_val = en_map.get(key).unwrap_or_else(|| {
            panic!("Wpis '{key}' z IDENTICAL_ALLOWED nie istnieje w en.json");
        });
        assert!(
            !languages.is_empty(),
            "Wpis '{key}' w IDENTICAL_ALLOWED nie podaje języka"
        );
        for language in languages.split(' ').filter(|_| languages != EVERY_LANGUAGE) {
            assert!(
                non_en_maps.iter().any(|(lang, _)| *lang == language),
                "Wpis '{key}' w IDENTICAL_ALLOWED: nieznany język '{language}'"
            );
        }
        for (lang, map) in &non_en_maps {
            if identical_allowed(key, lang) {
                assert_eq!(
                    map.get(key),
                    Some(en_val),
                    "Wpis '{key}' w IDENTICAL_ALLOWED jest zbędny dla języka '{lang}'"
                );
            }
        }
    }
}

/// Wyjątek dla czeskiego nie zwalnia niemieckiego.
#[test]
fn v160_6_identical_exception_is_per_language() {
    assert!(identical_allowed("worked_grid.station", "de"));
    assert!(identical_allowed("worked_grid.station", "fr"));
    assert!(!identical_allowed("worked_grid.station", "it"));
    assert!(identical_allowed("app.name", "it"));
    assert!(!identical_allowed("menu.settings", "de"));
}

#[test]
fn translations_are_not_english_copies() {
    let locales_dir = Path::new("locales");
    let en_path = locales_dir.join("en.json");
    let en_content = fs::read_to_string(&en_path).unwrap();
    let en_json: serde_json::Value = serde_json::from_str(&en_content).unwrap();
    let en_map = en_json.as_object().unwrap();

    let mut violations = Vec::new();

    for lang in translated_codes() {
        let p = locales_dir.join(format!("{lang}.json"));
        let c = fs::read_to_string(&p).unwrap();
        let j: serde_json::Value = serde_json::from_str(&c).unwrap();
        let map = j.as_object().unwrap();

        for (k, en_val) in en_map {
            if identical_allowed(k, lang) {
                continue;
            }
            if map.get(k) == Some(en_val) {
                violations.push((lang, k.clone(), en_val.as_str().unwrap().to_string()));
            }
        }
    }

    if !violations.is_empty() {
        let mut msg = format!(
            "Wykryto {} nieprzetłumaczonych kopii języka angielskiego poza IDENTICAL_ALLOWED:\n",
            violations.len()
        );
        for (lang, k, val) in violations {
            msg.push_str(&format!("  [{lang}] '{k}' == {val:?}\n"));
        }
        panic!("{msg}");
    }
}

#[test]
fn all_locales_have_identical_parameter_sets() {
    let locales_dir = Path::new("locales");
    let ref_path = locales_dir.join("pl.json");
    let ref_content = fs::read_to_string(&ref_path).unwrap();
    let ref_json: serde_json::Value = serde_json::from_str(&ref_content).unwrap();
    let ref_map = ref_json.as_object().unwrap();

    for lang in language_codes() {
        if lang == "pl" {
            continue;
        }
        let p = locales_dir.join(format!("{lang}.json"));
        let c = fs::read_to_string(&p).unwrap();
        let j: serde_json::Value = serde_json::from_str(&c).unwrap();
        let map = j.as_object().unwrap();

        for (k, pl_val) in ref_map {
            let pl_text = pl_val.as_str().unwrap();
            let pl_params = extract_params("pl.json", k, pl_text);

            let other_val = map.get(k).unwrap_or_else(|| {
                panic!("Brak klucza '{k}' w {lang}.json");
            });
            let other_text = other_val.as_str().unwrap();
            let other_params = extract_params(&format!("{lang}.json"), k, other_text);

            assert_eq!(
                pl_params, other_params,
                "Rozbieżność parametrów dla klucza '{k}' między pl ({pl_params:?}) a {lang} ({other_params:?})"
            );
        }
    }
}

#[test]
fn catalog_has_no_dead_keys() {
    let locales_dir = Path::new("locales");
    let pl_path = locales_dir.join("pl.json");
    let pl_content = fs::read_to_string(&pl_path).unwrap();
    let pl_json: serde_json::Value = serde_json::from_str(&pl_content).unwrap();
    let pl_map = pl_json.as_object().unwrap();

    let mut code_files = Vec::new();
    collect_rs_files(Path::new("src"), &mut code_files);
    collect_rs_files(Path::new("tests"), &mut code_files);

    let mut combined_sources = String::new();
    for f in &code_files {
        if let Ok(c) = fs::read_to_string(f) {
            combined_sources.push_str(&c);
            combined_sources.push('\n');
        }
    }
    if let Ok(c) = fs::read_to_string("build.rs") {
        combined_sources.push_str(&c);
        combined_sources.push('\n');
    }
    if let Ok(c) = fs::read_to_string("README.md") {
        combined_sources.push_str(&c);
        combined_sources.push('\n');
    }
    if let Ok(c) = fs::read_to_string("locales/README.md") {
        combined_sources.push_str(&c);
        combined_sources.push('\n');
    }

    let mut dead_keys = Vec::new();

    for key in pl_map.keys() {
        let const_ident = key.replace('.', "_").to_uppercase();
        let key_literal = format!("\"{key}\"");
        let const_pattern = format!("::{const_ident}");
        let const_pattern2 = format!("key::{const_ident}");

        let found = combined_sources.contains(&key_literal)
            || combined_sources.contains(&const_pattern)
            || combined_sources.contains(&const_pattern2)
            || combined_sources.contains(&const_ident);

        if !found {
            dead_keys.push(key.clone());
        }
    }

    if !dead_keys.is_empty() {
        panic!(
            "Wykryto {} martwych kluczy w katalogu lokalizacji:\n{:#?}",
            dead_keys.len(),
            dead_keys
        );
    }
}

#[test]
fn manual_languages_have_identical_section_ids() {
    let mut ids_per_lang: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    for lang in language_codes() {
        let path = format!("locales/manual/{lang}.json");
        let content =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("Failed to read {path}: {e}"));
        let list: Vec<serde_json::Value> = serde_json::from_str(&content)
            .unwrap_or_else(|e| panic!("File '{path}' is not valid JSON: {e}"));
        let ids: BTreeSet<String> = list
            .into_iter()
            .enumerate()
            .map(|(idx, val)| {
                val.get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| panic!("File '{path}', section #{idx}: missing id"))
                    .to_string()
            })
            .collect();
        ids_per_lang.insert(lang, ids);
    }

    let ref_ids = &ids_per_lang["pl"];
    assert!(!ref_ids.is_empty(), "Reference manual must not be empty");
    for lang in language_codes() {
        assert_eq!(
            &ids_per_lang[lang], ref_ids,
            "Manual section IDs in '{lang}' differ from 'pl'"
        );
    }
}

#[test]
fn manual_languages_have_identical_order() {
    let mut order_per_lang: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    for lang in language_codes() {
        let path = format!("locales/manual/{lang}.json");
        let content =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("Failed to read {path}: {e}"));
        let list: Vec<serde_json::Value> = serde_json::from_str(&content)
            .unwrap_or_else(|e| panic!("File '{path}' is not valid JSON: {e}"));
        let ids: Vec<String> = list
            .into_iter()
            .enumerate()
            .map(|(idx, val)| {
                val.get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| panic!("File '{path}', section #{idx}: missing id"))
                    .to_string()
            })
            .collect();
        order_per_lang.insert(lang, ids);
    }

    let ref_order = &order_per_lang["pl"];
    for lang in language_codes() {
        assert_eq!(
            &order_per_lang[lang], ref_order,
            "Manual section order in '{lang}' differs from 'pl'"
        );
    }
}

#[test]
fn manual_has_no_empty_titles_or_bodies() {
    for lang in language_codes() {
        let path = format!("locales/manual/{lang}.json");
        let content =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("Failed to read {path}: {e}"));
        let list: Vec<serde_json::Value> = serde_json::from_str(&content)
            .unwrap_or_else(|e| panic!("File '{path}' is not valid JSON: {e}"));
        for (idx, sec) in list.iter().enumerate() {
            let id = sec.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let title = sec.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let body = sec.get("body").and_then(|v| v.as_str()).unwrap_or("");

            assert!(!id.trim().is_empty(), "Empty id in {path} section #{idx}");
            assert!(
                !title.trim().is_empty(),
                "Empty title in {path} section '{id}'"
            );
            assert!(
                !body.trim().is_empty(),
                "Empty body in {path} section '{id}'"
            );
        }
    }
}

#[test]
fn manual_returns_every_language() {
    use splogbook::core::i18n::{Language, manual};

    for lang in Language::ALL {
        let sections = manual(lang);
        assert_eq!(
            sections.len(),
            17,
            "manual({:?}) should return exactly 17 sections",
            lang
        );
        for sec in sections {
            assert!(
                !sec.id.trim().is_empty(),
                "manual({:?}) section id must not be empty",
                lang
            );
            assert!(
                !sec.title.trim().is_empty(),
                "manual({:?}) section title must not be empty",
                lang
            );
            assert!(
                !sec.body.trim().is_empty(),
                "manual({:?}) section body must not be empty",
                lang
            );
        }
    }
}

#[test]
fn user_manual_renderer_has_no_embedded_translatable_sections() {
    let content = fs::read_to_string("src/gui/user_manual.rs")
        .expect("Failed to read src/gui/user_manual.rs");
    assert!(
        !content.contains("MANUAL_SECTIONS"),
        "src/gui/user_manual.rs must not define MANUAL_SECTIONS static array"
    );
    assert!(
        !content.contains("MANUAL_SECTIONS_EN"),
        "src/gui/user_manual.rs must not define MANUAL_SECTIONS_EN static array"
    );
    assert!(
        !content.contains("Pierwsze kroki"),
        "src/gui/user_manual.rs must not contain hardcoded manual section text"
    );
    assert!(
        !content.contains("Getting Started"),
        "src/gui/user_manual.rs must not contain hardcoded manual section text"
    );
}

#[test]
fn guards_have_no_pending_whitelists() {
    let content =
        fs::read_to_string("tests/i18n_guard.rs").expect("Failed to read tests/i18n_guard.rs");
    let p_files = concat!("PENDING_", "FILES");
    let p_mods = concat!("PENDING_", "MODULES");
    assert!(
        !content.contains(p_files),
        "tests/i18n_guard.rs must not contain any pending whitelist constant or check"
    );
    assert!(
        !content.contains(p_mods),
        "tests/i18n_guard.rs must not contain any pending whitelist constant or check"
    );
}

#[test]
fn domain_errors_substitute_all_parameters() {
    use splogbook::core::i18n::Language;

    let sample_messages = vec![
        splogbook::cat::rig::RigError::NotConnected.msg(),
        splogbook::cat::rig::RigError::Connect {
            endpoint: "127.0.0.1".into(),
            detail: "connection refused".into(),
        }
        .msg(),
        splogbook::cloud::hamqth::HamQthError::NotConfigured.msg(),
        splogbook::core::feed::FeedError::Status(503).msg(),
        splogbook::cloud::wspr::WsprError::InvalidCallsign.msg(),
        splogbook::core::adif::AdifError::Read("unexpected EOF".into()).msg(),
        splogbook::core::backup::BackupError::SourceNotFound.msg(),
        splogbook::core::callbook::CallbookError::NotFound.msg(),
        splogbook::core::database::journals::JournalError::CannotDeleteDefault.msg(),
        splogbook::core::ingest::IngestError::EmptyCallsign.msg(),
        splogbook::core::qso::QsoIssue::EmptyCallsign.msg(),
        splogbook::core::qso::QsoWarning::Iota("EU-140".into()).msg(),
        splogbook::core::sota_export::SotaExportError::InvalidDate {
            callsign: "SP6INA".into(),
        }
        .msg(),
        splogbook::sync::error::SyncError::SecretRequired.msg(),
    ];

    for lang in Language::ALL {
        for msg in &sample_messages {
            let rendered = msg.text(lang);
            assert!(
                !rendered.contains('{') && !rendered.contains('}'),
                "Unsubstituted placeholder in message for {lang:?}: {rendered}"
            );
            assert!(
                !rendered.trim().is_empty(),
                "Empty rendered message for {lang:?}"
            );
        }
    }
}

#[test]
fn allowed_ui_tokens_are_not_translatable_text() {
    // Lista wyjątków jest na symbole, kody i nazwy techniczne — nie na zdania do tłumaczenia.
    for token in ALLOWED_EXACT_TOKENS {
        assert!(
            !token.chars().any(|c| POLISH_DIACRITICS.contains(&c)),
            "ALLOWED_EXACT_TOKENS: polski tekst «{token}» musi trafić do katalogu tłumaczeń"
        );
        assert!(
            !token.starts_with("np. ") && !token.starts_with("e.g. "),
            "ALLOWED_EXACT_TOKENS: przykład «{token}» musi używać klucza common.example"
        );
        for word in [
            "Haslo",
            "Lokalny",
            "Zatrzymaj",
            "PRZERWIJ",
            "Wykryto",
            "Zapisano",
        ] {
            assert!(
                !token.contains(word),
                "ALLOWED_EXACT_TOKENS: «{token}» zawiera polskie słowo «{word}»"
            );
        }
    }
}

/// Miejsca, w których tekst trafia do użytkownika jako komunikat (powiadomienie, pasek
/// stanu, dziennik synchronizacji, okna stanu).
const MESSAGE_SINKS: &[&str] = &[
    "push_status_toast(",
    "status_message = Some(",
    "report_error(",
    "report_warning(",
    "push_log(",
    "online_sync_logs.push(",
    "_status = Some(",
    "test_result = Some(",
    "error_message = Some(",
    "message: format!(",
    ".send((",
];

/// Literał zawiera słowo do tłumaczenia: ciąg co najmniej trzech małych liter poza
/// symbolami zastępczymi `{...}`.
fn literal_has_words(lit: &str) -> bool {
    let mut bare = String::new();
    let mut depth = 0;
    for c in lit.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let mut run = 0;
    for c in bare.chars() {
        if c.is_lowercase() {
            run += 1;
            if run >= 3 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn message_violations(content: &str) -> Vec<(usize, String)> {
    let code = content.split("#[cfg(test)]").next().unwrap_or_default();
    let lines: Vec<&str> = code.lines().collect();
    let mut violations = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.contains("log::") {
            continue;
        }
        let Some(sink) = MESSAGE_SINKS.iter().filter_map(|s| line.find(s)).min() else {
            continue;
        };
        // Wywołanie może zajmować kilka kolejnych wierszy.
        let chunk: String = lines[idx..(idx + 8).min(lines.len())].join(" ");
        let start = sink;
        let mut depth = 0i32;
        let mut end = chunk.len();
        for (pos, ch) in chunk[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + pos;
                        break;
                    }
                }
                _ => {}
            }
        }
        let call = &chunk[start..end];
        if call.contains("tr(") || call.contains("Msg::new") || call.contains("key::") {
            continue;
        }
        let mut rest = call;
        while let Some(q) = rest.find('"') {
            let after = &rest[q + 1..];
            let Some(close) = after.find('"') else { break };
            let lit = &after[..close];
            if literal_has_words(lit) {
                violations.push((idx + 1, lit.to_string()));
            }
            rest = &after[close + 1..];
        }
    }
    violations
}

#[test]
fn gui_messages_are_localized() {
    let mut files = Vec::new();
    collect_rs_files(Path::new("src/gui"), &mut files);
    let mut report = Vec::new();
    for path in files {
        let path_str = path.to_string_lossy().replace('\\', "/");
        if path_str.ends_with("app_tests.rs") {
            continue;
        }
        let content = fs::read_to_string(&path).unwrap();
        for (line, lit) in message_violations(&content) {
            report.push(format!("{path_str}:{line}: «{lit}»"));
        }
    }
    assert!(
        report.is_empty(),
        "Komunikaty dla użytkownika budowane z tekstu w kodzie (użyj tr/Msg):\n{}",
        report.join("\n")
    );
}

#[test]
fn message_rule_flags_words_but_not_placeholders() {
    assert!(literal_has_words("Zaimportowano {count} QSO"));
    assert!(literal_has_words("Error: {e}"));
    assert!(!literal_has_words("{prefix}: OK [{}], Err [{}]"));
    assert!(!literal_has_words("⚠ {text}"));
    assert!(!literal_has_words("{:.1} kHz"));
    let code = "fn a() {\n    app.gui.chrome.push_status_toast(\n        Sev::Info,\n        format!(\"Zapisano {x}\"),\n    );\n}\n";
    assert_eq!(message_violations(code).len(), 1);
    let ok = "fn a() {\n    app.gui.chrome.push_status_toast(Sev::Info, tr(key::X, lang));\n}\n";
    assert!(message_violations(ok).is_empty());
}

/// Ścieżki menu cytowane w podręczniku muszą odpowiadać bieżącym etykietom interfejsu
/// w tym samym języku (po zmianie etykiety podręcznik nie może prowadzić donikąd).
#[test]
fn manual_menu_paths_match_interface_labels() {
    // (sekcja, klucze etykiet tworzące ścieżkę)
    const PATHS: &[(&str, &[&str])] = &[
        ("start", &["menu.settings", "settings.language"]),
        (
            "start",
            &["settings.language", "settings.report_translation"],
        ),
        ("logging", &["menu.settings", "settings.backup_menu"]),
        ("logging", &["menu.log", "menu.backup"]),
        ("troubleshooting", &["menu.log", "menu.restore_backup"]),
        ("troubleshooting", &["menu.help", "help.open_data_dir"]),
        (
            "troubleshooting",
            &["menu.tools", "menu.references", "ref.cf_install"],
        ),
    ];
    for lang in language_codes() {
        let labels: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(format!("locales/{lang}.json")).unwrap())
                .unwrap();
        let manual: Vec<serde_json::Value> = serde_json::from_str(
            &fs::read_to_string(format!("locales/manual/{lang}.json")).unwrap(),
        )
        .unwrap();
        for (section, keys) in PATHS {
            let body = manual
                .iter()
                .find(|s| s["id"] == *section)
                .and_then(|s| s["body"].as_str())
                .unwrap_or_else(|| panic!("[{lang}] brak sekcji {section}"));
            let path = keys
                .iter()
                .map(|k| {
                    labels[*k]
                        .as_str()
                        .unwrap_or_else(|| panic!("[{lang}] brak klucza {k}"))
                })
                .collect::<Vec<_>>()
                .join(" → ");
            assert!(
                body.contains(&path),
                "[{lang}] podręcznik ({section}) nie zawiera ścieżki menu: {path}"
            );
        }
    }
}

/// Teksty o zatrzymaniu nadawania zgadzają się z programem: nieznany stan prowadzi do okna
/// „Stan TX”, a podręcznik nazywa przycisk STOP tak samo jak pasek stanu.
#[test]
fn v160_7a_texts_about_stopping_name_the_right_window_and_button() {
    for lang in language_codes() {
        let read = |path: String| -> serde_json::Value {
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
        };
        let labels = read(format!("locales/{lang}.json"));
        let label = |key: &str| labels[key].as_str().unwrap();
        let unknown = label("digital.tx_unknown");
        assert!(
            unknown.contains(label("tx_status.title")),
            "[{lang}] {unknown}"
        );
        let manual = read(format!("locales/manual/{lang}.json"));
        let sections = manual.as_array().unwrap();
        let body = |id: &str| {
            let section = sections.iter().find(|section| section["id"] == id);
            section.unwrap()["body"].as_str().unwrap()
        };
        let mut shortcuts = body("shortcuts").lines();
        let ptt = shortcuts.find(|line| line.contains("Ctrl+F7")).unwrap();
        assert!(ptt.contains(label("tx_stop.button")), "[{lang}] {ptt}");
        assert!(body("station").contains("⇄ A/B"), "[{lang}]");
        let mut station = body("station").lines();
        let stop = station
            .find(|line| line.contains(label("tx_stop.button")))
            .unwrap();
        assert!(
            stop.contains("WSJT-X, JTDX") && stop.contains("JS8Call"),
            "[{lang}] {stop}"
        );
        // Nagranie przerwane awarią wraca tylko w Linuksie (`RG-5-LOW-01`).
        let logging = body("logging");
        assert!(
            logging.contains("- Linux") && logging.contains("Windows "),
            "[{lang}]"
        );
        assert!(!body("export").contains("щоне частіше"), "[{lang}]");
    }
}

#[test]
fn cldr_pluralization_rules_of_polish_russian_and_french() {
    use splogbook::core::i18n::{Language, PluralCategory, plural_category, select_plural};

    // Polish: 1 -> One; 2..4 (not 12..14) -> Few; 0, 5..21, 25 -> Many
    assert_eq!(plural_category(Language::Pl, 1), PluralCategory::One);
    assert_eq!(plural_category(Language::Pl, 2), PluralCategory::Few);
    assert_eq!(plural_category(Language::Pl, 5), PluralCategory::Many);
    assert_eq!(plural_category(Language::Pl, 12), PluralCategory::Many);
    assert_eq!(plural_category(Language::Pl, 22), PluralCategory::Few);
    assert_eq!(plural_category(Language::Pl, 25), PluralCategory::Many);
    assert_eq!(
        select_plural(
            Language::Pl,
            3,
            "łączność",
            "łączności",
            "łączności",
            "łączności"
        ),
        "łączności"
    );

    // Russian: 1, 21 -> One (not 11); 2, 22 -> Few (not 12..14); 5, 11 -> Many
    assert_eq!(plural_category(Language::Ru, 1), PluralCategory::One);
    assert_eq!(plural_category(Language::Ru, 2), PluralCategory::Few);
    assert_eq!(plural_category(Language::Ru, 5), PluralCategory::Many);
    assert_eq!(plural_category(Language::Ru, 11), PluralCategory::Many);
    assert_eq!(plural_category(Language::Ru, 21), PluralCategory::One);
    assert_eq!(plural_category(Language::Ru, 22), PluralCategory::Few);

    // French: 0, 1 -> One; 2 -> Other
    assert_eq!(plural_category(Language::Fr, 0), PluralCategory::One);
    assert_eq!(plural_category(Language::Fr, 1), PluralCategory::One);
    assert_eq!(plural_category(Language::Fr, 2), PluralCategory::Other);

    // English, German, Spanish, Italian: 1 -> One; 0, 2 -> Other
    // — sprawdza je `v160_6_plural_category_of_every_language`.
}

/// Liczba mnoga według CLDR dla każdego języka programu; dla nowego języka tabela się nie
/// skompiluje, dopóki ktoś nie wpisze jego form.
#[test]
fn v160_6_plural_category_of_every_language() {
    use splogbook::core::i18n::PluralCategory::{Few, Many, One, Other};
    use splogbook::core::i18n::plural_category;

    const COUNTS: [u64; 12] = [0, 1, 2, 4, 5, 11, 12, 21, 22, 25, 101, 111];
    for lang in Language::ALL {
        let expected = match lang {
            Language::Pl => [
                Many, One, Few, Few, Many, Many, Many, Many, Few, Many, Many, Many,
            ],
            Language::Ru | Language::Uk => [
                Many, One, Few, Few, Many, Many, Many, One, Few, Many, One, Many,
            ],
            Language::Cs | Language::Sk => [
                Other, One, Few, Few, Other, Other, Other, Other, Other, Other, Other, Other,
            ],
            Language::Fr => [
                One, One, Other, Other, Other, Other, Other, Other, Other, Other, Other, Other,
            ],
            Language::En | Language::De | Language::Es | Language::It => [
                Other, One, Other, Other, Other, Other, Other, Other, Other, Other, Other, Other,
            ],
        };
        assert_eq!(
            COUNTS.map(|n| plural_category(lang, n)),
            expected,
            "{lang:?}"
        );
    }
}

/// Listy języków wpisane w kod: tablice z co najmniej trzema `Language::…` albo kodami.
fn written_language_lists(source: &str) -> Vec<(usize, String)> {
    let codes: BTreeSet<String> = language_codes().map(|code| format!("\"{code}\"")).collect();
    let variants: BTreeSet<String> = Language::ALL
        .iter()
        .map(|lang| format!("Language::{lang:?}"))
        .collect();
    let mut found = Vec::new();
    let mut open = Vec::new();
    for (at, c) in source.char_indices() {
        match c {
            '[' => open.push(at),
            ']' => {
                let Some(start) = open.pop() else { continue };
                let list = &source[start..=at];
                let words: BTreeSet<&str> = list
                    .split(|c: char| !(c.is_alphanumeric() || c == ':' || c == '"' || c == '_'))
                    .map(|word| word.trim_start_matches("crate::core::i18n::"))
                    .collect();
                let count = |names: &BTreeSet<String>| {
                    let used = names.iter().filter(|name| words.contains(name.as_str()));
                    used.count()
                };
                if !list.contains(';') && (count(&variants) >= 3 || count(&codes) >= 3) {
                    let line = source[..start].matches('\n').count() + 1;
                    found.push((line, list.to_string()));
                }
            }
            _ => {}
        }
    }
    found
}

/// Lista języków jest jedna (`Language::ALL`). Własna lista w kodzie albo teście zostałaby
/// bez następnego języka; wyjątkiem jest `build.rs`, którego pilnuje kompilator.
#[test]
fn v160_6_there_is_one_list_of_languages() {
    let mut files = Vec::new();
    collect_rs_files(Path::new("src"), &mut files);
    collect_rs_files(Path::new("tests"), &mut files);
    let mut found = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        for (line, list) in written_language_lists(&source) {
            found.push(format!("{}:{line}: {list}", file.display()));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    let sample = ["Pl", "En", "Ru"].map(|name| format!("Language::{name}"));
    let sample = format!("for lang in [{}] {{}}", sample.join(", "));
    assert_eq!(written_language_lists(&sample).len(), 1);
    let sample = format!("let all = [{:?}, {:?}, {:?}];", "pl", "de", "fr");
    assert_eq!(written_language_lists(&sample).len(), 1);
}

/// Pliki językowe i lista języków to ten sam zbiór: plik bez języka też jest błędem.
#[test]
fn v160_6_every_language_file_has_a_language() {
    let codes: BTreeSet<String> = language_codes().map(str::to_string).collect();
    for dir in ["locales", "locales/manual"] {
        let files = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path());
        let names: BTreeSet<String> = files
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, codes, "{dir}");
    }
}

/// Wszystkie teksty języka: interfejs i podręcznik.
fn all_texts(lang: &str) -> Vec<(String, String)> {
    let read = |path: String| -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    };
    let interface = read(format!("locales/{lang}.json"));
    let mut texts: Vec<(String, String)> = interface
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, text)| (key.clone(), text.as_str().unwrap().to_string()))
        .collect();
    for section in read(format!("locales/manual/{lang}.json"))
        .as_array()
        .unwrap()
    {
        let id = section["id"].as_str().unwrap();
        for field in ["title", "body"] {
            let text = section[field].as_str().unwrap().to_string();
            texts.push((format!("manual.{id}.{field}"), text));
        }
    }
    texts
}

/// Tekst bez parametrów `{…}`.
fn without_params(text: &str) -> String {
    static PARAM: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\{[^}]*\}").unwrap());
    PARAM.replace_all(text, " ").into_owned()
}

/// Litery, których dany język nie ma. Zostały po sąsiednim języku albo po polskim oryginale.
fn foreign_letters(lang: &str) -> &'static str {
    match lang {
        "cs" => "łąężźćśńľĺŕäô",
        "sk" => "łąężźćśńřěů",
        "uk" => "ыэъё",
        "ru" => "іїєґ",
        _ => "",
    }
}

/// Nazwy własne z literami innego języka: (słowo, powód).
const FOREIGN_NAMES: &[(&str, &str)] = &[("Woźniak", "Nazwisko autora programu")];

fn words_with_foreign_letters(lang: &str, text: &str) -> Vec<String> {
    let letters = foreign_letters(lang);
    text.split(|c: char| !c.is_alphabetic())
        .filter(|word| word.to_lowercase().chars().any(|c| letters.contains(c)))
        .filter(|word| !FOREIGN_NAMES.iter().any(|(name, _)| name == word))
        .map(str::to_string)
        .collect()
}

#[test]
fn v160_6_no_letters_of_another_language() {
    let mut found = Vec::new();
    for lang in language_codes() {
        for (key, text) in all_texts(lang) {
            for word in words_with_foreign_letters(lang, &text) {
                found.push(format!("[{lang}] {key}: {word}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    let wrong = |lang, text| words_with_foreign_letters(lang, text).len();
    assert_eq!(wrong("cs", "łączność, môže, uložit"), 2);
    assert_eq!(wrong("sk", "uložit řádek, zapisać, uložiť"), 2);
    assert_eq!(wrong("uk", "объект, Ёлка, об’єкт"), 2);
    assert_eq!(wrong("ru", "зв’язок і, связь"), 1);
    assert!(words_with_foreign_letters("cs", "Mariusz Woźniak").is_empty());
    for (name, reason) in FOREIGN_NAMES {
        assert!(!reason.is_empty());
        let used = |lang| all_texts(lang).iter().any(|(_, text)| text.contains(name));
        assert!(language_codes().any(used), "{name}: zbędny wyjątek");
    }
}

/// Słowa, w których łacińskie litery stoją obok cyrylicy. `i`, `a`, `o`, `c`, `p`, `x` i `e`
/// wyglądają w obu alfabetach tak samo, a czytnik ekranu i wyszukiwanie ich nie łączą.
fn mixed_alphabet_words(text: &str) -> Vec<String> {
    let cyrillic = |c: char| ('\u{0400}'..='\u{052F}').contains(&c);
    without_params(text)
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| word.chars().any(cyrillic) && !word.chars().all(cyrillic))
        .map(str::to_string)
        .collect()
}

#[test]
fn v160_6_no_mixed_alphabets() {
    let mut found = Vec::new();
    for lang in language_codes() {
        for (key, text) in all_texts(lang) {
            for word in mixed_alphabet_words(&text) {
                found.push(format!("[{lang}] {key}: {word}"));
            }
            let cyrillic = text.chars().any(|c| ('\u{0400}'..='\u{052F}').contains(&c));
            if cyrillic && !matches!(lang, "ru" | "uk") {
                found.push(format!("[{lang}] {key}: cyrylica"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert_eq!(mixed_alphabet_words("зв’язoк"), ["язoк"]);
    assert_eq!(
        mixed_alphabet_words("Пiдказка DX-споти {call}"),
        ["Пiдказка"]
    );
}

/// Skróty z modyfikatorem i klawisze funkcyjne z tekstu, z nazwami modyfikatorów po angielsku.
fn key_shortcuts(text: &str) -> Vec<String> {
    let modifier = |name: &str| match name {
        "Ctrl" | "Strg" => Some("Ctrl"),
        "Shift" | "Umschalt" | "Maj" | "Mayús" | "Maiusc" => Some("Shift"),
        "Alt" => Some("Alt"),
        _ => None,
    };
    let mut found: Vec<String> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '+'))
        .filter_map(|word| {
            let mut names: Vec<&str> = word.split('+').collect();
            let key = names.pop()?;
            let number = key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok());
            let function_key = number.is_some_and(|n| (1..=12).contains(&n));
            let sign = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit();
            let letter = key.len() == 1 && key.chars().all(sign) && !names.is_empty();
            if !function_key && !letter {
                return None;
            }
            let mut parts = names
                .into_iter()
                .map(modifier)
                .collect::<Option<Vec<_>>>()?;
            parts.push(key);
            Some(parts.join("+"))
        })
        .collect();
    found.sort();
    found
}

/// Nazwy klawiszy, których `ru`, `cs`, `sk` i `uk` nie tłumaczą.
fn named_keys(text: &str) -> Vec<String> {
    static KEYS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\b(Enter|Esc|Tab|Delete|Home|End|Page Up|Page Down)\b").unwrap()
    });
    let mut found: Vec<String> = KEYS
        .find_iter(text)
        .map(|key| key.as_str().to_string())
        .collect();
    found.sort();
    found
}

#[test]
fn v160_6_same_key_shortcuts_as_in_polish() {
    let polish: BTreeMap<String, String> = all_texts("pl").into_iter().collect();
    let count: usize = polish.values().map(|text| key_shortcuts(text).len()).sum();
    assert!(count >= 20, "skrótów w tekstach polskich: {count}");
    let mut found = Vec::new();
    for lang in language_codes() {
        for (key, text) in all_texts(lang) {
            let source = &polish[&key];
            let (expected, actual) = (key_shortcuts(source), key_shortcuts(&text));
            if expected != actual {
                found.push(format!("[{lang}] {key}: {expected:?} / {actual:?}"));
            }
            if matches!(lang, "ru" | "cs" | "sk" | "uk") && named_keys(source) != named_keys(&text)
            {
                found.push(format!("[{lang}] {key}: inne klawisze niż w pl"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert_eq!(
        key_shortcuts("Strg+Umschalt+F7, F1"),
        ["Ctrl+Shift+F7", "F1"]
    );
    assert_ne!(key_shortcuts("Ctrl+F7"), key_shortcuts("Ctrl+Shift+F7"));
    assert_ne!(named_keys("Enter"), named_keys("Tab"));
}

/// Grupa portów szeregowych według podręcznika: nazwy dystrybucji z wiersza nad poleceniem.
fn serial_group_systems(body: &str, group: &str) -> String {
    let lines: Vec<&str> = body.lines().map(str::trim).collect();
    let command = format!("sudo usermod -aG {group} $USER");
    let at = lines.iter().position(|line| *line == command);
    lines[at.unwrap_or_else(|| panic!("brak polecenia: {command}")) - 1].to_string()
}

/// Fedora i openSUSE mają grupę `dialout`, a `uucp` ma Arch, tak samo jak w `README.md`.
#[test]
fn v160_6_1_the_manual_gives_the_serial_group_of_each_system() {
    let readme = fs::read_to_string("README.md").unwrap();
    let readme = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(readme.contains("(`dialout` on Ubuntu/Fedora/openSUSE, `uucp` on Arch)"));
    for lang in language_codes() {
        let texts = all_texts(lang);
        let (_, body) = texts
            .iter()
            .find(|(name, text)| name.contains("os_setup") && text.contains("usermod"))
            .unwrap();
        let (dialout, uucp) = (
            serial_group_systems(body, "dialout"),
            serial_group_systems(body, "uucp"),
        );
        for system in ["Ubuntu", "Debian", "Fedora", "openSUSE"] {
            assert!(dialout.contains(system), "{lang}: {system}: {dialout}");
            assert!(!uucp.contains(system), "{lang}: {system}: {uucp}");
        }
        assert!(
            uucp.contains("Arch") && uucp.contains("Manjaro"),
            "{lang}: {uucp}"
        );
        assert!(!dialout.contains("Arch"), "{lang}: {dialout}");
    }
}

/// Wyraz „log” w odmianie czeskiej i słowackiej, poza nazwami własnymi („Club Log”, „Super Log”)
/// i polem `log` w nazwach plików i funkcji.
fn log_words(text: &str) -> Vec<String> {
    const FORMS: &[&str] = &[
        "log", "logu", "logy", "logem", "logom", "logů", "logov", "logům", "logoch", "logech",
        "lozích", "logmi",
    ];
    let mut found = Vec::new();
    let mut before = "";
    for word in text.split_whitespace() {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let name = matches!(before, "Club" | "Super") && bare.starts_with("Log");
        if !name && FORMS.contains(&bare.to_lowercase().as_str()) {
            found.push(format!("{before} {bare}"));
        }
        before = bare;
    }
    found
}

/// Po czesku i słowacku dziennik to zawsze „deník” i „denník”, tak jak w słowniku terminów.
#[test]
fn v160_6_1_czech_and_slovak_have_one_word_for_the_log() {
    let mut found = Vec::new();
    for lang in ["cs", "sk"] {
        for (name, text) in all_texts(lang) {
            for word in log_words(&text) {
                found.push(format!("{lang} {name}: {word}"));
            }
        }
    }
    assert!(found.is_empty(), "\n{}", found.join("\n"));
    assert_eq!(log_words("QSO v logu (log), v Club Logu").len(), 2);
    assert!(log_words("Club Log (DX Cluster & Super Log), login, SPLogbook").is_empty());
}

fn labels_of(lang: &str) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(format!("locales/{lang}.json")).unwrap()).unwrap()
}

/// Treść każdej sekcji podręcznika: identyfikator i tekst.
fn manual_of(lang: &str) -> BTreeMap<String, String> {
    let text = fs::read_to_string(format!("locales/manual/{lang}.json")).unwrap();
    let sections: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
    let field = |section: &serde_json::Value, name: &str| section[name].as_str().unwrap().into();
    let pairs = sections.iter().map(|s| (field(s, "id"), field(s, "body")));
    pairs.collect()
}

/// Rdzenie słów: nadawanie radiem i wysyłanie danych (`docs/TRANSLATION_GLOSSARY.md`).
fn transmit_and_send_stems(lang: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match lang {
        "pl" => (&["nada"], &["wysł", "wyśl", "wysy"]),
        "en" => (&["transmi"], &["send", "sent"]),
        "de" => (&["send", "sand"], &["hochlad", "hochgelad", "übermitt"]),
        "fr" => (&["émet", "émis"], &["envoy", "envoi"]),
        "es" => (&["transmi"], &["envi", "enví"]),
        "it" => (&["trasme", "trasmi"], &["invi"]),
        "ru" => (&["переда"], &["отправ"]),
        "cs" => (&["vysíl", "vysla", "vyšle"], &["odes", "odeš"]),
        "sk" => (&["vysie", "vysla", "vyšle"], &["odos", "odoš"]),
        "uk" => (&["переда"], &["надісл", "надсил", "відправ"]),
        other => panic!("brak słów dla języka {other}"),
    }
}

/// „Nadaj” uruchamia nadajnik, a „wyślij” przekazuje dane: to dwa różne słowa w każdym języku.
/// Przycisk z niewłaściwym słowem nie uprzedza, że radio zacznie nadawać.
#[test]
fn v160_7b_transmitting_and_sending_data_are_two_words() {
    const ON_AIR: &[&str] = &[
        "js8.send",
        "js8.heartbeat",
        "js8.text",
        "js8.allow_send",
        "js8.allow_send_warning",
        "js8.send_off",
        "js8.maybe_sent",
        "js8.unsupported",
        "js8.no_heartbeat",
        "market.desc.cw_macros",
        "market.desc.contest_assistant",
        "shortcuts.contest_macro",
        "cw.keyer_limit_reached",
        "cw.keyer_too_long",
        "cw.keyer_tx_refused",
        "cw.keyer_queue_full",
    ];
    // „RST Sent” i „Sent exchange” to stałe nazwy angielskie, niemieckie i romańskie; czeski
    // i słowacki mają na raport i kod własne słowo.
    const REPORT: &[&str] = &[
        "contest.sent_exchange",
        "contest.sent_exchange_empty",
        "qso.rst_sent",
    ];
    const DATA: &[&str] = &[
        "queue.state_sending",
        "queue.send_again_btn",
        "queue.resend_btn",
        "queue.first_all_btn",
        "sync.cloudlog_upload_btn",
        "sync.live_auto_upload",
        "sync.queue_status_sending",
        "cluster.send_spot",
        "cmd.send_spot",
        "clublog.file_btn",
        "psk_send.test",
        "services.only_sends",
    ];
    let mut wrong = Vec::new();
    for lang in language_codes() {
        let labels = labels_of(lang);
        let (transmit, send) = transmit_and_send_stems(lang);
        let report: &[&str] = if matches!(lang, "cs" | "sk") {
            send
        } else {
            &[]
        };
        for (keys, forbidden) in [(ON_AIR, send), (REPORT, report), (DATA, transmit)] {
            for key in keys {
                let text = labels[*key].as_str().unwrap();
                let lower = text.to_lowercase();
                if forbidden.iter().any(|stem| lower.contains(stem)) {
                    wrong.push(format!("[{lang}] {key}: {text}"));
                }
            }
        }
        let digital = &manual_of(lang)["digital"];
        for key in ["js8.send", "js8.heartbeat"] {
            let label = labels[key].as_str().unwrap();
            if !digital.contains(label) {
                wrong.push(format!("[{lang}] podręcznik nie podaje nazwy „{label}”"));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Program nie ma wbudowanej bazy managerów, wysp ani prefiksów, więc teksty nie podają jej nazwy
/// ani liczby wpisów.
#[test]
fn v160_7b_texts_do_not_promise_a_built_in_database() {
    const KEYS: &[&str] = &[
        "ref.iota_db",
        "ref.prefix_manager",
        "ref.qsl_managers",
        "qso.search_manager_tooltip",
        "iota.results_count",
        "iota.db_info",
        "states.results_count",
        "prefix.browser_title",
        "prefix.db_info",
        "qsl_mgr.browser_title",
        "qsl_mgr.db_info",
    ];
    let mut wrong = Vec::new();
    for lang in language_codes() {
        for (name, text) in all_texts(lang) {
            if text.to_lowercase().contains("servicelog") {
                wrong.push(format!("[{lang}] {name}: {text}"));
            }
        }
        let labels = labels_of(lang);
        for key in KEYS {
            let text = labels[*key].as_str().unwrap();
            if text.chars().any(|c| c.is_ascii_digit()) {
                wrong.push(format!("[{lang}] {key}: {text}"));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Dwa przyciski o różnym działaniu nie mają tej samej nazwy, a data i czas mówią, że to UTC.
#[test]
fn v160_7b_different_things_have_different_names() {
    let mut wrong = Vec::new();
    for lang in language_codes() {
        let labels = labels_of(lang);
        let label = |key: &str| {
            let text = labels[key].as_str().unwrap();
            text.trim_end_matches('…').to_lowercase()
        };
        for (one, other) in [
            ("btn.clear", "btn.delete"),
            ("toolbar.bandmap", "bandplan.menu"),
            ("toolbar.journal", "toolbar.log"),
            ("qso.qth", "qso.pga"),
        ] {
            if label(one) == label(other) {
                wrong.push(format!("[{lang}] {one} = {other}: {}", label(one)));
            }
        }
        for key in ["qso.date", "qso.time"] {
            if !label(key).contains("utc") {
                wrong.push(format!("[{lang}] {key} bez UTC: {}", label(key)));
            }
        }
        let path = format!(
            "{} → {}",
            label("menu.radio"),
            label("tools.cat_connection")
        );
        if !label("wizard.cat_hint").contains(&path) {
            wrong.push(format!("[{lang}] wizard.cat_hint nie prowadzi do: {path}"));
        }
        for key in ["tools.cat_connection", "wizard.cat_hint"] {
            if label(key).contains("4.7") {
                wrong.push(format!("[{lang}] {key}: wersja Hamlib zależy od systemu"));
            }
        }
        let macros = splogbook::gui::state::cw::CW_MACRO_COUNT;
        if !label("tools.cw_macros").contains(&format!("f1-f{macros})")) {
            wrong.push(format!("[{lang}] {}", label("tools.cw_macros")));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Podręcznik opisuje tylko to, co program robi, i podaje te same liczby co kod.
#[test]
fn v160_7b_the_manual_describes_only_what_the_program_does() {
    use splogbook::core::{adif::ADIF_VERSION, satellite::default_satellites};
    // (sekcja albo „*”, tekst, którego być nie może, powód)
    const FALSE: &[(&str, &str, &str)] = &[
        ("*", "sp7pka", "ten węzeł nie działa"),
        ("*", "Hamlib 4.7", "wersja zależy od systemu"),
        ("*", "WINIT_UNIX_BACKEND", "ta zmienna nic nie robi"),
        ("contest", "EDI", "nie ma eksportu EDI"),
        ("contest", "ADIF 3.1.5", "inna wersja"),
        ("export", "ADIF 3.1.5", "inna wersja"),
        ("satellites", "SGP4", "orbita jest kołowa"),
        ("satellites", "QO-100", "nie ma go na liście"),
        ("satellites", "footprint", "program go nie liczy"),
        ("p2p", "UUID", "ramka go nie ma"),
        ("p2p", "SHA-256", "stacje porównują dane QSO"),
        ("awards", "2477", "liczba wpisów jest inna"),
        ("awards", "2,477", "liczba wpisów jest inna"),
        ("awards", "2.477", "liczba wpisów jest inna"),
        ("cluster", "30 spot", "okno ma 15 minut"),
        ("cluster", "30 спот", "okno ma 15 minut"),
    ];
    let mut wrong = Vec::new();
    for lang in language_codes() {
        let manual = manual_of(lang);
        let labels = labels_of(lang);
        for (id, text, why) in FALSE {
            for (section, body) in &manual {
                if (*id == "*" || id == section) && body.contains(text) {
                    wrong.push(format!("[{lang}] {section}: „{text}” — {why}"));
                }
            }
        }
        let mut needs = |section: &str, text: &str| {
            if !manual[section].contains(text) {
                wrong.push(format!("[{lang}] {section}: brakuje „{text}”"));
            }
        };
        let (_, host, port) = splogbook::cluster::telnet::CLUSTER_PRESETS[0];
        needs("start", &format!("{host}:{port}"));
        needs("start", "PGA");
        needs("contest", "599 15");
        needs("cluster", "15 ");
        for section in ["contest", "export"] {
            needs(section, &format!("ADIF {ADIF_VERSION}"));
        }
        for satellite in default_satellites() {
            needs("satellites", satellite.name.split(' ').next().unwrap());
        }
        for port in ["8080", "4534", "2237", "7373"] {
            needs("os_setup", port);
        }
        for (section, key) in [
            ("satellites", "sat.set_frequencies"),
            ("plugins", "plugins.allow_rotor"),
            ("plugins", "plugins.allow_fields"),
            ("digital", "foreign_qso.title"),
            ("logging", "photo.show"),
        ] {
            needs(section, labels[key].as_str().unwrap());
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Ten sam skrót programu jest w tej samej sekcji w każdym języku.
#[test]
fn v160_7b_every_manual_names_the_same_program_shortcuts() {
    let placeholders = |body: &str| -> Vec<String> {
        let found = body.split("{key:").skip(1);
        let mut keys: Vec<String> = found.map(|t| t.split('}').next().unwrap().into()).collect();
        keys.sort();
        keys
    };
    let polish = manual_of("pl");
    for lang in translated_codes() {
        for (id, body) in manual_of(lang) {
            let (found, expected) = (placeholders(&body), placeholders(&polish[&id]));
            assert_eq!(found, expected, "[{lang}] {id}");
        }
    }
}
