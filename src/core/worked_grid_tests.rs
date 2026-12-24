// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::database::LogDatabase;
use crate::core::spot_need::{NeedRules, SpotFacts, SpotNeed, assess};
use SlotStatus::{Confirmed as C, Needed as N, Worked as W};

fn qso(date: &str, band: &str, mode: &str, lotw: &str) -> QsoRecord {
    let mut q = QsoRecord::new("SP6ABC", band, mode);
    q.qso_date = date.to_string();
    q.time_on = "1200".to_string();
    q.dxcc = Some(269);
    q.journal_id = Some("DEFAULT".to_string());
    q.lotw_qsl_rcvd = lotw.to_string();
    q
}

fn snapshot(qsos: &[QsoRecord]) -> NeedSnapshot {
    let db = LogDatabase::open_in_memory().unwrap();
    db.batch_insert_qsos(qsos).unwrap();
    db.need_snapshot("DEFAULT", &|| false).unwrap().unwrap().1
}

fn facts<'a>(qsos: &'a [QsoRecord], country: &'a NeedSnapshot) -> Facts<'a> {
    Facts {
        qsos,
        country: Some((269, country)),
        sponsor: Sponsor::ArrlCq,
        band: "20m",
        mode: "CW",
        contest_bands: &[],
    }
}

fn row<'a>(grid: &'a WorkedGrid, band: &str) -> &'a BandRow {
    grid.rows.iter().find(|row| row.band == band).expect(band)
}

fn station(grid: &WorkedGrid, band: &str) -> [SlotStatus; MODE_CLASSES] {
    row(grid, band).station.clone().map(|cell| cell.status)
}

#[test]
fn the_grid_shows_the_station_and_its_country() {
    let own = [
        qso("20250101", "20m", "CW", "Y"),
        qso("20260301", "20m", "CW", "N"),
        qso("20251111", "40m", "USB", "N"),
        qso("20240101", "20m", "FT4", "N"),
    ];
    let others = [
        qso("20200101", "15m", "RTTY", "Y"),
        qso("20200101", "20m", "SSB", "N"),
    ];
    let country = snapshot(&[own.as_slice(), &others].concat());
    let grid = WorkedGrid::build(&facts(&own, &country), |_| None);
    let bands: Vec<&str> = grid.rows.iter().map(|row| row.band.as_str()).collect();
    assert_eq!(bands, USUAL_BANDS);
    assert_eq!(station(&grid, "20m"), [C, N, W]);
    assert_eq!(row(&grid, "20m").country, Some([C, W, W]));
    assert_eq!(station(&grid, "40m"), [N, W, N]);
    assert_eq!(station(&grid, "15m"), [N, N, N]);
    assert_eq!(row(&grid, "15m").country, Some([N, N, C]));
    // Data ostatniej łączności, także gdy potwierdzona jest starsza.
    assert_eq!(row(&grid, "20m").station[0].last, "20260301");
    assert_eq!(row(&grid, "20m").station[1].last, "");
    let last = grid.last.unwrap();
    assert_eq!(
        (last.date.as_str(), last.band.as_str(), last.mode.as_str()),
        ("20260301", "20m", "CW")
    );
    assert_eq!(grid.current, Some((4, 0)));
}

#[test]
fn the_chosen_confirmation_decides() {
    let mut own = [qso("20250101", "20m", "CW", "N")];
    own[0].eqsl_qsl_rcvd = "Y".to_string();
    let country = snapshot(&own);
    for (sponsor, status) in [
        (Sponsor::ArrlCq, W),
        (Sponsor::Lotw, W),
        (Sponsor::Paper, W),
        (Sponsor::Any, C),
    ] {
        let facts = Facts {
            sponsor,
            ..facts(&own, &country)
        };
        let grid = WorkedGrid::build(&facts, |_| None);
        assert_eq!(station(&grid, "20m")[0], status, "{sponsor:?}");
        assert_eq!(row(&grid, "20m").country.unwrap()[0], status, "{sponsor:?}");
    }
}

/// Komórka kraju to ten sam stan, według którego oceniany jest spot.
#[test]
fn the_country_agrees_with_the_spot_mark() {
    let own = [
        qso("20250101", "20m", "CW", "Y"),
        qso("20250101", "40m", "SSB", "N"),
    ];
    let country = snapshot(&own);
    let grid = WorkedGrid::build(&facts(&own, &country), |_| None);
    for row in &grid.rows {
        for (class, mode) in ["CW", "SSB", "FT8"].into_iter().enumerate() {
            let spot = SpotFacts {
                call: "SP1XYZ",
                dxcc: Some(269),
                band: &row.band,
                mode: Some(mode),
            };
            let assessment = assess(Some(&country), &spot, &NeedRules::default());
            assert_ne!(assessment.need, SpotNeed::Atno);
            assert_eq!(
                assessment.reason.unwrap().slot,
                Some(row.country.unwrap()[class]),
                "{row:?}"
            );
        }
    }
}

#[test]
fn unusual_bands_appear_only_when_needed() {
    let own = [qso("20250101", "60m", "CW", "N")];
    let country = snapshot(&own);
    let has = |grid: &WorkedGrid, band: &str| grid.rows.iter().any(|row| row.band == band);
    let grid = WorkedGrid::build(&facts(&own, &country), |_| None);
    assert!(has(&grid, "60m") && !has(&grid, "2m"));
    let grid = WorkedGrid::build(
        &Facts {
            band: "2m",
            ..facts(&[], &country)
        },
        |_| None,
    );
    assert!(has(&grid, "60m") && has(&grid, "2m"));
    assert_eq!(grid.last, None);
}

#[test]
fn a_contest_shows_its_own_bands_and_statuses() {
    let country = snapshot(&[]);
    let contest_bands = ["40m".to_string(), "20m".to_string()];
    let facts = Facts {
        contest_bands: &contest_bands,
        country: None,
        ..facts(&[], &country)
    };
    let grid = WorkedGrid::build(&facts, |band| {
        Some(if band == "20m" {
            ContestNeed::Dupe
        } else {
            ContestNeed::Mult
        })
    });
    assert!(grid.rows.iter().all(|row| row.country.is_none()));
    let shown: Vec<_> = grid
        .rows
        .iter()
        .map(|r| (r.band.as_str(), r.contest))
        .collect();
    assert_eq!(
        shown,
        [
            ("40m", Some(ContestNeed::Mult)),
            ("20m", Some(ContestNeed::Dupe))
        ]
    );
    // Pasmo spoza listy: nie ma bieżącej komórki tylko wtedy, gdy pasmo jest nieznane.
    let grid = WorkedGrid::build(
        &Facts {
            band: "OTHER",
            ..facts
        },
        |_| None,
    );
    assert_eq!(grid.current, None);
}
