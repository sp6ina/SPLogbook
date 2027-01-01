// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Znak statusu spotu (`v1.6.0` #1, `1C.3`): status do dyplomów albo — w trwających zawodach —
//! status zawodów. Symbol, nazwa, ważność i kolor mają tu jedno źródło dla tabeli klastra,
//! panoramy, mapy świata, okna zawodów, legendy i podpowiedzi.

use super::SpotBadgeKind;
use crate::cluster::spot_info;
use crate::core::contest_spot::ContestNeed;
use crate::core::i18n::{Language, key, tr};
use crate::core::spot_need::SpotAssessment;
use crate::gui::theme::Palette;
use eframe::egui::Color32;

/// Wygląd statusu zawodów.
impl ContestNeed {
    /// Wszystkie statusy, od najważniejszego (kolejność legendy).
    pub const ALL: [Self; 6] = [
        Self::DoubleMult,
        Self::Mult,
        Self::PossibleMult,
        Self::NewQso,
        Self::Dupe,
        Self::NotCounted,
    ];

    /// Mnożnik, także podwójny i możliwy.
    #[must_use]
    pub const fn is_mult(self) -> bool {
        matches!(self, Self::DoubleMult | Self::Mult | Self::PossibleMult)
    }

    /// Stacja, z którą QSO jeszcze się policzy.
    #[must_use]
    pub const fn is_workable(self) -> bool {
        !matches!(self, Self::Dupe | Self::NotCounted)
    }

    /// Nazwa w konfiguracji.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::DoubleMult => "double_mult",
            Self::Mult => "mult",
            Self::PossibleMult => "possible_mult",
            Self::NewQso => "new_qso",
            Self::Dupe => "dupe",
            Self::NotCounted => "not_counted",
        }
    }

    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::DoubleMult => "⚑⚑",
            Self::Mult => "⚑",
            Self::PossibleMult => "⚐",
            Self::NewQso => "✚",
            Self::Dupe => "⊗",
            Self::NotCounted => "−",
        }
    }

    #[must_use]
    pub fn name(self, lang: Language) -> &'static str {
        tr(
            match self {
                Self::DoubleMult => key::CONTEST_SPOTS_STATUS_DOUBLE_MULT,
                Self::Mult => key::CONTEST_SPOTS_STATUS_MULT,
                Self::PossibleMult => key::CONTEST_SPOTS_STATUS_POSSIBLE_MULT,
                Self::NewQso => key::CONTEST_SPOTS_STATUS_NEW_QSO,
                Self::Dupe => key::CONTEST_SPOTS_STATUS_DUPE,
                Self::NotCounted => key::CONTEST_SPOTS_STATUS_NOT_COUNTED,
            },
            lang,
        )
    }

    #[must_use]
    pub fn color(self, palette: &Palette) -> Color32 {
        match self {
            Self::DoubleMult => palette.accent_alt,
            Self::Mult => palette.success,
            Self::PossibleMult => palette.series(5),
            Self::NewQso => palette.accent,
            Self::Dupe => palette.dupe,
            Self::NotCounted => palette.text_muted,
        }
    }

    /// Kolor spotu na panoramie SDR.
    #[must_use]
    pub const fn sdr_color(self) -> u32 {
        match self {
            Self::DoubleMult => spot_info::SDR_COLOR_DOUBLE_MULT,
            Self::Mult => spot_info::SDR_COLOR_MULT,
            Self::PossibleMult => spot_info::SDR_COLOR_POSSIBLE_MULT,
            Self::NewQso => spot_info::SDR_COLOR_NEW_QSO,
            Self::Dupe | Self::NotCounted => spot_info::SDR_COLOR_WORKED,
        }
    }
}

/// Co widać przy spocie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotMark {
    Award(SpotBadgeKind),
    Contest {
        need: ContestNeed,
        /// Nowy kraj do dyplomów ma swój symbol także w zawodach.
        atno: bool,
    },
}

impl SpotMark {
    /// Liczba różnych statusów ([`Self::index`]).
    pub const STATUSES: usize = SpotBadgeKind::ALL.len() + ContestNeed::ALL.len();

    /// Numer statusu, wspólny dla obu rodzajów; w zawodach nie zależy od `atno`.
    #[must_use]
    pub fn index(self) -> usize {
        let of = |found: Option<usize>| found.unwrap_or_default();
        match self {
            Self::Award(kind) => of(SpotBadgeKind::ALL.iter().position(|k| *k == kind)),
            Self::Contest { need, .. } => {
                SpotBadgeKind::ALL.len() + of(ContestNeed::ALL.iter().position(|n| *n == need))
            }
        }
    }

    /// Statusy w kolejności [`Self::index`].
    pub fn all() -> impl Iterator<Item = Self> {
        let contest = |need| Self::Contest { need, atno: false };
        let awards = SpotBadgeKind::ALL.into_iter().map(Self::Award);
        awards.chain(ContestNeed::ALL.into_iter().map(contest))
    }

    /// Symbol z odstępem do dopisania za znakiem stacji; zwykły spot nie ma symbolu.
    #[must_use]
    pub fn suffix(self) -> String {
        match self {
            Self::Award(kind) => kind.suffix().to_string(),
            Self::Contest { need, atno } => {
                let atno = if atno {
                    SpotBadgeKind::NewDxcc.suffix()
                } else {
                    ""
                };
                format!(" {}{atno}", need.symbol())
            }
        }
    }

    /// Nazwa dla czytnika ekranu i podsumowań, bez symbolu.
    #[must_use]
    pub fn name(self, lang: Language) -> String {
        match self {
            Self::Award(kind) => kind.name(lang).to_string(),
            Self::Contest { need, atno: false } => need.name(lang).to_string(),
            Self::Contest { need, atno: true } => {
                format!("{}, {}", need.name(lang), SpotBadgeKind::NewDxcc.name(lang))
            }
        }
    }

    /// Symbol z nazwą statusu, np. „⚑ mnożnik”.
    #[must_use]
    pub fn label(self, lang: Language) -> String {
        match self {
            Self::Award(kind) => kind.label(lang),
            Self::Contest { need, .. } => format!("{} {}", need.symbol(), need.name(lang)),
        }
    }

    /// Nazwa statusu w konfiguracji.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Award(kind) => kind.id(),
            Self::Contest { need, .. } => need.id(),
        }
    }

    /// Nazwa statusu dla wtyczek (`on_spot_alert`): nowy kraj ma ją także w zawodach.
    #[must_use]
    pub const fn hook_id(self) -> &'static str {
        match self {
            Self::Contest { atno: true, .. } => SpotBadgeKind::NewDxcc.id(),
            _ => self.id(),
        }
    }

    /// Kolor wybrany przez operatora, a bez niego kolor motywu.
    #[must_use]
    pub fn color(self, palette: &Palette) -> Color32 {
        palette.spots[self.index()].unwrap_or_else(|| match self {
            Self::Award(kind) => kind.color(palette),
            Self::Contest { need, .. } => need.color(palette),
        })
    }

    /// Ważność na panoramie: mniejsza liczba = pierwszeństwo miejsca i rysowania.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Award(kind) => kind.rank(),
            Self::Contest { need, .. } => need as u8,
        }
    }

    #[must_use]
    pub const fn sdr_color(self) -> u32 {
        match self {
            Self::Award(kind) => kind.sdr_color(),
            Self::Contest { need, .. } => need.sdr_color(),
        }
    }

    /// Cel skoku do następnej stacji. W zawodach mnożnik albo — `every_station` — każda stacja
    /// do zrobienia.
    #[must_use]
    pub const fn is_jump_target(self, every_station: bool) -> bool {
        match self {
            Self::Award(kind) => kind.is_needed(),
            Self::Contest { need, .. } => need.is_mult() || every_station && need.is_workable(),
        }
    }
}

/// Ocena spotu: do dyplomów i — w trwających zawodach — w zawodach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotRating {
    pub assessment: SpotAssessment,
    pub contest: Option<ContestNeed>,
    /// Łączność do zrobienia w zawodach: wspólny skrót spotów tej samej stacji
    /// ([`crate::core::contest_spot::ContestSnapshot::contact_key`]).
    pub contact: Option<u64>,
    /// Skróty pewnych nowych mnożników: najwyżej dwa z jednej łączności.
    pub mults: [Option<u64>; 2],
}

impl SpotRating {
    pub const UNKNOWN: Self = Self {
        assessment: SpotAssessment::UNKNOWN,
        contest: None,
        contact: None,
        mults: [None; 2],
    };

    #[must_use]
    pub fn mark(self) -> SpotMark {
        let award = SpotBadgeKind::from(self.assessment.need);
        match self.contest {
            Some(need) => SpotMark::Contest {
                need,
                atno: award == SpotBadgeKind::NewDxcc,
            },
            None => SpotMark::Award(award),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::theme::{SpotPalette, ThemePreset};
    use eframe::egui;

    /// Każdy status zawodów ma własny symbol, który jest we wbudowanych czcionkach, i w każdym
    /// motywie kolor inny niż pozostałe.
    #[test]
    fn v160_1c3_contest_statuses_have_their_own_symbol_and_colour() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let font = egui::FontId::proportional(14.0);
        for need in ContestNeed::ALL {
            let known = ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, need.symbol()));
            assert!(known, "{need:?} has no glyph");
            let same = SpotMark::all().filter(|mark| mark.suffix().trim() == need.symbol());
            assert_eq!(same.count(), 1, "{need:?}");
            for preset in ThemePreset::ALL {
                let palette = preset.palette();
                let same = ContestNeed::ALL
                    .iter()
                    .filter(|other| other.color(&palette) == need.color(&palette));
                assert_eq!(same.count(), 1, "{need:?} in {preset:?}");
            }
        }
    }

    #[test]
    fn v160_1c3_marks_are_numbered_and_ordered_by_importance() {
        let indexes: Vec<usize> = SpotMark::all().map(SpotMark::index).collect();
        assert_eq!(indexes, (0..SpotMark::STATUSES).collect::<Vec<_>>());
        assert_eq!(SpotPalette::default().len(), SpotMark::STATUSES);
        let ids: std::collections::HashSet<_> = SpotMark::all().map(SpotMark::id).collect();
        assert_eq!(ids.len(), SpotMark::STATUSES);
        let ranks = ContestNeed::ALL.map(|need| SpotMark::Contest { need, atno: false }.rank());
        assert_eq!(ranks, [0, 1, 2, 3, 4, 5]);
    }
}
