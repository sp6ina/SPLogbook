// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::call_suggestions::{Best, Fit, Pattern};
use crate::core::callsign_correction::{LevenshteinQuery, bounded_levenshtein, char_class_mask};
use std::collections::HashSet;
use std::io::BufRead;

/// Najdłuższy wpis indeksu. Dłuższy nie jest znakiem, a miejsce na długości rośnie z najdłuższym.
const MAX_CALL: usize = 64;

/// Znaki pogrupowane według długości, z maskami klas znaków (F-01): przeszukanie czyta głównie
/// maski, a korekta tylko kubełki `len - max_distance ..= len + max_distance`.
#[derive(Debug, Default)]
pub struct CallIndex {
    by_len: Vec<LengthBucket>,
}

/// Znaki jednej długości: równoległe tablice masek i znaków (szybkie przeglądanie masek).
#[derive(Debug, Default)]
struct LengthBucket {
    masks: Vec<u64>,
    calls: Vec<Box<str>>,
}

impl CallIndex {
    /// Dodaje znak (po `trim` i wielkich literach), którego jeszcze nie ma.
    pub fn add(&mut self, call: &str) {
        let len = call.chars().count();
        if len > MAX_CALL {
            return;
        }
        if self.by_len.len() <= len {
            self.by_len.resize_with(len + 1, LengthBucket::default);
        }
        let bucket = &mut self.by_len[len];
        bucket.masks.push(char_class_mask(call));
        bucket.calls.push(call.into());
    }

    /// Pamięć danych w bajtach.
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        let bytes = |bucket: &LengthBucket| {
            bucket.masks.capacity() * size_of::<u64>()
                + bucket.calls.capacity() * size_of::<Box<str>>()
                + bucket.calls.iter().map(|call| call.len()).sum::<usize>()
        };
        self.by_len.iter().map(bytes).sum()
    }

    /// Znaki pasujące do wzoru, w dowolnej kolejności.
    pub fn matching<'a>(&'a self, pattern: &Pattern, mut found: impl FnMut(Fit, &'a str)) {
        for bucket in &self.by_len {
            for (mask, call) in bucket.masks.iter().zip(&bucket.calls) {
                if pattern.may_fit(*mask)
                    && let Some(fit) = pattern.fit(call)
                {
                    found(fit, call);
                }
            }
        }
    }

    /// Znaki różniące się od `query` (wielkie litery, co najmniej 3) o `1..=max_distance`
    /// edycji, po odrzuceniu znaków, których maska klas znaków wyklucza dopasowanie, i z
    /// odległością liczoną bez alokacji (bitowo-równolegle dla ASCII, wiersze na stosie w
    /// pozostałych przypadkach).
    pub fn near<'a>(
        &'a self,
        query: &str,
        max_distance: usize,
        mut found: impl FnMut(&'a str, usize),
    ) {
        if query.len() < 3 {
            return;
        }
        let query_mask = char_class_mask(query);
        let pattern = LevenshteinQuery::new(query);
        let query_len = query.chars().count();
        let first = query_len.saturating_sub(max_distance);
        let last = query_len.saturating_add(max_distance);
        let max_lower_bound = u32::try_from(max_distance).unwrap_or(u32::MAX);
        for bucket in self.by_len.iter().take(last.saturating_add(1)).skip(first) {
            // Pętla po indeksie: w buildzie bez optymalizacji jest wyraźnie tańsza od iteratora,
            // a przegląda się tu każdy znak kubełka.
            let masks = bucket.masks.as_slice();
            let mut next = 0;
            while next < masks.len() {
                let index = next;
                next += 1;
                // Ograniczenie z `mask_distance_lower_bound`, liczone w miejscu (bez wywołania).
                let mask = masks[index];
                if (query_mask & !mask).count_ones() > max_lower_bound
                    || (mask & !query_mask).count_ones() > max_lower_bound
                {
                    continue;
                }
                let call = &bucket.calls[index];
                if let Some(distance) = distance(pattern.as_ref(), query, call, max_distance) {
                    found(call, distance);
                }
            }
        }
    }

    /// Jak [`Self::near`] dla krótkiej listy znaków bez indeksu.
    pub fn near_in<'a>(
        calls: impl Iterator<Item = &'a str>,
        query: &str,
        max_distance: usize,
        mut found: impl FnMut(&'a str, usize),
    ) {
        if query.len() < 3 {
            return;
        }
        let pattern = LevenshteinQuery::new(query);
        for call in calls {
            if let Some(distance) = distance(pattern.as_ref(), query, call, max_distance) {
                found(call, distance);
            }
        }
    }
}

/// Odległość od `query` albo `None`, gdy to ten sam znak albo różnica jest większa.
fn distance(
    pattern: Option<&LevenshteinQuery>,
    query: &str,
    call: &str,
    max_distance: usize,
) -> Option<usize> {
    if call == query {
        return None;
    }
    match pattern {
        Some(pattern) if call.is_ascii() => pattern.distance_within(call, max_distance),
        _ => bounded_levenshtein(query, call, max_distance),
    }
}

/// Silnik podpowiadania znaków Super Check Partial (SCP)
pub struct ScpEngine {
    callsigns: HashSet<String>,
    index: CallIndex,
}

impl Default for ScpEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ScpEngine {
    pub fn new() -> Self {
        Self {
            callsigns: HashSet::new(),
            index: CallIndex::default(),
        }
    }

    /// Dodaje znak (już po `trim` i wielkich literach) do zbioru i do indeksu długości.
    fn add(&mut self, clean: String) {
        // Dłuższy tekst nie jest znakiem i nie ma go też w indeksie.
        if clean.chars().count() > MAX_CALL || self.callsigns.contains(&clean) {
            return;
        }
        self.index.add(&clean);
        self.callsigns.insert(clean);
    }

    /// Ładuje bazę znaków z pliku MASTER.SCP
    pub fn load_from_reader<R: BufRead>(&mut self, reader: R) {
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim().to_uppercase();
            // Pomiń komentarze w plikach SCP
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                self.add(trimmed);
            }
        }
    }

    /// Dodaje pojedynczy znak do bazy podpowiedzi (np. z bazy lokalnego logu)
    pub fn insert(&mut self, callsign: &str) {
        let clean = callsign.trim().to_uppercase();
        if !clean.is_empty() {
            self.add(clean);
        }
    }

    /// Wyszukuje znaki pasujące do wpisanego prefiksu lub fragmentu (Super Check Partial):
    /// najpierw zaczynające się od wpisu, potem pozostałe, w każdej grupie alfabetycznie. Znak
    /// `?` we wpisie zastępuje jeden dowolny znak.
    pub fn search(&self, query: &str, limit: usize) -> Vec<String> {
        let Some(pattern) = Pattern::new(query) else {
            return Vec::new();
        };
        let mut best = Best::new(limit);
        self.index
            .matching(&pattern, |fit, call| best.offer(fit, call, |_| ()));
        let found = best.into_vec().into_iter();
        found.map(|(_, (), call)| call.to_string()).collect()
    }

    /// Wszystkie znaki w bazie (do lokalnego dopasowania rozmytego).
    pub fn candidates(&self) -> Vec<&str> {
        self.callsigns
            .iter()
            .map(std::string::String::as_str)
            .collect()
    }

    #[must_use]
    pub fn contains(&self, call: &str) -> bool {
        self.callsigns.contains(call)
    }

    #[must_use]
    pub const fn index(&self) -> &CallIndex {
        &self.index
    }

    pub fn len(&self) -> usize {
        self.callsigns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.callsigns.is_empty()
    }

    /// Czyści bazę znaków (wykorzystywane przy pełnej odbudowie stanu pochodnego z SQLite).
    pub fn clear(&mut self) {
        self.callsigns.clear();
        self.index = CallIndex::default();
    }

    /// Poprawki znaku z bazy SCP (F-01): ten sam wynik co
    /// [`crate::core::callsign_correction::suggest_corrections`] dla wszystkich znaków silnika.
    #[must_use]
    pub fn suggest_corrections(
        &self,
        input: &str,
        max_distance: usize,
        limit: usize,
    ) -> Vec<(String, usize)> {
        let query = input.trim().to_uppercase();
        let mut results: Vec<(&str, usize)> = Vec::new();
        self.index.near(&query, max_distance, |call, distance| {
            results.push((call, distance));
        });
        results.sort_unstable_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
        results.truncate(limit);
        let results = results.into_iter();
        results
            .map(|(call, distance)| (call.to_string(), distance))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `B10`: bardzo długi „znak” z dziennika nie zajmuje pamięci na każdą długość.
    #[test]
    fn v160_7b_an_overlong_call_is_skipped() {
        let mut scp = ScpEngine::new();
        scp.insert(&"A1".repeat(40_000));
        scp.insert("SP6INA");
        assert_eq!(scp.search("SP6I", 10), ["SP6INA"]);
        assert_eq!(scp.search("A1A1", 10), Vec::<String>::new());
    }

    #[test]
    fn test_scp_search() {
        let mut scp = ScpEngine::new();
        scp.insert("SP6INA");
        scp.insert("SP6ZDA");
        scp.insert("SQ6ABC");
        scp.insert("W1AW");

        let res = scp.search("SP6", 5);
        assert_eq!(res.len(), 2);
        assert!(res.contains(&"SP6INA".to_string()));
        assert!(res.contains(&"SP6ZDA".to_string()));

        let partial = scp.search("6IN", 5);
        assert_eq!(partial, vec!["SP6INA"]);
    }

    /// Deterministyczny generator (xorshift64*) dla syntetycznej bazy SCP.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    const PREFIXES: [&str; 40] = [
        "SP", "SQ", "SO", "DL", "DK", "G", "M", "F", "I", "EA", "OK", "OM", "HA", "YO", "LZ", "UA",
        "RA", "UR", "K", "W", "N", "AA", "VE", "JA", "VK", "ZL", "PY", "LU", "OH", "SM", "LA",
        "OZ", "ON", "PA", "HB9", "OE", "S5", "9A", "YU", "E7",
    ];
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

    /// Znaki w układzie MASTER.SCP: prefiks, cyfra, 1–3 litery sufiksu, czasem `/P`.
    fn synthetic_master_scp(count: usize) -> ScpEngine {
        let mut rng = Rng(0x5350_3649_4E41_2026);
        let mut engine = ScpEngine::new();
        while engine.len() < count {
            let mut call = String::from(PREFIXES[rng.below(PREFIXES.len())]);
            if !call.ends_with(|c: char| c.is_ascii_digit()) {
                call.push(char::from(b'0' + rng.below(10) as u8));
            }
            for _ in 0..=rng.below(3) {
                call.push(char::from(LETTERS[rng.below(LETTERS.len())]));
            }
            if rng.below(50) == 0 {
                call.push_str("/P");
            }
            engine.insert(&call);
        }
        engine
    }

    /// Jedna lub dwie przypadkowe edycje (zamiana, wstawienie, usunięcie znaku).
    fn distort(call: &str, rng: &mut Rng) -> String {
        let mut bytes = call.as_bytes().to_vec();
        for _ in 0..=rng.below(2) {
            let letter = ALPHABET[rng.below(ALPHABET.len())];
            match rng.below(3) {
                0 if !bytes.is_empty() => {
                    let at = rng.below(bytes.len());
                    bytes[at] = letter;
                }
                1 => {
                    let at = rng.below(bytes.len() + 1);
                    bytes.insert(at, letter);
                }
                _ if bytes.len() > 3 => {
                    let at = rng.below(bytes.len());
                    bytes.remove(at);
                }
                _ => bytes.push(letter),
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    /// F-01: indeks długości i maski dają dokładnie te same poprawki co pełne przeszukanie
    /// (dla 100 losowych zniekształceń i dla wpisów krótszych, dłuższych i spoza ASCII).
    #[test]
    fn f01_indexed_corrections_match_the_full_scan() {
        let mut engine = synthetic_master_scp(5_000);
        engine.insert("SP6ŁÓDŹ");
        engine.insert("SP6INA/QRP/LONGER/THAN/THIRTY/TWO");
        let candidates = engine.candidates();
        let mut rng = Rng(0x0F01);
        let mut calls: Vec<&str> = candidates.clone();
        calls.sort_unstable();
        let mut non_empty = 0;
        for round in 0..100 {
            let base = calls[rng.below(calls.len())];
            let query = if round % 25 == 0 {
                "sp6łódź".to_string()
            } else {
                distort(base, &mut rng)
            };
            for max_distance in [1, 2] {
                let expected = crate::core::callsign_correction::suggest_corrections(
                    &query,
                    &candidates,
                    max_distance,
                    4,
                );
                let actual = engine.suggest_corrections(&query, max_distance, 4);
                assert_eq!(actual, expected, "query {query:?}, max {max_distance}");
                non_empty += usize::from(!actual.is_empty());
            }
        }
        assert!(
            non_empty > 50,
            "the sample exercises real corrections: {non_empty}"
        );
        assert_eq!(
            engine.suggest_corrections("SP6INA/QRP/LONGER/THAN/THIRTY/TWX", 1, 4),
            vec![("SP6INA/QRP/LONGER/THAN/THIRTY/TWO".to_string(), 1)]
        );
    }

    /// Wstawianie, `clear` i ponowne ładowanie utrzymują indeks w zgodzie ze zbiorem znaków.
    #[test]
    fn f01_index_follows_insert_and_clear() {
        let mut engine = ScpEngine::new();
        engine.insert("sp6ina");
        engine.insert("SP6INA");
        assert_eq!(engine.len(), 1);
        assert_eq!(
            engine.suggest_corrections("SP6INB", 2, 4),
            vec![("SP6INA".to_string(), 1)]
        );
        engine.clear();
        assert_eq!(
            engine.suggest_corrections("SP6INB", 2, 4),
            Vec::<(String, usize)>::new()
        );
        engine.load_from_reader(std::io::Cursor::new("# comment\nSP6INA\n"));
        assert_eq!(engine.suggest_corrections("SP6INB", 2, 4).len(), 1);
    }
    /// Dawne wyszukiwanie: pełne przejrzenie, sortowanie i kopiowanie wszystkich dopasowań.
    fn full_search(calls: &[&str], query: &str, limit: usize) -> Vec<String> {
        let query = query.trim().to_uppercase();
        if query.is_empty() {
            return Vec::new();
        }
        let (mut start, mut inside): (Vec<&str>, Vec<&str>) = calls
            .iter()
            .filter(|call| call.contains(&query))
            .partition(|call| call.starts_with(&query));
        start.sort_unstable();
        inside.sort_unstable();
        let found = start.into_iter().chain(inside).take(limit);
        found.map(ToString::to_string).collect()
    }

    /// `v1.6.0` #2: wyszukiwanie bez sortowania całej bazy daje te same znaki w tej samej
    /// kolejności.
    #[test]
    fn v160_2a_the_search_matches_the_full_scan() {
        let mut engine = synthetic_master_scp(5_000);
        engine.insert("SP6ŁÓDŹ");
        let calls = engine.candidates();
        let mut sorted = calls.clone();
        sorted.sort_unstable();
        let mut rng = Rng(0x5C9);
        let mut found = 0;
        for round in 0..600 {
            let call: Vec<char> = sorted[rng.below(sorted.len())].chars().collect();
            let from = if round % 2 == 0 {
                0
            } else {
                rng.below(call.len())
            };
            let to = from + 1 + rng.below(call.len() - from);
            let query: String = call[from..to].iter().collect();
            for limit in [0, 1, 6, 50] {
                let expected = full_search(&calls, &query, limit);
                assert_eq!(engine.search(&query, limit), expected, "{query:?} {limit}");
                found += expected.len();
            }
        }
        assert!(found > 5_000, "{found}");
        for query in ["", "  ", "łódź", " sp6 ", "ZZZZZZ", "/P"] {
            assert_eq!(engine.search(query, 6), full_search(&calls, query, 6));
        }
    }

    /// `RD-2-LOW-07`: za długi tekst nie zostaje w bazie znaków.
    #[test]
    fn v160_7c_a_text_longer_than_a_callsign_is_not_kept() {
        let mut scp = ScpEngine::new();
        scp.load_from_reader(format!("{}\nSP6INA\n", "A".repeat(1000)).as_bytes());
        assert_eq!(scp.len(), 1);
    }
}
