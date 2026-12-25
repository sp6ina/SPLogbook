// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wspólna część źródeł danych pobieranych w tle: ogranicznik, zegar i katalog na kopie.

use crate::core::feed::{FeedClock, FeedFetcher, FeedGate, SystemClock};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Bez katalogu (testy, program przed startem zadań w tle) żadne źródło nie rusza.
pub struct FeedsState {
    pub gate: Arc<FeedGate>,
    pub clock: Arc<dyn FeedClock>,
    /// Okno „Źródła danych”.
    pub window: bool,
    dir: Option<PathBuf>,
}

impl Default for FeedsState {
    fn default() -> Self {
        Self {
            gate: FeedGate::in_memory(),
            clock: Arc::new(SystemClock::default()),
            window: false,
            dir: None,
        }
    }
}

impl FeedsState {
    /// Stan zapytań i kopie odpowiedzi w katalogu `dir`.
    pub fn online(dir: &Path) -> Self {
        let clock = Arc::new(SystemClock::default());
        Self {
            gate: FeedGate::open(dir.join("queries.json"), clock.now()),
            clock,
            window: false,
            dir: Some(dir.to_path_buf()),
        }
    }

    pub fn is_online(&self) -> bool {
        self.dir.is_some()
    }

    /// Pobieranie przez wspólny ogranicznik; `None`, dopóki program nie uruchomił zadań w tle.
    pub fn fetcher(&self) -> Option<FeedFetcher> {
        let dir = self.dir.clone()?;
        let fetcher = FeedFetcher::new(Arc::clone(&self.gate), Arc::clone(&self.clock));
        Some(fetcher.with_cache(dir))
    }
}
