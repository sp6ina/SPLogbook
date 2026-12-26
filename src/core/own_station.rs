// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Własny znak i operator QSO: skąd się biorą i kiedy zostają puste.
//!
//! Nowe QSO dostaje oba pola w chwili zapisu ([`CurrentStation`]). Stare QSO bez znaku ma znak
//! swojego dziennika i dostaje go dopiero w pliku albo w wysyłce ([`fill_own_call`]).

use crate::core::database::Journal;
use crate::core::qso::QsoRecord;
use std::sync::{Arc, PoisonError, RwLock};

/// Wartość z ustawień jako znak nadawany w eterze; `None`, gdy to nie jest znak (puste pole, imię,
/// `N0CALL` z przykładowej konfiguracji).
#[must_use]
pub fn own_call(text: &str) -> Option<String> {
    let call = text.trim().to_ascii_uppercase();
    (crate::core::entry_command::is_station_call(&call) && call != "N0CALL").then_some(call)
}

/// Czy QSO nie ma własnego znaku.
#[must_use]
pub fn lacks_own_call(qso: &QsoRecord) -> bool {
    blank(qso.station_callsign.as_deref())
}

fn blank(value: Option<&str>) -> bool {
    value.is_none_or(|text| text.trim().is_empty())
}

/// QSO bez własnego znaku dostaje znak swojego dziennika. Jedna funkcja dla plików ADIF i ADX,
/// REST i wysyłki.
pub fn fill_own_call(qso: &mut QsoRecord, journal_call: Option<&str>) {
    if let Some(call) = journal_call
        && lacks_own_call(qso)
    {
        qso.station_callsign = Some(call.to_string());
    }
}

/// Dane stacji obowiązujące w tej chwili.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Station {
    /// Dziennik, którego dotyczą `callsign` i `operator`.
    pub journal_id: String,
    pub callsign: String,
    pub operator: String,
    /// Operator przy stacji (`OPON`): ma pierwszeństwo i nie zależy od dziennika.
    pub on_duty: String,
}

/// Bieżące dane stacji; kopie dzielą jeden stan. Ustawia je okno programu, a czyta potok zapisu,
/// także dla QSO z REST.
#[derive(Debug, Clone, Default)]
pub struct CurrentStation(Arc<RwLock<Station>>);

impl CurrentStation {
    pub fn set(&self, station: Station) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = station;
    }

    #[must_use]
    pub fn get(&self) -> Station {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Station {
    /// Wpisuje brakujący własny znak i operatora do nowego QSO dziennika `journal`. Pola podane
    /// w QSO zostają.
    pub fn stamp(&self, qso: &mut QsoRecord, journal: Option<&Journal>) {
        let here = journal.is_none_or(|journal| journal.id == self.journal_id);
        let (call, operator) = match journal {
            Some(journal) if !here => (&journal.station_callsign, &journal.operator),
            _ => (&self.callsign, &self.operator),
        };
        fill_own_call(qso, own_call(call).as_deref());
        if !blank(qso.operator.as_deref()) {
            return;
        }
        // Operator z ustawień dotyczy tylko własnej stacji, a nie QSO zrobionego innym znakiem.
        let ours = own_call(call)
            .is_some_and(|call| qso.station_callsign.as_deref() == Some(call.as_str()));
        if let Some(on_duty) = own_call(&self.on_duty) {
            qso.operator = Some(on_duty);
        } else if ours && let Some(operator) = own_call(operator) {
            qso.operator = Some(operator);
        }
    }
}

#[cfg(test)]
#[path = "own_station_tests.rs"]
mod tests;
