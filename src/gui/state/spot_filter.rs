// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Filtr statusu spotów (`v1.6.0` #1, `1C.2`), wspólny dla tabeli klastra i panoramy pasma.
//!
//! W konfiguracji jest zapisany tekstem (`UiStateConfig::cluster_status`): `ALL`, `NEEDED`,
//! `NEEDED_UNCONFIRMED`, `HIDE_WORKED` albo `CUSTOM:` z nazwami statusów
//! ([`SpotBadgeKind::id`]). Nieznany zapis znaczy „wszystkie”.

use super::SpotBadgeKind;
use super::spot_mark::SpotMark;
use crate::core::contest_spot::ContestNeed;
use crate::core::i18n::{Language, key, tr};

const CUSTOM_PREFIX: &str = "CUSTOM:";

/// Zestaw statusów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatusSet(u8);

impl StatusSet {
    pub fn of(kinds: &[SpotBadgeKind]) -> Self {
        let mut set = Self::default();
        for kind in kinds {
            set.set(*kind, true);
        }
        set
    }

    pub const fn contains(self, kind: SpotBadgeKind) -> bool {
        self.0 & (1 << kind as u8) != 0
    }

    pub fn set(&mut self, kind: SpotBadgeKind, included: bool) {
        let bit = 1 << kind as u8;
        if included {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
    }
}

/// Które statusy pokazać.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    /// ATNO, nowe pasmo, nowa emisja i nowy slot.
    Needed,
    NeededOrUnconfirmed,
    HideWorked,
    Custom(StatusSet),
}

impl StatusFilter {
    pub fn parse(text: &str) -> Self {
        match text.trim() {
            "NEEDED" => Self::Needed,
            "NEEDED_UNCONFIRMED" => Self::NeededOrUnconfirmed,
            "HIDE_WORKED" => Self::HideWorked,
            other => other.strip_prefix(CUSTOM_PREFIX).map_or(Self::All, |ids| {
                let mut set = StatusSet::default();
                for kind in SpotBadgeKind::ALL {
                    set.set(kind, ids.split(',').any(|id| id.trim() == kind.id()));
                }
                Self::Custom(set)
            }),
        }
    }

    /// Zapis w konfiguracji.
    pub fn to_text(self) -> String {
        match self {
            Self::All => "ALL".to_string(),
            Self::Needed => "NEEDED".to_string(),
            Self::NeededOrUnconfirmed => "NEEDED_UNCONFIRMED".to_string(),
            Self::HideWorked => "HIDE_WORKED".to_string(),
            Self::Custom(set) => {
                let ids: Vec<&str> = SpotBadgeKind::ALL
                    .into_iter()
                    .filter(|kind| set.contains(*kind))
                    .map(SpotBadgeKind::id)
                    .collect();
                format!("{CUSTOM_PREFIX}{}", ids.join(","))
            }
        }
    }

    /// Pokazywane statusy.
    pub fn statuses(self) -> StatusSet {
        let mut set = StatusSet::of(&SpotBadgeKind::ALL);
        match self {
            Self::All => {}
            Self::Needed => {
                set.set(SpotBadgeKind::Unconfirmed, false);
                set.set(SpotBadgeKind::Worked, false);
                set.set(SpotBadgeKind::Standard, false);
            }
            Self::NeededOrUnconfirmed => {
                set.set(SpotBadgeKind::Worked, false);
                set.set(SpotBadgeKind::Standard, false);
            }
            Self::HideWorked => set.set(SpotBadgeKind::Worked, false),
            Self::Custom(own) => set = own,
        }
        set
    }

    /// Nazwa opcji w panelu filtrów.
    pub fn name(self, lang: Language) -> &'static str {
        tr(
            match self {
                Self::All => key::CLUSTER_FILTER_SOURCE_ALL,
                Self::Needed => key::CLUSTER_FILTER_STATUS_NEEDED,
                Self::NeededOrUnconfirmed => key::CLUSTER_FILTER_STATUS_NEEDED_UNCONFIRMED,
                Self::HideWorked => key::CLUSTER_FILTER_STATUS_HIDE_WORKED,
                Self::Custom(_) => key::CLUSTER_FILTER_STATUS_CUSTOM,
            },
            lang,
        )
    }

    pub fn shows(self, kind: SpotBadgeKind) -> bool {
        self.statuses().contains(kind)
    }

    /// Ten sam wybór jako własny zestaw (punkt wyjścia do zmian).
    pub fn to_custom(self) -> Self {
        Self::Custom(self.statuses())
    }
}

/// Które statusy zawodów pokazać (`UiStateConfig::cluster_contest`): `ALL`, `MULTS` albo
/// `HIDE_DONE`. Nieznany zapis znaczy „wszystkie”.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContestFilter {
    #[default]
    All,
    /// Mnożniki, także podwójne i możliwe.
    Mults,
    /// Bez duplikatów i stacji, które się nie liczą.
    HideDone,
}

impl ContestFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Mults, Self::HideDone];

    /// Zapis w konfiguracji.
    pub const fn id(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Mults => "MULTS",
            Self::HideDone => "HIDE_DONE",
        }
    }

    pub fn parse(text: &str) -> Self {
        let named = |filter: &Self| filter.id() == text.trim();
        Self::ALL.into_iter().find(named).unwrap_or_default()
    }

    pub fn name(self, lang: Language) -> &'static str {
        tr(
            match self {
                Self::All => key::CLUSTER_FILTER_SOURCE_ALL,
                Self::Mults => key::CONTEST_SPOTS_FILTER_MULTS,
                Self::HideDone => key::CONTEST_SPOTS_FILTER_HIDE_DONE,
            },
            lang,
        )
    }

    pub const fn shows(self, need: ContestNeed) -> bool {
        match self {
            Self::All => true,
            Self::Mults => need.is_mult(),
            Self::HideDone => need.is_workable(),
        }
    }
}

/// Filtr statusu obowiązujący teraz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotFilter {
    Award(StatusFilter),
    Contest(ContestFilter),
}

impl SpotFilter {
    pub const NONE: Self = Self::Award(StatusFilter::All);

    pub fn is_all(self) -> bool {
        matches!(
            self,
            Self::Award(StatusFilter::All) | Self::Contest(ContestFilter::All)
        )
    }

    pub fn shows(self, mark: SpotMark) -> bool {
        match (self, mark) {
            (Self::Award(filter), SpotMark::Award(kind)) => filter.shows(kind),
            (Self::Contest(filter), SpotMark::Contest { need, .. }) => filter.shows(need),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_1c3_the_contest_filter_survives_the_configuration() {
        for filter in ContestFilter::ALL {
            assert_eq!(ContestFilter::parse(filter.id()), filter);
        }
        assert_eq!(ContestFilter::parse("?"), ContestFilter::All);
        let shown = |filter: ContestFilter| ContestNeed::ALL.map(|need| filter.shows(need));
        assert_eq!(shown(ContestFilter::All), [true; 6]);
        let mults = [true, true, true, false, false, false];
        assert_eq!(shown(ContestFilter::Mults), mults);
        let hide_done = [true, true, true, true, false, false];
        assert_eq!(shown(ContestFilter::HideDone), hide_done);
    }

    use SpotBadgeKind::{NewBand, NewDxcc, NewMode, NewSlot, Standard, Unconfirmed, Worked};

    fn shown(filter: StatusFilter) -> Vec<SpotBadgeKind> {
        SpotBadgeKind::ALL
            .into_iter()
            .filter(|kind| filter.shows(*kind))
            .collect()
    }

    #[test]
    fn v160_every_status_filter_shows_its_statuses() {
        assert_eq!(shown(StatusFilter::All), SpotBadgeKind::ALL);
        assert_eq!(
            shown(StatusFilter::Needed),
            [NewDxcc, NewBand, NewMode, NewSlot]
        );
        assert_eq!(
            shown(StatusFilter::NeededOrUnconfirmed),
            [NewDxcc, NewBand, NewMode, NewSlot, Unconfirmed]
        );
        assert_eq!(
            shown(StatusFilter::HideWorked),
            [NewDxcc, NewBand, NewMode, NewSlot, Unconfirmed, Standard]
        );
        let own = StatusSet::of(&[Worked, NewDxcc]);
        assert_eq!(shown(StatusFilter::Custom(own)), [NewDxcc, Worked]);
        assert_eq!(shown(StatusFilter::Custom(StatusSet::default())), []);
        for filter in [StatusFilter::All, StatusFilter::Needed] {
            assert_eq!(shown(filter.to_custom()), shown(filter));
        }
    }

    #[test]
    fn v160_the_status_filter_survives_the_configuration_file() {
        for (filter, text) in [
            (StatusFilter::All, "ALL"),
            (StatusFilter::Needed, "NEEDED"),
            (StatusFilter::NeededOrUnconfirmed, "NEEDED_UNCONFIRMED"),
            (StatusFilter::HideWorked, "HIDE_WORKED"),
            (
                StatusFilter::Custom(StatusSet::of(&[NewDxcc, Worked])),
                "CUSTOM:new_dxcc,worked",
            ),
            (StatusFilter::Custom(StatusSet::default()), "CUSTOM:"),
        ] {
            assert_eq!(filter.to_text(), text);
            assert_eq!(StatusFilter::parse(text), filter);
        }
        // Zapis sprzed filtra, pusty, nieznany i z nowszej wersji.
        for text in ["", "all", "WORKED?", "Needed only"] {
            assert_eq!(StatusFilter::parse(text), StatusFilter::All, "{text:?}");
        }
        assert_eq!(
            StatusFilter::parse("CUSTOM:new_band,from_the_future"),
            StatusFilter::Custom(StatusSet::of(&[NewBand]))
        );
    }
}
