// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Siatka „zrobione” przy polu znaku (`v1.6.0`, Bramka `#2`): pasmo × klasa emisji dla stacji i
//! dla jej kraju, a w zawodach także status na każdym paśmie.

use crate::core::awards::views::{MODE_CLASSES, SlotStatus, band_position, mode_class};
use crate::core::awards::{Confirmations, Counters, Sponsor};
use crate::core::bandplan::AMATEUR_BANDS;
use crate::core::contest_spot::ContestNeed;
use crate::core::qso::QsoRecord;
use crate::core::spot_need::NeedSnapshot;

/// Pasma pokazywane zawsze; pozostałe tylko wtedy, gdy coś na nich zrobiono.
const USUAL_BANDS: [&str; 10] = [
    "160m", "80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m",
];

/// Łączności ze stacją na jednym paśmie jedną klasą emisji.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StationCell {
    pub status: SlotStatus,
    /// Data ostatniej, `YYYYMMDD`.
    pub last: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BandRow {
    pub band: String,
    pub station: [StationCell; MODE_CLASSES],
    /// `None`, gdy kraj jest nieznany albo dziennik się wczytuje.
    pub country: Option<[SlotStatus; MODE_CLASSES]>,
    /// Status stacji na tym paśmie w trwających zawodach.
    pub contest: Option<ContestNeed>,
}

/// Ostatnia łączność ze stacją.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastQso {
    pub date: String,
    pub band: String,
    pub mode: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkedGrid {
    pub rows: Vec<BandRow>,
    /// Wiersz i klasa emisji z pola wpisu.
    pub current: Option<(usize, usize)>,
    pub last: Option<LastQso>,
}

/// Dane, z których powstaje siatka.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// Wszystkie QSO ze stacją.
    pub qsos: &'a [QsoRecord],
    /// Kraj stacji i liczniki dziennika; `None`, gdy kraj jest nieznany albo dziennik się
    /// wczytuje.
    pub country: Option<(u32, &'a NeedSnapshot)>,
    pub sponsor: Sponsor,
    pub band: &'a str,
    pub mode: &'a str,
    /// Pasma trwających zawodów; puste poza zawodami.
    pub contest_bands: &'a [String],
}

impl WorkedGrid {
    /// `contest` ocenia stację na paśmie w trwających zawodach.
    #[must_use]
    pub fn build(facts: &Facts<'_>, contest: impl Fn(&str) -> Option<ContestNeed>) -> Self {
        let class = mode_class(facts.mode);
        let country = |band: &str| {
            facts
                .country
                .map(|(dxcc, snapshot)| snapshot.country_on_band(dxcc, band, facts.sponsor))
        };
        let usual = |band: &str| {
            if facts.contest_bands.is_empty() {
                band_position(&USUAL_BANDS, band).is_some()
            } else {
                facts
                    .contest_bands
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(band))
            }
        };
        let mut rows: Vec<BandRow> = Vec::new();
        for band in AMATEUR_BANDS.iter().map(|band| band.name) {
            let station = station_on_band(facts.qsos, band, facts.sponsor);
            let country = country(band);
            let worked = station.iter().map(|cell| cell.status);
            let worked = worked.chain(country.into_iter().flatten());
            let worked = worked
                .into_iter()
                .any(|status| status != SlotStatus::Needed);
            if usual(band) || worked || band.eq_ignore_ascii_case(facts.band) {
                rows.push(BandRow {
                    band: band.to_string(),
                    station,
                    country,
                    contest: contest(band),
                });
            }
        }
        let row = rows
            .iter()
            .position(|row| row.band.eq_ignore_ascii_case(facts.band));
        Self {
            current: row.map(|row| (row, class)),
            last: facts
                .qsos
                .iter()
                .max_by_key(|q| moment(q))
                .map(|q| LastQso {
                    date: q.qso_date.replace('-', ""),
                    band: q.band.clone(),
                    mode: q.mode.clone(),
                }),
            rows,
        }
    }
}

fn moment(q: &QsoRecord) -> (String, String) {
    (q.qso_date.replace('-', ""), q.time_on.replace(':', ""))
}

fn station_on_band(
    qsos: &[QsoRecord],
    band: &str,
    sponsor: Sponsor,
) -> [StationCell; MODE_CLASSES] {
    let mut cells: [(Counters, String); MODE_CLASSES] = Default::default();
    for q in qsos
        .iter()
        .filter(|q| q.band.trim().eq_ignore_ascii_case(band))
    {
        let (counters, last) = &mut cells[mode_class(&q.mode)];
        counters.step(Confirmations::of(q), 1);
        *last = std::mem::take(last).max(moment(q).0);
    }
    cells.map(|(counters, last)| StationCell {
        status: SlotStatus::of(&counters, sponsor),
        last,
    })
}

#[cfg(test)]
#[path = "worked_grid_tests.rs"]
mod tests;
