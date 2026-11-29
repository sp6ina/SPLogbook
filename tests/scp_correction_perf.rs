// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//
// Audit item F-01 — speed of callsign corrections from MASTER.SCP.
//
// Own test binary on purpose: cargo runs test binaries one after another, so the timing is
// not distorted by the ~2700 library tests that run in parallel threads. The calls are
// synthetic (deterministic generator); no MASTER.SCP file, no network, no database.

use splogbook::core::scp::ScpEngine;
use std::time::{Duration, Instant};

/// Deterministyczny generator (xorshift64*).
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
    "RA", "UR", "K", "W", "N", "AA", "VE", "JA", "VK", "ZL", "PY", "LU", "OH", "SM", "LA", "OZ",
    "ON", "PA", "HB9", "OE", "S5", "9A", "YU", "E7",
];
const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";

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

/// F-01: korekta znaku w bazie 65 000 znaków trwa poniżej 2 ms — najlepszy z 20 przebiegów
/// każdego zapytania, także w buildzie testowym bez optymalizacji (dawne pełne przeszukanie
/// z kopią listy znaków trwało w tym buildzie 105–240 ms na zapytanie).
#[test]
fn f01_corrections_over_65k_calls_take_under_2_ms() {
    let engine = synthetic_master_scp(65_000);
    assert_eq!(engine.len(), 65_000);
    let queries = [
        "SP6INB", "DL1AB", "K1TTX", "HB9XYZ", "SQ9QQQ", "OK1AAAA", "W1A", "EA8XYZ/P",
    ];
    let mut timings = Vec::new();
    for query in queries {
        let mut best = Duration::MAX;
        for _ in 0..20 {
            let started = Instant::now();
            let result = engine.suggest_corrections(query, 2, 4);
            best = best.min(started.elapsed());
            assert!(result.len() <= 4);
        }
        timings.push((query, best));
    }
    let worst = timings.iter().map(|(_, t)| *t).max().unwrap_or_default();
    assert!(
        worst < Duration::from_millis(2),
        "slowest query {worst:?}; all: {timings:?}"
    );
}
