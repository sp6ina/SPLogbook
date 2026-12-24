// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolory statusów spotów wybrane przez operatora (`v1.6.0` #1, `1C.3`): gotowe zestawy i własne
//! kolory. Kolor o zbyt małym kontraście z tłem motywu nie jest używany.

use super::{SpotPalette, ThemePreset, accent_contrast, color_difference};
use crate::core::contest_spot::ContestNeed;
use crate::core::station::{SpotColorSet, SpotColors};
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::spot_mark::SpotMark;
use eframe::egui::Color32;

/// Najmniejszy kontrast koloru statusu z tłem paneli i okien (WCAG 2.1, kryterium 1.4.3: tekst).
pub const MIN_STATUS_CONTRAST: f32 = 4.5;

/// Różnica barw (CIE 1976 ΔE), poniżej której dwa statusy wyglądają prawie tak samo.
const SIMILAR_COLORS: f32 = 10.0;

/// Kolor statusu w zestawie; `None` — kolor motywu.
///
/// Zestaw dla daltonistów to paleta Okabe-Ito (wartości: C. Wilke, „Fundamentals of Data
/// Visualization”, tabela 19.1, <https://clauswilke.com/dataviz/color-pitfalls.html>). Kolory bez
/// kontrastu 4,5:1 są rozjaśnione albo przyciemnione z zachowaniem barwy, a zwykły spot
/// i niezaliczany w zawodach mają kolor neutralny.
#[must_use]
pub fn set_color(set: SpotColorSet, dark: bool, mark: SpotMark) -> Option<[u8; 3]> {
    use ContestNeed as C;
    use SpotBadgeKind as A;
    let (on_dark, on_light) = match (set, mark) {
        (SpotColorSet::Theme, _) | (SpotColorSet::N1mm, SpotMark::Award(_)) => return None,
        (SpotColorSet::ColorBlind, mark) => match mark {
            // Cynober, pomarańczowy, błękitny (niebieski), purpurowy, żółty, zielony.
            SpotMark::Award(A::NewDxcc)
            | SpotMark::Contest {
                need: C::DoubleMult,
                ..
            } => ([0xDB, 0x75, 0x24], [0x5E, 0x29, 0x00]),
            SpotMark::Award(A::NewBand) | SpotMark::Contest { need: C::Mult, .. } => {
                ([0xE6, 0x9F, 0x00], [0x6A, 0x49, 0x00])
            }
            SpotMark::Award(A::NewMode)
            | SpotMark::Contest {
                need: C::NewQso, ..
            } => ([0x56, 0xB4, 0xE9], [0x00, 0x52, 0x80]),
            SpotMark::Award(A::NewSlot) | SpotMark::Contest { need: C::Dupe, .. } => {
                ([0xCC, 0x79, 0xA7], [0x7E, 0x4B, 0x68])
            }
            SpotMark::Award(A::Unconfirmed)
            | SpotMark::Contest {
                need: C::PossibleMult,
                ..
            } => ([0xF0, 0xE4, 0x42], [0x78, 0x72, 0x21]),
            SpotMark::Award(A::Worked) => ([0x0D, 0xA3, 0x7A], [0x00, 0x49, 0x35]),
            SpotMark::Award(A::Standard)
            | SpotMark::Contest {
                need: C::NotCounted,
                ..
            } => ([0xDC, 0xDC, 0xDC], [0x00, 0x00, 0x00]),
        },
        (SpotColorSet::N1mm, SpotMark::Contest { need, .. }) => match need {
            C::NewQso => ([0x82, 0x82, 0xFF], [0x00, 0x00, 0xFF]),
            C::Mult => ([0xFF, 0x52, 0x52], [0xE6, 0x00, 0x00]),
            C::DoubleMult => ([0x00, 0xFF, 0x00], [0x00, 0x80, 0x00]),
            C::Dupe => ([0x91, 0x91, 0x91], [0x72, 0x72, 0x72]),
            C::PossibleMult => ([0xFF, 0x8C, 0x00], [0xAB, 0x5E, 0x00]),
            C::NotCounted => ([0xAD, 0x8A, 0x68], [0x8B, 0x5A, 0x2B]),
        },
    };
    Some(if dark { on_dark } else { on_light })
}

/// Kolor wybrany przez operatora: własny, a bez niego z zestawu; `None` — kolor motywu.
#[must_use]
pub fn chosen_color(colors: &SpotColors, preset: ThemePreset, mark: SpotMark) -> Option<[u8; 3]> {
    let own = colors.own.get(mark.id()).copied();
    own.or_else(|| set_color(colors.set, preset.is_dark(), mark))
}

#[must_use]
pub fn is_readable(preset: ThemePreset, rgb: [u8; 3]) -> bool {
    accent_contrast(preset, rgb) >= MIN_STATUS_CONTRAST
}

/// Kolor statusu inny niż kolor motywu; nieczytelny na tle motywu jest pomijany.
#[must_use]
pub fn used_color(colors: &SpotColors, preset: ThemePreset, mark: SpotMark) -> Option<Color32> {
    let chosen = chosen_color(colors, preset, mark);
    let chosen = chosen.filter(|rgb| is_readable(preset, *rgb));
    chosen.map(|[r, g, b]| Color32::from_rgb(r, g, b))
}

/// Tło panoramy programu SDR jest ciemne bez względu na motyw SPLogbooka: czarne albo prawie
/// czarne, jak w tym motywie.
const PANADAPTER: ThemePreset = ThemePreset::HighContrast;

/// Kolor spotu na panoramie SDR (ARGB): wybrany przez operatora, jeśli jest czytelny na ciemnym
/// tle, a bez niego stały kolor statusu.
#[must_use]
pub fn sdr_color(colors: &SpotColors, mark: SpotMark) -> u32 {
    used_color(colors, PANADAPTER, mark).map_or_else(
        || mark.sdr_color(),
        |color| u32::from_be_bytes([0xFF, color.r(), color.g(), color.b()]),
    )
}

/// Kolory wszystkich statusów do palety motywu.
#[must_use]
pub fn spot_palette(colors: &SpotColors, preset: ThemePreset) -> SpotPalette {
    let mut palette = SpotPalette::default();
    if *colors != SpotColors::default() {
        for mark in SpotMark::all() {
            palette[mark.index()] = used_color(colors, preset, mark);
        }
    }
    palette
}

/// Pary statusów, które operator widzi obok siebie w prawie tym samym kolorze. Pary samych
/// kolorów motywu się nie liczą.
#[must_use]
pub fn similar_colors(colors: &SpotColors, preset: ThemePreset) -> Vec<(SpotMark, SpotMark)> {
    let mut palette = preset.palette();
    palette.spots = spot_palette(colors, preset);
    let marks: Vec<SpotMark> = SpotMark::all().collect();
    let mut pairs = Vec::new();
    for (n, a) in marks.iter().enumerate() {
        for b in &marks[n + 1..] {
            let same_view = matches!(a, SpotMark::Award(_)) == matches!(b, SpotMark::Award(_));
            let chosen = [a, b].iter().any(|m| palette.spots[m.index()].is_some());
            if same_view
                && chosen
                && color_difference(a.color(&palette), b.color(&palette)) < SIMILAR_COLORS
            {
                pairs.push((*a, *b));
            }
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::theme::contrast_ratio;

    fn with(set: SpotColorSet, own: &[(&str, [u8; 3])]) -> SpotColors {
        SpotColors {
            set,
            own: own.iter().map(|(id, rgb)| (id.to_string(), *rgb)).collect(),
        }
    }

    const MULT: SpotMark = SpotMark::Contest {
        need: ContestNeed::Mult,
        atno: false,
    };

    /// Bez wyboru operatora i dla statusów bez koloru w zestawie zostaje kolor motywu.
    #[test]
    fn v160_1c3_the_default_keeps_the_theme_colours() {
        for preset in ThemePreset::ALL {
            let palette = spot_palette(&SpotColors::default(), preset);
            assert!(palette.iter().all(Option::is_none), "{preset:?}");
            let n1mm = spot_palette(&with(SpotColorSet::N1mm, &[]), preset);
            for mark in SpotMark::all() {
                let contest = matches!(mark, SpotMark::Contest { .. });
                assert_eq!(n1mm[mark.index()].is_some(), contest, "{mark:?}");
            }
        }
    }

    /// Każdy kolor zestawu jest czytelny w każdym motywie i nie zlewa się z innym.
    #[test]
    fn v160_1c3_every_set_is_readable_and_distinct_in_every_theme() {
        for preset in ThemePreset::ALL {
            for set in SpotColorSet::ALL {
                let colors = with(set, &[]);
                for mark in SpotMark::all() {
                    let wanted = set_color(set, preset.is_dark(), mark);
                    let wanted = wanted.map(|[r, g, b]| Color32::from_rgb(r, g, b));
                    let used = used_color(&colors, preset, mark);
                    assert_eq!(used, wanted, "{set:?} {preset:?} {mark:?}");
                }
                assert_eq!(similar_colors(&colors, preset), [], "{set:?} {preset:?}");
            }
        }
    }

    /// Własny kolor ma pierwszeństwo przed zestawem; nieczytelny ustępuje kolorowi motywu, a na
    /// motywie, na którym jest czytelny, działa.
    #[test]
    fn v160_1c3_an_own_colour_is_used_only_where_it_is_readable() {
        let navy = [20, 30, 60];
        let colors = with(SpotColorSet::N1mm, &[("mult", navy)]);
        assert!(!is_readable(ThemePreset::OperatorDark, navy));
        assert_eq!(used_color(&colors, ThemePreset::OperatorDark, MULT), None);
        let light = used_color(&colors, ThemePreset::Daylight, MULT);
        assert_eq!(light, Some(Color32::from_rgb(20, 30, 60)));
        assert_eq!(
            chosen_color(&colors, ThemePreset::OperatorDark, MULT),
            Some(navy)
        );
        // Reszta zestawu zostaje.
        let palette = spot_palette(&colors, ThemePreset::Daylight);
        let set = with(SpotColorSet::N1mm, &[]);
        let set = spot_palette(&set, ThemePreset::Daylight);
        for mark in SpotMark::all().filter(|mark| *mark != MULT) {
            assert_eq!(palette[mark.index()], set[mark.index()], "{mark:?}");
        }
    }

    /// `B-LOW-02`: tło panoramy SDR jest ciemne w każdym motywie programu, więc jej kolory nie
    /// zależą od motywu i zawsze są na nim czytelne.
    #[test]
    fn v160_1d1_b_low_02_panadapter_colours_are_for_a_dark_background() {
        // Jeden kolor czytelny tylko na jasnym tle, jeden tylko na ciemnym.
        let (navy, yellow) = ([20, 30, 60], [255, 230, 90]);
        let own = [("mult", navy), ("dupe", yellow), ("new_dxcc", yellow)];
        for set in SpotColorSet::ALL {
            for own in [&[][..], &own[..]] {
                let colors = with(set, own);
                for mark in SpotMark::all() {
                    let shown = sdr_color(&colors, mark);
                    let [alpha, r, g, b] = shown.to_be_bytes();
                    let context = format!("{set:?} {mark:?} {shown:08X}");
                    assert_eq!(alpha, 0xFF, "{context}");
                    let on_black = contrast_ratio(Color32::from_rgb(r, g, b), Color32::BLACK);
                    assert!(on_black >= MIN_STATUS_CONTRAST, "{context}: {on_black}");
                    assert!(is_readable(PANADAPTER, [r, g, b]), "{context}");
                    let own = own.iter().find(|(id, _)| *id == mark.id());
                    match own {
                        Some((_, rgb)) if *rgb == yellow => assert_eq!([r, g, b], yellow),
                        Some(_) => assert_eq!(shown, mark.sdr_color(), "{context}"),
                        None => {
                            let wanted = set_color(set, true, mark);
                            let wanted = wanted.map(|[r, g, b]| u32::from_be_bytes([255, r, g, b]));
                            assert_eq!(shown, wanted.unwrap_or(mark.sdr_color()), "{context}");
                        }
                    }
                }
            }
        }
    }

    /// Ostrzeżenie o podobnych kolorach obejmuje statusy z tego samego widoku.
    #[test]
    fn v160_1c3_nearly_equal_colours_are_reported() {
        let own = [
            ("mult", [255, 200, 0]),
            ("dupe", [250, 200, 5]),
            // Ten sam kolor, ale status do dyplomów nie sąsiaduje ze statusem zawodów.
            ("new_band", [255, 200, 0]),
        ];
        let colors = with(SpotColorSet::Theme, &own);
        let dupe = SpotMark::Contest {
            need: ContestNeed::Dupe,
            atno: false,
        };
        let pairs = similar_colors(&colors, ThemePreset::HighContrast);
        assert!(pairs.contains(&(MULT, dupe)), "{pairs:?}");
        let mixed = |(a, b): &(SpotMark, SpotMark)| {
            matches!(a, SpotMark::Award(_)) != matches!(b, SpotMark::Award(_))
        };
        assert!(!pairs.iter().any(mixed), "{pairs:?}");
    }
}
