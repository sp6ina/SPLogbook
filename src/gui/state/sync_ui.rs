// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::qso::QsoIdentity;
use crate::sync::{HeldQso, JournalTag, ProposedChange, SyncEvent, SyncService};
use std::collections::HashSet;

/// Różnica między stacjami, o której decyduje operator.
#[derive(Debug, Clone, PartialEq)]
pub enum Difference {
    /// Stacja ma QSO, które tu usunięto albo zmieniono.
    Held(HeldQso),
    /// Stacja poprawiła albo usunęła QSO, które tu ma numer `id`.
    Proposed { id: i64, change: ProposedChange },
}

impl Difference {
    /// Ta sama różnica po ponownym połączeniu ma ten sam klucz.
    fn key(&self) -> String {
        match self {
            Self::Held(held) => format!("{:?}", held.identity),
            Self::Proposed { id, change } => {
                let after = change.after.as_deref();
                let fields = after.map(|after| crate::sync::proposed_fields(&change.before, after));
                format!("{id} {:?} {fields:?}", change.before.identity())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DifferenceRow {
    pub station: String,
    pub what: Difference,
}

/// Stan interfejsu użytkownika synchronizacji Multi-Op.
pub struct SyncUiState {
    pub show: bool,
    pub is_host: bool,
    pub status: String,
    pub log: Vec<String>,
    pub service: Option<SyncService>,
    pub events_tx: std::sync::mpsc::Sender<SyncEvent>,
    pub events_rx: std::sync::mpsc::Receiver<SyncEvent>,
    /// Różnice, które czekają na decyzję.
    pub differences: Vec<DifferenceRow>,
    /// Stacje, które pracują w innym dzienniku, i ten dziennik.
    pub other_journals: Vec<(String, JournalTag)>,
    /// Różnice pozostawione przez operatora, z dziennikiem; do zamknięcia programu nie wracają.
    left: HashSet<(String, String)>,
}

/// Najwięcej różnic na liście. Pozostałe stacja zgłosi przy następnym połączeniu.
const MAX_DIFFERENCES: usize = 10_000;

impl Default for SyncUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncUiState {
    pub fn new() -> Self {
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        Self {
            show: false,
            is_host: true,
            status: "Off".to_string(),
            log: Vec::new(),
            service: None,
            events_tx,
            events_rx,
            differences: Vec::new(),
            other_journals: Vec::new(),
            left: HashSet::new(),
        }
    }

    /// Dopisuje wpis do dziennika zdarzeń GUI, ograniczając historię do 500 wpisów.
    pub fn push_log(&mut self, entry: impl Into<String>) {
        self.log.push(entry.into());
        if self.log.len() > 500 {
            let excess = self.log.len() - 500;
            self.log.drain(0..excess);
        }
    }

    /// Zatrzymuje działający serwis synchronizacji.
    pub fn stop(&mut self) {
        if let Some(mut srv) = self.service.take() {
            srv.stop();
        }
        self.forget_differences();
    }

    /// Aktywny jest inny dziennik: stacje łączą się od nowa, a dotychczasowe różnice go nie dotyczą.
    pub fn change_journal(&mut self, journal: JournalTag) {
        if let Some(service) = &self.service {
            service.set_journal(journal);
        }
        self.forget_differences();
    }

    fn forget_differences(&mut self) {
        self.differences.clear();
        self.other_journals.clear();
    }

    /// Dopisuje różnice, których nie ma na liście i których operator nie pozostawił. Zwraca ich
    /// liczbę.
    pub fn add_differences(
        &mut self,
        journal: &str,
        station: &str,
        found: Vec<Difference>,
    ) -> usize {
        let mut known: HashSet<String> =
            self.differences.iter().map(|row| row.what.key()).collect();
        let before = self.differences.len();
        for what in found {
            if self.differences.len() >= MAX_DIFFERENCES {
                break;
            }
            let key = (journal.to_string(), what.key());
            if !self.left.contains(&key) && known.insert(key.1) {
                self.differences.push(DifferenceRow {
                    station: station.to_string(),
                    what,
                });
            }
        }
        self.differences.len() - before
    }

    /// Stacja pracuje znów w aktywnym dzienniku.
    pub fn same_journal(&mut self, station: &str) {
        self.other_journals.retain(|(other, _)| other != station);
    }

    /// Stacja cofnęła usunięcie tych QSO, więc nie ma już o co pytać.
    pub fn withdraw_deletions(&mut self, identities: &[QsoIdentity]) {
        self.differences.retain(|row| match &row.what {
            Difference::Proposed { change, .. } => {
                change.after.is_some() || !identities.contains(&change.before.identity())
            }
            Difference::Held(_) => true,
        });
    }

    /// Operator zostawia te różnice bez zmian.
    pub fn leave(&mut self, journal: &str, rows: &[usize]) {
        let rows: HashSet<usize> = rows.iter().copied().collect();
        let mut index = 0;
        let left = &mut self.left;
        self.differences.retain(|row| {
            let leaves = rows.contains(&index);
            index += 1;
            if leaves {
                left.insert((journal.to_string(), row.what.key()));
            }
            !leaves
        });
    }

    /// Sprawdza, czy serwis synchronizacji jest aktywny.
    pub fn is_running(&self) -> bool {
        self.service.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_ui_state_default() {
        let state = SyncUiState::default();
        assert!(!state.show);
        assert!(state.is_host);
        assert_eq!(state.status, "Off");
        assert_eq!(state.log.len(), 0);
        assert!(state.service.is_none());
        assert!(!state.is_running());
    }
}
