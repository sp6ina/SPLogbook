// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Spoty aktywacji POTA i WWFF z publicznych plików (F-08, `v1.6.0` #3).
//!
//! Zadanie w tle zamienia spoty aktywatorów na zwykłe [`DxSpot`] z referencją programu
//! ([`SpotAwards`]), które trafiają na listę klastra i Bandmapę jak spoty z Telnetu. Serwis SOTA
//! wymaga wcześniejszej zgody na łączenie się programów, więc do tego czasu program nie zna jego
//! adresu i nie wysyła tam zapytania, także ze starym plikiem ustawień; zostaje tylko czytnik
//! odpowiedzi.
//!
//! Polityka sieciowa:
//!  * źródła są **domyślnie wyłączone** — każde włącza operator w ustawieniach spotów,
//!  * wyłącznie stałe adresy HTTPS, bez przekierowań, bez danych operatora w zapytaniu,
//!  * odstępów, przerw po błędach i limitów pilnuje wspólny ogranicznik ([`crate::core::feed`]),
//!    także po ponownym uruchomieniu programu,
//!  * błąd jednej usługi nie zatrzymuje drugiej,
//!  * dane z sieci są walidowane: znak aktywatora, referencja, częstotliwość w paśmie
//!    amatorskim; tekst bez znaków sterujących i ograniczonej długości.

use crate::cluster::spot_awards::SpotAwards;
use crate::cluster::telnet::DxSpot;
use crate::cluster::wwff::{self, Agenda};
use crate::core::feed::{FeedError, FeedFetcher, FeedOutcome, FeedRequest, FeedSpec, Parsed};
use crate::core::i18n::{Msg, key};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Spoty aktywatorów POTA (oficjalne publiczne API).
pub const POTA_SPOTS_URL: &str = "https://api.pota.app/spot/activator";

/// Najkrótszy odstęp między zapytaniami do jednej usługi.
pub const MIN_POLL_INTERVAL_SECS: u32 = 60;
/// Najdłuższy odstęp ustawiany w konfiguracji.
pub const MAX_POLL_INTERVAL_SECS: u32 = 3600;
/// Odstęp pobierania zapowiedzi WWFF.
pub const AGENDA_INTERVAL_SECS: u64 = 15 * 60;
/// Największa przyjmowana odpowiedź.
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Najwięcej spotów z jednej odpowiedzi.
pub const MAX_SPOTS_PER_SOURCE: usize = 300;
/// Najdłuższy komentarz spotu.
const MAX_COMMENT_CHARS: usize = 120;
/// Najdłuższy sen zadania: po uśpieniu komputera zegar programu stoi, więc sprawdza częściej.
const MAX_SLEEP_SECS: u64 = 60;

/// Program dyplomowy spotu.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AwardProgram {
    Pota,
    Sota,
    Wwff,
}

impl AwardProgram {
    pub const ALL: [Self; 3] = [Self::Pota, Self::Sota, Self::Wwff];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pota => "POTA",
            Self::Sota => "SOTA",
            Self::Wwff => "WWFF",
        }
    }

    /// Źródło spotów tego programu w agregatorze spotów.
    pub const fn source(self) -> crate::cluster::aggregator::SpotSource {
        match self {
            Self::Pota => crate::cluster::aggregator::SpotSource::Pota,
            Self::Sota => crate::cluster::aggregator::SpotSource::Sota,
            Self::Wwff => crate::cluster::aggregator::SpotSource::Wwff,
        }
    }
}

/// Dlaczego danych jednej usługi nie ma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwardSpotError {
    Feed(FeedError),
    /// Usługa jest wyłączona w programie albo wycofana przez dostawcę.
    Retired,
}

impl AwardSpotError {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::Feed(error) => error.msg(),
            Self::Retired => Msg::new(key::CLUSTER_AWARD_SOTA_RETIRED),
        }
    }
}

impl From<FeedError> for AwardSpotError {
    fn from(error: FeedError) -> Self {
        Self::Feed(error)
    }
}

impl std::fmt::Display for AwardSpotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Feed(error) => error.fmt(f),
            Self::Retired => write!(f, "source off until the service gives its consent"),
        }
    }
}

impl std::error::Error for AwardSpotError {}

/// Usługi włączone przez operatora i odstęp odpytywania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AwardSpotConfig {
    pub pota: bool,
    pub sota: bool,
    /// Spoty i zapowiedzi WWFF.
    pub wwff: bool,
    pub interval_secs: u32,
}

impl AwardSpotConfig {
    pub const fn is_enabled(&self) -> bool {
        self.pota || self.sota || self.wwff
    }

    /// Odstęp między zapytaniami do jednej usługi, nigdy krótszy niż
    /// [`MIN_POLL_INTERVAL_SECS`].
    pub fn interval(&self) -> Duration {
        let secs = self
            .interval_secs
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        Duration::from_secs(u64::from(secs))
    }
}

/// Plik pobierany w tle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AwardFeed {
    PotaSpots,
    WwffSpots,
    WwffAgendas,
}

impl AwardFeed {
    pub const ALL: [Self; 3] = [Self::PotaSpots, Self::WwffSpots, Self::WwffAgendas];

    pub const fn program(self) -> AwardProgram {
        match self {
            Self::PotaSpots => AwardProgram::Pota,
            Self::WwffSpots | Self::WwffAgendas => AwardProgram::Wwff,
        }
    }

    pub const fn url(self) -> &'static str {
        match self {
            Self::PotaSpots => POTA_SPOTS_URL,
            Self::WwffSpots => wwff::WWFF_SPOTS_URL,
            Self::WwffAgendas => wwff::WWFF_AGENDAS_URL,
        }
    }

    pub const fn spec(self) -> FeedSpec {
        const fn spec(
            id: &'static str,
            service: &'static str,
            min_interval_secs: u64,
            jitter_secs: u64,
        ) -> FeedSpec {
            FeedSpec {
                id,
                service,
                min_interval_secs,
                jitter_secs,
                max_backoff_secs: 3600,
            }
        }
        const SPOTS: u64 = MIN_POLL_INTERVAL_SECS as u64;
        match self {
            Self::PotaSpots => spec("pota_spots", "pota", SPOTS, 10),
            Self::WwffSpots => spec("wwff_spots", "wwff", SPOTS, 10),
            Self::WwffAgendas => spec("wwff_agendas", "wwff", AGENDA_INTERVAL_SECS, 60),
        }
    }

    /// Odstęp z ustawień; zapowiedzi mają własny, stały.
    pub fn interval_secs(self, config: AwardSpotConfig) -> u64 {
        match self {
            Self::PotaSpots | Self::WwffSpots => config.interval().as_secs(),
            Self::WwffAgendas => AGENDA_INTERVAL_SECS,
        }
    }

    const fn is_enabled(self, config: AwardSpotConfig) -> bool {
        match self {
            Self::PotaSpots => config.pota,
            Self::WwffSpots | Self::WwffAgendas => config.wwff,
        }
    }
}

/// Wynik jednego zapytania.
#[derive(Debug, Clone, PartialEq)]
pub enum AwardSpotEvent {
    Spots {
        program: AwardProgram,
        spots: Vec<DxSpot>,
    },
    /// Zapowiedzi WWFF: z serwisu albo, zaraz po uruchomieniu, z kopii na dysku.
    Agendas(Vec<Agenda>),
    /// Usługa odpowiedziała, ale nic się nie zmieniło.
    Unchanged(AwardProgram),
    Failed {
        program: AwardProgram,
        error: AwardSpotError,
    },
}

/// Działające zadanie; upuszczenie uchwytu je zatrzymuje.
pub struct AwardSpotPoller {
    config: AwardSpotConfig,
    task: tokio::task::JoinHandle<()>,
    events: std::sync::mpsc::Receiver<AwardSpotEvent>,
}

impl AwardSpotPoller {
    /// Uruchamia pobieranie z usług włączonych w `config`; `fetcher` zapisuje kopie odpowiedzi
    /// (zapowiedzi), a `wake` odświeża ekran.
    pub fn spawn(
        config: AwardSpotConfig,
        fetcher: FeedFetcher,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        Self::spawn_from(config, |feed| feed.url().to_string(), fetcher, wake)
    }

    fn spawn_from(
        config: AwardSpotConfig,
        url: impl Fn(AwardFeed) -> String,
        fetcher: FeedFetcher,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, events) = std::sync::mpsc::channel();
        if config.sota {
            log::warn!("SOTA spots are off until the service gives its consent; no request made");
            let _ = tx.send(AwardSpotEvent::Failed {
                program: AwardProgram::Sota,
                error: AwardSpotError::Retired,
            });
        }
        let feeds: Vec<(AwardFeed, String)> = AwardFeed::ALL
            .into_iter()
            .filter(|feed| feed.is_enabled(config))
            .map(|feed| (feed, url(feed)))
            .collect();
        let task = tokio::spawn(async move {
            if feeds.is_empty() {
                return;
            }
            let mut worker = Worker {
                config,
                fetcher,
                shown: HashMap::new(),
            };
            if config.wwff
                && let Some(agendas) = worker.cached_agendas()
            {
                let _ = tx.send(AwardSpotEvent::Agendas(agendas));
                wake();
            }
            loop {
                let mut wait = MAX_SLEEP_SECS;
                for (feed, url) in &feeds {
                    if let Some(event) = worker.fetch(*feed, url).await {
                        if tx.send(event).is_err() {
                            return;
                        }
                        wake();
                    }
                    wait = wait.min(worker.wait_secs(*feed));
                }
                tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
            }
        });
        Self {
            config,
            task,
            events,
        }
    }

    /// Ustawienia, z którymi zadanie działa.
    pub fn config(&self) -> AwardSpotConfig {
        self.config
    }

    /// Wyniki zebrane od ostatniego wywołania.
    pub fn drain(&self) -> Vec<AwardSpotEvent> {
        self.events.try_iter().collect()
    }
}

impl Drop for AwardSpotPoller {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Spot, który jest już na liście: znak, referencja, częstotliwość (Hz) i czas zgłoszenia.
type ShownSpot = (String, String, u64, i64);

struct Worker {
    config: AwardSpotConfig,
    fetcher: FeedFetcher,
    /// Spoty z poprzedniej odpowiedzi każdej usługi.
    shown: HashMap<AwardFeed, HashSet<ShownSpot>>,
}

impl Worker {
    fn cached_agendas(&self) -> Option<Vec<Agenda>> {
        let spec = AwardFeed::WwffAgendas.spec();
        let parsed = self
            .fetcher
            .cached(&spec, MAX_RESPONSE_BYTES, wwff::parse_agendas)?;
        Some(parsed.value)
    }

    fn wait_secs(&self, feed: AwardFeed) -> u64 {
        let interval = feed.interval_secs(self.config);
        let now = self.fetcher.clock.now();
        let status = self.fetcher.gate.status(&feed.spec(), interval, now);
        status.wait_secs
    }

    /// Pyta usługę, jeżeli już wolno; `None`, gdy zapytanie nie wyszło.
    async fn fetch(&mut self, feed: AwardFeed, url: &str) -> Option<AwardSpotEvent> {
        let program = feed.program();
        let spec = feed.spec();
        let request = FeedRequest {
            spec: &spec,
            interval_secs: feed.interval_secs(self.config),
            url,
            accept: "application/json",
            limit: MAX_RESPONSE_BYTES,
            keep_copy: feed == AwardFeed::WwffAgendas,
        };
        let received_at = self.fetcher.clock.now().unix;
        let outcome = self
            .fetcher
            .fetch(&request, |body| match feed {
                AwardFeed::PotaSpots => Ok(counted(
                    program,
                    parse_pota_spots(body, received_at)?,
                    |spots| AwardSpotEvent::Spots { program, spots },
                )),
                AwardFeed::WwffSpots => Ok(counted(
                    program,
                    wwff::parse_spots(body, received_at)?,
                    |spots| AwardSpotEvent::Spots { program, spots },
                )),
                AwardFeed::WwffAgendas => Ok(counted(
                    program,
                    wwff::parse_agendas(body)?,
                    AwardSpotEvent::Agendas,
                )),
            })
            .await;
        Some(match outcome {
            FeedOutcome::NotDue { .. } => return None,
            // Błąd zapowiedzi nie zasłania stanu spotów tego samego serwisu.
            FeedOutcome::Failed(error) if feed == AwardFeed::WwffAgendas => {
                log::warn!("WWFF agendas not read: {error}");
                return None;
            }
            FeedOutcome::Unchanged if feed == AwardFeed::WwffAgendas => return None,
            FeedOutcome::Unchanged => AwardSpotEvent::Unchanged(program),
            FeedOutcome::Fresh(AwardSpotEvent::Spots { spots, .. }) => AwardSpotEvent::Spots {
                program,
                spots: self.new_spots(feed, spots),
            },
            FeedOutcome::Fresh(event) => event,
            FeedOutcome::Failed(error) => AwardSpotEvent::Failed {
                program,
                error: error.into(),
            },
        })
    }

    /// Spoty, których nie było w poprzedniej odpowiedzi. WWFF trzyma je przez wiele godzin, a POTA
    /// przez pół godziny, więc bez tego wracałyby na listę po każdym zapytaniu. Najnowszy jest
    /// ostatni, bo lista klastra stawia na początku ostatnio dodany.
    fn new_spots(&mut self, feed: AwardFeed, mut spots: Vec<DxSpot>) -> Vec<DxSpot> {
        let of = |spot: &DxSpot| {
            let reference = spot.awards.iter().next().map(|a| a.reference.clone());
            let hz = (spot.frequency_khz * 1000.0).round() as u64;
            let reference = reference.unwrap_or_default();
            (spot.dx_call.clone(), reference, hz, spot.received_at)
        };
        let now: HashSet<ShownSpot> = spots.iter().map(of).collect();
        let shown = self.shown.entry(feed).or_default();
        spots.retain(|spot| !shown.contains(&of(spot)));
        spots.sort_by_key(|spot| spot.received_at);
        *shown = now;
        spots
    }
}

fn counted<T>(
    program: AwardProgram,
    parsed: Parsed<T>,
    event: impl FnOnce(T) -> AwardSpotEvent,
) -> AwardSpotEvent {
    if parsed.skipped > 0 {
        let label = program.label();
        log::warn!("{label}: {} unreadable entries skipped", parsed.skipped);
    }
    event(parsed.value)
}

/// Lista JSON; każdy inny kształt to nieznany format, a nie brak danych.
pub(super) fn json_list(body: &[u8]) -> Result<Vec<Value>, FeedError> {
    match serde_json::from_slice(body) {
        Ok(Value::Array(items)) => Ok(items),
        _ => Err(FeedError::Format),
    }
}

/// Pole tekstowe (tekst albo liczba), przycięte; `None`, gdy brak albo puste.
pub(super) fn text(item: &Value, field: &str) -> Option<String> {
    let raw = match item.get(field)? {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!raw.is_empty()).then_some(raw)
}

/// Liczba z pola tekstowego albo liczbowego (np. `"14062"` lub `14062.0`).
pub(super) fn number(item: &Value, field: &str) -> Option<f64> {
    let value = match item.get(field)? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Znak stacji: wielkie litery, cyfry i `/`, 3–20 znaków, co najmniej jedna cyfra.
pub(super) fn callsign(raw: &str) -> Option<String> {
    let call = raw.trim().to_ascii_uppercase();
    let valid = (3..=20).contains(&call.len())
        && call.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        && call.chars().any(|c| c.is_ascii_digit())
        && call.chars().any(|c| c.is_ascii_alphabetic());
    valid.then_some(call)
}

/// Zgłaszający: bez znaków sterujących i separatorów, najwyżej 20 znaków.
pub(super) fn spotter(raw: Option<String>) -> String {
    raw.unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '#'))
        .take(20)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Referencja POTA: 1–4 znaki programu krajowego, `-`, 4–5 cyfr (np. `US-1234`).
fn pota_reference(raw: &str) -> Option<String> {
    let reference = raw.trim().to_ascii_uppercase();
    let (prefix, number) = reference.split_once('-')?;
    let valid = (1..=4).contains(&prefix.len())
        && prefix.chars().all(|c| c.is_ascii_alphanumeric())
        && prefix.chars().any(|c| c.is_ascii_alphabetic())
        && (4..=5).contains(&number.len())
        && number.chars().all(|c| c.is_ascii_digit());
    valid.then_some(reference)
}

/// Referencja SOTA: asocjacja (1–4 znaki), `/`, region (2 znaki), `-`, 3 cyfry.
fn sota_reference(association: &str, summit: &str) -> Option<String> {
    let association = association.trim().to_ascii_uppercase();
    let summit = summit.trim().to_ascii_uppercase();
    let (region, number) = summit.split_once('-')?;
    let valid = (1..=4).contains(&association.len())
        && association.chars().all(|c| c.is_ascii_alphanumeric())
        && region.len() == 2
        && region.chars().all(|c| c.is_ascii_alphanumeric())
        && number.len() == 3
        && number.chars().all(|c| c.is_ascii_digit());
    valid.then(|| format!("{association}/{summit}"))
}

/// O tyle zegar serwisu może wyprzedzać zegar komputera.
pub(super) const CLOCK_SKEW_SECS: i64 = 600;

/// Czas UTC z zapisu ISO 8601 bez strefy albo ze strefą.
fn utc_seconds(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    if let Ok(at) = raw.parse::<jiff::Timestamp>() {
        return Some(at.as_second());
    }
    let at: jiff::civil::DateTime = raw.parse().ok()?;
    Some(jiff::tz::TimeZone::UTC.to_timestamp(at).ok()?.as_second())
}

/// Godzina spotu `HHMM` z czasu ISO 8601 (`2026-11-29T14:21:05` → `1421`).
fn time_hhmm(raw: Option<String>) -> String {
    raw.and_then(|t| {
        let time = t.split_once('T')?.1;
        let digits: String = time.chars().filter(char::is_ascii_digit).take(4).collect();
        (digits.len() == 4).then_some(digits)
    })
    .unwrap_or_default()
}

/// Komentarz spotu: części oddzielone spacją, bez znaków sterujących, ograniczona długość.
pub(super) fn comment(parts: &[Option<String>]) -> String {
    let joined = parts
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    joined
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_COMMENT_CHARS)
        .collect()
}

pub(super) fn award_spot(
    program: AwardProgram,
    reference: &str,
    dx_call: String,
    frequency_khz: f64,
    mode: Option<&str>,
    spotter: String,
    comment: String,
    time_utc: String,
    received_at: i64,
) -> Option<DxSpot> {
    let band = crate::core::bandplan::freq_khz_to_band(frequency_khz)?;
    let mode = mode.unwrap_or_default().to_ascii_uppercase();
    Some(DxSpot {
        is_ft8: matches!(mode.as_str(), "FT8" | "FT4"),
        is_skimmer: false,
        spotter,
        frequency_khz,
        dx_call,
        comment,
        time_utc,
        band: band.to_string(),
        received_at,
        coords: None,
        origin: crate::cluster::aggregator::SpotOrigin::new(program.source()),
        awards: SpotAwards::one(program, reference, received_at),
        rbn: None,
    })
}

/// Spoty aktywatorów z `api.pota.app/spot/activator` (częstotliwość w kHz).
pub fn parse_pota_spots(body: &[u8], received_at: i64) -> Result<Parsed<Vec<DxSpot>>, FeedError> {
    let items = json_list(body)?;
    let spots: Vec<DxSpot> = items
        .iter()
        .filter_map(|item| {
            let dx_call = callsign(&text(item, "activator")?)?;
            let reference = pota_reference(&text(item, "reference")?)?;
            let frequency_khz = number(item, "frequency")?;
            let mode = text(item, "mode");
            let source = text(item, "source").unwrap_or_default();
            let spot_time = text(item, "spotTime");
            let spotted_at = spot_time.as_deref().and_then(utc_seconds);
            let spotted_at = spotted_at.unwrap_or(received_at);
            if spotted_at > received_at + CLOCK_SKEW_SECS {
                return None;
            }
            let mut spot = award_spot(
                AwardProgram::Pota,
                &reference,
                dx_call,
                frequency_khz,
                mode.as_deref(),
                spotter(text(item, "spotter")),
                comment(&[
                    Some(format!("POTA {reference}")),
                    mode.clone(),
                    text(item, "name"),
                    text(item, "comments"),
                ]),
                time_hhmm(spot_time),
                spotted_at.min(received_at),
            )?;
            spot.is_skimmer = source.eq_ignore_ascii_case("RBN");
            Some(spot)
        })
        .take(MAX_SPOTS_PER_SOURCE)
        .collect();
    Ok(Parsed {
        skipped: items.len() - spots.len(),
        value: spots,
    })
}

/// Spoty SOTAwatch z `api2.sota.org.uk/api/spots` (częstotliwość w MHz).
pub fn parse_sota_spots(body: &[u8], received_at: i64) -> Result<Vec<DxSpot>, AwardSpotError> {
    if String::from_utf8_lossy(body)
        .to_ascii_uppercase()
        .contains("DEPRECATED")
    {
        return Err(AwardSpotError::Retired);
    }
    let spots = json_list(body)?
        .iter()
        .filter_map(|item| {
            let dx_call = callsign(&text(item, "activatorCallsign")?)?;
            let reference =
                sota_reference(&text(item, "associationCode")?, &text(item, "summitCode")?)?;
            let frequency_khz = number(item, "frequency")? * 1000.0;
            let mode = text(item, "mode");
            let spotter_call = spotter(text(item, "callsign"));
            let mut spot = award_spot(
                AwardProgram::Sota,
                &reference,
                dx_call,
                frequency_khz,
                mode.as_deref(),
                spotter_call.clone(),
                comment(&[
                    Some(format!("SOTA {reference}")),
                    mode.as_ref().map(|m| m.to_ascii_uppercase()),
                    text(item, "comments"),
                ]),
                time_hhmm(text(item, "timeStamp")),
                received_at,
            )?;
            spot.is_skimmer = spotter_call == "RBNHOLE";
            Some(spot)
        })
        .take(MAX_SPOTS_PER_SOURCE)
        .collect();
    Ok(spots)
}

#[cfg(test)]
#[path = "award_spots_tests.rs"]
mod tests;
