// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan okna „Kalendarz i zapowiedzi”. Terminy liczy wątek kalendarza, nie klatka.

use crate::cluster::wwff::Agenda;
use crate::core::calendar::store::{CalendarWorker, ListedFile, Outcome};
use crate::core::calendar::{Entry, Range, Reminders};
use crate::core::spot_need::SpotNeed;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CalendarTab {
    #[default]
    Events,
    /// Zapowiedzi aktywacji WWFF.
    Agendas,
}

/// Co program wie o stacji z tytułu zdarzenia.
#[derive(Debug, Clone, PartialEq)]
pub struct CallFacts {
    pub country: String,
    pub distance_km: Option<f64>,
    pub azimuth_deg: Option<f64>,
    /// Ocena jak przy spotach, dla każdego pasma; pusta, dopóki dziennik się nie wczyta.
    pub needs: Vec<(&'static str, SpotNeed)>,
}

/// Od czego zależą [`CallFacts`]: oceny dziennika, baza prefiksów i lokator stacji.
pub type FactsKey = (u64, u64, String, String);

#[derive(Default)]
pub struct CalendarState {
    pub open: bool,
    pub tab: CalendarTab,
    pub range: Range,
    pub worker: Option<CalendarWorker>,
    pub files: Vec<ListedFile>,
    pub entries: Arc<Vec<Entry>>,
    /// Pozycje [`Self::entries`] w wybranym zakresie i dane, z których powstały.
    pub picked: Vec<usize>,
    pub picked_for: Option<(Range, i64, usize)>,
    /// Wybrane zdarzenie, żeby klatka nie szukała go na liście.
    pub selected: Option<Entry>,
    /// Ostatni wynik wczytania pliku.
    pub outcome: Option<Outcome>,
    pub reminders: Reminders,
    /// Dzień UTC, dla którego policzono terminy.
    pub day: i64,
    /// Chwila ostatniego sprawdzenia przypomnień i najbliższe z nich.
    pub checked: i64,
    pub next_reminder: Option<i64>,
    /// Zapowiedzi w wybranym zakresie i dane, z których powstały.
    pub agendas: Vec<usize>,
    pub agendas_for: Option<(Range, i64, Arc<Vec<Agenda>>)>,
    pub facts: HashMap<String, Arc<CallFacts>>,
    pub facts_key: Option<FactsKey>,
}
