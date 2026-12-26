// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Co hub wie o nadawaniu poza samym stanem arbitra (`3.14`): pobyt w `Unknown`, próby
//! `PTT OFF` w tym stanie, odczyty PTT i dziennik zdarzeń nadawania.
//!
//! Moduł tylko opisuje stan dla okna i diagnostyki. O nadawaniu decyduje arbiter.

use std::collections::{BTreeMap, VecDeque};
use tokio::time::Instant;

use crate::cat::routing::RigId;
use crate::cat::service::RigServiceSnapshot;

/// Tyle ostatnich wpisów dziennika nadawania pamięta hub.
pub const TX_JOURNAL_CAPACITY: usize = 20;

/// Odczyt PTT z radia wykonany w bieżącym pobycie w `Unknown`, po ostatniej próbie OFF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxReading {
    /// Radio nie ma odczytu PTT albo na niego nie odpowiedziało.
    Missing,
    /// Radio zgłosiło odbiór.
    Receive(Instant),
    /// Radio zgłosiło nadawanie.
    Transmit(Instant),
}

impl TxReading {
    /// Ostatni odczyt PTT radia nie starszy niż `since`.
    #[must_use]
    pub fn since(session: &RigServiceSnapshot, since: Instant) -> Self {
        let Some(at) = session.last_ptt_observation.filter(|at| *at >= since) else {
            return Self::Missing;
        };
        if session.state.as_ref().is_some_and(|state| state.ptt) {
            Self::Transmit(at)
        } else {
            Self::Receive(at)
        }
    }
}

/// Radio, które w stanie `Unknown` może nadawać.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxSuspect {
    pub rig_id: RigId,
    /// Czy w tym stanie wykonano już próbę `PTT OFF`.
    pub off_tried: bool,
    pub reading: TxReading,
}

/// Bieżący pobyt arbitra w `Unknown`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxUnknownInfo {
    /// Początek pobytu; nieudane próby OFF go nie przesuwają.
    pub since: Instant,
    pub since_utc: jiff::Timestamp,
    /// Generacja arbitra, której dotyczy ten opis.
    pub generation: u64,
    /// Wskazane radio albo, gdy żadne nie jest wskazane, każdy nadajnik stacji.
    pub suspects: Vec<TxSuspect>,
}

impl TxUnknownInfo {
    /// Czy zostało tylko potwierdzenie operatora: każde radio dostało już OFF, żadne nie
    /// zgłasza nadawania i co najmniej jedno milczy.
    #[must_use]
    pub fn needs_operator(&self) -> bool {
        self.suspects
            .iter()
            .all(|rig| rig.off_tried && !matches!(rig.reading, TxReading::Transmit(_)))
            && self
                .suspects
                .iter()
                .any(|rig| rig.reading == TxReading::Missing)
    }
}

/// Zdarzenie w dzienniku nadawania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxJournalKind {
    /// Operator potwierdził, że radio odbiera. Radio tego nie potwierdziło.
    OperatorConfirmedReceive,
}

impl TxJournalKind {
    /// Opis w diagnostyce i raporcie (stały, po angielsku, jak cała diagnostyka).
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::OperatorConfirmedReceive => {
                "operator confirmed receive (not read from the radio), TX block removed"
            }
        }
    }
}

/// Wpis dziennika nadawania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxJournalEntry {
    pub utc: jiff::Timestamp,
    pub rig_id: RigId,
    pub kind: TxJournalKind,
}

/// Opis nadawania w migawce huba.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TxInsight {
    pub unknown: Option<TxUnknownInfo>,
    pub journal: Vec<TxJournalEntry>,
}

/// Pobyt w `Unknown`, który prowadzi hub.
#[derive(Debug)]
pub(crate) struct UnknownEpisode {
    /// Radio wskazane przez arbiter; `None`: nie wiadomo które.
    pub(crate) rig_id: Option<RigId>,
    pub(crate) since: Instant,
    pub(crate) since_utc: jiff::Timestamp,
    /// Kiedy każde radio dostało ostatnią próbę OFF w tym stanie.
    pub(crate) off_tried: BTreeMap<RigId, Instant>,
}

impl UnknownEpisode {
    pub(crate) fn new(rig_id: Option<RigId>) -> Self {
        Self {
            rig_id,
            since: Instant::now(),
            since_utc: jiff::Timestamp::now(),
            off_tried: BTreeMap::new(),
        }
    }

    /// Opis radia: próba OFF i odczyt, który po niej przyszedł.
    pub(crate) fn suspect(
        &self,
        rig_id: &RigId,
        session: Option<&RigServiceSnapshot>,
    ) -> TxSuspect {
        let tried = self.off_tried.get(rig_id).copied();
        TxSuspect {
            rig_id: rig_id.clone(),
            off_tried: tried.is_some(),
            reading: session.map_or(TxReading::Missing, |session| {
                TxReading::since(session, tried.unwrap_or(self.since))
            }),
        }
    }
}

/// Dziennik nadawania o stałej pojemności.
#[derive(Debug, Default)]
pub(crate) struct TxJournal(VecDeque<TxJournalEntry>);

impl TxJournal {
    pub(crate) fn push(&mut self, rig_id: RigId, kind: TxJournalKind) {
        if self.0.len() >= TX_JOURNAL_CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(TxJournalEntry {
            utc: jiff::Timestamp::now(),
            rig_id,
            kind,
        });
    }

    pub(crate) fn entries(&self) -> Vec<TxJournalEntry> {
        self.0.iter().cloned().collect()
    }
}
