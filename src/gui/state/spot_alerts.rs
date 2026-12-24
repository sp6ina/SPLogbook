// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan alertów spotów (`v1.6.0` #1, `1D`).

use crate::cluster::aggregator::SpotKey;
use crate::cluster::telnet::DxSpot;
use std::collections::VecDeque;

/// Spot, którego nie dało się ocenić, bo dziennik się jeszcze nie wczytał: stacja na paśmie i
/// czas pierwszego zgłoszenia, którego scalenie nie zmienia.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AwaitingSpot {
    pub key: SpotKey,
    pub first_seen: i64,
}

impl AwaitingSpot {
    /// Najwięcej czekających spotów; przy większej liczbie odpada najstarszy.
    pub const LIMIT: usize = 1000;

    #[must_use]
    pub fn of(spot: &DxSpot) -> Self {
        Self {
            key: SpotKey::of(spot),
            first_seen: spot.origin.first_seen,
        }
    }
}

/// Alerty spotów (tylko w pamięci).
#[derive(Debug, Default)]
pub struct SpotAlertState {
    /// Spoty sprzed wczytania dziennika, które czekają na ocenę.
    pub awaiting: VecDeque<AwaitingSpot>,
}
