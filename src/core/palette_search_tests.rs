// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

const NAMES: [(&str, &str); 9] = [
    ("Nowe QSO", "new qso clear form"),
    ("Odśwież dziennik", "refresh reload log"),
    ("Zmień dziennik", "journal switch"),
    ("Dziennik łączności", "logbook table log"),
    ("Statystyki", "statistics stats charts"),
    ("Mapa świata", "world map"),
    ("Eksport ADIF", "export adif adi"),
    ("⚙ Eksport ADX", "export adx xml"),
    ("Dziennik", "book"),
];

fn found(query: &str) -> Vec<&'static str> {
    rank(&Query::new(query), NAMES.into_iter())
        .into_iter()
        .map(|(index, _)| NAMES[index].0)
        .collect()
}

fn first(query: &str) -> (&'static str, Match) {
    let (index, best) = rank(&Query::new(query), NAMES.into_iter())
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("nic dla {query}"));
    (NAMES[index].0, best)
}

/// Zaznaczone znaki nazwy.
fn marked(query: &str) -> String {
    let (name, best) = first(query);
    let chars: Vec<char> = name.chars().collect();
    best.marked.iter().map(|index| chars[*index]).collect()
}

#[test]
fn v160_2b_search_ignores_diacritics_and_forgives_a_typo() {
    for query in [
        "odswiez",
        "ODŚWIEŻ",
        "odświerz",
        "odwsiez",
        "odsiez",
        "odswieez",
    ] {
        assert_eq!(first(query).0, "Odśwież dziennik", "{query}");
    }
    assert_eq!(first("odswiez").1.fit, Fit::Start);
    assert_eq!(first("odwsiez").1.fit, Fit::Typo);
    assert_eq!(
        first("statistisc").0,
        "Statystyki",
        "a keyword of another language"
    );
    assert_eq!(marked("odswiez"), "Odśwież");
    assert_eq!(marked("swiata"), "świata");
}

#[test]
fn v160_2b_the_exact_name_is_always_first() {
    assert_eq!(first("dziennik").0, "Dziennik");
    assert_eq!(first("dziennik").1.fit, Fit::Exact);
    let all = found("dziennik");
    assert_eq!(
        all,
        [
            "Dziennik",
            "Dziennik łączności",
            "Odśwież dziennik",
            "Zmień dziennik"
        ]
    );
    assert_eq!(
        first("eksport adx").1.fit,
        Fit::Exact,
        "the icon is not a name"
    );
}

#[test]
fn v160_2b_word_starts_initials_and_scattered_letters_match() {
    assert_eq!(first("dzi zm"), first("zm dzi"));
    assert_eq!(first("zm dzi").0, "Zmień dziennik");
    assert_eq!(marked("dzi zm"), "Zmdzi");
    assert_eq!(first("zd").1.fit, Fit::Initials);
    assert_eq!(marked("zd"), "Zd");
    assert_eq!(first("mpsw").1.fit, Fit::Scattered);
    assert_eq!(marked("mpsw"), "Mpśw");
    assert_eq!(first("charts").1.fit, Fit::Keyword);
    assert_eq!(first("charts").1.marked, [] as [usize; 0]);
}

#[test]
fn v160_2b_noise_does_not_match() {
    for query in ["", "   ", "qqq", "zzzzzz", "xyz", "qx"] {
        assert_eq!(found(query), [] as [&str; 0], "{query:?}");
    }
}

/// Kolejność nie zależy od niczego poza zapytaniem i listą.
#[test]
fn v160_2b_the_order_is_stable() {
    let names = ["Okno A", "Okno B", "Okno C"].map(|name| (name, ""));
    for _ in 0..3 {
        let order: Vec<usize> = rank(&Query::new("okno"), names.into_iter())
            .into_iter()
            .map(|(index, _)| index)
            .collect();
        assert_eq!(order, [0, 1, 2]);
    }
}

/// Dowolny tekst jest bezpieczny, a zaznaczenie mieści się w nazwie.
#[test]
fn v160_2b_any_text_is_safe() {
    let alphabet: Vec<char> = "aAąłŻ ßİ1🎉-é\u{301}ёЖ".chars().collect();
    let mut seed = 0x2b_u64;
    let mut text = |length: u64| -> String {
        (0..length)
            .map(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                alphabet[(seed >> 33) as usize % alphabet.len()]
            })
            .collect()
    };
    for round in 0..4000_u64 {
        let (query, name, keywords) = (text(round % 9), text(round % 23), text(round % 7));
        if let Some(best) = Query::new(&query).find(&name, &keywords) {
            let length = name.chars().count();
            assert!(best.marked.is_sorted(), "{query:?} {name:?}");
            assert!(best.marked.iter().all(|index| *index < length));
        }
    }
}
