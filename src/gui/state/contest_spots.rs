// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO bieżącej sesji zawodów dla statusów spotów (`v1.6.0` #1, `1C.3`). Działa niezależnie od
//! okna zawodów. Wczytywanie w tle i nakładanie zmian — [`super::snapshot`].

use super::snapshot::{DeltaSnapshot, SnapshotState};
use crate::core::contest_spot::{ContestScope, ContestSnapshot};
use crate::core::database::{LogDatabase, QsoChange, ReadResult};
use crate::core::spot_need::SnapshotMismatch;
use std::collections::HashSet;

/// Stan migawki sesji zawodów (wyłącznie wątek UI).
pub type ContestSpotState = SnapshotState<ContestSnapshot>;

/// Przy większej zmianie taniej ocenić wszystkie spoty od nowa.
const TOUCHED_LIMIT: usize = 4000;

impl DeltaSnapshot for ContestSnapshot {
    type Key = ContestScope;
    type Touched = HashSet<u64>;
    const WORKER: &'static str = "contest-spots";

    fn key(&self) -> &ContestScope {
        self.scope()
    }

    fn journal(key: &ContestScope) -> &str {
        &key.session().journal_id
    }

    fn load(
        db: &LogDatabase,
        key: &ContestScope,
        cancelled: &dyn Fn() -> bool,
    ) -> ReadResult<Option<(i64, Self)>> {
        db.contest_snapshot(key, cancelled)
    }

    fn apply(
        &mut self,
        change: &QsoChange,
        touched: &mut HashSet<u64>,
    ) -> Result<bool, SnapshotMismatch> {
        Self::apply(self, change, touched)
    }

    fn is_too_much(touched: &HashSet<u64>) -> bool {
        touched.len() > TOUCHED_LIMIT
    }
}

#[cfg(test)]
#[path = "contest_spots_tests.rs"]
mod tests;
