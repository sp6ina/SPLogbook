// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//
// Lokalna, w pełni offline korekta błędnie odebranych/ wpisanych znaków
// wywoławczych (fuzzy matching). Nie wysyła żadnych danych na zewnątrz —
// kandydatów dostarczają wyłącznie lokalny dziennik łączności i baza SCP.

/// Klasyczna odległość Levenshteina (edycyjna) między dwoma napisami.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }

    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr: Vec<usize> = vec![0; b.len() + 1];

    for i in 1..=a.len() {
        curr[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    prev[b.len()]
}

/// Najdłuższy napis ASCII, którego odległość jest liczona na stosie (F-01).
pub const STACK_LEVENSHTEIN_LEN: usize = 32;

/// Odległość Levenshteina nie większa niż `limit`, albo `None`, gdy jest większa (F-01).
///
/// Dla napisów ASCII do [`STACK_LEVENSHTEIN_LEN`] bajtów liczy na dwóch wierszach na stosie,
/// bez żadnej alokacji, i przerywa, gdy minimum wiersza przekracza `limit` (minima wierszy
/// nie maleją). Inne napisy idą przez [`levenshtein_distance`]. Wynik jest zawsze równy
/// `Some(levenshtein_distance(a, b))` dla odległości w limicie.
#[must_use]
pub fn bounded_levenshtein(a: &str, b: &str, limit: usize) -> Option<usize> {
    if !a.is_ascii()
        || !b.is_ascii()
        || a.len() > STACK_LEVENSHTEIN_LEN
        || b.len() > STACK_LEVENSHTEIN_LEN
    {
        let distance = levenshtein_distance(a, b);
        return (distance <= limit).then_some(distance);
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    // Pętle po indeksie i porównania zamiast `min()`/iteratorów: ta funkcja jest wołana dla
    // setek kandydatów na klawisz, także w buildzie bez optymalizacji.
    let mut prev = [0_u8; STACK_LEVENSHTEIN_LEN + 1];
    let mut curr = [0_u8; STACK_LEVENSHTEIN_LEN + 1];
    let mut column = 0;
    while column <= b.len() {
        prev[column] = column as u8;
        column += 1;
    }
    let mut row = 0;
    while row < a.len() {
        let ca = a[row];
        row += 1;
        let mut left = row as u8;
        curr[0] = left;
        let mut row_min = left;
        let mut j = 0;
        while j < b.len() {
            let mut cell = if ca == b[j] { prev[j] } else { prev[j] + 1 };
            let up = prev[j + 1] + 1;
            if up < cell {
                cell = up;
            }
            if left + 1 < cell {
                cell = left + 1;
            }
            j += 1;
            curr[j] = cell;
            left = cell;
            if cell < row_min {
                row_min = cell;
            }
        }
        if usize::from(row_min) > limit {
            return None;
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    let distance = usize::from(prev[b.len()]);
    (distance <= limit).then_some(distance)
}

/// Zapytanie przygotowane do porównania z wieloma kandydatami ASCII (F-01): maski pozycji
/// znaków dla bitowo-równoległego algorytmu Myersa w wariancie Hyyrö dla odległości
/// edycyjnej. Na znak kandydata przypada kilka operacji na jednym słowie `u64` — bez
/// alokacji i bez macierzy; zapytanie ASCII do 64 bajtów.
pub struct LevenshteinQuery {
    peq: [u64; 128],
    len: usize,
}

impl LevenshteinQuery {
    /// `None` dla pustego zapytania, zapytania spoza ASCII albo dłuższego niż 64 bajty.
    #[must_use]
    pub fn new(query: &str) -> Option<Self> {
        let bytes = query.as_bytes();
        if bytes.is_empty() || bytes.len() > 64 || !query.is_ascii() {
            return None;
        }
        let mut peq = [0_u64; 128];
        let mut index = 0;
        while index < bytes.len() {
            peq[usize::from(bytes[index])] |= 1_u64 << index;
            index += 1;
        }
        Some(Self {
            peq,
            len: bytes.len(),
        })
    }

    /// Odległość do kandydata nie większa niż `limit`, albo `None`. Kandydat musi być ASCII
    /// (inaczej wynik liczyłby bajty zamiast znaków — dla takich jest [`bounded_levenshtein`]).
    #[must_use]
    pub fn distance_within(&self, candidate: &str, limit: usize) -> Option<usize> {
        debug_assert!(candidate.is_ascii(), "non-ASCII candidate {candidate:?}");
        let text = candidate.as_bytes();
        if self.len.abs_diff(text.len()) > limit {
            return None;
        }
        let high = 1_u64 << (self.len - 1);
        let mut pv = u64::MAX;
        let mut mv = 0_u64;
        let mut score = self.len;
        let mut column = 0;
        while column < text.len() {
            let byte = text[column];
            column += 1;
            let eq = if byte < 128 {
                self.peq[usize::from(byte)]
            } else {
                0
            };
            let xv = eq | mv;
            let xh = ((eq & pv).wrapping_add(pv) ^ pv) | eq;
            let mut ph = mv | !(xh | pv);
            let mut mh = pv & xh;
            if ph & high != 0 {
                score += 1;
            } else if mh & high != 0 {
                score -= 1;
            }
            ph = (ph << 1) | 1;
            mh <<= 1;
            pv = mh | !(xv | ph);
            mv = ph & xv;
            // Każdy pozostały znak kandydata zmniejsza wynik najwyżej o 1.
            if score > limit + (text.len() - column) {
                return None;
            }
        }
        (score <= limit).then_some(score)
    }
}

/// Zbiór znaków napisu jako maska bitowa (A–Z, 0–9, `/`, reszta w jednym bicie) (F-01).
///
/// Klasa znaku obecna w jednym napisie, a nieobecna w drugim, wymaga co najmniej jednej
/// edycji, a jedna zamiana usuwa najwyżej jedną taką klasę z każdej strony — stąd dolne
/// ograniczenie [`mask_distance_lower_bound`].
#[must_use]
pub fn char_class_mask(text: &str) -> u64 {
    let mut mask = 0_u64;
    for byte in text.bytes() {
        let bit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'0'..=b'9' => 26 + (byte - b'0'),
            b'/' => 36,
            _ => 37,
        };
        mask |= 1 << bit;
    }
    mask
}

/// Dolne ograniczenie odległości Levenshteina z masek [`char_class_mask`] (F-01).
#[must_use]
pub const fn mask_distance_lower_bound(a: u64, b: u64) -> u32 {
    let only_a = (a & !b).count_ones();
    let only_b = (b & !a).count_ones();
    if only_a > only_b { only_a } else { only_b }
}

/// Proponuje poprawki dla podanego znaku na podstawie listy kandydatów
/// (np. znaków z lokalnego logu i bazy SCP).
///
/// Zwraca pary `(znak, odległość)` posortowane rosnąco według odległości.
/// Znaki identyczne z wejściem są pomijane (to nie jest „poprawka").
pub fn suggest_corrections(
    input: &str,
    candidates: &[&str],
    max_distance: usize,
    limit: usize,
) -> Vec<(String, usize)> {
    let query = input.trim().to_uppercase();
    let mut results: Vec<(String, usize)> = Vec::new();

    if query.len() < 3 {
        return results;
    }

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for candidate in candidates {
        let cand = candidate.trim().to_uppercase();
        if cand.is_empty() || cand == query {
            continue;
        }

        // Wstępny filtr długości — różnica większa niż `max_distance`
        // wyklucza możliwość dopasowania w granicach progu.
        let len_diff =
            (cand.chars().count() as isize - query.chars().count() as isize).unsigned_abs();
        if len_diff > max_distance {
            continue;
        }

        if !seen.insert(cand.clone()) {
            continue;
        }

        let distance = levenshtein_distance(&query, &cand);
        if distance <= max_distance {
            results.push((cand, distance));
        }
    }

    results.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    results.truncate(limit);
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_levenshtein_distance() {
        assert_eq!(levenshtein_distance("SP6INA", "SP6INA"), 0);
        assert_eq!(levenshtein_distance("SP6INA", "SP6INB"), 1);
        assert_eq!(levenshtein_distance("SP6INA", "SP6IN"), 1);
        assert_eq!(levenshtein_distance("", "AB"), 2);
    }

    #[test]
    fn test_suggest_corrections() {
        let candidates = vec!["SP6INA", "SP6ZDA", "W1AW", "DL1ABC", "K1TTT"];
        let res = suggest_corrections("SP6INB", &candidates, 2, 4);
        assert_eq!(res.first().map(|r| r.0.as_str()), Some("SP6INA"));
        assert_eq!(res.first().map(|r| r.1), Some(1));
    }

    #[test]
    fn test_suggest_ignores_exact_and_short() {
        let candidates = vec!["SP6INA", "AB"];
        assert_eq!(suggest_corrections("SP6INA", &candidates, 2, 4), []);
        assert_eq!(suggest_corrections("AB", &candidates, 2, 4), []);
    }

    /// F-01: odległość z limitem na stosie jest równa klasycznej odległości (w limicie), także
    /// dla napisów spoza ASCII i dłuższych niż bufor stosu.
    #[test]
    fn f01_bounded_levenshtein_matches_the_classic_distance() {
        let words = [
            "",
            "A",
            "SP6INA",
            "SP6INB",
            "SP6IN",
            "SQ6INA",
            "DL1ABC",
            "K1TTT",
            "W1AW",
            "SP6ŁÓDŹ",
            "SP6LODZ",
            "SP6INA/QRP/LONGER/THAN/THIRTY/TWO",
            "SP6INA/QRP/LONGER/THAN/THIRTY/TWX",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ];
        for a in words {
            for b in words {
                let exact = levenshtein_distance(a, b);
                for limit in 0..=4 {
                    assert_eq!(
                        bounded_levenshtein(a, b, limit),
                        (exact <= limit).then_some(exact),
                        "{a:?} / {b:?} limit {limit}"
                    );
                }
            }
        }
    }

    /// F-01: wariant bitowo-równoległy daje tę samą odległość co klasyczna macierz, także na
    /// granicy 64 bajtów zapytania i przy wcześniejszym przerwaniu.
    #[test]
    fn f01_bit_parallel_distance_matches_the_classic_distance() {
        let long = "A".repeat(64);
        let mut words: Vec<String> = [
            "SP6INA",
            "SP6INB",
            "SP6IN",
            "SQ6INA",
            "DL1ABC",
            "K1TTT",
            "W1AW",
            "W1A",
            "A",
            "AB",
            "BA",
            "AAAB",
            "SP6INA/QRP/LONGER/THAN/THIRTY/TWO",
            "S5",
            "HB9XYZ",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        words.push(long.clone());
        words.push(format!("{}B", &long[..63]));
        for query in &words {
            let pattern = LevenshteinQuery::new(query).expect("ASCII query up to 64 bytes");
            for candidate in &words {
                let exact = levenshtein_distance(query, candidate);
                for limit in 0..=4 {
                    assert_eq!(
                        pattern.distance_within(candidate, limit),
                        (exact <= limit).then_some(exact),
                        "{query:?} / {candidate:?} limit {limit}"
                    );
                }
            }
        }
        assert!(LevenshteinQuery::new("").is_none());
        assert!(LevenshteinQuery::new(&"A".repeat(65)).is_none());
        assert!(LevenshteinQuery::new("SP6ŁÓDŹ").is_none());
    }

    /// F-01: ograniczenie z masek klas znaków nigdy nie przekracza prawdziwej odległości.
    #[test]
    fn f01_mask_lower_bound_never_exceeds_the_distance() {
        let words = [
            "SP6INA",
            "SP6INB",
            "DL1ABC",
            "K1TTT",
            "W1AW/P",
            "SP6ŁÓDŹ",
            "Q",
            "ABC",
        ];
        for a in words {
            for b in words {
                let bound = mask_distance_lower_bound(char_class_mask(a), char_class_mask(b));
                assert!(
                    bound as usize <= levenshtein_distance(a, b),
                    "{a:?} / {b:?}: bound {bound}"
                );
            }
        }
    }
}
