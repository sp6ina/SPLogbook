// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dzienniki, w których nie wiadomo, jakim znakiem zrobiono QSO bez własnego znaku.
//!
//! `v1.5.0` zapisywało znak w dzienniku dopiero przy jego opuszczaniu, a do serwisów wysyłało znak
//! z ustawień. Gdy oba znaki są różne już przy starcie, program nie wie, który jest prawdziwy:
//! może to być poprawiona literówka, praca `/P` albo zmiana przerwana zamknięciem programu. Do
//! odpowiedzi operatora takie QSO zostają bez znaku, nie wychodzą do serwisów, a znak w wierszu
//! dziennika się nie zmienia.
//!
//! Lista jest w konfiguracji ([`OpenCall`]), a [`OpenCalls`] pokazuje ją bazie, kolejce wysyłki i
//! potokowi zapisu.

use crate::core::database::Journal;
use crate::core::own_station::own_call;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

/// Dziennik, który czeka na odpowiedź. Drugi możliwy znak jest w wierszu dziennika.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenCall {
    pub journal_id: String,
    /// Znak z ustawień w chwili, gdy program zauważył różnicę; pusty, gdy ustawienia go nie miały.
    pub settings_call: String,
    /// Znak dla nowych QSO: ustawienia z czasu, gdy ten dziennik był ostatnio aktywny.
    pub current_call: String,
}

impl OpenCall {
    fn new(journal: &Journal, settings_call: &str) -> Self {
        Self {
            journal_id: journal.id.clone(),
            settings_call: settings_call.to_string(),
            current_call: String::new(),
        }
    }
}

/// Różnice zastane przy starcie. `saved` to lista z konfiguracji; `None`, gdy zapisała ją wersja,
/// która jej nie znała.
///
/// `v1.5.0` nie zapamiętywało dziennika wybranego w palecie. Po zamknięciu programu aktywny był
/// znowu poprzedni, a zmieniony znak zostawał tylko w ustawieniach. Dlatego przy pierwszym
/// starcie znak, którego nie ma żaden dziennik, może należeć także do nieaktywnego.
#[must_use]
pub fn found_at_start(
    saved: Option<&[OpenCall]>,
    journals: &[Journal],
    settings: &str,
) -> Vec<OpenCall> {
    let settings = own_call(settings);
    let call_of = |journal: &Journal| own_call(&journal.station_callsign);
    let mut open: Vec<OpenCall> = Vec::new();
    for call in saved.unwrap_or_default() {
        let known = journals
            .iter()
            .any(|j| j.id == call.journal_id && call_of(j).is_some());
        if known && open.iter().all(|other| other.journal_id != call.journal_id) {
            open.push(call.clone());
        }
    }
    let nobody_has_it =
        settings.is_some() && journals.iter().all(|journal| call_of(journal) != settings);
    for journal in journals {
        let suspect = journal.is_default || (saved.is_none() && nobody_has_it);
        let differs = call_of(journal).is_some_and(|call| Some(call) != settings);
        if suspect && differs && open.iter().all(|call| call.journal_id != journal.id) {
            open.push(OpenCall::new(
                journal,
                settings.as_deref().unwrap_or_default(),
            ));
        }
    }
    open
}

/// To samo po podmianie bazy (przywrócenie kopii). Znak nieaktywnego dziennika inny niż przed
/// podmianą (`before`) też jest niepewny: operator mógł go po zrobieniu kopii poprawić.
#[must_use]
pub fn found_after_swap(
    open: &[OpenCall],
    before: &[Journal],
    journals: &[Journal],
    settings: &str,
) -> Vec<OpenCall> {
    let mut found = found_at_start(Some(open), journals, settings);
    for journal in journals {
        let earlier = before.iter().find(|earlier| earlier.id == journal.id);
        let (Some(now), Some(then)) = (
            own_call(&journal.station_callsign),
            earlier.and_then(|earlier| own_call(&earlier.station_callsign)),
        ) else {
            continue;
        };
        if now != then && found.iter().all(|call| call.journal_id != journal.id) {
            found.push(OpenCall::new(journal, &then));
        }
    }
    found
}

/// Dzienniki czekające na odpowiedź, z ich znakiem dla nowych QSO; kopie dzielą jeden stan.
#[derive(Debug, Clone, Default)]
pub struct OpenCalls(Arc<RwLock<BTreeMap<String, String>>>);

impl OpenCalls {
    pub fn set(&self, open: &[OpenCall]) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = open
            .iter()
            .map(|call| (call.journal_id.clone(), call.current_call.clone()))
            .collect();
    }

    #[must_use]
    pub fn contains(&self, journal_id: &str) -> bool {
        self.current_call(journal_id).is_some()
    }

    /// Znak dla nowych QSO dziennika, który czeka na odpowiedź; pusty, gdy nie jest znany.
    #[must_use]
    pub fn current_call(&self, journal_id: &str) -> Option<String> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(journal_id)
            .cloned()
    }

    /// Identyfikatory jako tablica JSON do zapytań SQL.
    #[must_use]
    pub fn ids_json(&self) -> String {
        let open = self.0.read().unwrap_or_else(PoisonError::into_inner);
        serde_json::to_string(&open.keys().collect::<Vec<_>>()).unwrap_or_else(|_| "[]".to_string())
    }
}

#[cfg(test)]
#[path = "open_calls_tests.rs"]
mod tests;
