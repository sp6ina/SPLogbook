// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! STAGE-V141 #7 — strażniki architektury uruchamiane w zwykłym `cargo test`:
//!
//! * „ratchet” `.lock()` w `src/gui/**` (roadmapa v3 §5.4, §8.1) — liczba wywołań w kodzie
//!   produkcyjnym może tylko maleć; osobny limit dla `log_db.lock()`;
//! * granice modułów (D-29, §8.5) — zakazane odwołania między warstwami z jawną listą
//!   istniejących wyjątków, która może tylko maleć (decyzja OWNER 2026-12-07);
//! * „bez nowego C” (D-35, §8.3) — drzewo zależności celów Linux i Windows (`cargo tree
//!   --locked --offline`, bez zainstalowanych targetów) oraz konfiguracja paczek.
//!
//! Skaner pomija komentarze, literały tekstowe/znakowe, elementy `#[cfg(test)]` i moduły
//! testowe, zachowując numery linii, więc każde naruszenie jest raportowane jako `plik:linia`.
//! Zmiana limitów i list wyjątków — wyłącznie decyzją OWNER.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

// =============================================================================================
// Skaner kodu źródłowego
// =============================================================================================

mod scan {
    use std::path::{Path, PathBuf};

    fn is_ident_char(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }

    fn blank(out: &mut [char], from: usize, to: usize) {
        for slot in out.iter_mut().take(to).skip(from) {
            if *slot != '\n' {
                *slot = ' ';
            }
        }
    }

    /// Zastępuje komentarze oraz literały tekstowe i znakowe spacjami (znaki nowej linii
    /// zostają, więc numery linii się nie zmieniają). Czasy życia (`'a`) zostają.
    pub fn blank_comments_and_literals(src: &str) -> String {
        let chars: Vec<char> = src.chars().collect();
        let mut out = chars.clone();
        let n = chars.len();
        let at = |k: usize| chars.get(k).copied().unwrap_or('\0');
        let mut i = 0;
        while i < n {
            let c = chars[i];
            let prev = if i == 0 { '\0' } else { chars[i - 1] };
            if c == '/' && at(i + 1) == '/' {
                let start = i;
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
                blank(&mut out, start, i);
            } else if c == '/' && at(i + 1) == '*' {
                let start = i;
                let mut depth = 0usize;
                while i < n {
                    if chars[i] == '/' && at(i + 1) == '*' {
                        depth += 1;
                        i += 2;
                    } else if chars[i] == '*' && at(i + 1) == '/' {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                blank(&mut out, start, i);
            } else if (c == 'r' || ((c == 'b' || c == 'c') && at(i + 1) == 'r'))
                && !is_ident_char(prev)
            {
                // Surowy literał: r"…", r#"…"#, br"…", cr"…".
                let mut j = if c == 'r' { i + 1 } else { i + 2 };
                let mut hashes = 0;
                while at(j) == '#' {
                    hashes += 1;
                    j += 1;
                }
                if at(j) == '"' {
                    let start = i;
                    j += 1;
                    while j < n {
                        if chars[j] == '"' && (1..=hashes).all(|h| at(j + h) == '#') {
                            j += 1 + hashes;
                            break;
                        }
                        j += 1;
                    }
                    blank(&mut out, start, j.min(n));
                    i = j;
                } else {
                    i += 1;
                }
            } else if c == '"' {
                let start = i;
                i += 1;
                while i < n && chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
                blank(&mut out, start, i.min(n));
            } else if c == '\'' {
                if at(i + 1) == '\\' {
                    // '\n', '\'', '\u{1F600}'
                    let start = i;
                    let mut j = i + 3;
                    while j < n && chars[j] != '\'' && chars[j] != '\n' {
                        j += 1;
                    }
                    blank(&mut out, start, (j + 1).min(n));
                    i = j + 1;
                } else if at(i + 2) == '\'' && at(i + 1) != '\'' {
                    blank(&mut out, i, i + 3);
                    i += 3;
                } else {
                    i += 1; // czas życia
                }
            } else {
                i += 1;
            }
        }
        out.into_iter().collect()
    }

    /// Koniec atrybutu wyłącznie testowego zaczynającego się w `at` (`#[cfg(test)]`,
    /// `#[cfg(all(test, …))]`). `#[cfg(any(…, test))]` nie jest wyłącznie testowy.
    fn test_only_attribute(code: &[char], at: usize) -> Option<usize> {
        for prefix in ["#[cfg(test)]", "#[cfg(all(test,"] {
            let pattern: Vec<char> = prefix.chars().collect();
            if code.len() >= at + pattern.len() && code[at..at + pattern.len()] == pattern[..] {
                let mut depth = 0i32;
                for (k, c) in code.iter().enumerate().skip(at + 1) {
                    match c {
                        '[' | '(' => depth += 1,
                        ')' => depth -= 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(k + 1);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        None
    }

    /// Koniec elementu po atrybucie (audyt HIGH-02): `;` lub `,` na głębokości 0 (instrukcja,
    /// pole struktury, wariant enuma, ramię `match`), zamykająca klamra bloku otwartego na
    /// głębokości 0 (funkcja, moduł, `impl`, blok) albo — bez jej pochłaniania — niesparowana
    /// `}` (koniec otaczającego bloku: element był ostatni). Zagnieżdżenie `()`, `[]`, `{}`
    /// i `<>` (nawias kątowy otwiera tylko po identyfikatorze, `::` lub `&`; `->` i `=>` go
    /// nie zamykają) jest śledzone, więc `Vec<(A, B)>` czy `[u8; 2]` nie kończą elementu.
    pub(crate) fn item_end(code: &[char], from: usize) -> usize {
        let mut depth = 0i32;
        let mut angle = 0i32;
        let mut k = from;
        while k < code.len() {
            let c = code[k];
            let prev = if k == 0 { '\0' } else { code[k - 1] };
            let next = code.get(k + 1).copied().unwrap_or('\0');
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' => depth -= 1,
                '}' => {
                    if depth == 0 {
                        return k;
                    }
                    depth -= 1;
                    if depth == 0 {
                        return k + 1;
                    }
                }
                // Re-audyt LOW-R2-01: tylko na poziomie elementu (`depth == 0`), bez przesunięcia
                // `<<`, porównania `<=` i liczby przed `<` (`1<<4`) — inaczej niezamknięty
                // licznik pominąłby `;`/`,` i wyciął kod produkcyjny za elementem testowym.
                '<' if depth == 0
                    && next != '<'
                    && next != '='
                    && !prev.is_ascii_digit()
                    && (is_ident_char(prev) || prev == ':' || prev == '&') =>
                {
                    angle += 1;
                }
                '>' if depth == 0 && angle > 0 && prev != '-' && prev != '=' => angle -= 1,
                ';' | ',' if depth == 0 && angle == 0 => return k + 1,
                _ => {}
            }
            k += 1;
        }
        code.len()
    }

    /// Kod produkcyjny: bez komentarzy, literałów i elementów wyłącznie testowych. Zwraca też
    /// oryginalne teksty usuniętych elementów (do rozpoznania modułów testowych `mod x;`).
    pub fn production_code(src: &str) -> (String, Vec<String>) {
        let blanked: Vec<char> = blank_comments_and_literals(src).chars().collect();
        let original: Vec<char> = src.chars().collect();
        let mut out = blanked.clone();
        let mut removed = Vec::new();
        let mut i = 0;
        while i < blanked.len() {
            if blanked[i] == '#'
                && let Some(attr_end) = test_only_attribute(&blanked, i)
            {
                let end = item_end(&blanked, attr_end);
                removed.push(original[i..end].iter().collect());
                blank(&mut out, i, end);
                i = end;
            } else {
                i += 1;
            }
        }
        (out.into_iter().collect(), removed)
    }

    /// Pliki modułów zadeklarowanych jako testowe (`#[cfg(test)] mod x;`, także z `#[path]`).
    pub fn test_module_files(file: &Path, removed_items: &[String]) -> Vec<PathBuf> {
        let dir = file.parent().unwrap_or(Path::new("."));
        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let child_dir = if matches!(stem, "mod" | "lib" | "main") {
            dir.to_path_buf()
        } else {
            dir.join(stem)
        };
        let mut files = Vec::new();
        for item in removed_items {
            let flat = item.split_whitespace().collect::<Vec<_>>().join(" ");
            let Some(name) = flat
                .split("mod ")
                .nth(1)
                .and_then(|rest| rest.strip_suffix(';'))
                .map(str::trim)
                .filter(|name| !name.is_empty() && name.chars().all(is_ident_char))
            else {
                continue;
            };
            if let Some(path) = flat
                .split("#[path = \"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
            {
                files.push(dir.join(path));
            } else {
                files.push(child_dir.join(format!("{name}.rs")));
                files.push(child_dir.join(name));
            }
        }
        files
    }

    /// Numer linii (od 1) pozycji `byte`.
    pub fn line_of(code: &str, byte: usize) -> usize {
        code[..byte].matches('\n').count() + 1
    }

    /// Wywołania `.lock()` (dopuszczalne białe znaki i łańcuchy w wielu liniach) oraz w
    /// składni UFCS `Mutex::lock(&x)` (audyt MED-05): (linia, czy na `log_db`).
    pub fn lock_calls(code: &str) -> Vec<(usize, bool)> {
        let bytes = code.as_bytes();
        let mut calls = Vec::new();
        let mut search = 0;
        while let Some(found) = code[search..].find("lock") {
            let at = search + found;
            search = at + 4;
            if bytes
                .get(at + 4)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                continue;
            }
            let mut before = at;
            while before > 0 && bytes[before - 1].is_ascii_whitespace() {
                before -= 1;
            }
            if before >= 2 && &bytes[before - 2..before] == b"::" {
                // `Mutex::lock(&self.log_db)`: odbiorca to pierwszy argument.
                let Some(args) = code[at + 4..].trim_start().strip_prefix('(') else {
                    continue;
                };
                let mut depth = 0i32;
                let mut first = String::new();
                for c in args.chars() {
                    match c {
                        '(' | '[' | '{' => depth += 1,
                        ')' | ']' | '}' if depth == 0 => break,
                        ')' | ']' | '}' => depth -= 1,
                        ',' if depth == 0 => break,
                        _ => {}
                    }
                    first.push(c);
                }
                let receiver = first.trim();
                if receiver.is_empty() {
                    continue;
                }
                let last_segment: String = receiver
                    .chars()
                    .rev()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                calls.push((line_of(code, at), last_segment == "log_db"));
                continue;
            }
            if before == 0 || bytes[before - 1] != b'.' {
                continue;
            }
            let rest = code[at + 4..].trim_start();
            if !rest.starts_with('(') || !rest[1..].trim_start().starts_with(')') {
                continue;
            }
            let mut end = before - 1;
            while end > 0 && bytes[end - 1].is_ascii_whitespace() {
                end -= 1;
            }
            let mut start = end;
            while start > 0
                && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_')
            {
                start -= 1;
            }
            calls.push((line_of(code, at), &code[start..end] == "log_db"));
        }
        calls
    }

    /// Początek ścieżki: do dwóch segmentów `a::b` (bez `{`, typów generycznych itd.).
    fn leading_segments(path: &str) -> Vec<String> {
        let mut segments = Vec::new();
        let mut rest = path.trim_start();
        while segments.len() < 2 {
            let name: String = rest.chars().take_while(|c| is_ident_char(*c)).collect();
            if name.is_empty() {
                break;
            }
            rest = rest[name.len()..].trim_start();
            segments.push(name);
            match rest.strip_prefix("::") {
                Some(next) => rest = next.trim_start(),
                None => break,
            }
        }
        segments
    }

    /// Odwołania `crate::a::b` i `crate::{a::b, c}`: (linia, segmenty po `crate::`, najwyżej 2).
    pub fn crate_paths(code: &str) -> Vec<(usize, Vec<String>)> {
        let mut found = Vec::new();
        let mut search = 0;
        while let Some(pos) = code[search..].find("crate") {
            let at = search + pos;
            search = at + 5;
            let prev = code[..at].chars().next_back().unwrap_or(' ');
            if is_ident_char(prev) || prev == '$' || code[at + 5..].starts_with(is_ident_char) {
                continue;
            }
            let Some(rest) = code[at + 5..].trim_start().strip_prefix("::") else {
                continue;
            };
            let rest = rest.trim_start();
            let line = line_of(code, at);
            if let Some(group) = rest.strip_prefix('{') {
                let mut depth = 0i32;
                let mut item = String::new();
                for c in group.chars() {
                    match c {
                        '{' => {
                            depth += 1;
                            item.push(c);
                        }
                        '}' if depth == 0 => break,
                        '}' => {
                            depth -= 1;
                            item.push(c);
                        }
                        ',' if depth == 0 => {
                            let segments = leading_segments(&item);
                            if !segments.is_empty() {
                                found.push((line, segments));
                            }
                            item.clear();
                        }
                        _ => item.push(c),
                    }
                }
                let segments = leading_segments(&item);
                if !segments.is_empty() {
                    found.push((line, segments));
                }
            } else {
                let segments = leading_segments(rest);
                if !segments.is_empty() {
                    found.push((line, segments));
                }
            }
        }
        found
    }

    /// Słowa kluczowe, po których `::nazwa` jest ścieżką bezwzględną (`use ::rusqlite`).
    const PATH_KEYWORDS: &[&str] = &[
        "use", "return", "in", "mut", "dyn", "impl", "as", "for", "where", "let", "const",
        "static", "type", "pub", "if", "while", "match", "else", "move", "unsafe", "break",
    ];

    /// Czy `before` (tekst przed nazwą, bez końcowych spacji) kończy się słowem `word`.
    fn ends_with_word(before: &str, word: &str) -> bool {
        before.ends_with(word) && !before[..before.len() - word.len()].ends_with(is_ident_char)
    }

    /// `before` kończy się `::` poprzedzonym ścieżką (`x::name`, `<T>::name`) — wtedy `name`
    /// nie jest crate'em. `::name` na początku wyrażenia lub po słowie kluczowym — jest.
    fn is_relative_segment(before: &str) -> bool {
        let Some(head) = before.strip_suffix("::") else {
            return false;
        };
        let head = head.trim_end();
        match head.chars().next_back() {
            Some('>') => !head.ends_with("->") && !head.ends_with("=>"),
            Some(c) if is_ident_char(c) => !PATH_KEYWORDS.iter().any(|k| ends_with_word(head, k)),
            _ => false,
        }
    }

    /// Ścieżki zewnętrznych crate'ów zaczynające się od nazwy spełniającej `matches`
    /// (`name::…`, `::name::…`, `use name`, `use ::name`, `use {name, …}`, `use ::{name}`,
    /// `extern crate name`), z pominięciem `x::name`: (linia, nazwa). Audyt MED-05.
    pub fn external_paths(code: &str, matches: impl Fn(&str) -> bool) -> Vec<(usize, String)> {
        let bytes = code.as_bytes();
        let mut found = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &code[start..i];
                if !matches(word) {
                    continue;
                }
                let before = code[..start].trim_end();
                let after = code[i..].trim_start();
                let before_path = before.strip_suffix("::").map_or(before, str::trim_end);
                let in_use = ends_with_word(before_path, "use");
                let extern_crate = ends_with_word(before, "crate")
                    && ends_with_word(before[..before.len() - 5].trim_end(), "extern");
                if !is_relative_segment(before)
                    && (after.starts_with("::") || in_use || extern_crate)
                {
                    found.push((line_of(code, start), word.to_string()));
                }
            } else {
                i += 1;
            }
        }
        // `use {name, …};` i `use ::{name};` — korzenie grupy bez `::` po nazwie (te z `::`
        // znalazła już pętla wyżej).
        let mut search = 0;
        while let Some(pos) = code[search..].find("use") {
            let at = search + pos;
            search = at + 3;
            let prev = code[..at].chars().next_back().unwrap_or(' ');
            if is_ident_char(prev) || code[at + 3..].starts_with(is_ident_char) {
                continue;
            }
            let rest = code[at + 3..].trim_start();
            let rest = rest.strip_prefix("::").map_or(rest, str::trim_start);
            let Some(group) = rest.strip_prefix('{') else {
                continue;
            };
            let group_start = code.len() - group.len();
            let mut depth = 0i32;
            let mut item_start = Some(group_start);
            for (offset, c) in group.char_indices() {
                let at = group_start + offset;
                match c {
                    '{' => depth += 1,
                    '}' if depth == 0 => break,
                    '}' => depth -= 1,
                    ',' if depth == 0 => item_start = Some(at + 1),
                    _ => {}
                }
                if depth == 0
                    && let Some(item) = item_start
                    && !c.is_whitespace()
                    && c != ','
                {
                    item_start = None;
                    let name: String = code[item..]
                        .trim_start()
                        .chars()
                        .take_while(|c| is_ident_char(*c))
                        .collect();
                    let name_at = item + (code[item..].len() - code[item..].trim_start().len());
                    let tail = code[name_at + name.len()..].trim_start();
                    if !name.is_empty() && matches(&name) && !tail.starts_with("::") {
                        found.push((line_of(code, name_at), name));
                    }
                }
            }
        }
        found.sort();
        found
    }
}

// =============================================================================================
// Pliki produkcyjne
// =============================================================================================

/// Plik produkcyjny po usunięciu kodu testowego.
struct SourceFile {
    /// Ścieżka względna z `/`, np. `src/gui/app.rs`.
    path: String,
    code: String,
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Miejsca czytające ruch kółka myszy bezpośrednio z wejścia egui.
fn wheel_reads(path: &str, code: &str) -> Vec<String> {
    let (flat, lines) = squashed(code);
    [
        "smooth_scroll_delta",
        "raw_scroll_delta",
        "translation_delta(",
        "Event::MouseWheel",
    ]
    .iter()
    .flat_map(|pattern| {
        flat.match_indices(pattern)
            .map(|(i, _)| {
                // `lines` ma wpis na znak, a `i` to indeks bajtu.
                let line = lines.get(flat[..i].chars().count()).copied().unwrap_or(0);
                format!("{path}:{line} `{pattern}`")
            })
            .collect::<Vec<_>>()
    })
    .collect()
}

/// `10B.1d`: deltę kółka czyta tylko `src/gui/wheel.rs`. Kontrolka czytająca ją sama zostawia
/// przewijanie nadrzędnej `ScrollArea` i liczy krok w każdej klatce wygładzania.
#[test]
fn v150_mouse_wheel_is_read_in_one_module() {
    const OWNER: &str = "src/gui/wheel.rs";
    let sources = production_sources();
    let owner = sources
        .iter()
        .find(|f| f.path == OWNER)
        .expect("the wheel module is scanned");
    assert!(!wheel_reads(OWNER, &owner.code).is_empty());
    let violations: Vec<String> = sources
        .iter()
        .filter(|f| f.path != OWNER)
        .flat_map(|f| wheel_reads(&f.path, &f.code))
        .collect();
    assert!(violations.is_empty(), "{violations:#?}");

    // Detektor widzi także zapis rozbity na linie.
    let split = "let y = ui.input(|i| i\n    .smooth_scroll_delta\n    .y);";
    assert_eq!(wheel_reads("x.rs", split).len(), 1);
}

/// Pliki produkcyjne `src/**`: bez `*_tests.rs`, `tests.rs` i modułów zadeklarowanych jako
/// `#[cfg(test)]`; w każdym pliku usunięte elementy `#[cfg(test)]`.
fn production_sources() -> Vec<SourceFile> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rs_files(&root.join("src"), &mut files);
    files.sort();
    let mut parsed: Vec<(PathBuf, String)> = Vec::new();
    let mut test_only: Vec<PathBuf> = Vec::new();
    for file in &files {
        let src =
            std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let (code, removed) = scan::production_code(&src);
        test_only.extend(scan::test_module_files(file, &removed));
        parsed.push((file.clone(), code));
    }
    parsed
        .into_iter()
        .filter(|(file, _)| {
            let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !name.ends_with("_tests.rs")
                && name != "tests.rs"
                && !test_only.iter().any(|t| file == t || file.starts_with(t))
        })
        .map(|(file, code)| SourceFile {
            path: file
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"),
            code,
        })
        .collect()
}

/// Audyt HIGH-02: kod produkcyjny za polem/wariantem `#[cfg(test)]` jest skanowany. Stary
/// skaner ukrywał `impl EqslClient` (~209 linii, `src/cloud/eqsl.rs`) i `transport_for`
/// (`src/gui/online_sync_upload.rs`); po naprawie oba bloki są widoczne — bez nowych `.lock()`
/// ani naruszeń D-29 (limity 90 / 38 i 13 wyjątków bez zmian, pomiar 2026-12-07). Od
/// `v1.6.0` #4 zamiast `transport_for` sprawdzany jest wykonawca kolejki, bo wysyła za niego.
#[test]
fn v141_audit_production_code_after_test_fields_is_scanned() {
    let sources = production_sources();
    let code_of = |path: &str| {
        &sources
            .iter()
            .find(|f| f.path == path)
            .unwrap_or_else(|| panic!("{path} is a production source"))
            .code
    };
    let eqsl = code_of("src/cloud/eqsl.rs");
    assert!(
        eqsl.contains("impl EqslClient {"),
        "impl EqslClient is scanned"
    );
    assert!(
        eqsl.contains("pub fn new(username"),
        "EqslClient::new is scanned"
    );
    assert!(
        !eqsl.contains("endpoint: Option<String>"),
        "the test-only field is cut"
    );
    let upload = code_of("src/cloud/upload_worker.rs");
    assert!(upload.contains("pub struct UploadHub("));
    assert!(upload.contains("async fn serve(&self, target: UploadTarget)"));
    assert!(
        !upload.contains("eqsl: String"),
        "the test-only endpoint is cut"
    );
}

/// Ratchet: tyle samo albo mniej. Mniej wymaga obniżenia limitu (inaczej zapas pozwoliłby
/// po cichu wrócić do starego stanu).
fn ratchet(name: &str, sites: &[String], limit: usize) -> Result<(), String> {
    use std::cmp::Ordering;
    match sites.len().cmp(&limit) {
        Ordering::Equal => Ok(()),
        Ordering::Greater => Err(format!(
            "{name}: {} > {limit} (ratchet — the count may only fall). All sites:\n{}",
            sites.len(),
            sites.join("\n")
        )),
        Ordering::Less => Err(format!(
            "{name}: {} < {limit} — good, now lower the limit to {} in tests/architecture_guard.rs",
            sites.len(),
            sites.len()
        )),
    }
}

// =============================================================================================
// 1. Ratchet `.lock()` w GUI (§5.4, §8.1)
// =============================================================================================

/// Produkcyjne `.lock()` w `src/gui/**` (stan 2026-12-07, po bramce #6 `v1.4.1`; potwierdzone
/// po naprawie skanera w bramce #10b — UFCS `Mutex::lock(`, kod za polami `#[cfg(test)]`);
/// `v1.5.0` #2: 90 → 89 i 38 → 37 (eksport ADX dziennika przeniesiony do `LogDatabase`);
/// `v1.5.0` #5 (5B.2): 89 → 64 i 37 → 16 — widok, statystyki, eksporty i podpowiedzi czytają
/// przez pulę RO `DbHandle`, a mutacje widoku (usuwanie, cofnij/ponów, duplikaty) piszą przez
/// jedynego pisarza `DbHandle`;
/// `v1.5.0` #6 (6B.2, O13): 64 → 54 i 16 → 6 — okno dzienników, aktywny dziennik przy
/// starcie i `online_sync_upload` (plan, checkpointy, przerwane plany) przez `DbHandle`; widoki
/// dyplomów 6B.2 wracają do UI kanałem, bez muteksu. Zostają: zamiana pliku bazy w
/// `app_backup.rs` (5, z założenia) i ścieżka awaryjna `legacy` w `app_log.rs` (1);
/// `v1.5.0` #7 (7B.2, O12): 54 → 53 — eksport filtra zaawansowanego przez pulę RO `DbHandle`
/// w tle zamiast synchronicznego `db.lock()` w oknie filtra;
/// `v1.5.0` #10 (10B.1, O4): 53 → 52 i 6 → 5 — ścieżka awaryjna `SPLOG_LOG_VIEW=legacy`
/// (`legacy_journal_rows` w `app_log.rs`) usunięta po dwóch zielonych przebiegach nocnych
/// (`O13`). Zostaje wyłącznie zamiana pliku bazy w `app_backup.rs` (5, z założenia);
/// `v1.5.0` #10 (10B.1b, audyt B-03 / C-07): 52 → 44 — Online Sync (`online_sync_upload.rs`,
/// 6 × `db.lock()` na aliasie `SharedLog`), okno dzienników i kolejka QSL przez `DbHandle`
/// (`log_db.lock()` bez zmian: 5);
/// `v1.6.0` #1 (1C.1): 44 → 43 — odznaki spotów z migawki liczników dziennika zamiast blokady
/// silnika dyplomów w klatce;
/// `v1.6.0` #1 (1D): 43 → 41 — alert ATNO i znaki WSJT-X z tej samej migawki co odznaki spotów;
/// `v1.6.0` #2 (2A): 41 → 40 — jedna lista podpowiedzi stacji zamiast SCP i poprawek osobno;
/// `v1.6.0` #3 (3A): 40 → 39 — dane słoneczne przychodzą z zadania w tle kanałem;
/// `v1.6.0` #4 (4B): 39 → 29 — kolejka wysyłki jest w bazie, a okno czyta gotową migawkę.
const GUI_LOCK_LIMIT: usize = 29;
/// W tym `log_db.lock()` — nie może dojść żaden nowy (`DbHandle`).
const GUI_LOG_DB_LOCK_LIMIT: usize = 5;

fn gui_lock_sites(sources: &[SourceFile]) -> (Vec<String>, Vec<String>) {
    let mut all = Vec::new();
    let mut log_db = Vec::new();
    for file in sources.iter().filter(|f| f.path.starts_with("src/gui/")) {
        for (line, is_log_db) in scan::lock_calls(&file.code) {
            let site = format!("{}:{line}", file.path);
            if is_log_db {
                log_db.push(site.clone());
            }
            all.push(site);
        }
    }
    (all, log_db)
}

#[test]
fn v141_gui_lock_ratchet() {
    let sources = production_sources();
    let (all, log_db) = gui_lock_sites(&sources);
    let mut errors = Vec::new();
    if let Err(e) = ratchet("src/gui `.lock()`", &all, GUI_LOCK_LIMIT) {
        errors.push(e);
    }
    if let Err(e) = ratchet("src/gui `log_db.lock()`", &log_db, GUI_LOG_DB_LOCK_LIMIT) {
        errors.push(e);
    }
    assert!(errors.is_empty(), "{}", errors.join("\n\n"));
}

// =============================================================================================
// 1b. Połączenie piszące dziennika w GUI (`v1.5.0` #10, 10B.1b, audyt C-07)
// =============================================================================================

/// Jedyny plik GUI, który sięga po połączenie piszące dziennika (`services.log_db`): zamiana
/// pliku bazy (przywracanie kopii, D-10), kopie zapasowe ADIF przy zamknięciu.
const GUI_LOG_DB_OWNER: &str = "src/gui/app_backup.rs";
/// Okablowanie właściciela połączenia, nie jego użycie: typ pola usług (`state/services.rs`) i
/// parametr konstruktora aplikacji, którym połączenie przychodzi z `main.rs` (`app.rs`). Tylko
/// tutaj (poza [`GUI_LOG_DB_OWNER`]) wolno nazwać typ `Mutex<…LogDatabase>` albo
/// `legacy_writer`.
const GUI_LOG_DB_WIRING: &[&str] = &["src/gui/state/services.rs", "src/gui/app.rs"];

/// Naruszenia własności połączenia piszącego w produkcyjnym pliku `src/gui/**` (C-07): skaner
/// ratchetu `.lock()` widział tylko nazwę `log_db`, więc alias (`let db =
/// app.services.log_db.clone(); db.lock()`) i typ `SharedLog` omijały go. Poza
/// [`GUI_LOG_DB_OWNER`] zakazane są: `services.log_db`, `SharedLog`, `.lock()`/`.try_lock()`
/// na `db`/`log_db`/`db()`, a poza okablowaniem także `Mutex<…LogDatabase>` i `legacy_writer`.
fn gui_log_db_violations(path: &str, code: &str) -> Vec<String> {
    if path == GUI_LOG_DB_OWNER {
        return Vec::new();
    }
    let wiring = GUI_LOG_DB_WIRING.contains(&path);
    let (flat, lines) = squashed(code);
    let at = |i: usize| format!("{path}:{}", lines.get(i).copied().unwrap_or(0));
    let mut found = Vec::new();
    for (i, _) in flat.match_indices("services.log_db") {
        found.push(format!("{} `services.log_db`", at(i)));
    }
    for (i, _) in flat.match_indices("SharedLog") {
        let before = flat[..i].chars().last();
        let after = flat[i + "SharedLog".len()..].chars().next();
        if !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            found.push(format!("{} `SharedLog`", at(i)));
        }
    }
    for pattern in [".lock()", ".try_lock()"] {
        for (i, _) in flat.match_indices(pattern) {
            let receiver = &flat[..i];
            let ident_end = |name: &str| {
                receiver.ends_with(name)
                    && !receiver[..receiver.len() - name.len()]
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
            };
            if ident_end("db") || ident_end("log_db") || receiver.ends_with(".db()") {
                found.push(format!("{} database lock `{pattern}`", at(i)));
            }
        }
    }
    if !wiring {
        for (i, _) in flat.match_indices("Mutex<") {
            let inner = flat[i + 6..].split('>').next().unwrap_or("");
            if inner.ends_with("LogDatabase") {
                found.push(format!("{} `Mutex<LogDatabase>`", at(i)));
            }
        }
        for (i, _) in flat.match_indices("legacy_writer") {
            found.push(format!("{} `legacy_writer`", at(i)));
        }
    }
    found
}

#[test]
fn v150_gui_reaches_the_log_writer_only_in_app_backup() {
    let sources = production_sources();
    let gui: Vec<&SourceFile> = sources
        .iter()
        .filter(|f| f.path.starts_with("src/gui/"))
        .collect();
    assert!(
        gui.iter().any(|f| f.path == GUI_LOG_DB_OWNER),
        "the owner file must be scanned"
    );
    let violations: Vec<String> = gui
        .iter()
        .flat_map(|f| gui_log_db_violations(&f.path, &f.code))
        .collect();
    assert!(
        violations.is_empty(),
        "src/gui reaches the log writer outside {GUI_LOG_DB_OWNER} (use DbHandle):\n{}",
        violations.join("\n")
    );
}

#[test]
fn v150_gui_log_writer_guard_detects_aliases_and_ignores_comments_and_tests() {
    let src = "fn upload(app: &SpLogApp) {\n    let db = app.services.log_db.clone();\n    \
               let guard = db.lock().unwrap();\n    let shared: SharedLog = todo!();\n    \
               let m: Arc<Mutex<crate::core::database::LogDatabase>> = todo!();\n    \
               let w = app.services.db.legacy_writer();\n    let busy = db.try_lock();\n    \
               let ok = app.services.db.read_blocking(LogDatabase::count_all);\n    \
               let ok2 = self.awards_engine.lock();\n    let ok3 = SharedLogger::new();\n}\n\
               // app.services.log_db.lock() w komentarzu\n\
               fn s() { let t = \"services.log_db\"; }\n\
               #[cfg(test)]\nmod tests {\n    fn t() { app.services.log_db.lock(); }\n}\n";
    let (code, _) = scan::production_code(src);
    let found = gui_log_db_violations("src/gui/online_sync_upload.rs", &code);
    let expected = [
        "src/gui/online_sync_upload.rs:2 `services.log_db`",
        "src/gui/online_sync_upload.rs:3 database lock `.lock()`",
        "src/gui/online_sync_upload.rs:4 `SharedLog`",
        "src/gui/online_sync_upload.rs:5 `Mutex<LogDatabase>`",
        "src/gui/online_sync_upload.rs:6 `legacy_writer`",
        "src/gui/online_sync_upload.rs:7 database lock `.try_lock()`",
    ];
    for line in expected {
        assert!(
            found.iter().any(|v| v == line),
            "missing {line}: {found:#?}"
        );
    }
    assert_eq!(found.len(), expected.len(), "{found:#?}");
    // Okablowanie może nazwać typ i `legacy_writer`, ale nie użyć połączenia.
    let wiring = gui_log_db_violations("src/gui/state/services.rs", &code);
    assert_eq!(wiring.len(), 4, "{wiring:#?}");
    assert!(gui_log_db_violations(GUI_LOG_DB_OWNER, &code).is_empty());
}

// =============================================================================================
// 2. Granice modułów (D-29, §8.5)
// =============================================================================================

/// Odwołanie naruszające granicę: plik, linia, klucz (`crate::a::b` albo nazwa crate'u).
#[derive(Debug, Clone, PartialEq, Eq)]
struct BoundaryViolation {
    file: String,
    line: usize,
    key: String,
}

/// Naruszenia granic modułów w jednym pliku produkcyjnym.
fn boundary_violations(path: &str, code: &str) -> Vec<BoundaryViolation> {
    let area = path
        .strip_prefix("src/")
        .and_then(|p| p.split('/').next())
        .unwrap_or("");
    let area = area.strip_suffix(".rs").unwrap_or(area);
    let forbidden_crate_modules: &[&str] = match area {
        "core" => &["gui", "cat", "cloud", "sync"],
        "cat" | "sync" | "cluster" | "digital" | "cloud" | "api" | "plugins" => &["gui"],
        _ => &[],
    };
    let mut violations = Vec::new();
    for (line, segments) in scan::crate_paths(code) {
        if forbidden_crate_modules.contains(&segments[0].as_str()) {
            violations.push(BoundaryViolation {
                file: path.to_string(),
                line,
                key: format!("crate::{}", segments.join("::")),
            });
        }
    }
    let external: &dyn Fn(&str) -> bool = match area {
        "core" => &|w: &str| w == "eframe" || w.starts_with("egui"),
        "gui" => &|w: &str| w == "rusqlite",
        _ => &|_: &str| false,
    };
    for (line, name) in scan::external_paths(code, external) {
        violations.push(BoundaryViolation {
            file: path.to_string(),
            line,
            key: name,
        });
    }
    violations
}

/// Wyjątki od granic modułów. Lista jest pusta od `v1.5.0` #2 (2026-12-10): 13 wyjątków ze
/// stanu 2026-12-07 (3 z roadmapy v3 §8.5 `core → cat`, 7 `core → cloud`, 3 `gui → rusqlite`)
/// usunięto przeniesieniem typów i funkcji na właściwą stronę granicy. Każde nowe naruszenie
/// jest błędem; ponowne dodanie wyjątku wymaga decyzji OWNER.
const D29_EXCEPTIONS: &[(&str, &str)] = &[];

/// Porównanie naruszeń z listą wyjątków: nowe naruszenia (z liniami) i nieaktualne wyjątki.
fn compare_with_exceptions(
    violations: &[BoundaryViolation],
    exceptions: &[(&str, &str)],
) -> Result<(), String> {
    let allowed: BTreeSet<(&str, &str)> = exceptions.iter().copied().collect();
    let mut found: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for v in violations {
        found
            .entry((v.file.as_str(), v.key.as_str()))
            .or_default()
            .push(v.line);
    }
    let mut errors = Vec::new();
    for ((file, key), lines) in &found {
        if !allowed.contains(&(*file, *key)) {
            for line in lines {
                errors.push(format!("new boundary violation {file}:{line} -> {key}"));
            }
        }
    }
    for (file, key) in &allowed {
        if !found.contains_key(&(*file, *key)) {
            errors.push(format!(
                "exception ({file}, {key}) no longer occurs — remove it from D29_EXCEPTIONS"
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[test]
fn v141_module_boundaries_d29() {
    let sources = production_sources();
    let violations: Vec<BoundaryViolation> = sources
        .iter()
        .flat_map(|f| boundary_violations(&f.path, &f.code))
        .collect();
    if let Err(report) = compare_with_exceptions(&violations, D29_EXCEPTIONS) {
        panic!("D-29 module boundaries:\n{report}");
    }
    // Lista jest pusta od `v1.5.0` #2; nowy wyjątek wymaga decyzji OWNER.
    assert!(D29_EXCEPTIONS.is_empty());
}

// =============================================================================================
// 2b. `DbHandle` jest jedynym dostępem do bazy poza GUI (`v1.5.0` #3, kryterium roadmapy v3 §9)
// =============================================================================================

/// Obszary, w których baza jest dostępna wyłącznie przez `DbHandle`.
const DB_HANDLE_AREAS: &[&str] = &["src/api/", "src/sync/", "src/core/ingest/"];

/// Kod bez białych znaków z numerem linii każdego znaku (odporne na podział wywołań na linie
/// i na CRLF; komentarze i literały są już wymazane przez `scan::production_code`).
fn squashed(code: &str) -> (String, Vec<usize>) {
    let mut out = String::new();
    let mut lines = Vec::new();
    let mut line = 1;
    for c in code.chars() {
        if c == '\n' {
            line += 1;
        }
        if !c.is_whitespace() {
            out.push(c);
            lines.push(line);
        }
    }
    (out, lines)
}

/// Zawartość nawiasów zaczynających się tuż przed `open` (indeks `(`), bez zewnętrznych nawiasów.
fn balanced_after(text: &str, open: usize) -> &str {
    let mut depth = 0i32;
    for (i, c) in text[open..].char_indices() {
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return &text[open + 1..open + i];
                }
            }
            _ => {}
        }
    }
    &text[open + 1..]
}

/// Naruszenia własności bazy w pliku produkcyjnym obszaru `DB_HANDLE_AREAS`:
/// * `.lock()`/`.try_lock()` na `db`, `log_db` albo `db()`,
/// * typ `Mutex<…LogDatabase>`,
/// * `legacy_writer` (połączenie piszące GUI w modelu przejściowym O1),
/// * w `src/api/**` i `src/sync/**`: wywołania `read_blocking`/`write_blocking` (kod `async`
///   używa wyłącznie `read`/`write` z `.await`) oraz `spawn_blocking` wokół bazy,
/// * w `src/sync/**`: blokujący `import_batch` (zamiast `import_batch_async`).
fn db_handle_violations(path: &str, code: &str) -> Vec<String> {
    let (flat, lines) = squashed(code);
    let at = |i: usize| format!("{path}:{}", lines.get(i).copied().unwrap_or(0));
    let mut found = Vec::new();
    for pattern in [".lock()", ".try_lock()"] {
        for (i, _) in flat.match_indices(pattern) {
            let receiver = &flat[..i];
            let ident_end = |name: &str| {
                receiver.ends_with(name)
                    && !receiver[..receiver.len() - name.len()]
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
            };
            if ident_end("db") || ident_end("log_db") || receiver.ends_with(".db()") {
                found.push(format!("{} database lock `{pattern}`", at(i)));
            }
        }
    }
    for (i, _) in flat.match_indices("Mutex<") {
        let inner = flat[i + 6..].split('>').next().unwrap_or("");
        if inner.ends_with("LogDatabase") {
            found.push(format!("{} `Mutex<LogDatabase>`", at(i)));
        }
    }
    for (i, _) in flat.match_indices("legacy_writer") {
        found.push(format!("{} `legacy_writer` outside the GUI", at(i)));
    }
    let api_or_sync = path.starts_with("src/api/") || path.starts_with("src/sync/");
    if api_or_sync {
        for pattern in ["read_blocking(", "write_blocking("] {
            for (i, _) in flat.match_indices(pattern) {
                found.push(format!("{} blocking `{pattern}` in async code", at(i)));
            }
        }
        for (i, _) in flat.match_indices("spawn_blocking(") {
            let body = balanced_after(&flat, i + "spawn_blocking".len());
            if ["LogDatabase", ".db.", ".db)", "db.read", "db.write"]
                .iter()
                .any(|t| body.contains(t))
            {
                found.push(format!("{} `spawn_blocking` around the database", at(i)));
            }
        }
    }
    if path.starts_with("src/sync/") {
        for (i, _) in flat.match_indices(".import_batch(") {
            found.push(format!("{} blocking `import_batch` in sync", at(i)));
        }
    }
    found
}

#[test]
fn v150_db_handle_owns_the_log_outside_gui() {
    let sources = production_sources();
    let mut scanned = vec![0usize; DB_HANDLE_AREAS.len()];
    let mut violations = Vec::new();
    for file in &sources {
        let Some(area) = DB_HANDLE_AREAS
            .iter()
            .position(|prefix| file.path.starts_with(prefix))
        else {
            continue;
        };
        scanned[area] += 1;
        violations.extend(db_handle_violations(&file.path, &file.code));
    }
    assert!(
        scanned.iter().all(|n| *n > 0),
        "every area must be scanned: {DB_HANDLE_AREAS:?} -> {scanned:?}"
    );
    assert!(
        violations.is_empty(),
        "DbHandle must own the log in api/sync/ingest:\n{}",
        violations.join("\n")
    );
}

#[test]
fn v150_db_handle_guard_detects_violations_and_ignores_comments_and_tests() {
    let src = "fn a() {\r\n    let g = self.db\r\n        .lock()\r\n        .unwrap();\r\n    \
               let h = ingestor.db().try_lock();\r\n    let d: Arc<Mutex<crate::core::database::LogDatabase>>;\r\n    \
               let w = handle.legacy_writer();\r\n    db.read_blocking(|db| db.count_all());\r\n    \
               tokio::task::spawn_blocking(move || state.db.count());\r\n    \
               tokio::task::spawn_blocking(move || ingestor.ingest(q));\r\n    \
               store.import_batch(qsos, &options);\r\n    \
               let ok = state.awards.lock();\r\n    let ok2 = self.dbx.lock();\r\n}\r\n\
               // self.db.lock() w komentarzu\r\n\
               fn b() { let s = \"log_db.lock()\"; }\r\n\
               #[cfg(test)]\r\nmod tests {\r\n    fn t() { fixture.db.lock(); }\r\n}\r\n";
    let (code, _) = scan::production_code(src);
    let sync = db_handle_violations("src/sync/x.rs", &code);
    let expected = [
        "src/sync/x.rs:3 database lock `.lock()`",
        "src/sync/x.rs:5 database lock `.try_lock()`",
        "src/sync/x.rs:6 `Mutex<LogDatabase>`",
        "src/sync/x.rs:7 `legacy_writer` outside the GUI",
        "src/sync/x.rs:8 blocking `read_blocking(` in async code",
        "src/sync/x.rs:9 `spawn_blocking` around the database",
        "src/sync/x.rs:11 blocking `import_batch` in sync",
    ];
    for line in expected {
        assert!(sync.iter().any(|v| v == line), "missing {line}: {sync:#?}");
    }
    assert_eq!(sync.len(), expected.len(), "{sync:#?}");
    let ingest = db_handle_violations("src/core/ingest/x.rs", &code);
    assert_eq!(ingest.len(), 4, "ingest may block and import: {ingest:#?}");
}

// =============================================================================================
// 2b. Pełny dziennik w GUI (`v1.5.0` #5, O13)
// =============================================================================================

/// Wyjątki zakazu pełnego odczytu dziennika w `src/gui/**`: (plik, funkcja). Historia: `v1.5.0`
/// #5 (5B.2) — jeden wyjątek, adapter ścieżki awaryjnej `SPLOG_LOG_VIEW=legacy`
/// (`app_log.rs` `legacy_journal_rows`); `v1.5.0` #10 (10B.1, O4) — wyzerowane po dwóch
/// zielonych przebiegach nocnych (`O13`: `48815619832`, `49015453130`). Lista musi zostać pusta.
const FULL_LOG_EXCEPTIONS: &[(&str, &str)] = &[];

/// Wywołania pełnego odczytu dziennika do `Vec<QsoRecord>`.
const FULL_LOG_CALL: &str = "get_all_qsos_for_journal";

/// Koniec bloku zaczynającego się nawiasem `{` na pozycji `open` (pozycja `}`).
fn matching_brace(code: &str, open: usize) -> usize {
    let mut depth = 0i32;
    for (i, c) in code[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return open + i;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// Najbardziej wewnętrzna funkcja (`fn nazwa`), której ciało zawiera pozycję `at`.
fn enclosing_fn(code: &str, at: usize) -> Option<String> {
    let mut best = None;
    let mut from = 0;
    while let Some(rel) = code[from..at].find("fn ") {
        let pos = from + rel;
        from = pos + 3;
        if code[..pos]
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            continue;
        }
        let name: String = code[pos + 3..]
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let Some(open) = code[pos..].find('{').map(|rel| pos + rel) else {
            continue;
        };
        if name.is_empty() || open > at || code[pos..open].contains(';') {
            continue;
        }
        if at < matching_brace(code, open) {
            best = Some(name);
        }
    }
    best
}

/// Wywołania [`FULL_LOG_CALL`] (także `_with_extras`, rozbite na linie, z CRLF): `(plik, funkcja,
/// linia)`. Komentarze, literały i kod `#[cfg(test)]` wymazuje wcześniej `scan::production_code`.
fn full_log_reads(path: &str, code: &str) -> Vec<(String, String, usize)> {
    code.match_indices(FULL_LOG_CALL)
        .filter(|(i, _)| {
            !code[..*i]
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
        .map(|(i, _)| {
            let line = code[..i].matches('\n').count() + 1;
            let function = enclosing_fn(code, i).unwrap_or_else(|| "<module>".to_string());
            (path.to_string(), function, line)
        })
        .collect()
}

/// Porównanie z listą wyjątków: każde wywołanie poza wyjątkiem jest błędem, a każdy wyjątek
/// musi mieć dokładnie jedno wywołanie (wyjątek bez wywołania = do usunięcia z listy).
fn full_log_violations(
    found: &[(String, String, usize)],
    exceptions: &[(&str, &str)],
) -> Vec<String> {
    let mut errors = Vec::new();
    for (file, function, line) in found {
        if !exceptions
            .iter()
            .any(|(f, name)| f == file && name == function)
        {
            errors.push(format!(
                "{file}:{line} in `fn {function}` reads the whole journal (`{FULL_LOG_CALL}`)"
            ));
        }
    }
    for (file, name) in exceptions {
        let calls = found
            .iter()
            .filter(|(f, function, _)| f == file && function == name)
            .count();
        if calls != 1 {
            errors.push(format!(
                "exception {file} `fn {name}` must hold exactly one call, found {calls} \
                 (remove the exception when the legacy path is gone)"
            ));
        }
    }
    errors
}

#[test]
fn v150_gui_never_loads_the_whole_journal() {
    let sources = production_sources();
    let mut found = Vec::new();
    let mut scanned = 0usize;
    for file in sources.iter().filter(|f| f.path.starts_with("src/gui/")) {
        scanned += 1;
        found.extend(full_log_reads(&file.path, &file.code));
    }
    assert!(scanned > 50, "src/gui must be scanned ({scanned} files)");
    assert!(
        FULL_LOG_EXCEPTIONS.is_empty(),
        "v1.5.0 #10: no exception may read the whole journal in src/gui"
    );
    let errors = full_log_violations(&found, FULL_LOG_EXCEPTIONS);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// `v1.5.0` #6: ingest (zapis, edycja z REST API, import, przebudowa stanu pochodnego) nie
/// czyta całego dziennika do `Vec<QsoRecord>` — dyplomy zmienia `QsoDelta` przy `COMMIT`.
#[test]
fn v150_ingest_never_reads_the_whole_journal() {
    let sources = production_sources();
    let mut found = Vec::new();
    let mut scanned = 0usize;
    for file in sources
        .iter()
        .filter(|f| f.path.starts_with("src/core/ingest/"))
    {
        scanned += 1;
        found.extend(full_log_reads(&file.path, &file.code));
    }
    assert!(scanned > 0, "src/core/ingest must be scanned");
    let errors = full_log_violations(&found, &[]);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn v150_full_log_guard_detects_calls_and_ignores_comments_literals_and_tests() {
    let src = "pub(crate) fn legacy_journal_rows(&self) -> Vec<QsoRecord> {\r\n    \
               db.get_all_qsos_for_journal(&j)\r\n}\r\n\
               fn export(db: &LogDatabase) {\r\n    let rows = db\r\n        \
               .get_all_qsos_for_journal_with_extras(&j);\r\n    \
               let f = |x: fn(&str)| x;\r\n}\r\n\
               // db.get_all_qsos_for_journal(&j) w komentarzu\r\n\
               fn text() { let s = \"get_all_qsos_for_journal\"; }\r\n\
               fn other() { my_get_all_qsos_for_journal(); }\r\n\
               #[cfg(test)]\r\nmod tests {\r\n    fn t() { db.get_all_qsos_for_journal(&j); }\r\n}\r\n";
    let (code, _) = scan::production_code(src);
    let found = full_log_reads("src/gui/x.rs", &code);
    assert_eq!(
        found,
        [
            (
                "src/gui/x.rs".to_string(),
                "legacy_journal_rows".to_string(),
                2
            ),
            ("src/gui/x.rs".to_string(), "export".to_string(), 6),
        ]
    );
    let allowed = [("src/gui/x.rs", "legacy_journal_rows")];
    assert_eq!(
        full_log_violations(&found, &allowed),
        ["src/gui/x.rs:6 in `fn export` reads the whole journal (`get_all_qsos_for_journal`)"]
    );
    // Wyjątek bez wywołania (ścieżka awaryjna usunięta) też jest błędem.
    let stale = full_log_violations(&found[1..], &allowed);
    assert_eq!(stale.len(), 2, "{stale:#?}");
    assert!(stale[1].contains("must hold exactly one call, found 0"));
    // Bez wyjątków oba wywołania są naruszeniami.
    assert_eq!(full_log_violations(&found, &[]).len(), 2);
}

// =============================================================================================
// 3. „Bez nowego C” (D-35, §8.3)
// =============================================================================================

/// Drzewo zależności jednego celu.
#[derive(Debug, Default)]
struct DepTree {
    /// Pakiet → włączone feature'y.
    features: BTreeMap<String, BTreeSet<String>>,
    /// Krawędzie rodzic → dziecko (zależności normalne i budowania).
    edges: BTreeSet<(String, String)>,
}

impl DepTree {
    fn has(&self, name: &str) -> bool {
        self.features.contains_key(name)
    }

    fn dependents_of(&self, name: &str) -> BTreeSet<String> {
        self.edges
            .iter()
            .filter(|(_, child)| child == name)
            .map(|(parent, _)| parent.clone())
            .collect()
    }
}

/// Wynik `cargo tree --prefix depth --format "{p}|{f}"`.
fn parse_cargo_tree(text: &str) -> DepTree {
    let mut tree = DepTree::default();
    let mut stack: Vec<String> = Vec::new();
    for line in text.lines() {
        let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
        let Ok(depth) = digits.parse::<usize>() else {
            continue;
        };
        let rest = &line[digits.len()..];
        let (package, features) = rest.split_once('|').unwrap_or((rest, ""));
        let name = package.split_whitespace().next().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let features = features.trim_end().trim_end_matches("(*)").trim();
        let entry = tree.features.entry(name.clone()).or_default();
        entry.extend(
            features
                .split(',')
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_string),
        );
        stack.truncate(depth);
        if let Some(parent) = stack.last() {
            tree.edges.insert((parent.clone(), name.clone()));
        }
        stack.push(name);
    }
    tree
}

fn cargo() -> std::process::Command {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let mut command = std::process::Command::new(cargo);
    command.current_dir(env!("CARGO_MANIFEST_DIR"));
    command
}

fn cargo_tree(target: &str) -> DepTree {
    let output = cargo()
        .args([
            "tree",
            "--locked",
            "--offline",
            "-e",
            "normal,build",
            "--target",
            target,
            "--prefix",
            "depth",
            "--format",
            "{p}|{f}",
        ])
        .output()
        .expect("cargo tree");
    assert!(
        output.status.success(),
        "cargo tree --target {target} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_cargo_tree(&String::from_utf8_lossy(&output.stdout))
}

/// Pakiety z kluczem `links` w `Cargo.lock` (cargo metadata, offline).
fn cargo_links() -> BTreeSet<String> {
    let output = cargo()
        .args(["metadata", "--locked", "--offline", "--format-version", "1"])
        .output()
        .expect("cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter(|p| p["links"].is_string())
        .filter_map(|p| p["name"].as_str().map(str::to_string))
        .collect()
}

/// Narzędzia, które kompilują C/C++ albo asembler w `build.rs`.
const C_BUILD_TOOLS: &[&str] = &[
    "cc",
    "cmake",
    "bindgen",
    "cxx-build",
    "nasm-rs",
    "autotools",
];
/// Narzędzia wyszukujące biblioteki systemowe (bez kompilacji C).
const SYSTEM_LIBRARY_PROBES: &[&str] = &["pkg-config", "vcpkg", "system-deps"];
/// Nie mogą wrócić do aktywnego drzewa (§8.3).
const FORBIDDEN_CRATES: &[&str] = &[
    "ring",
    "quinn",
    "quinn-proto",
    "quinn-udp",
    "openssl",
    "openssl-sys",
    "bindgen",
    "cxx",
];
/// Jedyne crate'y kompilujące C z naszego drzewa (D-24 SQLite, D-25 AWS-LC).
const ALLOWED_C_CRATES: &[&str] = &["aws-lc-sys", "libsqlite3-sys"];

/// Oczekiwany (dokładny) stan drzewa jednego celu — zmiana tylko decyzją OWNER.
struct D35Expectation {
    target: &'static str,
    /// Narzędzie budowania C → crate'y, które go używają.
    c_tool_dependents: &'static [(&'static str, &'static [&'static str])],
    /// Sonda bibliotek systemowych → crate'y, które jej używają.
    probe_dependents: &'static [(&'static str, &'static [&'static str])],
    /// Wiązania (`*-sys`, `*-dl`) w drzewie.
    bindings: &'static [&'static str],
    /// Pakiety z kluczem `links` w drzewie.
    links: &'static [&'static str],
}

/// Stan zmierzony 2026-12-07 (`cargo tree --locked --offline -e normal,build`).
/// `wayland-backend` używa `cc` tylko z feature `log` (shim C) — strażnik pilnuje, że jest
/// wyłączony; `cmake` jest narzędziem `aws-lc-sys`.
const D35_EXPECTED: &[D35Expectation] = &[
    D35Expectation {
        target: "x86_64-unknown-linux-gnu",
        c_tool_dependents: &[
            (
                "cc",
                &["aws-lc-sys", "cmake", "libsqlite3-sys", "wayland-backend"],
            ),
            ("cmake", &["aws-lc-sys"]),
        ],
        probe_dependents: &[
            (
                "pkg-config",
                &["alsa-sys", "libsqlite3-sys", "wayland-sys", "x11-dl"],
            ),
            ("vcpkg", &["libsqlite3-sys"]),
        ],
        bindings: &[
            "alsa-sys",
            "aws-lc-sys",
            "libsqlite3-sys",
            "linux-raw-sys",
            "wayland-sys",
            "x11-dl",
            "xkbcommon-dl",
        ],
        links: &["alsa-sys", "aws-lc-rs", "aws-lc-sys", "libsqlite3-sys"],
    },
    D35Expectation {
        target: "x86_64-pc-windows-msvc",
        c_tool_dependents: &[
            ("cc", &["aws-lc-sys", "cmake", "libsqlite3-sys"]),
            ("cmake", &["aws-lc-sys"]),
        ],
        probe_dependents: &[
            ("pkg-config", &["libsqlite3-sys"]),
            ("vcpkg", &["libsqlite3-sys"]),
        ],
        bindings: &["aws-lc-sys", "libsqlite3-sys", "windows-sys"],
        links: &["aws-lc-rs", "aws-lc-sys", "libsqlite3-sys"],
    },
];

/// Sondy zależne od **hosta budowania** (#10f, Opcja A OWNER 2026-12-08). `build-dependencies`
/// są rozwiązywane dla hosta, nie dla `--target`: `aws-lc-sys 0.45.0` deklaruje
/// `[target."cfg(unix)".build-dependencies.pkg-config]` (autodetekcja systemowego AWS-LC
/// w `builder/system_detect.rs`), więc na hoście unix dołącza `pkg-config` dla **każdego**
/// celu, a na hoście Windows — nie. Sonda jest wyłączona w CI przez `AWS_LC_SYS_USE_SYSTEM=0`
/// (AWS-LC zawsze ze źródeł, D-25); zbiór pozostaje zamknięty — inne crate'y nie są
/// dopuszczane, a zniknięcie wpisu na hoście unix też jest naruszeniem.
const UNIX_HOST_PROBE_DEPENDENTS: &[(&str, &[&str])] = &[("pkg-config", &["aws-lc-sys"])];

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Naruszenia D-35 dla jednego celu; `unix_host` — czy drzewo policzono na hoście unix
/// ([`UNIX_HOST_PROBE_DEPENDENTS`]).
fn d35_violations(
    tree: &DepTree,
    links: &BTreeSet<String>,
    expect: &D35Expectation,
    unix_host: bool,
) -> Vec<String> {
    let target = expect.target;
    let mut errors = Vec::new();
    let mut compare = |what: &str, actual: BTreeSet<String>, expected: BTreeSet<String>| {
        if actual != expected {
            let added: Vec<_> = actual.difference(&expected).collect();
            let removed: Vec<_> = expected.difference(&actual).collect();
            errors.push(format!(
                "[{target}] {what}: new {added:?}, gone {removed:?} (update only by OWNER decision)"
            ));
        }
    };
    for tool in C_BUILD_TOOLS {
        let expected = expect
            .c_tool_dependents
            .iter()
            .find(|(t, _)| t == tool)
            .map_or_else(BTreeSet::new, |(_, deps)| set(deps));
        compare(
            &format!("crates building C with `{tool}`"),
            tree.dependents_of(tool),
            expected,
        );
    }
    for probe in SYSTEM_LIBRARY_PROBES {
        let mut expected = expect
            .probe_dependents
            .iter()
            .find(|(t, _)| t == probe)
            .map_or_else(BTreeSet::new, |(_, deps)| set(deps));
        if unix_host
            && let Some((_, host_deps)) =
                UNIX_HOST_PROBE_DEPENDENTS.iter().find(|(t, _)| t == probe)
        {
            expected.extend(set(host_deps));
        }
        compare(
            &format!("crates probing system libraries with `{probe}`"),
            tree.dependents_of(probe),
            expected,
        );
    }
    let bindings: BTreeSet<String> = tree
        .features
        .keys()
        .filter(|name| name.ends_with("-sys") || name.ends_with("-dl"))
        .cloned()
        .collect();
    compare(
        "system bindings (*-sys, *-dl)",
        bindings,
        set(expect.bindings),
    );
    let in_tree_links: BTreeSet<String> = links.iter().filter(|n| tree.has(n)).cloned().collect();
    compare("crates with `links`", in_tree_links, set(expect.links));

    for forbidden in FORBIDDEN_CRATES {
        if tree.has(forbidden) {
            errors.push(format!(
                "[{target}] forbidden crate `{forbidden}` is in the tree"
            ));
        }
    }
    // Kompilacja C: wyłącznie D-24/D-25 (narzędzia i shim `wayland-backend` osobno).
    let compiling: BTreeSet<String> = C_BUILD_TOOLS
        .iter()
        .flat_map(|tool| tree.dependents_of(tool))
        .filter(|name| !C_BUILD_TOOLS.contains(&name.as_str()) && name != "wayland-backend")
        .collect();
    if compiling != set(ALLOWED_C_CRATES) {
        errors.push(format!(
            "[{target}] crates compiling C: {compiling:?}, allowed only {ALLOWED_C_CRATES:?}"
        ));
    }
    if tree
        .features
        .get("wayland-backend")
        .is_some_and(|f| f.contains("log"))
    {
        errors.push(format!(
            "[{target}] wayland-backend feature `log` compiles a C shim"
        ));
    }
    if tree
        .features
        .get("wayland-sys")
        .is_some_and(|f| !f.contains("dlopen"))
    {
        errors.push(format!(
            "[{target}] wayland-sys must load libwayland with `dlopen`"
        ));
    }
    if !tree
        .features
        .get("libsqlite3-sys")
        .is_some_and(|f| f.contains("bundled"))
    {
        errors.push(format!(
            "[{target}] libsqlite3-sys must use the `bundled` SQLite (AGENTS.md §7)"
        ));
    }
    errors
}

#[test]
fn v141_no_new_c_dependencies_d35() {
    let links = cargo_links();
    let mut errors = Vec::new();
    for expect in D35_EXPECTED {
        let tree = cargo_tree(expect.target);
        assert!(
            tree.has("splogbook") && tree.features.len() > 100,
            "[{}] cargo tree returned an unexpectedly small tree",
            expect.target
        );
        errors.extend(d35_violations(&tree, &links, expect, cfg!(unix)));
    }
    assert!(errors.is_empty(), "D-35:\n{}", errors.join("\n"));
}

/// #10f (Opcja A OWNER): AWS-LC zawsze ze źródeł — `AWS_LC_SYS_USE_SYSTEM=0` na poziomie obu
/// workflowów (każdy job, także Windows) i w `build-options` manifestu Flatpak; nigdzie
/// `AWS_LC_SYS_SYSTEM_DIR` (sprzeczne z `=0`, wymusza bibliotekę systemową).
///
/// #10g: teksty są normalizowane (`\r\n` → `\n`) przed przeszukaniem — runner Windows
/// (`core.autocrlf=true`) pobiera `.github/workflows/*.yml` z CRLF; test sprawdza też kopie CRLF.
#[test]
fn d35_aws_lc_is_always_built_from_source_in_ci() {
    let workflows = [
        ".github/workflows/ci.yml",
        ".github/workflows/build-and-release.yml",
    ];
    let manifest_path = "installer/linux/flatpak/io.github.sp6ina.SPLogbook.yml";
    for crlf in [false, true] {
        let checkout = |path: &str| {
            let text = read(path);
            if crlf {
                text.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                text
            }
        };
        for workflow in workflows {
            if let Err(error) = workflow_builds_aws_lc_from_source(&checkout(workflow)) {
                panic!("{workflow} (CRLF checkout: {crlf}): {error}");
            }
        }
        if let Err(error) = manifest_builds_aws_lc_from_source(&checkout(manifest_path)) {
            panic!("{manifest_path} (CRLF checkout: {crlf}): {error}");
        }
    }
    // Strażnik nie przepuszcza workflowu bez zmiennej ani z biblioteką systemową — także gdy
    // fikstura powstaje z checkoutu CRLF (#10h: fikstury budowane na tekście znormalizowanym).
    for crlf in [false, true] {
        let mut ci = read(workflows[0]).replace("\r\n", "\n");
        let without = ci.replace("  AWS_LC_SYS_USE_SYSTEM: \"0\"\n", "");
        assert_ne!(without, ci, "the fixture really removes the variable");
        let mut system = format!("{ci}\n# AWS_LC_SYS_SYSTEM_DIR: /usr\n");
        let mut without = without;
        if crlf {
            ci = ci.replace('\n', "\r\n");
            without = without.replace('\n', "\r\n");
            system = system.replace('\n', "\r\n");
        }
        assert!(
            workflow_builds_aws_lc_from_source(&ci).is_ok(),
            "crlf={crlf}"
        );
        assert!(
            workflow_builds_aws_lc_from_source(&without).is_err(),
            "crlf={crlf}"
        );
        assert!(
            workflow_builds_aws_lc_from_source(&system).is_err(),
            "crlf={crlf}"
        );
    }
}

/// `AWS_LC_SYS_USE_SYSTEM: "0"` w sekcji `env:` przed `jobs:` workflowu i brak biblioteki
/// systemowej; zakończenia linii bez znaczenia.
fn workflow_builds_aws_lc_from_source(text: &str) -> Result<(), String> {
    let text = text.replace("\r\n", "\n");
    let jobs = text.find("\njobs:\n").ok_or("no `jobs:` section")?;
    if !text[..jobs].contains("\nenv:\n  AWS_LC_SYS_USE_SYSTEM: \"0\"\n") {
        return Err("workflow-level AWS_LC_SYS_USE_SYSTEM=0 is missing (D-25/D-35)".into());
    }
    if text.contains("AWS_LC_SYS_SYSTEM_DIR") || text.contains("AWS_LC_SYS_USE_SYSTEM: \"1\"") {
        return Err("a system AWS-LC is requested".into());
    }
    Ok(())
}

/// To samo dla `build-options.env` manifestu Flatpak.
fn manifest_builds_aws_lc_from_source(text: &str) -> Result<(), String> {
    let text = text.replace("\r\n", "\n");
    if !text.contains("\n        AWS_LC_SYS_USE_SYSTEM: \"0\"\n") {
        return Err("Flatpak build-options: AWS_LC_SYS_USE_SYSTEM=0 is missing".into());
    }
    if text.contains("AWS_LC_SYS_SYSTEM_DIR") {
        return Err("a system AWS-LC is requested".into());
    }
    Ok(())
}

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Paczki: Linux i instalatory Windows bez żadnej biblioteki; Windows Portable ZIP wyłącznie
/// z zamkniętym zestawem Hamlib w `hamlib/bin/` (decyzja OWNER 2026-12-07).
#[test]
fn v141_packages_bundle_no_c_libraries_d35() {
    for (script, needle) in [
        (
            "scripts/build_linux_portable_tar_gz.sh",
            "Wykryto bundlowaną bibliotekę (D-35)",
        ),
        (
            "scripts/verify_linux_deb.sh",
            "no shared library may be bundled (D-35)",
        ),
        (
            "scripts/verify_linux_rpm.sh",
            "no shared library may be bundled (D-35)",
        ),
        (
            "scripts/verify_appimage.sh",
            "no shared library may be bundled (D-35)",
        ),
        (
            "scripts/verify_linux_flatpak.sh",
            "no shared library may be bundled (D-35)",
        ),
        (
            "scripts/build_windows_user_setup.ps1",
            "BLOKER: D-35 - instalator nie moze zawierac bibliotek ani obcych programow",
        ),
        (
            "scripts/build_windows_msi.ps1",
            "BLOKER: D-35 - instalator nie moze zawierac bibliotek ani obcych programow",
        ),
    ] {
        assert!(
            read(script).contains(needle),
            "{script} must reject bundled libraries (D-35)"
        );
    }

    let workflow = read(".github/workflows/build-and-release.yml");
    assert!(workflow.contains("No shared library may be bundled in the Linux archive (D-35)"));
    assert!(workflow.contains("Unexpected library in the portable ZIP (D-35)"));
    assert!(
        workflow.contains(r"$name -notmatch '^hamlib/bin/[^/]+\.dll$'"),
        "the ZIP allows DLLs only in the closed hamlib/bin set"
    );
    assert!(
        workflow.contains(
            "$hamlibSha256 = \"8553BC6C5C6032E8DEBF99C017E98F58FED7E07E7C25D04815DC3E8BBE3304C7\""
        ),
        "the Hamlib set in the ZIP is closed by the pinned archive checksum"
    );
    // Audyt MED-04: czysty katalog paczki i zamknięta lista plików ZIP (bez otwartego
    // wildcarda dla obcych `.dll`/`.exe`).
    for required in [
        r#"foreach ($stale in @($pkgDir, "SPLogbook-Windows-x64.zip", "hamlib-tmp")) {"#,
        r#"Get-ChildItem -Path "$hamlibRoot\bin" -File | ForEach-Object { "hamlib/bin/$($_.Name)" }"#,
        r#"$zipAllowed = @("SPLogbook.exe", "splogbook-updater.exe", "icon.ico", "README.md", "LICENSE", ".splogbook-portable") + $hamlibAllowed"#,
        r#"if ($zipAllowed -cnotcontains $name) {"#,
        "Unexpected file in the portable ZIP (closed list, D-35)",
    ] {
        assert!(
            workflow.contains(required),
            "workflow must contain `{required}`"
        );
    }

    // Instalatory Windows: lista plików bez bibliotek i bez Hamliba.
    let inno = read("installer/windows/inno/SPLogbook.iss");
    let mut msi = String::new();
    for wxs in [
        "installer/windows/msi/Components.wxs",
        "installer/windows/msi/Directories.wxs",
        "installer/windows/msi/Package.wxs",
    ] {
        msi.push_str(&read(wxs));
    }
    for (name, text) in [("Inno", &inno), ("MSI", &msi)] {
        let lower = text.to_lowercase();
        for forbidden in [".dll", ".so", "hamlib", "rigctld", "rotctld"] {
            assert!(
                !lower.contains(forbidden),
                "{name} installer must not list `{forbidden}` (D-35)"
            );
        }
    }
}

// =============================================================================================
// Testy samych strażników (pozytywne i negatywne)
// =============================================================================================

#[test]
fn scanner_ignores_comments_literals_and_test_code() {
    let src = r##"
// x.lock() w komentarzu
/* blok /* zagnieżdżony */ y.lock() */
fn real() {
    let a = ".lock() w tekście";
    let b = r#"crate::gui::X i z.lock()"#;
    let c = '"';
    let d: &'static str = "use crate::gui;";
    state.lock().unwrap();
}
#[cfg(test)]
mod tests {
    fn t() { other.lock(); use crate::gui::SpLogApp; }
}
#[cfg(all(test, windows))]
fn windows_test() { q.lock(); }
#[cfg(any(windows, test))]
fn shared() { kept.lock(); }
"##;
    let (code, removed) = scan::production_code(src);
    let calls = scan::lock_calls(&code);
    assert_eq!(calls.len(), 2, "{calls:?}\n{code}");
    assert_eq!(calls[0].0, 9, "line numbers are preserved");
    assert_eq!(calls[1].0, 18);
    assert_eq!(removed.len(), 2);
    assert!(scan::crate_paths(&code).is_empty(), "{code}");
}

#[test]
fn scanner_finds_multi_line_log_db_locks() {
    let code = "fn f() {\n    let db = self\n        .services\n        .log_db\n        .lock ( );\n    x.try_lock();\n    y.lock_api();\n    z.lock()\n}\n";
    let calls = scan::lock_calls(code);
    assert_eq!(calls, vec![(5, true), (8, false)]);
}

#[test]
fn lock_ratchet_fails_on_growth_and_asks_to_lower_the_limit() {
    let sites = vec!["src/gui/a.rs:1".to_string(), "src/gui/b.rs:7".to_string()];
    assert!(ratchet("x", &sites, 2).is_ok());
    let grown = ratchet("x", &sites, 1).unwrap_err();
    assert!(
        grown.contains("src/gui/a.rs:1") && grown.contains("src/gui/b.rs:7"),
        "{grown}"
    );
    let shrunk = ratchet("x", &sites, 3).unwrap_err();
    assert!(shrunk.contains("lower the limit to 2"), "{shrunk}");
}

#[test]
fn boundary_scanner_catches_forbidden_imports_and_respects_areas() {
    let core = "use crate::gui::SpLogApp;\nuse crate::{core::qso, cat::config::CatStationConfig};\nfn f() -> egui::Ui { todo!() }\nuse eframe;\nfn g() { my::egui::x(); $crate::gui::y(); }\n";
    let found: Vec<(usize, String)> = boundary_violations("src/core/x.rs", core)
        .into_iter()
        .map(|v| (v.line, v.key))
        .collect();
    assert_eq!(
        found,
        vec![
            (1, "crate::gui::SpLogApp".to_string()),
            (2, "crate::cat::config".to_string()),
            (3, "egui".to_string()),
            (4, "eframe".to_string()),
        ]
    );
    assert_eq!(
        boundary_violations(
            "src/cloud/x.rs",
            "use crate::gui::state;\nuse crate::core::qso;\n"
        )
        .len(),
        1
    );
    assert!(boundary_violations("src/gui/x.rs", "use crate::cat::rig;\n").is_empty());
    assert_eq!(
        boundary_violations(
            "src/gui/x.rs",
            "fn f() -> rusqlite::Result<()> { todo!() }\n"
        )[0]
        .key,
        "rusqlite"
    );
    // Komentarz i kod testowy nie są naruszeniem.
    let (code, _) =
        scan::production_code("// use crate::gui;\n#[cfg(test)]\nmod t { use crate::gui; }\n");
    assert!(boundary_violations("src/core/x.rs", &code).is_empty());
}

#[test]
fn boundary_exceptions_must_match_exactly() {
    let violation = |file: &str, line, key: &str| BoundaryViolation {
        file: file.to_string(),
        line,
        key: key.to_string(),
    };
    let exceptions = [("src/core/a.rs", "crate::cat::config")];
    assert!(
        compare_with_exceptions(
            &[violation("src/core/a.rs", 3, "crate::cat::config")],
            &exceptions
        )
        .is_ok()
    );
    let new = compare_with_exceptions(
        &[
            violation("src/core/a.rs", 3, "crate::cat::config"),
            violation("src/core/b.rs", 9, "crate::gui::x"),
        ],
        &exceptions,
    )
    .unwrap_err();
    assert!(new.contains("src/core/b.rs:9 -> crate::gui::x"), "{new}");
    let stale = compare_with_exceptions(&[], &exceptions).unwrap_err();
    assert!(stale.contains("no longer occurs"), "{stale}");
}

/// Audyt HIGH-02: `#[cfg(test)]` nad polem struktury, wariantem enuma, ramieniem `match`
/// i ostatnim elementem bloku wycina tylko ten element — kod produkcyjny za nim zostaje.
#[test]
fn scanner_cuts_only_the_test_field_variant_or_arm() {
    let src = r"
struct Client {
    #[cfg(test)]
    endpoint: Option<Vec<(String, u16)>>,
    kept: u8,
}
enum Transport {
    Real,
    #[cfg(test)]
    Recording(Arc<Mutex<Vec<usize>>>),
}
impl Client {
    fn real(&self) { self.services.log_db.lock(); }
}
fn route(t: Transport) {
    match t {
        Transport::Real => a.lock(),
        #[cfg(test)]
        Transport::Recording(sent) => { sent.lock(); }
    }
    #[cfg(test)]
    let cap: [u8; 2] = [1, 2];
    b.lock();
}
fn last() {
    {
        #[cfg(test)]
        hidden.lock()
    }
    c.lock();
}
";
    let (code, removed) = scan::production_code(src);
    assert!(code.contains("kept: u8,"), "{code}");
    assert!(code.contains("fn real("), "{code}");
    assert!(!code.contains("endpoint") && !code.contains("Recording") && !code.contains("cap"));
    let calls = scan::lock_calls(&code);
    let lines: Vec<usize> = calls.iter().map(|c| c.0).collect();
    assert_eq!(lines, vec![13, 17, 23, 30], "{calls:?}\n{code}");
    assert_eq!(calls[0], (13, true), "log_db");
    assert_eq!(removed.len(), 5, "{removed:#?}");

    let item = |text: &str| {
        let chars: Vec<char> = text.chars().collect();
        chars[..scan::item_end(&chars, 0)]
            .iter()
            .collect::<String>()
    };
    assert_eq!(item("x: HashMap<K, V>, y: u8"), "x: HashMap<K, V>,");
    assert_eq!(
        item("fn f() -> Result<(), E> { if a => b {} } fn g() {}"),
        "fn f() -> Result<(), E> { if a => b {} }"
    );
    assert_eq!(item("A(u8) }"), "A(u8) ");
    assert_eq!(item("mod tests;"), "mod tests;");
}

/// Re-audyt LOW-R2-01: przesunięcie `1<<4` i porównanie `a<=b` w elemencie `#[cfg(test)]`
/// nie otwierają licznika `<`, więc element kończy się na swoim `;`, a kod produkcyjny za nim
/// zostaje w skanie.
#[test]
fn scanner_angle_counter_ignores_shifts_and_comparisons() {
    let src = r"
#[cfg(test)]
const MASK: u32 = 1<<4;
fn kept_after_shift() { a.lock(); }
#[cfg(test)]
const LE: bool = A<=B;
fn kept_after_le() { b.lock(); }
#[cfg(test)]
static MAP: HashMap<(u8, Option<u8>), u8> = x;
fn kept_after_nested_generics() { c.lock(); }
";
    let (code, removed) = scan::production_code(src);
    for kept in [
        "fn kept_after_shift",
        "fn kept_after_le",
        "fn kept_after_nested_generics",
    ] {
        assert!(code.contains(kept), "`{kept}` was cut:\n{code}");
    }
    assert!(!code.contains("MASK") && !code.contains("LE:") && !code.contains("MAP"));
    assert_eq!(removed.len(), 3, "{removed:#?}");
    let lines: Vec<usize> = scan::lock_calls(&code).iter().map(|c| c.0).collect();
    assert_eq!(lines, vec![4, 7, 10], "{code}");

    let item = |text: &str| {
        let chars: Vec<char> = text.chars().collect();
        chars[..scan::item_end(&chars, 0)]
            .iter()
            .collect::<String>()
    };
    assert_eq!(
        item("const M: u32 = 1<<4; fn g() {}"),
        "const M: u32 = 1<<4;"
    );
    assert_eq!(item("const L: bool = A<=B; x"), "const L: bool = A<=B;");
    assert_eq!(item("x: Vec<u8>, y: u8"), "x: Vec<u8>,");
}

/// Audyt MED-05: bezwzględne `::rusqlite`, `extern crate`, `use {…}` i `use ::{…}` są
/// wykrywane; `ident::egui` (ścieżka względna) nie.
#[test]
fn boundary_scanner_catches_absolute_paths_extern_crate_and_use_groups() {
    let gui = "use ::rusqlite::Connection;
extern crate rusqlite;
use {rusqlite, std::fmt};
use ::{rusqlite as db};
fn f() { let c = ::rusqlite::Connection::open_in_memory(); }
fn g() { my::rusqlite::x(); <T>::rusqlite(); }
";
    let found: Vec<(usize, String)> = boundary_violations("src/gui/x.rs", gui)
        .into_iter()
        .map(|v| (v.line, v.key))
        .collect();
    assert_eq!(
        found,
        vec![
            (1, "rusqlite".to_string()),
            (2, "rusqlite".to_string()),
            (3, "rusqlite".to_string()),
            (4, "rusqlite".to_string()),
            (5, "rusqlite".to_string()),
        ],
        "{found:?}"
    );
    let core = "use { egui::Ui, eframe };
fn f() -> ::egui::Ui { x::egui::y() }
";
    let found: Vec<(usize, String)> = boundary_violations("src/core/x.rs", core)
        .into_iter()
        .map(|v| (v.line, v.key))
        .collect();
    assert_eq!(
        found,
        vec![
            (1, "eframe".to_string()),
            (1, "egui".to_string()),
            (2, "egui".to_string()),
        ]
    );
}

/// Audyt MED-05: `Mutex::lock(&x)` (UFCS) liczy się do ratchetu, `fn lock(` i `try_lock` nie.
#[test]
fn scanner_counts_ufcs_lock_calls() {
    let code = "fn f() {
    let a = std::sync::Mutex::lock(&self.services.log_db);
    let b = Mutex::lock( &state.x ).unwrap();
    let c = Mutex::try_lock(&y);
}
fn lock(&self) {}
fn g() { Self::lock(); }
";
    assert_eq!(scan::lock_calls(code), vec![(2, true), (3, false)]);
}

#[test]
fn test_modules_are_found_from_their_declarations() {
    let file = Path::new("src/core/reference/cty.rs");
    let files = scan::test_module_files(
        file,
        &[
            "#[cfg(test)]\nmod tests;".to_string(),
            "#[cfg(test)]\n#[path = \"app_tests.rs\"]\nmod tests;".to_string(),
            "#[cfg(test)]\nmod inline { fn x() {} }".to_string(),
        ],
    );
    assert!(files.contains(&PathBuf::from("src/core/reference/cty/tests.rs")));
    assert!(files.contains(&PathBuf::from("src/core/reference/app_tests.rs")));
    assert_eq!(files.len(), 3, "{files:?}");
}

/// Syntetyczne drzewo zgodne z oczekiwaniem dla Windows.
const CLEAN_WINDOWS_TREE: &str = "0splogbook v1.4.0 (C:\\x)|\n1rusqlite v0.37.0|bundled\n2libsqlite3-sys v0.39.1|bundled,cc,pkg-config,vcpkg\n3cc v1.5.1|\n3pkg-config v0.3.34|\n3vcpkg v0.2.15|\n1reqwest v0.13.0|rustls\n2aws-lc-rs v1.18.1|aws-lc-sys\n3aws-lc-sys v0.45.0|prebuilt-nasm\n4cc v1.5.1| (*)\n4cmake v0.1.58|\n5cc v1.5.1| (*)\n1windows-sys v0.61.2|\n";

#[test]
fn cargo_tree_parser_builds_edges_and_features() {
    let tree = parse_cargo_tree(CLEAN_WINDOWS_TREE);
    assert!(tree.has("splogbook"));
    assert_eq!(
        tree.dependents_of("cc"),
        set(&["aws-lc-sys", "cmake", "libsqlite3-sys"])
    );
    assert!(tree.features["libsqlite3-sys"].contains("bundled"));
    assert!(tree.features["aws-lc-sys"].contains("prebuilt-nasm"));
    let links = set(&["aws-lc-rs", "aws-lc-sys", "libsqlite3-sys", "ring"]);
    let windows = &D35_EXPECTED[1];
    assert!(
        d35_violations(&tree, &links, windows, false).is_empty(),
        "{:?}",
        d35_violations(&tree, &links, windows, false)
    );
}

/// #10f: `pkg-config` jako zależność build `aws-lc-sys` jest oczekiwany wyłącznie na hoście
/// unix (`cfg(unix)` build-dependency). Zbiór zostaje zamknięty w obu kierunkach: na hoście
/// Windows ten wpis jest naruszeniem, na hoście unix jego brak też, a żaden inny crate nie
/// zyskuje zwolnienia.
#[test]
fn d35_pkg_config_under_aws_lc_sys_is_expected_only_on_a_unix_host() {
    let windows = &D35_EXPECTED[1];
    let links = set(&["aws-lc-rs", "aws-lc-sys", "libsqlite3-sys"]);
    let unix_built = CLEAN_WINDOWS_TREE.replace(
        "4cmake v0.1.58|\n5cc v1.5.1| (*)\n",
        "4cmake v0.1.58|\n5cc v1.5.1| (*)\n4pkg-config v0.3.34| (*)\n",
    );
    assert_ne!(
        unix_built, CLEAN_WINDOWS_TREE,
        "the fixture gained the build-dependency"
    );
    let probe_error = |errors: &[String]| {
        errors.iter().any(|e| {
            e.contains("probing system libraries with `pkg-config`") && e.contains("aws-lc-sys")
        })
    };

    // Host unix: drzewo z sondą `aws-lc-sys` jest czyste; bez niej — naruszenie („gone”).
    let tree = parse_cargo_tree(&unix_built);
    assert!(d35_violations(&tree, &links, windows, true).is_empty());
    let errors = d35_violations(&parse_cargo_tree(CLEAN_WINDOWS_TREE), &links, windows, true);
    assert!(probe_error(&errors), "{errors:?}");

    // Host Windows: ta sama sonda jest nowym naruszeniem.
    let errors = d35_violations(&tree, &links, windows, false);
    assert!(probe_error(&errors), "{errors:?}");

    // Zwolnienie dotyczy tylko `aws-lc-sys`: inny crate z `pkg-config` na hoście unix pada.
    let other = format!("{unix_built}1zstd-sys v2.0.0|\n2pkg-config v0.3.34| (*)\n");
    let errors = d35_violations(&parse_cargo_tree(&other), &links, windows, true);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("probing system libraries with `pkg-config`")
                && e.contains("zstd-sys")),
        "{errors:?}"
    );
    // Linux: ten sam wpis host-zależny, reszta oczekiwań celu bez zmian.
    let linux = &D35_EXPECTED[0];
    let linux_probe = linux
        .probe_dependents
        .iter()
        .find(|(t, _)| *t == "pkg-config")
        .map(|(_, deps)| set(deps))
        .unwrap();
    assert!(
        !linux_probe.contains("aws-lc-sys"),
        "the per-target list stays host-neutral"
    );
}

#[test]
fn d35_catches_ring_new_c_crates_and_c_shims() {
    let windows = &D35_EXPECTED[1];
    let links = set(&["aws-lc-rs", "aws-lc-sys", "libsqlite3-sys", "ring"]);

    // `ring` wraca do drzewa (np. przez rustls-webpki).
    let with_ring =
        format!("{CLEAN_WINDOWS_TREE}1rustls-webpki v0.103.0|\n2ring v0.17.14|\n3cc v1.5.1| (*)\n");
    let errors = d35_violations(&parse_cargo_tree(&with_ring), &links, windows, false);
    assert!(
        errors.iter().any(|e| e.contains("forbidden crate `ring`")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("crates with `links`")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("crates compiling C")),
        "{errors:?}"
    );

    // Nowy crate kompilujący C (`build.rs` z `cc`).
    let new_c = format!("{CLEAN_WINDOWS_TREE}1zstd-sys v2.0.0|\n2cc v1.5.1| (*)\n");
    let errors = d35_violations(&parse_cargo_tree(&new_c), &links, windows, false);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("crates building C with `cc`") && e.contains("zstd-sys")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("system bindings")),
        "{errors:?}"
    );

    // SQLite bez `bundled` (systemowa biblioteka — zakaz AGENTS.md §7).
    let system_sqlite = CLEAN_WINDOWS_TREE.replace("bundled,cc,", "cc,");
    let errors = d35_violations(&parse_cargo_tree(&system_sqlite), &links, windows, false);
    assert!(errors.iter().any(|e| e.contains("bundled")), "{errors:?}");

    // Linux: shim C `wayland-backend` z feature `log`.
    let linux = &D35_EXPECTED[0];
    let linux_tree = "0splogbook v1.4.0 (/x)|\n1wayland-backend v0.3.17|client_system,dlopen,log\n2cc v1.5.1|\n2wayland-sys v0.31.11|dlopen\n";
    let errors = d35_violations(&parse_cargo_tree(linux_tree), &links, linux, false);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("feature `log` compiles a C shim")),
        "{errors:?}"
    );
}

/// Kod produkcyjny z literałami: jak [`scan::production_code`], ale teksty w cudzysłowach
/// zostają. Komentarze i elementy `#[cfg(test)]` znikają.
fn production_code_with_literals(src: &str) -> String {
    let src = src.replace("\r\n", "\n");
    let (code, _) = scan::production_code(&src);
    let blanked = scan::blank_comments_and_literals(&src);
    let mut kept = String::with_capacity(src.len());
    for ((line, code), blanked) in src.lines().zip(code.lines()).zip(blanked.lines()) {
        let removed_as_test = code.trim().is_empty() && !blanked.trim().is_empty();
        let comment = blanked.trim().is_empty() && line.trim_start().starts_with("//");
        if !removed_as_test && !comment {
            kept.push_str(line.split(" // ").next().unwrap_or(line));
        }
        kept.push('\n');
    }
    kept
}

/// Decyzja OWNER (2026-12-24): API SOTA wymaga wcześniejszej zgody na łączenie się programów,
/// więc do tego czasu żadna droga w kodzie produkcyjnym nie zna jego adresu. Zapytania nie da
/// się wysłać bez adresu, także ze starego pliku ustawień.
#[test]
fn v160_no_production_code_contacts_the_sota_service() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for source in production_sources() {
        let text = std::fs::read_to_string(root.join(&source.path)).unwrap();
        for (index, line) in production_code_with_literals(&text).lines().enumerate() {
            let line = line.to_ascii_lowercase();
            if line.contains("sota.org.uk") || line.contains("sotawatch.org") {
                found.push(format!("{}:{}: {}", source.path, index + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "the SOTA service must not be contacted before its consent:\n{}",
        found.join("\n")
    );

    // Skaner widzi adres w kodzie, a pomija komentarze i testy.
    let sample = "/// https://api2.sota.org.uk\nconst A: &str = \"https://api2.sota.org.uk\";\n\
                  #[cfg(test)]\nmod t { const B: &str = \"https://api2.sota.org.uk\"; }\n";
    assert_eq!(
        production_code_with_literals(sample)
            .matches("sota.org.uk")
            .count(),
        1
    );
}

// =============================================================================================
// Adresy sieciowe (`v1.6.0` `3A`)
// =============================================================================================

fn is_host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '.')
}

/// Nazwy hostów z literałów: po `://`, w `"host:port"` i w parze `"host", port`.
fn hosts_in(code: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut add = |host: &str| {
        let host = host.trim_matches('.').to_ascii_lowercase();
        if host.contains('.') {
            found.insert(host);
        }
    };
    for (at, _) in code.match_indices("://") {
        let host: String = code[at + 3..]
            .chars()
            .take_while(|c| is_host_char(*c))
            .collect();
        add(&host);
    }
    for (at, _) in code.match_indices('"') {
        let rest = &code[at + 1..];
        let host: String = rest.chars().take_while(|c| is_host_char(*c)).collect();
        let after = &rest[host.len()..];
        let port = match after.strip_prefix(':') {
            Some(port) => port,
            None => after.strip_prefix("\",").unwrap_or_default().trim_start(),
        };
        if !host.is_empty() && port.starts_with(|c: char| c.is_ascii_digit()) {
            add(&host);
        }
    }
    found
}

/// Każdy adres w kodzie produkcyjnym jest w oknie „Źródła danych”, wśród węzłów klastra do
/// wyboru albo na liście wyjątków z powodem. Lista bez zapasu: nieużywany wpis też jest błędem.
#[test]
fn v160_3a_every_network_address_is_listed() {
    use splogbook::core::data_sources::{DataSource, OTHER_ADDRESSES};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut used: BTreeMap<String, String> = BTreeMap::new();
    for source in production_sources() {
        // Własne pomoce testów, bez nazwy z końcówką `_tests.rs`.
        if source.code.trim().is_empty() {
            continue;
        }
        let text = std::fs::read_to_string(root.join(&source.path)).unwrap();
        // Wiersz z samym literałem nie zdradza, że jest w teście: testy wypadają w całości.
        let mut text = text.replace("\r\n", "\n");
        for test in scan::production_code(&text).1 {
            text = text.replacen(&test, "", 1);
        }
        for host in hosts_in(&production_code_with_literals(&text)) {
            used.entry(host).or_insert_with(|| source.path.clone());
        }
    }
    let nodes = splogbook::cluster::telnet::CLUSTER_PRESETS;
    let mut listed: BTreeSet<String> = nodes.iter().map(|(_, host, _)| (*host).into()).collect();
    for source in DataSource::ALL {
        listed.extend(source.hosts().iter().map(|host| (*host).to_string()));
    }
    for (host, reason) in OTHER_ADDRESSES {
        assert!(!reason.is_empty());
        assert!(listed.insert(host.to_string()), "{host} is listed twice");
    }
    listed.insert("127.0.0.1".to_string());
    let unknown: Vec<_> = used
        .iter()
        .filter(|(host, _)| !listed.contains(*host))
        .collect();
    assert!(
        unknown.is_empty(),
        "addresses outside the list: {unknown:?}"
    );
    let unused: Vec<_> = listed
        .iter()
        .filter(|host| !used.contains_key(*host))
        .collect();
    assert!(unused.is_empty(), "listed but not in the code: {unused:?}");
}

#[test]
fn v160_3a_the_address_scanner_sees_every_notation() {
    let code = "const A: &str = \"https://a.example.org/x\";\nconst B: &str = \"b.example.org:4739\";\n\
                (\"Node\", \"c.example.org\", 7300),\nlet d = \"queries.json\";\nlet e = \"1.5\", 3;\n";
    let found = hosts_in(code);
    for host in ["a.example.org", "b.example.org", "c.example.org"] {
        assert!(found.contains(host), "{host}: {found:?}");
    }
    assert!(!found.contains("queries.json"));
}

/// Widoki źródeł danych tylko rysują: plików, sieci i parserów używa zadanie w tle.
#[test]
fn v160_3a_views_of_online_data_do_not_read_or_parse() {
    const VIEWS: [&str; 5] = [
        "src/gui/solar_panel.rs",
        "src/gui/hearing_view.rs",
        "src/gui/psk_send_view.rs",
        "src/gui/calendar_view.rs",
        "src/gui/data_sources_view.rs",
    ];
    const FORBIDDEN: [&str; 9] = [
        "std::fs",
        "File::",
        "reqwest",
        "serde_json",
        "quick_xml",
        "UdpSocket",
        "block_on",
        "ics::parse",
        "parse::",
    ];
    let sources = production_sources();
    for view in VIEWS {
        let source = sources.iter().find(|source| source.path == view);
        let code = &source.unwrap_or_else(|| panic!("{view} is a source")).code;
        for name in FORBIDDEN {
            assert!(!code.contains(name), "{view} uses {name}");
        }
    }
}

// =============================================================================================
// `4A`: polecenia, po których inny program nadaje
// =============================================================================================

/// `(nazwa funkcji, jedyne miejsca, które wolno ją wywołać: plik::funkcja)`. Każde ogniwo prowadzi od
/// pakietu do kliknięcia albo klawisza operatora; alert, reguła, wtyczka, REST API i odbiór
/// pakietów nie są na tej liście.
const TRANSMIT_CALLS: &[(&str, &[&str])] = &[
    ("encode_reply", &["src/gui/app_wsjtx.rs::send_wsjtx_reply"]),
    (
        "send_wsjtx_reply",
        &[
            "src/gui/app_call_queue.rs::call_queued",
            "src/gui/app_callers.rs::reply_to_caller",
            "src/gui/app_wsjtx.rs::reply_to_wsjtx_decode",
        ],
    ),
    (
        "reply_to_wsjtx_decode",
        &["src/gui/wsjtx_window.rs::render_wsjtx_body"],
    ),
    (
        "reply_to_caller",
        &["src/gui/callers_panel.rs::render_list"],
    ),
    (
        "call_queued",
        &[
            "src/gui/app_call_queue.rs::call_from_queue",
            "src/gui/queue_panel.rs::render",
        ],
    ),
    // JS8Call: wiadomość i heartbeat, tylko z przycisków okna.
    ("order_message", &["src/gui/app_js8.rs::send_js8"]),
    ("send_js8", &["src/gui/js8_panel.rs::render_js8_body"]),
    ("order_heartbeat", &["src/gui/app_js8.rs::heartbeat_js8"]),
    ("heartbeat_js8", &["src/gui/js8_panel.rs::render_js8_body"]),
    // Skrót i paleta (`run_action`).
    (
        "call_from_queue",
        &[
            "src/gui/app_input.rs::run_action",
            "src/gui/app_input.rs::run_action",
        ],
    ),
];

/// Miejsca wywołania funkcji `name` (bez jej definicji): `plik::funkcja`.
fn call_sites(name: &str, path: &str, code: &str) -> Vec<String> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(name)
        .filter(|(at, _)| {
            let after = &code[at + name.len()..];
            !code[..*at].chars().last().is_some_and(is_ident)
                && !after.chars().next().is_some_and(is_ident)
                && !code[..*at].trim_end().ends_with("fn")
        })
        .map(|(at, _)| {
            let function = enclosing_fn(code, at).unwrap_or_default();
            format!("{path}::{function}")
        })
        .collect()
}

#[test]
fn v160_4a_transmit_commands_have_named_call_sites() {
    let sources = production_sources();
    for (name, allowed) in TRANSMIT_CALLS {
        let mut sites: Vec<String> = sources
            .iter()
            .flat_map(|source| call_sites(name, &source.path, &source.code))
            .collect();
        sites.sort();
        assert_eq!(sites, *allowed, "{name}");
    }
}

/// Pliki produkcyjne, w których jest `name`: z treścią napisów, bez komentarzy i testów.
fn files_with(name: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = production_sources().into_iter().map(|source| source.path);
    let has = |path: &String| {
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        text.contains(name) && production_code_with_literals(&text).contains(name)
    };
    sources.filter(has).collect()
}

/// Polecenia nadawania JS8Call można zbudować tylko przez funkcje z [`TRANSMIT_CALLS`]: samych
/// wariantów i nazw z protokołu używa wyłącznie protokół i śledzenie losu polecenia.
#[test]
fn v160_4a_js8call_transmit_commands_are_built_only_in_the_protocol() {
    let protocol = "src/digital/js8_protocol.rs";
    let action = "src/digital/js8_action.rs";
    for name in ["Js8Command::Send", "Js8Command::Heartbeat"] {
        assert_eq!(files_with(name), [action, protocol], "{name}");
    }
    for name in ["TX.SEND_MESSAGE", "STATION.SEND_HB"] {
        assert_eq!(files_with(name), [protocol], "{name}");
    }
}

/// REST API, wtyczki, klaster i reguły alertów nie znają dróg do WSJT-X, JTDX, JS8Call i FLDigi.
#[test]
fn v160_4a_api_plugins_cluster_and_alerts_cannot_reach_a_digital_program() {
    let apart = ["src/api/", "src/plugins/", "src/cluster/", "src/core/"];
    let routes = [
        "WsjtxOutgoing",
        "encode_reply",
        "Js8Command",
        "js8_link",
        "FldigiClient",
    ];
    for route in routes {
        let users = files_with(route);
        assert!(!users.is_empty(), "{route} exists");
        for user in users {
            let near = apart.iter().any(|dir| user.starts_with(dir));
            assert!(!near, "{user} uses {route}");
        }
    }
}

/// FLDigi nie nadaje z tego programu: metod, które nadają, stroją albo dopisują tekst do
/// nadania, nie ma w kodzie nawet jako nieużywanych nazw.
#[test]
fn v160_4a_fldigi_methods_that_transmit_are_not_in_the_program() {
    // Dowód, że skaner widzi nazwy metod w napisach.
    assert_eq!(
        files_with("\"main.get_trx_status\""),
        ["src/digital/fldigi.rs"]
    );
    for method in ["main.tx", "main.tune", "main.run_macro", "text.add_tx"] {
        assert_eq!(files_with(method), [] as [&str; 0], "{method}");
    }
}

#[test]
fn v160_4a_the_transmit_guard_sees_aliases_and_ignores_definitions() {
    let code = "pub fn encode_reply() {}\nfn my_encode_reply() {}\nfn alert() { let f = \
                wsjtx::encode_reply; f(); }\nfn b() { encode_reply_x(); encode_reply (1); }";
    assert_eq!(
        call_sites("encode_reply", "x.rs", code),
        ["x.rs::alert", "x.rs::b"]
    );
}
