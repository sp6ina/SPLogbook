// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Migawka „needed” aktywnego dziennika dla odznak spotów (`v1.6.0` #1, `1C.1`): liczniki
//! `agg_journal_slot` i zrobione stacje. Wczytywanie w tle i nakładanie zmian —
//! [`super::snapshot`].

use super::snapshot::{DeltaSnapshot, SnapshotState};
use crate::core::database::{LogDatabase, QsoChange, ReadResult};
use crate::core::spot_need::{NeedSnapshot, SnapshotMismatch, station_key};
use std::collections::HashSet;

/// Stan migawki „needed” (wyłącznie wątek UI).
pub type NeededState = SnapshotState<NeedSnapshot>;

/// Kraje i stacje zmienionych QSO: tylko spoty z nich mogą zmienić status.
#[derive(Debug, Default)]
pub struct Touched {
    entities: HashSet<u32>,
    stations: HashSet<u64>,
}

impl Touched {
    /// Najwięcej zapamiętanych stacji; przy większej zmianie taniej ocenić wszystko od nowa.
    const LIMIT: usize = 1000;

    /// Czy zmiana mogła dotyczyć spotu z kraju `dxcc` i stacji `station` ([`station_key`]).
    #[must_use]
    pub fn affects(&self, dxcc: Option<u32>, station: Option<u64>) -> bool {
        dxcc.is_some_and(|d| self.entities.contains(&d))
            || station.is_some_and(|key| self.stations.contains(&key))
    }

    fn add(&mut self, change: &QsoChange) {
        for q in change.before().into_iter().chain(change.after()) {
            self.entities.extend(q.dxcc);
            self.stations
                .insert(station_key(&q.callsign, &q.band, &q.mode));
        }
    }
}

impl DeltaSnapshot for NeedSnapshot {
    type Key = str;
    type Touched = Touched;
    const WORKER: &'static str = "spot-needed";

    fn key(&self) -> &str {
        self.journal_id()
    }

    fn journal(key: &str) -> &str {
        key
    }

    fn load(
        db: &LogDatabase,
        key: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> ReadResult<Option<(i64, Self)>> {
        db.need_snapshot(key, cancelled)
    }

    fn apply(
        &mut self,
        change: &QsoChange,
        touched: &mut Touched,
    ) -> Result<bool, SnapshotMismatch> {
        let applied = Self::apply(self, change)?;
        if applied && !Self::is_too_much(touched) {
            touched.add(change);
        }
        Ok(applied)
    }

    fn is_too_much(touched: &Touched) -> bool {
        touched.stations.len() > Touched::LIMIT
    }
}

#[cfg(test)]
#[path = "needed_tests.rs"]
mod tests;
