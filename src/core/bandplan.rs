// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone)]
pub struct BandDefinition {
    pub name: &'static str,
    pub min_freq_hz: u64,
    pub max_freq_hz: u64,
    pub default_freq_hz: u64,
    pub segments: &'static [BandSegment],
}

#[derive(Debug, Clone)]
pub struct BandSegment {
    pub label: &'static str,
    pub start_hz: u64,
    pub end_hz: u64,
    pub mode: SegmentMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegmentMode {
    Cw,
    Data,
    Ssb,
    Fm,
    Beacon,
}

/// Amateur bands with the Region 1 segments. The band edges are the widest
/// allocation of the three IARU regions that stays inside the ADIF band limits
/// (80 m up to 4 MHz, 40 m up to 7.3 MHz, 6 m up to 54 MHz, 2 m up to 148 MHz,
/// 70 cm from 420 to 450 MHz), so a QSO from any region gets its ADIF band name.
pub static AMATEUR_BANDS: &[BandDefinition] = &[
    BandDefinition {
        name: "2190m",
        min_freq_hz: 135_700,
        max_freq_hz: 137_800,
        default_freq_hz: 136_000,
        segments: &[BandSegment {
            label: "CW/DIGI",
            start_hz: 135_700,
            end_hz: 137_800,
            mode: SegmentMode::Cw,
        }],
    },
    BandDefinition {
        name: "630m",
        min_freq_hz: 472_000,
        max_freq_hz: 479_000,
        default_freq_hz: 475_000,
        segments: &[BandSegment {
            label: "CW/DIGI",
            start_hz: 472_000,
            end_hz: 479_000,
            mode: SegmentMode::Cw,
        }],
    },
    BandDefinition {
        name: "160m",
        min_freq_hz: 1_800_000,
        max_freq_hz: 2_000_000,
        default_freq_hz: 1_843_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 1_810_000,
                end_hz: 1_838_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI",
                start_hz: 1_838_000,
                end_hz: 1_843_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "SSB",
                start_hz: 1_843_000,
                end_hz: 2_000_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "80m",
        min_freq_hz: 3_500_000,
        max_freq_hz: 4_000_000,
        default_freq_hz: 3_710_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 3_500_000,
                end_hz: 3_570_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 3_570_000,
                end_hz: 3_600_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "SSB",
                start_hz: 3_600_000,
                end_hz: 3_800_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "60m",
        min_freq_hz: 5_060_000,
        max_freq_hz: 5_450_000,
        default_freq_hz: 5_357_000,
        segments: &[
            BandSegment {
                label: "CW/DIGI",
                start_hz: 5_351_500,
                end_hz: 5_354_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "USB",
                start_hz: 5_354_000,
                end_hz: 5_366_500,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "40m",
        min_freq_hz: 7_000_000,
        max_freq_hz: 7_300_000,
        default_freq_hz: 7_150_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 7_000_000,
                end_hz: 7_040_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 7_040_000,
                end_hz: 7_050_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "SSB",
                start_hz: 7_050_000,
                end_hz: 7_200_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "30m",
        min_freq_hz: 10_100_000,
        max_freq_hz: 10_150_000,
        default_freq_hz: 10_136_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 10_100_000,
                end_hz: 10_130_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 10_130_000,
                end_hz: 10_150_000,
                mode: SegmentMode::Data,
            },
        ],
    },
    BandDefinition {
        name: "20m",
        min_freq_hz: 14_000_000,
        max_freq_hz: 14_350_000,
        default_freq_hz: 14_195_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 14_000_000,
                end_hz: 14_070_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 14_070_000,
                end_hz: 14_099_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "BEACON",
                start_hz: 14_099_000,
                end_hz: 14_101_000,
                mode: SegmentMode::Beacon,
            },
            BandSegment {
                label: "SSB",
                start_hz: 14_101_000,
                end_hz: 14_350_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "17m",
        min_freq_hz: 18_068_000,
        max_freq_hz: 18_168_000,
        default_freq_hz: 18_130_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 18_068_000,
                end_hz: 18_095_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 18_095_000,
                end_hz: 18_109_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "IBP BEACON",
                start_hz: 18_109_000,
                end_hz: 18_111_000,
                mode: SegmentMode::Beacon,
            },
            BandSegment {
                label: "SSB",
                start_hz: 18_111_000,
                end_hz: 18_168_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "15m",
        min_freq_hz: 21_000_000,
        max_freq_hz: 21_450_000,
        default_freq_hz: 21_250_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 21_000_000,
                end_hz: 21_070_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 21_070_000,
                end_hz: 21_110_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "SSB",
                start_hz: 21_150_000,
                end_hz: 21_450_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "12m",
        min_freq_hz: 24_890_000,
        max_freq_hz: 24_990_000,
        default_freq_hz: 24_950_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 24_890_000,
                end_hz: 24_915_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 24_915_000,
                end_hz: 24_940_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "SSB",
                start_hz: 24_940_000,
                end_hz: 24_990_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "10m",
        min_freq_hz: 28_000_000,
        max_freq_hz: 29_700_000,
        default_freq_hz: 28_500_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 28_000_000,
                end_hz: 28_070_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "DIGI/FT8",
                start_hz: 28_070_000,
                end_hz: 28_190_000,
                mode: SegmentMode::Data,
            },
            BandSegment {
                label: "BEACON",
                start_hz: 28_190_000,
                end_hz: 28_300_000,
                mode: SegmentMode::Beacon,
            },
            BandSegment {
                label: "SSB",
                start_hz: 28_300_000,
                end_hz: 29_000_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "FM",
                start_hz: 29_510_000,
                end_hz: 29_700_000,
                mode: SegmentMode::Fm,
            },
        ],
    },
    BandDefinition {
        name: "6m",
        min_freq_hz: 50_000_000,
        max_freq_hz: 54_000_000,
        default_freq_hz: 50_150_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 50_000_000,
                end_hz: 50_100_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "SSB/DIGI",
                start_hz: 50_100_000,
                end_hz: 50_500_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "4m",
        min_freq_hz: 70_000_000,
        max_freq_hz: 70_500_000,
        default_freq_hz: 70_200_000,
        segments: &[
            BandSegment {
                label: "CW/SSB",
                start_hz: 70_000_000,
                end_hz: 70_250_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "FM",
                start_hz: 70_250_000,
                end_hz: 70_500_000,
                mode: SegmentMode::Fm,
            },
        ],
    },
    BandDefinition {
        name: "2m",
        min_freq_hz: 144_000_000,
        max_freq_hz: 148_000_000,
        default_freq_hz: 144_300_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 144_000_000,
                end_hz: 144_150_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "SSB/FT8",
                start_hz: 144_150_000,
                end_hz: 144_400_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "FM/Simplex",
                start_hz: 145_200_000,
                end_hz: 145_590_000,
                mode: SegmentMode::Fm,
            },
        ],
    },
    BandDefinition {
        name: "1.25m",
        min_freq_hz: 222_000_000,
        max_freq_hz: 225_000_000,
        default_freq_hz: 223_500_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 222_000_000,
                end_hz: 223_500_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "SSB",
                start_hz: 223_500_000,
                end_hz: 225_000_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "70cm",
        min_freq_hz: 420_000_000,
        max_freq_hz: 450_000_000,
        default_freq_hz: 432_200_000,
        segments: &[
            BandSegment {
                label: "CW/SSB",
                start_hz: 432_000_000,
                end_hz: 432_400_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "FM",
                start_hz: 433_000_000,
                end_hz: 434_000_000,
                mode: SegmentMode::Fm,
            },
        ],
    },
    BandDefinition {
        name: "33cm",
        min_freq_hz: 902_000_000,
        max_freq_hz: 928_000_000,
        default_freq_hz: 915_000_000,
        segments: &[
            BandSegment {
                label: "CW",
                start_hz: 902_000_000,
                end_hz: 903_000_000,
                mode: SegmentMode::Cw,
            },
            BandSegment {
                label: "SSB",
                start_hz: 903_000_000,
                end_hz: 928_000_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "23cm",
        min_freq_hz: 1_240_000_000,
        max_freq_hz: 1_300_000_000,
        default_freq_hz: 1_296_200_000,
        segments: &[
            BandSegment {
                label: "CW/SSB",
                start_hz: 1_296_000_000,
                end_hz: 1_296_800_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "FM/ATV",
                start_hz: 1_297_000_000,
                end_hz: 1_300_000_000,
                mode: SegmentMode::Fm,
            },
        ],
    },
    BandDefinition {
        name: "13cm",
        min_freq_hz: 2_300_000_000,
        max_freq_hz: 2_450_000_000,
        default_freq_hz: 2_400_050_000, // QO-100 uplink
        segments: &[
            BandSegment {
                label: "CW/SSB",
                start_hz: 2_320_000_000,
                end_hz: 2_320_800_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "QO-100 Uplink",
                start_hz: 2_400_000_000,
                end_hz: 2_400_500_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
    BandDefinition {
        name: "3cm",
        min_freq_hz: 10_000_000_000,
        max_freq_hz: 10_500_000_000,
        default_freq_hz: 10_489_500_000, // QO-100 downlink
        segments: &[
            BandSegment {
                label: "CW/SSB",
                start_hz: 10_368_000_000,
                end_hz: 10_368_800_000,
                mode: SegmentMode::Ssb,
            },
            BandSegment {
                label: "QO-100 Downlink",
                start_hz: 10_489_500_000,
                end_hz: 10_490_000_000,
                mode: SegmentMode::Ssb,
            },
        ],
    },
];

pub fn get_band_by_name(name: &str) -> Option<&'static BandDefinition> {
    AMATEUR_BANDS
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case(name))
}

/// Nazwa pasma do porównań: `20M` ze starego pliku to to samo pasmo co `20m`. Nazwa spoza planu
/// pasm zostaje bez zmian.
#[must_use]
pub fn band_key(name: &str) -> &str {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        return get_band_by_name(name).map_or(name, |band| band.name);
    }
    name
}

pub fn get_band_by_freq(freq_hz: u64) -> Option<&'static BandDefinition> {
    AMATEUR_BANDS
        .iter()
        .find(|b| freq_hz >= b.min_freq_hz && freq_hz <= b.max_freq_hz)
}

/// Przyciski pasm panelu VFO: nazwa i częstotliwość (Hz).
pub const BAND_BUTTONS: [(&str, u64); 12] = [
    ("160m", 1_840_000),
    ("80m", 3_710_000),
    ("40m", 7_150_000),
    ("30m", 10_136_000),
    ("20m", 14_195_000),
    ("17m", 18_130_000),
    ("15m", 21_250_000),
    ("12m", 24_950_000),
    ("10m", 28_500_000),
    ("6m", 50_150_000),
    ("2m", 144_300_000),
    ("70cm", 432_200_000),
];

/// Częstotliwość przycisku pasma, a dla pasma bez przycisku jego częstotliwość domyślna.
#[must_use]
pub fn band_button_hz(band: &BandDefinition) -> u64 {
    BAND_BUTTONS
        .iter()
        .find(|(name, _)| *name == band.name)
        .map_or(band.default_freq_hz, |(_, hz)| *hz)
}

/// Częstotliwość nadawania `tx_hz` (Hz), jeśli leży w tym samym paśmie co odbiór. Split poza
/// pasmem stacji to pomyłka, a odbiór spoza pasm amatorskich nie ma splitu.
#[must_use]
pub fn same_band_tx(rx_hz: u64, tx_hz: u64) -> Option<u64> {
    let same_band = get_band_by_freq(tx_hz)?.name == get_band_by_freq(rx_hz)?.name;
    same_band.then_some(tx_hz)
}

/// Zwyczajowa wstęga SSB: poniżej 10 MHz `LSB`, wyżej `USB`, a na 60 m zawsze `USB`.
#[must_use]
pub const fn ssb_sideband(freq_hz: u64) -> &'static str {
    let sixty_meters = freq_hz >= 5_000_000 && freq_hz < 5_500_000;
    if freq_hz < 10_000_000 && !sixty_meters {
        "LSB"
    } else {
        "USB"
    }
}

/// Częstotliwość w MHz, jeśli leży w podanym paśmie; `None`, gdy należy do innego pasma
/// albo leży poza pasmami amatorskimi.
///
/// Bez CAT stan radia przechowuje ostatnią lub domyślną częstotliwość, która nie musi
/// odpowiadać pasmu wybranemu w formularzu QSO.
pub fn freq_mhz_in_band(freq_hz: u64, band: &str) -> Option<f64> {
    get_band_by_freq(freq_hz)
        .filter(|b| b.name.eq_ignore_ascii_case(band.trim()))
        .map(|_| freq_hz as f64 / 1_000_000.0)
}

/// Zwraca nazwę pasma krótkofalarskiego (np. `"20m"`, `"60m"`, `"3cm"`) dla podanej
/// częstotliwości w kHz lub `None`, jeśli częstotliwość leży poza pasmami amatorskimi.
pub fn freq_khz_to_band(khz: f64) -> Option<&'static str> {
    if !khz.is_finite() || khz <= 0.0 {
        return None;
    }
    let freq_hz = (khz * 1000.0).round() as u64;
    get_band_by_freq(freq_hz).map(|b| b.name)
}

/// Zwraca sugerowaną emisję (np. `"CW"`, `"FT8"`, `"LSB"`, `"USB"`, `"FM"`) dla podanej
/// częstotliwości w Hz na podstawie segmentów IARU Region 1.
pub fn get_suggested_mode(freq_hz: u64) -> Option<&'static str> {
    let band = get_band_by_freq(freq_hz)?;
    band.segments
        .iter()
        .find(|seg| (seg.start_hz..=seg.end_hz).contains(&freq_hz))
        .map(|seg| suggested_mode_for(seg.mode, freq_hz))
}

impl SegmentMode {
    pub const ALL: [Self; 5] = [Self::Cw, Self::Data, Self::Ssb, Self::Fm, Self::Beacon];
}

/// Most segments a single band may have in a user plan.
pub const MAX_SEGMENTS_PER_BAND: usize = 32;
/// Longest segment label, in characters.
pub const MAX_LABEL_CHARS: usize = 24;
/// Largest band plan file accepted on import.
pub const MAX_PLAN_FILE_BYTES: u64 = 256 * 1024;

/// One segment of a user band plan; both edges are inclusive, in Hz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSegment {
    pub label: String,
    pub start_hz: u64,
    pub end_hz: u64,
    pub mode: SegmentMode,
}

/// Segments of one band, named as in [`AMATEUR_BANDS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanBand {
    pub name: String,
    pub segments: Vec<PlanSegment>,
}

/// How every band is split into mode segments. The band edges themselves are
/// fixed by [`AMATEUR_BANDS`], because ADIF band names depend on them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BandPlan {
    /// Region whose built-in segments reset a band and fill bands missing from a
    /// file. Plans saved before regions existed are Region 1.
    #[serde(default)]
    pub region: IaruRegion,
    pub bands: Vec<PlanBand>,
}

/// Why a band plan was rejected. `index` is the segment position in its band.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BandPlanError {
    UnknownBand(String),
    DuplicateBand(String),
    TooManySegments { band: String },
    EmptyLabel { band: String, index: usize },
    LabelTooLong { band: String, index: usize },
    EmptyRange { band: String, index: usize },
    OutsideBand { band: String, index: usize },
    Overlap { band: String, index: usize },
    TooLarge,
    Format(String),
}

impl std::fmt::Display for BandPlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownBand(band) => write!(f, "unknown band {band}"),
            Self::DuplicateBand(band) => write!(f, "band {band} appears twice"),
            Self::TooManySegments { band } => {
                write!(
                    f,
                    "band {band} has more than {MAX_SEGMENTS_PER_BAND} segments"
                )
            }
            Self::EmptyLabel { band, index } => write!(f, "{band} segment {index}: empty label"),
            Self::LabelTooLong { band, index } => {
                write!(
                    f,
                    "{band} segment {index}: label longer than {MAX_LABEL_CHARS}"
                )
            }
            Self::EmptyRange { band, index } => {
                write!(f, "{band} segment {index}: start is not below the end")
            }
            Self::OutsideBand { band, index } => {
                write!(f, "{band} segment {index}: outside the band edges")
            }
            Self::Overlap { band, index } => {
                write!(f, "{band} segment {index}: overlaps the previous segment")
            }
            Self::TooLarge => write!(
                f,
                "band plan file is larger than {MAX_PLAN_FILE_BYTES} bytes"
            ),
            Self::Format(detail) => write!(f, "band plan file is not valid: {detail}"),
        }
    }
}

impl std::error::Error for BandPlanError {}

impl BandPlanError {
    /// Band and segment the problem points at, if it points at one.
    pub fn location(&self) -> Option<(&str, Option<usize>)> {
        match self {
            Self::UnknownBand(band)
            | Self::DuplicateBand(band)
            | Self::TooManySegments { band } => Some((band, None)),
            Self::EmptyLabel { band, index }
            | Self::LabelTooLong { band, index }
            | Self::EmptyRange { band, index }
            | Self::OutsideBand { band, index }
            | Self::Overlap { band, index } => Some((band, Some(*index))),
            Self::TooLarge | Self::Format(_) => None,
        }
    }
}

/// IARU region whose band plan a [`BandPlan`] starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IaruRegion {
    /// Europe, Africa, the Middle East and northern Asia.
    #[default]
    Region1,
    /// North and South America.
    Region2,
    /// Asia and the Pacific.
    Region3,
}

impl IaruRegion {
    pub const ALL: [Self; 3] = [Self::Region1, Self::Region2, Self::Region3];

    /// Region number, 1 to 3.
    pub const fn number(self) -> u8 {
        match self {
            Self::Region1 => 1,
            Self::Region2 => 2,
            Self::Region3 => 3,
        }
    }

    /// Domyślny region IARU dla kontynentu stacji operatora.
    ///
    /// Europa i Afryka należą do Regionu 1, Ameryki do Regionu 2, Azja i Oceania
    /// do Regionu 3. Brak danych lub nieznany kontynent daje Region 1.
    pub fn from_continent(continent: &str) -> Self {
        match continent.trim().to_ascii_uppercase().as_str() {
            "NA" | "SA" => Self::Region2,
            "AS" | "OC" | "OCEANIA" => Self::Region3,
            _ => Self::Region1,
        }
    }

    /// Domyślny region IARU z prefiksu znaku wywoławczego, gdy baza DXCC nie zna stacji.
    pub fn from_callsign(callsign: &str) -> Self {
        const R2: &[&str] = &[
            "K", "W", "N", "VE", "VY", "VO", "XE", "PY", "LU", "CE", "CX", "YV", "HK", "OA", "CP",
            "ZP", "HC", "TG", "TI", "HP", "YS",
        ];
        const R3: &[&str] = &[
            "JA", "JB", "JC", "JD", "JE", "JF", "JG", "JH", "JI", "JJ", "JK", "JL", "JM", "JN",
            "JO", "JP", "JQ", "JR", "JS", "7J", "7K", "7L", "7M", "7N", "BY", "BV", "VK", "ZL",
            "DU", "YB", "HS", "9M", "9V", "VU", "4S", "AP", "4F", "3W", "XV", "XU", "8Q",
        ];
        let call = callsign.trim().to_ascii_uppercase();
        if call.starts_with('K') || call.starts_with('W') || call.starts_with('N') {
            return Self::Region2;
        }
        if R2.iter().any(|prefix| call.starts_with(prefix)) {
            return Self::Region2;
        }
        if R3.iter().any(|prefix| call.starts_with(prefix)) {
            return Self::Region3;
        }
        Self::Region1
    }

    /// Wyznacza region IARU dla stacji: najpierw uwzględnia wyjątki prefiksowe Regionu 1
    /// leżące w DXCC na kontynencie azjatyckim (np. Cypr `5B`/`C4`/`H2`/`P3`, Turcja `TA`,
    /// Izrael `4X`/`4Z`, Bliski Wschód, Kaukaz, azjatycka Rosja, Kazachstan, Azja Środkowa,
    /// Mongolia) oraz Hawaje (`KH6`/`KH7`) w Regionie 2, następnie kontynent z `cty.dat`,
    /// a przy jego braku prefiks znaku.
    pub fn for_station(callsign: &str, continent: Option<&str>) -> Self {
        const R1_ASIAN_PREFIXES: &[&str] = &[
            "5B", "C4", "H2", "P3", "TA", "TB", "TC", "YM", "4X", "4Z", "OD", "JY", "YK", "YI",
            "HZ", "7Z", "8Z", "9K", "A4", "A6", "A7", "A9", "7O", "4J", "4K", "4L", "EK", "E4",
            // Azjatycka Rosja (okręgi 8, 9, 0 — IARU Region 1)
            "UA8", "UA9", "UA0", "UB8", "UB9", "UB0", "UC8", "UC9", "UC0", "UD8", "UD9", "UD0",
            "UE8", "UE9", "UE0", "UF8", "UF9", "UF0", "UG8", "UG9", "UG0", "UH8", "UH9", "UH0",
            "UI8", "UI9", "UI0", "RA8", "RA9", "RA0", "RC8", "RC9", "RC0", "RD8", "RD9", "RD0",
            "RF8", "RF9", "RF0", "RG8", "RG9", "RG0", "RJ8", "RJ9", "RJ0", "RK8", "RK9", "RK0",
            "RL8", "RL9", "RL0", "RM8", "RM9", "RM0", "RN8", "RN9", "RN0", "RO8", "RO9", "RO0",
            "RQ8", "RQ9", "RQ0", "RT8", "RT9", "RT0", "RU8", "RU9", "RU0", "RV8", "RV9", "RV0",
            "RW8", "RW9", "RW0", "RX8", "RX9", "RX0", "RY8", "RY9", "RY0", "RZ8", "RZ9", "RZ0",
            "R8", "R9", "R0", "U8", "U9", "U0",
            // Kazachstan, Azja Środkowa i Mongolia (IARU Region 1)
            "UN", "UO", "UP", "UQ", "UK", "EX", "EY", "EZ", "JT", "JU", "JV",
        ];
        const R2_OCEANIC_PREFIXES: &[&str] =
            &["KH6", "KH7", "AH6", "AH7", "NH6", "NH7", "WH6", "WH7"];
        let call = callsign.trim().to_ascii_uppercase();
        if R1_ASIAN_PREFIXES
            .iter()
            .any(|prefix| call.starts_with(prefix))
        {
            return Self::Region1;
        }
        if R2_OCEANIC_PREFIXES
            .iter()
            .any(|prefix| call.starts_with(prefix))
        {
            return Self::Region2;
        }
        if let Some(cont) = continent.map(str::trim).filter(|c| !c.is_empty()) {
            Self::from_continent(cont)
        } else {
            Self::from_callsign(&call)
        }
    }
}

const fn seg(label: &'static str, start_hz: u64, end_hz: u64, mode: SegmentMode) -> BandSegment {
    BandSegment {
        label,
        start_hz,
        end_hz,
        mode,
    }
}

/// Segments of one band in a regional preset.
type RegionalBand = (&'static str, &'static [BandSegment]);

/// IARU Region 2 HF/VHF/UHF band plan (2016 Viña del Mar plan, mapped to the five
/// segment kinds). Bands not listed here (60 m, 30 m, microwaves) use the Region 1
/// segments; 4 m is not an amateur band in Region 2.
static IARU_REGION2_SEGMENTS: &[RegionalBand] = &[
    (
        "160m",
        &[
            seg("CW", 1_800_000, 1_830_000, SegmentMode::Cw),
            seg("CW/DIGI", 1_830_000, 1_840_000, SegmentMode::Data),
            seg("SSB", 1_840_000, 1_999_000, SegmentMode::Ssb),
            seg("BEACON", 1_999_000, 2_000_000, SegmentMode::Beacon),
        ],
    ),
    (
        "80m",
        &[
            seg("CW", 3_500_000, 3_570_000, SegmentMode::Cw),
            seg("DIGI/FT8", 3_570_000, 3_600_000, SegmentMode::Data),
            seg("SSB", 3_600_000, 4_000_000, SegmentMode::Ssb),
        ],
    ),
    (
        "40m",
        &[
            seg("CW", 7_000_000, 7_040_000, SegmentMode::Cw),
            seg("DIGI", 7_040_000, 7_050_000, SegmentMode::Data),
            seg("SSB", 7_050_000, 7_300_000, SegmentMode::Ssb),
        ],
    ),
    (
        "30m",
        &[
            seg("CW", 10_100_000, 10_130_000, SegmentMode::Cw),
            seg("DIGI/FT8", 10_130_000, 10_150_000, SegmentMode::Data),
        ],
    ),
    (
        "60m",
        &[
            seg("USB 1", 5_330_500, 5_333_500, SegmentMode::Ssb),
            seg("USB 2", 5_346_500, 5_349_500, SegmentMode::Ssb),
            seg("USB 3", 5_351_500, 5_366_500, SegmentMode::Ssb),
            seg("USB 4", 5_371_500, 5_374_500, SegmentMode::Ssb),
            seg("USB 5", 5_403_500, 5_406_500, SegmentMode::Ssb),
        ],
    ),
    (
        "20m",
        &[
            seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
            seg("DIGI/FT8", 14_070_000, 14_099_500, SegmentMode::Data),
            seg("BEACON", 14_099_500, 14_100_500, SegmentMode::Beacon),
            seg("DIGI", 14_100_500, 14_112_000, SegmentMode::Data),
            seg("SSB", 14_112_000, 14_350_000, SegmentMode::Ssb),
        ],
    ),
    (
        "17m",
        &[
            seg("CW", 18_068_000, 18_095_000, SegmentMode::Cw),
            seg("DIGI/FT8", 18_095_000, 18_109_500, SegmentMode::Data),
            seg("BEACON", 18_109_500, 18_110_500, SegmentMode::Beacon),
            seg("SSB", 18_110_500, 18_168_000, SegmentMode::Ssb),
        ],
    ),
    (
        "15m",
        &[
            seg("CW", 21_000_000, 21_070_000, SegmentMode::Cw),
            seg("DIGI/FT8", 21_070_000, 21_149_500, SegmentMode::Data),
            seg("BEACON", 21_149_500, 21_150_500, SegmentMode::Beacon),
            seg("SSB", 21_150_500, 21_450_000, SegmentMode::Ssb),
        ],
    ),
    (
        "12m",
        &[
            seg("CW", 24_890_000, 24_915_000, SegmentMode::Cw),
            seg("DIGI/FT8", 24_915_000, 24_929_000, SegmentMode::Data),
            seg("BEACON", 24_929_000, 24_931_000, SegmentMode::Beacon),
            seg("SSB", 24_931_000, 24_990_000, SegmentMode::Ssb),
        ],
    ),
    (
        "10m",
        &[
            seg("CW", 28_000_000, 28_070_000, SegmentMode::Cw),
            seg("DIGI/FT8", 28_070_000, 28_200_000, SegmentMode::Data),
            seg("BEACON", 28_200_000, 28_300_000, SegmentMode::Beacon),
            seg("SSB", 28_300_000, 29_300_000, SegmentMode::Ssb),
            seg("FM", 29_520_000, 29_700_000, SegmentMode::Fm),
        ],
    ),
    (
        "6m",
        &[
            seg("CW", 50_000_000, 50_100_000, SegmentMode::Cw),
            seg("SSB", 50_100_000, 50_300_000, SegmentMode::Ssb),
            seg("DIGI/FT8", 50_300_000, 50_600_000, SegmentMode::Data),
            seg("FM/RPT", 51_000_000, 54_000_000, SegmentMode::Fm),
        ],
    ),
    ("4m", &[]),
    (
        "2m",
        &[
            seg("CW/EME", 144_000_000, 144_100_000, SegmentMode::Cw),
            seg("SSB/CW", 144_100_000, 144_275_000, SegmentMode::Ssb),
            seg("BEACON", 144_275_000, 144_300_000, SegmentMode::Beacon),
            seg("FM/RPT", 145_200_000, 145_500_000, SegmentMode::Fm),
            seg("FM", 146_000_000, 148_000_000, SegmentMode::Fm),
        ],
    ),
    (
        "70cm",
        &[
            seg("CW/EME", 432_000_000, 432_100_000, SegmentMode::Cw),
            seg("SSB/CW", 432_100_000, 432_300_000, SegmentMode::Ssb),
            seg("BEACON", 432_300_000, 432_400_000, SegmentMode::Beacon),
            seg("ATV", 434_000_000, 438_000_000, SegmentMode::Fm),
            seg("FM/RPT", 440_000_000, 450_000_000, SegmentMode::Fm),
        ],
    ),
];

/// IARU Region 3 band plan, mapped to the five segment kinds. 80 m ends at
/// 3.9 MHz and 40 m at 7.2 MHz; 70 cm is 430–440 MHz. Bands not listed here use
/// the Region 1 segments; 4 m is not an amateur band in Region 3.
static IARU_REGION3_SEGMENTS: &[RegionalBand] = &[
    (
        "160m",
        &[
            seg("CW", 1_800_000, 1_830_000, SegmentMode::Cw),
            seg("CW/DIGI", 1_830_000, 1_840_000, SegmentMode::Data),
            seg("SSB", 1_840_000, 2_000_000, SegmentMode::Ssb),
        ],
    ),
    (
        "80m",
        &[
            seg("CW", 3_500_000, 3_570_000, SegmentMode::Cw),
            seg("DIGI/FT8", 3_570_000, 3_600_000, SegmentMode::Data),
            seg("SSB", 3_600_000, 3_900_000, SegmentMode::Ssb),
        ],
    ),
    (
        "40m",
        &[
            seg("CW", 7_000_000, 7_030_000, SegmentMode::Cw),
            seg("DIGI", 7_030_000, 7_040_000, SegmentMode::Data),
            seg("SSB", 7_040_000, 7_200_000, SegmentMode::Ssb),
        ],
    ),
    (
        "30m",
        &[
            seg("CW", 10_100_000, 10_130_000, SegmentMode::Cw),
            seg("DIGI/FT8", 10_130_000, 10_150_000, SegmentMode::Data),
        ],
    ),
    (
        "20m",
        &[
            seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
            seg("DIGI/FT8", 14_070_000, 14_099_000, SegmentMode::Data),
            seg("BEACON", 14_099_000, 14_101_000, SegmentMode::Beacon),
            seg("DIGI", 14_101_000, 14_112_000, SegmentMode::Data),
            seg("SSB", 14_112_000, 14_350_000, SegmentMode::Ssb),
        ],
    ),
    (
        "17m",
        &[
            seg("CW", 18_068_000, 18_095_000, SegmentMode::Cw),
            seg("DIGI/FT8", 18_095_000, 18_109_000, SegmentMode::Data),
            seg("BEACON", 18_109_000, 18_111_000, SegmentMode::Beacon),
            seg("SSB", 18_111_000, 18_168_000, SegmentMode::Ssb),
        ],
    ),
    (
        "15m",
        &[
            seg("CW", 21_000_000, 21_070_000, SegmentMode::Cw),
            seg("DIGI/FT8", 21_070_000, 21_125_000, SegmentMode::Data),
            seg("BEACON", 21_149_000, 21_151_000, SegmentMode::Beacon),
            seg("SSB", 21_151_000, 21_450_000, SegmentMode::Ssb),
        ],
    ),
    (
        "12m",
        &[
            seg("CW", 24_890_000, 24_915_000, SegmentMode::Cw),
            seg("DIGI/FT8", 24_915_000, 24_929_000, SegmentMode::Data),
            seg("BEACON", 24_929_000, 24_931_000, SegmentMode::Beacon),
            seg("SSB", 24_931_000, 24_990_000, SegmentMode::Ssb),
        ],
    ),
    (
        "10m",
        &[
            seg("CW", 28_000_000, 28_070_000, SegmentMode::Cw),
            seg("DIGI/FT8", 28_070_000, 28_190_000, SegmentMode::Data),
            seg("BEACON", 28_190_000, 28_200_000, SegmentMode::Beacon),
            seg("SSB", 28_200_000, 29_300_000, SegmentMode::Ssb),
            seg("FM", 29_510_000, 29_700_000, SegmentMode::Fm),
        ],
    ),
    (
        "6m",
        &[
            seg("CW", 50_000_000, 50_100_000, SegmentMode::Cw),
            seg("SSB", 50_100_000, 50_300_000, SegmentMode::Ssb),
            seg("DIGI/FT8", 50_300_000, 50_600_000, SegmentMode::Data),
            seg("FM/RPT", 51_000_000, 54_000_000, SegmentMode::Fm),
        ],
    ),
    ("4m", &[]),
    (
        "2m",
        &[
            seg("CW", 144_000_000, 144_100_000, SegmentMode::Cw),
            seg("SSB/CW", 144_100_000, 144_400_000, SegmentMode::Ssb),
            seg("BEACON", 144_400_000, 144_500_000, SegmentMode::Beacon),
            seg("FM", 145_000_000, 145_800_000, SegmentMode::Fm),
            seg("FM/RPT", 146_000_000, 148_000_000, SegmentMode::Fm),
        ],
    ),
    (
        "70cm",
        &[
            seg("CW", 432_000_000, 432_100_000, SegmentMode::Cw),
            seg("SSB/CW", 432_100_000, 432_400_000, SegmentMode::Ssb),
            seg("BEACON", 432_400_000, 432_500_000, SegmentMode::Beacon),
            seg("FM/RPT", 438_000_000, 440_000_000, SegmentMode::Fm),
        ],
    ),
];

fn plan_segments(segments: &[BandSegment]) -> Vec<PlanSegment> {
    segments
        .iter()
        .map(|seg| PlanSegment {
            label: seg.label.to_string(),
            start_hz: seg.start_hz,
            end_hz: seg.end_hz,
            mode: seg.mode,
        })
        .collect()
}

/// Built-in plan of `region`: every band of [`AMATEUR_BANDS`], in its order.
fn regional_plan(region: IaruRegion, table: &[RegionalBand]) -> BandPlan {
    BandPlan {
        region,
        bands: AMATEUR_BANDS
            .iter()
            .map(|band| {
                let segments = table
                    .iter()
                    .find(|(name, _)| *name == band.name)
                    .map_or(band.segments, |(_, segments)| *segments);
                PlanBand {
                    name: band.name.to_string(),
                    segments: plan_segments(segments),
                }
            })
            .collect(),
    }
}

static IARU_REGION1: LazyLock<BandPlan> = LazyLock::new(|| regional_plan(IaruRegion::Region1, &[]));
static IARU_REGION2: LazyLock<BandPlan> =
    LazyLock::new(|| regional_plan(IaruRegion::Region2, IARU_REGION2_SEGMENTS));
static IARU_REGION3: LazyLock<BandPlan> =
    LazyLock::new(|| regional_plan(IaruRegion::Region3, IARU_REGION3_SEGMENTS));

/// Mode a segment suggests at `freq_hz`; phone below 10 MHz is LSB except on 60 m.
fn suggested_mode_for(mode: SegmentMode, freq_hz: u64) -> &'static str {
    match mode {
        SegmentMode::Cw | SegmentMode::Beacon => "CW",
        SegmentMode::Data => "FT8",
        SegmentMode::Fm => "FM",
        SegmentMode::Ssb => {
            if freq_hz < 10_000_000 && !(5_060_000..=5_450_000).contains(&freq_hz) {
                "LSB"
            } else {
                "USB"
            }
        }
    }
}

impl BandPlan {
    /// The built-in IARU Region 1 plan.
    pub fn iaru_region1() -> &'static Self {
        &IARU_REGION1
    }

    /// The built-in plan of an IARU region.
    pub fn iaru(region: IaruRegion) -> &'static Self {
        match region {
            IaruRegion::Region1 => &IARU_REGION1,
            IaruRegion::Region2 => &IARU_REGION2,
            IaruRegion::Region3 => &IARU_REGION3,
        }
    }

    pub fn band(&self, name: &str) -> Option<&PlanBand> {
        self.bands.iter().find(|b| b.name == name)
    }

    pub fn band_mut(&mut self, name: &str) -> Option<&mut PlanBand> {
        self.bands.iter_mut().find(|b| b.name == name)
    }

    /// First segment containing `freq_hz`.
    pub fn segment_at(&self, freq_hz: u64) -> Option<&PlanSegment> {
        let band = get_band_by_freq(freq_hz)?;
        self.band(band.name)?
            .segments
            .iter()
            .find(|seg| (seg.start_hz..=seg.end_hz).contains(&freq_hz))
    }

    /// Suggested mode (`CW`, `FT8`, `LSB`, `USB`, `FM`) at `freq_hz`.
    pub fn suggested_mode(&self, freq_hz: u64) -> Option<&'static str> {
        self.segment_at(freq_hz)
            .map(|seg| suggested_mode_for(seg.mode, freq_hz))
    }

    /// Restores one band to the built-in segments of the plan's region.
    pub fn reset_band(&mut self, name: &str) {
        let source = Self::iaru(self.region).band(name);
        if let (Some(target), Some(source)) = (self.band_mut(name), source) {
            target.segments.clone_from(&source.segments);
        }
    }

    /// Puts bands in the order of [`AMATEUR_BANDS`], adds missing bands with the
    /// built-in segments of the plan's region, trims labels and sorts segments by
    /// frequency.
    pub fn normalize(&mut self) {
        for band in &Self::iaru(self.region).bands {
            if self.band(&band.name).is_none() {
                self.bands.push(band.clone());
            }
        }
        let position = |name: &str| {
            AMATEUR_BANDS
                .iter()
                .position(|b| b.name == name)
                .unwrap_or(usize::MAX)
        };
        self.bands.sort_by_key(|b| position(&b.name));
        for band in &mut self.bands {
            for seg in &mut band.segments {
                let trimmed = seg.label.trim();
                if trimmed.len() != seg.label.len() {
                    seg.label = trimmed.to_string();
                }
            }
            band.segments.sort_by_key(|seg| (seg.start_hz, seg.end_hz));
        }
    }

    /// Checks band names, segment labels and ranges. Segments must be sorted and
    /// may touch but not overlap.
    pub fn validate(&self) -> Result<(), BandPlanError> {
        let mut seen: Vec<&str> = Vec::with_capacity(self.bands.len());
        for band in &self.bands {
            let Some(def) = get_band_by_name(&band.name).filter(|d| d.name == band.name) else {
                return Err(BandPlanError::UnknownBand(band.name.clone()));
            };
            if seen.contains(&def.name) {
                return Err(BandPlanError::DuplicateBand(band.name.clone()));
            }
            seen.push(def.name);
            if band.segments.len() > MAX_SEGMENTS_PER_BAND {
                return Err(BandPlanError::TooManySegments {
                    band: band.name.clone(),
                });
            }
            let mut previous_end = None;
            for (index, seg) in band.segments.iter().enumerate() {
                let at = || (band.name.clone(), index);
                let label = seg.label.trim();
                if label.is_empty() {
                    let (band, index) = at();
                    return Err(BandPlanError::EmptyLabel { band, index });
                }
                if label.chars().count() > MAX_LABEL_CHARS || label.chars().any(char::is_control) {
                    let (band, index) = at();
                    return Err(BandPlanError::LabelTooLong { band, index });
                }
                if seg.start_hz >= seg.end_hz {
                    let (band, index) = at();
                    return Err(BandPlanError::EmptyRange { band, index });
                }
                if seg.start_hz < def.min_freq_hz || seg.end_hz > def.max_freq_hz {
                    let (band, index) = at();
                    return Err(BandPlanError::OutsideBand { band, index });
                }
                if previous_end.is_some_and(|end| seg.start_hz < end) {
                    let (band, index) = at();
                    return Err(BandPlanError::Overlap { band, index });
                }
                previous_end = Some(seg.end_hz);
            }
        }
        Ok(())
    }

    /// Reads a plan saved by [`BandPlan::to_json`]; the result is normalized and valid.
    pub fn from_json(text: &str) -> Result<Self, BandPlanError> {
        if text.len() as u64 > MAX_PLAN_FILE_BYTES {
            return Err(BandPlanError::TooLarge);
        }
        let mut plan: Self =
            serde_json::from_str(text).map_err(|e| BandPlanError::Format(e.to_string()))?;
        plan.normalize();
        plan.validate()?;
        Ok(plan)
    }

    pub fn to_json(&self) -> Result<String, BandPlanError> {
        serde_json::to_string_pretty(self).map_err(|e| BandPlanError::Format(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_buttons_split_and_sideband_stay_inside_amateur_bands() {
        for (name, hz) in BAND_BUTTONS {
            let band = get_band_by_freq(hz).expect(name);
            assert_eq!((band.name, band_button_hz(band)), (name, hz));
        }
        assert_eq!(same_band_tx(14_195_000, 14_205_000), Some(14_205_000));
        assert_eq!(same_band_tx(14_195_000, 14_351_000), None);
        assert_eq!(same_band_tx(14_195_000, 21_205_000), None);
        assert_eq!(same_band_tx(14_400_000, 14_205_000), None);
        for (hz, sideband) in [
            (3_710_000, "LSB"),
            (5_354_000, "USB"),
            (7_150_000, "LSB"),
            (14_195_000, "USB"),
        ] {
            assert_eq!(ssb_sideband(hz), sideband);
        }
    }

    fn plan_20m(segments: Vec<PlanSegment>) -> BandPlan {
        let mut plan = BandPlan::iaru_region1().clone();
        plan.band_mut("20m").unwrap().segments = segments;
        plan
    }

    fn seg(label: &str, start_hz: u64, end_hz: u64, mode: SegmentMode) -> PlanSegment {
        PlanSegment {
            label: label.to_string(),
            start_hz,
            end_hz,
            mode,
        }
    }

    #[test]
    fn built_in_plan_matches_the_static_table_and_is_valid() {
        let plan = BandPlan::iaru_region1();
        assert_eq!(plan.bands.len(), AMATEUR_BANDS.len());
        assert_eq!(plan.validate(), Ok(()));
        for freq in [
            1_830_000,
            3_573_000,
            7_150_000,
            14_074_000,
            14_250_000,
            145_500_000,
        ] {
            assert_eq!(plan.suggested_mode(freq), get_suggested_mode(freq));
        }
        assert_eq!(plan.suggested_mode(14_250_000), Some("USB"));
        assert_eq!(plan.suggested_mode(5_357_000), Some("USB"));
        assert_eq!(plan.suggested_mode(16_000_000), None);
    }

    #[test]
    fn user_segments_change_the_suggested_mode() {
        let plan = plan_20m(vec![
            seg("CW", 14_000_000, 14_100_000, SegmentMode::Cw),
            seg("FT8", 14_100_000, 14_120_000, SegmentMode::Data),
        ]);
        assert_eq!(plan.validate(), Ok(()));
        assert_eq!(plan.suggested_mode(14_090_000), Some("CW"));
        assert_eq!(plan.suggested_mode(14_110_000), Some("FT8"));
        assert_eq!(plan.suggested_mode(14_250_000), None);
    }

    #[test]
    fn validation_points_at_the_broken_segment() {
        let at = |segments, expected: BandPlanError| {
            let err = plan_20m(segments).validate().unwrap_err();
            assert_eq!(err, expected);
            assert_eq!(err.location(), Some(("20m", Some(1))));
        };
        let band = || "20m".to_string();
        at(
            vec![
                seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
                seg(" ", 14_070_000, 14_100_000, SegmentMode::Data),
            ],
            BandPlanError::EmptyLabel {
                band: band(),
                index: 1,
            },
        );
        at(
            vec![
                seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
                seg("DIGI", 14_090_000, 14_090_000, SegmentMode::Data),
            ],
            BandPlanError::EmptyRange {
                band: band(),
                index: 1,
            },
        );
        at(
            vec![
                seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
                seg("SSB", 14_100_000, 14_400_000, SegmentMode::Ssb),
            ],
            BandPlanError::OutsideBand {
                band: band(),
                index: 1,
            },
        );
        at(
            vec![
                seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
                seg("DIGI", 14_060_000, 14_100_000, SegmentMode::Data),
            ],
            BandPlanError::Overlap {
                band: band(),
                index: 1,
            },
        );
        at(
            vec![
                seg("CW", 14_000_000, 14_070_000, SegmentMode::Cw),
                seg(
                    &"X".repeat(MAX_LABEL_CHARS + 1),
                    14_070_000,
                    14_100_000,
                    SegmentMode::Data,
                ),
            ],
            BandPlanError::LabelTooLong {
                band: band(),
                index: 1,
            },
        );
        let many = (0..=MAX_SEGMENTS_PER_BAND as u64)
            .map(|i| {
                seg(
                    "CW",
                    14_000_000 + i * 1000,
                    14_000_500 + i * 1000,
                    SegmentMode::Cw,
                )
            })
            .collect();
        assert_eq!(
            plan_20m(many).validate(),
            Err(BandPlanError::TooManySegments { band: band() })
        );
    }

    #[test]
    fn band_names_must_be_known_and_unique() {
        let mut plan = BandPlan::iaru_region1().clone();
        plan.bands.push(PlanBand {
            name: "20m".to_string(),
            segments: vec![],
        });
        assert_eq!(
            plan.validate(),
            Err(BandPlanError::DuplicateBand("20m".to_string()))
        );
        let unknown = BandPlan {
            region: IaruRegion::Region1,
            bands: vec![PlanBand {
                name: "11m".to_string(),
                segments: vec![],
            }],
        };
        assert_eq!(
            unknown.validate(),
            Err(BandPlanError::UnknownBand("11m".to_string()))
        );
        // Wielkość liter musi się zgadzać, bo nazwa trafia do ADIF.
        let upper = BandPlan {
            region: IaruRegion::Region1,
            bands: vec![PlanBand {
                name: "20M".to_string(),
                segments: vec![],
            }],
        };
        assert!(upper.validate().is_err());
    }

    #[test]
    fn json_round_trip_normalizes_a_partial_plan() {
        let text = r#"{"bands":[{"name":"20m","segments":[
            {"label":" SSB ","start_hz":14100000,"end_hz":14350000,"mode":"ssb"},
            {"label":"CW","start_hz":14000000,"end_hz":14100000,"mode":"cw"}]}]}"#;
        let plan = BandPlan::from_json(text).unwrap();
        assert_eq!(plan.bands.len(), AMATEUR_BANDS.len());
        let index = plan
            .bands
            .iter()
            .position(|band| band.name == "20m")
            .expect("20m band");
        assert_eq!(plan.bands[index].name, "20m");
        let labels: Vec<&str> = plan
            .band("20m")
            .unwrap()
            .segments
            .iter()
            .map(|s| s.label.as_str())
            .collect();
        assert_eq!(labels, ["CW", "SSB"]);
        assert_eq!(plan.band("40m"), BandPlan::iaru_region1().band("40m"));
        assert_eq!(BandPlan::from_json(&plan.to_json().unwrap()), Ok(plan));
    }

    #[test]
    fn json_import_rejects_garbage_and_oversized_files() {
        assert!(matches!(
            BandPlan::from_json("not json"),
            Err(BandPlanError::Format(_))
        ));
        assert!(matches!(
            BandPlan::from_json(
                r#"{"bands":[{"name":"20m","segments":[{"label":"X","start_hz":1,"end_hz":2,"mode":"psk"}]}]}"#
            ),
            Err(BandPlanError::Format(_))
        ));
        let huge = " ".repeat(MAX_PLAN_FILE_BYTES as usize + 1);
        assert_eq!(BandPlan::from_json(&huge), Err(BandPlanError::TooLarge));
        assert!(matches!(
            BandPlan::from_json(
                r#"{"bands":[{"name":"20m","segments":[{"label":"X","start_hz":7000000,"end_hz":7100000,"mode":"cw"}]}]}"#
            ),
            Err(BandPlanError::OutsideBand { .. })
        ));
    }

    #[test]
    fn reset_band_restores_only_that_band() {
        let mut plan = plan_20m(vec![seg("CW", 14_000_000, 14_350_000, SegmentMode::Cw)]);
        plan.band_mut("40m").unwrap().segments.clear();
        plan.reset_band("20m");
        assert_eq!(plan.band("20m"), BandPlan::iaru_region1().band("20m"));
        assert_eq!(plan.band("40m").unwrap().segments, []);
    }

    #[test]
    fn test_band_lookup() {
        let band20 = get_band_by_freq(14_195_000).unwrap();
        assert_eq!(band20.name, "20m");

        let band40 = get_band_by_name("40m").unwrap();
        assert_eq!(band40.default_freq_hz, 7_150_000);

        let band2m = get_band_by_freq(144_300_000).unwrap();
        assert_eq!(band2m.name, "2m");

        let band13cm = get_band_by_freq(2_400_050_000).unwrap();
        assert_eq!(band13cm.name, "13cm");

        let band3cm = get_band_by_freq(10_489_500_000).unwrap();
        assert_eq!(band3cm.name, "3cm");

        assert!(get_band_by_freq(100_000).is_none());
    }

    #[test]
    fn test_band_boundaries_are_inclusive() {
        // Dolna i górna granica pasma 20m muszą być włączone
        assert_eq!(get_band_by_freq(14_000_000).unwrap().name, "20m");
        assert_eq!(get_band_by_freq(14_350_000).unwrap().name, "20m");

        // Tuż poniżej / powyżej granic pasm — luka między pasmami (brak pasma)
        assert!(get_band_by_freq(14_350_001).is_none());
        assert!(get_band_by_freq(1_799_999).is_none());
    }

    #[test]
    fn test_band_gaps_return_other_band() {
        // 2.0..3.5 MHz to luka (brak pasma) -> None
        assert!(get_band_by_freq(2_500_000).is_none());
        // 14.35..18.068 MHz luka
        assert!(get_band_by_freq(16_000_000).is_none());
        // Pasmo 60m obejmuje zakres ADIF 5.06..5.45 MHz.
        assert_eq!(get_band_by_freq(5_357_000).unwrap().name, "60m");
        assert_eq!(get_band_by_freq(5_400_000).unwrap().name, "60m");
        assert!(get_band_by_freq(5_500_000).is_none());
    }

    #[test]
    fn test_band_name_lookup_is_case_insensitive() {
        assert!(get_band_by_name("20M").is_some());
        assert!(get_band_by_name("2m").is_some());
        assert!(get_band_by_name("").is_none());
        assert!(get_band_by_name("unknown").is_none());
    }

    #[test]
    fn test_zero_freq_is_out_of_band() {
        assert!(get_band_by_freq(0).is_none());
    }

    /// Integralność presetów: każde pasmo raz, w kolejności tabeli, wycinki
    /// posortowane, rozłączne i w granicach pasma.
    #[test]
    fn every_regional_preset_is_complete_sorted_and_inside_the_band_edges() {
        for region in IaruRegion::ALL {
            let plan = BandPlan::iaru(region);
            assert_eq!(plan.region, region);
            assert_eq!(plan.validate(), Ok(()), "{region:?}");
            let names: Vec<&str> = plan.bands.iter().map(|b| b.name.as_str()).collect();
            let expected: Vec<&str> = AMATEUR_BANDS.iter().map(|b| b.name).collect();
            assert_eq!(names, expected, "{region:?}");
            for (band, def) in plan.bands.iter().zip(AMATEUR_BANDS) {
                for pair in band.segments.windows(2) {
                    assert!(
                        pair[0].end_hz <= pair[1].start_hz,
                        "{region:?} {}: {} overlaps {}",
                        band.name,
                        pair[0].label,
                        pair[1].label
                    );
                }
                for seg in &band.segments {
                    assert!(seg.start_hz < seg.end_hz, "{region:?} {}", seg.label);
                    assert!(
                        seg.start_hz >= def.min_freq_hz && seg.end_hz <= def.max_freq_hz,
                        "{region:?} {} {} outside {}–{}",
                        band.name,
                        seg.label,
                        def.min_freq_hz,
                        def.max_freq_hz
                    );
                }
            }
            // Zapis i odczyt zachowują region i wycinki.
            let reloaded = BandPlan::from_json(&plan.to_json().unwrap()).unwrap();
            assert_eq!(&reloaded, plan);
        }
    }

    #[test]
    fn region_presets_follow_the_regional_band_edges() {
        let r1 = BandPlan::iaru(IaruRegion::Region1);
        let r2 = BandPlan::iaru(IaruRegion::Region2);
        let r3 = BandPlan::iaru(IaruRegion::Region3);
        let top = |plan: &BandPlan, band: &str| {
            plan.band(band)
                .and_then(|b| b.segments.last())
                .map(|s| s.end_hz)
        };
        // Region 1 pozostaje taki, jak przed wprowadzeniem regionów.
        for (band, def) in r1.bands.iter().zip(AMATEUR_BANDS) {
            assert_eq!(band.segments, plan_segments(def.segments));
        }
        assert_eq!(top(r1, "80m"), Some(3_800_000));
        assert_eq!(top(r1, "40m"), Some(7_200_000));
        // Region 2: 80 m do 4 MHz, 40 m do 7,3 MHz, 2 m do 148 MHz, 70 cm do 450 MHz.
        assert_eq!(top(r2, "80m"), Some(4_000_000));
        assert_eq!(top(r2, "40m"), Some(7_300_000));
        assert_eq!(top(r2, "2m"), Some(148_000_000));
        assert_eq!(top(r2, "70cm"), Some(450_000_000));
        // Region 3: 80 m do 3,9 MHz, 40 m do 7,2 MHz, 70 cm do 440 MHz.
        assert_eq!(top(r3, "80m"), Some(3_900_000));
        assert_eq!(top(r3, "40m"), Some(7_200_000));
        assert_eq!(top(r3, "70cm"), Some(440_000_000));
        // 4 m nie jest pasmem amatorskim w Regionach 2 i 3.
        assert_eq!(r2.band("4m").unwrap().segments, []);
        assert_eq!(r3.band("4m").unwrap().segments, []);
        // Wspólne pasma (30 m, mikrofale) mają wycinki Regionu 1; 60 m ma w R2
        // własne kanały US.
        for band in ["30m", "23cm", "13cm", "3cm"] {
            assert_eq!(r2.band(band), r1.band(band), "{band}");
            assert_eq!(r3.band(band), r1.band(band), "{band}");
        }
        assert_ne!(r2.band("60m"), r1.band("60m"));
        // Sugerowana emisja w zakresach istniejących tylko poza Regionem 1.
        assert_eq!(r2.suggested_mode(3_900_000), Some("LSB"));
        assert_eq!(r2.suggested_mode(7_250_000), Some("LSB"));
        assert_eq!(r2.suggested_mode(146_520_000), Some("FM"));
        assert_eq!(r1.suggested_mode(3_900_000), None);
        assert_eq!(r3.suggested_mode(7_250_000), None);
        assert_eq!(r3.suggested_mode(14_074_000), Some("FT8"));
    }

    #[test]
    fn widened_band_edges_give_adif_band_names_for_every_region() {
        assert_eq!(freq_khz_to_band(3_950.0), Some("80m"));
        assert_eq!(freq_khz_to_band(7_250.0), Some("40m"));
        assert_eq!(freq_khz_to_band(53_000.0), Some("6m"));
        assert_eq!(freq_khz_to_band(146_520.0), Some("2m"));
        assert_eq!(freq_khz_to_band(446_000.0), Some("70cm"));
        assert_eq!(freq_khz_to_band(4_000.001), None);
        assert_eq!(freq_khz_to_band(7_300.001), None);
        assert_eq!(freq_khz_to_band(148_000.001), None);
        assert_eq!(freq_khz_to_band(419_999.0), None);
    }

    #[test]
    fn the_plan_region_drives_reset_and_missing_bands() {
        let mut plan = BandPlan::iaru(IaruRegion::Region2).clone();
        plan.band_mut("40m").unwrap().segments.clear();
        plan.reset_band("40m");
        assert_eq!(
            plan.band("40m"),
            BandPlan::iaru(IaruRegion::Region2).band("40m")
        );

        // Plik z regionem 3 i jednym pasmem: brakujące pasma pochodzą z Regionu 3.
        let text = r#"{"region":"region3","bands":[{"name":"20m","segments":[
            {"label":"CW","start_hz":14000000,"end_hz":14100000,"mode":"cw"}]}]}"#;
        let plan = BandPlan::from_json(text).unwrap();
        assert_eq!(plan.region, IaruRegion::Region3);
        assert_eq!(
            plan.band("40m"),
            BandPlan::iaru(IaruRegion::Region3).band("40m")
        );

        // Plik zapisany przed wprowadzeniem regionów to Region 1.
        let legacy = r#"{"bands":[]}"#;
        let plan = BandPlan::from_json(legacy).unwrap();
        assert_eq!(&plan, BandPlan::iaru_region1());
        assert_eq!(IaruRegion::Region3.number(), 3);
    }

    #[test]
    fn h13_region1_presets_follow_the_iaru_plan() {
        let r1 = BandPlan::iaru(IaruRegion::Region1);
        let segments = |band: &str| r1.band(band).expect(band).segments.clone();
        let start_of = |band: &str, label: &str| {
            segments(band)
                .into_iter()
                .find(|segment| segment.label == label)
                .map(|segment| segment.start_hz)
        };

        assert_eq!(start_of("160m", "CW"), Some(1_810_000));
        assert_eq!(start_of("160m", "SSB"), Some(1_843_000));
        assert_eq!(start_of("17m", "IBP BEACON"), Some(18_109_000));
        let ibp = segments("17m")
            .into_iter()
            .find(|segment| segment.label == "IBP BEACON")
            .expect("IBP segment");
        assert_eq!((ibp.start_hz, ibp.end_hz), (18_109_000, 18_111_000));
        assert_eq!(start_of("10m", "SSB"), Some(28_300_000));
    }

    #[test]
    fn h13_region2_and_region3_presets_follow_the_regional_plans() {
        let r2 = BandPlan::iaru(IaruRegion::Region2);
        let r3 = BandPlan::iaru(IaruRegion::Region3);
        let find = |plan: &BandPlan, band: &str, label: &str| {
            plan.band(band)
                .expect(band)
                .segments
                .iter()
                .find(|segment| segment.label == label)
                .map(|segment| (segment.start_hz, segment.end_hz))
        };

        assert_eq!(find(r2, "10m", "BEACON"), Some((28_200_000, 28_300_000)));
        assert_eq!(
            find(r2, "10m", "SSB").map(|(start, _)| start),
            Some(28_300_000)
        );
        assert_eq!(
            find(r2, "40m", "SSB").map(|(start, _)| start),
            Some(7_050_000)
        );
        assert_eq!(find(r2, "30m", "CW"), Some((10_100_000, 10_130_000)));
        assert_eq!(
            find(r2, "60m", "USB 1").map(|(start, _)| start),
            Some(5_330_500)
        );
        assert_eq!(find(r2, "70cm", "ATV"), Some((434_000_000, 438_000_000)));
        assert!(r3.band("30m").is_some_and(|band| !band.segments.is_empty()));
    }

    #[test]
    fn h13_region_follows_the_station_continent() {
        assert_eq!(IaruRegion::from_continent("EU"), IaruRegion::Region1);
        assert_eq!(IaruRegion::from_continent("AF"), IaruRegion::Region1);
        assert_eq!(IaruRegion::from_continent("NA"), IaruRegion::Region2);
        assert_eq!(IaruRegion::from_continent("SA"), IaruRegion::Region2);
        assert_eq!(IaruRegion::from_continent("AS"), IaruRegion::Region3);
        assert_eq!(IaruRegion::from_continent("OC"), IaruRegion::Region3);
        assert_eq!(IaruRegion::from_continent(""), IaruRegion::Region1);
        assert_eq!(IaruRegion::from_continent("XX"), IaruRegion::Region1);
        assert_eq!(IaruRegion::from_callsign("SP6INA"), IaruRegion::Region1);
        assert_eq!(IaruRegion::from_callsign("K1ABC"), IaruRegion::Region2);
        assert_eq!(IaruRegion::from_callsign("W6ABC"), IaruRegion::Region2);
        assert_eq!(IaruRegion::from_callsign("JA1ABC"), IaruRegion::Region3);
        assert_eq!(IaruRegion::from_callsign("5B4ABC"), IaruRegion::Region1);
    }

    #[test]
    fn sixty_meter_ssb_always_suggests_usb_and_160m_starts_per_region() {
        for freq_hz in [5_330_500, 5_346_500, 5_357_000, 5_371_500, 5_403_500] {
            assert_eq!(
                suggested_mode_for(SegmentMode::Ssb, freq_hz),
                "USB",
                "60 m channel {freq_hz} Hz must suggest USB"
            );
        }

        let r1_160 = BandPlan::iaru(IaruRegion::Region1)
            .band("160m")
            .expect("R1 160m");
        assert_eq!(r1_160.segments[0].start_hz, 1_810_000);

        let r2_160 = BandPlan::iaru(IaruRegion::Region2)
            .band("160m")
            .expect("R2 160m");
        assert_eq!(r2_160.segments[0].start_hz, 1_800_000);

        let r3_160 = BandPlan::iaru(IaruRegion::Region3)
            .band("160m")
            .expect("R3 160m");
        assert_eq!(r3_160.segments[0].start_hz, 1_800_000);
    }

    #[test]
    fn cyprus_5b_stays_region1_even_with_asian_cty_continent() {
        assert_eq!(
            IaruRegion::for_station("5B4ABC", Some("AS")),
            IaruRegion::Region1
        );
        assert_eq!(
            IaruRegion::for_station("JA1ABC", Some("AS")),
            IaruRegion::Region3
        );
        assert_eq!(
            IaruRegion::for_station("W1AW", Some("NA")),
            IaruRegion::Region2
        );

        let r2 = BandPlan::iaru(IaruRegion::Region2).clone();
        let r3 = BandPlan::iaru(IaruRegion::Region3).clone();
        let mut cfg = crate::core::station::AppConfig::default();
        cfg.bandplan = (r2 != *BandPlan::iaru_region1()).then_some(r2);
        assert_eq!(cfg.active_bandplan().region, IaruRegion::Region2);
        cfg.bandplan = (r3 != *BandPlan::iaru_region1()).then_some(r3);
        assert_eq!(cfg.active_bandplan().region, IaruRegion::Region3);
    }

    #[test]
    fn asian_russia_central_asia_mongolia_region1_and_hawaii_region2() {
        for call in [
            "UA9ABC", "UA0XYZ", "R8AA", "R9BB", "R0CC", "UN7AA", "UP0L", "UK8AA", "EX8AA", "EY8MM",
            "EZ8AA", "JT1CO",
        ] {
            assert_eq!(
                IaruRegion::for_station(call, Some("AS")),
                IaruRegion::Region1,
                "{call} must map to IARU Region 1"
            );
        }
        for call in ["KH6LC", "KH7M", "WH6ABC"] {
            assert_eq!(
                IaruRegion::for_station(call, Some("OC")),
                IaruRegion::Region2,
                "{call} must map to IARU Region 2"
            );
        }
    }
}
