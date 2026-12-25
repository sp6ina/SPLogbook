// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Gdzie teraz zawołać?” (`v1.6.0` #3, `3B`, K-1): punkty stacji ze spotów i wybór najlepszych.
//!
//! Wszystkie punkty są w tym pliku. Potrzeba waży najwięcej, każdy pomiar (ktoś słyszy stację
//! blisko mnie, ktoś słyszy mnie blisko niej) więcej niż model propagacji razem z linią
//! zmierzchu. Brak danych daje zero punktów, a nie karę.

use crate::core::contest_spot::ContestNeed;
use crate::core::geo::{Coordinates, calculate_distance_km, calculate_solar_position};
use crate::core::hearing::HeardRow;
use crate::core::spot_need::SpotNeed;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// Najwięcej stacji na liście.
pub const MAX_ADVICE: usize = 5;
/// Domyślny i największy wiek spotu w minutach.
pub const SPOT_MINUTES: u16 = 15;
pub const MAX_SPOT_MINUTES: u16 = 60;
/// Zgłoszenia mojego sygnału z ostatniej godziny.
pub const HEARD_SECS: i64 = 3600;
/// Odbiorca tak blisko stacji (albo w jej kraju) mówi o drodze do niej.
pub const NEAR_KM: f64 = 1000.0;
/// Zgłaszający w tej odległości ode mnie: `(najwyżej km, punkty)`.
const HEARD_HERE: [(u32, u16); 3] = [(500, 30), (1000, 25), (2000, 20)];
/// Ilu odbiorców koło stacji mnie słyszy: `(co najmniej, punkty)`.
const HEARD_THERE: [(usize, u16); 3] = [(4, 30), (2, 25), (1, 20)];
const MODEL_POINTS: u16 = 10;
const TWILIGHT_POINTS: u16 = 5;
const FRESH_POINTS: u16 = 10;
/// Zmierzch pomaga na dolnych pasmach.
const TWILIGHT_MAX_MHZ: f64 = 10.2;

/// Składnik wyniku.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Need,
    HeardHere,
    HeardThere,
    Model,
    Twilight,
    Freshness,
}

impl Part {
    pub const ALL: [Self; 6] = [
        Self::Need,
        Self::HeardHere,
        Self::HeardThere,
        Self::Model,
        Self::Twilight,
        Self::Freshness,
    ];

    /// Najwięcej punktów za składnik.
    #[must_use]
    pub const fn max(self) -> u16 {
        match self {
            Self::Need => award_points(SpotNeed::Atno),
            Self::HeardHere => HEARD_HERE[0].1,
            Self::HeardThere => HEARD_THERE[0].1,
            Self::Model => MODEL_POINTS,
            Self::Twilight => TWILIGHT_POINTS,
            Self::Freshness => FRESH_POINTS,
        }
    }
}

/// Punkty statusu do dyplomów, w kolejności ważności statusów.
const fn award_points(need: SpotNeed) -> u16 {
    match need {
        SpotNeed::Atno => 100,
        SpotNeed::NewBand => 85,
        SpotNeed::NewMode => 75,
        SpotNeed::NewSlot => 65,
        SpotNeed::Unconfirmed | SpotNeed::Worked | SpotNeed::Standard => 0,
    }
}

/// Punkty mnożnika w trwających zawodach.
const fn session_points(need: ContestNeed) -> u16 {
    match need {
        ContestNeed::DoubleMult => 95,
        ContestNeed::Mult => 85,
        ContestNeed::PossibleMult => 70,
        ContestNeed::NewQso | ContestNeed::Dupe | ContestNeed::NotCounted => 0,
    }
}

const REFERENCE_POINTS: u16 = 60;

/// Po co ta stacja: do dyplomów, w zawodach i nowa referencja (POTA, WWFF…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    pub award: SpotNeed,
    pub contest: Option<ContestNeed>,
    pub reference: Option<String>,
}

/// Najważniejszy powód.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason<'a> {
    Award(SpotNeed),
    Contest(ContestNeed),
    Reference(&'a str),
}

impl Need {
    /// Powody z punktami, od najważniejszego. Stacja zrobiona na tym paśmie i tą emisją nie ma
    /// żadnego; w zawodach liczy się sesja, więc mnożnik z dawnego QSO w dzienniku zostaje.
    #[must_use]
    pub fn reasons(&self) -> Vec<(Reason<'_>, u16)> {
        let mult = self.contest.is_some_and(|need| session_points(need) > 0);
        let worked = self.award == SpotNeed::Worked && !mult;
        if worked || self.contest == Some(ContestNeed::Dupe) {
            return Vec::new();
        }
        let award = (Reason::Award(self.award), award_points(self.award));
        let contest = (self.contest).map(|need| (Reason::Contest(need), session_points(need)));
        let reference =
            (self.reference.as_deref()).map(|r| (Reason::Reference(r), REFERENCE_POINTS));
        let mut reasons: Vec<_> = [Some(award), contest, reference]
            .into_iter()
            .flatten()
            .filter(|(_, points)| *points > 0)
            .collect();
        reasons.sort_by_key(|(_, points)| std::cmp::Reverse(*points));
        reasons
    }

    /// Liczy się tylko najważniejszy powód.
    #[must_use]
    pub fn points(&self) -> u16 {
        self.reasons().first().map_or(0, |(_, points)| *points)
    }
}

/// Zgłaszający stację najbliżej mnie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardHere {
    pub by: String,
    /// Odległość według środka kraju zgłaszającego; `None` = mój własny odbiornik (WSJT-X).
    pub km: Option<u32>,
    pub at: i64,
}

/// Odbiorcy mojego sygnału na tym paśmie w ostatniej godzinie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeardThere {
    /// W kraju stacji albo do [`NEAR_KM`] od niej.
    pub near: usize,
    /// Wszędzie.
    pub all: usize,
}

/// Linia zmierzchu na trasie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Twilight {
    /// Nie ma znaczenia na tym paśmie.
    HighBand,
    None,
    Here,
    There,
    Both,
}

/// Wszystko, co program wie o stacji; `None` = brak danych.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub need: Need,
    pub heard_here: Option<HeardHere>,
    pub heard_there: Option<HeardThere>,
    /// Niezawodność trasy w procentach według modelu.
    pub model_pct: Option<u32>,
    pub twilight: Option<Twilight>,
    /// Kiedy przyszło ostatnie zgłoszenie.
    pub at: i64,
}

/// Punkty składników. Wynik to zawsze ich suma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Score([u16; Part::ALL.len()]);

impl Score {
    /// `now` i `max_age_secs` wyznaczają świeżość.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn of(facts: &Facts, now: i64, max_age_secs: i64) -> Self {
        let points = |part| match part {
            Part::Need => facts.need.points(),
            Part::HeardHere => facts.heard_here.as_ref().map_or(0, |heard| {
                let km = heard.km.unwrap_or_default();
                let step = HEARD_HERE.iter().find(|(most, _)| km <= *most);
                step.map_or(0, |(_, points)| *points)
            }),
            Part::HeardThere => facts.heard_there.map_or(0, |heard| {
                let step = HEARD_THERE.iter().find(|(least, _)| heard.near >= *least);
                step.map_or(0, |(_, points)| *points)
            }),
            Part::Model => {
                let percent = facts.model_pct.unwrap_or_default().min(100) as u16;
                (percent * MODEL_POINTS + 50) / 100
            }
            Part::Twilight => match facts.twilight {
                Some(Twilight::Here | Twilight::There | Twilight::Both) => TWILIGHT_POINTS,
                Some(Twilight::HighBand | Twilight::None) | None => 0,
            },
            Part::Freshness => {
                let most = max_age_secs.max(1);
                let left = most - (now - facts.at).clamp(0, most);
                (left * i64::from(FRESH_POINTS) / most) as u16
            }
        };
        Self(Part::ALL.map(points))
    }

    /// Składniki w kolejności [`Part::ALL`]; żaden nie jest pominięty.
    pub fn parts(&self) -> impl Iterator<Item = (Part, u16)> {
        Part::ALL.into_iter().zip(self.0)
    }

    #[must_use]
    pub fn total(&self) -> u16 {
        self.0.iter().sum()
    }
}

/// Stacja do porównania: numer spotu na liście wywołującego, znak i dane.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub index: usize,
    pub call: String,
    pub facts: Facts,
    pub score: Score,
}

/// Lepsza stacja pierwsza: punkty, potem świeższy spot, a na końcu znak i numer, żeby kolejność
/// nie zależała od przypadku.
fn better_first(a: &Candidate, b: &Candidate) -> Ordering {
    (b.score.total().cmp(&a.score.total()))
        .then_with(|| b.facts.at.cmp(&a.facts.at))
        .then_with(|| a.call.cmp(&b.call))
        .then_with(|| a.index.cmp(&b.index))
}

/// Najlepsze stacje, każda raz (na swoim najlepszym paśmie).
#[must_use]
pub fn best(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.retain(|candidate| candidate.facts.need.points() > 0);
    candidates.sort_by(better_first);
    let mut calls = HashSet::new();
    candidates.retain(|candidate| calls.len() < MAX_ADVICE && calls.insert(candidate.call.clone()));
    candidates
}

/// Kto słyszał mnie na każdym paśmie w ostatniej godzinie.
#[derive(Debug, Default)]
pub struct MyReports<'a> {
    bands: HashMap<&'static str, Vec<&'a HeardRow>>,
}

impl<'a> MyReports<'a> {
    #[must_use]
    pub fn new(rows: &'a [HeardRow], now: i64) -> Self {
        let mut bands: HashMap<&'static str, Vec<&'a HeardRow>> = HashMap::new();
        for row in rows.iter().filter(|row| row.heard.at >= now - HEARD_SECS) {
            bands.entry(row.band).or_default().push(row);
        }
        Self { bands }
    }

    /// `None`, gdy na tym paśmie nikt mnie nie zgłosił: wtedy nic nie wiadomo o drodze do stacji.
    #[must_use]
    pub fn near(&self, band: &str, country: &str, at: Option<Coordinates>) -> Option<HeardThere> {
        let rows = self.bands.get(band)?;
        let is_near = |row: &&&HeardRow| {
            let same_country = !country.is_empty() && row.country == country;
            // Przybliżone miejsce (środek kraju) nie mówi nic o odległości od stacji.
            let place = row.place.filter(|place| !place.approximate);
            let distance = at.zip(place).map(|(a, b)| calculate_distance_km(a, b.at));
            same_country || distance.is_some_and(|km| km <= NEAR_KM)
        };
        let calls = |rows: &mut dyn Iterator<Item = &&HeardRow>| {
            let calls: HashSet<&str> = rows.map(|row| row.heard.receiver.as_str()).collect();
            calls.len()
        };
        Some(HeardThere {
            near: calls(&mut rows.iter().filter(is_near)),
            all: calls(&mut rows.iter()),
        })
    }
}

/// Czy na końcach trasy jest teraz zmierzch.
#[must_use]
pub fn twilight(
    here: Coordinates,
    there: Coordinates,
    freq_mhz: f64,
    (day_of_year, utc_hours): (u32, f64),
) -> Twilight {
    if freq_mhz > TWILIGHT_MAX_MHZ {
        return Twilight::HighBand;
    }
    let is_twilight = |at| calculate_solar_position(at, day_of_year, utc_hours).is_grayline;
    match (is_twilight(here), is_twilight(there)) {
        (true, true) => Twilight::Both,
        (true, false) => Twilight::Here,
        (false, true) => Twilight::There,
        (false, false) => Twilight::None,
    }
}

#[cfg(test)]
#[path = "call_advice_tests.rs"]
mod tests;
