// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wspólny ogranicznik zapytań.
//!
//! Czas ostatniego zapytania leży w pliku, zanim zapytanie wyjdzie, więc ponowne uruchomienie,
//! zmiana znaku, klikanie „Odśwież” ani przestawienie zegara nie skracają odstępu. W trakcie
//! pracy programu odstęp liczy zegar, który się nie cofa; zegar komputera służy tylko do
//! policzenia, ile minęło od poprzedniego uruchomienia.

use super::{FeedError, Moment};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Najdłuższa przerwa, o jaką prosi serwis w `Retry-After`, którą program zapamięta.
pub const MAX_RETRY_AFTER_SECS: u64 = 24 * 3600;

/// Zasady jednego źródła danych.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedSpec {
    /// Nazwa w pliku stanu.
    pub id: &'static str,
    /// Serwis: naraz idzie do niego jedno zapytanie, a `429` / `503` wstrzymuje wszystkie.
    pub service: &'static str,
    pub min_interval_secs: u64,
    /// Największe losowe wydłużenie odstępu.
    pub jitter_secs: u64,
    /// Najdłuższa przerwa po kolejnych błędach.
    pub max_backoff_secs: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct FeedRecord {
    last_attempt: Option<i64>,
    jitter_secs: u64,
    /// Najmniejszy odstęp od `last_attempt` wynikający z błędu albo prośby serwisu.
    hold_secs: u64,
    failures: u32,
    last_success: Option<i64>,
    last_error: Option<FeedError>,
    #[serde(skip)]
    anchor: Option<Anchor>,
}

/// Ile minęło od zapytania w chwili, od której liczy zegar niecofający się.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    at: Duration,
    elapsed: Duration,
}

impl Anchor {
    fn elapsed(self, now: Moment) -> Duration {
        now.mono.saturating_sub(self.at) + self.elapsed
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct GateFile {
    feeds: BTreeMap<String, FeedRecord>,
    /// Wstrzymanie całego serwisu (`429`, `503`).
    services: BTreeMap<String, FeedRecord>,
}

#[derive(Debug, Default)]
struct Inner {
    file: GateFile,
    in_flight: HashSet<&'static str>,
    /// Plik stanu był uszkodzony: nieznane źródła czekają pełny odstęp od tej chwili.
    unknown_since: Option<Moment>,
}

/// Co widać o źródle w oknie źródeł danych.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedStatus {
    pub last_attempt: Option<i64>,
    pub last_success: Option<i64>,
    pub last_error: Option<FeedError>,
    /// Za ile sekund wolno zapytać (0 = teraz).
    pub wait_secs: u64,
    pub in_flight: bool,
}

/// Ogranicznik wspólny dla wszystkich źródeł.
#[derive(Debug)]
pub struct FeedGate {
    path: Option<PathBuf>,
    /// Kolejka zapisów pliku. Osobno od `inner`, żeby odczyt stanu nie czekał na dysk.
    saving: Mutex<()>,
    inner: Mutex<Inner>,
}

impl FeedGate {
    /// Ogranicznik ze stanem w pliku; bez pliku zaczyna od zera, z uszkodzonym — czeka.
    pub fn open(path: PathBuf, now: Moment) -> Arc<Self> {
        let mut unknown_since = None;
        let mut file = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("Query times are unreadable, waiting a full interval: {e}");
                unknown_since = Some(now);
                GateFile::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => GateFile::default(),
            Err(e) => {
                log::warn!("Query times cannot be read, waiting a full interval: {e}");
                unknown_since = Some(now);
                GateFile::default()
            }
        };
        for record in file.feeds.values_mut().chain(file.services.values_mut()) {
            record.anchor = record.last_attempt.map(|last| Anchor {
                at: now.mono,
                // Zegar cofnięty albo czas z uszkodzonego pliku: nie wiadomo, ile minęło, więc zero.
                elapsed: Duration::from_secs(
                    u64::try_from(last)
                        .ok()
                        .and_then(|last| u64::try_from(now.unix).ok()?.checked_sub(last))
                        .unwrap_or(0),
                ),
            });
        }
        Arc::new(Self {
            path: Some(path),
            saving: Mutex::new(()),
            inner: Mutex::new(Inner {
                file,
                in_flight: HashSet::new(),
                unknown_since,
            }),
        })
    }

    /// Ogranicznik tylko w pamięci (testy i program bez katalogu danych).
    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self {
            path: None,
            saving: Mutex::new(()),
            inner: Mutex::new(Inner::default()),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pozwolenie na jedno zapytanie albo liczba sekund, które trzeba jeszcze poczekać.
    /// `interval_secs` może wydłużyć odstęp źródła, nigdy skrócić. Czas zapytania jest na
    /// dysku, zanim pozwolenie wróci do wywołującego.
    pub fn begin(
        self: &Arc<Self>,
        spec: &FeedSpec,
        interval_secs: u64,
        now: Moment,
        jitter: impl FnOnce(u64) -> u64,
    ) -> Result<Permit, Refusal> {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let (previous, file) = {
            let mut inner = self.inner();
            let wait = inner.wait_secs(spec, interval_secs, now);
            if wait > 0 {
                return Err(Refusal::Wait(wait));
            }
            if !inner.in_flight.insert(spec.service) {
                return Err(Refusal::Busy);
            }
            let record = inner.file.feeds.entry(spec.id.to_string()).or_default();
            let previous = record.clone();
            record.last_attempt = Some(now.unix);
            record.anchor = Some(Anchor {
                at: now.mono,
                elapsed: Duration::ZERO,
            });
            record.jitter_secs = jitter(spec.jitter_secs).min(spec.jitter_secs);
            record.hold_secs = 0;
            (previous, inner.file.clone())
        };
        if let Err(e) = self.save(&file) {
            log::warn!("Cannot save the time of the query: {e}");
            let mut inner = self.inner();
            inner.in_flight.remove(spec.service);
            let restored = FeedRecord {
                last_error: Some(FeedError::State),
                ..previous
            };
            inner.file.feeds.insert(spec.id.to_string(), restored);
            return Err(Refusal::State);
        }
        Ok(Permit {
            spec: *spec,
            interval_secs: interval_secs.max(spec.min_interval_secs),
            started: now,
            gate: Arc::clone(self),
        })
    }

    pub fn status(&self, spec: &FeedSpec, interval_secs: u64, now: Moment) -> FeedStatus {
        let inner = self.inner();
        let record = inner.file.feeds.get(spec.id).cloned().unwrap_or_default();
        FeedStatus {
            last_attempt: record.last_attempt,
            last_success: record.last_success,
            last_error: record.last_error,
            wait_secs: inner.wait_secs(spec, interval_secs, now),
            in_flight: inner.in_flight.contains(spec.service),
        }
    }

    fn save(&self, file: &GateFile) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        super::write_replacing(path, &serde_json::to_vec_pretty(file)?)
    }

    fn finish(&self, permit: &Permit, result: Result<(), Failure>, now: Moment) {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let mut inner = self.inner();
        let spent = now.mono.saturating_sub(permit.started.mono).as_secs();
        let mut service_hold = None;
        let record = inner
            .file
            .feeds
            .entry(permit.spec.id.to_string())
            .or_default();
        match result {
            Ok(()) => {
                record.failures = 0;
                record.last_error = None;
                record.last_success = Some(now.unix);
            }
            Err(failure) => {
                let doublings = record.failures.min(16);
                record.failures = record.failures.saturating_add(1);
                let backoff = permit
                    .interval_secs
                    .saturating_mul(1 << doublings)
                    .min(permit.spec.max_backoff_secs.max(permit.interval_secs));
                record.hold_secs = spent + backoff;
                record.last_error = Some(failure.error);
                if let Some(asked) = failure.service_pause_secs {
                    service_hold = Some(spent + asked.min(MAX_RETRY_AFTER_SECS));
                }
            }
        }
        if let Some(hold_secs) = service_hold {
            inner.file.services.insert(
                permit.spec.service.to_string(),
                FeedRecord {
                    last_attempt: Some(permit.started.unix),
                    hold_secs,
                    anchor: Some(Anchor {
                        at: permit.started.mono,
                        elapsed: Duration::ZERO,
                    }),
                    ..FeedRecord::default()
                },
            );
        }
        let file = inner.file.clone();
        drop(inner);
        if let Err(e) = self.save(&file) {
            log::warn!("Cannot save the result of the query: {e}");
        }
    }
}

impl Inner {
    fn wait_secs(&self, spec: &FeedSpec, interval_secs: u64, now: Moment) -> u64 {
        let interval = interval_secs.max(spec.min_interval_secs);
        let remaining = |record: &FeedRecord, required: u64| {
            record.anchor.map_or(0, |anchor| {
                let left = Duration::from_secs(required).saturating_sub(anchor.elapsed(now));
                left.as_secs() + u64::from(left.subsec_nanos() > 0)
            })
        };
        let own = match self.file.feeds.get(spec.id) {
            Some(r) => remaining(r, interval.saturating_add(r.jitter_secs).max(r.hold_secs)),
            None => self.unknown_since.map_or(0, |since| {
                let elapsed = now.mono.saturating_sub(since.mono).as_secs();
                (interval + spec.jitter_secs).saturating_sub(elapsed)
            }),
        };
        let service = self.file.services.get(spec.service);
        own.max(service.map_or(0, |r| remaining(r, r.hold_secs)))
    }
}

/// Dlaczego nie wolno teraz pytać.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Trzeba poczekać tyle sekund.
    Wait(u64),
    /// Trwa inne zapytanie do tego samego serwisu.
    Busy,
    /// Czasu zapytania nie da się zapisać.
    State,
}

/// Błąd zapytania i prośba serwisu o przerwę (`Retry-After`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub error: FeedError,
    /// Przerwa dla wszystkich zapytań do tego serwisu (`429`, `503`).
    pub service_pause_secs: Option<u64>,
}

impl From<FeedError> for Failure {
    fn from(error: FeedError) -> Self {
        Self {
            error,
            service_pause_secs: None,
        }
    }
}

/// Pozwolenie na jedno zapytanie. Upuszczone (także po przerwaniu zadania) zwalnia serwis;
/// odstęp i tak liczy się od jego wydania.
#[derive(Debug)]
pub struct Permit {
    spec: FeedSpec,
    interval_secs: u64,
    started: Moment,
    gate: Arc<FeedGate>,
}

impl Permit {
    pub fn finish(self, result: Result<(), Failure>, now: Moment) {
        self.gate.finish(&self, result, now);
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.gate.inner().in_flight.remove(self.spec.service);
    }
}

/// Czas przerwy z nagłówka `Retry-After`: sekundy albo data HTTP.
pub fn retry_after_secs(header: &str, now_unix: i64) -> Option<u64> {
    let header = header.trim();
    if let Ok(secs) = header.parse::<u64>() {
        return Some(secs.min(MAX_RETRY_AFTER_SECS));
    }
    let until = jiff::fmt::rfc2822::parse(header).ok()?.timestamp();
    let secs = u64::try_from(until.as_second() - now_unix).unwrap_or(0);
    Some(secs.min(MAX_RETRY_AFTER_SECS))
}
