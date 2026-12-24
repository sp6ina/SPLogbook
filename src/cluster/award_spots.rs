// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Spoty aktywacji POTA i SOTA z publicznych API (F-08).
//!
//! Lekki poller HTTP zamienia spoty aktywatorów z `api.pota.app/spot/activator` na zwykłe
//! [`DxSpot`] z tagiem dyplomu ([`SpotAward`]), które trafiają na listę klastra i Bandmapę jak
//! spoty z Telnetu. Serwis SOTA wymaga wcześniejszej zgody na łączenie się programów, więc do
//! tego czasu program nie zna jego adresu i nie wysyła tam zapytania, także ze starym plikiem
//! ustawień; zostaje tylko czytnik odpowiedzi.
//!
//! Polityka sieciowa:
//!  * poller jest **domyślnie wyłączony** — każdą usługę włącza operator w ustawieniach spotów,
//!  * wyłącznie stałe adresy HTTPS, bez przekierowań, bez danych operatora w zapytaniu,
//!  * najwyżej jedno zapytanie na usługę co [`MIN_POLL_INTERVAL_SECS`] sekund (albo rzadziej),
//!  * limit czasu zapytania [`REQUEST_TIMEOUT_SECS`] i limit rozmiaru odpowiedzi
//!    [`MAX_RESPONSE_BYTES`]; błąd jednej usługi nie zatrzymuje drugiej ani pollera,
//!  * dane z sieci są walidowane: znak aktywatora, referencja, częstotliwość w paśmie
//!    amatorskim; tekst bez znaków sterujących i ograniczonej długości.

use crate::cluster::telnet::DxSpot;
use serde_json::Value;
use std::time::Duration;

/// Spoty aktywatorów POTA (oficjalne publiczne API).
pub const POTA_SPOTS_URL: &str = "https://api.pota.app/spot/activator";

/// Najkrótszy odstęp między zapytaniami do jednej usługi.
pub const MIN_POLL_INTERVAL_SECS: u32 = 60;
/// Najdłuższy odstęp ustawiany w konfiguracji.
pub const MAX_POLL_INTERVAL_SECS: u32 = 3600;
/// Limit czasu jednego zapytania.
pub const REQUEST_TIMEOUT_SECS: u64 = 10;
/// Największa przyjmowana odpowiedź.
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Najwięcej spotów z jednej odpowiedzi.
pub const MAX_SPOTS_PER_SOURCE: usize = 300;
/// Najdłuższy komentarz spotu.
const MAX_COMMENT_CHARS: usize = 120;

/// Program dyplomowy spotu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwardProgram {
    Pota,
    Sota,
}

impl AwardProgram {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pota => "POTA",
            Self::Sota => "SOTA",
        }
    }

    /// Źródło spotów tego programu w agregatorze spotów.
    pub const fn source(self) -> crate::cluster::aggregator::SpotSource {
        match self {
            Self::Pota => crate::cluster::aggregator::SpotSource::Pota,
            Self::Sota => crate::cluster::aggregator::SpotSource::Sota,
        }
    }
}

/// Tag dyplomu spotu: program i referencja aktywowanego parku albo szczytu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotAward {
    pub program: AwardProgram,
    pub reference: String,
}

/// Dlaczego spoty jednej usługi nie zostały pobrane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwardSpotError {
    /// Błąd połączenia lub przekroczony limit czasu (opis bez adresu z parametrami).
    Network(String),
    /// Usługa odpowiedziała kodem innym niż 2xx.
    Status(u16),
    /// Odpowiedź większa niż [`MAX_RESPONSE_BYTES`].
    TooLarge,
    /// Odpowiedź nie jest oczekiwaną listą spotów.
    Format(String),
    /// Endpoint został wycofany przez dostawcę.
    Retired(&'static str),
}

impl std::fmt::Display for AwardSpotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network(detail) => write!(f, "network error: {detail}"),
            Self::Status(code) => write!(f, "HTTP status {code}"),
            Self::TooLarge => write!(f, "response larger than {MAX_RESPONSE_BYTES} bytes"),
            Self::Format(detail) => write!(f, "unexpected response: {detail}"),
            Self::Retired(detail) => write!(f, "source retired: {detail}"),
        }
    }
}

impl std::error::Error for AwardSpotError {}

/// Usługi włączone przez operatora i odstęp odpytywania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AwardSpotConfig {
    pub pota: bool,
    pub sota: bool,
    pub interval_secs: u32,
}

impl AwardSpotConfig {
    pub const fn is_enabled(&self) -> bool {
        self.pota || self.sota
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

/// Wynik jednego odpytania usługi.
#[derive(Debug, Clone, PartialEq)]
pub enum AwardSpotEvent {
    Spots {
        program: AwardProgram,
        spots: Vec<DxSpot>,
    },
    Failed {
        program: AwardProgram,
        error: AwardSpotError,
    },
}

/// Działający poller; upuszczenie uchwytu zatrzymuje zadanie.
pub struct AwardSpotPoller {
    config: AwardSpotConfig,
    stop: tokio::sync::watch::Sender<bool>,
    events: std::sync::mpsc::Receiver<AwardSpotEvent>,
}

impl AwardSpotPoller {
    /// Uruchamia poller usług włączonych w `config` (stałe adresy HTTPS, bez
    /// przekierowań, limit czasu [`REQUEST_TIMEOUT_SECS`]).
    pub fn spawn(config: AwardSpotConfig) -> Self {
        let mut sources = Vec::new();
        if config.pota {
            sources.push((AwardProgram::Pota, POTA_SPOTS_URL.to_string()));
        }
        if config.sota {
            log::warn!("SOTA spots are off until the service gives its consent; no request made");
        }
        let client = crate::core::http::http_client_no_redirect(REQUEST_TIMEOUT_SECS);
        spawn_poller(config, sources, config.interval(), client)
    }

    /// Ustawienia, z którymi poller działa.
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
        let _ = self.stop.send(true);
    }
}

fn spawn_poller(
    config: AwardSpotConfig,
    sources: Vec<(AwardProgram, String)>,
    interval: Duration,
    client: reqwest::Client,
) -> AwardSpotPoller {
    let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
    let (tx, events) = std::sync::mpsc::channel();
    if config.sota && !sources.iter().any(|(p, _)| *p == AwardProgram::Sota) {
        let _ = tx.send(AwardSpotEvent::Failed {
            program: AwardProgram::Sota,
            error: AwardSpotError::Retired("SOTA data is off until the service gives its consent"),
        });
    }
    tokio::spawn(async move {
        loop {
            for (program, url) in &sources {
                let received_at = jiff::Timestamp::now().as_second();
                let fetched = tokio::select! {
                    _ = stop_rx.changed() => return,
                    fetched = fetch_capped(&client, url) => fetched,
                };
                let event = match fetched.and_then(|body| parse_spots(*program, &body, received_at))
                {
                    Ok(spots) => AwardSpotEvent::Spots {
                        program: *program,
                        spots,
                    },
                    Err(error) => AwardSpotEvent::Failed {
                        program: *program,
                        error,
                    },
                };
                if tx.send(event).is_err() {
                    return;
                }
            }
            tokio::select! {
                _ = stop_rx.changed() => return,
                () = tokio::time::sleep(interval) => {}
            }
        }
    });
    AwardSpotPoller {
        config,
        stop,
        events,
    }
}

/// Pobiera odpowiedź, odrzucając kod inny niż 2xx i treść większą niż
/// [`MAX_RESPONSE_BYTES`] (także bez nagłówka `Content-Length`).
async fn fetch_capped(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, AwardSpotError> {
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| AwardSpotError::Network(crate::core::http::sanitize_network_error(&e)))?;
    if !response.status().is_success() {
        return Err(AwardSpotError::Status(response.status().as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return Err(AwardSpotError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| AwardSpotError::Network(crate::core::http::sanitize_network_error(&e)))?
    {
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(AwardSpotError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn parse_spots(
    program: AwardProgram,
    body: &[u8],
    received_at: i64,
) -> Result<Vec<DxSpot>, AwardSpotError> {
    match program {
        AwardProgram::Pota => parse_pota_spots(body, received_at),
        AwardProgram::Sota => parse_sota_spots(body, received_at),
    }
}

fn spot_list(body: &[u8]) -> Result<Vec<Value>, AwardSpotError> {
    match serde_json::from_slice::<Value>(body)
        .map_err(|e| AwardSpotError::Format(e.to_string()))?
    {
        Value::Array(items) => Ok(items),
        _ => Err(AwardSpotError::Format("expected a JSON array".to_string())),
    }
}

/// Pole tekstowe (tekst albo liczba), przycięte; `None`, gdy brak albo puste.
fn text(item: &Value, field: &str) -> Option<String> {
    let raw = match item.get(field)? {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!raw.is_empty()).then_some(raw)
}

/// Liczba z pola tekstowego albo liczbowego (np. `"14062"` lub `14062.0`).
fn number(item: &Value, field: &str) -> Option<f64> {
    let value = match item.get(field)? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Znak stacji: wielkie litery, cyfry i `/`, 3–20 znaków, co najmniej jedna cyfra.
fn callsign(raw: &str) -> Option<String> {
    let call = raw.trim().to_ascii_uppercase();
    let valid = (3..=20).contains(&call.len())
        && call.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        && call.chars().any(|c| c.is_ascii_digit())
        && call.chars().any(|c| c.is_ascii_alphabetic());
    valid.then_some(call)
}

/// Zgłaszający: bez znaków sterujących i separatorów, najwyżej 20 znaków.
fn spotter(raw: Option<String>) -> String {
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
fn comment(parts: &[Option<String>]) -> String {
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

fn award_spot(
    program: AwardProgram,
    reference: String,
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
        award: Some(SpotAward { program, reference }),
        rbn: None,
    })
}

/// Spoty aktywatorów z `api.pota.app/spot/activator` (częstotliwość w kHz).
pub fn parse_pota_spots(body: &[u8], received_at: i64) -> Result<Vec<DxSpot>, AwardSpotError> {
    let spots = spot_list(body)?
        .iter()
        .filter_map(|item| {
            let dx_call = callsign(&text(item, "activator")?)?;
            let reference = pota_reference(&text(item, "reference")?)?;
            let frequency_khz = number(item, "frequency")?;
            let mode = text(item, "mode");
            let source = text(item, "source").unwrap_or_default();
            let mut spot = award_spot(
                AwardProgram::Pota,
                reference.clone(),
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
                time_hhmm(text(item, "spotTime")),
                received_at,
            )?;
            spot.is_skimmer = source.eq_ignore_ascii_case("RBN");
            Some(spot)
        })
        .take(MAX_SPOTS_PER_SOURCE)
        .collect();
    Ok(spots)
}

/// Spoty SOTAwatch z `api2.sota.org.uk/api/spots` (częstotliwość w MHz).
pub fn parse_sota_spots(body: &[u8], received_at: i64) -> Result<Vec<DxSpot>, AwardSpotError> {
    if String::from_utf8_lossy(body)
        .to_ascii_uppercase()
        .contains("DEPRECATED")
    {
        return Err(AwardSpotError::Retired(
            "SOTA spot endpoint has been retired by the provider",
        ));
    }
    let spots = spot_list(body)?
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
                reference.clone(),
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
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const POTA_FIXTURE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/award_spots/pota_activator.json"
    ));
    const SOTA_FIXTURE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/award_spots/sota_spots.json"
    ));
    const NOW: i64 = 1_800_000_000;

    #[test]
    fn pota_fixture_maps_to_tagged_dx_spots_and_drops_invalid_entries() {
        let spots = parse_pota_spots(POTA_FIXTURE.as_bytes(), NOW).unwrap();
        let calls: Vec<&str> = spots.iter().map(|s| s.dx_call.as_str()).collect();
        // Poza pasmem (16 MHz), zły znak i zła referencja są odrzucone.
        assert_eq!(calls, ["K0TST", "VE9TST", "SP9TST/P"]);

        let first = &spots[0];
        assert_eq!(first.frequency_khz, 14_062.0);
        assert_eq!(first.band, "20m");
        assert_eq!(first.spotter, "N0TST");
        assert_eq!(first.time_utc, "1421");
        assert_eq!(first.received_at, NOW);
        assert!(!first.is_ft8 && !first.is_skimmer);
        assert_eq!(
            first.award,
            Some(SpotAward {
                program: AwardProgram::Pota,
                reference: "US-0001".to_string()
            })
        );
        assert_eq!(
            first.comment,
            "POTA US-0001 CW Synthetic Test Park QRP 5W tnx"
        );

        // Częstotliwość z ułamkiem kHz, 40 m do 7,3 MHz (Region 2).
        assert_eq!(spots[1].frequency_khz, 7_255.5);
        assert_eq!(spots[1].band, "40m");
        // Częstotliwość jako liczba, FT8 ze skimmera RBN.
        assert_eq!(spots[2].frequency_khz, 14_074.0);
        assert!(spots[2].is_ft8 && spots[2].is_skimmer);
        assert_eq!(spots[2].award.as_ref().unwrap().reference, "PL-0003");
        // Komentarz wskazuje program i referencję także dla filtrów klastra.
        for spot in &spots {
            assert!(spot.comment.starts_with("POTA "), "{}", spot.comment);
            assert!(spot.coords.is_none());
        }
    }

    #[test]
    fn sota_fixture_maps_summit_references_and_mhz_frequencies() {
        let spots = parse_sota_spots(SOTA_FIXTURE.as_bytes(), NOW).unwrap();
        assert_eq!(spots.len(), 2, "the spot without a frequency is dropped");
        let first = &spots[0];
        assert_eq!(first.dx_call, "W7TST/P");
        assert_eq!(first.frequency_khz, 14_062.0);
        assert_eq!(first.band, "20m");
        assert_eq!(first.time_utc, "1305");
        assert_eq!(
            first.award,
            Some(SpotAward {
                program: AwardProgram::Sota,
                reference: "W7O/CN-001".to_string()
            })
        );
        assert_eq!(first.comment, "SOTA W7O/CN-001 CW QRV now, 2 S2S welcome");
        assert_eq!(spots[1].band, "2m");
        assert_eq!(spots[1].frequency_khz, 145_500.0);
        assert_eq!(spots[1].award.as_ref().unwrap().reference, "SP/BZ-001");
    }

    #[test]
    fn malformed_responses_are_errors_not_spots() {
        assert!(matches!(
            parse_pota_spots(b"<html>maintenance</html>", NOW),
            Err(AwardSpotError::Format(_))
        ));
        assert!(matches!(
            parse_sota_spots(br#"{"error":"busy"}"#, NOW),
            Err(AwardSpotError::Format(_))
        ));
        assert_eq!(parse_pota_spots(b"[]", NOW), Ok(Vec::new()));
        // Pola innego typu albo puste nie dają spotu, ale nie psują listy.
        let mixed = br#"[{"activator":42,"reference":"US-0001","frequency":"14062"},
            {"activator":"K0TST","reference":"US-0001","frequency":"abc"},
            {"activator":"K0TST","reference":"US-0001","frequency":"14062","comments":"a\u0007b\nc"}]"#;
        let spots = parse_pota_spots(mixed, NOW).unwrap();
        assert_eq!(spots.len(), 1);
        assert_eq!(spots[0].comment, "POTA US-0001 a b c");
        // Długi komentarz jest przycinany.
        let long = format!(
            r#"[{{"activator":"K0TST","reference":"US-0001","frequency":"14062","comments":"{}"}}]"#,
            "x".repeat(500)
        );
        let spots = parse_pota_spots(long.as_bytes(), NOW).unwrap();
        assert_eq!(spots[0].comment.chars().count(), MAX_COMMENT_CHARS);
    }

    #[test]
    fn validators_accept_real_reference_shapes_only() {
        assert_eq!(pota_reference(" us-1234 "), Some("US-1234".to_string()));
        assert_eq!(pota_reference("K-12345"), Some("K-12345".to_string()));
        for bad in [
            "US1234",
            "US-12",
            "US-123456",
            "-1234",
            "12-1234",
            "US-12a4",
        ] {
            assert_eq!(pota_reference(bad), None, "{bad}");
        }
        assert_eq!(
            sota_reference("vk3", "vc-001"),
            Some("VK3/VC-001".to_string())
        );
        assert_eq!(sota_reference("SP", "BZ-01"), None);
        assert_eq!(sota_reference("SP", "BZ001"), None);
        assert_eq!(callsign("sp9tst/p"), Some("SP9TST/P".to_string()));
        for bad in ["AB", "ABCDEF", "123456", "SP9 TST", "SP9TST;X"] {
            assert_eq!(callsign(bad), None, "{bad}");
        }
        assert_eq!(time_hhmm(Some("2026-11-29T07:05:00Z".into())), "0705");
        assert_eq!(time_hhmm(Some("garbage".into())), "");
    }

    #[test]
    fn the_poll_interval_is_never_shorter_than_a_minute() {
        let config = |interval_secs| AwardSpotConfig {
            pota: true,
            sota: false,
            interval_secs,
        };
        assert_eq!(config(0).interval(), Duration::from_secs(60));
        assert_eq!(config(59).interval(), Duration::from_secs(60));
        assert_eq!(config(120).interval(), Duration::from_secs(120));
        assert_eq!(config(u32::MAX).interval(), Duration::from_secs(3600));
        assert!(config(60).is_enabled());
        let off = AwardSpotConfig {
            pota: false,
            sota: false,
            interval_secs: 60,
        };
        assert!(!off.is_enabled());
        assert!(POTA_SPOTS_URL.starts_with("https://api.pota.app/"));
    }

    /// Serwer HTTP w pamięci: `/pota` i `/sota` zwracają fixture'y, `/slow` nie odpowiada,
    /// `/huge` deklaruje odpowiedź ponad limit. Liczy zapytania do każdej ścieżki.
    async fn fixture_server() -> (u16, Arc<[AtomicUsize; 4]>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits: Arc<[AtomicUsize; 4]> = Arc::new(Default::default());
        let counter = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let counter = counter.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let line = String::from_utf8_lossy(&request).to_string();
                    let (slot, body): (usize, Option<&str>) = if line.starts_with("GET /pota ") {
                        (0, Some(POTA_FIXTURE))
                    } else if line.starts_with("GET /sota ") {
                        (1, Some(SOTA_FIXTURE))
                    } else if line.starts_with("GET /slow ") {
                        (2, None)
                    } else {
                        (3, None)
                    };
                    counter[slot].fetch_add(1, Ordering::SeqCst);
                    let reply = match (slot, body) {
                        (_, Some(body)) => format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        ),
                        (2, None) => {
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            return;
                        }
                        _ => format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n[",
                            MAX_RESPONSE_BYTES + 1
                        ),
                    };
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (port, hits)
    }

    async fn wait_events(poller: &AwardSpotPoller, count: usize) -> Vec<AwardSpotEvent> {
        let mut events = Vec::new();
        for _ in 0..400 {
            events.extend(poller.drain());
            if events.len() >= count {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("got {} of {count} poller events: {events:?}", events.len());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn poller_fetches_both_services_repeats_after_the_interval_and_stops_on_drop() {
        let (port, hits) = fixture_server().await;
        let base = format!("http://127.0.0.1:{port}");
        let config = AwardSpotConfig {
            pota: true,
            sota: true,
            interval_secs: 60,
        };
        let poller = spawn_poller(
            config,
            vec![
                (AwardProgram::Pota, format!("{base}/pota")),
                (AwardProgram::Sota, format!("{base}/sota")),
            ],
            Duration::from_millis(200),
            crate::core::http::http_client_with_timeout_millis(2000),
        );
        assert_eq!(poller.config(), config);
        let events = wait_events(&poller, 4).await;
        let counts: Vec<(AwardProgram, usize)> = events
            .iter()
            .map(|event| match event {
                AwardSpotEvent::Spots { program, spots } => (*program, spots.len()),
                AwardSpotEvent::Failed { program, error } => panic!("{program:?}: {error}"),
            })
            .collect();
        assert_eq!(
            counts,
            [
                (AwardProgram::Pota, 3),
                (AwardProgram::Sota, 2),
                (AwardProgram::Pota, 3),
                (AwardProgram::Sota, 2)
            ]
        );
        drop(poller);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let stopped_at = hits[0].load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(
            hits[0].load(Ordering::SeqCst),
            stopped_at,
            "no request after the poller was dropped"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_or_oversized_service_fails_without_blocking_the_other() {
        let (port, _hits) = fixture_server().await;
        let base = format!("http://127.0.0.1:{port}");
        let poller = spawn_poller(
            AwardSpotConfig {
                pota: true,
                sota: true,
                interval_secs: 60,
            },
            vec![
                (AwardProgram::Pota, format!("{base}/slow")),
                (AwardProgram::Sota, format!("{base}/huge")),
                (AwardProgram::Pota, format!("{base}/pota")),
            ],
            Duration::from_secs(60),
            crate::core::http::http_client_with_timeout_millis(300),
        );
        let events = wait_events(&poller, 3).await;
        assert!(matches!(
            &events[0],
            AwardSpotEvent::Failed {
                program: AwardProgram::Pota,
                error: AwardSpotError::Network(_)
            }
        ));
        assert_eq!(
            events[1],
            AwardSpotEvent::Failed {
                program: AwardProgram::Sota,
                error: AwardSpotError::TooLarge
            }
        );
        assert!(matches!(
            &events[2],
            AwardSpotEvent::Spots { program: AwardProgram::Pota, spots } if spots.len() == 3
        ));
    }

    #[test]
    fn deprecated_sota_endpoint_is_an_explicit_retired_error() {
        let error = parse_sota_spots(br#"{"status":"DEPRECATED"}"#, NOW)
            .expect_err("retired endpoint must not become an empty list");
        assert!(matches!(error, AwardSpotError::Retired(_)));
    }

    #[tokio::test]
    async fn spawn_with_sota_enabled_emits_retired_event_for_ui() {
        let poller = AwardSpotPoller::spawn(AwardSpotConfig {
            pota: false,
            sota: true,
            interval_secs: 60,
        });
        let events = poller.drain();
        assert!(matches!(
            events.as_slice(),
            [AwardSpotEvent::Failed {
                program: AwardProgram::Sota,
                error: AwardSpotError::Retired(_)
            }]
        ));
    }
}
