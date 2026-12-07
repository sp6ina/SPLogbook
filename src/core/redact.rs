// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Redakcja danych wrażliwych w tekstach diagnostycznych (komunikaty CAT, raporty awarii).
//!
//! Funkcja [`redact_sensitive_info`] pochodzi z `cat::tx_arbiter` (przeniesiona do `core`
//! w STAGE-V141 #8, `cat` ją re-eksportuje — zachowanie bez zmian), żeby raport awarii z
//! `core` mógł korzystać z tej samej redakcji bez naruszania granic modułów (D-29).

/// Klucze sekretów: wartość po kluczu zostaje zastąpiona `[REDACTED]`.
const SECRET_KEYS: &[&[u8]] = &[
    b"password=",
    b"password:",
    b"token=",
    b"token:",
    b"secret=",
    b"secret:",
    b"client_id=",
    b"pass=",
    b"bearer ",
    b"x-api-key=",
    b"x-api-key:",
    b"api_key=",
    b"api_key:",
    b"apikey=",
    b"apikey:",
];

/// Klucze danych lokalizacji (lokator, współrzędne, QTH) — redagowane w raportach awarii.
pub const LOCATION_KEYS: &[&[u8]] = &[
    b"gridsquare=",
    b"gridsquare:",
    b"locator=",
    b"locator:",
    b"latitude=",
    b"latitude:",
    b"longitude=",
    b"longitude:",
    b"lat=",
    b"lon=",
    b"qth=",
    b"qth:",
];

const REPLACEMENT: &str = "[REDACTED]";

/// Klucze z separatorem `": "` (wartość po spacji) — redagowane dodatkowo w raportach awarii;
/// [`redact_sensitive_info`] zostawia te zapisy bez zmian (zachowanie sprzed przeniesienia).
pub const SPACED_SECRET_KEYS: &[&[u8]] = &[
    b"password: ",
    b"token: ",
    b"secret: ",
    b"api_key: ",
    b"apikey: ",
    b"x-api-key: ",
    b"authorization: ",
];

/// Zastępuje wrażliwe dane w komunikatach diagnostycznych (hasła, tokeny, tajemnice).
pub fn redact_sensitive_info(msg: &str) -> String {
    redact_keys(msg, SECRET_KEYS)
}

/// Zastępuje wartości po kluczach `patterns` (bez rozróżniania wielkości liter) do najbliższego
/// separatora (`&`, spacja, `;`, `,`, cudzysłów, koniec linii).
pub fn redact_keys(msg: &str, patterns: &[&[u8]]) -> String {
    let mut out = msg.to_string();
    for &pat in patterns {
        let mut search_from = 0;
        while search_from + pat.len() <= out.len() {
            let haystack = &out.as_bytes()[search_from..];
            let found = haystack
                .windows(pat.len())
                .position(|window| window.eq_ignore_ascii_case(pat));

            let Some(rel_pos) = found else {
                break;
            };

            let start = search_from + rel_pos + pat.len();
            let rest_bytes = &out.as_bytes()[start..];
            let rel_end = rest_bytes
                .iter()
                .position(|&b| {
                    matches!(b, b'&' | b' ' | b';' | b',' | b'"' | b'\'' | b'\n' | b'\r')
                })
                .unwrap_or(rest_bytes.len());
            let end = start + rel_end;

            let safe_start = out.ceil_char_boundary(start);
            let safe_end = out.floor_char_boundary(end).max(safe_start);

            out.replace_range(safe_start..safe_end, REPLACEMENT);
            search_from = safe_start + REPLACEMENT.len();
        }
    }
    out
}

/// Zamazuje ścieżkę katalogu domowego i nazwę użytkownika w ścieżkach (`~` i `<user>`).
///
/// `homes` to warianty katalogu domowego (np. `C:\\Users\\jan`, `/home/jan`); porównanie
/// bez rozróżniania wielkości liter i niezależnie od rodzaju ukośnika. `user` (jeśli znany)
/// jest zamazywany tylko jako segment ścieżki (`\\jan\\`, `/jan/`), nie jako zwykłe słowo.
pub fn redact_home(text: &str, homes: &[String], user: Option<&str>) -> String {
    let mut out = text.to_string();
    let mut variants: Vec<String> = Vec::new();
    for home in homes {
        let trimmed = home.trim_end_matches(['/', '\\']);
        if trimmed.len() < 3 {
            continue;
        }
        variants.push(trimmed.to_string());
        variants.push(trimmed.replace('\\', "/"));
        variants.push(trimmed.replace('/', "\\"));
        variants.push(trimmed.replace('\\', "\\\\"));
    }
    variants.sort_by_key(|v| std::cmp::Reverse(v.len()));
    variants.dedup();
    for variant in &variants {
        out = replace_ignore_ascii_case(&out, variant, "~");
    }
    if let Some(user) = user.map(str::trim).filter(|u| u.len() >= 2) {
        for (left, right) in [("/", "/"), ("\\", "\\"), ("\\\\", "\\\\")] {
            out = replace_ignore_ascii_case(
                &out,
                &format!("{left}{user}{right}"),
                &format!("{left}<user>{right}"),
            );
        }
    }
    out
}

/// Zamiana wszystkich wystąpień `needle` (ASCII bez rozróżniania wielkości liter).
fn replace_ignore_ascii_case(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower_hay = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut last = 0;
    let mut search = 0;
    while let Some(pos) = lower_hay[search..].find(&lower_needle) {
        let at = search + pos;
        if !haystack.is_char_boundary(at) || !haystack.is_char_boundary(at + needle.len()) {
            search = at + 1;
            continue;
        }
        out.push_str(&haystack[last..at]);
        out.push_str(replacement);
        last = at + needle.len();
        search = last;
    }
    out.push_str(&haystack[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_and_location_keys_are_redacted() {
        let text = "url?password=hunter2&lat=51.1 token=abc gridsquare=JO81LC qth=Wroclaw ok";
        let secrets = redact_sensitive_info(text);
        assert!(
            !secrets.contains("hunter2") && !secrets.contains("abc"),
            "{secrets}"
        );
        assert!(
            secrets.contains("JO81LC"),
            "location stays in plain CAT diagnostics"
        );
        let both = redact_keys(&secrets, LOCATION_KEYS);
        for leaked in ["51.1", "JO81LC", "Wroclaw"] {
            assert!(!both.contains(leaked), "{both}");
        }
        assert!(both.ends_with(" ok"));
    }

    #[test]
    fn home_paths_and_user_segments_are_masked_in_any_slash_style() {
        let homes = vec!["C:\\Users\\Jan".to_string(), "/home/jan".to_string()];
        let text = "at c:\\users\\jan\\src\\x.rs and C:/Users/Jan/a and /home/jan/.local \
                    and D:\\data\\jan\\log and jan said hi";
        let out = redact_home(text, &homes, Some("jan"));
        assert!(out.contains("at ~\\src\\x.rs"), "{out}");
        assert!(out.contains("and ~/a"), "{out}");
        assert!(out.contains("and ~/.local"), "{out}");
        assert!(out.contains("D:\\data\\<user>\\log"), "{out}");
        assert!(
            out.contains("jan said hi"),
            "a bare word is not a path segment"
        );
    }
}
