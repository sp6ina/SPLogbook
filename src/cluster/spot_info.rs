// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt informacji ze spotu klastra: emisja i praca split (`UP 2`, `QSX 14025`).
//!
//! Komentarz jest dzielony na słowa, więc `UP` w `GROUP` ani `CW` w `CWOPS` niczego nie
//! oznaczają. Emisję bez podpowiedzi w komentarzu wyznacza segment planu pasma.

use crate::cluster::telnet::DxSpot;
use crate::core::bandplan::{BandPlan, get_band_by_freq};

/// Emisja stacji ze spotu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotMode {
    Cw,
    Ssb,
    Fm,
    Am,
    /// Emisja cyfrowa pod nazwą ADIF (`FT8`, `FT4`, `RTTY`, `PSK31`, `JS8`, `SSTV`…).
    Digital(String),
}

impl SpotMode {
    /// Nazwa emisji do dziennika (`SSB` rozdzielone na `LSB`/`USB` według pasma).
    pub fn log_mode(&self) -> &str {
        match self {
            Self::Cw => "CW",
            Self::Ssb => "SSB",
            Self::Fm => "FM",
            Self::Am => "AM",
            Self::Digital(mode) => mode,
        }
    }

    /// Emisja radia i typowa szerokość filtra (Hz). Emisje cyfrowe ustawia program cyfrowy
    /// (WSJT-X, fldigi), nie logger, więc dla nich radio nie jest przestawiane.
    pub fn rig_setting(&self, freq_hz: u64) -> Option<(&'static str, u32)> {
        match self {
            Self::Cw => Some(("CW", 500)),
            // Konwencja: poniżej 10 MHz LSB, wyżej USB (z wyjątkiem 60 m, gdzie zawsze USB).
            Self::Ssb if freq_hz < 10_000_000 && !(5_000_000..5_500_000).contains(&freq_hz) => {
                Some(("LSB", 2700))
            }
            Self::Ssb => Some(("USB", 2700)),
            Self::Fm => Some(("FM", 12_000)),
            Self::Am => Some(("AM", 6000)),
            Self::Digital(_) => None,
        }
    }

    /// Czy to emisja, którą ukrywa filtr FT8 listy klastra i oznacza [`DxSpot::is_ft8`].
    pub fn is_ft8_family(&self) -> bool {
        matches!(self, Self::Digital(mode) if FT8_FAMILY.contains(&mode.as_str()))
    }
}

/// Emisje, które węzły i programy piszą też bez odstępu (`FT8/-10dB`).
const FT8_FAMILY: [&str; 3] = ["FT8", "FT4", "JS8"];

/// Kolory spotów na panoramie SDR (ARGB): nowe DXCC, nowe pasmo, nowa emisja,
/// stacja zrobiona i pozostałe.
pub const SDR_COLOR_NEW_DXCC: u32 = 0xFFFF_3B30;
pub const SDR_COLOR_NEW_BAND: u32 = 0xFFFF_A500;
pub const SDR_COLOR_NEW_MODE: u32 = 0xFF4A_A3FF;
pub const SDR_COLOR_WORKED: u32 = 0xFF8C_8C8C;
pub const SDR_COLOR_OTHER: u32 = 0xFFFF_FFFF;
/// Kolory spotów na panoramie SDR w zawodach (ARGB). Duplikat i stacja, która się nie liczy,
/// mają [`SDR_COLOR_WORKED`].
pub const SDR_COLOR_DOUBLE_MULT: u32 = 0xFF34_C759;
pub const SDR_COLOR_MULT: u32 = 0xFFFF_3B30;
pub const SDR_COLOR_POSSIBLE_MULT: u32 = 0xFFFF_A500;
pub const SDR_COLOR_NEW_QSO: u32 = 0xFF4A_A3FF;

/// Częstotliwość spotu (kHz) w Hz.
pub fn spot_freq_hz(frequency_khz: f64) -> u64 {
    if frequency_khz.is_finite() && frequency_khz > 0.0 {
        (frequency_khz * 1000.0).round() as u64
    } else {
        0
    }
}

/// Kategoria filtra listy spotów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotCategory {
    Cw,
    Phone,
    Digital,
}

/// Kategoria spotu z jego emisji ([`mode_of`]); w segmencie danych planu pasma spot jest
/// cyfrowy, nawet gdy nie wiadomo, jaką emisją.
pub fn category_of(spot: &DxSpot, plan: &BandPlan) -> Option<SpotCategory> {
    category(
        mode_of(spot, plan).as_ref(),
        spot_freq_hz(spot.frequency_khz),
        plan,
    )
}

fn category(mode: Option<&SpotMode>, freq_hz: u64, plan: &BandPlan) -> Option<SpotCategory> {
    match mode {
        Some(SpotMode::Cw) => Some(SpotCategory::Cw),
        Some(SpotMode::Ssb | SpotMode::Fm | SpotMode::Am) => Some(SpotCategory::Phone),
        Some(SpotMode::Digital(_)) => Some(SpotCategory::Digital),
        None => (plan.suggested_mode(freq_hz) == Some("FT8")).then_some(SpotCategory::Digital),
    }
}

/// Słowa komentarza bez znaków interpunkcyjnych, wielkimi literami.
fn words(comment: &str) -> Vec<String> {
    comment
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '!' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_uppercase)
        .collect()
}

/// Słowa jak w [`words`], każde z informacją, czy oddziela je od poprzedniego przecinek albo
/// średnik.
fn words_after_commas(comment: &str) -> Vec<(String, bool)> {
    let mut list = Vec::new();
    for (n, part) in comment.split([',', ';']).enumerate() {
        let mut after_comma = n > 0;
        for word in words(part) {
            list.push((word, std::mem::take(&mut after_comma)));
        }
    }
    list
}

fn mode_word(word: &str) -> Option<SpotMode> {
    Some(match word {
        "CW" => SpotMode::Cw,
        "SSB" | "USB" | "LSB" | "PHONE" | "PH" => SpotMode::Ssb,
        "FM" => SpotMode::Fm,
        "AM" => SpotMode::Am,
        "FT8" | "FT4" | "RTTY" | "JS8" | "SSTV" | "Q65" | "JT65" | "FST4" | "MSK144" | "PSK31"
        | "PSK63" | "PSK125" | "OLIVIA" | "VARA" => SpotMode::Digital(word.to_string()),
        // Zapis RTTY w DX Spider.
        "RTT" => SpotMode::Digital("RTTY".to_string()),
        "PSK" | "BPSK" => SpotMode::Digital("PSK31".to_string()),
        _ => return None,
    })
}

/// Emisja podana w komentarzu: pierwsze słowo z emisją, a bez niego FT8, FT4 albo JS8 wewnątrz
/// innego słowa.
pub fn comment_mode(comment: &str) -> Option<SpotMode> {
    if let Some(mode) = words(comment).iter().find_map(|w| mode_word(w)) {
        return Some(mode);
    }
    let upper = comment.to_ascii_uppercase();
    let inside = FT8_FAMILY
        .iter()
        .filter_map(|mode| Some((upper.find(mode)?, mode)));
    let (_, mode) = inside.min()?;
    Some(SpotMode::Digital((*mode).to_string()))
}

/// Emisja spotu z listy: z najświeższego zgłoszenia, które podało ją jawnie
/// ([`crate::cluster::aggregator::SpotOrigin::mode`]), a dopiero potem z [`spot_mode`].
pub fn mode_of(spot: &DxSpot, plan: &BandPlan) -> Option<SpotMode> {
    if let Some(reported) = &spot.origin.mode {
        return Some(reported.mode.clone());
    }
    let freq_hz = spot_freq_hz(spot.frequency_khz);
    spot_mode(&spot.comment, freq_hz, spot.is_ft8, plan)
}

/// Emisja zgłoszenia: najpierw słowo w komentarzu, potem znacznik FT8 i segment planu pasma.
pub fn spot_mode(comment: &str, freq_hz: u64, is_ft8: bool, plan: &BandPlan) -> Option<SpotMode> {
    if let Some(mode) = comment_mode(comment) {
        return Some(mode);
    }
    if is_ft8 {
        return Some(SpotMode::Digital("FT8".to_string()));
    }
    // Segment danych nie mówi, która to emisja cyfrowa — wtedy emisja pozostaje nieznana.
    match plan.suggested_mode(freq_hz)? {
        "CW" => Some(SpotMode::Cw),
        "USB" | "LSB" => Some(SpotMode::Ssb),
        "FM" => Some(SpotMode::Fm),
        _ => None,
    }
}

/// Wskazówka pracy split ze spotu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitHint {
    /// Częstotliwość nadawania podana w komentarzu (Hz).
    Tx(u64),
    /// `UP` bez wartości albo z wartością poza pasmem — operator musi ustawić nadawanie sam.
    UpUnspecified,
}

/// Liczba kHz z tekstu (`2`, `1.5`); odrzuca wartości ujemne i nieskończone.
fn khz(text: &str) -> Option<f64> {
    let value: f64 = text.parse().ok()?;
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// Pierwsza wartość zakresu `5-10` albo cała liczba.
fn first_of_range(text: &str) -> Option<f64> {
    khz(text.split('-').next()?)
}

/// Częstotliwość z `QSX`: pełne kHz (`14025`), MHz (`14.025`) albo końcówka kHz (`025`, `195`)
/// odniesiona do częstotliwości stacji DX — wybierana jest najbliższa zgodna wartość.
fn qsx_hz(value: &str, dx_hz: u64) -> Option<u64> {
    let number = khz(value)?;
    let dx_khz = dx_hz as f64 / 1000.0;
    let tx_khz = if number >= 1000.0 {
        number
    } else if value.contains('.') && number * 1000.0 > dx_khz / 2.0 {
        number * 1000.0
    } else {
        // Końcówka: zastąp ostatnie cyfry kHz częstotliwości DX.
        let digits = value.split('.').next()?.len() as u32;
        let modulus = f64::from(10u32.checked_pow(digits)?);
        let base = (dx_khz / modulus).floor() * modulus;
        [base - modulus, base, base + modulus]
            .into_iter()
            .map(|b| b + number)
            .min_by(|a, b| (a - dx_khz).abs().total_cmp(&(b - dx_khz).abs()))?
    };
    in_band_of(dx_hz, tx_khz * 1000.0)
}

/// Częstotliwość nadawania `tx_hz`, jeśli leży w tym samym paśmie co stacja DX: split poza
/// pasmem to błąd odczytu, nie wskazówka. Stacja spoza pasm nie ma splitu.
fn in_band_of(dx_hz: u64, tx_hz: f64) -> Option<u64> {
    let tx_hz = tx_hz.round() as u64;
    let same_band = get_band_by_freq(tx_hz)?.name == get_band_by_freq(dx_hz)?.name;
    same_band.then_some(tx_hz)
}

/// Odczytuje split z komentarza: `UP 2`, `UP2`, `UP 5-10`, `DWN 3`, `DOWN 1`, `QSX 14025`.
/// Liczba po przecinku albo średniku (`UP, 59`) to raport, a nie odstęp.
pub fn split_hint(comment: &str, dx_hz: u64) -> Option<SplitHint> {
    let words = words_after_commas(comment);
    for (i, (word, _)) in words.iter().enumerate() {
        let next = words.get(i + 1);
        if word == "QSX" {
            if let Some(tx) = next.and_then(|(v, _)| qsx_hz(v, dx_hz)) {
                return Some(SplitHint::Tx(tx));
            }
            continue;
        }
        let (direction, inline) = if let Some(rest) = word.strip_prefix("UP") {
            (1.0, rest)
        } else if let Some(rest) = word
            .strip_prefix("DOWN")
            .or_else(|| word.strip_prefix("DWN"))
            .or_else(|| word.strip_prefix("DN"))
        {
            (-1.0, rest)
        } else {
            continue;
        };
        let offset = if inline.is_empty() {
            let next = next.filter(|(_, after_comma)| !after_comma);
            next.and_then(|(v, _)| first_of_range(v))
        } else {
            match first_of_range(inline) {
                Some(v) => Some(v),
                // `UPDATE`, `UPSIDE` — nie słowo split.
                None => continue,
            }
        };
        let Some(offset) = offset.filter(|v| *v > 0.0 && *v <= 500.0) else {
            if direction > 0.0 && inline.is_empty() {
                return Some(SplitHint::UpUnspecified);
            }
            continue;
        };
        match in_band_of(dx_hz, dx_hz as f64 + direction * offset * 1000.0) {
            Some(tx) => return Some(SplitHint::Tx(tx)),
            None if direction > 0.0 => return Some(SplitHint::UpUnspecified),
            None => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_comes_from_whole_words_then_from_the_band_plan() {
        assert_eq!(
            spot_mode("CW 25 WPM", 14_200_000, false, BandPlan::iaru_region1()),
            Some(SpotMode::Cw)
        );
        assert_eq!(
            spot_mode("up 5 ssb", 7_020_000, false, BandPlan::iaru_region1()),
            Some(SpotMode::Ssb)
        );
        assert_eq!(
            spot_mode("", 14_074_000, true, BandPlan::iaru_region1()),
            Some(SpotMode::Digital("FT8".into()))
        );
        assert_eq!(
            spot_mode("rtty test", 14_085_000, false, BandPlan::iaru_region1()),
            Some(SpotMode::Digital("RTTY".into()))
        );
        // „CWOPS”, „GROUP” i „UP” to nie emisje: decyduje segment pasma.
        assert_eq!(
            spot_mode(
                "CWOPS member UP 2",
                14_025_000,
                false,
                BandPlan::iaru_region1()
            ),
            Some(SpotMode::Cw)
        );
        assert_eq!(
            spot_mode("GROUP", 14_250_000, false, BandPlan::iaru_region1()),
            Some(SpotMode::Ssb)
        );
        assert_eq!(
            spot_mode("", 14_080_000, false, BandPlan::iaru_region1()),
            None
        );
    }

    #[test]
    fn rig_setting_follows_the_sideband_convention() {
        assert_eq!(SpotMode::Ssb.rig_setting(7_150_000), Some(("LSB", 2700)));
        assert_eq!(SpotMode::Ssb.rig_setting(14_250_000), Some(("USB", 2700)));
        assert_eq!(SpotMode::Ssb.rig_setting(5_357_000), Some(("USB", 2700)));
        assert_eq!(
            SpotMode::Digital("FT8".into()).rig_setting(14_074_000),
            None
        );
        assert_eq!(SpotMode::Cw.rig_setting(3_520_000), Some(("CW", 500)));
    }

    #[test]
    fn categories_for_the_spot_filter() {
        let spot_category = |comment: &str, freq_hz: u64, is_ft8: bool, plan: &BandPlan| {
            category(
                spot_mode(comment, freq_hz, is_ft8, plan).as_ref(),
                freq_hz,
                plan,
            )
        };
        assert_eq!(
            spot_category("UP 2", 14_025_000, false, BandPlan::iaru_region1()),
            Some(SpotCategory::Cw)
        );
        assert_eq!(
            spot_category("5/9", 14_250_000, false, BandPlan::iaru_region1()),
            Some(SpotCategory::Phone)
        );
        assert_eq!(
            spot_category("", 14_080_000, false, BandPlan::iaru_region1()),
            Some(SpotCategory::Digital)
        );
        assert_eq!(
            spot_category("FT4", 14_250_000, false, BandPlan::iaru_region1()),
            Some(SpotCategory::Digital)
        );
        assert_eq!(spot_freq_hz(14_025.5), 14_025_500);
        assert_eq!(spot_freq_hz(f64::NAN), 0);
        assert_eq!(spot_freq_hz(-1.0), 0);
    }

    #[test]
    fn up_and_down_offsets() {
        let dx = 14_025_000;
        assert_eq!(split_hint("UP 2", dx), Some(SplitHint::Tx(14_027_000)));
        assert_eq!(split_hint("up2", dx), Some(SplitHint::Tx(14_027_000)));
        assert_eq!(split_hint("UP 1.5", dx), Some(SplitHint::Tx(14_026_500)));
        assert_eq!(
            split_hint("UP 5-10", 14_195_000),
            Some(SplitHint::Tx(14_200_000))
        );
        assert_eq!(split_hint("DWN 3", dx), Some(SplitHint::Tx(14_022_000)));
        assert_eq!(
            split_hint("pse DOWN 1", dx),
            Some(SplitHint::Tx(14_024_000))
        );
        assert_eq!(
            split_hint("listening UP", dx),
            Some(SplitHint::UpUnspecified)
        );
        assert_eq!(
            split_hint("TNX QSO, UP!", dx),
            Some(SplitHint::UpUnspecified)
        );
    }

    /// `A-MED-03`: nadawanie w paśmie stacji DX, jak przy `QSX`; liczba po przecinku albo średniku
    /// to raport, a nie odstęp.
    #[test]
    fn v160_1d1_a_med_03_a_split_stays_in_the_band_of_the_station() {
        let up = Some(SplitHint::UpUnspecified);
        let tx = |hz| Some(SplitHint::Tx(hz));
        for (comment, dx, expected) in [
            ("UP 10", 14_345_000, up),
            ("UP10", 14_345_000, up),
            ("UP 5", 14_345_000, tx(14_350_000)),
            ("DOWN 10", 14_005_000, None),
            ("DWN 5", 14_005_000, tx(14_000_000)),
            ("UP 5", 13_900_000, up),
            ("DOWN 5", 13_900_000, None),
            ("QSX 13910", 13_900_000, None),
            ("UP, 59", 14_025_000, up),
            ("UP; 59", 14_025_000, up),
            ("up , 599 tu", 14_025_000, up),
            ("DOWN, 59", 14_025_000, None),
            ("UP 2, 599", 14_025_000, tx(14_027_000)),
            ("UP2, 599", 14_025_000, tx(14_027_000)),
            ("UP 5-10", 14_195_000, tx(14_200_000)),
            ("UP 1.5", 14_025_000, tx(14_026_500)),
            ("QSX 14030", 14_025_000, tx(14_030_000)),
        ] {
            assert_eq!(split_hint(comment, dx), expected, "{comment} at {dx}");
        }
    }

    /// `A-LOW-01` i `A-MED-01`: `RTT` to RTTY, `PSK125` jest emisją, a słowo emisji ma
    /// pierwszeństwo przed znacznikiem FT8.
    #[test]
    fn v160_1d1_a_low_01_every_mode_word_is_recognised() {
        for (comment, is_ft8, expected) in [
            ("RTT 17dB Q:9*", false, "RTTY"),
            ("PSK125 -3 dB", false, "PSK125"),
            ("FT4 -10 dB", true, "FT4"),
            ("JS8", true, "JS8"),
            ("CW, no FT8", true, "CW"),
            ("FT4/-10dB", true, "FT4"),
            ("", true, "FT8"),
        ] {
            let mode = spot_mode(comment, 14_080_000, is_ft8, BandPlan::iaru_region1());
            let name = mode.as_ref().map(SpotMode::log_mode);
            assert_eq!(name, Some(expected), "{comment}");
        }
    }

    #[test]
    fn words_that_only_start_like_split_are_ignored() {
        let dx = 14_025_000;
        assert_eq!(split_hint("UPDATE log", dx), None);
        assert_eq!(split_hint("GROUP 5", dx), None);
        assert_eq!(split_hint("SUPER signal", dx), None);
        assert_eq!(split_hint("", dx), None);
        assert_eq!(split_hint("UP 9000", dx), Some(SplitHint::UpUnspecified));
    }

    #[test]
    fn qsx_in_khz_mhz_and_trailing_digits() {
        assert_eq!(
            split_hint("QSX 7150", 7_025_000),
            Some(SplitHint::Tx(7_150_000))
        );
        assert_eq!(
            split_hint("QSX 14.195", 14_160_000),
            Some(SplitHint::Tx(14_195_000))
        );
        assert_eq!(
            split_hint("qsx 025", 14_023_000),
            Some(SplitHint::Tx(14_025_000))
        );
        assert_eq!(
            split_hint("QSX 195", 14_160_000),
            Some(SplitHint::Tx(14_195_000))
        );
        // QSX na innym paśmie to błąd odczytu, nie split.
        assert_eq!(split_hint("QSX 21025", 14_025_000), None);
        assert_eq!(
            split_hint("DX de SP6INA QSX 7150 UP", 7_025_000),
            Some(SplitHint::Tx(7_150_000))
        );
    }
}
