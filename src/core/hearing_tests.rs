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
    let rows = rows(&set, None, |_| (String::new(), None));
    let view = HeardView {
        column: HeardColumn::Snr,
        ..HeardView::default()
    };
    let listed: Vec<_> = view
        .select(&rows, NOW)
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
        "XX0TST" => (String::new(), None),
        other => (other[..1].to_string(), None),
    };
    let rows = rows(&set, station, country);
    let order = |ascending| {
        let view = HeardView {
            column: HeardColumn::Distance,
            ascending,
            ..HeardView::default()
        };
        let picked = view.select(&rows, NOW);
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
    let rows = rows(&set, None, |_| (String::new(), None));
    let count = |band: Option<&str>, mode: Option<&str>| {
        let view = HeardView {
            band: band.map(str::to_string),
            mode: mode.map(str::to_string),
            ..HeardView::default()
        };
        view.select(&rows, NOW).len()
    };
    assert_eq!(count(None, None), 2);
    assert_eq!(count(Some("20m"), None), 1);
    assert_eq!(count(None, Some("CW")), 1);
    assert_eq!(count(Some("20m"), Some("CW")), 0);
}

fn approximate(call: &str) -> (String, Option<Coordinates>) {
    let place = |name: &str, lat, lon| (name.to_string(), Some(Coordinates::new(lat, lon)));
    match &call[..1] {
        "K" => place("United States", 37.6, -91.9),
        "J" => place("Japan", 36.4, 138.4),
        "G" => place("England", 52.8, -1.5),
        _ => (String::new(), None),
    }
}

/// Miejsce z prefiksu to przybliżenie: jest osobno oznaczone i nie zostaje „najdalszym”.
/// Odbiorca o nieznanym prefiksie jest na liście, ale nie na mapie, i program go liczy.
#[test]
fn v160_3b_a_place_from_the_prefix_is_approximate_and_never_the_farthest() {
    let mut set = HeardSet::default();
    let mut near = heard(PskReporter, "G0TST", 14_025_000, NOW - 9, None);
    near.locator = Some("IO91wm".to_string());
    let mut no_locator = heard(PskReporter, "JA0TST", 14_025_000, NOW - 8, None);
    no_locator.locator = None;
    let reports = [
        near,
        no_locator,
        heard(Rbn, "K0TST", 14_025_000, NOW - 7, None),
        heard(Rbn, "K1TST", 14_025_000, NOW - 6, None),
        heard(Rbn, "K1TST", 7_010_000, NOW - 5, None),
        heard(Rbn, "X0TST", 7_010_000, NOW - 4, None),
        heard(Rbn, "X0TST", 14_025_000, NOW - 3, None),
    ];
    set.extend(reports, NOW);
    let station = locator_to_coordinates("JO81").ok();
    let rows = rows(&set, station, approximate);
    let row = |call: &str| rows.iter().find(|row| row.heard.receiver == call).unwrap();
    assert!(!row("G0TST").is_approximate() && row("K0TST").is_approximate());
    assert!(row("JA0TST").distance_km.unwrap() > 8000.0);
    assert_eq!(row("JA0TST").exact_distance_km(), None);
    assert_eq!((row("X0TST").place, row("X0TST").distance_km), (None, None));

    let bands = summary(&rows);
    let farthest = |i: usize| bands[i].farthest.as_ref().map(|(call, _)| call.as_str());
    assert_eq!((bands[0].band, farthest(0)), ("40m", None));
    assert_eq!((bands[1].band, farthest(1)), ("20m", Some("G0TST")));

    let view = HeardView::default();
    let (marks, lost) = map::marks(&rows, &view.select(&rows, NOW));
    assert_eq!(lost, 1, "one receiver without a place, on two bands");
    let shown: Vec<_> = marks
        .iter()
        .map(|mark| (mark.source, mark.approximate, mark.band, mark.receivers))
        .collect();
    let expected = [
        (PskReporter, false, "20m", 1),
        (PskReporter, true, "20m", 1),
        (Rbn, true, "40m", 2),
    ];
    assert_eq!(shown, expected, "the newest is drawn last");
}

/// Osiem kierunków na pasmo: ilu różnych odbiorców, najdalszy z lokatorem i kiedy ostatnio.
#[test]
fn v160_3b_the_table_of_directions_counts_receivers_by_sector_and_band() {
    for (azimuth, sector) in [
        (0.0, 0),
        (22.4, 0),
        (22.5, 1),
        (90.0, 2),
        (337.4, 7),
        (337.5, 0),
        (360.0, 0),
        (-1.0, 0),
    ] {
        assert_eq!(map::sector_of(azimuth), sector, "{azimuth}");
    }
    let mut set = HeardSet::default();
    let psk = |call: &str, locator: &str, hz, at| {
        let mut report = heard(PskReporter, call, hz, at, None);
        report.locator = Some(locator.to_string());
        report
    };
    let mut again = psk("G0TST", "IO91", 14_074_000, NOW - 40);
    again.mode = "FT8".to_string();
    let reports = [
        psk("G0TST", "IO91", 14_025_000, NOW - 60),
        again,
        psk("G1TST", "IO81", 14_025_000, NOW - 90),
        psk("G1TST", "IO81", 7_010_000, NOW - 95),
        heard(Rbn, "K0TST", 14_025_000, NOW - 5, None),
        heard(Rbn, "X0TST", 14_025_000, NOW - 5, None),
        psk("G2TST", "IO91", 5_000, NOW),
    ];
    set.extend(reports, NOW);
    let station = locator_to_coordinates("JO81").ok();
    let rows = rows(&set, station, approximate);
    let table = map::directions(&rows);
    let cells: Vec<_> = table
        .iter()
        .map(|cell| (cell.sector, cell.band, cell.receivers, cell.last))
        .collect();
    let expected = [
        (6, "40m", 1, NOW - 95),
        (6, "20m", 2, NOW - 40),
        (7, "20m", 1, NOW - 5),
    ];
    assert_eq!(cells, expected);
    assert_eq!(table[1].farthest.as_ref().unwrap().0, "G1TST");
    assert_eq!(table[2].farthest, None, "only a skimmer by its prefix");
    assert_eq!(map::directions(&super::rows(&set, None, approximate)), []);
}

/// Okna czasu po cofnięciu zegara: zgłoszenia „z przyszłości” znikają i nie blokują nowych, a
/// zegar, który trochę się spieszy, nie wypycha zgłoszenia z najnowszego okna.
#[test]
fn v160_3b_a_moved_clock_does_not_break_the_time_windows() {
    let mut set = HeardSet::default();
    let report = |call: &str, at| heard(Rbn, call, 14_025_000, at, None);
    let reports = [
        report("AHEAD", NOW + 300),
        report("NEW", NOW - 60),
        report("HALF", NOW - 1800),
        report("OLD", NOW - 7200),
    ];
    set.extend(reports, NOW);
    let count = |set: &HeardSet, window, now| {
        let rows = rows(set, None, |_| (String::new(), None));
        let view = HeardView {
            window,
            ..HeardView::default()
        };
        view.select(&rows, now).len()
    };
    let counts = HeardWindow::ALL.map(|window| count(&set, window, NOW));
    assert_eq!(counts, [2, 3, 4]);

    let back = NOW - 6 * 3600;
    set.prune(back);
    assert!(set.is_empty(), "nothing from the future");
    set.extend([report("NEW", back - 5)], back);
    assert_eq!(count(&set, HeardWindow::Quarter, back), 1);
}
