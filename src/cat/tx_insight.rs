// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Co hub wie o nadawaniu poza samym stanem arbitra (`3.14`): pobyt w `Unknown`, próby
//! `PTT OFF` w tym stanie, odczyty PTT i dziennik zdarzeń nadawania.
//!
//! Moduł tylko opisuje stan dla okna i diagnostyki. O nadawaniu decyduje arbiter.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;
use tokio::time::Instant;

use crate::cat::routing::RigId;
use crate::cat::service::{RigServiceSnapshot, TxWatchdogOutcome, TxWatchdogStop};
use crate::cat::tx_stop::TxStopFigures;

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
    /// Watchdog TX wysłał `PTT OFF` po tym czasie nadawania.
    WatchdogStopped(Duration),
    /// Po OFF watchdoga radio zgłosiło odbiór.
    WatchdogConfirmed,
    /// Radio nie potwierdziło odbioru po wszystkich próbach watchdoga.
    WatchdogExhausted,
}

impl TxJournalKind {
    /// Opis w diagnostyce i raporcie (stały, po angielsku, jak cała diagnostyka).
    #[must_use]
    pub fn describe(self) -> String {
        match self {
            Self::OperatorConfirmedReceive => {
                "operator confirmed receive (not read from the radio), TX block removed".to_string()
            }
            Self::WatchdogStopped(after) => {
                format!("TX watchdog sent PTT OFF after {} s", after.as_secs())
            }
            Self::WatchdogConfirmed => "receive read after the TX watchdog".to_string(),
            Self::WatchdogExhausted => {
                "no receive read after all PTT OFF attempts of the TX watchdog".to_string()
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
    /// Czasy `PTT OFF` i liczba unieważnionych ON każdego radia.
    pub figures: BTreeMap<RigId, TxStopFigures>,
}

impl TxInsight {
    /// Wiersze diagnostyki o nadawaniu (stałe, po angielsku). Bez znaków, haseł i adresów.
    #[must_use]
    pub fn report_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(info) = &self.unknown {
            lines.push(format!("TX unknown since: {}", info.since_utc));
            for rig in &info.suspects {
                let reading = match rig.reading {
                    TxReading::Missing => "none",
                    TxReading::Receive(_) => "receive",
                    TxReading::Transmit(_) => "transmit",
                };
                lines.push(format!(
                    "  {}: PTT OFF tried: {}; PTT reading: {reading}",
                    rig.rig_id, rig.off_tried
                ));
            }
        }
        for (rig_id, figures) in &self.figures {
            let time = |time: Option<crate::cat::tx_stop::TxStopTime>| {
                time.map_or_else(
                    || "—".to_string(),
                    |time| {
                        format!(
                            "last {:.1} ms, longest {:.1} ms",
                            time.last.as_secs_f64() * 1e3,
                            time.worst.as_secs_f64() * 1e3
                        )
                    },
                )
            };
            lines.push(format!(
                "PTT {rig_id}: cancelled ON {}; OFF written: {}; receive read: {}",
                figures.cancelled_on,
                time(figures.off_written),
                time(figures.off_confirmed)
            ));
        }
        for entry in &self.journal {
            lines.push(format!(
                "{} {}: {}",
                entry.utc,
                entry.rig_id,
                entry.kind.describe()
            ));
        }
        lines
    }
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
pub(crate) struct TxJournal {
    entries: VecDeque<TxJournalEntry>,
    /// Zadziałania watchdoga, które już są w dzienniku: chwila i czy znany jest wynik.
    watchdog: BTreeMap<RigId, (Instant, bool)>,
}

impl TxJournal {
    /// Zapisuje zadziałanie watchdoga i jego wynik, każde jeden raz. Zwraca nowe wpisy.
    pub(crate) fn follow_watchdog(
        &mut self,
        rig_id: &RigId,
        stop: &TxWatchdogStop,
    ) -> Vec<TxJournalKind> {
        let seen = self.watchdog.get(rig_id).filter(|(at, _)| *at == stop.at);
        let mut new = Vec::new();
        if seen.is_none() {
            new.push(TxJournalKind::WatchdogStopped(stop.limit));
        }
        let result = match stop.outcome {
            TxWatchdogOutcome::Pending => None,
            TxWatchdogOutcome::ReceiveConfirmed(_) => Some(TxJournalKind::WatchdogConfirmed),
            TxWatchdogOutcome::Exhausted => Some(TxJournalKind::WatchdogExhausted),
        };
        let known = seen.is_some_and(|(_, known)| *known);
        new.extend(result.filter(|_| !known));
        self.watchdog
            .insert(rig_id.clone(), (stop.at, known || result.is_some()));
        for kind in &new {
            self.push(rig_id.clone(), *kind);
        }
        new
    }

    pub(crate) fn push(&mut self, rig_id: RigId, kind: TxJournalKind) {
        if self.entries.len() >= TX_JOURNAL_CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(TxJournalEntry {
            utc: jiff::Timestamp::now(),
            rig_id,
            kind,
        });
    }

    pub(crate) fn entries(&self) -> Vec<TxJournalEntry> {
        self.entries.iter().cloned().collect()
    }
}
