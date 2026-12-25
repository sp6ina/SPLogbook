// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Częstotliwości satelitów i przemienników FM z planów pasm IARU Region 1
//! (`v1.6.0` #3, `3A.1`).
//!
//! Na nich słychać zwykle satelitę albo przemiennik, a nie samą stację. Poza Regionem 1 obowiązuje
//! ta sama tabela: ma raczej pominąć dobre zgłoszenie, niż przepuścić fałszywe.
//!
//! Segmentów przemienników na 6 m, 70 cm i 23 cm tu nie ma: w planie są wymieszane z innym
//! użyciem i różnią się między krajami.
//!
//! Źródła (odczyt 2026-12-25):
//! - HF: <https://www.iaru-r1.org/wp-content/uploads/2021/06/hf_r1_bandplan.pdf>
//! - VHF: <https://www.iaru-r1.org/wp-content/uploads/2020/12/VHF-Bandplan.pdf>
//! - UHF: <https://www.iaru-r1.org/wp-content/uploads/2021/03/UHF-Bandplan.pdf>

use std::ops::RangeInclusive;

/// Segmenty w Hz, razem z obiema granicami.
const SEGMENTS: [RangeInclusive<u64>; 12] = [
    // 10 m: satelity.
    29_300_000..=29_510_000,
    // 10 m: wejścia przemienników FM.
    29_520_000..=29_590_000,
    // 10 m: przemiennik na jednej częstotliwości, kanał 29 610 kHz o szerokości 6 kHz.
    29_607_000..=29_613_000,
    // 10 m: wyjścia przemienników FM.
    29_620_000..=29_700_000,
    // 2 m: satelity.
    144_000_000..=144_025_000,
    // 2 m: wejścia przemienników.
    144_975_000..=145_194_000,
    // 2 m: łączność kosmiczna.
    145_194_000..=145_206_000,
    // 2 m: wyjścia przemienników.
    145_575_000..=145_793_500,
    // 2 m: łączność kosmiczna i satelity.
    145_794_000..=146_000_000,
    // 70 cm, 23 cm i 13 cm: satelity.
    435_000_000..=438_000_000,
    1_260_000_000..=1_270_000_000,
    2_400_000_000..=2_450_000_000,
];

/// Czy plan pasm przeznacza częstotliwość dla satelitów albo przemienników FM.
#[must_use]
pub fn is_relay_frequency(hz: u64) -> bool {
    SEGMENTS.iter().any(|segment| segment.contains(&hz))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Obie granice każdego segmentu i pierwszy herc za nimi.
    #[test]
    fn v160_3a1_every_segment_ends_where_the_band_plan_says() {
        for (first, last) in [
            (29_300_000, 29_510_000),
            (29_520_000, 29_590_000),
            (29_607_000, 29_613_000),
            (29_620_000, 29_700_000),
            (144_000_000, 144_025_000),
            (144_975_000, 145_206_000),
            (145_575_000, 145_793_500),
            (145_794_000, 146_000_000),
            (435_000_000, 438_000_000),
            (1_260_000_000, 1_270_000_000),
            (2_400_000_000, 2_450_000_000),
        ] {
            assert!(is_relay_frequency(first), "{first}");
            assert!(is_relay_frequency(last), "{last}");
            assert!(!is_relay_frequency(first - 1), "below {first}");
            assert!(!is_relay_frequency(last + 1), "above {last}");
        }
        for channel in [29_610_000, 145_194_000, 145_200_000, 145_800_000] {
            assert!(is_relay_frequency(channel), "{channel}");
        }
    }

    #[test]
    fn v160_3a1_direct_contacts_have_their_frequencies() {
        for hz in [
            1_840_000,
            14_025_000,
            28_500_000,
            29_600_000,
            144_050_000,
            144_300_000,
            145_500_000,
            432_200_000,
            1_296_200_000,
            2_320_200_000,
        ] {
            assert!(!is_relay_frequency(hz), "{hz}");
        }
    }
}
