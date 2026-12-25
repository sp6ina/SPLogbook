// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt plików WWFF. Dane mają kształt prawdziwych odpowiedzi, a znaki są wymyślone.

use super::*;
use crate::cluster::spot_awards::SpotAwards;
use crate::core::feed::testing::SAMPLE_TIME;

const SPOTS: &str = r#"[
 {"id":1,"activator":"sp0aaa/p","frequency_khz":5403.5,"mode":"SSB","reference":"SPFF-0001",
  "reference_name":"Park\tTestowy","remarks":"also SP-0123","spotter":"DL0TST","latitude":51.25,
  "longitude":16.5,"spot_time":1798166400,"spot_time_formatted":"2026-12-25 02:40:00"},
 {"id":2,"activator":"K0TST","frequency_khz":14058,"mode":"CW","reference":"KFF-1886",
  "reference_name":"","remarks":"","spotter":"K0TST","latitude":0,"longitude":0,
  "spot_time":1798143609},
 {"id":3,"activator":"F0TST","frequency_khz":14074,"mode":"FT8","reference":"FFF-0279",
  "spotter":"F0TST","spot_time":1798166880},
 {"id":4,"activator":"K0BAD","frequency_khz":14058,"mode":"CW","reference":"US-1886","spot_time":1798166400},
 {"id":5,"activator":"K0BAD","frequency_khz":14058,"mode":"CW","reference":"KFF-188","spot_time":1798166400},
 {"id":6,"activator":"K0BAD","frequency_khz":16000,"mode":"CW","reference":"KFF-1886","spot_time":1798166400},
 {"id":7,"activator":"K0BAD","frequency_khz":14058,"mode":"CW","reference":"KFF-1886"},
 {"id":8,"activator":"K0BAD","frequency_khz":14058,"mode":"CW","reference":"KFF-1886","spot_time":1798170000},
 {"id":9,"activator":"BAD","frequency_khz":14058,"mode":"CW","reference":"KFF-1886","spot_time":1798166400}
]"#;

#[test]
fn v160_3a_wwff_spots_have_their_own_time_reference_and_place() {
    let Parsed { value, skipped } = parse_spots(SPOTS.as_bytes(), SAMPLE_TIME).unwrap();
    assert_eq!(skipped, 6, "wrong reference, band, time and call");
    let [ssb, cw, ft8] = value.as_slice() else {
        panic!("{value:?}");
    };
    assert_eq!(ssb.dx_call, "SP0AAA/P");
    assert_eq!((ssb.frequency_khz, ssb.band.as_str()), (5403.5, "60m"));
    assert_eq!(ssb.received_at, 1_798_166_400, "the time of the report");
    assert_eq!(ssb.time_utc, "0240");
    assert_eq!(ssb.coords, Some([51.25, 16.5]));
    assert_eq!(ssb.comment, "WWFF SPFF-0001 SSB Park Testowy also SP-0123");
    assert_eq!(
        ssb.awards,
        SpotAwards::one(AwardProgram::Wwff, "SPFF-0001", 1_798_166_400)
    );
    assert_eq!((cw.frequency_khz, cw.coords), (14_058.0, None));
    assert!(ft8.is_ft8);
    assert_eq!(
        ft8.awards,
        SpotAwards::one(AwardProgram::Wwff, "FFF-0279", SAMPLE_TIME)
    );
}

#[test]
fn v160_3a_broken_wwff_files_are_errors_not_empty_lists() {
    let half = &SPOTS.as_bytes()[..SPOTS.len() / 2];
    for bad in [&b""[..], b"{}", b"<html></html>", b"null", half] {
        assert_eq!(parse_spots(bad, SAMPLE_TIME), Err(FeedError::Format));
        assert_eq!(parse_agendas(bad), Err(FeedError::Format));
    }
    assert_eq!(parse_spots(b"[]", SAMPLE_TIME), Ok(Parsed::default()));
    let renamed = SPOTS.replace("frequency_khz", "frequency_mhz");
    let parsed = parse_spots(renamed.as_bytes(), SAMPLE_TIME).unwrap();
    assert_eq!((parsed.value.len(), parsed.skipped), (0, 9));
}

#[test]
fn v160_3a_agendas_read_utc_times_bands_and_modes() {
    let body = r#"[
     {"id":2,"activator_call":"SP0AAA/P","reference":"SPFF-0001","utc_start":"2026-12-26 16:30:00",
      "utc_end":"2026-12-26 17:30:00","band":"20M, 17m, 17m,8m","mode":"SSB, cw, FT8","remarks":"also\nSOTA",
      "poster":"SP0TST","created_at":"2026-12-24 20:07:45"},
     {"id":1,"activator_call":"DL0TST","reference":"DLFF-0124","utc_start":"2026-11-30 10:00:00",
      "utc_end":"2026-12-30 10:00:00","band":"","mode":"","remarks":""},
     {"id":3,"activator_call":"DL0TST","reference":"DLFF-0124","utc_start":"2026-12-30 10:00:00",
      "utc_end":"2026-12-30 10:00:00"},
     {"id":4,"activator_call":"DL0TST","reference":"DLFF-0124","utc_start":"soon","utc_end":"later"},
     {"id":5,"activator_call":"DL0TST","reference":"DE-0124","utc_start":"2026-12-26 16:30:00",
      "utc_end":"2026-12-26 17:30:00"},
     {"id":6,"activator_call":"DL0TST","reference":"DLFF-0124","utc_start":"2026-02-30 10:00:00",
      "utc_end":"2026-03-01 10:00:00"}]"#;
    let Parsed { value, skipped } = parse_agendas(body.as_bytes()).unwrap();
    assert_eq!(skipped, 4);
    let [long, short] = value.as_slice() else {
        panic!("{value:?}");
    };
    assert_eq!(long.call, "DL0TST", "the earliest is first");
    assert!(long.bands.is_empty() && long.modes.is_empty());
    assert!(long.is_on(SAMPLE_TIME));
    assert_eq!(short.start, 1_798_302_600);
    assert_eq!(short.end - short.start, 3600);
    assert_eq!(short.bands, ["20m", "17m", "8m"]);
    assert_eq!(short.modes, ["SSB", "CW", "FT8"]);
    assert_eq!(short.remarks, "also SOTA");
    assert!(!short.is_on(SAMPLE_TIME));
    assert!(short.is_on(short.start) && !short.is_on(short.end));
}
