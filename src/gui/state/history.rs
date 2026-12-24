// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan trwałego cofania i okna „Historia zmian” (`v1.6.0` #2, `2B`).

use crate::core::database::history::{
    ActionSummary, HistoryFilter, HistoryOp, HistoryStack, RecordChange, RecordConflict, StackEntry,
};
use crate::core::database::{ChangeOrigin, DbError};
use crate::core::qso::QsoRecord;
use crate::core::qso_change::FieldChange;
use std::collections::VecDeque;
use std::sync::mpsc::Receiver;
use std::time::Instant;

/// Ile dużych usunięć (bez wersji QSO w historii) da się cofnąć, zanim program się zamknie.
pub const LARGE_DELETE_COPIES: usize = 20;

/// Dlaczego wątek nie odczytał dziennika.
#[derive(Debug)]
pub enum ReadError {
    Db(DbError),
    /// System nie uruchomił wątku.
    Thread(std::io::Error),
    /// Wątek skończył bez wyniku.
    Stopped,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "{e}"),
            Self::Thread(e) => write!(f, "{e}"),
            Self::Stopped => write!(f, "the reader stopped"),
        }
    }
}

impl std::error::Error for ReadError {}

/// Wynik odczytu okna historii razem z pytaniem, na które odpowiada.
pub type HistoryAnswer = (HistoryRequest, Result<HistoryView, ReadError>);

/// Stos razem z opisem tego, co cofnie `Ctrl+Z` i co ponowi `Ctrl+Y`.
#[derive(Debug, Default)]
pub struct LoadedStack {
    pub stack: HistoryStack,
    pub undo: Option<ActionSummary>,
    pub redo: Option<ActionSummary>,
}

/// Zmiana dziennika zlecona przez operatora; po pytaniu o konflikt jest wykonywana ponownie.
#[derive(Debug, Clone, PartialEq)]
pub enum LogChange {
    Edit {
        records: Vec<RecordChange>,
        origin: ChangeOrigin,
    },
    Reverse {
        entry: StackEntry,
        undo: bool,
    },
    /// Przywrócenie wersji z wiersza historii: po zmianie (`after`) albo sprzed niej.
    Version {
        seq: i64,
        after: bool,
    },
}

/// Zmiana, która czeka na decyzję: te same pola zmieniły się w międzyczasie.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingChange {
    pub change: LogChange,
    pub conflicts: Vec<RecordConflict>,
}

/// Wiersz okna historii, policzony poza wątkiem GUI.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryLine {
    pub seq: i64,
    pub qso_id: i64,
    pub op: HistoryOp,
    pub callsign: String,
    /// Data i godzina łączności.
    pub qso_time: String,
    pub changes: Vec<FieldChange>,
    pub has_before: bool,
    pub has_after: bool,
    pub batch_count: usize,
}

/// Działanie w oknie historii.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// Kiedy zapisano zmianę (UTC).
    pub time: String,
    pub origin: ChangeOrigin,
    pub total: usize,
    pub lines: Vec<HistoryLine>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HistoryView {
    pub entries: Vec<HistoryEntry>,
    pub older_from: Option<i64>,
}

/// O co pyta okno historii; `revision` odświeża je po każdej zmianie dziennika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRequest {
    pub filter: HistoryFilter,
    pub before_seq: i64,
    pub revision: u64,
}

/// Okno „Historia zmian”.
#[derive(Debug, Default)]
pub struct HistoryWindow {
    pub is_open: bool,
    /// Historia jednego QSO (`id` i znak) zamiast całego dziennika.
    pub qso: Option<(i64, String)>,
    pub call: String,
    /// Początki otwartych stron, od najnowszej; pusta lista to pierwsza strona.
    pub pages: Vec<i64>,
    pub view: Option<HistoryAnswer>,
    pub pending: Option<Receiver<HistoryAnswer>>,
}

impl HistoryWindow {
    /// Otwiera okno od najnowszych zmian: całego dziennika albo jednego QSO.
    pub fn open(&mut self, qso: Option<(i64, String)>) {
        *self = Self {
            is_open: true,
            qso,
            ..Self::default()
        };
    }
}

/// Cofanie w aktywnym dzienniku. Stos liczy się w tle z `qso_history`; działania z tego
/// uruchomienia są dopisywane od razu.
#[derive(Debug, Default)]
pub struct HistoryState {
    /// `None`: jeszcze nie policzony.
    pub loaded: Option<LoadedStack>,
    pub pending: Option<Receiver<Result<LoadedStack, ReadError>>>,
    /// Po błędzie odczytu następna próba nie wcześniej niż o tej porze.
    pub retry_at: Option<Instant>,
    /// Kopie QSO z dużych usunięć po numerze działania.
    pub copies: VecDeque<(i64, Vec<QsoRecord>)>,
    pub conflict: Option<PendingChange>,
    pub window: HistoryWindow,
}

impl HistoryState {
    /// Zapomina stan poprzedniego dziennika albo bazy.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[must_use]
    pub fn undo_hint(&self) -> Option<&ActionSummary> {
        self.loaded.as_ref()?.undo.as_ref()
    }

    #[must_use]
    pub fn redo_hint(&self) -> Option<&ActionSummary> {
        self.loaded.as_ref()?.redo.as_ref()
    }
}
