// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pogoda kosmiczna (`v1.6.0` #3, `3A`): wartości z czasem pomiaru i źródłem.
//!
//! * [`parse`] — odczyt odpowiedzi NOAA SWPC;
//! * [`wwv`] — zapas: linia `WWV de …` z klastra DX;
//! * [`events`] — burza i zanik radiowy: jedno powiadomienie na zdarzenie.
//!
//! Brak danych to `None`, nigdy liczba. Po upływie ważności wartość zostaje do pokazania z jej
//! wiekiem, ale [`SpaceWeather::flux_now`] i [`SpaceWeather::kp_now`] jej nie oddają, więc nie
//! wchodzi do obliczeń.

pub mod events;
pub mod parse;
pub mod wwv;

#[cfg(test)]
mod tests;

use jiff::civil::Date;

pub const HOUR: i64 = 3600;
/// SFI mierzy się raz dziennie w południe w Penticton (20:00 UTC); zapas na opóźnienie.
pub const FLUX_VALID_SECS: i64 = 36 * HOUR;
/// Kp to wskaźnik trzygodzinny.
pub const KP_VALID_SECS: i64 = 3 * HOUR;
pub const XRAY_VALID_SECS: i64 = HOUR;
pub const SCALES_VALID_SECS: i64 = 3 * HOUR;
/// Wartości z linii WWV zmieniają się co trzy godziny.
pub const WWV_VALID_SECS: i64 = 6 * HOUR;
/// O tyle zegar komputera może się spóźniać względem źródła.
const CLOCK_BEHIND_SECS: i64 = HOUR;

/// Kto podał wartość.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Noaa,
    /// Linia `WWV de …` z klastra DX.
    ClusterWwv,
}

/// Wartość z czasem pomiaru podanym przez źródło.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading<T> {
    pub value: T,
    pub at: i64,
    pub source: Source,
}

impl<T> Reading<T> {
    pub fn noaa(value: T, at: i64) -> Self {
        Self {
            value,
            at,
            source: Source::Noaa,
        }
    }

    pub fn age_secs(&self, now: i64) -> i64 {
        (now - self.at).max(0)
    }

    pub fn is_fresh(&self, valid_secs: i64, now: i64) -> bool {
        (-CLOCK_BEHIND_SECS..=valid_secs).contains(&(now - self.at))
    }
}

/// Bieżące Kp: `index` (0–9) wchodzi do obliczeń, `estimated` jest dokładniejszą wartością.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Kp {
    pub estimated: f64,
    pub index: u8,
}

/// Klasa rozbłysku, np. `C1.5`.
#[derive(Debug, Clone, PartialEq)]
pub struct XrayClass(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KpKind {
    Observed,
    /// Wstępna wartość z bieżącego okresu.
    Estimated,
    Predicted,
}

/// Kp z trzech godzin od `start`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KpPeriod {
    pub start: i64,
    pub kp: f64,
    pub kind: KpKind,
}

/// Skale NOAA: zanik radiowy `R`, promieniowanie `S`, burza geomagnetyczna `G` (0–5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scales {
    pub r: Option<u8>,
    pub s: Option<u8>,
    pub g: Option<u8>,
}

/// Prognoza skal na jeden dzień; prawdopodobieństwa w procentach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScalesForecast {
    pub date: Date,
    pub g: Option<u8>,
    pub r_minor_pct: Option<u8>,
    pub r_major_pct: Option<u8>,
    pub s_pct: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailySolar {
    pub date: Date,
    pub flux: Option<u16>,
    pub sunspots: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyGeomagnetic {
    pub date: Date,
    /// Planetarny indeks A z całej doby.
    pub a: Option<u16>,
}

/// Wszystko, co wiadomo o pogodzie kosmicznej.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpaceWeather {
    pub flux: Option<Reading<f64>>,
    pub kp: Option<Reading<Kp>>,
    pub xray: Option<Reading<XrayClass>>,
    /// Ostatni rozbłysk; czas to jego maksimum.
    pub flare: Option<Reading<XrayClass>>,
    pub scales: Option<Reading<Scales>>,
    pub scales_forecast: Vec<ScalesForecast>,
    pub kp_periods: Vec<KpPeriod>,
    pub daily_solar: Vec<DailySolar>,
    pub daily_geomagnetic: Vec<DailyGeomagnetic>,
    pub wwv: Option<wwv::WwvReport>,
}

/// Czego brakuje do prognozy pasm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingIndices {
    Flux,
    Kp,
    Both,
}

/// Wskaźniki do obliczeń, z ich źródłami.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indices {
    pub sfi: u32,
    pub k_index: u8,
    pub sources: (Source, Source),
}

/// Ocena warunków propagacyjnych.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandCondition {
    Poor,
    Fair,
    Good,
}

impl SpaceWeather {
    /// Aktualne SFI: z NOAA, a gdy go nie ma albo jest nieaktualne — z klastra.
    pub fn flux_now(&self, now: i64) -> Option<Reading<f64>> {
        let noaa = self.flux.filter(|r| r.is_fresh(FLUX_VALID_SECS, now));
        noaa.or_else(|| Some(self.wwv.as_ref()?.fresh(now)?.flux_reading()))
    }

    /// Aktualne Kp: z NOAA, a gdy go nie ma albo jest nieaktualne — z klastra.
    pub fn kp_now(&self, now: i64) -> Option<Reading<Kp>> {
        let noaa = self.kp.filter(|r| r.is_fresh(KP_VALID_SECS, now));
        noaa.or_else(|| Some(self.wwv.as_ref()?.fresh(now)?.kp_reading()))
    }

    /// Indeks A z ostatniej pełnej doby, najwyżej przedwczorajszej.
    pub fn a_index(&self) -> Option<(Date, u16)> {
        let mut days = self.daily_geomagnetic.iter().rev();
        days.find_map(|day| Some((day.date, day.a?)))
    }

    pub fn a_now(&self, now: i64) -> Option<u16> {
        let daily = self.a_index().filter(|(date, _)| day_is_recent(*date, now));
        let daily = daily.map(|(_, a)| a);
        daily.or_else(|| Some(self.wwv.as_ref()?.fresh(now)?.a))
    }

    /// Liczba plam z ostatniego dnia, dla którego jest znana.
    pub fn sunspots(&self) -> Option<(Date, u16)> {
        let mut days = self.daily_solar.iter().rev();
        days.find_map(|day| Some((day.date, day.sunspots?)))
    }

    pub fn scales_now(&self, now: i64) -> Option<Reading<Scales>> {
        self.scales.filter(|r| r.is_fresh(SCALES_VALID_SECS, now))
    }

    /// Wskaźniki do prognozy pasm albo informacja, których brakuje.
    pub fn indices(&self, now: i64) -> Result<Indices, MissingIndices> {
        match (self.flux_now(now), self.kp_now(now)) {
            (Some(flux), Some(kp)) => Ok(Indices {
                sfi: flux.value.round() as u32,
                k_index: kp.value.index,
                sources: (flux.source, kp.source),
            }),
            (None, Some(_)) => Err(MissingIndices::Flux),
            (Some(_), None) => Err(MissingIndices::Kp),
            (None, None) => Err(MissingIndices::Both),
        }
    }

    /// Szacunek dla pasm wyższych (20–10 m) w dzień.
    pub fn hf_day_condition(&self, now: i64) -> Option<BandCondition> {
        let indices = self.indices(now).ok()?;
        Some(if indices.k_index >= 4 {
            BandCondition::Poor
        } else if indices.sfi >= 120 {
            BandCondition::Good
        } else if indices.sfi >= 85 {
            BandCondition::Fair
        } else {
            BandCondition::Poor
        })
    }

    /// Szacunek dla pasm niższych (160–40 m) w nocy; bez aktualnego A nie ma oceny „dobre”.
    pub fn lf_night_condition(&self, now: i64) -> Option<BandCondition> {
        let k_index = self.kp_now(now)?.value.index;
        let a = self.a_now(now);
        Some(if k_index >= 4 || a.is_some_and(|a| a >= 20) {
            BandCondition::Poor
        } else if k_index <= 2 && a.is_some_and(|a| a <= 10) {
            BandCondition::Good
        } else {
            BandCondition::Fair
        })
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Wartość dobowa z dziś, wczoraj albo przedwczoraj (UTC).
pub fn day_is_recent(date: Date, now: i64) -> bool {
    let Ok(now) = jiff::Timestamp::from_second(now) else {
        return false;
    };
    let today = jiff::tz::TimeZone::UTC.to_datetime(now).date();
    (-24..=48).contains(&date.duration_until(today).as_hours())
}

/// Stopień burzy `G` odpowiadający Kp (`G1` od Kp 5).
pub fn storm_level(kp: f64) -> u8 {
    // Kp ma trzecie części: 4,67 to „5-”, czyli zapowiedź NOAA liczy je już jako G1.
    let index = kp.round().clamp(0.0, 9.0) as u8;
    index.saturating_sub(4)
}
