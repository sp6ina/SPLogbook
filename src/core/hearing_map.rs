// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Mapa słyszalności (`v1.6.0` #3, `3B`): znaki odbiorców na mapie i tabela kierunków. Miejsce
//! z lokatora jest dokładne, a z prefiksu znaku tylko przybliżone (środek kraju).

use super::{HeardRow, HeardSource, band_order};
use crate::core::geo::Coordinates;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Sektory azymutu: N, NE, E, SE, S, SW, W, NW.
pub const SECTORS: usize = 8;
pub const SECTOR_NAMES: [&str; SECTORS] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
/// Szerokość sektora w stopniach.
pub const SECTOR_DEG: f64 = 45.0;

/// Sektor azymutu; granica należy do następnego sektora.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn sector_of(azimuth_deg: f64) -> usize {
    let turn = (azimuth_deg + SECTOR_DEG / 2.0).rem_euclid(360.0);
    ((turn / SECTOR_DEG) as usize).min(SECTORS - 1)
}

/// Środek sektora w stopniach.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn sector_azimuth(sector: usize) -> f64 {
    sector as f64 * SECTOR_DEG
}

/// Jeden kierunek na jednym paśmie.
#[derive(Debug, Clone, PartialEq)]
pub struct Direction {
    pub sector: usize,
    pub band: &'static str,
    /// Różni odbiorcy, z obu źródeł razem.
    pub receivers: usize,
    /// Najdalszy odbiorca z lokatorem; miejsce przybliżone się nie liczy.
    pub farthest: Option<(String, f64)>,
    pub last: i64,
}

/// Tabela kierunków, w kolejności sektorów i pasm.
#[must_use]
pub fn directions<'a>(rows: impl IntoIterator<Item = &'a HeardRow>) -> Vec<Direction> {
    #[derive(Default)]
    struct Cell<'a> {
        receivers: HashSet<&'a str>,
        farthest: Option<(&'a str, f64)>,
        last: i64,
    }
    let mut cells: BTreeMap<(usize, usize, &'static str), Cell<'a>> = BTreeMap::new();
    for row in rows {
        let Some(azimuth) = row.azimuth_deg.filter(|_| !row.band.is_empty()) else {
            continue;
        };
        let key = (sector_of(azimuth), band_order(row.band), row.band);
        let cell = cells.entry(key).or_default();
        cell.receivers.insert(&row.heard.receiver);
        cell.last = cell.last.max(row.heard.at);
        if let Some(km) = row.exact_distance_km()
            && cell.farthest.is_none_or(|(_, farthest)| km > farthest)
        {
            cell.farthest = Some((&row.heard.receiver, km));
        }
    }
    let direction = |((sector, _, band), cell): ((usize, usize, &'static str), Cell<'a>)| {
        let farthest = cell.farthest.map(|(call, km)| (call.to_string(), km));
        Direction {
            sector,
            band,
            receivers: cell.receivers.len(),
            farthest,
            last: cell.last,
        }
    };
    cells.into_iter().map(direction).collect()
}

/// Jeden znak na mapie: odbiorcy z tego samego źródła i miejsca (np. wszystkie skimmery RBN
/// jednego kraju).
#[derive(Debug, Clone, PartialEq)]
pub struct HeardMark {
    pub at: Coordinates,
    pub source: HeardSource,
    /// Miejsce z prefiksu znaku, a nie z lokatora.
    pub approximate: bool,
    /// Pasmo najświeższego zgłoszenia.
    pub band: &'static str,
    /// Różni odbiorcy.
    pub receivers: usize,
    /// Numery wierszy, od najświeższego.
    pub rows: Vec<usize>,
}

/// Znaki na mapę z wybranych wierszy, najświeższe na końcu (rysowane na wierzchu), i liczba
/// odbiorców, których miejsca program nie zna.
#[must_use]
pub fn marks(rows: &[HeardRow], picked: &[usize]) -> (Vec<HeardMark>, usize) {
    let mut newest_first: Vec<usize> = picked.to_vec();
    newest_first.sort_by(|&a, &b| {
        let key = |i: usize| (&rows[i].heard.receiver, rows[i].band);
        (rows[b].heard.at.cmp(&rows[a].heard.at)).then_with(|| key(a).cmp(&key(b)))
    });
    let mut marks: Vec<HeardMark> = Vec::new();
    let mut known: HashMap<(HeardSource, bool, u64, u64), usize> = HashMap::new();
    let mut lost: HashSet<&str> = HashSet::new();
    for index in newest_first {
        let row = &rows[index];
        let Some(place) = row.place else {
            lost.insert(&row.heard.receiver);
            continue;
        };
        let (lat, lon) = (place.at.latitude.to_bits(), place.at.longitude.to_bits());
        let key = (row.heard.source, place.approximate, lat, lon);
        let mark = *known.entry(key).or_insert_with(|| {
            marks.push(HeardMark {
                at: place.at,
                source: row.heard.source,
                approximate: place.approximate,
                band: row.band,
                receivers: 0,
                rows: Vec::new(),
            });
            marks.len() - 1
        });
        marks[mark].rows.push(index);
    }
    for mark in &mut marks {
        let calls = mark.rows.iter().map(|&i| rows[i].heard.receiver.as_str());
        mark.receivers = calls.collect::<HashSet<_>>().len();
    }
    marks.reverse();
    (marks, lost.len())
}
