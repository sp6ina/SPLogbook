// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zbiór „kto mnie słyszy”: powtórzenia, limity, widok i podsumowanie.

use super::*;

const NOW: i64 = 1_798_166_880;

fn heard(source: HeardSource, receiver: &str, hz: u64, at: i64, snr_db: Option<i16>) -> Heard {
    Heard {
        receiver: receiver.to_string(),
        locator: (source == HeardSource::PskReporter).then(|| "IO91".to_string()),
        sender: "SP0TST".to_string(),
        frequency_hz: hz,
        at,
        mode: "CW".to_string(),
        snr_db,
        source,
    }
}

use HeardSource::{PskReporter, Rbn};

#[test]
fn v160_3a_a_repeated_report_changes_nothing_and_a_newer_one_replaces_it() {
    let mut set = HeardSet::default();
    let first = heard(PskReporter, "G0TST", 14_025_000, NOW - 100, Some(3));
    set.extend([first.clone(), first.clone()], NOW);
    assert_eq!((set.len(), set.version()), (1, 1));
    set.extend([first.clone()], NOW);
    let older = heard(PskReporter, "G0TST", 14_025_000, NOW - 200, Some(30));
    set.extend([older], NOW);
    assert_eq!((set.len(), set.version()), (1, 1));
    let newer = heard(PskReporter, "G0TST", 14_025_100, NOW - 50, None);
    set.extend([newer.clone()], NOW);
    assert_eq!(set.iter().collect::<Vec<_>>(), [&newer], "no old SNR kept");
}

/// Ten sam odbiorca w obu źródłach to dwa wpisy, każdy ze swoim SNR.
#[test]
fn v160_3a_the_two_sources_are_never_mixed() {
    let mut set = HeardSet::default();
    set.extend(
        [
            heard(PskReporter, "G0TST", 14_025_000, NOW, Some(-5)),
            heard(Rbn, "G0TST", 14_025_000, NOW - 5, Some(25)),
            heard(Rbn, "DL0TST", 14_025_000, NOW - 9, Some(10)),
            heard(PskReporter, "F0TST", 14_025_000, NOW - 9, Some(30)),
        ],
        NOW,
    );
    let rows = rows(&set, None, |_| String::new());
    let view = HeardView {
        column: HeardColumn::Snr,
        ..HeardView::default()
    };
    let listed: Vec<_> = view
        .select(&rows)
        .into_iter()
        .map(|i| (rows[i].heard.source, rows[i].heard.snr_db.unwrap()))
        .collect();
    assert_eq!(
        listed,
        [(PskReporter, 30), (PskReporter, -5), (Rbn, 25), (Rbn, 10)],
        "sorted within each source"
    );
    assert_eq!(summary(&rows)[0].receivers, 3, "one station, one receiver");
}

#[test]
fn v160_3a_the_set_is_limited_to_a_day_and_to_its_size() {
    let mut set = HeardSet::default();
    set.extend(
        [
            heard(Rbn, "OLD", 7_010_000, NOW - MAX_AGE_SECS - 1, None),
            heard(Rbn, "AHEAD", 7_010_000, NOW + 3600, None),
            heard(Rbn, "OK", 7_010_000, NOW - MAX_AGE_SECS, None),
        ],
        NOW,
    );
    assert_eq!(set.len(), 1);
    set.prune(NOW + 1);
    assert!(set.is_empty());
    let many = (0..3 * MAX_REPORTS).map(|n| {
        let at = NOW - 20_000 + i64::try_from(n).unwrap();
        heard(Rbn, &format!("K{n}"), 7_010_000, at, None)
    });
    set.extend(many, NOW);
    assert_eq!(set.len(), MAX_REPORTS);
    let oldest = set.iter().map(|report| report.at).min().unwrap();
    assert_eq!(oldest, NOW - 20_000 + 2 * 5000, "the newest stay");
    let same_second = (0..3 * MAX_REPORTS).map(|n| {
        let call = format!("W{n}");
        heard(Rbn, &call, 7_010_000, NOW, None)
    });
    set.extend(same_second, NOW);
    assert_eq!(set.len(), MAX_REPORTS);
}

/// Odległość wynika tylko z lokatora odbiorcy; nieznane wartości są zawsze na końcu.
#[test]
fn v160_3a_without_a_receiver_locator_there_is_no_distance() {
    let mut set = HeardSet::default();
    let mut far = heard(PskReporter, "VK0TST", 14_025_000, NOW - 1, None);
    far.locator = Some("QF22aa11bb".to_string());
    let mut odd = heard(PskReporter, "OH0TST", 14_025_000, NOW - 2, None);
    odd.locator = Some("KP2".to_string());
    set.extend(
        [
            far,
            odd,
            heard(PskReporter, "G0TST", 7_010_000, NOW - 3, None),
            heard(Rbn, "DL0TST", 14_025_000, NOW - 4, None),
            heard(Rbn, "XX0TST", 5_000, NOW - 5, None),
        ],
        NOW,
    );
    let station = locator_to_coordinates("JO81").ok();
    let country = |call: &str| match call {
        "XX0TST" => String::new(),
        other => other[..1].to_string(),
    };
    let rows = rows(&set, station, country);
    let order = |ascending| {
        let view = HeardView {
            column: HeardColumn::Distance,
            ascending,
            ..HeardView::default()
        };
        let picked = view.select(&rows);
        let calls = picked.into_iter().map(|i| rows[i].heard.receiver.as_str());
        calls.collect::<Vec<_>>()
    };
    assert_eq!(
        order(false),
        ["VK0TST", "G0TST", "OH0TST", "DL0TST", "XX0TST"]
    );
    assert_eq!(
        order(true),
        ["G0TST", "VK0TST", "OH0TST", "DL0TST", "XX0TST"]
    );
    let bands = summary(&rows);
    let names: Vec<_> = bands.iter().map(|band| band.band).collect();
    assert_eq!(names, ["40m", "20m"], "outside the bands is left out");
    assert_eq!((bands[1].receivers, bands[1].countries), (3, 3));
    let (call, km) = bands[1].farthest.clone().unwrap();
    assert_eq!(call, "VK0TST");
    assert!((15_000.0..17_000.0).contains(&km), "{km}");
    let without_station = super::rows(&set, None, country);
    assert!(without_station.iter().all(|row| row.distance_km.is_none()));
}

#[test]
fn v160_3a_the_view_filters_by_band_and_mode() {
    let mut set = HeardSet::default();
    let mut digital = heard(PskReporter, "G0TST", 14_074_000, NOW, None);
    digital.mode = "FT8".to_string();
    set.extend(
        [digital, heard(PskReporter, "G0TST", 7_010_000, NOW, None)],
        NOW,
    );
    let rows = rows(&set, None, |_| String::new());
    let count = |band: Option<&str>, mode: Option<&str>| {
        let view = HeardView {
            band: band.map(str::to_string),
            mode: mode.map(str::to_string),
            ..HeardView::default()
        };
        view.select(&rows).len()
    };
    assert_eq!(count(None, None), 2);
    assert_eq!(count(Some("20m"), None), 1);
    assert_eq!(count(None, Some("CW")), 1);
    assert_eq!(count(Some("20m"), Some("CW")), 0);
}
