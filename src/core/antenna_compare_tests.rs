// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Statystyka porównania anten na danych o znanym wyniku.

use super::*;
use HeardSource::{PskReporter, Rbn};

const START: i64 = 1_798_160_000;
const SLOT: i64 = 600;

fn report(source: HeardSource, receiver: &str, at: i64, snr: i16) -> Heard {
    Heard {
        receiver: receiver.to_string(),
        locator: None,
        sender: "SP0TST".to_string(),
        frequency_hz: 14_025_000,
        at,
        mode: "CW".to_string(),
        snr_db: Some(snr),
        source,
    }
}

/// A-B-A-B co 10 minut.
fn switching(times: i64) -> Timeline {
    let mut timeline = Timeline::default();
    for i in 0..times {
        let state = if i % 2 == 0 { "A" } else { "B" };
        timeline.switch(START + i * SLOT, Some(state.to_string()));
    }
    timeline
}

/// Zgłoszenia w środku każdego odcinka; `b_minus_a` to prawdziwa różnica.
fn reports_of(source: HeardSource, receiver: &str, slots: i64, b_minus_a: i16) -> Vec<Heard> {
    (0..slots)
        .map(|i| {
            let snr = 10 + if i % 2 == 0 { 0 } else { b_minus_a };
            report(source, receiver, START + i * SLOT + 300, snr)
        })
        .collect()
}

fn compared(reports: &[Heard], timeline: &Timeline) -> Comparison {
    compare(reports, timeline, ("A", "B"), 15 * 60, |_| None)
}

fn call(i: usize) -> String {
    format!("K{i}TST")
}

#[test]
fn v160_3b_no_difference_is_no_difference() {
    let reports: Vec<Heard> = (0..12)
        .flat_map(|i| reports_of(Rbn, &call(i), 4, 0))
        .collect();
    let result = compared(&reports, &switching(4));
    let band = &result.bands[0];
    assert_eq!((band.band, band.source), ("20m", Rbn));
    assert_eq!((band.receivers, band.pairs), (12, 24));
    assert_eq!((band.median_db, band.middle_db), (0.0, (0.0, 0.0)));
    assert_eq!((band.better_a, band.better_b, band.equal), (0, 0, 12));
    assert_eq!(band.verdict, Verdict::TooFewData, "nobody saw a difference");

    // Rozrzut wokół zera: połowa słyszy lepiej A, połowa B.
    let reports: Vec<Heard> = (0..12)
        .flat_map(|i| reports_of(Rbn, &call(i), 4, if i % 2 == 0 { 3 } else { -3 }))
        .collect();
    let band = &compared(&reports, &switching(4)).bands[0];
    assert_eq!((band.median_db, band.middle_db), (0.0, (-3.0, 3.0)));
    assert_eq!(band.verdict, Verdict::NoClearDifference);
    assert_eq!(band.p_value, 1.0);
}

#[test]
fn v160_3b_a_constant_six_db_is_found_in_either_direction() {
    for (difference, verdict) in [(6, Verdict::BetterB), (-6, Verdict::BetterA)] {
        let reports: Vec<Heard> = (0..8)
            .flat_map(|i| reports_of(PskReporter, &call(i), 4, difference))
            .collect();
        let band = &compared(&reports, &switching(4)).bands[0];
        assert_eq!(band.median_db, f64::from(difference));
        assert_eq!(band.verdict, verdict);
        assert!((band.p_value - 2.0 / 256.0).abs() < 1e-12);
    }
}

/// Najpierw mediana u odbiorcy: jeden pracowity skimmer z odwrotnym wynikiem to jeden głos.
#[test]
fn v160_3b_one_busy_receiver_does_not_decide() {
    let mut reports: Vec<Heard> = (0..9)
        .flat_map(|i| reports_of(Rbn, &call(i), 2, 6))
        .collect();
    let mut timeline = switching(2);
    for i in 2..60 {
        let state = if i % 2 == 0 { "A" } else { "B" };
        timeline.switch(START + i * SLOT, Some(state.to_string()));
    }
    for i in 0..60 {
        let snr = if i % 2 == 0 { 40 } else { 10 };
        reports.push(report(Rbn, "BUSY", START + i * SLOT + 200, snr));
        reports.push(report(Rbn, "BUSY", START + i * SLOT + 400, snr));
    }
    let band = &compared(&reports, &timeline).bands[0];
    assert!(band.pairs > 60, "{}", band.pairs);
    assert_eq!((band.receivers, band.better_a, band.better_b), (10, 1, 9));
    assert_eq!(band.median_db, 6.0);
    assert_eq!(band.verdict, Verdict::BetterB);
}

#[test]
fn v160_3b_too_few_receivers_give_no_verdict() {
    let of = |receivers: usize| {
        let reports: Vec<Heard> = (0..receivers)
            .flat_map(|i| reports_of(Rbn, &call(i), 6, 20))
            .collect();
        compared(&reports, &switching(6)).bands[0].verdict
    };
    assert_eq!(of(5), Verdict::TooFewData, "however large the difference");
    assert_eq!(of(6), Verdict::BetterB);
    assert_eq!(compared(&[], &switching(4)), Comparison::default());
}

/// Zgłoszenie bliżej przełączenia niż dokładność czasu źródła jest pominięte i policzone.
#[test]
fn v160_3b_reports_close_to_a_switch_are_left_out_and_counted() {
    let timeline = switching(2);
    let switch = START + SLOT;
    for (source, mode, error) in [
        (Rbn, "CW", 90),
        (PskReporter, "FT8", 30),
        (PskReporter, "wspr", 120),
        (PskReporter, "FST4W", 300),
    ] {
        assert_eq!(time_error_secs(source, mode), error);
        let at = |at: i64| {
            let mut report = report(source, "K1TST", at, 5);
            report.mode = mode.to_string();
            report
        };
        for (reports, pairs, skipped) in [
            ([at(switch - error), at(switch + error)], 1, 0),
            ([at(switch - error + 1), at(switch + error)], 0, 1),
            ([at(switch - error), at(switch + error - 1)], 0, 1),
            ([at(switch - 1), at(switch)], 0, 2),
        ] {
            let result = compared(&reports, &timeline);
            let found: usize = result.bands.iter().map(|band| band.pairs).sum();
            assert_eq!((found, result.near_switch), (pairs, skipped), "{mode}");
        }
        // Przed pierwszym wyborem stanu program nie wie, na czym nadawano.
        let result = compared(&[at(START - 500)], &timeline);
        assert_eq!((result.near_switch, result.unpaired), (0, 0));
    }
}

/// SNR obu źródeł nigdy nie tworzy pary ani wspólnego wyniku.
#[test]
fn v160_3b_two_sources_are_compared_separately() {
    let mut reports = Vec::new();
    for i in 0..7 {
        reports.extend(reports_of(PskReporter, &call(i), 2, 4));
        reports.extend(reports_of(Rbn, &call(i), 2, -8));
    }
    // Tylko A w jednym źródle i tylko B w drugim: to nie jest para.
    reports.push(report(PskReporter, "ALONE", START + 300, 0));
    reports.push(report(Rbn, "ALONE", START + SLOT + 300, 30));
    let result = compared(&reports, &switching(2));
    let bands: Vec<_> = (result.bands.iter())
        .map(|band| (band.source, band.receivers, band.median_db, band.verdict))
        .collect();
    let expected = [
        (PskReporter, 7, 4.0, Verdict::BetterB),
        (Rbn, 7, -8.0, Verdict::BetterA),
    ];
    assert_eq!(bands, expected);
    assert_eq!(result.unpaired, 2);
}

/// Najbliższe w czasie, każde zgłoszenie raz, najwyżej `pair_secs`, bez wpływu kolejności.
#[test]
fn v160_3b_pairs_are_the_nearest_in_time_whatever_the_order_of_data() {
    let timeline = switching(4);
    let mut reports = vec![
        report(Rbn, "K1TST", START + 100, 1),
        report(Rbn, "K1TST", START + 500, 2),
        report(Rbn, "K1TST", START + SLOT + 100, 12),
        report(Rbn, "K1TST", START + SLOT + 300, 14),
        report(Rbn, "K1TST", START + 2 * SLOT + 300, 3),
    ];
    let mut other = report(Rbn, "K1TST", START + SLOT + 110, 99);
    other.mode = "RTTY".to_string();
    reports.push(other.clone());
    other.mode = "CW".to_string();
    other.sender = "SP0TST/P".to_string();
    reports.push(other.clone());
    other.sender = "SP0TST".to_string();
    other.frequency_hz = 7_010_000;
    reports.push(other);
    let expected = compared(&reports, &timeline);
    let band = &expected.bands[0];
    // 500↔700 (10 dB), 900↔1500 (11 dB); pierwsze zostaje bez pary.
    assert_eq!((band.pairs, band.median_db), (2, 10.5));
    assert_eq!(expected.unpaired, 4);
    for turn in 1..reports.len() {
        reports.rotate_left(turn);
        reports.swap(0, 3);
        assert_eq!(compared(&reports, &timeline), expected);
    }
    let close = compare(&reports, &timeline, ("A", "B"), 200, |_| None);
    assert_eq!(close.bands[0].pairs, 1);
    let mut silent = reports.clone();
    for report in &mut silent {
        report.snr_db = None;
    }
    let silent = compared(&silent, &timeline);
    assert_eq!((silent.bands.len(), silent.without_snr), (0, 8));
}

#[test]
fn v160_3b_the_result_is_split_into_directions() {
    let mut reports = Vec::new();
    for i in 0..4 {
        reports.extend(reports_of(Rbn, &call(i), 2, if i < 2 { 6 } else { -2 }));
    }
    let azimuth = |heard: &Heard| match heard.receiver.as_str() {
        "K0TST" | "K1TST" => Some(300.0),
        "K2TST" => Some(91.0),
        _ => None,
    };
    let result = compare(&reports, &switching(2), ("A", "B"), 900, azimuth);
    let sectors = &result.bands[0].sectors;
    let sector = |receivers, median_db| {
        Some(SectorResult {
            receivers,
            median_db,
        })
    };
    assert_eq!((sectors[7], sectors[2]), (sector(2, 6.0), sector(1, -2.0)));
    assert_eq!(sectors.iter().flatten().count(), 2);
}

/// Wartości z tablic rozkładu dwumianowego i bardzo duża liczba odbiorców.
#[test]
fn v160_3b_the_sign_test_is_exact() {
    for (minus, plus, p) in [
        (0, 0, 1.0),
        (0, 5, 0.0625),
        (0, 6, 0.03125),
        (1, 7, 0.070_312_5),
        (8, 1, 0.039_062_5),
        (5, 15, 0.041_389_465),
        (10, 10, 1.0),
    ] {
        let found = sign_test(minus, plus);
        assert!((found - p).abs() < 1e-8, "{minus}:{plus} {found}");
    }
    let many = sign_test(2000, 3000);
    assert!(many.is_finite() && many < 1e-6, "{many}");
}

#[test]
fn v160_3b_the_history_keeps_repeats_and_has_limits() {
    let mut history = History::default();
    let first = report(Rbn, "K1TST", START, 5);
    let later = report(Rbn, "K1TST", START + 60, 5);
    history.extend([&first, &later, &first], START + 60);
    assert_eq!(
        (history.len(), history.version()),
        (2, 1),
        "both times stay"
    );
    history.extend([&first], START + 60);
    assert_eq!(history.version(), 1, "the same report changes nothing");
    let old = report(Rbn, "K1TST", START - MAX_AGE_SECS - 1, 5);
    history.extend([&old], START);
    assert_eq!(history.len(), 2);
    let many: Vec<Heard> = (0..MAX_HISTORY)
        .map(|i| report(Rbn, &call(i), START + 100, 5))
        .collect();
    history.extend(&many, START + 100);
    assert_eq!(history.len(), MAX_HISTORY);
    assert!(history.iter().all(|report| report.at == START + 100));
    let ahead = report(Rbn, "K1TST", START + 5000, 5);
    history.extend([&ahead], START);
    assert_eq!(history.len(), MAX_HISTORY, "nothing from the future");
    history.retain(|report| report.receiver == "K7TST");
    assert_eq!(history.len(), 1);
    history.extend([&first], START + 100);
    assert_eq!(history.len(), 2, "a dropped report may come back");
    history.prune(START + MAX_AGE_SECS + 50);
    assert_eq!(history.len(), 1, "a day has passed for the older one");
}

#[test]
fn v160_3b_the_timeline_survives_a_moved_clock_and_a_long_day() {
    let mut timeline = switching(3);
    assert_eq!(timeline.current(), Some("A"));
    timeline.switch(START + SLOT / 2, Some("B".to_string()));
    assert_eq!(timeline.switches.len(), 2, "later switches are gone");
    assert_eq!(timeline.since(), Some(START + SLOT / 2));
    timeline.switch(START + SLOT, Some("B".to_string()));
    assert_eq!(timeline.switches.len(), 2, "the same state is no switch");
    timeline.switch(START + SLOT, None);
    assert_eq!(timeline.current(), None);
    timeline.switch(START + 3 * MAX_AGE_SECS, Some("A".to_string()));
    assert_eq!(timeline.switches.len(), 2, "one old switch still holds");
}

#[test]
fn v160_3b_the_rbn_repeat_timer_knows_the_frequency_and_the_ten_minutes() {
    let reports = [
        report(Rbn, "K1TST", START, 5),
        report(Rbn, "K2TST", START + 60, 5),
        report(PskReporter, "K3TST", START + 500, 5),
    ];
    let wait = |hz, now| rbn_wait_secs(&reports, hz, now);
    assert_eq!(wait(14_025_000, START + 60), Some(600));
    assert_eq!(wait(14_025_299, START + 360), Some(300));
    assert_eq!(wait(14_025_300, START + 60), None, "300 Hz away");
    assert_eq!(wait(14_025_000, START + 660), None, "ten minutes later");
}
