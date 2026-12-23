// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Spoty skimmerów Reverse Beacon Network przekazywane przez węzeł DX Clustera.
//!
//! SPLogbook nie łączy się z siecią RBN bezpośrednio: linie skimmerów przychodzą istniejącym
//! połączeniem z węzłem. Pewnym znacznikiem jest sufiks `-#` znaku zgłaszającego. Komentarz
//! niesie emisję, SNR, prędkość i typ zgłoszenia, zależnie od oprogramowania węzła:
//!
//! - CC Cluster i AR Cluster: `CW 25 dB 22 WPM CQ`, `RTTY 17 dB 45 BPS CQ`, `FT8 -12 dB CQ`;
//! - DX Spider: `CW  23dB Q:9* Z:14,15` — bez prędkości i typu; radiolatarnie mają w miejscu
//!   emisji `BCN` albo `DXF` (NCDXF).
//!
//! Pole, którego nie ma albo którego nie rozpoznano, pozostaje `None`.

use crate::cluster::aggregator::MAX_SPOT_FIELD_CHARS;

/// Sufiks znaku zgłaszającego dopisywany przez węzeł do spotów skimmerów.
pub const SKIMMER_SUFFIX: &str = "-#";

/// Największa sensowna prędkość (WPM albo BPS).
const MAX_SPEED: u16 = 999;
/// Sensowny zakres SNR (dB).
const SNR_RANGE_DB: std::ops::RangeInclusive<i16> = -99..=199;

/// Jednostka prędkości nadawania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedUnit {
    /// Słowa na minutę (CW).
    Wpm,
    /// Bity na sekundę (RTTY, PSK).
    Bps,
}

impl SpeedUnit {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Wpm => "WPM",
            Self::Bps => "BPS",
        }
    }
}

/// Typ zgłoszenia skimmera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RbnSpotKind {
    /// Stacja woła CQ.
    Cq,
    /// Radiolatarnia.
    Beacon,
    /// Radiolatarnia sieci NCDXF/IARU.
    NcdxfBeacon,
    /// Znak po `DX`.
    Dx,
    /// Znak po `DE`.
    De,
}

/// Dane skimmera RBN dołączone do spotu.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RbnInfo {
    /// Emisja z najświeższego zgłoszenia.
    pub mode: Option<&'static str>,
    /// Najlepszy SNR (dB) wśród scalonych zgłoszeń.
    pub snr_db: Option<i16>,
    /// Znak skimmera, który dał [`Self::snr_db`], bez sufiksu `-#`.
    pub skimmer: String,
    /// Odległość (km) od stacji operatora do [`Self::skimmer`]; `None` bez lokatora stacji
    /// albo dla nieznanego prefiksu.
    pub distance_km: Option<u32>,
    /// Prędkość z najświeższego zgłoszenia.
    pub speed: Option<(u16, SpeedUnit)>,
    /// Typ z najświeższego zgłoszenia.
    pub kind: Option<RbnSpotKind>,
    /// Liczba różnych skimmerów, które słyszą stację (bez zgłoszeń z innych źródeł).
    pub skimmers: u32,
}

/// Czy znak zgłaszającego należy do skimmera (`-#` na końcu).
pub fn is_skimmer_call(spotter: &str) -> bool {
    spotter.trim_end().ends_with(SKIMMER_SUFFIX)
}

/// Znak operatora skimmera do bazy prefiksów: bez `-#` i numeru skimmera (`W0TST-2-#` →
/// `W0TST`).
pub fn skimmer_base_call(spotter: &str) -> &str {
    let call = spotter.trim();
    let call = call.strip_suffix(SKIMMER_SUFFIX).unwrap_or(call);
    match call.rsplit_once('-') {
        Some((base, number))
            if !base.is_empty()
                && (1..=2).contains(&number.len())
                && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => call,
    }
}

/// Emisja z komentarza skimmera (`RTT` to zapis RTTY w DX Spider).
fn mode_token(token: &str) -> Option<&'static str> {
    Some(match token {
        "CW" => "CW",
        "RTTY" | "RTT" => "RTTY",
        "FT8" => "FT8",
        "FT4" => "FT4",
        "PSK" => "PSK",
        "PSK31" => "PSK31",
        "PSK63" => "PSK63",
        "PSK125" => "PSK125",
        _ => return None,
    })
}

/// Typ zgłoszenia (`BCN` i `DXF` to radiolatarnie w zapisie DX Spider).
fn kind_token(token: &str) -> Option<RbnSpotKind> {
    Some(match token {
        "CQ" => RbnSpotKind::Cq,
        "BEACON" | "BCN" => RbnSpotKind::Beacon,
        "NCDXF" | "DXF" => RbnSpotKind::NcdxfBeacon,
        "DX" => RbnSpotKind::Dx,
        "DE" => RbnSpotKind::De,
        _ => return None,
    })
}

/// Liczba przed jednostką: `25 dB` (osobne słowo) albo `25dB` (DX Spider).
fn value_before<'a>(tokens: &[&'a str], unit: &str) -> Option<&'a str> {
    tokens.iter().enumerate().find_map(|(index, token)| {
        let number = token.strip_suffix(unit)?;
        if number.is_empty() {
            index.checked_sub(1).map(|previous| tokens[previous])
        } else {
            Some(number)
        }
    })
}

impl RbnInfo {
    /// Dane z linii skimmera; `None`, gdy zgłaszający nie ma sufiksu `-#`.
    pub fn from_spot(spotter: &str, comment: &str) -> Option<Self> {
        let skimmer = spotter.trim().strip_suffix(SKIMMER_SUFFIX)?;
        let upper = comment.to_ascii_uppercase();
        let tokens: Vec<&str> = upper.split_whitespace().collect();
        let speed = [SpeedUnit::Wpm, SpeedUnit::Bps]
            .into_iter()
            .find_map(|unit| {
                let value: u16 = value_before(&tokens, unit.label())?.parse().ok()?;
                (1..=MAX_SPEED).contains(&value).then_some((value, unit))
            });
        Some(Self {
            mode: tokens.iter().find_map(|token| mode_token(token)),
            snr_db: value_before(&tokens, "DB")
                .and_then(|value| value.parse().ok())
                .filter(|snr| SNR_RANGE_DB.contains(snr)),
            skimmer: skimmer.chars().take(MAX_SPOT_FIELD_CHARS).collect(),
            distance_km: None,
            speed,
            kind: tokens.iter().find_map(|token| kind_token(token)),
            skimmers: 1,
        })
    }

    /// Scala dane starszego zgłoszenia ze świeższym: najlepszy SNR razem ze skimmerem
    /// i odległością (przy równym — świeższy), najświeższa emisja, prędkość i typ. Pole
    /// nieobecne w świeższym zgłoszeniu nie ginie, ale prędkość nie przechodzi na inną emisję.
    /// `skimmers` to liczba różnych skimmerów po scaleniu.
    #[must_use]
    pub fn merge(stale: Self, mut fresh: Self, skimmers: u32) -> Self {
        if stale.snr_db > fresh.snr_db {
            fresh.snr_db = stale.snr_db;
            fresh.skimmer = stale.skimmer;
            fresh.distance_km = stale.distance_km;
        }
        if fresh.mode.is_none() || fresh.mode == stale.mode {
            fresh.speed = fresh.speed.or(stale.speed);
        }
        fresh.mode = fresh.mode.or(stale.mode);
        fresh.kind = fresh.kind.or(stale.kind);
        fresh.skimmers = skimmers;
        fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::aggregator::SpotSource;
    use crate::cluster::telnet::{DxSpot, parse_dx_spot};

    const CC_CLUSTER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/cc_cluster.txt"
    ));
    const AR_CLUSTER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/ar_cluster.txt"
    ));
    const DX_SPIDER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/dx_spider.txt"
    ));
    const DAMAGED: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/damaged.txt"
    ));

    type Fields = (
        Option<&'static str>,
        Option<i16>,
        Option<(u16, SpeedUnit)>,
        Option<RbnSpotKind>,
    );

    fn spots(fixture: &str) -> Vec<Option<DxSpot>> {
        assert!(fixture.starts_with("# SYNTHETIC"), "the origin is stated");
        fixture
            .lines()
            .filter(|line| !line.starts_with("# ") && !line.trim().is_empty())
            .map(|line| parse_dx_spot(&line.replace("<ESC>", "\u{1b}")))
            .collect()
    }

    /// Znak DX, skimmer i pola wszystkich linii fikstury.
    fn assert_fixture(fixture: &str, expected: &[(&str, &str, Fields)]) {
        let spots = spots(fixture);
        assert_eq!(spots.len(), expected.len());
        for (spot, (call, skimmer, fields)) in spots.iter().zip(expected) {
            let spot = spot.as_ref().expect(call);
            assert_eq!(spot.dx_call, *call);
            assert_eq!(spot.origin.source, SpotSource::Rbn, "{call}");
            assert!(spot.is_skimmer, "{call}");
            let rbn = spot.rbn.as_deref().expect(call);
            assert_eq!(rbn.skimmer, *skimmer, "{call}");
            assert_eq!(
                (rbn.mode, rbn.snr_db, rbn.speed, rbn.kind),
                *fields,
                "{call}"
            );
            assert_eq!(rbn.skimmers, 1, "{call}");
            assert_eq!(rbn.distance_km, None, "{call}");
            assert!(!spot.comment.chars().any(char::is_control), "{call}");
        }
    }

    #[test]
    fn cc_cluster_lines_carry_mode_snr_speed_and_type() {
        use RbnSpotKind::{Beacon, Cq, De, Dx, NcdxfBeacon};
        use SpeedUnit::{Bps, Wpm};
        assert_fixture(
            CC_CLUSTER,
            &[
                (
                    "K0TST",
                    "DK0TST",
                    (Some("CW"), Some(25), Some((22, Wpm)), Some(Cq)),
                ),
                (
                    "SP9TST/P",
                    "W0TST-2",
                    (Some("CW"), Some(9), Some((28, Wpm)), Some(Cq)),
                ),
                (
                    "G0TST/QRP",
                    "DK0TST",
                    (Some("CW"), Some(4), Some((18, Wpm)), Some(De)),
                ),
                (
                    "JA0TST",
                    "DK0TST",
                    (Some("CW"), Some(14), Some((30, Wpm)), Some(Dx)),
                ),
                (
                    "VE0TST",
                    "DK0TST",
                    (Some("CW"), Some(11), Some((22, Wpm)), Some(NcdxfBeacon)),
                ),
                (
                    "LU0TST/B",
                    "DK0TST",
                    (Some("CW"), Some(7), Some((12, Wpm)), Some(Beacon)),
                ),
                (
                    "EA0TST",
                    "DK0TST",
                    (Some("RTTY"), Some(17), Some((45, Bps)), Some(Cq)),
                ),
                (
                    "OH0TST",
                    "DK0TST",
                    (Some("PSK31"), Some(12), Some((31, Bps)), Some(Cq)),
                ),
                ("PY0TST", "W0TST", (Some("FT8"), Some(-12), None, Some(Cq))),
                ("ZL0TST", "W0TST", (Some("FT4"), Some(-3), None, Some(Cq))),
                (
                    "LZ0TST",
                    "DK0TST",
                    (Some("CW"), Some(19), Some((25, Wpm)), Some(Cq)),
                ),
            ],
        );
        // Komentarz pozostaje surowym tekstem linii (kolumna tabeli bez zmian).
        let first = spots(CC_CLUSTER)[0].clone().unwrap();
        assert_eq!(first.comment, "CW    25 dB  22 WPM  CQ");
        assert_eq!(first.spotter, "DK0TST-#");
    }

    #[test]
    fn ar_cluster_lines_carry_mode_snr_speed_and_type() {
        use RbnSpotKind::{Cq, NcdxfBeacon};
        use SpeedUnit::{Bps, Wpm};
        assert_fixture(
            AR_CLUSTER,
            &[
                (
                    "K0TST",
                    "DK0TST",
                    (Some("CW"), Some(25), Some((22, Wpm)), Some(Cq)),
                ),
                (
                    "SP9TST/P",
                    "W0TST-3",
                    (Some("CW"), Some(6), Some((31, Wpm)), Some(Cq)),
                ),
                (
                    "EA0TST",
                    "DK0TST",
                    (Some("RTTY"), Some(17), Some((45, Bps)), Some(Cq)),
                ),
                (
                    "VE0TST",
                    "DK0TST",
                    (Some("CW"), Some(11), Some((22, Wpm)), Some(NcdxfBeacon)),
                ),
                ("PY0TST", "W0TST", (Some("FT8"), Some(-12), None, Some(Cq))),
            ],
        );
    }

    /// DX Spider nie przekazuje prędkości ani `CQ`, a radiolatarnie oznacza w polu emisji.
    #[test]
    fn dx_spider_lines_have_no_speed_and_mark_beacons_in_the_mode_field() {
        use RbnSpotKind::{Beacon, NcdxfBeacon};
        assert_fixture(
            DX_SPIDER,
            &[
                ("K0TST", "DK0TST", (Some("CW"), Some(23), None, None)),
                ("SP9TST/P", "W0TST", (Some("CW"), Some(4), None, None)),
                ("PY0TST", "DK0TST", (Some("FT8"), Some(-14), None, None)),
                ("EA0TST", "DK0TST", (Some("RTTY"), Some(17), None, None)),
                ("LU0TST/B", "DK0TST", (None, Some(5), None, Some(Beacon))),
                (
                    "VE0TST",
                    "DK0TST",
                    (None, Some(11), None, Some(NcdxfBeacon)),
                ),
            ],
        );
    }

    #[test]
    fn damaged_lines_give_unknown_fields_or_no_spot() {
        use SpeedUnit::Wpm;
        let spots = spots(DAMAGED);
        assert_eq!(spots.len(), 12);
        let fields: Vec<Fields> = spots[..5]
            .iter()
            .map(|spot| {
                let rbn = spot.as_ref().unwrap().rbn.as_deref().unwrap();
                (rbn.mode, rbn.snr_db, rbn.speed, rbn.kind)
            })
            .collect();
        assert_eq!(
            fields,
            [
                (Some("CW"), None, Some((22, Wpm)), Some(RbnSpotKind::Cq)),
                (Some("CW"), None, None, Some(RbnSpotKind::Cq)),
                (Some("CW"), Some(25), None, None),
                (None, None, None, None),
                (Some("CW"), None, None, None),
            ]
        );
        for spot in &spots[5..] {
            assert_eq!(*spot, None, "cut lines and bad frequencies are no spots");
        }
    }

    #[test]
    fn only_the_skimmer_suffix_gives_rbn_data() {
        let human = parse_dx_spot("DX de W0TST: 14025.1 K0TST CW 25 dB 22 WPM CQ 1415Z").unwrap();
        assert_eq!(human.rbn, None);
        assert_eq!(RbnInfo::from_spot("W0TST-2", "CW 25 dB 22 WPM CQ"), None);
        for (spotter, base) in [
            ("DK0TST-#", "DK0TST"),
            ("W0TST-2-#", "W0TST"),
            ("W0TST-12-#", "W0TST"),
            ("VP2E/W0TST-1-#", "VP2E/W0TST"),
            ("W0TST-2", "W0TST"),
            ("W0TST", "W0TST"),
            ("W0TST-AB-#", "W0TST-AB"),
        ] {
            assert_eq!(skimmer_base_call(spotter), base, "{spotter}");
        }
    }

    #[test]
    fn a_very_long_skimmer_call_is_cut() {
        let long = format!("{}-#", "A".repeat(5000));
        let rbn = RbnInfo::from_spot(&long, "CW 1 dB").unwrap();
        assert_eq!(rbn.skimmer.len(), MAX_SPOT_FIELD_CHARS);
    }

    fn heard(skimmer: &str, snr_db: Option<i16>, wpm: Option<u16>) -> RbnInfo {
        RbnInfo {
            mode: Some("CW"),
            snr_db,
            skimmer: skimmer.to_string(),
            distance_km: Some(100),
            speed: wpm.map(|value| (value, SpeedUnit::Wpm)),
            kind: Some(RbnSpotKind::Cq),
            skimmers: 1,
        }
    }

    #[test]
    fn merging_keeps_the_best_snr_and_the_freshest_speed() {
        let mut far = heard("W0TST", Some(30), Some(20));
        far.distance_km = Some(7000);
        let merged = RbnInfo::merge(far.clone(), heard("DK0TST", Some(12), Some(24)), 2);
        assert_eq!(merged.snr_db, Some(30));
        assert_eq!(merged.skimmer, "W0TST");
        assert_eq!(
            merged.distance_km,
            Some(7000),
            "the distance follows the SNR"
        );
        assert_eq!(merged.speed, Some((24, SpeedUnit::Wpm)));
        assert_eq!(merged.skimmers, 2);

        let equal = RbnInfo::merge(
            heard("W0TST", Some(9), None),
            heard("DK0TST", Some(9), None),
            2,
        );
        assert_eq!(equal.skimmer, "DK0TST", "the fresher of two equal reports");
        let unknown = RbnInfo::merge(
            heard("W0TST", Some(-20), None),
            heard("DK0TST", None, None),
            2,
        );
        assert_eq!(
            unknown.snr_db,
            Some(-20),
            "a report without SNR is not the best one"
        );
        assert_eq!(unknown.skimmer, "W0TST");
    }

    #[test]
    fn a_missing_field_does_not_erase_a_known_one_but_a_new_mode_drops_the_old_speed() {
        let mut bare = heard("DK0TST", Some(5), None);
        bare.kind = None;
        let merged = RbnInfo::merge(heard("W0TST", Some(9), Some(22)), bare, 2);
        assert_eq!(merged.speed, Some((22, SpeedUnit::Wpm)));
        assert_eq!(merged.kind, Some(RbnSpotKind::Cq));

        let mut rtty = heard("DK0TST", Some(5), None);
        rtty.mode = Some("RTTY");
        let merged = RbnInfo::merge(heard("W0TST", Some(9), Some(22)), rtty, 2);
        assert_eq!(merged.mode, Some("RTTY"));
        assert_eq!(merged.speed, None, "22 WPM was the CW speed");
    }
}
