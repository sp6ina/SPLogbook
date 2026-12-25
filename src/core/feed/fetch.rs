// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Jedno zapytanie przez ogranicznik: bez przekierowań, z limitem czasu i rozmiaru (także po
//! rozpakowaniu `gzip`), z `ETag` i kopią ostatniej dobrej odpowiedzi na dysku.

use super::gate::{Failure, FeedGate, FeedSpec, Refusal, retry_after_secs};
use super::{FeedClock, FeedError, write_replacing};
use crate::core::http::{CappedReadError, read_response_capped};
use reqwest::StatusCode;
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, ETAG, HeaderMap, IF_NONE_MATCH, RETRY_AFTER,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

/// Limit czasu zapytania w tle.
pub const FEED_TIMEOUT_SECS: u64 = 15;
/// Przerwa dla serwisu, który odpowiedział `429` / `503` bez `Retry-After`.
const PAUSE_WITHOUT_HEADER_SECS: u64 = 300;

/// Co i jak pobrać.
#[derive(Debug, Clone)]
pub struct FeedRequest<'a> {
    pub spec: &'a FeedSpec,
    /// Odstęp z ustawień; źródło ma własne minimum.
    pub interval_secs: u64,
    pub url: &'a str,
    pub accept: &'static str,
    /// Limit treści w bajtach, także po rozpakowaniu.
    pub limit: usize,
    /// Zapisz ostatnią dobrą odpowiedź w katalogu danych ([`FeedFetcher::with_cache`]).
    pub keep_copy: bool,
}

/// Wynik próby pobrania.
#[derive(Debug, Clone, PartialEq)]
pub enum FeedOutcome<T> {
    /// Za wcześnie albo serwis jest zajęty: zapytanie nie wyszło.
    NotDue {
        wait_secs: u64,
    },
    /// Serwis potwierdził, że dane się nie zmieniły.
    Unchanged,
    Fresh(T),
    Failed(FeedError),
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedBody {
    etag: Option<String>,
    body: String,
}

type Jitter = Box<dyn Fn(u64) -> u64 + Send + Sync>;

/// Pobieranie źródeł jednego zadania w tle.
pub struct FeedFetcher {
    pub gate: Arc<FeedGate>,
    pub clock: Arc<dyn FeedClock>,
    client: reqwest::Client,
    jitter: Jitter,
    cache_dir: Option<PathBuf>,
    etags: Mutex<HashMap<&'static str, String>>,
}

impl std::fmt::Debug for FeedFetcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedFetcher")
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl FeedFetcher {
    pub fn new(gate: Arc<FeedGate>, clock: Arc<dyn FeedClock>) -> Self {
        Self {
            gate,
            clock,
            client: crate::core::http::http_client_no_redirect(FEED_TIMEOUT_SECS),
            jitter: Box::new(|max| rand::random_range(0..=max)),
            cache_dir: None,
            etags: Mutex::new(HashMap::new()),
        }
    }

    /// Katalog na ostatnie dobre odpowiedzi: po ponownym uruchomieniu dane są od razu, bez
    /// zapytania.
    #[must_use]
    pub fn with_cache(mut self, dir: PathBuf) -> Self {
        self.cache_dir = Some(dir);
        self
    }

    #[must_use]
    pub fn with_jitter(mut self, jitter: impl Fn(u64) -> u64 + Send + Sync + 'static) -> Self {
        self.jitter = Box::new(jitter);
        self
    }

    /// Plik w katalogu danych tego zadania; `None`, gdy zadanie niczego nie zapisuje.
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        Some(self.cache_dir.as_ref()?.join(name))
    }

    fn cache_file(&self, spec: &FeedSpec) -> Option<PathBuf> {
        self.file(&format!("{}.json", spec.id))
    }

    /// Ostatnia dobra odpowiedź z dysku. Uszkodzona kopia jest pomijana razem ze swoim `ETag`.
    pub fn cached<T>(
        &self,
        spec: &FeedSpec,
        limit: usize,
        parse: impl FnOnce(&[u8]) -> Result<T, FeedError>,
    ) -> Option<T> {
        let mut bytes = Vec::new();
        // JSON zapisuje treść ze znakami ucieczki, stąd zapas ponad sam limit treści.
        let cap = (limit as u64).saturating_mul(2) + 4096;
        std::fs::File::open(self.cache_file(spec)?)
            .ok()?
            .take(cap)
            .read_to_end(&mut bytes)
            .ok()?;
        let cached: CachedBody = serde_json::from_slice(&bytes).ok()?;
        let value = parse(cached.body.as_bytes()).ok()?;
        if let Some(etag) = cached.etag {
            self.remember_etag(spec, Some(etag));
        }
        Some(value)
    }

    /// Następne zapytanie pobierze pełną treść (źródło, którego adres się zmienia).
    pub fn forget_etag(&self, spec: &FeedSpec) {
        self.remember_etag(spec, None);
    }

    fn remember_etag(&self, spec: &FeedSpec, etag: Option<String>) {
        let mut etags = self.etags.lock().unwrap_or_else(PoisonError::into_inner);
        match etag {
            Some(etag) => etags.insert(spec.id, etag),
            None => etags.remove(spec.id),
        };
    }

    fn etag(&self, spec: &FeedSpec) -> Option<String> {
        let etags = self.etags.lock().unwrap_or_else(PoisonError::into_inner);
        etags.get(spec.id).cloned()
    }

    /// Pobiera i odczytuje źródło, jeżeli ogranicznik na to pozwala.
    pub async fn fetch<T>(
        &self,
        request: &FeedRequest<'_>,
        parse: impl FnOnce(&[u8]) -> Result<T, FeedError> + Send,
    ) -> FeedOutcome<T> {
        let started = self.clock.now();
        let permit = self
            .gate
            .begin(request.spec, request.interval_secs, started, &self.jitter);
        let permit = match permit {
            Ok(permit) => permit,
            Err(Refusal::Wait(wait_secs)) => return FeedOutcome::NotDue { wait_secs },
            Err(Refusal::Busy) => return FeedOutcome::NotDue { wait_secs: 1 },
            Err(Refusal::State) => return FeedOutcome::Failed(FeedError::State),
        };
        let received = self.receive(request).await;
        let now = self.clock.now();
        match received {
            Ok(None) => {
                permit.finish(Ok(()), now);
                FeedOutcome::Unchanged
            }
            Ok(Some((body, etag))) => match parse(&body) {
                Ok(value) => {
                    permit.finish(Ok(()), now);
                    if request.keep_copy {
                        self.store(request.spec, &body, etag.as_deref());
                    }
                    self.remember_etag(request.spec, etag);
                    FeedOutcome::Fresh(value)
                }
                Err(error) => {
                    // Bez `ETag`: następne zapytanie ma pobrać pełną treść, nie „bez zmian”.
                    self.remember_etag(request.spec, None);
                    permit.finish(Err(error.clone().into()), now);
                    FeedOutcome::Failed(error)
                }
            },
            Err(failure) => {
                let error = failure.error.clone();
                permit.finish(Err(failure), now);
                FeedOutcome::Failed(error)
            }
        }
    }

    fn store(&self, spec: &FeedSpec, body: &[u8], etag: Option<&str>) {
        if let Some(path) = self.cache_file(spec)
            && let Ok(text) = std::str::from_utf8(body)
        {
            let cached = CachedBody {
                etag: etag.map(str::to_string),
                body: text.to_string(),
            };
            let written = serde_json::to_vec(&cached)
                .map_err(std::io::Error::other)
                .and_then(|bytes| write_replacing(&path, &bytes));
            if let Err(e) = written {
                log::warn!("Cannot keep a copy of {}: {e}", spec.id);
            }
        }
    }

    async fn receive(
        &self,
        request: &FeedRequest<'_>,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, Failure> {
        let mut query = self
            .client
            .get(request.url)
            .header(ACCEPT, request.accept)
            .header(ACCEPT_ENCODING, "gzip");
        let etag = self.etag(request.spec);
        if let Some(etag) = &etag {
            query = query.header(IF_NONE_MATCH, etag);
        }
        let response = query.send().await.map_err(|e| network_error(&e))?;
        let status = response.status();
        let header = |name| header_text(response.headers(), name);
        if status == StatusCode::NOT_MODIFIED && etag.is_some() {
            return Ok(None);
        }
        if status.is_redirection() {
            return Err(FeedError::Redirect.into());
        }
        if !status.is_success() {
            let asked =
                header(RETRY_AFTER).and_then(|text| retry_after_secs(&text, self.clock.now().unix));
            let busy = matches!(status.as_u16(), 429 | 503);
            return Err(Failure {
                error: FeedError::Status(status.as_u16()),
                service_pause_secs: busy.then(|| asked.unwrap_or(PAUSE_WITHOUT_HEADER_SECS)),
            });
        }
        let etag = header(ETAG);
        let encoding = header(CONTENT_ENCODING).unwrap_or_default();
        let body = read_response_capped(response, request.limit)
            .await
            .map_err(|e| match e {
                CappedReadError::TooLarge { .. } => FeedError::TooLarge,
                CappedReadError::Timeout => FeedError::Timeout,
                CappedReadError::Body(_) => FeedError::Network,
            })?;
        let body = match encoding.trim().to_ascii_lowercase().as_str() {
            "" | "identity" => body,
            "gzip" | "x-gzip" => gunzip_capped(&body, request.limit)?,
            _ => return Err(FeedError::Format.into()),
        };
        Ok(Some((body, etag)))
    }
}

fn header_text(headers: &HeaderMap, name: reqwest::header::HeaderName) -> Option<String> {
    Some(headers.get(name)?.to_str().ok()?.to_string())
}

fn network_error(error: &reqwest::Error) -> Failure {
    if error.is_timeout() {
        FeedError::Timeout.into()
    } else {
        FeedError::Network.into()
    }
}

/// Rozpakowuje `gzip`, przerywając po przekroczeniu limitu („bomba” nie zajmie pamięci).
pub fn gunzip_capped(body: &[u8], limit: usize) -> Result<Vec<u8>, FeedError> {
    let mut unpacked = Vec::new();
    flate2::read::MultiGzDecoder::new(body)
        .take(limit as u64 + 1)
        .read_to_end(&mut unpacked)
        .map_err(|_| FeedError::Format)?;
    if unpacked.len() > limit {
        return Err(FeedError::TooLarge);
    }
    Ok(unpacked)
}
