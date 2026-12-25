// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kalendarz zawodów i DXpedycji z plików `.ics` wskazanych przez operatora (`v1.6.0` #3, `3A`).
//!
//! Program niczego nie pobiera: trzyma kopię pliku i pokazuje jego treść.

pub mod ics;
pub mod recurrence;
pub mod store;
pub mod title;

pub use ics::{Calendar, Doubt, Event, IcsError, When};

use recurrence::rough;
use std::collections::{BTreeSet, HashMap, HashSet};

const DAY: i64 = 86_400;
/// Najwięcej wierszy okna.
pub const MAX_ENTRIES: usize = 10_000;
/// Tak daleko w przyszłość rozwijane są powtórzenia.
const HORIZON_SECS: i64 = 400 * DAY;

/// Nazwa zdarzenia, stała po ponownym wczytaniu pliku: `UID` albo tytuł, i termin.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct EntryKey {
    pub event: String,
    pub start: i64,
}

/// Jeden termin na liście.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: EntryKey,
    /// Numer pliku ([`store::FileInfo::number`]).
    pub calendar: u32,
    pub title: String,
    pub description: String,
    pub url: Option<String>,
    pub start: When,
    pub end: When,
    pub doubt: Option<Doubt>,
    /// Pewne znaki z tytułu.
    pub calls: Vec<String>,
    /// Zawody programu o tej samej nazwie.
    pub contest: Option<&'static str>,
}

impl Entry {
    /// Początek w sekundach UTC; `None`, gdy plik nie mówi, w jakiej strefie.
    #[must_use]
    pub fn starts_at(&self) -> Option<i64> {
        self.start.unix()
    }

    /// Koniec do filtrów i porządku; przy nieznanej strefie cały dzień.
    fn ends_rough(&self) -> i64 {
        match &self.end {
            When::Local(_) => rough(&self.end) + DAY,
            _ => rough(&self.end),
        }
    }

    fn starts_rough(&self) -> i64 {
        match &self.start {
            When::Local(_) => rough(&self.start) - DAY,
            _ => rough(&self.start),
        }
    }

    /// Czy trwa. Zdarzenie z godziną w nieznanej strefie nigdy nie jest tak oznaczane.
    #[must_use]
    pub fn is_on(&self, now: i64) -> bool {
        match (self.start.unix(), self.end.unix()) {
            (Some(start), Some(end)) => start <= now && now < end,
            _ => false,
        }
    }
}

/// Zakres okna.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Now,
    Today,
    #[default]
    Week,
    All,
}

impl Range {
    pub const ALL: [Self; 4] = [Self::Now, Self::Today, Self::Week, Self::All];

    /// Czy termin należy do zakresu. Zdarzenie z godziną w nieznanej strefie ma dobę zapasu
    /// i nigdy nie trwa „teraz”.
    #[must_use]
    pub fn holds(self, entry: &Entry, now: i64) -> bool {
        if self == Self::Now {
            return entry.is_on(now);
        }
        self.holds_span(entry.starts_rough(), entry.ends_rough(), now)
    }

    /// Dzień liczy się w UTC, a zakończone zdarzenia nie są pokazywane.
    #[must_use]
    pub fn holds_span(self, start: i64, end: i64, now: i64) -> bool {
        let day_end = now.div_euclid(DAY) * DAY + DAY;
        let until = match self {
            Self::Now => now + 1,
            Self::Today => day_end,
            Self::Week => day_end + 6 * DAY,
            Self::All => i64::MAX,
        };
        start < until && end > now
    }
}

fn event_name(event: &Event) -> String {
    event.uid.clone().unwrap_or_else(|| event.title.clone())
}

/// Terminy wszystkich kalendarzy od `now`, po kolei; ten sam termin z dwóch plików jest raz.
#[must_use]
pub fn entries<'a>(calendars: impl Iterator<Item = (u32, &'a Calendar)>, now: i64) -> Vec<Entry> {
    let from = now.div_euclid(DAY) * DAY;
    let mut found: Vec<Entry> = Vec::new();
    let mut seen = HashSet::new();
    for (number, calendar) in calendars {
        for event in &calendar.events {
            let once = || vec![(event.start.clone(), event.end.clone())];
            let terms = match &event.recurrence {
                Some(rule) => rule.occurrences(&event.start, &event.end, from, now + HORIZON_SECS),
                None => once(),
            };
            for (start, end) in terms {
                let entry = Entry {
                    key: EntryKey {
                        event: event_name(event),
                        start: rough(&start),
                    },
                    calendar: number,
                    title: event.title.clone(),
                    description: event.description.clone(),
                    url: event.url.clone(),
                    start,
                    end,
                    doubt: event.doubt,
                    calls: title::calls(&event.title),
                    contest: title::contest(&event.title),
                };
                let same = (entry.title.clone(), rough(&entry.start), rough(&entry.end));
                let fits = found.len() < MAX_ENTRIES;
                if fits && entry.ends_rough() > now && seen.insert(same) {
                    found.push(entry);
                }
            }
        }
    }
    found.sort_by(|a, b| {
        let order = |entry: &Entry| (rough(&entry.start), rough(&entry.end));
        order(a).cmp(&order(b)).then_with(|| a.title.cmp(&b.title))
    });
    found
}

/// Co zmieniło ponowne wczytanie kalendarza. Zakończone zdarzenia nie są zmianą.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// To samo zdarzenie z innym terminem albo opisem.
    pub changed: Vec<String>,
}

impl Changes {
    #[must_use]
    pub fn between(old: &Calendar, new: &Calendar, now: i64) -> Self {
        let current = |calendar: &Calendar| -> HashMap<String, Vec<Event>> {
            let mut events: HashMap<String, Vec<Event>> = HashMap::new();
            for event in &calendar.events {
                if event.recurrence.is_some() || rough(&event.end) > now {
                    events
                        .entry(event_name(event))
                        .or_default()
                        .push(event.clone());
                }
            }
            events
        };
        let (old, new) = (current(old), current(new));
        let mut changes = Self::default();
        let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        for name in names {
            let none = Vec::new();
            let mut before = old.get(name).unwrap_or(&none).clone();
            let mut after = new.get(name).unwrap_or(&none).clone();
            before.retain(|event| {
                let same = after.iter().position(|other| other == event);
                same.map(|at| after.remove(at)).is_none()
            });
            // Ten sam znak może mieć kilka terminów: parami liczą się jako zmiana.
            let pairs = before.len().min(after.len());
            let titles = |events: &[Event]| -> Vec<String> {
                events.iter().map(|event| event.title.clone()).collect()
            };
            changes.changed.extend(titles(&after[..pairs]));
            changes.added.extend(titles(&after[pairs..]));
            changes.removed.extend(titles(&before[pairs..]));
        }
        changes
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// Przypomnienia o wybranych terminach.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Reminders {
    /// Tyle minut przed początkiem.
    pub lead_minutes: u32,
    pub chosen: BTreeSet<EntryKey>,
    /// Terminy, o których program już przypomniał.
    pub done: BTreeSet<EntryKey>,
}

impl Default for Reminders {
    fn default() -> Self {
        Self {
            lead_minutes: 30,
            chosen: BTreeSet::new(),
            done: BTreeSet::new(),
        }
    }
}

impl Reminders {
    /// Najdłuższe wyprzedzenie: doba.
    pub const MAX_LEAD_MINUTES: u32 = 24 * 60;

    fn lead_secs(&self) -> i64 {
        i64::from(self.lead_minutes.min(Self::MAX_LEAD_MINUTES)) * 60
    }

    pub fn toggle(&mut self, key: &EntryKey) {
        if !self.chosen.remove(key) {
            self.chosen.insert(key.clone());
        }
        self.done.remove(key);
    }

    /// Terminy, o których trzeba teraz przypomnieć, każdy raz. Po uśpieniu komputera wracają
    /// wszystkie naraz, a zakończone przepadają bez przypomnienia.
    pub fn due<'a>(&mut self, entries: &'a [Entry], now: i64) -> Vec<&'a Entry> {
        let lead_secs = self.lead_secs();
        let mut due = Vec::new();
        for entry in entries {
            let Some(start) = entry.starts_at() else {
                continue;
            };
            let waiting = self.chosen.contains(&entry.key) && !self.done.contains(&entry.key);
            if waiting && start - lead_secs <= now && entry.ends_rough().max(start + 60) > now {
                self.done.insert(entry.key.clone());
                due.push(entry);
            }
        }
        due
    }

    /// Za ile sekund najbliższe przypomnienie.
    #[must_use]
    pub fn next_in(&self, entries: &[Entry], now: i64) -> Option<u64> {
        let lead_secs = self.lead_secs();
        entries
            .iter()
            .filter(|entry| self.chosen.contains(&entry.key) && !self.done.contains(&entry.key))
            .filter_map(|entry| u64::try_from(entry.starts_at()? - lead_secs - now).ok())
            .min()
    }

    /// Przenosi przypomnienie na nowy termin, gdy po ponownym wczytaniu pliku zdarzenie ma inny
    /// początek. `false` = nic się nie zmieniło.
    pub fn follow(&mut self, entries: &[Entry], now: i64) -> bool {
        let current: HashSet<&EntryKey> = entries.iter().map(|entry| &entry.key).collect();
        let lost: Vec<EntryKey> = (self.chosen.iter())
            .filter(|key| key.start > now && !current.contains(key))
            .cloned()
            .collect();
        let mut moved = false;
        for old in lost {
            let same = entries.iter().map(|entry| &entry.key);
            let same = same.filter(|key| key.event == old.event && key.start > now);
            if let Some(new) = same.min_by_key(|key| (key.start - old.start).abs()) {
                self.chosen.remove(&old);
                self.done.remove(&old);
                self.chosen.insert(new.clone());
                moved = true;
            }
        }
        moved
    }

    /// Zapomina terminy sprzed ponad roku. `false` = nic się nie zmieniło.
    pub fn forget_past(&mut self, now: i64) -> bool {
        let before = self.chosen.len() + self.done.len();
        for keys in [&mut self.chosen, &mut self.done] {
            keys.retain(|key| key.start > now - HORIZON_SECS);
        }
        before != self.chosen.len() + self.done.len()
    }
}

#[cfg(test)]
#[path = "calendar_tests.rs"]
mod tests;
