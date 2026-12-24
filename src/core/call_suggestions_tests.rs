// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

struct Stations {
    spots: Vec<&'static str>,
    history: CallIndex,
    in_history: Vec<&'static str>,
    log: Vec<&'static str>,
    scp: ScpEngine,
}

impl Stations {
    fn new(
        spots: &[&'static str],
        history: &[&'static str],
        log: &[&'static str],
        scp: &[&'static str],
    ) -> Self {
        let mut index = CallIndex::default();
        for call in history {
            index.add(call);
        }
        let mut engine = ScpEngine::new();
        // Jak przy starcie programu: MASTER.SCP i znaki dziennika w jednej bazie.
        for call in log.iter().chain(scp) {
            engine.insert(call);
        }
        Self {
            spots: spots.to_vec(),
            history: index,
            in_history: history.to_vec(),
            log: log.to_vec(),
            scp: engine,
        }
    }

    fn suggest(&self, entry: &str) -> Vec<Suggestion> {
        let known = Known {
            spots: self.spots.iter().copied().collect(),
            history: &self.history,
            in_history: &|call| self.in_history.contains(&call),
            in_log: &|call| self.log.contains(&call),
            scp: &self.scp,
        };
        suggest(entry, &known, 6, 4)
    }

    fn calls(&self, entry: &str) -> Vec<(String, Fit)> {
        let found = self.suggest(entry).into_iter();
        found.map(|s| (s.call, s.fit)).collect()
    }
}

fn list(expected: &[(&str, Fit)]) -> Vec<(String, Fit)> {
    let expected = expected.iter();
    expected.map(|(c, f)| (c.to_string(), *f)).collect()
}

#[test]
fn the_fit_goes_before_the_source() {
    let stations = Stations::new(
        &["SP6ZZZ", "OK1SP6"],
        &["SP6YYY"],
        &["SP6XXX"],
        &["SP6AAA", "SP6ZZZ"],
    );
    assert_eq!(
        stations.calls("sp6"),
        list(&[
            ("SP6ZZZ", Fit::Start),
            ("SP6YYY", Fit::Start),
            ("SP6XXX", Fit::Start),
            ("SP6AAA", Fit::Start),
            ("OK1SP6", Fit::Inside),
        ])
    );
}

#[test]
fn every_suggestion_names_its_sources() {
    let stations = Stations::new(
        &["SP6AAA", "SP6NEW"],
        &["SP6AAA", "SP6BBB"],
        &["SP6AAA"],
        &["SP6BBB", "SP6CCC"],
    );
    let sources: Vec<_> = stations.suggest("SP6").into_iter().collect();
    let of =
        |call: &str| -> &[Source] { &sources.iter().find(|s| s.call == call).unwrap().sources };
    assert_eq!(
        of("SP6AAA"),
        [Source::Spot, Source::CallHistory, Source::OwnLog]
    );
    assert_eq!(of("SP6NEW"), [Source::Spot]);
    assert_eq!(of("SP6BBB"), [Source::CallHistory, Source::MasterScp]);
    assert_eq!(of("SP6CCC"), [Source::MasterScp]);
    assert_eq!(sources.len(), 4, "every station once");
}

#[test]
fn corrections_follow_the_matches_in_the_same_order_of_sources() {
    let stations = Stations::new(
        &["SP6INX"],
        &["SP6INY"],
        &["SP6INZ"],
        &["SP6INA", "SP6ING", "SP6INAA", "SP9INB"],
    );
    assert_eq!(
        stations.calls("SP6INA"),
        list(&[
            ("SP6INA", Fit::Start),
            ("SP6INAA", Fit::Start),
            ("SP6INX", Fit::Near(1)),
            ("SP6INY", Fit::Near(1)),
            ("SP6INZ", Fit::Near(1)),
            ("SP6ING", Fit::Near(1)),
        ])
    );
}

#[test]
fn a_question_mark_stands_for_one_character() {
    let stations = Stations::new(
        &["SP1INA"],
        &[],
        &["SP6INA"],
        &["SP66INA", "SPINA", "HF6INA"],
    );
    assert_eq!(
        stations.calls("SP?INA"),
        list(&[("SP1INA", Fit::Start), ("SP6INA", Fit::Start)])
    );
    assert_eq!(
        stations.calls("?INA"),
        list(&[
            ("SP1INA", Fit::Inside),
            ("SP6INA", Fit::Inside),
            ("HF6INA", Fit::Inside),
            ("SP66INA", Fit::Inside),
            ("SPINA", Fit::Inside),
        ])
    );
    assert!(stations.calls("SP?INB").is_empty(), "no corrections");
    for nothing in ["", "?", "??", "  "] {
        assert!(stations.calls(nothing).is_empty(), "{nothing:?}");
    }
}

#[test]
fn the_list_is_short() {
    let calls: Vec<&'static str> = (0..500)
        .map(|n| -> &'static str { format!("SP{}A{:03}", n % 10, n).leak() })
        .collect();
    let stations = Stations::new(&calls, &calls, &calls, &calls);
    assert_eq!(stations.suggest("SP").len(), 6);
    assert_eq!(stations.suggest("SP1A001").len(), 1 + 4);
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    /// Znak z małego alfabetu, żeby źródła często miały te same stacje.
    fn call(&mut self) -> String {
        let mut call = format!("SP{}", self.below(3));
        for _ in 0..=self.below(3) {
            call.push(char::from(b'A' + self.below(4) as u8));
        }
        call
    }

    fn calls(&mut self, count: usize) -> HashSet<String> {
        (0..count).map(|_| self.call()).collect()
    }
}

/// Lista jest taka sama jak z prostego przeglądu i sortowania wszystkich stacji.
#[test]
fn the_list_equals_a_full_sort_of_all_stations() {
    let mut rng = Rng(0x2A);
    for round in 0..300 {
        let [spots, history, log, master] = [5, 25, 25, 40].map(|count| rng.calls(count));
        let mut index = CallIndex::default();
        for call in &history {
            index.add(call);
        }
        let mut scp = ScpEngine::new();
        log.iter().chain(&master).for_each(|call| scp.insert(call));
        let known = Known {
            spots: spots.iter().map(String::as_str).collect(),
            history: &index,
            in_history: &|call| history.contains(call),
            in_log: &|call| log.contains(call),
            scp: &scp,
        };
        let source = |call: &str| {
            let places = [&spots, &history, &log];
            places.iter().position(|calls| calls.contains(call))
        };
        let mut entry = rng.call();
        entry.truncate(1 + rng.below(entry.len()));
        if round % 4 == 0 {
            entry.push('?');
        }
        let pattern = Pattern::new(&entry).unwrap();
        let places = [&spots, &history, &log, &master];
        let all: HashSet<&String> = places.into_iter().flatten().collect();
        let sorted = |fit: &dyn Fn(&str) -> Option<Fit>| {
            let calls = all.iter().filter_map(|call| Some((fit(call)?, *call)));
            let mut calls: Vec<_> = calls.collect();
            calls.sort_by_key(|(fit, call)| (*fit, source(call).unwrap_or(9), *call));
            calls
        };
        let mut expected = sorted(&|call| pattern.fit(call));
        expected.truncate(6);
        if round % 4 != 0 && entry.len() >= 3 {
            let near = sorted(&|call| {
                let distance = crate::core::callsign_correction::levenshtein_distance(&entry, call);
                (1..=2).contains(&distance).then_some(Fit::Near(distance))
            });
            let listed: HashSet<&String> = expected.iter().map(|(_, call)| *call).collect();
            let new = near.into_iter().filter(|(_, call)| !listed.contains(call));
            expected.extend(new.take(4));
        }
        let found = suggest(&entry, &known, 6, 4);
        let found: Vec<_> = found.iter().map(|s| (s.fit, &s.call)).collect();
        assert_eq!(found, expected, "{entry}");
    }
}

/// Duża historia nie spowalnia pisania: stacje z MASTER.SCP są w niej szukane tylko wtedy, gdy
/// mają wejść na listę, a nie przy każdym pasującym znaku.
#[test]
fn a_large_history_is_asked_only_about_listed_stations() {
    let call = |i: usize| {
        let letter = |n: usize| char::from(b'A' + (n % 26) as u8);
        format!("K{}{}{}", letter(i), i % 10, letter(i / 26))
    };
    let history: std::collections::BTreeSet<String> = (0..6_000).step_by(2).map(call).collect();
    let mut index = CallIndex::default();
    for call in &history {
        index.add(call);
    }
    let mut scp = ScpEngine::new();
    (0..6_000).for_each(|i| scp.insert(&call(i)));
    let asked = std::cell::Cell::new(0);
    let known = Known {
        spots: HashSet::new(),
        history: &index,
        in_history: &|call| {
            asked.set(asked.get() + 1);
            history.contains(call)
        },
        in_log: &|_| false,
        scp: &scp,
    };
    for entry in ["K", "KA", "K?1", "KA1", "KA1B"] {
        asked.set(0);
        assert_ne!(suggest(entry, &known, 6, 4).len(), 0);
        assert!(asked.get() <= 100, "{entry}: {} questions", asked.get());
    }
}
