// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pliki WWFF Spotline (`v1.6.0` #3, `3A`): spoty i zapowiedzi aktywacji, bez klucza.
//!
//! Serwis podaje czas każdego spotu, więc wiek spotu liczy się od zgłoszenia, a nie od pobrania.
//! Zapowiedź to plan, a nie stacja na paśmie: nie jest [`DxSpot`] i nie trafia na listę spotów.

use super::award_spots::{
    AwardProgram, MAX_SPOTS_PER_SOURCE, award_spot, callsign, comment, json_list, number, spotter,
    text,
};
use super::telnet::DxSpot;
use crate::core::awards::normalize_wwff_ref;
use crate::core::feed::{FeedError, Parsed};
use serde_json::Value;

pub const WWFF_SPOTS_URL: &str = "https://spots.wwff.co/static/spots.json";
pub const WWFF_AGENDAS_URL: &str = "https://spots.wwff.co/static/agendas.json";

/// O tyle zegar serwisu może wyprzedzać zegar komputera.
const CLOCK_SKEW_SECS: i64 = 600;
/// Najwięcej zapowiedzi z jednej odpowiedzi.
pub const MAX_AGENDAS: usize = 500;
/// Najwięcej pasm albo emisji jednej zapowiedzi.
const MAX_LIST: usize = 16;
/// Najdłuższa nazwa pasma albo emisji.
const MAX_NAME_CHARS: usize = 10;
/// Zapowiedź dłuższa niż rok jest pomyłką w dacie.
const MAX_AGENDA_SECS: i64 = 366 * 86_400;

/// Spoty z `spots.json` (częstotliwość w kHz, czas w sekundach UTC).
pub fn parse_spots(body: &[u8], received_at: i64) -> Result<Parsed<Vec<DxSpot>>, FeedError> {
    let items = json_list(body)?;
    let spots: Vec<DxSpot> = items
        .iter()
        .filter_map(|item| spot(item, received_at))
        .take(MAX_SPOTS_PER_SOURCE)
        .collect();
    Ok(Parsed {
        skipped: items.len() - spots.len(),
        value: spots,
    })
}

fn spot(item: &Value, received_at: i64) -> Option<DxSpot> {
    let reference = normalize_wwff_ref(&text(item, "reference")?)?;
    let spotted_at = item.get("spot_time")?.as_i64().filter(|at| *at > 0)?;
    if spotted_at > received_at + CLOCK_SKEW_SECS {
        return None;
    }
    let mode = text(item, "mode");
    let mut spot = award_spot(
        AwardProgram::Wwff,
        &reference,
        callsign(&text(item, "activator")?)?,
        number(item, "frequency_khz")?,
        mode.as_deref(),
        spotter(text(item, "spotter")),
        comment(&[
            Some(format!("WWFF {reference}")),
            mode.as_ref().map(|m| m.to_ascii_uppercase()),
            text(item, "reference_name"),
            text(item, "remarks"),
        ]),
        jiff::Timestamp::from_second(spotted_at)
            .ok()?
            .strftime("%H%M")
            .to_string(),
        spotted_at.min(received_at),
    )?;
    spot.coords = coordinates(item);
    Some(spot)
}

/// Położenie obszaru; `None`, gdy serwis go nie zna (brak albo 0, 0).
fn coordinates(item: &Value) -> Option<[f64; 2]> {
    let at = |field| item.get(field).and_then(Value::as_f64);
    let (latitude, longitude) = (at("latitude")?, at("longitude")?);
    let valid = (-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude);
    (valid && (latitude != 0.0 || longitude != 0.0)).then_some([latitude, longitude])
}

/// Zapowiedziana aktywacja obszaru WWFF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agenda {
    pub call: String,
    pub reference: String,
    /// Początek i koniec (czas UNIX).
    pub start: i64,
    pub end: i64,
    /// Pasma z planu amatorskiego zapisane jak w programie, inne tak, jak je wpisano.
    pub bands: Vec<String>,
    pub modes: Vec<String>,
    pub remarks: String,
}

impl Agenda {
    #[must_use]
    pub fn is_on(&self, now: i64) -> bool {
        (self.start..self.end).contains(&now)
    }
}

/// Zapowiedzi z `agendas.json`, od najwcześniejszej.
pub fn parse_agendas(body: &[u8]) -> Result<Parsed<Vec<Agenda>>, FeedError> {
    let items = json_list(body)?;
    let mut agendas: Vec<Agenda> = items.iter().filter_map(agenda).take(MAX_AGENDAS).collect();
    let skipped = items.len() - agendas.len();
    agendas.sort_by(|a, b| (a.start, a.end, &a.call).cmp(&(b.start, b.end, &b.call)));
    Ok(Parsed {
        value: agendas,
        skipped,
    })
}

fn agenda(item: &Value) -> Option<Agenda> {
    let start = utc(&text(item, "utc_start")?)?;
    let end = utc(&text(item, "utc_end")?)?;
    if end <= start || end - start > MAX_AGENDA_SECS {
        return None;
    }
    Some(Agenda {
        call: callsign(&text(item, "activator_call")?)?,
        reference: normalize_wwff_ref(&text(item, "reference")?)?,
        start,
        end,
        bands: names(text(item, "band"), |name| {
            crate::core::bandplan::get_band_by_name(name)
                .map_or_else(|| name.to_string(), |band| band.name.to_string())
        }),
        modes: names(text(item, "mode"), str::to_ascii_uppercase),
        remarks: comment(&[text(item, "remarks")]),
    })
}

/// Czas `RRRR-MM-DD GG:MM:SS` w UTC.
fn utc(text: &str) -> Option<i64> {
    let at: jiff::civil::DateTime = text.parse().ok()?;
    let at = jiff::tz::TimeZone::UTC.to_timestamp(at).ok()?;
    Some(at.as_second())
}

/// Lista z tekstu `40m, 20m`, bez powtórzeń.
fn names(list: Option<String>, normal: impl Fn(&str) -> String) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in list
        .unwrap_or_default()
        .split([',', ';', '/', ' '])
        .filter(|name| !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS)
        .filter(|name| name.chars().all(char::is_alphanumeric))
    {
        let name = normal(name);
        if names.len() < MAX_LIST && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

#[cfg(test)]
#[path = "wwff_tests.rs"]
mod tests;
