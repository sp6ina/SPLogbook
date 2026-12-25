// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kwadraty czteroznakowe usłyszane przez WSJT-X / JTDX (`v1.6.0` #4, `4A`), pod warstwę mapy.
//! Wyłącznie z lokatorów odebranych w komunikatach; kraj z prefiksu nigdy nie tworzy kwadratu.

use crate::core::worked_squares::Square;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Najwięcej zapamiętanych stacji; najdawniej słyszane odpadają pierwsze.
pub const MAX_STATIONS: usize = 10_000;
/// Ile naraz odpada, żeby pełna pamięć nie była przeglądana przy każdym dekodzie.
const DROP_AT_ONCE: usize = MAX_STATIONS / 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heard {
    at: i64,
    best_snr: i32,
}

/// Kwadrat na mapie w wybranym czasie i na wybranym paśmie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardSquare {
    pub square: Square,
    /// Różne stacje, od ostatnio słyszanej.
    pub calls: Vec<String>,
    pub best_snr: i32,
}

/// Stacje według kwadratu, pasma i znaku.
#[derive(Debug, Clone, Default)]
pub struct HeardSquares {
    stations: HashMap<(Square, String, String), Heard>,
    version: u64,
}

impl HeardSquares {
    /// Rośnie z każdą zmianą, która może zmienić mapę.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.stations.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stations.is_empty()
    }

    pub fn clear(&mut self) {
        self.stations.clear();
        self.version += 1;
    }

    /// Dopisuje lokator odebrany w komunikacie; tekst, który nim nie jest, nic nie zmienia.
    pub fn add(&mut self, locator: &str, band: &str, call: &str, snr: i32, at: i64) {
        let Some(square) = Square::of(locator) else {
            return;
        };
        self.version += 1;
        let key = (square, band.to_ascii_lowercase(), call.to_ascii_uppercase());
        if let Some(known) = self.stations.get_mut(&key) {
            known.at = known.at.max(at);
            known.best_snr = known.best_snr.max(snr);
            return;
        }
        if self.stations.len() >= MAX_STATIONS {
            let mut ages: Vec<i64> = self.stations.values().map(|heard| heard.at).collect();
            let (_, limit, _) = ages.select_nth_unstable(DROP_AT_ONCE);
            let limit = *limit;
            let mut left = DROP_AT_ONCE;
            self.stations.retain(|_, heard| {
                let drop = left > 0 && heard.at <= limit;
                left -= usize::from(drop);
                !drop
            });
        }
        let best_snr = snr;
        self.stations.insert(key, Heard { at, best_snr });
    }

    /// Kwadraty słyszane nie dawniej niż od `since` na paśmie `band` (albo na każdym).
    #[must_use]
    pub fn since(&self, since: Option<i64>, band: Option<&str>) -> Vec<HeardSquare> {
        let mut found: BTreeMap<Square, (Vec<(i64, &str)>, i32)> = BTreeMap::new();
        for ((square, on, call), heard) in &self.stations {
            if since.is_some_and(|since| heard.at < since)
                || band.is_some_and(|band| !band.eq_ignore_ascii_case(on))
            {
                continue;
            }
            let entry = found.entry(*square).or_insert((Vec::new(), heard.best_snr));
            entry.1 = entry.1.max(heard.best_snr);
            entry.0.push((heard.at, call));
        }
        let squares = found.into_iter().map(|(square, (mut calls, best_snr))| {
            calls.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
            // Ta sama stacja na dwóch pasmach to jedna stacja.
            let mut seen = HashSet::new();
            calls.retain(|(_, call)| seen.insert(*call));
            HeardSquare {
                square,
                calls: calls.iter().map(|(_, call)| (*call).to_string()).collect(),
                best_snr,
            }
        });
        squares.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(name: &str) -> Square {
        Square::of(name).unwrap()
    }

    #[test]
    fn squares_come_only_from_received_locators() {
        let mut heard = HeardSquares::default();
        heard.add("JO90", "20m", "SP9ABC", -10, 100);
        for wrong in ["RR73", "", "73", "SP9ABC", "JO9", "-05"] {
            heard.add(wrong, "20m", "SP9ABC", -10, 100);
        }
        assert_eq!((heard.len(), heard.version()), (1, 1));
    }

    #[test]
    fn a_square_counts_different_stations_in_the_window() {
        let mut heard = HeardSquares::default();
        heard.add("JO90", "20m", "SP9ABC", -10, 100);
        heard.add("jo90aa", "20M", "sp9abc", -3, 200);
        heard.add("JO90", "40m", "SP9ABC", -20, 300);
        heard.add("JO90", "20m", "SP9XYZ", -15, 50);
        heard.add("PM95", "20m", "JA1XX", -18, 400);
        let all = heard.since(None, None);
        assert_eq!(all.len(), 2);
        let jo90 = all.iter().find(|s| s.square == square("JO90")).unwrap();
        assert_eq!(jo90.calls, ["SP9ABC", "SP9XYZ"], "newest first, once each");
        assert_eq!(jo90.best_snr, -3);
        let recent = heard.since(Some(100), Some("20m"));
        let calls: Vec<_> = recent.iter().map(|s| s.calls.len()).collect();
        assert_eq!(calls, [1, 1]);
        assert_eq!(heard.since(Some(250), Some("40m")).len(), 1);
        assert_eq!(heard.since(Some(500), None).len(), 0);
    }

    #[test]
    fn the_oldest_stations_leave_first() {
        let mut heard = HeardSquares::default();
        for n in 0..MAX_STATIONS as i64 + 10 {
            heard.add("JO90", "20m", &format!("SP{n}"), 0, n);
        }
        assert!(heard.len() <= MAX_STATIONS);
        let calls = &heard.since(None, None)[0].calls;
        assert_eq!(calls[0], format!("SP{}", MAX_STATIONS + 9));
        assert!(!calls.contains(&"SP0".to_string()));
    }
}
