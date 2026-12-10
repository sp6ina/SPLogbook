// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

/// Escapuje znaki specjalne SQL `LIKE` (`%`, `_` oraz sam znak ucieczki `\`), aby
/// tekst wyszukiwany przez użytkownika nie był traktowany jako wzorzec wildcard.
/// Używać zawsze razem z klauzulą `ESCAPE '\'` w zapytaniu `LIKE`.
pub fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Transliteruje polskie znaki diakrytyczne na odpowiedniki ASCII (np. `Ł` → `L`).
/// Używane przy eksporcie do formatów, które wymagają czystego ASCII (np. PDF).
pub fn transliterate_pl(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            'ą' => 'a',
            'ć' => 'c',
            'ę' => 'e',
            'ł' => 'l',
            'ń' => 'n',
            'ó' => 'o',
            'ś' => 's',
            'ź' | 'ż' => 'z',
            'Ą' => 'A',
            'Ć' => 'C',
            'Ę' => 'E',
            'Ł' => 'L',
            'Ń' => 'N',
            'Ó' => 'O',
            'Ś' => 'S',
            'Ź' | 'Ż' => 'Z',
            other => other,
        })
        .collect()
}

/// Czy `haystack` zawiera `needle_upper` (wielkimi literami) bez rozróżniania wielkości liter:
/// bajtowo dla ASCII, a dla Unicode znak po znaku przez `char::to_uppercase`. Ta sama reguła
/// co w szybkim filtrze dziennika GUI (`logbook_table::contains_case_insensitive`) — używa jej
/// `core::log_index`, żeby wyniki obu ścieżek były identyczne.
#[must_use]
pub fn contains_case_insensitive(haystack: &str, needle_upper: &str) -> bool {
    if needle_upper.is_empty() {
        return true;
    }
    if haystack.len() < needle_upper.len() {
        return false;
    }
    if haystack.is_ascii() && needle_upper.is_ascii() {
        let needle = needle_upper.as_bytes();
        return haystack
            .as_bytes()
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle));
    }
    for (start, _) in haystack.char_indices() {
        let mut h_chars = haystack[start..].chars();
        let mut matched = true;
        for nc in needle_upper.chars() {
            match h_chars.next() {
                Some(hc) if hc.to_uppercase().eq(nc.to_uppercase()) => {}
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return true;
        }
    }
    false
}

/// Pierwsze `N` cyfr ASCII tekstu, dopełnione zerami z prawej (klucz sortowania daty/czasu
/// dziennika, jak `logbook_table::normalize_digits_stack` w GUI).
#[must_use]
pub fn leading_digits<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [b'0'; N];
    let mut idx = 0;
    for &b in s.as_bytes() {
        if b.is_ascii_digit() {
            if idx < N {
                out[idx] = b;
                idx += 1;
            } else {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_like_escapes_wildcards_and_escape_char() {
        assert_eq!(escape_like("50%"), "50\\%");
        assert_eq!(escape_like("a_b"), "a\\_b");
        assert_eq!(escape_like("c:\\d"), "c:\\\\d");
    }

    #[test]
    fn transliterate_pl_maps_polish_diacritics() {
        assert_eq!(transliterate_pl("Zażółć gęślą jaźń"), "Zazolc gesla jazn");
        assert_eq!(transliterate_pl("ŁÓDŹ"), "LODZ");
        assert_eq!(transliterate_pl("abc 123"), "abc 123");
    }
}
