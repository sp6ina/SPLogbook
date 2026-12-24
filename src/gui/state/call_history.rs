// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan Call History (`v1.6.0`, Bramka `#2`): dane istnieją tylko podczas sesji zawodów.

use crate::core::call_history::{CallHistory, NewRow, ReadError, Report};
use crate::core::exchange_history::{Match, Proposal};
use crate::core::scp::CallIndex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;

/// Sesja i plik, dla których wczytano dane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryKey {
    pub journal_id: String,
    pub contest_id: String,
    pub contest_name: String,
    pub started_at: i64,
    /// Nazwa kopii pliku w katalogu danych programu; pusta = bez pliku.
    pub file: String,
}

/// Historia gotowa do wyszukiwania.
#[derive(Debug, Default)]
pub struct HistoryData {
    /// Ostatnie QSO stacji w tych samych zawodach, z chwili wczytania.
    pub own: CallHistory,
    pub file: CallHistory,
    /// Wszystkie stacje z `own` i `file` do podpowiedzi.
    pub calls: CallIndex,
}

impl HistoryData {
    #[must_use]
    pub fn new(own: CallHistory, file: CallHistory) -> Self {
        let mut calls = CallIndex::default();
        for row in own.rows() {
            calls.add(row.call());
        }
        for row in file.rows().filter(|row| own.get(row.call()).is_none()) {
            calls.add(row.call());
        }
        Self { own, file, calls }
    }

    #[must_use]
    pub fn contains(&self, call: &str) -> bool {
        self.own.get(call).is_some() || self.file.get(call).is_some()
    }
}

/// Postęp odczytu; upuszczenie uchwytu przerywa odczyt.
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancelled: AtomicBool,
}

impl Progress {
    #[must_use]
    pub fn percent(&self) -> u64 {
        let total = self.total.load(Ordering::Relaxed).max(1);
        (self.done.load(Ordering::Relaxed) * 100 / total).min(100)
    }
}

/// Wynik wczytania danych sesji: pliku mogło nie być albo nie dał się odczytać.
#[derive(Debug)]
pub struct Loaded {
    pub key: HistoryKey,
    pub data: HistoryData,
    pub report: Option<Result<Report, ReadError>>,
}

#[derive(Debug)]
pub struct Job<T> {
    pub result: Receiver<T>,
    pub progress: Arc<Progress>,
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Ordering::Relaxed);
    }
}

/// Plik wskazany przez operatora: podsumowanie i nazwa zapisanej kopii.
pub type Imported = Result<(String, Report), ReadError>;

/// Wymiana zaproponowana dla znaku w polu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fill {
    pub call: String,
    pub proposal: Proposal,
    /// Pozostałe dane z pliku o tej stacji: nazwa kolumny i wartość.
    pub details: Vec<(String, String)>,
}

/// Szukanie znaku z wpisanej wymiany.
#[derive(Debug, Default)]
pub struct ReverseSearch {
    /// Elementy wymiany i fragment znaku, dla których są (albo są liczone) `matches`.
    pub query: Option<(Vec<String>, String)>,
    pub running: Option<Receiver<Vec<Match>>>,
    pub matches: Vec<Match>,
}

#[derive(Debug, Default)]
pub struct CallHistoryState {
    pub key: Option<HistoryKey>,
    pub data: Option<Arc<HistoryData>>,
    pub report: Option<Result<Report, ReadError>>,
    pub loading: Option<Job<Loaded>>,
    pub importing: Option<Job<Imported>>,
    /// Zawody, dla których operator wskazał importowany plik.
    pub import_contest: String,
    /// QSO zapisane po wczytaniu danych.
    pub saved: Vec<NewRow>,
    pub fill: Option<Fill>,
    /// Stacja z pola znaku, przy której nadano ostatnie makro zawodów.
    pub sent_to: String,
    pub search: ReverseSearch,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_job_stops_its_worker() {
        let progress = Arc::new(Progress::default());
        let (_sender, result) = std::sync::mpsc::sync_channel::<()>(1);
        let job = Job {
            result,
            progress: Arc::clone(&progress),
        };
        assert!(!progress.cancelled.load(Ordering::Relaxed));
        drop(job);
        assert!(progress.cancelled.load(Ordering::Relaxed));
    }

    #[test]
    fn percent_never_exceeds_a_hundred() {
        let progress = Progress::default();
        assert_eq!(progress.percent(), 0);
        progress.total.store(200, Ordering::Relaxed);
        progress.done.store(50, Ordering::Relaxed);
        assert_eq!(progress.percent(), 25);
        progress.done.store(500, Ordering::Relaxed);
        assert_eq!(progress.percent(), 100);
    }
}
