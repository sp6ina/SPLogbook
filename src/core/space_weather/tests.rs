// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt prawdziwych plików NOAA z 2026-12-25 i zasady ważności.

use super::events::{EventWatch, SpaceEvent};
use super::wwv::parse_line;
use super::*;
use crate::core::feed::FeedError;
use crate::core::feed::testing::SAMPLE_TIME as NOW;
use jiff::civil::date;

const FLUX: &[u8] = include_bytes!("../../../tests/fixtures/noaa/10cm_flux.json");
const KP_1M: &[u8] = include_bytes!("../../../tests/fixtures/noaa/planetary_k_index_1m.json");
const KP: &[u8] = include_bytes!("../../../tests/fixtures/noaa/planetary_k_index_forecast.json");
const SCALES: &[u8] = include_bytes!("../../../tests/fixtures/noaa/scales.json");
const XRAY: &[u8] = include_bytes!("../../../tests/fixtures/noaa/xray_flares_latest.json");
const SOLAR: &str = include_str!("../../../tests/fixtures/noaa/daily_solar_indices.txt");
const GEO: &str = include_str!("../../../tests/fixtures/noaa/daily_geomagnetic_indices.txt");

/// 2026-12-24 20:00 UTC.
const NOON_FLUX: i64 = 1_798_142_400;

#[test]
fn v160_3a_current_values_have_the_time_of_the_source() {
    let flux = parse::flux(FLUX).unwrap();
    assert_eq!((flux.value, flux.at), (92.0, NOON_FLUX));
    let kp = parse::kp_now(KP_1M).unwrap();
    assert_eq!(kp.skipped, 0);
    assert_eq!((kp.value.value.estimated, kp.value.value.index), (2.33, 2));
    assert_eq!(kp.value.at, NOW - 60);
    let xray = parse::xray(XRAY).unwrap();
    // „Teraz” to `current_class`, a `max_class` to ostatni rozbłysk sprzed kilkunastu godzin.
    assert_eq!(xray.now.value.0, "B2.8");
    let flare = xray.flare.unwrap();
    assert_eq!(flare.value.0, "C1.5");
    assert!(flare.at < xray.now.at);
}

#[test]
fn v160_3a_measured_and_predicted_kp_stay_apart() {
    let periods = parse::kp_periods(KP).unwrap().value;
    let count = |kind| periods.iter().filter(|p| p.kind == kind).count();
    assert_eq!(count(KpKind::Observed), 56);
    assert_eq!(count(KpKind::Estimated), 8);
    assert_eq!(count(KpKind::Predicted), 17);
    let odd = br#"[{"time_tag":"2026-12-25T00:00:00","kp":3.0,"observed":"guessed"},
        {"time_tag":"2026-12-25T03:00:00","kp":3.0,"observed":"predicted"},
        {"time_tag":"2026-12-25T06:00:00","kp":12.0,"observed":"observed"},
        {"time_tag":"yesterday","kp":1.0,"observed":"observed"}]"#;
    let parsed = parse::kp_periods(odd).unwrap();
    assert_eq!((parsed.value.len(), parsed.skipped), (1, 3));
}

#[test]
fn v160_3a_scales_keep_missing_apart_from_zero() {
    let report = parse::scales(SCALES).unwrap();
    assert_eq!(report.now.at, NOW);
    assert_eq!(
        report.now.value,
        Scales {
            r: Some(0),
            s: Some(0),
            g: Some(0)
        }
    );
    assert_eq!(report.forecast.len(), 3);
    let today = report.forecast[0];
    assert_eq!((today.g, today.r_minor_pct), (Some(1), Some(5)));
    let missing = br#"{"0":{"DateStamp":"2026-12-25","TimeStamp":"02:48:00",
        "R":{"Scale":null},"S":{"Scale":"9"},"G":{"Scale":"2"}}}"#;
    let now = parse::scales(missing).unwrap().now.value;
    assert_eq!((now.r, now.s, now.g), (None, None, Some(2)));
}

#[test]
fn v160_3a_daily_tables_read_missing_as_missing() {
    let solar = parse::daily_solar(SOLAR.as_bytes()).unwrap();
    assert_eq!((solar.value.len(), solar.skipped), (30, 0));
    let last = solar.value.last().unwrap();
    assert_eq!((last.flux, last.sunspots), (Some(92), Some(24)));

    let geo = parse::daily_geomagnetic(GEO.as_bytes()).unwrap();
    assert_eq!((geo.value.len(), geo.skipped), (30, 0));
    // Dzisiejszy wiersz ma sklejone `-1-1-1`: brak, a nie 1.
    let today = geo.value.last().unwrap();
    assert_eq!((today.date, today.a), (date(2026, 12, 25), None));
    let weather = SpaceWeather {
        daily_geomagnetic: geo.value,
        ..SpaceWeather::default()
    };
    assert_eq!(weather.a_index(), Some((date(2026, 12, 24), 44)));

    let gaps = ":Product: Daily Solar Data\n\
        2026 12 20  -999    -999      0      0    -999      *   0  0  0  0  0  0  0\n\
        2026 12 21     *      *       0      0    -999      *   0  0  0  0  0  0  0\n";
    let days = parse::daily_solar(gaps.as_bytes()).unwrap().value;
    assert!(days.iter().all(|d| (d.flux, d.sunspots) == (None, None)));
}

/// Tabela ucięta w dowolnym miejscu nie daje liczby, której w całym pliku nie ma.
#[test]
fn v160_3a_a_truncated_table_never_gives_an_invented_number() {
    let solar = parse::daily_solar(SOLAR.as_bytes()).unwrap().value;
    let geo = parse::daily_geomagnetic(GEO.as_bytes()).unwrap().value;
    for end in 0..SOLAR.len() {
        if let Ok(cut) = parse::daily_solar(&SOLAR.as_bytes()[..end]) {
            assert!(solar.starts_with(&cut.value), "cut at {end}");
        }
    }
    for end in 0..GEO.len() {
        if let Ok(cut) = parse::daily_geomagnetic(&GEO.as_bytes()[..end]) {
            assert!(geo.starts_with(&cut.value), "cut at {end}");
        }
    }
}

#[test]
fn v160_3a_unknown_shapes_are_errors() {
    for body in [
        "",
        "null",
        "[]",
        "{}",
        "[1]",
        "<html></html>",
        "[{\"a\":1}]",
    ] {
        let body = body.as_bytes();
        assert_eq!(parse::flux(body), Err(FeedError::Format));
        assert_eq!(parse::kp_now(body), Err(FeedError::Format));
        assert_eq!(parse::kp_periods(body), Err(FeedError::Format));
        assert_eq!(parse::scales(body), Err(FeedError::Format));
        assert_eq!(parse::xray(body), Err(FeedError::Format));
        assert_eq!(parse::daily_solar(body), Err(FeedError::Format));
        assert_eq!(parse::daily_geomagnetic(body), Err(FeedError::Format));
    }
    let wild = br#"[{"flux":0,"time_tag":"2026-12-24T20:00:00"}]"#;
    assert_eq!(parse::flux(wild), Err(FeedError::Format));
    let untimed = br#"[{"flux":92}]"#;
    assert_eq!(parse::flux(untimed), Err(FeedError::Format));
}

fn noaa_weather() -> SpaceWeather {
    let scales = parse::scales(SCALES).unwrap();
    SpaceWeather {
        flux: Some(parse::flux(FLUX).unwrap()),
        kp: Some(parse::kp_now(KP_1M).unwrap().value),
        scales: Some(scales.now),
        daily_geomagnetic: parse::daily_geomagnetic(GEO.as_bytes()).unwrap().value,
        ..SpaceWeather::default()
    }
}

/// `V140-S17F-L5`: brak danych był zerem i dawał ocenę pasm.
#[test]
fn v160_3a_missing_and_expired_values_do_not_enter_calculations() {
    let empty = SpaceWeather::default();
    assert_eq!(empty.indices(NOW), Err(MissingIndices::Both));
    assert_eq!(empty.hf_day_condition(NOW), None);
    assert_eq!(empty.lf_night_condition(NOW), None);

    let weather = noaa_weather();
    assert_eq!(weather.indices(NOW).unwrap().sfi, 92);
    assert_eq!(weather.hf_day_condition(NOW), Some(BandCondition::Fair));
    // A = 44 z wczoraj: noc na niskich pasmach po burzy jest słaba mimo K = 2.
    assert_eq!(weather.lf_night_condition(NOW), Some(BandCondition::Poor));
    let later = NOW + KP_VALID_SECS;
    assert_eq!(weather.indices(later), Err(MissingIndices::Kp));
    assert_eq!(weather.hf_day_condition(later), None);
    let much_later = NOON_FLUX + FLUX_VALID_SECS + 1;
    assert_eq!(weather.indices(much_later), Err(MissingIndices::Both));
    // Zegar komputera cofnięty o dobę: wartości „z przyszłości” też nie są aktualne.
    assert!(weather.indices(NOW - 86_400).is_err());

    let without_a = SpaceWeather {
        daily_geomagnetic: Vec::new(),
        ..weather
    };
    let night = without_a.lf_night_condition(NOW);
    assert_eq!(night, Some(BandCondition::Fair), "no A, no good rating");
}

#[test]
fn v160_3a_wwv_from_the_cluster_replaces_only_missing_noaa_values() {
    let line = "WWV de VE7CC <00>:   SFI=95, A=44, K=4, No Storms -> No Storms\u{7}\u{7}";
    let report = parse_line(line, NOW).unwrap();
    assert_eq!((report.sfi, report.a, report.k), (95, 44, 4));
    assert_eq!(report.at, NOW - 2 * HOUR - 48 * 60);

    let mut weather = noaa_weather();
    weather.wwv = Some(report);
    let noaa = weather.indices(NOW).unwrap();
    assert_eq!((noaa.sfi, noaa.k_index), (92, 2));
    assert_eq!(noaa.sources, (Source::Noaa, Source::Noaa));

    weather.flux = None;
    weather.kp = None;
    let cluster = weather.indices(NOW).unwrap();
    assert_eq!((cluster.sfi, cluster.k_index), (95, 4));
    assert_eq!(cluster.sources, (Source::ClusterWwv, Source::ClusterWwv));
    let expired = report.at + WWV_VALID_SECS + 1;
    assert_eq!(weather.indices(expired), Err(MissingIndices::Both));
}

#[test]
fn v160_3a_wwv_lines_without_certain_values_are_ignored() {
    for line in [
        "WCY de DK0WCY-1 <18> : K=2 expK=2 A=7 R=24 SFI=92 SA=qui GMF=qui Au=no",
        "WWV de VE7CC <18>:   SFI=0, A=0, K=0, -> ",
        "WWV de VE7CC <25>:   SFI=92, A=4, K=2, x",
        "WWV de VE7CC <18>:   SFI=92, A=4, K=12, x",
        "WWV de VE7CC <18>:   SFI=92, K=2, A=4, x",
        "WWV de VE7CC <18>:   SFI=92, A=4",
        "To ALL de SP6INA: WWV de VE7CC <18>:   SFI=92, A=4, K=2, x",
        "WWV de ",
        "",
    ] {
        assert_eq!(parse_line(line, NOW), None, "{line}");
    }
    // Linia o 23:00 odebrana po północy dotyczy poprzedniej doby.
    let evening = parse_line("WWV de VE7CC <23>:   SFI=92, A=4, K=2, x", NOW).unwrap();
    assert_eq!(evening.at, NOW - 3 * HOUR - 48 * 60);
}

fn scales_at(g: u8, r: u8, at: i64) -> SpaceWeather {
    let value = Scales {
        r: Some(r),
        s: Some(0),
        g: Some(g),
    };
    SpaceWeather {
        scales: Some(Reading::noaa(value, at)),
        ..SpaceWeather::default()
    }
}

#[test]
fn v160_3a_a_storm_and_a_blackout_are_reported_once_per_event() {
    let mut watch = EventWatch::default();
    let mut step = |g, r, hours: i64| {
        let at = NOW + hours * HOUR;
        watch.update(&scales_at(g, r, at), at)
    };
    assert_eq!(step(0, 0, 0), []);
    assert_eq!(step(1, 0, 1), [SpaceEvent::Storm(1)]);
    // Ta sama burza: rośnie, słabnie na chwilę i wraca.
    assert_eq!(step(3, 0, 2), []);
    assert_eq!(step(0, 0, 4), []);
    assert_eq!(step(2, 2, 7), [SpaceEvent::Blackout(2)]);
    assert_eq!(step(0, 0, 10), []);
    assert_eq!(
        step(1, 1, 14),
        [SpaceEvent::Storm(1), SpaceEvent::Blackout(1)]
    );
}

#[test]
fn v160_3a_old_scales_and_restarts_do_not_repeat_an_event() {
    let mut watch = EventWatch::default();
    let storm = scales_at(2, 0, NOW);
    assert_eq!(watch.update(&storm, NOW + SCALES_VALID_SECS + 1), []);
    assert_eq!(watch.update(&storm, NOW), [SpaceEvent::Storm(2)]);
    let saved = serde_json::to_string(&watch).unwrap();
    let mut restarted: EventWatch = serde_json::from_str(&saved).unwrap();
    assert_eq!(restarted.update(&storm, NOW + 60), []);
    assert_eq!(restarted.update(&SpaceWeather::default(), NOW), []);
}

#[test]
fn v160_3a_storm_level_follows_the_noaa_scale() {
    // Wartości i skale z prawdziwej prognozy: 4,33 → brak, 4,67 i 5,33 → G1, 5,67 → G2.
    let levels = [0.0, 4.33, 4.67, 5.33, 5.67, 9.0].map(storm_level);
    assert_eq!(levels, [0, 0, 1, 1, 2, 5]);
}
