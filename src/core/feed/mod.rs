// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dane pobierane w tle z publicznych serwisów (`v1.6.0` #3, `3A`).
//!
//! * [`gate`] — jeden wspólny ogranicznik zapytań: odstęp, losowe przesunięcie, rosnąca przerwa
//!   po błędzie, `Retry-After`, jedno zapytanie naraz do serwisu; stan na dysku;
//! * [`fetch`] — pobranie przez ogranicznik: bez przekierowań, z limitem czasu i rozmiaru (także
//!   po rozpakowaniu), `ETag`, kopia ostatniej dobrej odpowiedzi;
//! * [`FeedError`] — błąd opisany zrozumiale, bez adresu.
//!
//! Czas i losowość podaje wywołujący, więc testy nie czekają i nie zależą od zegara komputera.

pub mod fetch;
pub mod gate;

pub use fetch::{FEED_TIMEOUT_SECS, FeedFetcher, FeedOutcome, FeedRequest};
pub use gate::{FeedGate, FeedSpec, FeedStatus, Permit, Refusal};

use crate::core::i18n::{Msg, key};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Chwila: zegar komputera (można go przestawić) i czas od startu programu (nie cofa się).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub unix: i64,
    pub mono: Duration,
}

/// Źródło czasu podawane z zewnątrz.
pub trait FeedClock: Send + Sync {
    fn now(&self) -> Moment;
}

/// Zegar komputera.
#[derive(Debug)]
pub struct SystemClock {
    started: std::time::Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            started: std::time::Instant::now(),
        }
    }
}

impl FeedClock for SystemClock {
    fn now(&self) -> Moment {
        Moment {
            unix: jiff::Timestamp::now().as_second(),
            mono: self.started.elapsed(),
        }
    }
}

/// Dlaczego danych nie udało się pobrać. Nie zawiera adresu ani danych operatora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedError {
    /// Brak połączenia z serwisem.
    Network,
    Timeout,
    /// Serwis odpowiedział kodem błędu.
    Status(u16),
    /// Serwis odsyła pod inny adres; program tam nie idzie.
    Redirect,
    TooLarge,
    /// Odpowiedź ma nieznany kształt albo jest ucięta.
    Format,
    /// Nie da się zapisać czasu zapytania, więc program nie pyta (inaczej po ponownym
    /// uruchomieniu mógłby pytać za często).
    State,
}

impl FeedError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::Network => Msg::new(key::FEED_ERROR_NETWORK),
            Self::Timeout => Msg::new(key::FEED_ERROR_TIMEOUT),
            Self::Status(code) => Msg::new(key::FEED_ERROR_STATUS).arg("code", code),
            Self::Redirect => Msg::new(key::FEED_ERROR_REDIRECT),
            Self::TooLarge => Msg::new(key::FEED_ERROR_TOO_LARGE),
            Self::Format => Msg::new(key::FEED_ERROR_FORMAT),
            Self::State => Msg::new(key::FEED_ERROR_STATE),
        }
    }
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network => write!(f, "no connection"),
            Self::Timeout => write!(f, "timed out"),
            Self::Status(code) => write!(f, "HTTP status {code}"),
            Self::Redirect => write!(f, "unexpected redirect"),
            Self::TooLarge => write!(f, "response too large"),
            Self::Format => write!(f, "unexpected response format"),
            Self::State => write!(f, "cannot save the time of the query"),
        }
    }
}

impl std::error::Error for FeedError {}

/// Odczytane wpisy i liczba pominiętych (błędny wpis nie odrzuca całej listy).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parsed<T> {
    pub value: T,
    pub skipped: usize,
}

/// Zapis pliku przez plik tymczasowy obok i zamianę nazwy: przerwany zapis nie psuje starego.
pub fn write_replacing(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    replace_file(path, bytes, false)
}

/// Jak [`write_replacing`], ale czeka, aż treść trafi na dysk (pliki wskazane przez operatora).
pub fn write_durable(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    replace_file(path, bytes, true)
}

fn replace_file(path: &std::path::Path, bytes: &[u8], sync: bool) -> std::io::Result<()> {
    use std::io::Write as _;
    let parent = path.parent().unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let temporary = parent.join(format!(".{name}.{:016x}.tmp", rand::random::<u64>()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            if sync { file.sync_all() } else { Ok(()) }
        })
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Zegar i serwer `127.0.0.1` dla testów źródeł danych.
#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;
