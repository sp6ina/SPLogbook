// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Podpowiedzi znaków (`v1.6.0`, Bramka `#2`): jedna lista z czterech źródeł, uporządkowana
//! według zgodności z wpisem i wiarygodności źródła.

use crate::core::callsign_correction::char_class_mask;
use crate::core::scp::{CallIndex, ScpEngine};
use std::collections::HashSet;

/// Zastępuje jeden dowolny znak wpisu (`SP?INA`).
pub const WILDCARD: char = '?';

/// Czy wpis jest wzorem do wyszukania, a nie znakiem stacji.
#[must_use]
pub fn is_pattern(entry: &str) -> bool {
    entry.contains(WILDCARD)
}

/// Zgodność podpowiedzi z wpisem, od najlepszej.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Znak zaczyna się od wpisu.
    Start,
    /// Wpis jest dalej w znaku.
    Inside,
    /// Poprawka: znak różni się od wpisu o tyle liter.
    Near(usize),
}

/// Skąd znana jest stacja, od najważniejszego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// Świeży spot na bieżącym paśmie.
    Spot,
    CallHistory,
    OwnLog,
    MasterScp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub call: String,
    pub fit: Fit,
    /// Wszystkie źródła, od najważniejszego; nigdy puste.
    pub sources: Vec<Source>,
}

/// Wpis przygotowany do porównywania ze znakami.
#[derive(Debug)]
pub struct Pattern {
    text: String,
    /// Klasy znaków, które musi mieć pasująca stacja.
    mask: u64,
    wild: bool,
}

impl Pattern {
    /// `None` dla pustego wpisu i dla samych `?`.
    #[must_use]
    pub fn new(entry: &str) -> Option<Self> {
        let text = entry.trim().to_uppercase();
        let known: String = text.chars().filter(|c| *c != WILDCARD).collect();
        (!known.is_empty()).then(|| Self {
            mask: char_class_mask(&known),
            wild: is_pattern(&text),
            text,
        })
    }

    /// Czy znak o klasach `mask` może pasować.
    #[must_use]
    pub const fn may_fit(&self, mask: u64) -> bool {
        self.mask & !mask == 0
    }

    #[must_use]
    pub fn fit(&self, call: &str) -> Option<Fit> {
        if !self.wild {
            return if call.starts_with(&self.text) {
                Some(Fit::Start)
            } else {
                call.contains(&self.text).then_some(Fit::Inside)
            };
        }
        let same = |part: &[u8]| {
            let pairs = part.iter().zip(self.text.as_bytes());
            pairs.into_iter().all(|(c, p)| *p == b'?' || c == p)
        };
        let at = call.as_bytes().windows(self.text.len()).position(same)?;
        Some(if at == 0 { Fit::Start } else { Fit::Inside })
    }
}

/// Najlepsze znaki według (zgodność, waga, znak): bez sortowania i kopiowania pozostałych.
#[derive(Debug)]
pub struct Best<'a, R> {
    limit: usize,
    found: Vec<(Fit, R, &'a str)>,
}

impl<'a, R: Ord> Best<'a, R> {
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            found: Vec::with_capacity(limit.min(64) + 1),
        }
    }

    /// `rank` jest liczone tylko dla znaku, który może trafić na listę.
    pub fn offer(&mut self, fit: Fit, call: &'a str, rank: impl FnOnce(&str) -> R) {
        self.offer_unless(fit, call, rank, |_| false);
    }

    /// Jak [`Self::offer`], ale pomija znak, dla którego `skip` jest prawdą. `skip` jest pytane
    /// dopiero o znak, który ma wejść na listę, więc może być wolniejsze od `rank`.
    pub fn offer_unless(
        &mut self,
        fit: Fit,
        call: &'a str,
        rank: impl FnOnce(&str) -> R,
        skip: impl FnOnce(&str) -> bool,
    ) {
        let full = self.found.len() >= self.limit;
        if full && self.found.last().is_none_or(|(worst, _, _)| fit > *worst) {
            return;
        }
        let new = (fit, rank(call), call);
        let at = self.found.partition_point(|known| *known < new);
        if at < self.limit && self.found.get(at) != Some(&new) && !skip(call) {
            self.found.insert(at, new);
            self.found.truncate(self.limit);
        }
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<(Fit, R, &'a str)> {
        self.found
    }
}

/// Znane stacje, z których powstają podpowiedzi.
pub struct Known<'a> {
    /// Stacje ze świeżych spotów na bieżącym paśmie.
    pub spots: HashSet<&'a str>,
    /// Stacje z Call History trwających zawodów.
    pub history: &'a CallIndex,
    /// Czy stacja jest w `history`.
    pub in_history: &'a dyn Fn(&str) -> bool,
    /// Czy stacja jest w dzienniku.
    pub in_log: &'a dyn Fn(&str) -> bool,
    /// Baza MASTER.SCP uzupełniona o znaki dziennika.
    pub scp: &'a ScpEngine,
}

impl Known<'_> {
    fn sources(&self, call: &str) -> Vec<Source> {
        let in_log = (self.in_log)(call);
        [
            (Source::Spot, self.spots.contains(call)),
            (Source::CallHistory, (self.in_history)(call)),
            (Source::OwnLog, in_log),
            (Source::MasterScp, !in_log && self.scp.contains(call)),
        ]
        .into_iter()
        .filter_map(|(source, known)| known.then_some(source))
        .collect()
    }

    /// Najważniejsze źródło stacji z Call History.
    fn source_in_history(&self, call: &str) -> Source {
        if self.spots.contains(call) {
            Source::Spot
        } else {
            Source::CallHistory
        }
    }

    /// Najważniejsze źródło stacji spoza Call History.
    fn source_elsewhere(&self, call: &str) -> Source {
        if self.spots.contains(call) {
            Source::Spot
        } else if (self.in_log)(call) {
            Source::OwnLog
        } else {
            Source::MasterScp
        }
    }
}

/// Podpowiedzi do wpisu: najwyżej `matches` pasujących stacji, a po nich najwyżej `corrections`
/// poprawek. Wpis z `?` nie ma poprawek.
#[must_use]
pub fn suggest(
    entry: &str,
    known: &Known<'_>,
    matches: usize,
    corrections: usize,
) -> Vec<Suggestion> {
    let Some(pattern) = Pattern::new(entry) else {
        return Vec::new();
    };
    // Call History idzie pierwsza: jej stacje, które mają być na liście, już na niej są, więc
    // w pozostałych źródłach wystarczy je pominąć.
    let in_history = |call: &str| known.source_in_history(call);
    let elsewhere = |call: &str| known.source_elsewhere(call);
    let listed = known.in_history;
    let mut best = Best::new(matches);
    known
        .history
        .matching(&pattern, |fit, call| best.offer(fit, call, in_history));
    known.scp.index().matching(&pattern, |fit, call| {
        best.offer_unless(fit, call, elsewhere, listed);
    });
    for call in &known.spots {
        if let Some(fit) = pattern.fit(call) {
            best.offer_unless(fit, call, elsewhere, listed);
        }
    }
    let mut found = best.into_vec();
    if !pattern.wild && corrections > 0 {
        const MAX_DISTANCE: usize = 2;
        // Poprawka, która już jest na liście jako pasująca, zajmuje miejsce tylko raz.
        let mut near = Best::new(corrections + found.len());
        let query = &pattern.text;
        known.history.near(query, MAX_DISTANCE, |call, distance| {
            near.offer(Fit::Near(distance), call, in_history);
        });
        let mut offer = |call, distance| {
            near.offer_unless(Fit::Near(distance), call, elsewhere, listed);
        };
        known.scp.index().near(query, MAX_DISTANCE, &mut offer);
        CallIndex::near_in(known.spots.iter().copied(), query, MAX_DISTANCE, &mut offer);
        let new: Vec<_> = near
            .into_vec()
            .into_iter()
            .filter(|(_, _, call)| !found.iter().any(|(_, _, listed)| listed == call))
            .take(corrections)
            .collect();
        found.extend(new);
    }
    found
        .into_iter()
        .map(|(fit, _, call)| Suggestion {
            call: call.to_string(),
            fit,
            sources: known.sources(call),
        })
        .collect()
}

#[cfg(test)]
#[path = "call_suggestions_tests.rs"]
mod tests;
