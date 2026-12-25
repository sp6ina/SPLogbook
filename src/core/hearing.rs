// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Kto mnie słyszy” (`v1.6.0` #3, `3A`): zgłoszenia własnego znaku z PSK Reporter i ze
//! skimmerów RBN.
//!
//! Zbiór żyje w pamięci, ma limit liczby i 24 godzin. SNR w obu źródłach jest mierzony inaczej,
//! więc każde zgłoszenie zachowuje swoje źródło i wartości nie są łączone ani uśredniane.

use crate::core::geo::{
    Coordinates, calculate_bearing_deg, calculate_distance_km, locator_to_coordinates,
};
use std::cmp::Ordering;

#[path = "hearing_map.rs"]
pub mod map;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Jak długo zgłoszenie jest pokazywane.
pub const MAX_AGE_SECS: i64 = 24 * 3600;
/// Najwięcej zgłoszeń; ustępują najstarsze.
pub const MAX_REPORTS: usize = 5000;
/// Zegar zgłaszającego może się trochę spieszyć; dalszą przyszłość program odrzuca.
pub(crate) const MAX_AHEAD_SECS: i64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HeardSource {
    PskReporter,
    Rbn,
}

impl HeardSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::PskReporter => "PSK Reporter",
            Self::Rbn => "RBN",
        }
    }
}

/// Jedno zgłoszenie: kto, kiedy i na jakiej częstotliwości usłyszał stację operatora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub receiver: String,
    /// Lokator odbiorcy; RBN go nie podaje.
    pub locator: Option<String>,
    /// Znak, który nadawał operator (np. z `/P`).
    pub sender: String,
    pub frequency_hz: u64,
    pub at: i64,
    pub mode: String,
    pub snr_db: Option<i16>,
    pub source: HeardSource,
}

impl Heard {
    /// Pasmo amatorskie albo pusty napis.
    pub fn band(&self) -> &'static str {
        #[allow(clippy::cast_precision_loss)]
        let khz = self.frequency_hz as f64 / 1000.0;
        crate::core::bandplan::freq_khz_to_band(khz).unwrap_or("")
    }

    fn key(&self) -> Key {
        Key {
            source: self.source,
            receiver: self.receiver.clone(),
            sender: self.sender.clone(),
            band: self.band(),
            mode: self.mode.clone(),
        }
    }
}

/// To samo źródło, odbiorca, znak, pasmo i emisja: na liście zostaje najświeższe zgłoszenie.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    source: HeardSource,
    receiver: String,
    sender: String,
    band: &'static str,
    mode: String,
}

#[derive(Debug, Clone, Default)]
pub struct HeardSet {
    reports: HashMap<Key, Heard>,
    version: u64,
}

impl HeardSet {
    pub fn len(&self) -> usize {
        self.reports.len()
    }

    pub fn is_empty(&self) -> bool {
        self.reports.is_empty()
    }

    /// Rośnie przy każdej zmianie.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn iter(&self) -> impl Iterator<Item = &Heard> {
        self.reports.values()
    }

    /// Dokłada zgłoszenia. Powtórzone, starsze niż doba i z przyszłości nic nie zmieniają.
    pub fn extend(&mut self, reports: impl IntoIterator<Item = Heard>, now: i64) {
        let mut changed = false;
        for report in reports {
            if report.at < now - MAX_AGE_SECS || report.at > now + MAX_AHEAD_SECS {
                continue;
            }
            let key = report.key();
            if self
                .reports
                .get(&key)
                .is_some_and(|old| old.at >= report.at)
            {
                continue;
            }
            self.reports.insert(key, report);
            changed = true;
            // Zapas, żeby porządkować rzadko; limit obowiązuje po każdym dołożeniu.
            if self.reports.len() >= 2 * MAX_REPORTS {
                self.trim();
            }
        }
        if changed {
            self.trim();
            self.version += 1;
        }
    }

    fn trim(&mut self) {
        if self.reports.len() <= MAX_REPORTS {
            return;
        }
        let mut times: Vec<i64> = self.reports.values().map(|report| report.at).collect();
        times.sort_unstable_by(|a, b| b.cmp(a));
        let oldest = times[MAX_REPORTS - 1];
        self.reports.retain(|_, report| report.at >= oldest);
        // Wiele zgłoszeń z tej samej sekundy na granicy: limit i tak obowiązuje.
        let extra = self.reports.len() - MAX_REPORTS.min(self.reports.len());
        let surplus: Vec<Key> = self
            .reports
            .iter()
            .filter(|(_, report)| report.at == oldest)
            .map(|(key, _)| key.clone())
            .take(extra)
            .collect();
        for key in surplus {
            self.reports.remove(&key);
        }
    }

    /// Usuwa zgłoszenia starsze niż doba, a po cofnięciu zegara także te z przyszłości: inaczej
    /// przez wiele godzin zasłaniałyby nowe zgłoszenia tych samych odbiorców.
    pub fn prune(&mut self, now: i64) {
        let times = now - MAX_AGE_SECS..=now + MAX_AHEAD_SECS;
        self.retain(|report| times.contains(&report.at));
    }

    /// Zostawia tylko pasujące zgłoszenia (np. po zmianie znaku stacji).
    pub fn retain(&mut self, keep: impl Fn(&Heard) -> bool) {
        let before = self.reports.len();
        self.reports.retain(|_, report| keep(report));
        if self.reports.len() != before {
            self.version += 1;
        }
    }
}

/// Gdzie jest odbiorca.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeardPlace {
    pub at: Coordinates,
    /// Środek kraju z prefiksu znaku, bo zgłoszenie nie ma lokatora (RBN go nie podaje).
    pub approximate: bool,
}

/// Zgłoszenie z danymi do pokazania.
#[derive(Debug, Clone, PartialEq)]
pub struct HeardRow {
    pub heard: Heard,
    pub band: &'static str,
    pub country: String,
    /// `None`, gdy nie ma ani lokatora, ani znanego prefiksu.
    pub place: Option<HeardPlace>,
    /// Od stacji operatora do [`Self::place`], więc czasem też przybliżone.
    pub distance_km: Option<f64>,
    pub azimuth_deg: Option<f64>,
}

impl HeardRow {
    #[must_use]
    pub fn is_approximate(&self) -> bool {
        self.place.is_some_and(|place| place.approximate)
    }

    /// Odległość liczona z lokatora odbiorcy.
    #[must_use]
    pub fn exact_distance_km(&self) -> Option<f64> {
        self.distance_km.filter(|_| !self.is_approximate())
    }
}

/// Zgłoszenia z ilu ostatnich minut pokazać.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeardWindow {
    Quarter,
    Hour,
    #[default]
    Day,
}

impl HeardWindow {
    pub const ALL: [Self; 3] = [Self::Quarter, Self::Hour, Self::Day];

    #[must_use]
    pub const fn secs(self) -> i64 {
        match self {
            Self::Quarter => 15 * 60,
            Self::Hour => 3600,
            Self::Day => MAX_AGE_SECS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeardColumn {
    Receiver,
    Country,
    Distance,
    Azimuth,
    Band,
    Mode,
    Snr,
    #[default]
    Time,
    Source,
}

/// Co i w jakiej kolejności pokazać.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeardView {
    pub band: Option<String>,
    pub mode: Option<String>,
    pub window: HeardWindow,
    pub column: HeardColumn,
    pub ascending: bool,
}

/// Jedno pasmo w podsumowaniu.
#[derive(Debug, Clone, PartialEq)]
pub struct BandSummary {
    pub band: &'static str,
    /// Różni odbiorcy, z obu źródeł razem.
    pub receivers: usize,
    pub countries: usize,
    /// Najdalszy odbiorca ze znanym lokatorem.
    pub farthest: Option<(String, f64)>,
}

/// Wiersze zbioru z krajem, miejscem, odległością i azymutem. `country` zwraca nazwę i środek
/// kraju z prefiksu znaku; dla nieznanego pusty napis.
pub fn rows(
    set: &HeardSet,
    station: Option<Coordinates>,
    country: impl Fn(&str) -> (String, Option<Coordinates>),
) -> Vec<HeardRow> {
    let locator = |heard: &Heard| locator_to_coordinates(heard.locator.as_deref()?).ok();
    let place = |at, approximate| HeardPlace { at, approximate };
    set.iter()
        .map(|heard| {
            let (country, centre) = country(&heard.receiver);
            let exact = locator(heard).map(|at| place(at, false));
            let place = exact.or_else(|| centre.map(|at| place(at, true)));
            let route = station.zip(place).map(|(here, there)| (here, there.at));
            HeardRow {
                band: heard.band(),
                country,
                place,
                distance_km: route.map(|(here, there)| calculate_distance_km(here, there)),
                azimuth_deg: route.map(|(here, there)| calculate_bearing_deg(here, there)),
                heard: heard.clone(),
            }
        })
        .collect()
}

pub(crate) fn band_order(band: &str) -> usize {
    let bands = crate::core::bandplan::AMATEUR_BANDS.iter();
    let place = bands.enumerate().find(|(_, known)| known.name == band);
    place.map_or(usize::MAX, |(index, _)| index)
}

/// Znane wartości według kierunku, nieznane zawsze na końcu.
fn known<T: PartialOrd>(
    a: Option<T>,
    b: Option<T>,
    turn: impl Fn(Ordering) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => turn(a.partial_cmp(&b).unwrap_or(Ordering::Equal)),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

impl HeardView {
    /// Numery wierszy po filtrach, w kolejności wybranej kolumny; puste wartości są na końcu.
    /// Zgłoszenie, którego zegar trochę się spieszy, należy do najnowszych.
    pub fn select(&self, rows: &[HeardRow], now: i64) -> Vec<usize> {
        let since = now - self.window.secs();
        let chosen = |filter: &Option<String>, value: &str| {
            filter.as_ref().is_none_or(|wanted| wanted == value)
        };
        let mut picked: Vec<usize> = (0..rows.len())
            .filter(|&i| {
                rows[i].heard.at >= since
                    && chosen(&self.band, rows[i].band)
                    && chosen(&self.mode, &rows[i].heard.mode)
            })
            .collect();
        picked.sort_by(|&a, &b| self.compare(&rows[a], &rows[b]));
        picked
    }

    fn compare(&self, a: &HeardRow, b: &HeardRow) -> std::cmp::Ordering {
        let turn = |order: Ordering| {
            if self.ascending {
                order
            } else {
                order.reverse()
            }
        };
        let text = |value: &str| (!value.is_empty()).then(|| value.to_string());
        let order = match self.column {
            HeardColumn::Receiver => turn(a.heard.receiver.cmp(&b.heard.receiver)),
            HeardColumn::Country => known(text(&a.country), text(&b.country), turn),
            HeardColumn::Distance => known(a.distance_km, b.distance_km, turn),
            HeardColumn::Azimuth => known(a.azimuth_deg, b.azimuth_deg, turn),
            HeardColumn::Band => turn(band_order(a.band).cmp(&band_order(b.band))),
            HeardColumn::Mode => turn(a.heard.mode.cmp(&b.heard.mode)),
            // SNR różnych źródeł nie jest porównywany: najpierw źródło, potem wartość.
            HeardColumn::Snr => (a.heard.source.cmp(&b.heard.source))
                .then_with(|| known(a.heard.snr_db, b.heard.snr_db, turn)),
            HeardColumn::Time => turn(a.heard.at.cmp(&b.heard.at)),
            HeardColumn::Source => turn(a.heard.source.cmp(&b.heard.source)),
        };
        order
            .then_with(|| b.heard.at.cmp(&a.heard.at))
            .then_with(|| a.heard.receiver.cmp(&b.heard.receiver))
            .then_with(|| a.heard.mode.cmp(&b.heard.mode))
    }
}

/// Podsumowanie na pasmo, w kolejności pasm; częstotliwości spoza pasm są pominięte.
pub fn summary<'a>(rows: impl IntoIterator<Item = &'a HeardRow>) -> Vec<BandSummary> {
    #[derive(Default)]
    struct Band<'a> {
        receivers: HashSet<&'a str>,
        countries: HashSet<&'a str>,
        farthest: Option<(&'a str, f64)>,
    }
    let mut bands: BTreeMap<(usize, &'static str), Band<'_>> = BTreeMap::new();
    for row in rows.into_iter().filter(|row| !row.band.is_empty()) {
        let band = bands.entry((band_order(row.band), row.band)).or_default();
        band.receivers.insert(&row.heard.receiver);
        if !row.country.is_empty() {
            band.countries.insert(&row.country);
        }
        if let Some(km) = row.exact_distance_km()
            && band.farthest.is_none_or(|(_, farthest)| km > farthest)
        {
            band.farthest = Some((&row.heard.receiver, km));
        }
    }
    bands
        .into_iter()
        .map(|((_, band), found)| BandSummary {
            band,
            receivers: found.receivers.len(),
            countries: found.countries.len(),
            farthest: found.farthest.map(|(call, km)| (call.to_string(), km)),
        })
        .collect()
}

#[cfg(test)]
#[path = "hearing_tests.rs"]
mod tests;
