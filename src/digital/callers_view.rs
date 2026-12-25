// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ustawienia i filtry listy stacji ([`super::callers`]). Czysta logika, bez GUI.

use crate::core::spot_alert::Continent;
use serde::{Deserialize, Serialize};

/// Kolumna listy stacji. Nazwa nieznana tej wersji programu czyta się jako znak stacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallerColumn {
    Doing,
    Need,
    Why,
    Country,
    Grid,
    Distance,
    Azimuth,
    Snr,
    BestSnr,
    Df,
    Lotw,
    EqslAg,
    Contest,
    HearsMe,
    Band,
    Program,
    Since,
    Age,
    #[default]
    #[serde(other)]
    Call,
}

impl CallerColumn {
    /// Wszystkie kolumny w kolejności domyślnej.
    pub const ALL: [Self; 19] = [
        Self::Call,
        Self::Doing,
        Self::Need,
        Self::Why,
        Self::Country,
        Self::Grid,
        Self::Distance,
        Self::Azimuth,
        Self::Snr,
        Self::BestSnr,
        Self::Df,
        Self::Lotw,
        Self::EqslAg,
        Self::Contest,
        Self::HearsMe,
        Self::Band,
        Self::Program,
        Self::Since,
        Self::Age,
    ];

    const fn shown_by_default(self) -> bool {
        !matches!(
            self,
            Self::Why
                | Self::BestSnr
                | Self::Df
                | Self::EqslAg
                | Self::Contest
                | Self::Band
                | Self::Program
                | Self::Since
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnChoice {
    pub column: CallerColumn,
    pub visible: bool,
}

/// Filtry listy; pusty nie ukrywa niczego.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallerFilter {
    pub only_cq: bool,
    pub needed: bool,
    pub calls_me: bool,
    pub lotw: bool,
    pub eqsl_ag: bool,
    pub band: Option<String>,
    pub program: Option<String>,
    pub continent: Option<Continent>,
    pub min_snr: Option<i32>,
}

/// Co ukryło stację, w kolejności sprawdzania.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HiddenBy {
    /// Operator ukrył tę stację.
    Operator,
    /// Inny kwadrat niż wybrany na mapie.
    Square,
    Program,
    Band,
    Continent,
    OnlyCq,
    CallsMe,
    MinSnr,
    Lotw,
    EqslAg,
    Needed,
}

/// Dane stacji, od których zależą filtry. `None` znaczy, że program tego nie wie (nie ma listy,
/// dziennik się wczytuje): taka stacja nie jest ukrywana.
#[derive(Debug, Clone, Copy)]
pub struct FilterFacts<'a> {
    pub program: &'a str,
    pub band: &'a str,
    pub continent: Option<Continent>,
    pub calls_cq: bool,
    pub calls_me: bool,
    pub snr: i32,
    pub lotw: Option<bool>,
    pub eqsl_ag: Option<bool>,
    pub needed: Option<bool>,
}

impl CallerFilter {
    /// Pierwszy filtr, który ukrywa stację.
    #[must_use]
    pub fn hides(&self, station: &FilterFacts<'_>) -> Option<HiddenBy> {
        let no = |fact: Option<bool>| fact == Some(false);
        let other = |wanted: &Option<String>, is: &str| {
            wanted
                .as_deref()
                .is_some_and(|w| !w.eq_ignore_ascii_case(is))
        };
        let other_continent = |wanted| {
            station
                .continent
                .is_some_and(|continent| continent != wanted)
        };
        [
            (other(&self.program, station.program), HiddenBy::Program),
            (other(&self.band, station.band), HiddenBy::Band),
            (
                self.continent.is_some_and(other_continent),
                HiddenBy::Continent,
            ),
            (self.only_cq && !station.calls_cq, HiddenBy::OnlyCq),
            (self.calls_me && !station.calls_me, HiddenBy::CallsMe),
            (
                self.min_snr.is_some_and(|least| station.snr < least),
                HiddenBy::MinSnr,
            ),
            (self.lotw && no(station.lotw), HiddenBy::Lotw),
            (self.eqsl_ag && no(station.eqsl_ag), HiddenBy::EqslAg),
            (self.needed && no(station.needed), HiddenBy::Needed),
        ]
        .into_iter()
        .find_map(|(hides, by)| hides.then_some(by))
    }
}

/// Stacja ukryta przez operatora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenStation {
    pub call: String,
    /// Do kiedy (s, UTC); `None` na stałe.
    #[serde(default)]
    pub until: Option<i64>,
}

/// Najwięcej ukrytych stacji. Gdy brakuje miejsca, wraca ta, która i tak wróciłaby najwcześniej,
/// a z ukrytych na stałe ukryta najdawniej.
pub const MAX_HIDDEN: usize = 500;

/// Ustawienia listy stacji (zapisywane w konfiguracji).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallerSettings {
    pub columns: Vec<ColumnChoice>,
    pub sort: CallerColumn,
    pub descending: bool,
    /// Stacja, której nie słychać dłużej niż tyle minut, znika z listy.
    pub max_age_minutes: u32,
    pub filter: CallerFilter,
    pub hidden: Vec<HiddenStation>,
    /// Alerty z dekodów według reguł alertów spotów.
    pub alerts: bool,
}

impl Default for CallerSettings {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            sort: CallerColumn::Need,
            descending: false,
            max_age_minutes: 5,
            filter: CallerFilter::default(),
            hidden: Vec::new(),
            alerts: false,
        }
    }
}

impl CallerSettings {
    pub const AGE_RANGE: std::ops::RangeInclusive<u32> = 1..=60;

    /// Wszystkie kolumny w kolejności operatora, każda raz. Kolumny, których zapis nie zna
    /// (pusty albo ze starszej wersji), są na końcu.
    #[must_use]
    pub fn all_columns(&self) -> Vec<ColumnChoice> {
        let mut all: Vec<ColumnChoice> = Vec::with_capacity(CallerColumn::ALL.len());
        let default = CallerColumn::ALL.into_iter().map(|column| ColumnChoice {
            column,
            visible: column.shown_by_default(),
        });
        for choice in self.columns.iter().copied().chain(default) {
            if !all.iter().any(|known| known.column == choice.column) {
                all.push(choice);
            }
        }
        all
    }

    /// Pokazywane kolumny. Znak stacji jest zawsze: bez niego wiersz nic nie znaczy.
    #[must_use]
    pub fn shown_columns(&self) -> Vec<CallerColumn> {
        let all = self.all_columns().into_iter();
        all.filter(|choice| choice.visible || choice.column == CallerColumn::Call)
            .map(|choice| choice.column)
            .collect()
    }

    pub fn show_column(&mut self, column: CallerColumn, visible: bool) {
        let mut all = self.all_columns();
        if let Some(choice) = all.iter_mut().find(|choice| choice.column == column) {
            choice.visible = visible;
        }
        self.columns = all;
    }

    /// Przesuwa kolumnę o jedno miejsce.
    pub fn move_column(&mut self, column: CallerColumn, later: bool) {
        let mut all = self.all_columns();
        if let Some(at) = all.iter().position(|choice| choice.column == column) {
            let to = if later { at + 1 } else { at.wrapping_sub(1) };
            if to < all.len() {
                all.swap(at, to);
            }
        }
        self.columns = all;
    }

    /// Sortuje po kolumnie; druga taka sama odwraca kolejność.
    pub fn sort_by(&mut self, column: CallerColumn) {
        self.descending = self.sort == column && !self.descending;
        self.sort = column;
    }

    #[must_use]
    pub fn max_age_secs(&self) -> i64 {
        let minutes = self
            .max_age_minutes
            .clamp(*Self::AGE_RANGE.start(), *Self::AGE_RANGE.end());
        i64::from(minutes) * 60
    }

    #[must_use]
    pub fn is_hidden(&self, call: &str, now: i64) -> bool {
        self.hidden.iter().any(|station| {
            station.call.eq_ignore_ascii_case(call) && station.until.is_none_or(|until| now < until)
        })
    }

    pub fn hide(&mut self, call: &str, until: Option<i64>) {
        self.show(call);
        if self.hidden.len() >= MAX_HIDDEN {
            let stations = self.hidden.iter().enumerate();
            let first = stations.min_by_key(|(_, station)| station.until.unwrap_or(i64::MAX));
            if let Some(index) = first.map(|(index, _)| index) {
                self.hidden.remove(index);
            }
        }
        self.hidden.push(HiddenStation {
            call: call.to_ascii_uppercase(),
            until,
        });
    }

    pub fn show(&mut self, call: &str) {
        self.hidden
            .retain(|station| !station.call.eq_ignore_ascii_case(call));
    }

    /// Usuwa stacje, których czas ukrycia minął; `true`, gdy coś usunięto.
    pub fn forget_expired(&mut self, now: i64) -> bool {
        let before = self.hidden.len();
        self.hidden
            .retain(|station| station.until.is_none_or(|until| now < until));
        self.hidden.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATION: FilterFacts<'static> = FilterFacts {
        program: "WSJT-X",
        band: "20m",
        continent: Some(Continent::Na),
        calls_cq: true,
        calls_me: false,
        snr: -10,
        lotw: Some(true),
        eqsl_ag: Some(false),
        needed: Some(true),
    };

    #[test]
    fn an_empty_filter_hides_nothing_and_each_one_names_itself() {
        type Case = (fn(&mut CallerFilter), Option<HiddenBy>);
        assert_eq!(CallerFilter::default().hides(&STATION), None);
        let cases: [Case; 14] = [
            (|f| f.only_cq = true, None),
            (|f| f.calls_me = true, Some(HiddenBy::CallsMe)),
            (|f| f.lotw = true, None),
            (|f| f.eqsl_ag = true, Some(HiddenBy::EqslAg)),
            (|f| f.needed = true, None),
            (|f| f.band = Some("20M".to_string()), None),
            (|f| f.band = Some("40m".to_string()), Some(HiddenBy::Band)),
            (
                |f| f.program = Some("JTDX".to_string()),
                Some(HiddenBy::Program),
            ),
            (|f| f.program = Some("WSJT-X".to_string()), None),
            (|f| f.continent = Some(Continent::Na), None),
            (
                |f| f.continent = Some(Continent::Eu),
                Some(HiddenBy::Continent),
            ),
            (|f| f.min_snr = Some(-10), None),
            (|f| f.min_snr = Some(-9), Some(HiddenBy::MinSnr)),
            (
                |f| (f.eqsl_ag, f.min_snr) = (true, Some(0)),
                Some(HiddenBy::MinSnr),
            ),
        ];
        for (index, (set, expected)) in cases.into_iter().enumerate() {
            let mut filter = CallerFilter::default();
            set(&mut filter);
            assert_eq!(filter.hides(&STATION), expected, "case {index}");
        }
    }

    /// Brak danych to nie „nie”.
    #[test]
    fn what_is_unknown_is_not_hidden() {
        let unknown = FilterFacts {
            continent: None,
            lotw: None,
            eqsl_ag: None,
            needed: None,
            ..STATION
        };
        let filter = CallerFilter {
            needed: true,
            lotw: true,
            eqsl_ag: true,
            continent: Some(Continent::Eu),
            ..CallerFilter::default()
        };
        assert_eq!(filter.hides(&unknown), None);
    }

    #[test]
    fn columns_keep_the_order_and_survive_other_versions() {
        let mut settings = CallerSettings::default();
        assert_eq!(settings.all_columns().len(), CallerColumn::ALL.len());
        settings.move_column(CallerColumn::Age, false);
        settings.move_column(CallerColumn::Call, false);
        settings.show_column(CallerColumn::Why, true);
        let shown = settings.shown_columns();
        assert_eq!(shown[0], CallerColumn::Call);
        assert!(shown.contains(&CallerColumn::Why));
        let all = settings.all_columns();
        assert_eq!(all[CallerColumn::ALL.len() - 2].column, CallerColumn::Age);

        let saved = r#"{"columns":[{"column":"age","visible":true},{"column":"from_the_future",
            "visible":false},{"column":"age","visible":false}],"sort":"from_the_future"}"#;
        let read: CallerSettings = serde_json::from_str(saved).unwrap();
        assert_eq!(read.sort, CallerColumn::Call);
        let shown = read.shown_columns();
        assert_eq!(shown[..2], [CallerColumn::Age, CallerColumn::Call]);
        assert_eq!(read.all_columns().len(), CallerColumn::ALL.len());
        let again = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<CallerSettings>(&again).unwrap(),
            settings
        );
        for column in CallerColumn::ALL {
            let text = serde_json::to_string(&column).unwrap();
            assert_eq!(serde_json::from_str::<CallerColumn>(&text).unwrap(), column);
        }
    }

    #[test]
    fn sorting_twice_by_a_column_turns_it_round() {
        let mut settings = CallerSettings::default();
        settings.sort_by(CallerColumn::Snr);
        assert_eq!(
            (settings.sort, settings.descending),
            (CallerColumn::Snr, false)
        );
        settings.sort_by(CallerColumn::Snr);
        assert!(settings.descending);
        settings.sort_by(CallerColumn::Age);
        assert!(!settings.descending);
    }

    #[test]
    fn a_hidden_station_comes_back() {
        let mut settings = CallerSettings::default();
        settings.hide("k1abc", Some(100));
        settings.hide("K2ABC", None);
        assert!(settings.is_hidden("K1ABC", 99) && !settings.is_hidden("K1ABC", 100));
        assert!(settings.is_hidden("k2abc", i64::MAX));
        assert!(!settings.forget_expired(99));
        assert!(settings.forget_expired(100));
        assert_eq!(settings.hidden.len(), 1);
        settings.show("K2abc");
        assert_eq!(settings.hidden, []);
        for n in 0..MAX_HIDDEN {
            settings.hide(&format!("K{n}"), (n % 2 == 0).then_some(1_000 + n as i64));
        }
        settings.hide("NEW1", None);
        assert_eq!(settings.hidden.len(), MAX_HIDDEN);
        assert!(!settings.is_hidden("K0", 0), "the one due first");
    }
}
