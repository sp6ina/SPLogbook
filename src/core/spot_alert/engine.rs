// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ochrona przed zalewem alertów, cisza i historia.
//!
//! * powtórka: reguła milczy o tej samej stacji na tym samym paśmie i tą samą klasą emisji przez
//!   swój odstęp;
//! * limit dźwięków i dymków na minutę; o nadmiarze mówi jeden zbiorczy komunikat;
//! * cisza i nadawanie wstrzymują tylko dźwięk; niezagrany dźwięk przepada.

use super::rule::{AlertRule, AlertSound, RATE_RANGE, SpotAlertSettings};
use super::{AlertFacts, Condition};
use crate::cluster::aggregator::SpotSource;
use crate::cluster::telnet::DxSpot;
use crate::core::contest_spot::ContestNeed;
use crate::core::spot_need::SpotNeed;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Najwięcej wpisów historii.
pub const HISTORY_LIMIT: usize = 200;
/// Najwięcej zapamiętanych powtórek.
const REPEATS_LIMIT: usize = 20_000;
const RATE_WINDOW_SECS: i64 = 60;
/// Zbiorczy komunikat czeka, aż seria się skończy, ale nie dłużej niż [`SUMMARY_MAX_WAIT_SECS`].
const SUMMARY_QUIET_SECS: i64 = 5;
const SUMMARY_MAX_WAIT_SECS: i64 = 30;

/// Chwila, w której przychodzi alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// Czas UTC (s).
    pub now: i64,
    /// Minuta doby w czasie lokalnym.
    pub local_minute: u16,
    /// Stacja operatora nadaje: dźwięk mógłby trafić w eter przez kartę dźwiękową.
    pub transmitting: bool,
}

/// Dlaczego dźwięki alertów teraz nie grają.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    /// Wyciszone do tej chwili (s, UTC).
    Until(i64),
    /// Wyciszone do odwołania.
    Muted,
    QuietHours,
}

/// Wpis historii.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertRecord {
    /// Rośnie o jeden z każdym alertem.
    pub number: u64,
    /// Czas UTC (s).
    pub at: i64,
    /// Spot z chwili alertu.
    pub spot: DxSpot,
    pub mode: Option<String>,
    pub need: SpotNeed,
    pub contest: Option<ContestNeed>,
    /// Numery reguł, w kolejności operatora.
    pub rules: Vec<u32>,
    /// Nazwy tych reguł z chwili alertu.
    pub rule_names: Vec<String>,
    /// Warunki ustawione w tych regułach: spot spełnił je wszystkie.
    pub why: Vec<Vec<Condition>>,
    /// Zgłaszający, jego kontynent i SNR (dB), jeśli są znane.
    pub reporter: super::Reporter,
}

/// Co zrobić z alertem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Outcome {
    pub sound: Option<AlertSound>,
    pub toast: bool,
}

/// Stan alertów (tylko w pamięci).
#[derive(Debug, Default)]
pub struct AlertEngine {
    /// Ostatni alert reguły o stacji ([`repeat_key`]).
    repeats: HashMap<u64, i64>,
    sounds: VecDeque<i64>,
    toasts: VecDeque<i64>,
    /// Alerty bez dymka z powodu limitu: ile i chwile pierwszego i ostatniego.
    held_back: Option<(u32, i64, i64)>,
    muted_until: Option<i64>,
    history: VecDeque<AlertRecord>,
    unread: usize,
    next_number: u64,
}

/// Reguła, znak, pasmo i klasa emisji.
fn repeat_key(rule: u32, spot: &AlertFacts<'_>) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mode = spot.mode.map(|mode| mode as u8);
    (rule, spot.call, spot.band, mode).hash(&mut hasher);
    hasher.finish()
}

/// Zajmuje miejsce w limicie na minutę; `false`, gdy go nie ma.
fn take_slot(used: &mut VecDeque<i64>, now: i64, limit: u32) -> bool {
    used.retain(|at| (0..RATE_WINDOW_SECS).contains(&(now - at)));
    let limit = limit.clamp(*RATE_RANGE.start(), *RATE_RANGE.end());
    let free = used.len() < limit as usize;
    if free {
        used.push_back(now);
    }
    free
}

impl AlertEngine {
    /// Reguły, które mają teraz zaalarmować o spocie, w kolejności operatora. Zgłoszenie musi być
    /// świeże ([`super::Report::is_fresh`]) — to sprawdza wywołujący.
    pub fn due<'r>(
        &mut self,
        settings: &'r SpotAlertSettings,
        spot: &AlertFacts<'_>,
        source: SpotSource,
        now: i64,
    ) -> Vec<&'r AlertRule> {
        if source == SpotSource::Local {
            return Vec::new();
        }
        let due: Vec<&AlertRule> = settings
            .active()
            // Dekod może dopełnić warunki wpisu, ale sam alarmuje tylko tam, gdzie go wybrano.
            .filter(|rule| {
                source != SpotSource::Wsjtx
                    || rule.when.calls_me
                    || rule.when.sources.contains(&source)
            })
            .filter(|rule| rule.when.matches(spot))
            .filter(|rule| {
                let last = self.repeats.get(&repeat_key(rule.id, spot));
                let interval = u64::from(rule.action.repeat_minutes) * 60;
                last.is_none_or(|last| now.abs_diff(*last) >= interval)
            })
            .collect();
        if !due.is_empty() && self.repeats.len() >= REPEATS_LIMIT {
            self.forget_old_repeats(settings, now);
        }
        for rule in &due {
            self.repeats.insert(repeat_key(rule.id, spot), now);
        }
        due
    }

    fn forget_old_repeats(&mut self, settings: &SpotAlertSettings, now: i64) {
        let longest = settings.active().map(|rule| rule.action.repeat_minutes);
        let keep = u64::from(longest.max().unwrap_or_default()) * 60;
        self.repeats.retain(|_, last| now.abs_diff(*last) < keep);
        if self.repeats.len() >= REPEATS_LIMIT {
            let mut times: Vec<i64> = self.repeats.values().copied().collect();
            let middle = times.len() / 2;
            let median = *times.select_nth_unstable(middle).1;
            self.repeats.retain(|_, last| *last > median);
        }
    }

    /// Zapisuje alert w historii i mówi, czy zagrać dźwięk i pokazać dymek. Dźwięk wybiera
    /// pierwsza reguła, która go ma.
    pub fn raise(
        &mut self,
        settings: &SpotAlertSettings,
        rules: &[&AlertRule],
        mut record: AlertRecord,
        moment: Moment,
    ) -> Outcome {
        self.next_number += 1;
        record.number = self.next_number;
        if self.history.len() >= HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(record);
        self.unread = (self.unread + 1).min(self.history.len());

        let sound = rules
            .iter()
            .find_map(|rule| rule.action.sound)
            .filter(|_| !moment.transmitting && self.silence(settings, moment).is_none())
            .filter(|_| take_slot(&mut self.sounds, moment.now, settings.max_sounds));
        let wants_toast = rules.iter().any(|rule| rule.action.toast);
        let toast = wants_toast && take_slot(&mut self.toasts, moment.now, settings.max_toasts);
        if wants_toast && !toast {
            self.hold_back(moment.now);
        }
        Outcome { sound, toast }
    }

    /// Alert bez dymka: limit albo pełna kolejka dymków.
    pub fn hold_back(&mut self, now: i64) {
        let (count, first, _) = self.held_back.unwrap_or((0, now, now));
        self.held_back = Some((count + 1, first, now));
    }

    fn summary_at(&self) -> Option<i64> {
        let (_, first, last) = self.held_back?;
        Some((last + SUMMARY_QUIET_SECS).min(first + SUMMARY_MAX_WAIT_SECS))
    }

    /// Ile alertów nie dostało dymka, gdy przyszedł czas o nich powiedzieć. Liczba jest oddawana
    /// raz.
    pub fn take_summary(&mut self, now: i64) -> Option<u32> {
        let (count, first, _) = self.held_back?;
        // Zegar cofnięty przed początek serii nie wstrzymuje komunikatu.
        if self.summary_at()? > now && first <= now {
            return None;
        }
        self.held_back = None;
        Some(count)
    }

    /// Za ile sekund trzeba wrócić po zbiorczy komunikat albo koniec wyciszenia.
    #[must_use]
    pub fn next_event_in(&self, now: i64) -> Option<u64> {
        let events = [self.summary_at(), self.muted_until];
        let next = events.into_iter().flatten().min()?;
        Some(u64::try_from(next - now).unwrap_or_default().max(1))
    }

    /// Wycisza dźwięki do podanej chwili; `None` włącza je z powrotem.
    pub fn mute_until(&mut self, until: Option<i64>) {
        self.muted_until = until;
    }

    /// Dlaczego dźwięki teraz nie grają; `None`, gdy grają. Wyciszenie czasowe kończy się samo.
    pub fn silence(&mut self, settings: &SpotAlertSettings, moment: Moment) -> Option<Silence> {
        self.muted_until = self.muted_until.filter(|until| moment.now < *until);
        if settings.muted {
            return Some(Silence::Muted);
        }
        if let Some(until) = self.muted_until {
            return Some(Silence::Until(until));
        }
        let quiet = settings.quiet_hours.contains(moment.local_minute);
        quiet.then_some(Silence::QuietHours)
    }

    /// Alerty od najstarszego.
    #[must_use]
    pub const fn history(&self) -> &VecDeque<AlertRecord> {
        &self.history
    }

    /// Ile alertów przyszło od ostatniego [`Self::mark_read`].
    #[must_use]
    pub const fn unread(&self) -> usize {
        self.unread
    }

    pub fn mark_read(&mut self) {
        self.unread = 0;
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.unread = 0;
    }

    /// Zapomina powtórki: w innym dzienniku ta sama stacja może być potrzebna z innego powodu.
    pub fn forget_repeats(&mut self) {
        self.repeats.clear();
    }

    #[cfg(test)]
    pub(super) fn repeats_len(&self) -> usize {
        self.repeats.len()
    }
}
