// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Burza geomagnetyczna (od `G1`) i zanik radiowy (od `R1`): jedno powiadomienie na zdarzenie.
//!
//! Stan leży na dysku, więc ponowne uruchomienie w trakcie burzy nie powtarza powiadomienia.
//! Dane stare i ich brak niczego nie zaczynają ani nie kończą.

use super::SpaceWeather;
use serde::{Deserialize, Serialize};

/// Kp waha się w trakcie jednej burzy; kończy ją dopiero tyle spokoju.
const STORM_CALM_SECS: i64 = 6 * 3600;
/// Zanik radiowy trwa minuty; kolejny rozbłysk po godzinie to nowe zdarzenie.
const BLACKOUT_CALM_SECS: i64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceEvent {
    /// Burza geomagnetyczna `G1`–`G5`.
    Storm(u8),
    /// Zanik radiowy po stronie oświetlonej `R1`–`R5`.
    Blackout(u8),
}

/// Trwające zdarzenia: czas ostatniej chwili, w której skala była co najmniej 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventWatch {
    storm_seen: Option<i64>,
    blackout_seen: Option<i64>,
}

impl EventWatch {
    /// Zdarzenia, które właśnie się zaczęły.
    pub fn update(&mut self, weather: &SpaceWeather, now: i64) -> Vec<SpaceEvent> {
        let Some(scales) = weather.scales_now(now) else {
            return Vec::new();
        };
        let storm = starts(
            &mut self.storm_seen,
            scales.value.g,
            scales.at,
            STORM_CALM_SECS,
        );
        let blackout = starts(
            &mut self.blackout_seen,
            scales.value.r,
            scales.at,
            BLACKOUT_CALM_SECS,
        );
        let storm = storm.map(SpaceEvent::Storm);
        storm
            .into_iter()
            .chain(blackout.map(SpaceEvent::Blackout))
            .collect()
    }
}

fn starts(seen: &mut Option<i64>, level: Option<u8>, at: i64, calm_secs: i64) -> Option<u8> {
    let level = level.filter(|level| *level >= 1)?;
    let ongoing = seen.is_some_and(|last| at - last < calm_secs);
    *seen = Some(at.max(seen.unwrap_or(at)));
    (!ongoing).then_some(level)
}
