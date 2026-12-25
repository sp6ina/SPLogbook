// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! PSK Reporter, odbiór: kto słyszał znak operatora (`v1.6.0` #3, `3A`).
//!
//! Do serwisu trafia znak operatora i stały adres kontaktowy programu, nigdy adres operatora.
//! Serwis prosi o najwyżej jedno zapytanie na 5 minut; program pyta sam tylko wtedy, gdy stacja
//! niedawno nadawała (<https://pskreporter.info/pskdev.html>).

use crate::core::feed::{FeedError, FeedFetcher, FeedOutcome, FeedRequest, FeedSpec, Parsed};
use crate::core::hearing::{Heard, HeardSource, MAX_AGE_SECS, MAX_REPORTS};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use std::time::Duration;
use tokio::sync::watch;

pub const PSK_QUERY_URL: &str = "https://retrieve.pskreporter.info/query";
/// Adres programu, nie operatora: serwis prosi o kontakt do autorów.
pub const APP_CONTACT: &str = "contact@splogbook.org";

/// Najkrótszy odstęp zapytań, którego oczekuje serwis.
pub const QUERY_INTERVAL_SECS: u64 = 5 * 60;
/// Tyle po rozpoczęciu nadawania program czeka z pierwszym zapytaniem: odbiorcy wysyłają
/// zgłoszenia paczkami co kilka minut.
pub const AFTER_TX_SECS: u64 = 5 * 60;
/// Tyle po ostatnim nadawaniu program przestaje pytać sam.
pub const ACTIVE_SECS: u64 = 30 * 60;

pub const PSK_QUERY: FeedSpec = FeedSpec {
    id: "psk_reporter_query",
    service: "psk_reporter",
    min_interval_secs: QUERY_INTERVAL_SECS,
    jitter_secs: 30,
    max_backoff_secs: 3 * 3600,
};

/// Doba zgłoszeń jednej stacji to zwykle mniej niż 1 MB.
const LIMIT: usize = 8 * 1024 * 1024;
const MAX_SLEEP_SECS: u64 = 60;
const MAX_CALL_CHARS: usize = 20;

/// Znak w zapytaniu: litery, cyfry i `/`, z literą i cyfrą. `None` = znaku nie da się wysłać.
#[must_use]
pub fn query_call(callsign: &str) -> Option<String> {
    let call = callsign.trim().to_ascii_uppercase();
    let has = |test: fn(&char) -> bool| call.chars().any(|c| test(&c));
    let fits = (3..=MAX_CALL_CHARS).contains(&call.len())
        && call.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        && has(char::is_ascii_digit)
        && has(char::is_ascii_alphabetic)
        && !matches!(call.as_str(), "N0CALL" | "NOCALL");
    fits.then_some(call)
}

/// Adres zapytania. `after` to `lastSequenceNumber` z poprzedniej odpowiedzi.
fn query_url(base: &str, call: &str, after: Option<u64>) -> Option<String> {
    let mut url = reqwest::Url::parse(base).ok()?;
    let mut query = url.query_pairs_mut();
    query
        .append_pair("senderCallsign", call)
        .append_pair("rronly", "1")
        .append_pair("flowStartSeconds", &format!("-{MAX_AGE_SECS}"))
        .append_pair("appcontact", APP_CONTACT);
    if let Some(after) = after {
        query.append_pair("lastseqno", &after.to_string());
    }
    drop(query);
    Some(url.into())
}

/// Odczytana odpowiedź serwisu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryReply {
    pub last_sequence: Option<u64>,
    pub reports: Vec<Heard>,
}

/// Czyta odpowiedź XML. Ucięta albo obca treść jest błędem; pojedynczy zły wpis jest liczony
/// i pominięty, tak jak zgłoszenie innego znaku. Serwis nie zawsze przestrzega proszonego
/// limitu, więc nadmiar odcina program.
pub fn parse_reply(body: &[u8], call: &str) -> Result<Parsed<QueryReply>, FeedError> {
    let text = std::str::from_utf8(body).map_err(|_| FeedError::Format)?;
    let mut reader = quick_xml::Reader::from_str(text);
    let mut reply = QueryReply::default();
    let mut skipped = 0;
    let (mut opened, mut closed) = (false, false);
    loop {
        match reader.read_event().map_err(|_| FeedError::Format)? {
            Event::Start(tag) if !opened => {
                if tag.name().as_ref() != "receptionReports" {
                    return Err(FeedError::Format);
                }
                opened = true;
            }
            Event::Empty(tag) if !opened && tag.name().as_ref() == "receptionReports" => {
                (opened, closed) = (true, true);
            }
            Event::Start(tag) | Event::Empty(tag) if opened => match tag.name().as_ref() {
                "lastSequenceNumber" => {
                    reply.last_sequence = attribute(&tag, "value").and_then(|v| v.parse().ok());
                }
                "receptionReport" => match report(&tag) {
                    Some(heard) if heard.sender == call => {
                        if reply.reports.len() < MAX_REPORTS {
                            reply.reports.push(heard);
                        } else {
                            skipped += 1;
                        }
                    }
                    _ => skipped += 1,
                },
                _ => {}
            },
            Event::End(tag) if tag.name().as_ref() == "receptionReports" => closed = true,
            Event::Eof => break,
            _ => {}
        }
    }
    if !closed {
        return Err(FeedError::Format);
    }
    Ok(Parsed {
        value: reply,
        skipped,
    })
}

fn attribute(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    let attribute = tag.try_get_attribute(name).ok()??;
    let value = attribute.normalized_value(XmlVersion::Implicit1_0).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn report(tag: &BytesStart<'_>) -> Option<Heard> {
    let call = |name| {
        let call = attribute(tag, name)?.to_ascii_uppercase();
        let fits = call.len() <= MAX_CALL_CHARS && !call.chars().any(char::is_control);
        fits.then_some(call)
    };
    let mode = attribute(tag, "mode").unwrap_or_default();
    Some(Heard {
        receiver: call("receiverCallsign")?,
        sender: call("senderCallsign")?,
        locator: attribute(tag, "receiverLocator").filter(|grid| {
            (4..=10).contains(&grid.len()) && grid.chars().all(|c| c.is_ascii_alphanumeric())
        }),
        frequency_hz: attribute(tag, "frequency")?
            .parse()
            .ok()
            .filter(|hz| *hz > 0)?,
        at: attribute(tag, "flowStartSeconds")?.parse().ok()?,
        mode: mode.chars().filter(|c| !c.is_control()).take(16).collect(),
        // Brak albo niezrozumiała wartość to brak SNR, nie zero.
        snr_db: attribute(tag, "sNR").and_then(|snr| snr.parse().ok()),
        source: HeardSource::PskReporter,
    })
}

/// Nadawanie stacji według zegara, który się nie cofa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    /// Pierwsze nadawanie po przerwie dłuższej niż [`ACTIVE_SECS`].
    pub since: Duration,
    pub last: Duration,
}

impl Activity {
    /// Dopisuje nadawanie w chwili `now`.
    #[must_use]
    pub fn heard(before: Option<Self>, now: Duration) -> Self {
        let active = before.filter(|a| now.saturating_sub(a.last).as_secs() <= ACTIVE_SECS);
        Self {
            since: active.map_or(now, |a| a.since),
            last: now,
        }
    }

    /// Za ile sekund wolno pytać samemu; `None` = stacja dawno nie nadawała.
    fn wait_secs(self, now: Duration) -> Option<u64> {
        let quiet = now.saturating_sub(self.last).as_secs();
        let elapsed = now.saturating_sub(self.since).as_secs();
        (quiet <= ACTIVE_SECS).then(|| AFTER_TX_SECS.saturating_sub(elapsed))
    }
}

/// Czego chce ekran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// Znak z [`query_call`]; `None` = nie ma o co pytać.
    pub call: Option<String>,
    pub activity: Option<Activity>,
    /// Rośnie z każdym „Sprawdź teraz”.
    pub checks: u64,
}

/// Wynik jednego zapytania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryEvent {
    Reports { call: String, reports: Vec<Heard> },
    Failed(FeedError),
}

/// Zadanie w tle; upuszczenie uchwytu je zatrzymuje.
#[derive(Debug)]
pub struct PskQuery {
    wanted: watch::Sender<Wanted>,
    events: std::sync::mpsc::Receiver<QueryEvent>,
    task: tokio::task::JoinHandle<()>,
}

impl PskQuery {
    pub fn spawn(
        fetcher: FeedFetcher,
        base: &str,
        wanted: Wanted,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, events) = std::sync::mpsc::channel();
        let mut worker = Worker::new(fetcher, base, wanted.checks);
        let (wanted, mut changes) = watch::channel(wanted);
        let task = tokio::spawn(async move {
            loop {
                let now_wanted = changes.borrow_and_update().clone();
                if let Some(event) = worker.step(&now_wanted).await {
                    if tx.send(event).is_err() {
                        return;
                    }
                    wake();
                }
                let wait = worker.wait_secs(&now_wanted).unwrap_or(MAX_SLEEP_SECS);
                let sleep = Duration::from_secs(wait.clamp(1, MAX_SLEEP_SECS));
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return },
                    () = tokio::time::sleep(sleep) => {}
                }
            }
        });
        Self {
            wanted,
            events,
            task,
        }
    }

    /// Przekazuje zadaniu zmiany; te same dane go nie budzą.
    pub fn set(&self, wanted: &Wanted) {
        self.wanted.send_if_modified(|current| {
            let changed = current != wanted;
            if changed {
                current.clone_from(wanted);
            }
            changed
        });
    }

    pub fn drain(&self) -> impl Iterator<Item = QueryEvent> + '_ {
        self.events.try_iter()
    }
}

impl Drop for PskQuery {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Worker {
    fetcher: FeedFetcher,
    base: String,
    /// Znak i numer ostatniego zgłoszenia, od którego serwis ma zacząć następną odpowiedź.
    after: Option<(String, u64)>,
    /// Obsłużone kliknięcia „Sprawdź teraz”.
    checks: u64,
}

impl Worker {
    fn new(fetcher: FeedFetcher, base: &str, checks: u64) -> Self {
        Self {
            fetcher,
            base: base.to_string(),
            after: None,
            checks,
        }
    }

    /// Za ile sekund wolno zapytać; `None` = nie ma powodu pytać.
    fn wait_secs(&self, wanted: &Wanted) -> Option<u64> {
        wanted.call.as_ref()?;
        let now = self.fetcher.clock.now();
        let clicked = (wanted.checks != self.checks).then_some(0);
        let own = wanted.activity.and_then(|a| a.wait_secs(now.mono));
        let status = self.fetcher.gate.status(&PSK_QUERY, 0, now);
        Some(clicked.or(own)?.max(status.wait_secs))
    }

    async fn step(&mut self, wanted: &Wanted) -> Option<QueryEvent> {
        let due = self.wait_secs(wanted) == Some(0);
        // Za wczesne kliknięcie nie czeka w kolejce: okno pokazuje, za ile będzie można.
        self.checks = wanted.checks;
        let call = wanted.call.clone().filter(|_| due)?;
        let after = self.after.as_ref().filter(|(known, _)| *known == call);
        let url = query_url(&self.base, &call, after.map(|(_, number)| *number))?;
        let request = FeedRequest {
            spec: &PSK_QUERY,
            interval_secs: 0,
            url: &url,
            accept: "application/xml, text/xml",
            limit: LIMIT,
            keep_copy: false,
        };
        // Każde zapytanie ma inny adres, więc „bez zmian” nie miałoby znaczenia.
        self.fetcher.forget_etag(&PSK_QUERY);
        let outcome = self
            .fetcher
            .fetch(&request, |body| parse_reply(body, &call));
        match outcome.await {
            FeedOutcome::Fresh(Parsed { value, skipped }) => {
                if skipped > 0 {
                    log::warn!("PSK Reporter: {skipped} reports skipped");
                }
                let known = after.map(|(_, number)| *number);
                let last = value.last_sequence.or(known);
                self.after = last.map(|number| (call.clone(), number));
                Some(QueryEvent::Reports {
                    call,
                    reports: value.reports,
                })
            }
            FeedOutcome::Unchanged => Some(QueryEvent::Reports {
                call,
                reports: Vec::new(),
            }),
            FeedOutcome::Failed(error) => {
                log::warn!("PSK Reporter not read: {error}");
                Some(QueryEvent::Failed(error))
            }
            FeedOutcome::NotDue { .. } => None,
        }
    }
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
