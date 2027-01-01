// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use axum::{
    Json, Router,
    extract::rejection::{JsonRejection, StringRejection},
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use crate::cat::hamlib::RigState;
use crate::cat::rig::RigCommand;
use crate::cat::routing::RigId;
use crate::cat::runtime::CatRuntime;
use crate::cat::tx_arbiter::TxArbiterState;
use crate::cluster::telnet::DxSpot;
use crate::core::adif::{self, ADIF_VERSION};
use crate::core::awards::{AwardsEngine, QsoAwardStatus};
use crate::core::clubs::{ClubAffiliation, ClubRegistry};
use crate::core::database::journal_stream::JournalCalls;
use crate::core::database::{
    AdvancedQsoFilter, DbError, DbHandle, Journal, LogDatabase, QsoCursor, QsoPageStart,
};
use crate::core::events::{AppEvent, EventBus};
use crate::core::i18n::Language;
use crate::core::ingest::{ImportOptions, IngestError, QsoIngestor, QsoOrigin};
use crate::core::prefix::PrefixMatcher;
use crate::core::qso::QsoRecord;
use crate::core::scp::ScpEngine;
use std::time::Duration;

/// Ogranicza opcjonalną wartość `limit`/`offset` do przedziału `[0, max]`,
/// aby zapytanie typu `limit=1_000_000` nie wymuszało nadmiernego transferu.
fn clamp_usize(value: Option<usize>, default: usize, max: usize) -> usize {
    value.unwrap_or(default).min(max)
}

const MAX_QSO_LIMIT: usize = 1000;
const MAX_QSO_OFFSET: usize = 500_000;
const MAX_SPOT_LIMIT: usize = 200;

#[derive(Clone)]
pub struct ApiState {
    /// Uchwyt bazy dziennika (`v1.5.0` #3): odczyty z puli, zapisy przez wątek-pisarz.
    pub db: DbHandle,
    pub callsign: String,
    pub start_time: Instant,
    pub cluster_spots: Arc<Mutex<Vec<DxSpot>>>,
    /// Centralna magistrala zdarzeń do przesyłania na żywo przez WebSocket.
    pub events: EventBus,
    pub api_key: String,
    pub prefix_matcher: Arc<PrefixMatcher>,
    pub rig_state: Arc<RwLock<RigState>>,
    pub awards_engine: Arc<Mutex<AwardsEngine>>,
    pub scp_engine: Arc<Mutex<ScpEngine>>,
    /// Flaga informująca główną pętlę GUI o zmianie zawartości bazy przez REST API.
    pub reload_flag: Arc<AtomicBool>,
    pub ingestor: QsoIngestor,
    /// Wspólny slot runtime CAT (H-03): każde żądanie trafia do bieżącego runtime GUI.
    pub cat_runtime: Option<crate::cat::runtime::SharedCatRuntime>,
}

impl ApiState {
    pub fn new(
        db: DbHandle,
        callsign: String,
        cluster_spots: Arc<Mutex<Vec<DxSpot>>>,
        api_key: String,
        events: EventBus,
    ) -> Self {
        let awards_engine = Arc::new(Mutex::new(AwardsEngine::new()));
        let prefix_matcher = Arc::new(PrefixMatcher::empty());
        let scp_engine = Arc::new(Mutex::new(ScpEngine::new()));
        let ingestor = QsoIngestor::new(
            db.clone(),
            Arc::clone(&awards_engine),
            Arc::clone(&scp_engine),
            Arc::clone(&prefix_matcher),
            events.clone(),
        );
        Self {
            db,
            callsign,
            start_time: Instant::now(),
            cluster_spots,
            events,
            api_key,
            prefix_matcher,
            rig_state: Arc::new(RwLock::new(RigState::default())),
            awards_engine,
            scp_engine,
            reload_flag: Arc::new(AtomicBool::new(false)),
            ingestor,
            cat_runtime: None,
        }
    }

    pub fn with_cat_runtime(self, cat_runtime: CatRuntime) -> Self {
        self.with_shared_cat_runtime(crate::cat::runtime::shared_runtime(cat_runtime))
    }

    /// Wiąże API ze wspólnym slotem runtime CAT (H-03): restart CAT w GUI publikuje nowy
    /// runtime w slocie, a API korzysta z niego od następnego żądania.
    pub fn with_shared_cat_runtime(
        mut self,
        cat_runtime: crate::cat::runtime::SharedCatRuntime,
    ) -> Self {
        self.cat_runtime = Some(cat_runtime);
        self
    }

    /// Bieżący runtime CAT ze wspólnego slotu (tani klon uchwytu).
    pub async fn current_cat_runtime(&self) -> Option<CatRuntime> {
        match &self.cat_runtime {
            Some(slot) => Some(slot.read().await.clone()),
            None => None,
        }
    }

    pub fn with_station_context(
        mut self,
        prefix_matcher: Arc<PrefixMatcher>,
        rig_state: Arc<RwLock<RigState>>,
        awards_engine: Arc<Mutex<AwardsEngine>>,
        reload_flag: Arc<AtomicBool>,
    ) -> Self {
        self.prefix_matcher = prefix_matcher;
        self.rig_state = rig_state;
        self.awards_engine = awards_engine;
        self.reload_flag = reload_flag;
        self.ingestor = QsoIngestor::new(
            self.db.clone(),
            Arc::clone(&self.awards_engine),
            Arc::clone(&self.scp_engine),
            Arc::clone(&self.prefix_matcher),
            self.events.clone(),
        );
        self
    }

    pub fn with_ingestor(mut self, ingestor: QsoIngestor) -> Self {
        self.ingestor = ingestor;
        self
    }
}

/// Generuje losowy klucz uwierzytelniający dla lokalnego serwera REST API
/// za pomocą kryptograficznego generatora losowego (`rand::fill`).
pub fn generate_api_key() -> String {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    let mut key = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

#[derive(Serialize)]
pub struct StatusResponse {
    /// `false`: serwer ma klucz, a żądanie go nie podało. Pola stacji są wtedy puste i nic nie
    /// mówią o dzienniku ani o radiu.
    pub authenticated: bool,
    /// Co zrobić, gdy brakuje klucza.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<&'static str>,
    pub version: String,
    pub adif_version: String,
    pub callsign: String,
    pub total_qsos: usize,
    pub uptime_secs: u64,
    pub rig_connected: bool,
    pub frequency_hz: u64,
    pub mode: String,
}

#[derive(Serialize)]
pub struct EndpointDoc {
    pub method: &'static str,
    pub path: &'static str,
    pub auth_required: bool,
    pub description: &'static str,
}

#[derive(Deserialize, Default)]
pub struct QsoQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    /// Kursor keyset z nagłówka `X-Next-Cursor` poprzedniej strony (`v1.5.0` #7, D-33:
    /// parametr dodany, dotychczasowe zapytania bez zmian). Nie łączy się z `offset`.
    pub cursor: Option<String>,
    pub callsign: Option<String>,
    pub band: Option<String>,
    pub mode: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub journal_id: Option<String>,
    pub lotw_confirmed: Option<bool>,
    pub eqsl_confirmed: Option<bool>,
    pub qsl_rcvd: Option<bool>,
}

#[derive(Deserialize, Default)]
pub struct DupeCheckQuery {
    pub band: Option<String>,
    pub mode: Option<String>,
    pub same_day: Option<bool>,
    pub journal_id: Option<String>,
}

#[derive(Serialize)]
pub struct CallsignHistoryResponse {
    pub callsign: String,
    pub worked_before: bool,
    pub total_qsos: usize,
    pub is_dupe: bool,
    pub previous_qsos: Vec<QsoRecord>,
}

#[derive(Deserialize, Default)]
pub struct LookupQuery {
    pub band: Option<String>,
    pub mode: Option<String>,
    pub journal_id: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct JournalScopedQuery {
    pub journal_id: Option<String>,
}

#[derive(Serialize)]
pub struct LookupResponse {
    pub callsign: String,
    pub wpx_prefix: String,
    pub dxcc: Option<u32>,
    pub country: Option<String>,
    pub continent: Option<String>,
    pub cqz: Option<u32>,
    pub ituz: Option<u32>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub polish_district: Option<String>,
    pub clubs: Vec<ClubAffiliation>,
    pub award_status: Option<QsoAwardStatus>,
    pub previous_qso_count: usize,
}

#[derive(Serialize)]
pub struct StatsResponse {
    pub total: usize,
    pub unique_calls: i64,
    pub unique_dxcc: i64,
    pub by_band: HashMap<String, i64>,
    pub by_mode: HashMap<String, i64>,
    pub by_continent: HashMap<String, i64>,
    pub qsl_lotw: i64,
    pub qsl_eqsl: i64,
    pub qsl_paper: i64,
}

#[derive(Serialize)]
pub struct AwardsSummaryResponse {
    pub dxcc_worked: usize,
    pub dxcc_confirmed: usize,
    pub waz_worked: usize,
    pub waz_confirmed: usize,
    pub wac_worked: usize,
    pub wac_confirmed: usize,
    pub was_worked: usize,
    pub was_confirmed: usize,
    pub wpx_worked: usize,
    pub vucc_grids_worked: usize,
    pub iota_worked: usize,
    pub sota_worked: usize,
    pub pota_worked: usize,
    pub pga_worked: usize,
    pub sp_districts_worked: usize,
    pub sp_districts_confirmed: usize,
}

#[derive(Serialize)]
pub struct RigStateResponse {
    pub connected: bool,
    pub frequency_hz: u64,
    pub frequency_mhz: f64,
    pub band: String,
    pub mode: String,
    pub passband_hz: u32,
    pub vfo: String,
    pub split_enabled: bool,
    pub s_meter_dbm: f32,
    pub s_meter_unit: String,
    pub rf_power_watts: f32,
    /// `true` także wtedy, gdy nie wiadomo, czy radio skończyło nadawać.
    pub ptt: bool,
    pub ptt_state: PttState,
}

/// Dokładny stan nadawania radia (`D-07-MED-05`). Sam odczyt; niczego nie zmienia w radiu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PttState {
    Off,
    /// Program poprosił radio o nadawanie i czeka na potwierdzenie.
    Requesting,
    On,
    /// Program kazał przestać i czeka na potwierdzenie.
    Releasing,
    /// Radio nie potwierdziło końca nadawania.
    Unknown,
    /// Radio nadaje z własnego mikrofonu, klucza albo innego programu.
    External,
}

impl PttState {
    /// Stan z samego odczytu radia.
    const fn reported(ptt: bool) -> Self {
        if ptt { Self::On } else { Self::Off }
    }

    fn of(tx: &TxArbiterState, rig: &RigId, reported: bool) -> Self {
        let state = match tx {
            TxArbiterState::Requesting { rig_id, .. } if rig_id == rig => Self::Requesting,
            TxArbiterState::Owned { rig_id, .. } if rig_id == rig => Self::On,
            TxArbiterState::Releasing { rig_id, .. } if rig_id == rig => Self::Releasing,
            TxArbiterState::Unknown { rig_id, .. }
                if rig_id.as_ref().is_none_or(|owner| owner == rig) =>
            {
                Self::Unknown
            }
            _ => Self::Off,
        };
        if state == Self::Off && reported {
            Self::External
        } else {
            state
        }
    }

    /// Stan radia `rig` (domyślnie aktywnego odbioru) według arbitra i odczytu. Nieznany stan
    /// nadawania jest widoczny także wtedy, gdy żadne radio nie jest aktywne.
    fn from_hub(
        snapshot: Option<&crate::cat::hub::RigHubSnapshot>,
        rig: Option<&RigId>,
        reported: bool,
    ) -> Self {
        let Some(snap) = snapshot else {
            return Self::reported(reported);
        };
        match rig.or(snap.active_rx.as_ref().map(|active| &active.rig_id)) {
            Some(rig) => Self::of(&snap.tx_state, rig, reported),
            None if matches!(snap.tx_state, TxArbiterState::Unknown { .. }) => Self::Unknown,
            None => Self::reported(reported),
        }
    }

    /// Tylko pewny odbiór to `false`.
    fn may_transmit(self) -> bool {
        self != Self::Off
    }
}

#[derive(Deserialize)]
pub struct RigControlRequest {
    pub frequency_hz: Option<u64>,
    pub mode: Option<String>,
    pub passband_hz: Option<u32>,
    pub vfo: Option<String>,
    pub split_enabled: Option<bool>,
    pub ptt: Option<bool>,
}

#[derive(Serialize)]
pub struct RigSummaryResponse {
    pub id: String,
    pub lifecycle: String,
    pub state_generation: u64,
    pub session_generation: u64,
    pub is_active_rx: bool,
    pub is_active_tx: bool,
}

#[derive(Serialize)]
pub struct RigDetailResponse {
    pub id: String,
    pub lifecycle: String,
    pub state_generation: u64,
    pub session_generation: u64,
    pub is_active_rx: bool,
    pub is_active_tx: bool,
    pub last_error: Option<String>,
}

#[derive(Serialize)]
pub struct RigCapabilitiesResponse {
    pub id: String,
    pub frequency: bool,
    pub mode: bool,
    pub passband: bool,
    pub split: bool,
    pub ptt: bool,
    pub rit: bool,
    pub power: bool,
    pub s_meter: bool,
}

pub const MIN_VALID_FREQ_HZ: u64 = 100_000; // 100 kHz
pub const MAX_VALID_FREQ_HZ: u64 = 60_000_000_000; // 60 GHz

pub fn validate_rig_id_str(s: &str) -> Result<RigId, (StatusCode, String)> {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err((
            StatusCode::BAD_REQUEST,
            "RigId must be non-empty and at most 64 characters".to_string(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("RigId '{trimmed}' contains invalid characters (allowed: [a-zA-Z0-9_-])"),
        ));
    }
    RigId::new(trimmed).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

pub fn validate_frequency_hz(freq: u64) -> Result<(), (StatusCode, String)> {
    if !(MIN_VALID_FREQ_HZ..=MAX_VALID_FREQ_HZ).contains(&freq) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "Frequency {freq} Hz is out of allowed range ({MIN_VALID_FREQ_HZ} Hz ..= {MAX_VALID_FREQ_HZ} Hz)"
            ),
        ));
    }
    Ok(())
}

pub fn validate_mode_str(mode: &str) -> Result<String, (StatusCode, String)> {
    const VALID_MODES: &[&str] = &[
        "USB", "LSB", "CW", "CWR", "AM", "FM", "WFM", "RTTY", "RTTYR", "PSK", "PSK31", "PSK63",
        "DATA", "PKTUSB", "PKTLSB", "FT8", "FT4", "JT65", "JT9", "JS8", "SSTV", "FST4", "Q65",
        "MSK144",
    ];
    let trimmed = mode.trim();
    if trimmed.is_empty() || trimmed.len() > 16 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Mode must be non-empty and at most 16 characters".to_string(),
        ));
    }
    let upper = trimmed.to_ascii_uppercase();
    if !VALID_MODES.contains(&upper.as_str()) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Unsupported or invalid modulation mode: '{trimmed}'"),
        ));
    }
    Ok(upper)
}

/// Nazwa VFO dla poleceń REST: wyłącznie nazwy dokumentowane przez Hamlib (B-08).
pub fn validate_vfo_str(vfo: &str) -> Result<&'static str, (StatusCode, String)> {
    crate::cat::rig::validate_vfo_token(vfo).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

/// Zwalnia PTT na wskazanym radiu. Gdy arbiter nie ma właściciela, nie ma czego zwalniać;
/// w przeciwnym razie niepotwierdzone zwolnienie jest błędem 503, a nie `ptt: false` (B-08).
async fn release_ptt_or_report(
    rt: &CatRuntime,
    rig_id: &RigId,
) -> Result<(), (StatusCode, String)> {
    // Najpierw OFF (zatrzask nie czeka na hub), dopiero potem pytanie o stan arbitra.
    match rt
        .release_tx_confirmed(rig_id.clone(), Duration::from_millis(1500))
        .await
    {
        Err(e) if !rt.tx_is_idle() => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            format!("PTT release on '{rig_id}' was not confirmed: {e}"),
        )),
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetFrequencyRequest {
    pub frequency_hz: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetModeRequest {
    pub mode: String,
    pub passband_hz: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPttRequest {
    pub ptt: bool,
}

#[derive(Serialize)]
pub struct AdifImportApiResponse {
    pub imported: usize,
    pub rejected: usize,
    pub errors: Vec<String>,
    pub total_qsos: usize,
    /// Zapisane QSO bez raportu nadanego albo odebranego.
    pub without_report: usize,
    /// Pola referencji, których nie da się przypisać do programu; wartości zostały w QSO.
    pub notices: Vec<String>,
}

#[derive(Serialize)]
pub struct JournalsResponse {
    pub active_journal_id: String,
    pub journals: Vec<Journal>,
}

#[derive(Deserialize, Default)]
pub struct ClusterQuery {
    pub limit: Option<usize>,
    pub band: Option<String>,
    pub ft8: Option<bool>,
    pub call: Option<String>,
}

/// Adres `host[:port]` z nagłówka żądania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostKind {
    /// `127.0.0.1`, `localhost` albo `[::1]`.
    Loopback,
    /// Poprawny adres innego hosta.
    Other,
    /// Błędny zapis.
    Malformed,
}

/// Rozpoznaje `host[:port]`. Parsowanie jest ścisłe: bez spacji, znaków `+` i `@`, a port
/// (jeśli jest) to liczba `1..=65535` bez zer wiodących.
fn classify_host(authority: &str) -> HostKind {
    let (host, rest) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((inside, rest)) = bracketed.split_once(']') else {
            return HostKind::Malformed;
        };
        if inside.parse::<std::net::Ipv6Addr>().is_err() {
            return HostKind::Malformed;
        }
        (inside, rest)
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let host = &authority[..end];
        let valid = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
        if host.is_empty() || !host.bytes().all(valid) {
            return HostKind::Malformed;
        }
        (host, &authority[end..])
    };
    if !rest.is_empty() {
        let port_ok = rest.strip_prefix(':').is_some_and(|port| {
            port.bytes().all(|b| b.is_ascii_digit())
                && !port.starts_with('0')
                && port.parse::<u16>().is_ok()
        });
        if !port_ok {
            return HostKind::Malformed;
        }
    }
    if host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost") {
        HostKind::Loopback
    } else {
        HostKind::Other
    }
}

/// Serwer odpowiada tylko na żądania skierowane do adresu lokalnego, niezależnie od klucza API
/// i ścieżki. Wymagany jest dokładnie jeden poprawny nagłówek `Host` (RFC 9112 §3.2): brak,
/// powtórzenie lub błędny zapis to 400, adres innego hosta to 403.
async fn host_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response, StatusCode> {
    let mut hosts = req.headers().get_all(header::HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let host = host.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
    // Forma absolutna (`GET http://host/…`) niesie drugi adres; obowiązuje go ta sama reguła.
    let target = req
        .uri()
        .authority()
        .map(axum::http::uri::Authority::as_str);
    for authority in std::iter::once(host).chain(target) {
        match classify_host(authority) {
            HostKind::Loopback => {}
            HostKind::Other => return Err(StatusCode::FORBIDDEN),
            HostKind::Malformed => return Err(StatusCode::BAD_REQUEST),
        }
    }
    Ok(next.run(req).await)
}

/// Akceptuje wyłącznie originy loopback (localhost / 127.0.0.1 / [::1]), dzięki
/// czemu nagłówek CORS nie jest wystawiany dla dowolnej domeny (`*`).
fn loopback_origin_header(origin: &HeaderValue) -> Option<HeaderValue> {
    let origin_str = origin.to_str().ok()?;
    let authority = origin_str
        .strip_prefix("http://")
        .or_else(|| origin_str.strip_prefix("https://"))?;
    (classify_host(authority) == HostKind::Loopback).then(|| origin.clone())
}

/// Pochodzenie do odesłania w CORS. Gdy nagłówków `Origin` jest więcej, każdy musi być
/// lokalny (`F-LOW-08`).
fn allowed_origin(headers: &axum::http::HeaderMap) -> Option<HeaderValue> {
    let origins = headers.get_all(header::ORIGIN).iter();
    let checked: Option<Vec<HeaderValue>> = origins.map(loopback_origin_header).collect();
    checked?.into_iter().next()
}

async fn cors_middleware(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    const METHODS: HeaderValue = HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS");
    const HEADERS: HeaderValue = HeaderValue::from_static("Content-Type, Authorization, X-Api-Key");
    const VARY_ORIGIN: HeaderValue = HeaderValue::from_static("Origin");
    const EXPOSE: HeaderValue = HeaderValue::from_static(NEXT_CURSOR_HEADER);

    let allow_origin = allowed_origin(req.headers());

    if req.method() == Method::OPTIONS {
        let mut res = Response::new(axum::body::Body::empty());
        if let Some(origin) = allow_origin {
            res.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
            res.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_METHODS, METHODS);
            res.headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HEADERS);
            res.headers_mut().insert(header::VARY, VARY_ORIGIN);
        }
        return res;
    }

    let mut res = next.run(req).await;
    if let Some(origin) = allow_origin {
        res.headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        res.headers_mut().insert(header::VARY, VARY_ORIGIN);
        res.headers_mut()
            .insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE);
    }
    res
}

/// Porównuje klucze w stałym czasie. Porównywane są skróty SHA-256, więc czas nie zdradza
/// także długości klucza (`F-LOW-08`).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    let (a, b) = (Sha256::digest(a), Sha256::digest(b));
    let diff = a
        .iter()
        .zip(b.iter())
        .fold(0u8, |diff, (x, y)| diff | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// Klucz z `Authorization: Bearer …`. Nazwa schematu nie rozróżnia wielkości liter (RFC 9110,
/// §11.1).
fn bearer_key(headers: &axum::http::HeaderMap) -> Option<&str> {
    let auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, key) = auth.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| key.trim_start_matches(' '))
}

/// Reguły trybu bez klucza API (SEC-004), wspólne dla każdej metody, WebSocket i `/status`:
/// klient loopback, bez obcego `Origin` (także `null`) i bez `Sec-Fetch-Site: cross-site`.
/// Odczyt oznaczony `cross-site` przechodzi tylko z lokalnym `Origin` (np. strona
/// `http://localhost:3000`); zapis nie przechodzi nigdy. Klient spoza przeglądarki nie wysyła
/// tych nagłówków, więc działa bez zmian.
fn keyless_request_allowed(req: &axum::extract::Request) -> bool {
    let mut origins = req.headers().get_all(header::ORIGIN).iter().peekable();
    let has_origin = origins.peek().is_some();
    if !origins.all(|origin| loopback_origin_header(origin).is_some()) {
        return false;
    }
    let cross_site = req
        .headers()
        .get_all("sec-fetch-site")
        .iter()
        .any(|site| site.as_bytes().eq_ignore_ascii_case(b"cross-site"));
    let read_only = matches!(*req.method(), Method::GET | Method::HEAD);
    if cross_site && !(read_only && has_origin) {
        return false;
    }
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_none_or(|client| client.ip().is_loopback())
}

/// Wymaga poprawnego nagłówka `X-Api-Key` lub `Authorization: Bearer` dla wszystkich żądań
/// poza publicznymi `/api/v1/status`, `/api/v1/endpoints` i preflightem CORS (OPTIONS).
/// Dla połączeń WebSocket (`/api/v1/ws`) dopuszcza również parametr zapytania `?api_key=...`.
/// Bez skonfigurowanego klucza obowiązuje [`keyless_request_allowed`], także na ścieżkach
/// publicznych; odmowa to 403 Forbidden.
async fn auth_middleware(
    State(state): State<ApiState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response, StatusCode> {
    if state.api_key.trim().is_empty() {
        return if keyless_request_allowed(&req) {
            Ok(next.run(req).await)
        } else {
            Err(StatusCode::FORBIDDEN)
        };
    }

    let path = req.uri().path();
    if req.method() == Method::OPTIONS || path == "/api/v1/status" || path == "/api/v1/endpoints" {
        return Ok(next.run(req).await);
    }

    let header_key = req.headers().get("x-api-key").and_then(|v| v.to_str().ok());

    let bearer_key = bearer_key(req.headers());

    let query_key = if header_key.is_none() && bearer_key.is_none() && path == "/api/v1/ws" {
        req.uri().query().and_then(|q| {
            q.split('&').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                if k == "api_key" { Some(v) } else { None }
            })
        })
    } else {
        None
    };

    let provided = header_key.or(bearer_key).or(query_key);

    match provided {
        Some(key) if constant_time_eq(key.as_bytes(), state.api_key.as_bytes()) => {
            Ok(next.run(req).await)
        }
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

/// Największa treść `POST /api/v1/adif/import`: dziennik ponad stu tysięcy QSO. Domyślne 2 MiB
/// biblioteki odrzucało zwykłe dzienniki (`D-07-MED-02`).
const ADIF_BODY_LIMIT: usize = 64 * 1024 * 1024;
/// Największe pojedyncze QSO, razem z polami dodatkowymi.
const QSO_BODY_LIMIT: usize = 8 * 1024 * 1024;

pub fn build_api_router(state: ApiState) -> Router {
    Router::new()
        .route("/api/v1/status", get(get_status))
        .route("/api/v1/endpoints", get(get_endpoints))
        .route(
            "/api/v1/qsos",
            get(get_qsos)
                .post(post_qso)
                .layer(DefaultBodyLimit::max(QSO_BODY_LIMIT)),
        )
        .route("/api/v1/qsos/callsign/{call}", get(get_qsos_by_callsign))
        .route(
            "/api/v1/qsos/{id}",
            get(get_qso_by_id)
                .put(put_qso_by_id)
                .delete(delete_qso_by_id),
        )
        .route("/api/v1/lookup/{call}", get(lookup_callsign))
        .route("/api/v1/adif/export", get(export_adif_handler))
        .route(
            "/api/v1/adif/import",
            post(import_adif_handler).layer(DefaultBodyLimit::max(ADIF_BODY_LIMIT)),
        )
        .route("/api/v1/rig", get(get_rig_state).post(post_rig_control))
        .route("/api/v1/rigs", get(get_rigs_list))
        .route("/api/v1/rigs/{rig_id}", get(get_rig_by_id))
        .route("/api/v1/rigs/{rig_id}/state", get(get_rig_state_by_id))
        .route(
            "/api/v1/rigs/{rig_id}/capabilities",
            get(get_rig_capabilities_by_id),
        )
        .route("/api/v1/rigs/{rig_id}/frequency", put(put_rig_frequency))
        .route("/api/v1/rigs/{rig_id}/mode", put(put_rig_mode))
        .route("/api/v1/rigs/{rig_id}/ptt", put(put_rig_ptt))
        .route("/api/v1/awards", get(get_awards_summary))
        .route("/api/v1/journals", get(get_journals))
        .route("/api/v1/stats", get(get_stats))
        .route("/api/v1/cluster/spots", get(get_cluster_spots))
        .route("/api/v1/ws", get(ws_handler))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .layer(middleware::from_fn(cors_middleware))
        .layer(middleware::from_fn(host_middleware))
        .with_state(state)
}

pub async fn start_api_server(
    db: DbHandle,
    callsign: String,
    port: u16,
    cluster_spots: Arc<Mutex<Vec<DxSpot>>>,
    api_key: String,
    events: EventBus,
) {
    let state = ApiState::new(db, callsign, cluster_spots, api_key, events);
    start_api_server_with_state(state, port).await;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerBindError {
    PublicBindWithoutAuthentication,
    InvalidAddress(String),
}

impl std::fmt::Display for ServerBindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PublicBindWithoutAuthentication => {
                write!(
                    f,
                    "Odmowa uruchomienia serwera REST na adresie publicznym bez skonfigurowanego klucza API (SEC-004)"
                )
            }
            Self::InvalidAddress(e) => write!(f, "Niepoprawny adres serwera REST: {e}"),
        }
    }
}

impl std::error::Error for ServerBindError {}

/// Waliduje politykę wiązania interfejsu sieciowego: zabrania uruchamiania serwera
/// na adresie niebędącym pętlą zwrotną (loopback) bez skonfigurowanego klucza API (SEC-004).
pub fn validate_bind_policy(ip: &IpAddr, api_key: &str) -> Result<(), ServerBindError> {
    if ip.is_unspecified() {
        return Err(ServerBindError::PublicBindWithoutAuthentication);
    }
    if !ip.is_loopback() && api_key.trim().is_empty() {
        return Err(ServerBindError::PublicBindWithoutAuthentication);
    }
    Ok(())
}

pub fn default_rest_bind_address(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

pub async fn start_api_server_with_state(state: ApiState, port: u16) {
    if let Ok(listener) = bind_api_listener(&state, port).await {
        serve_api_until(listener, state, std::future::pending()).await;
    }
}

/// Otwiera gniazdo nasłuchujące REST API na `127.0.0.1:port` zgodnie z polityką adresu.
pub async fn bind_api_listener(
    state: &ApiState,
    port: u16,
) -> std::io::Result<tokio::net::TcpListener> {
    let bind_addr = format!("127.0.0.1:{port}");
    let socket_addr: SocketAddr = bind_addr.parse().map_err(|e| {
        eprintln!("[REST API] Błąd adresu {bind_addr}: {e}");
        std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{e}"))
    })?;

    if let Err(e) = validate_bind_policy(&socket_addr.ip(), &state.api_key) {
        eprintln!("[REST API] Odmowa uruchomienia serwera: {e}");
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            e.to_string(),
        ));
    }

    tokio::net::TcpListener::bind(&bind_addr).await.map_err(|e| {
        eprintln!(
            "[REST API] Nie można uruchomić serwera na {bind_addr}: {e}. Zmień port w menu Narzędzia -> REST API lub zwolnij port."
        );
        e
    })
}

/// Obsługuje REST API na `listener`, aż `shutdown` się zakończy. Po sygnale serwer przestaje
/// przyjmować połączenia i zamyka gniazdo nasłuchujące (H-03).
pub async fn serve_api_until<F>(listener: tokio::net::TcpListener, state: ApiState, shutdown: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let bind_addr = listener
        .local_addr()
        .map_or_else(|_| "127.0.0.1".to_string(), |a| a.to_string());
    eprintln!("[REST API] Serwer uruchomiony na http://{bind_addr}");
    eprintln!(
        "[REST API] Wymagany nagłówek uwierzytelniający X-Api-Key (patrz Narzędzia -> REST API)."
    );
    let app = build_api_router(state);
    if let Err(e) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    {
        eprintln!("[REST API] Błąd serwera: {e}");
    }
}

/// Uchwyt działającego serwera REST API (H-03).
///
/// Wyłączenie API w menu albo restart z nowymi ustawieniami zatrzymuje poprzedni serwer
/// i zwalnia jego port, zanim powstanie nowy (brak `AddrInUse`).
pub struct RestApiServerHandle {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl RestApiServerHandle {
    /// Uruchamia REST API na `127.0.0.1:port` w osobnym zadaniu. Poprzedni serwer
    /// (`previous`) jest najpierw zatrzymywany, aby zwolnił port.
    pub fn spawn(state: ApiState, port: u16, previous: Option<Self>) -> Self {
        Self::spawn_with_bind_callback(state, port, previous, |_| {})
    }

    /// Wariant [`Self::spawn`] zgłaszający błąd bindowania gniazda wywołaniem zwrotnym.
    pub fn spawn_with_bind_callback<F>(
        state: ApiState,
        port: u16,
        previous: Option<Self>,
        on_bind_error: F,
    ) -> Self
    where
        F: FnOnce(String) + Send + 'static,
    {
        let (shutdown, signal) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            if let Some(previous) = previous {
                previous.stop(Duration::from_secs(2)).await;
            }
            match bind_api_listener(&state, port).await {
                Ok(listener) => {
                    serve_api_until(listener, state, async {
                        let _ = signal.await;
                    })
                    .await;
                }
                Err(err) => {
                    on_bind_error(err.to_string());
                }
            }
        });
        Self {
            shutdown: Some(shutdown),
            task,
        }
    }

    /// Uruchamia REST API na już otwartym gnieździe.
    pub fn serve(listener: tokio::net::TcpListener, state: ApiState) -> Self {
        let (shutdown, signal) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(serve_api_until(listener, state, async {
            let _ = signal.await;
        }));
        Self {
            shutdown: Some(shutdown),
            task,
        }
    }

    /// Zatrzymanie bez czekania (zamknięcie programu, `v1.5.0` #3): sygnał łagodnego
    /// zamknięcia i przerwanie zadania serwera, zanim zostanie zamknięty uchwyt bazy.
    pub fn shutdown_now(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.task.abort();
    }

    /// Zatrzymuje serwer: sygnał łagodnego zamknięcia, a po `timeout` przerwanie zadania
    /// (np. gdy klient WebSocket nie rozłącza się sam). Po powrocie port jest wolny.
    pub async fn stop(mut self, timeout: Duration) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if tokio::time::timeout(timeout, &mut self.task).await.is_err() {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
    }
}

/// Ogólna treść odpowiedzi 500 dla błędu bazy (`10B.1a`, `C-05`): szczegóły tylko w logu.
const DB_INTERNAL_ERROR_BODY: &str = "Wewnętrzny błąd bazy danych.";

/// Błąd uchwytu bazy jako odpowiedź HTTP: kolejka pełna, podmiana pliku albo zamknięcie to
/// 503 (klient może ponowić; stałe komunikaty bez szczegółów), błąd SQLite i panika operacji
/// to 500. `10B.1a` (`C-05`): surowy błąd SQLite / treść paniki trafia wyłącznie do logu
/// serwera — klient dostaje [`DB_INTERNAL_ERROR_BODY`] (bez schematu, zapytań i ścieżek).
fn db_status(e: &DbError) -> (StatusCode, String) {
    match e {
        DbError::Busy | DbError::Suspended | DbError::Closed => {
            log::warn!("[REST API] log database unavailable: {e}");
            (StatusCode::SERVICE_UNAVAILABLE, e.to_string())
        }
        DbError::Sqlite(_) | DbError::Panicked(_) | DbError::Reentrant => {
            log::error!("[REST API] log database error: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                DB_INTERNAL_ERROR_BODY.to_string(),
            )
        }
    }
}

/// Przerwane albo spanikowane zadanie zapisu: szczegóły (np. treść paniki) tylko w logu serwera
/// (`10B.1h`, `F-MED-18`).
fn join_failure(e: &tokio::task::JoinError) -> (StatusCode, String) {
    log::error!("[REST API] database task failed: {e}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        DB_INTERNAL_ERROR_BODY.to_string(),
    )
}

/// Odczyt z puli czytelników `DbHandle` (`v1.5.0` #3): zapytanie działa na wątku bazy, a
/// worker Tokio tylko czeka na wynik.
async fn db_read<T, F>(state: &ApiState, f: F) -> Result<T, (StatusCode, String)>
where
    T: Send + 'static,
    F: FnOnce(&LogDatabase) -> Result<T, rusqlite::Error> + Send + 'static,
{
    state.db.read(f).await.map_err(|e| db_status(&e))
}

/// Zapis przez jedynego pisarza `DbHandle`.
async fn db_write<T, F>(state: &ApiState, f: F) -> Result<T, (StatusCode, String)>
where
    T: Send + 'static,
    F: FnOnce(&mut LogDatabase) -> Result<T, rusqlite::Error> + Send + 'static,
{
    state.db.write(f).await.map_err(|e| db_status(&e))
}

const STATUS_NEEDS_KEY: &str = "Serwer działa. Stan dziennika i radia wymaga klucza API w nagłówku X-Api-Key; wartości poniżej są puste, a nie zerowe.";

async fn get_status(
    State(state): State<ApiState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<StatusResponse>, (StatusCode, String)> {
    let key_configured = !state.api_key.trim().is_empty();
    let authenticated = if key_configured {
        let header_key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
        header_key
            .or(bearer_key(&headers))
            .is_some_and(|provided| constant_time_eq(provided.as_bytes(), state.api_key.as_bytes()))
    } else {
        true
    };

    if !authenticated {
        return Ok(Json(StatusResponse {
            authenticated: false,
            message: Some(STATUS_NEEDS_KEY),
            version: env!("CARGO_PKG_VERSION").to_string(),
            adif_version: ADIF_VERSION.to_string(),
            callsign: String::new(),
            total_qsos: 0,
            uptime_secs: state.start_time.elapsed().as_secs(),
            rig_connected: false,
            frequency_hz: 0,
            mode: String::new(),
        }));
    }

    let total_qsos = db_read(&state, LogDatabase::count_all).await?;
    let (rig_connected, frequency_hz, mode) = {
        let rig = state
            .rig_state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (rig.connected, rig.frequency_hz, rig.mode.clone())
    };

    Ok(Json(StatusResponse {
        authenticated: true,
        message: None,
        version: env!("CARGO_PKG_VERSION").to_string(),
        adif_version: ADIF_VERSION.to_string(),
        callsign: state.callsign,
        total_qsos,
        uptime_secs: state.start_time.elapsed().as_secs(),
        rig_connected,
        frequency_hz,
        mode,
    }))
}

async fn get_endpoints() -> Json<Vec<EndpointDoc>> {
    Json(vec![
        EndpointDoc {
            method: "GET",
            path: "/api/v1/status",
            auth_required: false,
            description: "Status serwera, wersja programu i ADIF; z kluczem API także liczba QSO i stan CAT (bez klucza authenticated = false).",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/endpoints",
            auth_required: false,
            description: "Lista wszystkich dostępnych endpointów REST i WebSocket API v1.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/qsos",
            auth_required: true,
            description: "Paginowana i filtrowana lista łączności, od najnowszej (limit, offset, cursor, callsign, band, mode, date_from, date_to, journal_id, lotw_confirmed, eqsl_confirmed, qsl_rcvd). Gdy istnieje następna strona, nagłówek X-Next-Cursor niesie kursor do parametru cursor (cursor nie łączy się z offset — 400).",
        },
        EndpointDoc {
            method: "POST",
            path: "/api/v1/qsos",
            auth_required: true,
            description: "Dodaje nowe QSO z automatycznym rozpoznaniem DXCC, aktualizacją dyplomów i powiadomieniem WebSocket. Bez journal_id QSO trafia do aktywnego dziennika; nieznany dziennik to 404. Najwyżej 8 MiB.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/qsos/{id}",
            auth_required: true,
            description: "Pobiera pojedynczy rekord QSO po identyfikatorze ID.",
        },
        EndpointDoc {
            method: "PUT",
            path: "/api/v1/qsos/{id}",
            auth_required: true,
            description: "Aktualizuje istniejący rekord QSO po identyfikatorze ID.",
        },
        EndpointDoc {
            method: "DELETE",
            path: "/api/v1/qsos/{id}",
            auth_required: true,
            description: "Usuwa rekord QSO z bazy danych po identyfikatorze ID.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/qsos/callsign/{call}",
            auth_required: true,
            description: "Historia łączności z danym znakiem wywoławczym oraz sprawdzanie duplikatów (?band=20m&mode=CW&same_day=true).",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/lookup/{call}",
            auth_required: true,
            description: "Rozpoznanie DXCC, stref CQ/ITU, okręgu SP, klubów oraz statusu dyplomowego ATNO dla znaku (?band=20m&mode=CW).",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/adif/export",
            auth_required: true,
            description: "Eksport dziennika (lub wyfiltrowanego zakresu) w standardzie ADIF 3.1.7. Strona: limit i offset, także z filtrem.",
        },
        EndpointDoc {
            method: "POST",
            path: "/api/v1/adif/import",
            auth_required: true,
            description: "Masowy import łączności z przesłanego tekstu ADIF wraz z raportem błędów, najwyżej 64 MiB w jednym żądaniu. Bez journal_id do aktywnego dziennika; nieznany dziennik to 404.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/rig",
            auth_required: true,
            description: "Aktualny stan transceivera CAT / VFO (częstotliwość, pasmo, emisja, S-Meter, Split, PTT).",
        },
        EndpointDoc {
            method: "POST",
            path: "/api/v1/rig",
            auth_required: true,
            description: "Zdalne sterowanie częstotliwością, emisją, VFO, Split i PTT transceivera.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/rigs",
            auth_required: true,
            description: "Lista wszystkich skonfigurowanych radiostacji CAT wraz ze stanem cyklu życia.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/rigs/{rig_id}",
            auth_required: true,
            description: "Szczegóły profilu wybranego transceivera.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/rigs/{rig_id}/state",
            auth_required: true,
            description: "Szczegółowa telemetria wybranego transceivera.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/rigs/{rig_id}/capabilities",
            auth_required: true,
            description: "Zbiór możliwości sprzętowych wybranego transceivera.",
        },
        EndpointDoc {
            method: "PUT",
            path: "/api/v1/rigs/{rig_id}/frequency",
            auth_required: true,
            description: "Ustawienie częstotliwości VFO wybranego transceivera.",
        },
        EndpointDoc {
            method: "PUT",
            path: "/api/v1/rigs/{rig_id}/mode",
            auth_required: true,
            description: "Ustawienie modulacji i filtru IF wybranego transceivera.",
        },
        EndpointDoc {
            method: "PUT",
            path: "/api/v1/rigs/{rig_id}/ptt",
            auth_required: true,
            description: "Sterowanie PTT transceivera z potwierdzeniem TxArbiter.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/awards",
            auth_required: true,
            description: "Podsumowanie postępów dyplomowych (DXCC, WAZ, WAC, WAS, WPX, VUCC, IOTA, SOTA, POTA, PGA).",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/journals",
            auth_required: true,
            description: "Lista profili dzienników (np. DEFAULT, CONTEST, PORTABLE) oraz aktywny dziennik.",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/stats",
            auth_required: true,
            description: "Statystyki logu (liczba QSO, unikalne znaki i podmioty DXCC, podział na pasma, emisje, kontynenty, QSL).",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/cluster/spots",
            auth_required: true,
            description: "Bieżące spoty DX Cluster z filtrowaniem (?limit=50&band=20m&ft8=false&call=SP).",
        },
        EndpointDoc {
            method: "GET",
            path: "/api/v1/ws",
            auth_required: true,
            description: "Strumień WebSocket na żywo (zdarzenia QsoLogged, DxSpot, RigState, ClusterStatus, CloudSync, Toast).",
        },
    ])
}

fn has_advanced_filter(query: &QsoQuery) -> bool {
    query
        .callsign
        .as_ref()
        .is_some_and(|s| !s.trim().is_empty())
        || query.band.as_ref().is_some_and(|s| !s.trim().is_empty())
        || query.mode.as_ref().is_some_and(|s| !s.trim().is_empty())
        || query
            .date_from
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
        || query.date_to.as_ref().is_some_and(|s| !s.trim().is_empty())
        || query
            .journal_id
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
        || query.lotw_confirmed.is_some()
        || query.eqsl_confirmed.is_some()
        || query.qsl_rcvd.is_some()
}

/// Filtr zapytania REST API. `10B.1a` (`C-05`, `A-LOW-01`): `400` dla tekstu `callsign`
/// ze znakiem sterującym (np. `%00`) albo dłuższego niż `MAX_SEARCH_TEXT_CHARS` oraz dla
/// więcej niż `MAX_FILTER_VALUES` wartości `band` / `mode` (limit parametrów SQLite i
/// wariantów `prepare_cached`).
fn build_advanced_filter(query: &QsoQuery) -> Result<AdvancedQsoFilter, (StatusCode, String)> {
    use crate::core::database::qso_store::MAX_SEARCH_TEXT_CHARS;
    use crate::core::database::search::MAX_FILTER_VALUES;
    let bad = |detail: String| (StatusCode::BAD_REQUEST, detail);
    let mut filter = AdvancedQsoFilter::default();
    if let Some(ref c) = query.callsign {
        let trimmed = c.trim();
        if trimmed.chars().any(char::is_control) {
            return Err(bad(
                "Parametr callsign nie może zawierać znaków sterujących.".to_string(),
            ));
        }
        if trimmed.chars().count() > MAX_SEARCH_TEXT_CHARS {
            return Err(bad(format!(
                "Parametr callsign może mieć najwyżej {MAX_SEARCH_TEXT_CHARS} znaków."
            )));
        }
        if !trimmed.is_empty() {
            filter.callsign_query = Some(trimmed.to_string());
        }
    }
    if let Some(ref b) = query.band {
        for part in b.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            filter.bands.push(part.to_string());
        }
    }
    if let Some(ref m) = query.mode {
        for part in m
            .split(',')
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty())
        {
            filter.modes.push(part);
        }
    }
    filter.date_from.clone_from(&query.date_from);
    filter.date_to.clone_from(&query.date_to);
    filter.journal_id.clone_from(&query.journal_id);
    filter.lotw_confirmed = query.lotw_confirmed;
    filter.eqsl_confirmed = query.eqsl_confirmed;
    filter.qsl_rcvd = query.qsl_rcvd;
    for (name, values) in [("band", &filter.bands), ("mode", &filter.modes)] {
        if values.len() > MAX_FILTER_VALUES {
            return Err(bad(format!(
                "Parametr {name} może zawierać najwyżej {MAX_FILTER_VALUES} wartości."
            )));
        }
    }
    Ok(filter)
}

/// Nagłówek z kursorem następnej strony `GET /api/v1/qsos` (`v1.5.0` #7, O6/O7): obecny
/// wyłącznie wtedy, gdy za stroną jest kolejny wiersz (podgląd `LIMIT + 1`).
pub const NEXT_CURSOR_HEADER: &str = "X-Next-Cursor";

/// Kursor keyset: `base64url("v1:<chrono_utc|N>:<id>")` bez dopełnienia.
pub fn encode_cursor(cursor: QsoCursor) -> String {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let chrono = cursor
        .chrono
        .map_or_else(|| "N".to_string(), |c| c.to_string());
    URL_SAFE_NO_PAD.encode(format!("v1:{chrono}:{}", cursor.id))
}

/// Kursor, którego nie da się odczytać (odpowiedź 400).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidCursor;

impl std::fmt::Display for InvalidCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid cursor")
    }
}

impl std::error::Error for InvalidCursor {}

/// Ścisły odczyt kursora (O8): zły base64url, prefiks, liczby albo `id <= 0` — błąd 400.
pub fn decode_cursor(raw: &str) -> Result<QsoCursor, InvalidCursor> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let invalid = || InvalidCursor;
    let bytes = URL_SAFE_NO_PAD.decode(raw.trim()).map_err(|_| invalid())?;
    let text = String::from_utf8(bytes).map_err(|_| invalid())?;
    let mut parts = text.split(':');
    let (Some("v1"), Some(chrono), Some(id), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    // Liczby wyłącznie w postaci kanonicznej (bez `+`, zer wiodących i spacji).
    let canonical = |s: &str| s.parse::<i64>().ok().filter(|n| n.to_string() == s);
    let chrono = match chrono {
        "N" => None,
        other => Some(canonical(other).ok_or_else(invalid)?),
    };
    let id = canonical(id).filter(|id| *id > 0).ok_or_else(invalid)?;
    Ok(QsoCursor { chrono, id })
}

async fn get_qsos(
    State(state): State<ApiState>,
    Query(query): Query<QsoQuery>,
) -> Result<Response, (StatusCode, String)> {
    let limit = clamp_usize(query.limit, 50, MAX_QSO_LIMIT);
    let start = match (query.cursor.as_deref(), query.offset) {
        (Some(_), Some(_)) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "cursor and offset cannot be combined".to_string(),
            ));
        }
        (Some(raw), None) => QsoPageStart::After(
            decode_cursor(raw).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?,
        ),
        (None, offset) => QsoPageStart::Offset(clamp_usize(offset, 0, MAX_QSO_OFFSET)),
    };
    let mut filter = build_advanced_filter(&query)?;

    // `v1.5.0` #7: strona w SQL (filtr, `LIMIT + 1`), bez wczytywania całego wyniku.
    let page = db_read(&state, move |db| {
        if filter.journal_id.is_none() {
            let active = db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id);
            filter.journal_id = Some(active);
        }
        db.search_qsos_page(&filter, start, limit)
    })
    .await?;

    let mut response = Json(page.rows).into_response();
    if let Some(next) = page.next
        && let Ok(value) = HeaderValue::from_str(&encode_cursor(next))
    {
        response.headers_mut().insert(NEXT_CURSOR_HEADER, value);
    }
    Ok(response)
}

async fn get_qso_by_id(
    State(state): State<ApiState>,
    Path(id): Path<i64>,
    Query(query): Query<JournalScopedQuery>,
) -> Result<Json<QsoRecord>, (StatusCode, String)> {
    let qso = db_read(&state, move |db| {
        let target_journal = match query.journal_id {
            Some(j) => j,
            None => db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id),
        };
        db.get_qso_by_id_scoped(id, &target_journal)
    })
    .await?;

    match qso {
        Some(q) => Ok(Json(q)),
        None => Err((
            StatusCode::NOT_FOUND,
            format!("Nie znaleziono QSO o ID {id}"),
        )),
    }
}

/// Kontrakt lokalizacji REST API: Błędy domenowe i komunikaty walidacji zwracane
/// są w języku polskim (`Language::Pl`) jako stabilna referencja dla integracji lokalnych.
async fn post_qso(
    State(state): State<ApiState>,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<(StatusCode, Json<QsoRecord>), (StatusCode, String)> {
    let Json(body) = body.map_err(|e| body_refused(e.status(), e.body_text(), QSO_BODY_LIMIT))?;
    // Rekord uzupełnia brakujący dziennik domyślnym, więc o podanym mówi tylko treść żądania.
    let wanted = match body.get("journal_id") {
        None | Some(serde_json::Value::Null) => None,
        Some(id) => Some(id.as_str().unwrap_or_default().to_string()),
    };
    let mut qso: QsoRecord = serde_json::from_value(body)
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    qso.journal_id = Some(target_journal(&state, wanted).await?);
    let ingestor = state.ingestor.clone();
    let outcome = tokio::task::spawn_blocking(move || ingestor.ingest(qso, QsoOrigin::RestApi))
        .await
        .map_err(|e| join_failure(&e))?
        .map_err(|err| match err {
            IngestError::EmptyCallsign => (StatusCode::BAD_REQUEST, err.msg().text(Language::Pl)),
            IngestError::Invalid(issue) => {
                (StatusCode::BAD_REQUEST, issue.msg().text(Language::Pl))
            }
            IngestError::Duplicate => (StatusCode::CONFLICT, err.msg().text(Language::Pl)),
            IngestError::Storage(error) => {
                eprintln!("[REST API] Błąd zapisu QSO do bazy danych: {error}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Błąd zapisu QSO do bazy danych.".to_string(),
                )
            }
        })?;

    state.reload_flag.store(true, Ordering::Release);

    Ok((StatusCode::CREATED, Json(outcome.qso)))
}

async fn put_qso_by_id(
    State(state): State<ApiState>,
    Path(id): Path<i64>,
    Query(query): Query<JournalScopedQuery>,
    Json(qso): Json<QsoRecord>,
) -> Result<Json<QsoRecord>, (StatusCode, String)> {
    let target_journal = db_read(&state, move |db| {
        Ok(match query.journal_id {
            Some(j) => j,
            None => db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id),
        })
    })
    .await?;

    let ingestor = state.ingestor.clone();
    let res = tokio::task::spawn_blocking(move || {
        ingestor.update_existing_scoped(id, &target_journal, qso)
    })
    .await
    .map_err(|e| join_failure(&e))?
    .map_err(|err| match err {
        IngestError::EmptyCallsign => (StatusCode::BAD_REQUEST, err.msg().text(Language::Pl)),
        IngestError::Invalid(issue) => (StatusCode::BAD_REQUEST, issue.msg().text(Language::Pl)),
        IngestError::Duplicate => (StatusCode::CONFLICT, err.msg().text(Language::Pl)),
        IngestError::Storage(error) => {
            eprintln!("[REST API] Błąd aktualizacji QSO: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Błąd zapisu QSO do bazy danych.".to_string(),
            )
        }
    })?;

    match res {
        Some(updated) => {
            state.reload_flag.store(true, Ordering::Release);
            Ok(Json(updated))
        }
        None => Err((
            StatusCode::NOT_FOUND,
            format!("Nie znaleziono QSO o ID {id}"),
        )),
    }
}

async fn delete_qso_by_id(
    State(state): State<ApiState>,
    Path(id): Path<i64>,
    Query(query): Query<JournalScopedQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let found = db_write(&state, move |db| {
        let target_journal = match query.journal_id {
            Some(j) => j,
            None => db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id),
        };
        db.with_origin(crate::core::database::ChangeOrigin::Api, |db| {
            db.delete_qso_scoped(id, &target_journal)
        })
    })
    .await?;

    if !found {
        return Err((
            StatusCode::NOT_FOUND,
            format!("Nie znaleziono QSO o ID {id}"),
        ));
    }

    state.reload_flag.store(true, Ordering::Release);
    Ok(Json(serde_json::json!({
        "deleted": true,
        "id": id,
    })))
}

async fn get_qsos_by_callsign(
    State(state): State<ApiState>,
    Path(call): Path<String>,
    Query(query): Query<DupeCheckQuery>,
) -> Result<Json<CallsignHistoryResponse>, (StatusCode, String)> {
    let clean_call = call.trim().to_uppercase();
    let clean_call_for_db = clean_call.clone();
    let journal_id_opt = query.journal_id.clone();
    let previous_qsos = db_read(&state, move |db| {
        let target_journal = match journal_id_opt {
            Some(j) => j,
            None => db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id),
        };
        db.find_previous_qsos_for_journal(&target_journal, &clean_call_for_db)
    })
    .await?;

    let today = jiff::Timestamp::now().strftime("%Y%m%d").to_string();
    // Jedna nazwa emisji w całym programie: `USB` z radia, `SSB` ze spotu i `SUBMODE` z ADIF.
    // Pytanie samą rodziną z ADIF (`PSK`) nadal dotyczy każdego QSO z tej rodziny.
    let asked_mode = query.mode.as_deref().map(|mode| {
        let mode = mode.trim();
        (mode, crate::core::qso::station_mode(mode, None))
    });
    let is_dupe = previous_qsos.iter().any(|q| {
        let band_match = query
            .band
            .as_ref()
            .is_none_or(|b| q.band.eq_ignore_ascii_case(b.trim()));
        let mode_match = asked_mode.as_ref().is_none_or(|(asked, station)| {
            let family = matches!(station.as_str(), "PSK" | "MFSK" | "DYNAMIC");
            crate::core::qso::station_mode(&q.mode, q.submode.as_deref()) == *station
                || (family && q.mode.eq_ignore_ascii_case(asked))
        });
        let day_match = if query.same_day.unwrap_or(false) {
            q.adif_date() == today
        } else {
            true
        };
        band_match && mode_match && day_match
    });

    Ok(Json(CallsignHistoryResponse {
        callsign: clean_call,
        worked_before: !previous_qsos.is_empty(),
        total_qsos: previous_qsos.len(),
        is_dupe,
        previous_qsos,
    }))
}

async fn lookup_callsign(
    State(state): State<ApiState>,
    Path(call): Path<String>,
    Query(query): Query<LookupQuery>,
) -> Result<Json<LookupResponse>, (StatusCode, String)> {
    let clean = call.trim().to_uppercase();
    if clean.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Pusty znak wywoławczy".to_string()));
    }

    let band = query.band.as_deref().unwrap_or("20m");
    let mode = query.mode.as_deref().unwrap_or("CW").to_uppercase();

    let prefix_info = state.prefix_matcher.lookup(&clean);
    let wpx_prefix = crate::core::prefix::extract_wpx_prefix(&clean);
    let polish_district = crate::core::awards::extract_sp_district(&clean);
    let clubs = ClubRegistry::check(&clean);

    let award_status = prefix_info.as_ref().map(|info| {
        let awards = state
            .awards_engine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        awards.check_status_full(
            &clean,
            band,
            &mode,
            Some(info.dxcc),
            None,
            Some(info.cqz),
            None,
            Some(&info.continent),
            None,
        )
    });

    let clean_for_db = clean.clone();
    let journal_id_opt = query.journal_id.clone();
    let previous_qso_count = db_read(&state, move |db| {
        let target_journal = match journal_id_opt {
            Some(j) => j,
            None => db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id),
        };
        Ok(db
            .find_previous_qsos_for_journal(&target_journal, &clean_for_db)
            .map_or(0, |v| v.len()))
    })
    .await?;

    Ok(Json(LookupResponse {
        callsign: clean,
        wpx_prefix,
        dxcc: prefix_info.as_ref().map(|i| i.dxcc),
        country: prefix_info.as_ref().map(|i| i.country.clone()),
        continent: prefix_info.as_ref().map(|i| i.continent.clone()),
        cqz: prefix_info.as_ref().map(|i| i.cqz),
        ituz: prefix_info.as_ref().map(|i| i.ituz),
        latitude: prefix_info.as_ref().map(|i| i.latitude),
        longitude: prefix_info.as_ref().map(|i| i.longitude),
        polish_district,
        clubs,
        award_status,
        previous_qso_count,
    }))
}

async fn export_adif_handler(
    State(state): State<ApiState>,
    Query(query): Query<QsoQuery>,
) -> Result<Response, (StatusCode, String)> {
    validate_page_bounds(&query)?;
    let mut filter = build_advanced_filter(&query)?;
    let read = move |db: &LogDatabase| {
        let journal = filter.journal_id.take().unwrap_or_else(|| {
            db.get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id)
        });
        // Każda droga zwraca pola `qso_extra` (`F-MED-18`, `R3-LOW-02`), a `offset` działa z
        // filtrem, bez niego i bez `limit`.
        let offset = query.offset.unwrap_or(0);
        let page = query.limit.is_some() || offset > 0;
        let mut qsos = if has_advanced_filter(&query) {
            filter.journal_id = Some(journal);
            let mut list = db.search_qsos_for_export(&filter)?;
            list.drain(..offset.min(list.len()));
            list.truncate(query.limit.unwrap_or(usize::MAX));
            list
        } else if page {
            let limit = query.limit.unwrap_or(i64::MAX as usize);
            let mut list = db.get_qsos_paginated_for_journal(&journal, limit, offset)?;
            db.attach_extras(&mut list)?;
            list
        } else {
            db.get_all_qsos_for_journal_with_extras(&journal)?
        };
        let mut calls = JournalCalls::default();
        for qso in &mut qsos {
            calls.fill(db, qso)?;
        }
        Ok(qsos)
    };
    // Rekordy i ich pola dodatkowe z jednego stanu bazy.
    let qsos = db_read(&state, move |db| db.read_snapshot(read)).await?;

    let adif_text = adif::export_adif(&qsos);
    let mut resp = adif_text.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"splogbook_export.adi\""),
    );
    Ok(resp)
}

/// `limit` i `offset` mieszczą się w `i64` SQLite: większa wartość po rzutowaniu byłaby ujemna,
/// a `LIMIT -1` znaczy „bez limitu” (`10B.1h`, `F-MED-18`).
fn validate_page_bounds(query: &QsoQuery) -> Result<(), (StatusCode, String)> {
    let too_big = |value: Option<usize>| value.is_some_and(|v| i64::try_from(v).is_err());
    if too_big(query.limit) || too_big(query.offset) {
        return Err((
            StatusCode::BAD_REQUEST,
            "limit/offset poza zakresem".to_string(),
        ));
    }
    Ok(())
}

/// Czy stan radia publikowany przez API (`rig_state`, zdarzenia) dotyczy radia `rig_id`: radia
/// aktywnego odbioru albo — bez warstwy CAT lub bez wybranego radia — `rig-1` (`F-MED-18`).
fn mirrors_rig_state(
    snapshot: Option<&crate::cat::hub::RigHubSnapshot>,
    rig_id: &crate::cat::routing::RigId,
) -> bool {
    snapshot
        .and_then(|snap| snap.active_rx.as_ref())
        .map_or(rig_id.as_str() == "rig-1", |active| {
            &active.rig_id == rig_id
        })
}

/// Dziennik, do którego trafi nowe QSO: podany w żądaniu albo aktywny. Nieznany to 404, a nie
/// zapis pod nazwą, której nie ma żaden dziennik (`G-07-HIGH-02`).
async fn target_journal(
    state: &ApiState,
    wanted: Option<String>,
) -> Result<String, (StatusCode, String)> {
    let Some(id) = wanted else {
        return db_read(state, |db| {
            Ok(db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |journal| journal.id))
        })
        .await;
    };
    let known = id.clone();
    if db_read(state, move |db| db.get_journal(&known))
        .await?
        .is_some()
    {
        return Ok(id);
    }
    Err((
        StatusCode::NOT_FOUND,
        format!("Nie ma dziennika „{id}”. Lista dzienników: GET /api/v1/journals."),
    ))
}

/// Powód odrzucenia treści żądania; za duża treść dostaje limit i radę.
fn body_refused(status: StatusCode, reason: String, limit: usize) -> (StatusCode, String) {
    if status != StatusCode::PAYLOAD_TOO_LARGE {
        return (status, reason);
    }
    let limit = limit / (1024 * 1024);
    (
        status,
        format!("Treść żądania przekracza {limit} MiB. Podziel ją na kilka żądań."),
    )
}

async fn import_adif_handler(
    State(state): State<ApiState>,
    Query(query): Query<JournalScopedQuery>,
    body: Result<String, StringRejection>,
) -> Result<Json<AdifImportApiResponse>, (StatusCode, String)> {
    let body = body.map_err(|e| body_refused(e.status(), e.body_text(), ADIF_BODY_LIMIT))?;
    if body.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Treść żądania ADIF jest pusta.".to_string(),
        ));
    }

    let journal_id = target_journal(&state, query.journal_id).await?;
    // Parsowanie i import dużej partii to praca CPU: wątek blokujący Tokio (nie worker);
    // ingestor zapisuje przez kolejkę pisarza `DbHandle`.
    let ingestor = state.ingestor.clone();
    let imported = tokio::task::spawn_blocking(move || {
        let parse_report = adif::parse_adif_with_report(&body);
        let options = ImportOptions {
            origin: crate::core::database::ChangeOrigin::Api,
            journal_id,
            enrich: true,
            keep_probable_duplicates: false,
        };
        let import_report = ingestor.import_batch(parse_report.qsos, &options)?;
        let notices: Vec<String> = parse_report
            .reference_notices
            .into_iter()
            .filter(|notice| notice.incomplete)
            .map(|notice| format!("Rekord {}: {}", notice.record_index, notice.message))
            .collect();
        let read = (parse_report.rejected, parse_report.errors, notices);
        Ok::<_, IngestError>((read, import_report))
    })
    .await
    .map_err(|e| join_failure(&e))?;
    let task_result = match imported {
        Ok((read, import_report)) => {
            let inserted = import_report.inserted;
            let total_qsos = state
                .db
                .read(LogDatabase::count_all)
                .await
                .unwrap_or(inserted);
            Ok((read, import_report, total_qsos))
        }
        Err(e) => Err(e),
    };

    match task_result {
        Ok(((adif_rejected, mut errors, notices), import_report, total_qsos)) => {
            state.reload_flag.store(true, Ordering::Release);
            if let Some(issue) = import_report.first_issue {
                errors.push(issue.msg().text(Language::Pl));
            }
            if import_report.skipped_duplicates > 0 {
                errors.push("duplikat (rekord już istnieje w dzienniku)".to_string());
            }
            if import_report.probable_duplicates > 0 {
                errors.push(
                    "prawdopodobny duplikat (to samo pasmo i emisja, różnica do 2 min)".to_string(),
                );
            }
            let rejected = adif_rejected
                + import_report.rejected_invalid
                + import_report.skipped_duplicates
                + import_report.probable_duplicates;
            Ok(Json(AdifImportApiResponse {
                imported: import_report.inserted,
                rejected,
                errors,
                total_qsos,
                without_report: import_report.without_report,
                notices,
            }))
        }
        Err(IngestError::Storage(e)) => {
            log::error!("[REST API] ADIF import database error: {e}");
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                DB_INTERNAL_ERROR_BODY.to_string(),
            ))
        }
        Err(e) => Err((
            StatusCode::BAD_REQUEST,
            format!("Błąd walidacji importu: {e}"),
        )),
    }
}

async fn get_rig_state(State(state): State<ApiState>) -> Json<RigStateResponse> {
    let rig = state
        .rig_state
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let snapshot = state.current_cat_runtime().await.map(|rt| rt.snapshot());
    let ptt_state = PttState::from_hub(snapshot.as_ref(), None, rig.ptt);
    let band = crate::core::bandplan::get_band_by_freq(rig.frequency_hz)
        .map_or_else(|| "OTHER".to_string(), |b| b.name.to_string());
    Json(RigStateResponse {
        connected: rig.connected,
        frequency_hz: rig.frequency_hz,
        frequency_mhz: (rig.frequency_hz as f64) / 1_000_000.0,
        band,
        mode: rig.mode,
        passband_hz: rig.passband_hz,
        vfo: rig.vfo,
        split_enabled: rig.split_enabled,
        s_meter_dbm: rig.s_meter_dbm,
        s_meter_unit: rig.s_meter_unit,
        rf_power_watts: rig.rf_power_watts,
        ptt: ptt_state.may_transmit(),
        ptt_state,
    })
}

impl RigControlRequest {
    /// Stan radia po wykonanych poleceniach. Szerokość filtru idzie do radia tylko z emisją.
    fn apply_to(&self, rig: &mut RigState) {
        if let Some(freq) = self.frequency_hz {
            rig.frequency_hz = freq;
        }
        if let Some(mode) = &self.mode {
            rig.mode = mode.trim().to_uppercase();
            if let Some(passband) = self.passband_hz {
                rig.passband_hz = passband;
            }
        }
        if let Some(vfo) = &self.vfo {
            rig.vfo = vfo.trim().to_uppercase();
        }
        if let Some(split) = self.split_enabled {
            rig.split_enabled = split;
        }
        if let Some(ptt) = self.ptt {
            rig.ptt = ptt;
        }
    }
}

async fn post_rig_control(
    State(state): State<ApiState>,
    Json(mut req): Json<RigControlRequest>,
) -> Result<Json<RigStateResponse>, (StatusCode, String)> {
    // B-08: `mode` i `vfo` trafiają do protokołów radia (rigctld rozdziela polecenia
    // znakiem nowej linii, TCI znakiem `;`). Walidacja poprzedza wykonanie czegokolwiek.
    if let Some(ref mode) = req.mode {
        req.mode = Some(validate_mode_str(mode)?);
    }
    if let Some(ref vfo) = req.vfo {
        req.vfo = Some(validate_vfo_str(vfo)?.to_string());
    }

    let cat_runtime = state.current_cat_runtime().await;
    if let Some(freq) = req.frequency_hz {
        validate_frequency_hz(freq)?;
    }
    // Radio, które dostało polecenia, gdy nie jest to radio ze wspólnego stanu.
    let mut other_rig = None;
    let mut asked_rig = None;

    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let target_rig = snap
            .active_tx
            .as_ref()
            .map(|t| t.rig_id.clone())
            .or_else(|| snap.active_rx.as_ref().map(|r| r.rig_id.clone()))
            .unwrap_or_else(|| RigId::new("rig-1").unwrap_or_else(|_| RigId::hub()));

        if let Some(freq) = req.frequency_hz {
            rt.execute_cmd_for_rig(
                target_rig.clone(),
                RigCommand::SetFrequency(freq),
                Duration::from_millis(1500),
            )
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("CAT SetFrequency failed: {e}"),
                )
            })?;
        }
        if let Some(ref mode) = req.mode {
            rt.execute_cmd_for_rig(
                target_rig.clone(),
                RigCommand::SetMode {
                    mode: mode.clone(),
                    passband_hz: req.passband_hz.unwrap_or(0),
                },
                Duration::from_millis(1500),
            )
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("CAT SetMode failed: {e}")))?;
        }
        if let Some(ref vfo) = req.vfo {
            rt.execute_cmd_for_rig(
                target_rig.clone(),
                RigCommand::SetVfo(vfo.clone()),
                Duration::from_millis(1500),
            )
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("CAT SetVfo failed: {e}")))?;
        }
        if let Some(split) = req.split_enabled {
            rt.execute_cmd_for_rig(
                target_rig.clone(),
                RigCommand::SetSplit {
                    enabled: split,
                    tx_vfo: "VFOB".to_string(),
                },
                Duration::from_millis(1500),
            )
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("CAT SetSplit failed: {e}")))?;
        }
        if let Some(ptt) = req.ptt {
            if ptt {
                if let Err(e) = rt
                    .request_tx_confirmed(target_rig.clone(), Duration::from_millis(1500))
                    .await
                {
                    return Err((
                        StatusCode::CONFLICT,
                        format!("PTT request rejected by TxArbiter: {e}"),
                    ));
                }
            } else if snap.rigs.contains_key(&target_rig) {
                release_ptt_or_report(rt, &target_rig).await?;
            }
        }
        asked_rig = Some(target_rig.clone());
        if !mirrors_rig_state(Some(&snap), &target_rig) {
            let known = snap.rigs.get(&target_rig);
            other_rig = Some(known.and_then(|rig| rig.state.clone()).unwrap_or_default());
        }
    }

    // `G-07-MED-05`: wspólny stan i zdarzenie opisują radio aktywnego odbioru.
    let updated = if let Some(mut rig) = other_rig {
        req.apply_to(&mut rig);
        rig
    } else {
        let updated = {
            let mut rig = state
                .rig_state
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            req.apply_to(&mut rig);
            rig.clone()
        };
        state.events.publish(AppEvent::RigState {
            frequency_hz: updated.frequency_hz,
            mode: updated.mode.clone(),
            connected: updated.connected,
        });
        updated
    };

    let band = crate::core::bandplan::get_band_by_freq(updated.frequency_hz)
        .map_or_else(|| "OTHER".to_string(), |b| b.name.to_string());
    // Stan nadawania po poleceniach, tak jak w odczycie `GET`.
    let now = cat_runtime
        .as_ref()
        .map(crate::cat::runtime::CatRuntime::snapshot);
    let ptt_state = PttState::from_hub(now.as_ref(), asked_rig.as_ref(), updated.ptt);

    Ok(Json(RigStateResponse {
        connected: updated.connected,
        frequency_hz: updated.frequency_hz,
        frequency_mhz: (updated.frequency_hz as f64) / 1_000_000.0,
        band,
        mode: updated.mode,
        passband_hz: updated.passband_hz,
        vfo: updated.vfo,
        split_enabled: updated.split_enabled,
        s_meter_dbm: updated.s_meter_dbm,
        s_meter_unit: updated.s_meter_unit,
        rf_power_watts: updated.rf_power_watts,
        ptt: ptt_state.may_transmit(),
        ptt_state,
    }))
}

async fn get_rigs_list(State(state): State<ApiState>) -> Json<Vec<RigSummaryResponse>> {
    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let active_rx_id = snap.active_rx.as_ref().map(|r| &r.rig_id);
        let active_tx_id = match snap.tx_state {
            crate::cat::tx_arbiter::TxArbiterState::Owned { ref rig_id, .. } => Some(rig_id),
            _ => snap.active_tx.as_ref().map(|t| &t.rig_id),
        };

        let list = snap
            .rigs
            .iter()
            .map(|(rig_id, svc)| RigSummaryResponse {
                id: rig_id.as_str().to_string(),
                lifecycle: format!("{:?}", svc.lifecycle),
                state_generation: svc.state_generation,
                session_generation: svc.session_generation,
                is_active_rx: active_rx_id == Some(rig_id),
                is_active_tx: active_tx_id == Some(rig_id),
            })
            .collect();
        Json(list)
    } else {
        let rig = state
            .rig_state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Json(vec![RigSummaryResponse {
            id: "rig-1".to_string(),
            lifecycle: if rig.connected {
                "Ready"
            } else {
                "Disconnected"
            }
            .to_string(),
            state_generation: 0,
            session_generation: 0,
            is_active_rx: true,
            is_active_tx: true,
        }])
    }
}

async fn get_rig_by_id(
    State(state): State<ApiState>,
    Path(rig_id_str): Path<String>,
) -> Result<Json<RigDetailResponse>, (StatusCode, String)> {
    let rig_id = validate_rig_id_str(&rig_id_str)?;
    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let svc = snap
            .rigs
            .get(&rig_id)
            .ok_or((StatusCode::NOT_FOUND, "Rig not found".to_string()))?;
        let active_rx_id = snap.active_rx.as_ref().map(|r| &r.rig_id);
        let active_tx_id = match snap.tx_state {
            crate::cat::tx_arbiter::TxArbiterState::Owned { ref rig_id, .. } => Some(rig_id),
            _ => snap.active_tx.as_ref().map(|t| &t.rig_id),
        };
        Ok(Json(RigDetailResponse {
            id: rig_id.as_str().to_string(),
            lifecycle: format!("{:?}", svc.lifecycle),
            state_generation: svc.state_generation,
            session_generation: svc.session_generation,
            is_active_rx: active_rx_id == Some(&rig_id),
            is_active_tx: active_tx_id == Some(&rig_id),
            last_error: svc.last_error.clone(),
        }))
    } else if rig_id_str == "rig-1" {
        let rig = state
            .rig_state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(Json(RigDetailResponse {
            id: "rig-1".to_string(),
            lifecycle: if rig.connected {
                "Ready"
            } else {
                "Disconnected"
            }
            .to_string(),
            state_generation: 0,
            session_generation: 0,
            is_active_rx: true,
            is_active_tx: true,
            last_error: None,
        }))
    } else {
        Err((StatusCode::NOT_FOUND, "Rig not found".to_string()))
    }
}

async fn get_rig_state_by_id(
    State(state): State<ApiState>,
    Path(rig_id_str): Path<String>,
) -> Result<Json<RigStateResponse>, (StatusCode, String)> {
    let rig_id = validate_rig_id_str(&rig_id_str)?;
    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let svc = snap
            .rigs
            .get(&rig_id)
            .ok_or((StatusCode::NOT_FOUND, "Rig not found".to_string()))?;
        let mut st = svc.state.clone().unwrap_or_default();
        st.connected = matches!(
            svc.lifecycle,
            crate::cat::service::RigServiceState::Ready
                | crate::cat::service::RigServiceState::Degraded
        );
        let ptt_state = PttState::of(&snap.tx_state, &rig_id, st.ptt);
        let band = crate::core::bandplan::get_band_by_freq(st.frequency_hz)
            .map_or_else(|| "OTHER".to_string(), |b| b.name.to_string());
        Ok(Json(RigStateResponse {
            connected: st.connected,
            frequency_hz: st.frequency_hz,
            frequency_mhz: (st.frequency_hz as f64) / 1_000_000.0,
            band,
            mode: st.mode,
            passband_hz: st.passband_hz,
            vfo: st.vfo,
            split_enabled: st.split_enabled,
            s_meter_dbm: st.s_meter_dbm,
            s_meter_unit: st.s_meter_unit,
            rf_power_watts: st.rf_power_watts,
            ptt: ptt_state.may_transmit(),
            ptt_state,
        }))
    } else if rig_id_str == "rig-1" {
        let rig = state
            .rig_state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let band = crate::core::bandplan::get_band_by_freq(rig.frequency_hz)
            .map_or_else(|| "OTHER".to_string(), |b| b.name.to_string());
        Ok(Json(RigStateResponse {
            connected: rig.connected,
            frequency_hz: rig.frequency_hz,
            frequency_mhz: (rig.frequency_hz as f64) / 1_000_000.0,
            band,
            mode: rig.mode.clone(),
            passband_hz: rig.passband_hz,
            vfo: rig.vfo.clone(),
            split_enabled: rig.split_enabled,
            s_meter_dbm: rig.s_meter_dbm,
            s_meter_unit: rig.s_meter_unit.clone(),
            rf_power_watts: rig.rf_power_watts,
            ptt: rig.ptt,
            ptt_state: PttState::reported(rig.ptt),
        }))
    } else {
        Err((StatusCode::NOT_FOUND, "Rig not found".to_string()))
    }
}

async fn get_rig_capabilities_by_id(
    State(state): State<ApiState>,
    Path(rig_id_str): Path<String>,
) -> Result<Json<RigCapabilitiesResponse>, (StatusCode, String)> {
    let rig_id = validate_rig_id_str(&rig_id_str)?;
    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let svc = snap
            .rigs
            .get(&rig_id)
            .ok_or((StatusCode::NOT_FOUND, "Rig not found".to_string()))?;
        let caps = svc.capabilities;
        Ok(Json(RigCapabilitiesResponse {
            id: rig_id.as_str().to_string(),
            frequency: caps.frequency,
            mode: caps.mode,
            passband: caps.passband,
            split: caps.split,
            ptt: caps.ptt,
            rit: caps.rit,
            power: caps.power,
            s_meter: caps.s_meter,
        }))
    } else if rig_id_str == "rig-1" {
        Ok(Json(RigCapabilitiesResponse {
            id: "rig-1".to_string(),
            frequency: true,
            mode: true,
            passband: true,
            split: true,
            ptt: true,
            rit: false,
            power: true,
            s_meter: true,
        }))
    } else {
        Err((StatusCode::NOT_FOUND, "Rig not found".to_string()))
    }
}

async fn put_rig_frequency(
    State(state): State<ApiState>,
    Path(rig_id_str): Path<String>,
    Json(req): Json<SetFrequencyRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    let rig_id = validate_rig_id_str(&rig_id_str)?;
    validate_frequency_hz(req.frequency_hz)?;

    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let svc = snap
            .rigs
            .get(&rig_id)
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Rig '{rig_id}' not found")))?;
        if !svc.capabilities.frequency {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Rig '{rig_id}' does not support setting frequency"),
            ));
        }

        rt.execute_cmd_for_rig(
            rig_id.clone(),
            RigCommand::SetFrequency(req.frequency_hz),
            Duration::from_millis(1500),
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to execute SetFrequency on '{rig_id}': {e}"),
            )
        })?;
    } else if rig_id_str != "rig-1" {
        return Err((StatusCode::NOT_FOUND, format!("Rig '{rig_id}' not found")));
    }

    // `10B.1h` (`F-MED-18`): wspólny stan API opisuje radio aktywne, nie każde wskazane.
    let snapshot = cat_runtime.as_ref().map(CatRuntime::snapshot);
    if !mirrors_rig_state(snapshot.as_ref(), &rig_id) {
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut rig = state
        .rig_state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rig.frequency_hz = req.frequency_hz;
    state.events.publish(AppEvent::RigState {
        frequency_hz: rig.frequency_hz,
        mode: rig.mode.clone(),
        connected: rig.connected,
    });
    Ok(StatusCode::NO_CONTENT)
}

async fn put_rig_mode(
    State(state): State<ApiState>,
    Path(rig_id_str): Path<String>,
    Json(req): Json<SetModeRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    let rig_id = validate_rig_id_str(&rig_id_str)?;
    let mode_str = validate_mode_str(&req.mode)?;
    let passband = req.passband_hz.unwrap_or(0);

    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let svc = snap
            .rigs
            .get(&rig_id)
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Rig '{rig_id}' not found")))?;
        if !svc.capabilities.mode {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Rig '{rig_id}' does not support setting mode"),
            ));
        }

        rt.execute_cmd_for_rig(
            rig_id.clone(),
            RigCommand::SetMode {
                mode: mode_str.clone(),
                passband_hz: passband,
            },
            Duration::from_millis(1500),
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to execute SetMode on '{rig_id}': {e}"),
            )
        })?;
    } else if rig_id_str != "rig-1" {
        return Err((StatusCode::NOT_FOUND, format!("Rig '{rig_id}' not found")));
    }

    // `10B.1h` (`F-MED-18`): wspólny stan API opisuje radio aktywne, nie każde wskazane.
    let snapshot = cat_runtime.as_ref().map(CatRuntime::snapshot);
    if !mirrors_rig_state(snapshot.as_ref(), &rig_id) {
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut rig = state
        .rig_state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rig.mode = mode_str;
    if passband > 0 {
        rig.passband_hz = passband;
    }
    state.events.publish(AppEvent::RigState {
        frequency_hz: rig.frequency_hz,
        mode: rig.mode.clone(),
        connected: rig.connected,
    });
    Ok(StatusCode::NO_CONTENT)
}

async fn put_rig_ptt(
    State(state): State<ApiState>,
    Path(rig_id_str): Path<String>,
    Json(req): Json<SetPttRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    let rig_id = validate_rig_id_str(&rig_id_str)?;

    let cat_runtime = state.current_cat_runtime().await;
    if let Some(ref rt) = cat_runtime {
        let snap = rt.snapshot();
        let svc = snap
            .rigs
            .get(&rig_id)
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Rig '{rig_id}' not found")))?;
        if !svc.capabilities.ptt {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Rig '{rig_id}' does not support PTT control"),
            ));
        }

        if req.ptt {
            if let Err(e) = rt
                .request_tx_confirmed(rig_id.clone(), Duration::from_millis(1500))
                .await
            {
                return Err((
                    StatusCode::CONFLICT,
                    format!("PTT request rejected by TxArbiter: {e}"),
                ));
            }
        } else {
            release_ptt_or_report(rt, &rig_id).await?;
        }
    } else if rig_id_str != "rig-1" {
        return Err((StatusCode::NOT_FOUND, format!("Rig '{rig_id}' not found")));
    }

    // `10B.1h` (`F-MED-18`): wspólny stan API opisuje radio aktywne, nie każde wskazane.
    let snapshot = cat_runtime.as_ref().map(CatRuntime::snapshot);
    if !mirrors_rig_state(snapshot.as_ref(), &rig_id) {
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut rig = state
        .rig_state
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rig.ptt = req.ptt;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_awards_summary(State(state): State<ApiState>) -> Json<AwardsSummaryResponse> {
    let awards = state
        .awards_engine
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Json(AwardsSummaryResponse {
        dxcc_worked: awards.worked_dxcc_all().len(),
        dxcc_confirmed: awards.confirmed_dxcc().len(),
        waz_worked: awards.worked_waz().len(),
        waz_confirmed: awards.confirmed_waz().len(),
        wac_worked: awards.worked_wac().len(),
        wac_confirmed: awards.confirmed_wac().len(),
        was_worked: awards.worked_was().len(),
        was_confirmed: awards.confirmed_was().len(),
        wpx_worked: awards.worked_wpx().len(),
        vucc_grids_worked: awards.worked_vucc().len(),
        iota_worked: awards.worked_iota().len(),
        sota_worked: awards.worked_sota().len(),
        pota_worked: awards.worked_pota().len(),
        pga_worked: awards.worked_pga().len(),
        sp_districts_worked: awards.worked_sp_districts().len(),
        sp_districts_confirmed: awards.confirmed_sp_districts().len(),
    })
}

async fn get_journals(
    State(state): State<ApiState>,
) -> Result<Json<JournalsResponse>, (StatusCode, String)> {
    let (journals, active_journal_id) = db_read(&state, move |db| {
        let journals = db.get_all_journals()?;
        let active_journal_id = db
            .get_active_journal()
            .map_or_else(|_| "DEFAULT".to_string(), |j| j.id);
        Ok((journals, active_journal_id))
    })
    .await?;
    Ok(Json(JournalsResponse {
        active_journal_id,
        journals,
    }))
}

async fn get_stats(
    State(state): State<ApiState>,
    Query(query): Query<JournalScopedQuery>,
) -> Result<Json<StatsResponse>, (StatusCode, String)> {
    let stats = db_read(&state, move |db| {
        let target_journal = match query.journal_id {
            Some(j) => j,
            None => db
                .get_active_journal()
                .map_or_else(|_| "DEFAULT".to_string(), |j| j.id),
        };
        let total = db.count_qsos_for_journal(&target_journal)?;
        let (unique_calls, unique_dxcc) = db.stats_unique_counts_for_journal(&target_journal)?;

        let band_stats = db.stats_qso_per_band_for_journal(&target_journal)?;
        let mut by_band = HashMap::new();
        for (band, count) in band_stats {
            by_band.insert(band, count);
        }

        let mode_stats = db.stats_qso_per_mode_for_journal(&target_journal)?;
        let mut by_mode = HashMap::new();
        for (mode, count) in mode_stats {
            by_mode.insert(mode, count);
        }

        let cont_stats = db.stats_qso_per_continent_for_journal(&target_journal)?;
        let mut by_continent = HashMap::new();
        for (cont, count) in cont_stats {
            by_continent.insert(cont, count);
        }

        let (_, qsl_lotw, qsl_eqsl, qsl_paper, _) =
            db.stats_qsl_summary_for_journal(&target_journal)?;

        Ok(StatsResponse {
            total,
            unique_calls,
            unique_dxcc,
            by_band,
            by_mode,
            by_continent,
            qsl_lotw,
            qsl_eqsl,
            qsl_paper,
        })
    })
    .await?;

    Ok(Json(stats))
}

/// GET /api/v1/cluster/spots?limit=N&band=20m&ft8=false&call=SP
/// Zwraca bieżące spoty DX Cluster z bufora aplikacji.
async fn get_cluster_spots(
    State(state): State<ApiState>,
    Query(query): Query<ClusterQuery>,
) -> Json<Vec<serde_json::Value>> {
    let limit = clamp_usize(query.limit, 50, MAX_SPOT_LIMIT);
    let band_filter = query.band.as_deref().map(|b| b.trim().to_lowercase());
    let call_filter = query.call.as_deref().map(|c| c.trim().to_uppercase());

    let spots = state
        .cluster_spots
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let result: Vec<serde_json::Value> = spots
        .iter()
        .filter(|s| {
            if let Some(ref b) = band_filter
                && !b.is_empty()
                && s.band.to_lowercase() != *b
            {
                return false;
            }
            if let Some(ft8) = query.ft8
                && s.is_ft8 != ft8
            {
                return false;
            }
            if let Some(ref c) = call_filter
                && !c.is_empty()
                && !s.dx_call.to_uppercase().contains(c)
            {
                return false;
            }
            true
        })
        .take(limit)
        .map(|s| {
            serde_json::json!({
                "spotter": s.spotter,
                "dx_call": s.dx_call,
                "frequency_khz": s.frequency_khz,
                "band": s.band,
                "comment": s.comment,
                "time_utc": s.time_utc,
                "is_ft8": s.is_ft8,
                "is_skimmer": s.is_skimmer,
            })
        })
        .collect();
    Json(result)
}

/// GET /api/v1/ws
/// Uaktualnienie WebSocket strumieniujące zdarzenia aplikacji na żywo
/// (nowe QSO, spoty DX, zmiany stanu radia, status klastra/chmury).
/// Wymaga nagłówka `X-Api-Key` (jak pozostałe chronione endpointy).
async fn ws_handler(ws: WebSocketUpgrade, State(state): State<ApiState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: ApiState) {
    use futures_util::{SinkExt, StreamExt};

    let (mut sender, mut receiver) = socket.split();

    // Powitanie z wersją aplikacji — pozwala klientowi zweryfikować kompatybilność.
    let hello = serde_json::json!({
        "type": "hello",
        "version": env!("CARGO_PKG_VERSION"),
        "adif_version": ADIF_VERSION,
    })
    .to_string();
    if sender.send(Message::Text(hello.into())).await.is_err() {
        return;
    }

    let mut rx = state.events.subscribe();
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(ev) => {
                        let Ok(text) = serde_json::to_string(&ev) else {
                            continue;
                        };
                        if sender.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        let skip = serde_json::json!({ "type": "lagged", "skipped": skipped }).to_string();
                        if sender.send(Message::Text(skip.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = receiver.next() => {
                match msg {
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if sender.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_) | Message::Text(_) | Message::Binary(_))) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::Service;

    fn test_api_state() -> ApiState {
        let db = LogDatabase::open_in_memory().expect("in-memory db");
        ApiState::new(
            DbHandle::new(Arc::new(Mutex::new(db))),
            "SP6INA".to_string(),
            Arc::new(Mutex::new(Vec::new())),
            "secret-key-123".to_string(),
            EventBus::default(),
        )
    }

    /// Żądanie tak, jak wysyła je klient HTTP/1.1: z lokalnym `Host`, jeśli test nie podał innego.
    async fn call_router(app: &Router, mut req: Request<Body>) -> Response {
        req.headers_mut()
            .entry(header::HOST)
            .or_insert(HeaderValue::from_static("127.0.0.1:8420"));
        call_router_raw(app, req).await
    }

    /// Żądanie bez żadnych dodanych nagłówków.
    async fn call_router_raw(app: &Router, req: Request<Body>) -> Response {
        let mut svc = app.clone();
        Service::call(&mut svc, req).await.unwrap()
    }

    #[test]
    fn clamp_usize_applies_default_and_max_cap() {
        assert_eq!(clamp_usize(None, 50, MAX_QSO_LIMIT), 50);
        assert_eq!(clamp_usize(Some(10), 50, MAX_QSO_LIMIT), 10);
        assert_eq!(
            clamp_usize(Some(1_000_000), 50, MAX_QSO_LIMIT),
            MAX_QSO_LIMIT
        );
        assert_eq!(
            clamp_usize(Some(999_999), 50, MAX_SPOT_LIMIT),
            MAX_SPOT_LIMIT
        );
        assert_eq!(clamp_usize(Some(0), 50, MAX_QSO_LIMIT), 0);
    }

    /// `is_dupe` porównuje emisję jak formularz i spoty: jedna nazwa bez względu na zapis radia,
    /// spotu i ADIF, z `SUBMODE`.
    #[tokio::test]
    async fn v160_2a_the_dupe_check_uses_one_name_of_the_mode() {
        let state = test_api_state();
        {
            let db = state.db.legacy_writer().lock().unwrap();
            for (call, mode, submode) in [
                ("DL1SSB", "USB", None),
                ("DL1CW", "CW-U", None),
                ("DL1PSK", "PSK", Some("PSK31")),
                ("DL1FT4", "MFSK", Some("FT4")),
            ] {
                let mut qso = QsoRecord::new(call, "20m", mode);
                qso.mode = mode.to_string();
                qso.submode = submode.map(str::to_string);
                qso.qso_date = "20260101".into();
                qso.time_on = "1200".into();
                db.insert_qso(&qso).unwrap();
            }
        }
        let app = build_api_router(state);
        for (query, expected) in [
            ("DL1SSB?band=20m&mode=SSB", true),
            ("DL1SSB?band=20m&mode=lsb", true),
            ("DL1SSB?band=20m&mode=CW", false),
            ("DL1SSB?band=40m&mode=SSB", false),
            ("DL1CW?band=20m&mode=CW", true),
            ("DL1PSK?mode=PSK31", true),
            ("DL1PSK?mode=PSK63", false),
            // Klient, który pyta samą rodziną z ADIF, dostaje to, co dotychczas.
            ("DL1PSK?mode=PSK", true),
            ("DL1FT4?mode=FT4", true),
            ("DL1FT4?mode=JS8", false),
        ] {
            let request = Request::builder()
                .uri(format!("/api/v1/qsos/callsign/{query}"))
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap();
            let response = call_router(&app, request).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["is_dupe"], expected, "{query}");
        }
    }

    #[test]
    fn app_event_serializes_for_websocket() {
        let ev = crate::core::events::AppEvent::DxSpot {
            spotter: "SP6INA".into(),
            dx_call: "DL1ABC".into(),
            frequency_khz: 14_250.0,
            band: "20m".into(),
            comment: "TNX".into(),
            time_utc: "1200".into(),
            is_ft8: false,
            is_skimmer: false,
        };
        let json = serde_json::to_string(&ev).expect("serializacja");
        assert!(json.contains("\"type\":\"dx_spot\""));
        assert!(json.contains("\"dx_call\":\"DL1ABC\""));
    }

    #[test]
    fn generate_api_key_and_constant_time_eq_work() {
        let k1 = generate_api_key();
        let k2 = generate_api_key();
        assert_eq!(k1.len(), 64);
        assert_ne!(k1, k2);
        assert!(k1.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(constant_time_eq(k1.as_bytes(), k1.as_bytes()));
        assert!(!constant_time_eq(k1.as_bytes(), k2.as_bytes()));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[tokio::test]
    async fn rest_api_crud_lookup_and_adif_roundtrip() {
        let state = test_api_state();
        let mut event_rx = state.events.subscribe();
        let app = build_api_router(state.clone());

        // 1. Publiczny /api/v1/status bez klucza
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 2. Chroniony endpoint bez klucza -> 401 UNAUTHORIZED
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 3. POST /api/v1/qsos — dodanie nowego QSO (z automatycznym rozpoznaniem DXCC i emisją zdarzenia)
        let new_qso_json = serde_json::json!({
            "callsign": "dl1abc",
            "band": "20m",
            "mode": "cw",
            "qso_date": "20260928",
            "time_on": "101500",
            "rst_sent": "599",
            "rst_rcvd": "599"
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(new_qso_json))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::CREATED);

        // Zdarzenie powinno zostać opublikowane na EventBus, a flaga odświeżenia GUI ustawiona
        assert!(state.reload_flag.load(Ordering::Acquire));
        let ev = event_rx
            .try_recv()
            .expect("Powinno zostać wyemitowane zdarzenie QsoLogged");
        match ev {
            AppEvent::QsoLogged {
                callsign,
                band,
                mode,
                ..
            } => {
                assert_eq!(callsign, "DL1ABC");
                assert_eq!(band, "20m");
                assert_eq!(mode, "CW");
            }
            other => panic!("Nieoczekiwane zdarzenie: {other:?}"),
        }

        // 4. GET /api/v1/qsos/callsign/DL1ABC?band=20m&mode=CW -> dupe check
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos/callsign/DL1ABC?band=20m&mode=CW")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 5. GET /api/v1/lookup/SP6INA?band=40m&mode=SSB
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/lookup/SP6INA?band=40m&mode=SSB")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 6. POST /api/v1/rig & GET /api/v1/rig
        let rig_req = serde_json::json!({
            "frequency_hz": 7_074_000,
            "mode": "FT8",
            "split_enabled": true
        })
        .to_string();
        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/rig")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(rig_req))
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(state.rig_state.read().unwrap().frequency_hz, 7_074_000);

        // 7. DELETE /api/v1/qsos/1
        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::DELETE)
                .uri("/api/v1/qsos/1")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn rest_api_import_adif_empty_body_rejected() {
        let state = test_api_state();
        let app = build_api_router(state);

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/adif/import")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from("   \n\t"))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let msg = String::from_utf8_lossy(&bytes);
        assert!(msg.contains("Treść żądania ADIF jest pusta."));
    }

    #[tokio::test]
    async fn rest_api_import_adif_success_duplicates_and_scp_update() {
        let state = test_api_state();
        let app = build_api_router(state.clone());

        let adif = "<CALL:6>SP1ABC <BAND:3>20m <MODE:2>CW <QSO_DATE:8>20261012 <TIME_ON:6>120000 <RST_SENT:3>599 <RST_RCVD:3>599 <EOR>\n\
                    <CALL:6>DL2DEF <BAND:3>40m <MODE:3>SSB <QSO_DATE:8>20261012 <TIME_ON:6>121500 <RST_SENT:2>59 <RST_RCVD:2>59 <EOR>";

        // Pierwszy import - 2 rekordy
        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/adif/import")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from(adif))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["imported"], 2);
        assert_eq!(json["rejected"], 0);
        assert_eq!(json["total_qsos"], 2);

        // Flaga odświeżenia GUI
        assert!(state.reload_flag.load(Ordering::Acquire));

        // SCP zaktualizowany
        {
            let scp = state.scp_engine.lock().unwrap();
            let matches = scp.search("SP1ABC", 5);
            assert!(matches.contains(&"SP1ABC".to_string()));
            let matches_dl = scp.search("DL2DEF", 5);
            assert!(matches_dl.contains(&"DL2DEF".to_string()));
        }

        // Awards zaktualizowane
        {
            let awards = state.awards_engine.lock().unwrap();
            assert!(
                awards
                    .worked_calls
                    .combinations()
                    .iter()
                    .any(|(call, _, _)| call == "SP1ABC")
            );
            assert!(
                awards
                    .worked_calls
                    .combinations()
                    .iter()
                    .any(|(call, _, _)| call == "DL2DEF")
            );
        }

        // Drugi import - duplikaty
        let resp_dup = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/adif/import")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from(adif))
                .unwrap(),
        )
        .await;

        assert_eq!(resp_dup.status(), StatusCode::OK);
        let bytes_dup = axum::body::to_bytes(resp_dup.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_dup: serde_json::Value = serde_json::from_slice(&bytes_dup).unwrap();
        assert_eq!(json_dup["imported"], 0);
        assert_eq!(json_dup["rejected"], 2);
        assert_eq!(json_dup["total_qsos"], 2);
        let errors = json_dup["errors"].as_array().unwrap();
        assert_ne!(errors, &[] as &[serde_json::Value]);
        assert!(
            errors
                .iter()
                .any(|e| e.as_str().unwrap().contains("duplikat"))
        );
    }

    #[tokio::test]
    async fn rest_api_import_adif_malformed_records() {
        let state = test_api_state();
        let app = build_api_router(state);

        // Rekord ze składnią uszkodzoną (brak zamknięcia tagu) oraz rekord bez CALL
        let malformed_adif = "<CALL:6>SP1ABC <BAND:3>20m <MODE:2>CW <QSO_DATE:8>20261012 <TIME_ON:6>120000 <EOR>\n<CALL:6>SP2XYZ <BAND";

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/adif/import")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from(malformed_adif))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        // Pierwszy poprawny rekord powinien wejść
        assert_eq!(json["imported"], 1);

        // Rekord bez znaku wywoławczego (odrzucony przez walidację)
        let invalid_record_adif =
            "<BAND:3>20m <MODE:2>CW <QSO_DATE:8>20261012 <TIME_ON:6>120000 <EOR>";
        let resp2 = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/adif/import")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from(invalid_record_adif))
                .unwrap(),
        )
        .await;

        assert_eq!(resp2.status(), StatusCode::OK);
        let bytes2 = axum::body::to_bytes(resp2.into_body(), usize::MAX)
            .await
            .unwrap();
        let json2: serde_json::Value = serde_json::from_slice(&bytes2).unwrap();
        assert_eq!(json2["imported"], 0);
        assert_eq!(json2["rejected"], 1);
        let errors = json2["errors"].as_array().unwrap();
        assert_ne!(errors, &[] as &[serde_json::Value]);
    }

    #[tokio::test]
    async fn rest_api_post_qso_success_persists_and_registers_side_effects() {
        let state = test_api_state();
        let mut event_rx = state.events.subscribe();
        let app = build_api_router(state.clone());

        assert!(!state.reload_flag.load(Ordering::Acquire));

        let qso_payload = serde_json::json!({
            "callsign": "SP1ABC",
            "band": "20m",
            "mode": "CW",
            "qso_date": "20261012",
            "time_on": "120000",
            "rst_sent": "599",
            "rst_rcvd": "599",
            "freq": 14.025
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let created: QsoRecord = serde_json::from_slice(&bytes).unwrap();
        let qso_id = created.id.expect("ID should be assigned");
        assert!(qso_id > 0);
        assert_eq!(created.callsign, "SP1ABC");

        // 1. Rekord w bazie danych
        {
            let db = state.db.legacy_writer().lock().unwrap();
            let stored = db
                .get_qso_by_id(qso_id)
                .expect("db query failed")
                .expect("qso must exist");
            assert_eq!(stored.callsign, "SP1ABC");
            assert_eq!(stored.band, "20m");
            assert_eq!(stored.mode, "CW");
        }

        // 2. Aktualizacja AwardsEngine
        {
            let awards = state.awards_engine.lock().unwrap();
            assert!(
                awards
                    .worked_calls
                    .combinations()
                    .iter()
                    .any(|(call, band, mode)| call == "SP1ABC" && band == "20m" && mode == "CW")
            );
        }

        // 3. Aktualizacja ScpEngine
        {
            let scp = state.scp_engine.lock().unwrap();
            let matches = scp.search("SP1ABC", 5);
            assert!(matches.contains(&"SP1ABC".to_string()));
        }

        // 4. Publikacja zdarzenia AppEvent::QsoLogged dokładnie raz
        let ev = event_rx
            .try_recv()
            .expect("QsoLogged event must be published");
        match ev {
            AppEvent::QsoLogged {
                callsign,
                band,
                mode,
                frequency_hz,
                time_utc,
            } => {
                assert_eq!(callsign, "SP1ABC");
                assert_eq!(band, "20m");
                assert_eq!(mode, "CW");
                assert_eq!(frequency_hz, 14_025_000);
                assert_eq!(time_utc, "120000");
            }
            other => panic!("Unexpected event: {other:?}"),
        }
        assert!(event_rx.try_recv().is_err(), "Expected exactly one event");

        // 5. Reload flag
        assert!(state.reload_flag.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn rest_api_post_qso_normalizes_callsign_and_mode() {
        let state = test_api_state();
        let app = build_api_router(state.clone());

        let qso_payload = serde_json::json!({
            "callsign": "  dl2def  ",
            "band": "40m",
            "mode": "  ssb  ",
            "qso_date": "20261012",
            "time_on": "130000",
            "rst_sent": "59",
            "rst_rcvd": "59"
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let created: QsoRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(created.callsign, "DL2DEF");
        assert_eq!(created.mode, "SSB");

        let db = state.db.legacy_writer().lock().unwrap();
        let stored = db.get_qso_by_id(created.id.unwrap()).unwrap().unwrap();
        assert_eq!(stored.callsign, "DL2DEF");
        assert_eq!(stored.mode, "SSB");
    }

    #[tokio::test]
    async fn rest_api_post_qso_derives_band_from_freq() {
        let state = test_api_state();
        let app = build_api_router(state.clone());

        let qso_payload = serde_json::json!({
            "callsign": "DL3GHI",
            "band": "",
            "freq": 14.025,
            "mode": "CW",
            "qso_date": "20261012",
            "time_on": "140000",
            "rst_sent": "599",
            "rst_rcvd": "599"
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let created: QsoRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(created.band, "20m");

        let db = state.db.legacy_writer().lock().unwrap();
        let stored = db.get_qso_by_id(created.id.unwrap()).unwrap().unwrap();
        assert_eq!(stored.band, "20m");
    }

    #[tokio::test]
    async fn rest_api_post_qso_empty_callsign_rejected_without_side_effects() {
        let state = test_api_state();
        let mut event_rx = state.events.subscribe();
        let app = build_api_router(state.clone());

        assert!(!state.reload_flag.load(Ordering::Acquire));

        let qso_payload = serde_json::json!({
            "callsign": "   ",
            "band": "20m",
            "mode": "CW",
            "qso_date": "20261012",
            "time_on": "120000"
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // Brak zapisu w bazie
        assert_eq!(
            state
                .db
                .legacy_writer()
                .lock()
                .unwrap()
                .count_all()
                .unwrap(),
            0
        );
        // Brak wpisu w Awards
        assert_eq!(
            state
                .awards_engine
                .lock()
                .unwrap()
                .worked_calls
                .combinations(),
            std::collections::HashSet::new()
        );
        // Brak wpisu w SCP
        assert_eq!(
            state.scp_engine.lock().unwrap().search("", 5),
            [] as [String; 0]
        );
        // Brak zdarzenia w EventBus
        assert!(event_rx.try_recv().is_err());
        // Reload flag pozostaje false
        assert!(!state.reload_flag.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn rest_api_post_qso_missing_date_rejected_without_fabrication() {
        let state = test_api_state();
        let mut event_rx = state.events.subscribe();
        let app = build_api_router(state.clone());

        assert!(!state.reload_flag.load(Ordering::Acquire));

        let qso_payload = serde_json::json!({
            "callsign": "SP5XYZ",
            "band": "20m",
            "mode": "CW",
            "qso_date": "",
            "time_on": "120000"
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // Brak autogeneracji Utc::now() i brak zapisu w bazie
        assert_eq!(
            state
                .db
                .legacy_writer()
                .lock()
                .unwrap()
                .count_all()
                .unwrap(),
            0
        );
        // Brak efektów ubocznych
        assert_eq!(
            state
                .awards_engine
                .lock()
                .unwrap()
                .worked_calls
                .combinations(),
            std::collections::HashSet::new()
        );
        assert_eq!(
            state.scp_engine.lock().unwrap().search("SP5XYZ", 5),
            [] as [String; 0]
        );
        assert!(event_rx.try_recv().is_err());
        assert!(!state.reload_flag.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn rest_api_post_qso_missing_time_rejected_without_fabrication() {
        let state = test_api_state();
        let mut event_rx = state.events.subscribe();
        let app = build_api_router(state.clone());

        assert!(!state.reload_flag.load(Ordering::Acquire));

        let qso_payload = serde_json::json!({
            "callsign": "SP5XYZ",
            "band": "20m",
            "mode": "CW",
            "qso_date": "20261012",
            "time_on": ""
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // Brak autogeneracji Utc::now() i brak zapisu w bazie
        assert_eq!(
            state
                .db
                .legacy_writer()
                .lock()
                .unwrap()
                .count_all()
                .unwrap(),
            0
        );
        // Brak efektów ubocznych
        assert_eq!(
            state
                .awards_engine
                .lock()
                .unwrap()
                .worked_calls
                .combinations(),
            std::collections::HashSet::new()
        );
        assert_eq!(
            state.scp_engine.lock().unwrap().search("SP5XYZ", 5),
            [] as [String; 0]
        );
        assert!(event_rx.try_recv().is_err());
        assert!(!state.reload_flag.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn rest_api_post_qso_dxcc_enrichment_from_prefix_matcher() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("cty.dat"),
            "Poland:                   15:  28:  EU:   51.10:   -17.00:    -1.0:  SP:\n    SP,=SP6INA;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("cty.csv"),
            "SP,Poland,269,EU,15,28,51.10,-17.00,-1.0,SP =SP6INA;\n",
        )
        .unwrap();
        let (matcher, _) = PrefixMatcher::load_from_country_files(
            &dir.path().join("cty.dat"),
            Some(&dir.path().join("cty.csv")),
        )
        .unwrap();
        let matcher = Arc::new(matcher);

        let base_state = test_api_state();
        let state = base_state.with_station_context(
            matcher,
            Arc::new(RwLock::new(RigState::default())),
            Arc::new(Mutex::new(AwardsEngine::new())),
            Arc::new(AtomicBool::new(false)),
        );
        let app = build_api_router(state.clone());

        let qso_payload = serde_json::json!({
            "callsign": "SP6INA",
            "band": "20m",
            "mode": "CW",
            "qso_date": "20261012",
            "time_on": "120000"
        })
        .to_string();

        let resp = call_router(
            &app,
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(qso_payload))
                .unwrap(),
        )
        .await;

        assert_eq!(resp.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let created: QsoRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(created.dxcc, Some(269));
        assert_eq!(created.country, Some("Poland".to_string()));
        assert_eq!(created.continent, Some("EU".to_string()));
        assert_eq!(created.cqz, Some(15));
        assert_eq!(created.ituz, Some(28));
    }

    #[tokio::test]
    async fn rest_mutations_require_token_when_configured() {
        let mut state = test_api_state();
        state.api_key = "TEST_SECRET_DO_NOT_USE_REST_1".to_string();
        let app = build_api_router(state);

        let sample_qso = serde_json::json!({
            "callsign": "SP1TEST",
            "band": "20m",
            "mode": "CW",
            "qso_date": "20261020",
            "time_on": "120000"
        });

        // 1. Bez tokena -> 401 UNAUTHORIZED
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/qsos")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(sample_qso.to_string()))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Z błędnym tokenem -> 401 UNAUTHORIZED
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/qsos")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-api-key", "WRONG_TOKEN")
            .body(Body::from(sample_qso.to_string()))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 3. Z poprawnym tokenem -> 201 CREATED
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/qsos")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-api-key", "TEST_SECRET_DO_NOT_USE_REST_1")
            .body(Body::from(sample_qso.to_string()))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    #[tokio::test]
    async fn rest_mutations_reject_remote_clients_when_token_is_empty() {
        let mut state = test_api_state();
        state.api_key = String::new();
        let app = build_api_router(state);

        let sample_qso = serde_json::json!({
            "callsign": "SP2TEST",
            "band": "40m",
            "mode": "SSB",
            "qso_date": "20261020",
            "time_on": "120500"
        });

        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/qsos")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(sample_qso.to_string()))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(
            "192.168.1.50:50123".parse::<SocketAddr>().unwrap(),
        ));

        let resp = call_router(&app, req).await;
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "Mutacja od zdalnego klienta bez tokena musi zostać odrzucona (403 Forbidden)"
        );
    }

    #[tokio::test]
    async fn rest_mutations_allow_loopback_client_under_local_only_policy() {
        let mut state = test_api_state();
        state.api_key = String::new();
        let app = build_api_router(state);

        let sample_qso = serde_json::json!({
            "callsign": "SP3TEST",
            "band": "15m",
            "mode": "CW",
            "qso_date": "20261020",
            "time_on": "121000"
        });

        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/qsos")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(sample_qso.to_string()))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:50123".parse::<SocketAddr>().unwrap(),
        ));

        let resp = call_router(&app, req).await;
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "Mutacja od klienta loopback bez tokena w trybie local-only musi być dozwolona"
        );
    }

    #[tokio::test]
    async fn rest_import_rejects_untrusted_browser_origin_without_token() {
        let mut state = test_api_state();
        state.api_key = String::new();
        let app = build_api_router(state);

        let adif_body =
            "<CALL:5>SP4TEST<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20261020<TIME_ON:6>121500<EOR>";

        // 1. Z obcym nagłówkiem Origin
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/adif/import")
            .header(header::CONTENT_TYPE, "text/plain")
            .header(header::ORIGIN, "http://attacker-site.example.com")
            .body(Body::from(adif_body))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:50123".parse::<SocketAddr>().unwrap(),
        ));

        let resp = call_router(&app, req).await;
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "Import ADIF z obcym Origin bez tokena musi być zablokowany (403 Forbidden)"
        );

        // 2. Z nagłówkiem Sec-Fetch-Site: cross-site
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/adif/import")
            .header(header::CONTENT_TYPE, "text/plain")
            .header("sec-fetch-site", "cross-site")
            .body(Body::from(adif_body))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:50123".parse::<SocketAddr>().unwrap(),
        ));

        let resp = call_router(&app, req).await;
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "Import ADIF z Sec-Fetch-Site: cross-site musi być zablokowany (403 Forbidden)"
        );
    }

    #[tokio::test]
    async fn rest_read_only_endpoint_preserves_existing_contract() {
        let mut state = test_api_state();
        state.api_key = "TEST_SECRET_DO_NOT_USE_REST_READ".to_string();
        let app = build_api_router(state);

        // 1. Publiczne endpointy bez klucza
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/endpoints")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 2. Chroniony endpoint bez klucza -> 401 UNAUTHORIZED
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 3. Chroniony endpoint z poprawnym nagłówkiem Authorization: Bearer
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos")
                .header(
                    header::AUTHORIZATION,
                    "Bearer TEST_SECRET_DO_NOT_USE_REST_READ",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn rest_never_logs_or_returns_api_token() {
        let secret = "TEST_SECRET_DO_NOT_USE_NEVER_LEAK";
        let mut state = test_api_state();
        state.api_key = secret.to_string();
        let app = build_api_router(state);

        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body_str = String::from_utf8_lossy(&bytes);
        assert!(
            !body_str.contains(secret),
            "Klucz API nie może być ujawniony w /status"
        );

        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/endpoints")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body_str = String::from_utf8_lossy(&bytes);
        assert!(
            !body_str.contains(secret),
            "Klucz API nie może być ujawniony w /endpoints"
        );
    }

    #[test]
    fn rest_server_refuses_public_bind_without_authentication() {
        let public_v4: IpAddr = "0.0.0.0".parse().unwrap();
        assert_eq!(
            validate_bind_policy(&public_v4, ""),
            Err(ServerBindError::PublicBindWithoutAuthentication)
        );

        let lan_v4: IpAddr = "192.168.1.100".parse().unwrap();
        assert_eq!(
            validate_bind_policy(&lan_v4, "   "),
            Err(ServerBindError::PublicBindWithoutAuthentication)
        );

        let public_v6: IpAddr = "::".parse().unwrap();
        assert_eq!(
            validate_bind_policy(&public_v6, ""),
            Err(ServerBindError::PublicBindWithoutAuthentication)
        );

        let loopback_v4: IpAddr = "127.0.0.1".parse().unwrap();
        assert!(validate_bind_policy(&loopback_v4, "").is_ok());

        let loopback_v6: IpAddr = "::1".parse().unwrap();
        assert!(validate_bind_policy(&loopback_v6, "").is_ok());

        assert!(validate_bind_policy(&lan_v4, "TEST_SECRET_DO_NOT_USE_VALID_KEY").is_ok());
    }

    #[tokio::test]
    async fn rest_api_journal_scoped_isolation() {
        let state = test_api_state();
        let app = build_api_router(state.clone());

        // Setup journals: DEFAULT is active, create PORTABLE
        {
            let db = state.db.legacy_writer().lock().unwrap();
            db.create_journal(&crate::core::database::Journal {
                id: "PORTABLE".to_string(),
                name: "Portable".to_string(),
                station_callsign: "SP6INA/P".to_string(),
                operator: String::new(),
                my_gridsquare: String::new(),
                my_pga: String::new(),
                description: String::new(),
                is_default: false,
            })
            .unwrap();

            let mut q1 = QsoRecord::new("W1AW", "20m", "CW");
            q1.journal_id = Some("DEFAULT".to_string());
            q1.qso_date = "20261101".to_string();
            q1.time_on = "120000".to_string();
            db.insert_qso(&q1).unwrap();

            let mut q2 = QsoRecord::new("K1ABC", "40m", "SSB");
            q2.journal_id = Some("PORTABLE".to_string());
            q2.qso_date = "20261101".to_string();
            q2.time_on = "130000".to_string();
            db.insert_qso(&q2).unwrap();
        }

        // 1. GET /api/v1/qsos without params returns only active journal (DEFAULT -> W1AW)
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let qsos: Vec<QsoRecord> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].callsign, "W1AW");

        // 2. GET /api/v1/qsos?journal_id=PORTABLE returns only PORTABLE (K1ABC)
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos?journal_id=PORTABLE")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let qsos: Vec<QsoRecord> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(qsos.len(), 1);
        assert_eq!(qsos[0].callsign, "K1ABC");

        // 3. GET /api/v1/qsos/2 (which belongs to PORTABLE) under DEFAULT context returns 404
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos/2")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // 4. GET /api/v1/qsos/2?journal_id=PORTABLE succeeds
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/qsos/2?journal_id=PORTABLE")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 5. GET /api/v1/adif/export?journal_id=DEFAULT exports only W1AW
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/adif/export?journal_id=DEFAULT")
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let adif_str = String::from_utf8_lossy(&bytes);
        assert!(adif_str.contains("<CALL:4>W1AW"));
        assert!(!adif_str.contains("<CALL:5>K1ABC"));
    }

    #[tokio::test]
    async fn rest_api_put_and_delete_journal_isolation() {
        let state = test_api_state();
        let app = build_api_router(state.clone());

        // Create secondary journal PORTABLE
        {
            let db = state.db.legacy_writer().lock().unwrap();
            db.create_journal(&crate::core::database::Journal {
                id: "PORTABLE".to_string(),
                name: "Portable Log".to_string(),
                station_callsign: "SP6INA/P".to_string(),
                operator: String::new(),
                my_gridsquare: String::new(),
                my_pga: String::new(),
                description: String::new(),
                is_default: false,
            })
            .unwrap();

            let mut q1 = QsoRecord::new("W1AW", "20m", "CW");
            q1.journal_id = Some("DEFAULT".to_string());
            db.insert_qso(&q1).unwrap();

            let mut q2 = QsoRecord::new("K1ABC", "40m", "SSB");
            q2.journal_id = Some("PORTABLE".to_string());
            db.insert_qso(&q2).unwrap();
        }

        // 1. PUT /api/v1/qsos/2 without journal_id (active is DEFAULT): returns 404
        let update_payload = serde_json::json!({
            "callsign": "K1ABC",
            "band": "40m",
            "mode": "SSB",
            "qso_date": "20261101",
            "time_on": "120000",
            "rst_sent": "59"
        });
        let req = Request::builder()
            .method("PUT")
            .uri("/api/v1/qsos/2")
            .header("x-api-key", "secret-key-123")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&update_payload).unwrap()))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // 2. DELETE /api/v1/qsos/2 targeting DEFAULT: returns 404
        let req = Request::builder()
            .method("DELETE")
            .uri("/api/v1/qsos/2?journal_id=DEFAULT")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Record 2 in PORTABLE still exists
        {
            let db = state.db.legacy_writer().lock().unwrap();
            assert!(db.get_qso_by_id_scoped(2, "PORTABLE").unwrap().is_some());
        }

        // 3. DELETE /api/v1/qsos/2?journal_id=PORTABLE succeeds
        let req = Request::builder()
            .method("DELETE")
            .uri("/api/v1/qsos/2?journal_id=PORTABLE")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // Record 2 is now deleted
        {
            let db = state.db.legacy_writer().lock().unwrap();
            assert!(db.get_qso_by_id_scoped(2, "PORTABLE").unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn rest_api_stats_scoped_to_journal() {
        let state = test_api_state();
        let app = build_api_router(state.clone());

        {
            let db = state.db.legacy_writer().lock().unwrap();
            db.create_journal(&crate::core::database::Journal {
                id: "PORTABLE".to_string(),
                name: "Portable Log".to_string(),
                station_callsign: "SP6INA/P".to_string(),
                operator: String::new(),
                my_gridsquare: String::new(),
                my_pga: String::new(),
                description: String::new(),
                is_default: false,
            })
            .unwrap();

            let mut q1 = QsoRecord::new("W1AW", "20m", "CW");
            q1.journal_id = Some("DEFAULT".to_string());
            q1.dxcc = Some(291);
            db.insert_qso(&q1).unwrap();

            let mut q2 = QsoRecord::new("JA1XYZ", "15m", "FT8");
            q2.journal_id = Some("PORTABLE".to_string());
            q2.dxcc = Some(339);
            db.insert_qso(&q2).unwrap();
        }

        // 1. GET /api/v1/stats without param (DEFAULT active): count is 1, only 20m
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/stats")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let stats: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(stats["total"], 1);
        assert_eq!(stats["by_band"]["20m"], 1);
        assert!(stats["by_band"].get("15m").is_none());

        // 2. GET /api/v1/stats?journal_id=PORTABLE: count is 1, only 15m
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/stats?journal_id=PORTABLE")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let stats: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(stats["total"], 1);
        assert_eq!(stats["by_band"]["15m"], 1);
        assert!(stats["by_band"].get("20m").is_none());
    }

    #[tokio::test]
    async fn rest_api_multi_rig_endpoints_list_and_details() {
        let state = test_api_state();
        let app = build_api_router(state);

        // 1. GET /api/v1/rigs
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let list: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], "rig-1");

        // 2. GET /api/v1/rigs/rig-1
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs/rig-1")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 3. GET /api/v1/rigs/unknown-rig -> 404
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs/unknown-rig")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // 4. GET /api/v1/rigs/rig-1/state
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs/rig-1/state")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 5. GET /api/v1/rigs/rig-1/capabilities
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs/rig-1/capabilities")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 6. PUT /api/v1/rigs/rig-1/frequency
        let req = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 14_250_000 }).to_string(),
            ))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        // 7. PUT /api/v1/rigs/rig-1/mode
        let req = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/mode")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "mode": "USB", "passband_hz": 2700 }).to_string(),
            ))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        // 8. PUT /api/v1/rigs/rig-1/ptt
        let req = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/ptt")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({ "ptt": false }).to_string()))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn rest_api_post_rig_control_with_cat_runtime() {
        // Runtime z radiem `rig-1`, które przyjmuje każde polecenie: handler propaguje
        // błędy CAT jako 502, więc test potrzebuje radia, a nie pustego huba.
        let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
        let state = test_api_state().with_cat_runtime(runtime);
        let app = build_api_router(state.clone());

        let rig_req = serde_json::json!({
            "frequency_hz": 14_074_000,
            "mode": "FT8",
            "passband_hz": 3000,
            "split_enabled": false,
            "ptt": false
        })
        .to_string();

        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/rig")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(rig_req))
            .unwrap();

        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(state.rig_state.read().unwrap().frequency_hz, 14_074_000);
        assert_eq!(state.rig_state.read().unwrap().mode, "FT8");

        for command in [
            RigCommand::SetFrequency(14_074_000),
            RigCommand::SetMode {
                mode: "FT8".to_string(),
                passband_hz: 3000,
            },
            RigCommand::SetSplit {
                enabled: false,
                tx_vfo: "VFOB".to_string(),
            },
        ] {
            let entry = format!("{command:?}");
            assert!(
                crate::cat::test_support::wait_for_entry(&log, &entry).await,
                "{entry} did not reach the rig: {:?}",
                log.lock().unwrap()
            );
        }
    }

    /// Błąd wykonania polecenia CAT (tu: brak radia `rig-1` w hubie) jest zgłaszany jako 502
    /// i nie zmienia stanu radia widocznego w API.
    #[tokio::test]
    async fn rest_api_post_rig_control_reports_cat_failure_as_bad_gateway() {
        let state = test_api_state().with_cat_runtime(CatRuntime::new());
        let app = build_api_router(state.clone());
        let before = state.rig_state.read().unwrap().frequency_hz;

        let resp = call_router(
            &app,
            rig_request(
                Method::POST,
                "/api/v1/rig",
                &serde_json::json!({ "frequency_hz": 3_573_000 }),
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        assert_ne!(before, 3_573_000);
        assert_eq!(state.rig_state.read().unwrap().frequency_hz, before);
    }

    fn rig_request(method: Method, uri: &str, body: &serde_json::Value) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    /// B-08: `mode` and `vfo` reach the backends' wire protocols, so separators such as a
    /// newline (rigctld: `V VFOA` + `T 1`) or `;` (TCI: `trx:0,true;`) are refused with 400
    /// before anything is executed.
    #[tokio::test]
    async fn rest_rig_control_rejects_injected_mode_and_vfo() {
        let state = test_api_state().with_cat_runtime(CatRuntime::new());
        let app = build_api_router(state.clone());

        for body in [
            serde_json::json!({ "vfo": "VFOA\nT 1" }),
            serde_json::json!({ "mode": "USB;trx:0,true" }),
            serde_json::json!({ "mode": "USB\nC999|xmit 1" }),
            serde_json::json!({ "frequency_hz": 7_000_000, "vfo": "VFOB;x" }),
        ] {
            let resp = call_router(&app, rig_request(Method::POST, "/api/v1/rig", &body)).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{body}");
        }
        let rig = state.rig_state.read().unwrap().clone();
        assert_ne!(
            rig.frequency_hz, 7_000_000,
            "a rejected request changes nothing"
        );
        assert!(!rig.vfo.contains(';') && !rig.mode.contains(';'));
    }

    /// H-03: API uruchomione przed startem CAT obsługuje radio z runtime opublikowanego
    /// później we wspólnym slocie, a nie pusty runtime z chwili uruchomienia serwera.
    #[tokio::test]
    async fn rest_api_follows_the_runtime_published_after_it_started() {
        let slot = crate::cat::runtime::shared_runtime(CatRuntime::new());
        let app = build_api_router(test_api_state().with_shared_cat_runtime(slot.clone()));
        let tune = || {
            rig_request(
                Method::PUT,
                "/api/v1/rigs/rig-1/frequency",
                &serde_json::json!({ "frequency_hz": 7_000_000 }),
            )
        };
        assert_eq!(
            call_router(&app, tune()).await.status(),
            StatusCode::NOT_FOUND
        );

        let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
        *slot.write().await = runtime;
        assert_eq!(
            call_router(&app, tune()).await.status(),
            StatusCode::NO_CONTENT
        );
        assert!(
            crate::cat::test_support::wait_for_entry(&log, "SetFrequency(7000000)").await,
            "{:?}",
            log.lock().unwrap()
        );
    }

    /// H-03: zatrzymany serwer REST zwalnia port, więc ponowne włączenie API na tym samym
    /// porcie nie kończy się `AddrInUse`.
    #[tokio::test]
    async fn rest_api_server_stop_frees_its_port() {
        let state = test_api_state();
        let listener = bind_api_listener(&state, 0).await.expect("bind");
        let port = listener.local_addr().unwrap().port();
        let server = RestApiServerHandle::serve(listener, state.clone());
        tokio::time::sleep(Duration::from_millis(50)).await;
        server.stop(Duration::from_secs(2)).await;

        let again = bind_api_listener(&state, port).await;
        assert!(
            again.is_ok(),
            "port {port} must be free after stop: {again:?}"
        );
        let restarted = RestApiServerHandle::serve(again.unwrap(), state);
        restarted.stop(Duration::from_secs(2)).await;
    }

    /// B-08: a release that the rig does not confirm is an error, never `ptt: false`.
    #[tokio::test]
    async fn rest_rig_ptt_release_failure_is_reported_not_hidden() {
        use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
        use crate::cat::hub::RigHub;
        use crate::cat::rig::{RigCapabilities, RigError};
        use crate::cat::service::RigService;

        struct StuckPttBackend {
            ptt: bool,
        }

        impl RigBackend for StuckPttBackend {
            fn kind(&self) -> CatBackendKind {
                CatBackendKind::Kenwood
            }
            fn capabilities(&self) -> RigCapabilities {
                RigCapabilities::all()
            }
            fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
                Box::pin(std::future::ready(Ok(())))
            }
            fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
                let st = RigState {
                    frequency_hz: 14_074_000,
                    ptt: self.ptt,
                    connected: true,
                    ..Default::default()
                };
                Box::pin(std::future::ready(Ok(st)))
            }
            fn execute<'a>(
                &'a mut self,
                command: &'a RigCommand,
            ) -> BoxFuture<'a, Result<(), RigError>> {
                let result = match command {
                    RigCommand::SetPtt(true) => {
                        self.ptt = true;
                        Ok(())
                    }
                    RigCommand::SetPtt(false) => Err(RigError::Protocol {
                        detail: "release not acknowledged".to_string(),
                    }),
                    _ => Ok(()),
                };
                Box::pin(std::future::ready(result))
            }
            fn disconnect(&mut self) -> BoxFuture<'_, ()> {
                Box::pin(std::future::ready(()))
            }
        }

        let mut hub = RigHub::new();
        let rig_id = RigId::new("rig-1").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(StuckPttBackend { ptt: false }),
            Duration::from_millis(20),
        );
        let worker = tokio::spawn(service.run());
        handle.attach_join_handle(worker);
        hub.register_rig(rig_id, handle).unwrap();
        let runtime = CatRuntime::with_hub(hub);
        tokio::time::sleep(Duration::from_millis(60)).await;

        let app = build_api_router(test_api_state().with_cat_runtime(runtime));
        let on = call_router(
            &app,
            rig_request(
                Method::PUT,
                "/api/v1/rigs/rig-1/ptt",
                &serde_json::json!({ "ptt": true }),
            ),
        )
        .await;
        assert_eq!(on.status(), StatusCode::NO_CONTENT);

        let off = call_router(
            &app,
            rig_request(
                Method::PUT,
                "/api/v1/rigs/rig-1/ptt",
                &serde_json::json!({ "ptt": false }),
            ),
        )
        .await;
        assert_eq!(off.status(), StatusCode::SERVICE_UNAVAILABLE);

        let post_off = call_router(
            &app,
            rig_request(
                Method::POST,
                "/api/v1/rig",
                &serde_json::json!({ "ptt": false }),
            ),
        )
        .await;
        assert_eq!(post_off.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn rest_api_binds_loopback_by_default() {
        let default_addr = default_rest_bind_address(8420);
        assert!(default_addr.ip().is_loopback());
        assert_eq!(default_addr.to_string(), "127.0.0.1:8420");
    }

    #[test]
    fn rest_api_does_not_bind_all_interfaces_by_default() {
        let v4_all: IpAddr = "0.0.0.0".parse().unwrap();
        let v6_all: IpAddr = "::".parse().unwrap();
        assert!(validate_bind_policy(&v4_all, "").is_err());
        assert!(validate_bind_policy(&v6_all, "").is_err());
    }

    #[test]
    fn remote_bind_requires_explicit_configuration() {
        let lan_ip: IpAddr = "192.168.1.100".parse().unwrap();
        assert!(validate_bind_policy(&lan_ip, "").is_err());
        assert!(validate_bind_policy(&lan_ip, "   ").is_err());
        assert!(validate_bind_policy(&lan_ip, "strong-secret-token-12345").is_ok());
    }

    #[test]
    fn unsafe_remote_ptt_configuration_is_rejected() {
        let public_ip: IpAddr = "203.0.113.1".parse().unwrap();
        assert_eq!(
            validate_bind_policy(&public_ip, ""),
            Err(ServerBindError::PublicBindWithoutAuthentication)
        );
    }

    #[tokio::test]
    async fn rest_unknown_rig_returns_404_without_fallback() {
        let state = test_api_state();
        let app = build_api_router(state);

        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs/non-existent-rig-id")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        let put_req = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/non-existent-rig-id/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 14_074_000 }).to_string(),
            ))
            .unwrap();
        let put_resp = call_router(&app, put_req).await;
        assert_eq!(put_resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn rest_invalid_rig_id_returns_400() {
        let state = test_api_state();
        let app = build_api_router(state);

        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/rigs/invalid!!rig!id/state")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn rest_rejects_negative_or_out_of_range_frequency() {
        let state = test_api_state();
        let app = build_api_router(state);

        // Zbyt niska częstotliwość (poniżej 100 kHz)
        let req1 = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 500 }).to_string(),
            ))
            .unwrap();
        let resp1 = call_router(&app, req1).await;
        assert_eq!(resp1.status(), StatusCode::BAD_REQUEST);

        // Zbyt wysoka częstotliwość (powyżej 60 GHz)
        let req2 = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 100_000_000_000u64 }).to_string(),
            ))
            .unwrap();
        let resp2 = call_router(&app, req2).await;
        assert_eq!(resp2.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn rest_rejects_unknown_mode() {
        let state = test_api_state();
        let app = build_api_router(state);

        let req = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/mode")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "mode": "UNKNOWN_BOGUS_MODE" }).to_string(),
            ))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn rest_rejects_unknown_fields_in_strict_models() {
        let state = test_api_state();
        let app = build_api_router(state);

        let req = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({
                    "frequency_hz": 14_074_000,
                    "unexpected_field": "injected_value"
                })
                .to_string(),
            ))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
    use crate::cat::rig::{RigCapabilities, RigError};

    /// Radio testowe: wykonuje polecenia w pamięci.
    struct SimpleMockBackend {
        freq: u64,
        mode: String,
        ptt: bool,
    }

    impl RigBackend for SimpleMockBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Kenwood
        }
        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities::all()
        }
        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            let st = RigState {
                frequency_hz: self.freq,
                mode: self.mode.clone(),
                ptt: self.ptt,
                connected: true,
                ..Default::default()
            };
            Box::pin(std::future::ready(Ok(st)))
        }
        fn execute<'a>(
            &'a mut self,
            command: &'a RigCommand,
        ) -> BoxFuture<'a, Result<(), RigError>> {
            match command {
                RigCommand::SetFrequency(f) => self.freq = *f,
                RigCommand::SetMode { mode, .. } => self.mode = mode.clone(),
                RigCommand::SetPtt(p) => self.ptt = *p,
                _ => {}
            }
            Box::pin(std::future::ready(Ok(())))
        }
        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }

    #[tokio::test]
    async fn rest_multi_radio_isolation_and_ptt_conflict() {
        use crate::cat::hub::RigHub;
        use crate::cat::service::RigService;

        let mut hub = RigHub::new();
        let r1_id = RigId::new("rig-1").unwrap();
        let (s1, mut h1) = RigService::spawn(
            r1_id.clone(),
            Box::new(SimpleMockBackend {
                freq: 14_074_000,
                mode: "USB".to_string(),
                ptt: false,
            }),
            Duration::from_millis(20),
        );
        let w1 = tokio::spawn(s1.run());
        h1.attach_join_handle(w1);
        hub.register_rig(r1_id.clone(), h1).unwrap();

        let r2_id = RigId::new("rig-2").unwrap();
        let (s2, mut h2) = RigService::spawn(
            r2_id.clone(),
            Box::new(SimpleMockBackend {
                freq: 28_074_000,
                mode: "CW".to_string(),
                ptt: false,
            }),
            Duration::from_millis(20),
        );
        let w2 = tokio::spawn(s2.run());
        h2.attach_join_handle(w2);
        hub.register_rig(r2_id.clone(), h2).unwrap();

        let mut runtime = CatRuntime::with_hub(hub);
        tokio::time::sleep(Duration::from_millis(60)).await;

        let state = test_api_state().with_cat_runtime(runtime.clone());
        let app = build_api_router(state);

        // 1. Zmiana częstotliwości na rig-1
        let req1 = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 14_250_000 }).to_string(),
            ))
            .unwrap();
        let resp1 = call_router(&app, req1).await;
        assert_eq!(resp1.status(), StatusCode::NO_CONTENT);

        // 2. Zmiana częstotliwości na rig-2
        let req2 = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-2/frequency")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 28_500_000 }).to_string(),
            ))
            .unwrap();
        let resp2 = call_router(&app, req2).await;
        assert_eq!(resp2.status(), StatusCode::NO_CONTENT);

        // Weryfikacja asynchronicznej propagacji i izolacji stanu
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let snap = runtime.snapshot();
            let f1 = snap
                .rigs
                .get(&r1_id)
                .and_then(|r| r.state.as_ref())
                .map(|s| s.frequency_hz);
            let f2 = snap
                .rigs
                .get(&r2_id)
                .and_then(|r| r.state.as_ref())
                .map(|s| s.frequency_hz);
            if f1 == Some(14_250_000) && f2 == Some(28_500_000) {
                break;
            }
        }

        let snap = runtime.snapshot();
        let st1 = snap.rigs.get(&r1_id).unwrap().state.as_ref().unwrap();
        let st2 = snap.rigs.get(&r2_id).unwrap().state.as_ref().unwrap();
        assert_eq!(st1.frequency_hz, 14_250_000);
        assert_eq!(st2.frequency_hz, 28_500_000);

        // 3. Załączenie PTT na rig-1
        let req_ptt1 = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/ptt")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({ "ptt": true }).to_string()))
            .unwrap();
        let resp_ptt1 = call_router(&app, req_ptt1).await;
        assert_eq!(resp_ptt1.status(), StatusCode::NO_CONTENT);

        // 4. Próba załączenia PTT na rig-2 podczas gdy rig-1 nadaje -> 409 Conflict
        let req_ptt2 = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-2/ptt")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({ "ptt": true }).to_string()))
            .unwrap();
        let resp_ptt2 = call_router(&app, req_ptt2).await;
        assert_eq!(resp_ptt2.status(), StatusCode::CONFLICT);

        // Zwolnienie PTT na rig-1
        let req_rel = Request::builder()
            .method("PUT")
            .uri("/api/v1/rigs/rig-1/ptt")
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({ "ptt": false }).to_string()))
            .unwrap();
        let resp_rel = call_router(&app, req_rel).await;
        assert_eq!(resp_rel.status(), StatusCode::NO_CONTENT);

        runtime.shutdown(Duration::from_millis(300)).await.unwrap();
    }

    #[tokio::test]
    async fn status_hides_station_and_rig_when_api_key_enabled_without_auth() {
        let mut state = test_api_state();
        state.api_key = "status-secret-key".to_string();
        state.callsign = "SP6INA".to_string();
        {
            let mut rig = state.rig_state.write().unwrap();
            rig.connected = true;
            rig.frequency_hz = 14_074_000;
            rig.mode = "FT8".to_string();
        }
        let app = build_api_router(state);

        // Bez klucza: tylko wersja i uptime, brak znaku/częstotliwości/QSO
        let resp = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 1024 * 64)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["callsign"].as_str(), Some(""));
        assert_eq!(body["frequency_hz"].as_u64(), Some(0));
        assert_eq!(body["rig_connected"].as_bool(), Some(false));

        // Z kluczem: pełny status stacji
        let resp_auth = call_router(
            &app,
            Request::builder()
                .uri("/api/v1/status")
                .header("x-api-key", "status-secret-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp_auth.status(), StatusCode::OK);
        let body_auth: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp_auth.into_body(), 1024 * 64)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body_auth["callsign"].as_str(), Some("SP6INA"));
        assert_eq!(body_auth["frequency_hz"].as_u64(), Some(14_074_000));
        assert_eq!(body_auth["rig_connected"].as_bool(), Some(true));
    }

    #[tokio::test]
    async fn post_rig_rejects_invalid_frequency_without_mutating_state() {
        let state = test_api_state();
        {
            let mut rig = state.rig_state.write().unwrap();
            rig.frequency_hz = 7_025_000;
        }
        let app = build_api_router(state.clone());

        let req = Request::builder()
            .method("POST")
            .uri("/api/v1/rig")
            .header("x-api-key", &state.api_key)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({ "frequency_hz": 0 }).to_string(),
            ))
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(state.rig_state.read().unwrap().frequency_hz, 7_025_000);
    }

    // ---- `v1.5.0` #10 (10B.1d): nagłówek `Host`, tryb bez klucza.

    const READ_PATHS: [&str; 5] = [
        "/api/v1/status",
        "/api/v1/endpoints",
        "/api/v1/qsos",
        "/api/v1/adif/export",
        "/api/v1/ws",
    ];

    fn keyless_app() -> Router {
        let mut state = test_api_state();
        state.api_key = String::new();
        build_api_router(state)
    }

    fn get_with(path: &str, headers: &[(&str, &str)]) -> Request<Body> {
        let mut builder = Request::builder().uri(path);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(Body::empty()).unwrap()
    }

    /// `Host` jest sprawdzany na każdej ścieżce, także z poprawnym kluczem i dla `/status`.
    #[tokio::test]
    async fn d_01_host_header_is_required_and_must_be_local() {
        let with_key = build_api_router(test_api_state());
        for (app, key) in [
            (with_key.clone(), Some("secret-key-123")),
            (with_key, None),
            (keyless_app(), None),
        ] {
            for path in READ_PATHS {
                let send = |hosts: &[&str]| {
                    let mut headers: Vec<(&str, &str)> =
                        hosts.iter().map(|host| ("host", *host)).collect();
                    headers.extend(key.map(|key| ("x-api-key", key)));
                    call_router_raw(&app, get_with(path, &headers))
                };
                assert_eq!(send(&[]).await.status(), 400, "{path}: no Host");
                assert_eq!(
                    send(&["127.0.0.1", "127.0.0.1"]).await.status(),
                    400,
                    "{path}: repeated Host"
                );
                for bad in [
                    "",
                    "127.0.0.1:",
                    "127.0.0.1:0",
                    "127.0.0.1:65536",
                    "127.0.0.1:+80",
                    "127.0.0.1: 80",
                    "127.0.0.1:080",
                    "localhost:8420x",
                    "localhost :80",
                    "user@localhost",
                    "::1",
                    "[::1",
                    "[::1]8420",
                    "[localhost]",
                    "a,b",
                ] {
                    assert_eq!(send(&[bad]).await.status(), 400, "{path}: {bad:?}");
                }
                for foreign in [
                    "example.com",
                    "example.com:8420",
                    "localhost.example.com",
                    "127.0.0.2",
                    "127.0.0.1.example.com",
                    "0.0.0.0:8420",
                    "192.168.1.5:8420",
                    "[::2]:8420",
                ] {
                    assert_eq!(send(&[foreign]).await.status(), 403, "{path}: {foreign}");
                }
                for local in [
                    "127.0.0.1",
                    "127.0.0.1:8420",
                    "localhost",
                    "LocalHost:65535",
                    "[::1]",
                    "[::1]:1",
                ] {
                    let status = send(&[local]).await.status();
                    // `/ws` bez uścisku dłoni to 400 z axum; pełny uścisk sprawdza test na
                    // prawdziwym gnieździe.
                    let reached =
                        status == 200 || status == 401 || (path == "/api/v1/ws" && status == 400);
                    assert!(reached, "{path}: {local} -> {status}");
                }
            }
        }
    }

    /// Drugi adres w linii żądania (forma absolutna) podlega tej samej regule.
    #[tokio::test]
    async fn d_01_absolute_request_target_must_be_local() {
        let app = build_api_router(test_api_state());
        for (uri, expected) in [
            ("http://127.0.0.1:8420/api/v1/status", 200),
            ("http://example.com/api/v1/status", 403),
        ] {
            let resp = call_router(&app, get_with(uri, &[])).await;
            assert_eq!(resp.status(), expected, "{uri}");
        }
    }

    /// Bez klucza obcy `Origin` i `cross-site` są odrzucane także przy odczycie.
    #[tokio::test]
    async fn d_01_keyless_reads_reject_foreign_pages() {
        let app = keyless_app();
        for path in READ_PATHS {
            for method in [Method::GET, Method::HEAD] {
                for headers in [
                    &[("origin", "http://example.com")][..],
                    &[("origin", "https://localhost.example.com")],
                    &[("origin", "null")],
                    &[
                        ("origin", "http://localhost"),
                        ("origin", "http://example.com"),
                    ],
                    &[("sec-fetch-site", "cross-site")],
                    &[("origin", "null"), ("sec-fetch-site", "same-origin")],
                ] {
                    let mut req = get_with(path, headers);
                    *req.method_mut() = method.clone();
                    let status = call_router(&app, req).await.status();
                    assert_eq!(status, 403, "{method} {path} {headers:?}");
                }
            }
        }
        let mut remote = get_with("/api/v1/status", &[]);
        remote.extensions_mut().insert(ConnectInfo(
            "192.168.1.50:50123".parse::<SocketAddr>().unwrap(),
        ));
        assert_eq!(call_router(&app, remote).await.status(), 403);
    }

    /// Klienci spoza przeglądarki i strony lokalne działają bez klucza jak dotąd.
    #[tokio::test]
    async fn d_01_keyless_local_clients_keep_working() {
        let app = keyless_app();
        for path in READ_PATHS.into_iter().filter(|p| *p != "/api/v1/ws") {
            for headers in [
                &[][..],
                &[("origin", "http://localhost:3000")],
                &[("origin", "http://[::1]:3000")],
                &[("sec-fetch-site", "none")],
                &[("sec-fetch-site", "same-origin")],
                &[
                    ("origin", "http://localhost:3000"),
                    ("sec-fetch-site", "cross-site"),
                ],
            ] {
                let status = call_router(&app, get_with(path, headers)).await.status();
                assert_eq!(status, 200, "{path} {headers:?}");
            }
        }
        // Zapis oznaczony `cross-site` pozostaje zabroniony także z lokalnym `Origin`.
        let mut write = get_with(
            "/api/v1/adif/import",
            &[
                ("origin", "http://localhost:3000"),
                ("sec-fetch-site", "cross-site"),
            ],
        );
        *write.method_mut() = Method::POST;
        assert_eq!(call_router(&app, write).await.status(), 403);
    }

    /// `v1.6.0` 5A (`F-LOW-05`): prawdziwy klient HTTP zrywa połączenie w połowie PTT ON.
    /// Radio wraca do odbioru, a arbiter do `Idle`. Zerwane PTT OFF też dochodzi, nawet gdy
    /// hub jest zajęty.
    #[tokio::test]
    async fn v160_http_client_that_disconnects_never_leaves_the_transmitter_on() {
        use crate::cat::tx_arbiter::TxArbiterState;
        use tokio::io::AsyncWriteExt;

        let (runtime, rig_id, log) =
            crate::cat::test_support::slow_on_runtime(Duration::from_millis(300)).await;
        let mut state = test_api_state().with_cat_runtime(runtime.clone());
        state.api_key = String::new();
        let listener = bind_api_listener(&state, 0).await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let server = RestApiServerHandle::serve(listener, state);
        // Wysyła żądanie i zrywa połączenie, zanim przyjdzie odpowiedź.
        let hang_up = async |on: bool| {
            let body = format!("{{\"ptt\":{on}}}");
            let request = format!(
                "PUT /api/v1/rigs/rig-1/ptt HTTP/1.1\r\nHost: {addr}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
            client.write_all(request.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let sent = || log.lock().unwrap().clone();
        let (on, off) = ("SetPtt(true)", "SetPtt(false)");

        hang_up(true).await;
        assert_eq!(sent(), [on], "the request must reach the radio");
        for _ in 0..200 {
            if runtime.snapshot().tx_state == TxArbiterState::Idle && sent().len() > 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(sent(), [on, off]);
        assert_eq!(runtime.snapshot().tx_state, TxArbiterState::Idle);

        runtime
            .request_tx_confirmed(rig_id, Duration::from_millis(1500))
            .await
            .unwrap();
        let busy = runtime.hub().lock().await;
        hang_up(false).await;
        assert_eq!(sent(), [on, off, on, off]);
        drop(busy);
        server.stop(Duration::from_secs(2)).await;
    }

    /// `v1.6.0` 7A: nieudane ON z REST kończy się OFF, bez drugiego żądania klienta. Dotyczy
    /// obu dróg: stanu PTT i transakcji nadawania.
    #[tokio::test]
    async fn v160_failed_on_from_rest_ends_with_ptt_off() {
        use crate::cat::tx_arbiter::TxArbiterState;
        for (method, path) in [
            (Method::PUT, "/api/v1/rigs/rig-1/ptt"),
            (Method::POST, "/api/v1/rig"),
        ] {
            let (runtime, _rig, log) = crate::cat::test_support::failing_on_runtime().await;
            let app = build_api_router(test_api_state().with_cat_runtime(runtime.clone()));
            let request = rig_request(method, path, &serde_json::json!({ "ptt": true }));
            let response = call_router(&app, request).await;
            assert!(!response.status().is_success(), "{path}: {response:?}");
            tokio::time::sleep(Duration::from_millis(300)).await;
            let sent = log.lock().unwrap().clone();
            assert_eq!(sent, ["SetPtt(true)", "SetPtt(false)"], "{path}");
            assert_eq!(runtime.snapshot().tx_state, TxArbiterState::Idle, "{path}");
        }
    }

    /// Prawdziwe gniazdo: uścisk dłoni WebSocket bez klucza działa dla klienta lokalnego,
    /// a ze strony obcego pochodzenia jest odrzucany.
    #[tokio::test]
    async fn d_01_websocket_handshake_checks_host_and_origin() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut state = test_api_state();
        state.api_key = String::new();
        let listener = bind_api_listener(&state, 0).await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let server = RestApiServerHandle::serve(listener, state);
        for (extra, expected) in [
            (format!("Host: {addr}\r\n"), "101"),
            (
                format!("Host: {addr}\r\nOrigin: http://localhost:3000\r\n"),
                "101",
            ),
            (
                format!("Host: {addr}\r\nOrigin: http://example.com\r\n"),
                "403",
            ),
            (format!("Host: {addr}\r\nOrigin: null\r\n"), "403"),
            (
                format!("Host: {addr}\r\nSec-Fetch-Site: cross-site\r\n"),
                "403",
            ),
            (format!("Host: example.com:{}\r\n", addr.port()), "403"),
            (String::new(), "400"),
            (format!("Host: {addr}\r\nHost: {addr}\r\n"), "400"),
        ] {
            let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
            let request = format!(
                "GET /api/v1/ws HTTP/1.1\r\n{extra}Connection: Upgrade\r\nUpgrade: websocket\r\n\
                 Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            );
            socket.write_all(request.as_bytes()).await.unwrap();
            let mut head = [0u8; 12];
            tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut head))
                .await
                .expect("reply in time")
                .unwrap();
            let head = String::from_utf8_lossy(&head);
            assert_eq!(head, format!("HTTP/1.1 {expected}"), "{extra:?}");
        }
        server.stop(Duration::from_secs(2)).await;
    }

    // ---- `v1.5.0` #7 (7B.2): keyset `GET /api/v1/qsos` (cursor, X-Next-Cursor, 400, 503).

    fn v150_seed(state: &ApiState, count: u32) {
        let db = state.db.legacy_writer().lock().unwrap();
        for n in 0..count {
            let mut q = QsoRecord::new(format!("SP{}K{n}", n % 5), "20m", "CW");
            q.qso_date = if n % 6 == 0 {
                "20260230".to_string()
            } else {
                format!("2026{:02}{:02}", 1 + n % 12, 1 + n % 28)
            };
            q.time_on = format!("{:02}0000", n % 4);
            q.comment = Some(if n % 3 == 0 { "keyset text" } else { "x" }.to_string());
            q.journal_id = Some("DEFAULT".to_string());
            db.insert_qso(&q).unwrap();
        }
    }

    async fn v150_get(app: &Router, uri: &str) -> (StatusCode, Option<String>, Vec<i64>) {
        let resp = call_router(
            app,
            Request::builder()
                .uri(uri)
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        let status = resp.status();
        let next = resp
            .headers()
            .get(NEXT_CURSOR_HEADER)
            .map(|v| v.to_str().unwrap().to_string());
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let ids = if status == StatusCode::OK {
            let rows: Vec<QsoRecord> = serde_json::from_slice(&bytes).unwrap();
            rows.iter().map(|q| q.id.unwrap()).collect()
        } else {
            Vec::new()
        };
        (status, next, ids)
    }

    /// `10B.1a` (`C-05`, `A-LOW-01`): `\0` w `callsign`, zbyt długi tekst i zbyt wiele wartości
    /// `band` / `mode` to `400` (wcześniej `\0` dawał błąd SQLite → `500`), także w eksporcie
    /// ADIF; dopuszczalne granice działają.
    #[tokio::test]
    async fn c_05_api_rejects_control_characters_long_text_and_too_many_values() {
        use crate::core::database::qso_store::MAX_SEARCH_TEXT_CHARS;
        use crate::core::database::search::MAX_FILTER_VALUES;
        let state = test_api_state();
        v150_seed(&state, 10);
        let app = build_api_router(state.clone());
        let many = |n: usize| {
            (0..n)
                .map(|i| format!("{i}m"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let long = "A".repeat(MAX_SEARCH_TEXT_CHARS + 1);
        let ok_long = "A".repeat(MAX_SEARCH_TEXT_CHARS);
        for (query, expected) in [
            ("callsign=SP6%00INA".to_string(), StatusCode::BAD_REQUEST),
            ("callsign=abc%01def".to_string(), StatusCode::BAD_REQUEST),
            (format!("callsign={long}"), StatusCode::BAD_REQUEST),
            (format!("callsign={ok_long}"), StatusCode::OK),
            (
                format!("band={}", many(MAX_FILTER_VALUES + 1)),
                StatusCode::BAD_REQUEST,
            ),
            (
                format!("mode={}", many(MAX_FILTER_VALUES + 1)),
                StatusCode::BAD_REQUEST,
            ),
            (format!("band={}", many(MAX_FILTER_VALUES)), StatusCode::OK),
            ("callsign=keyset".to_string(), StatusCode::OK),
        ] {
            let (status, _, _) = v150_get(&app, &format!("/api/v1/qsos?{query}")).await;
            assert_eq!(status, expected, "GET /api/v1/qsos?{query}");
            let resp = call_router(
                &app,
                Request::builder()
                    .uri(format!("/api/v1/adif/export?{query}"))
                    .header("x-api-key", "secret-key-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            assert_eq!(resp.status(), expected, "GET /api/v1/adif/export?{query}");
        }
    }

    /// `10B.1a` (`C-05`): błąd SQLite i treść paniki nie trafiają do klienta (tylko do logu).
    #[test]
    fn c_05_db_status_hides_internal_details() {
        let sqlite = DbError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
            Some("no such column: secret_schema_column".to_string()),
        ));
        let panicked = DbError::Panicked("boom at /home/jan/src/db.rs:12".to_string());
        for error in [sqlite, panicked, DbError::Reentrant] {
            let (status, body) = db_status(&error);
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(body, DB_INTERNAL_ERROR_BODY);
        }
        for error in [DbError::Busy, DbError::Suspended, DbError::Closed] {
            let (status, body) = db_status(&error);
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(body, error.to_string(), "fixed, detail-free message");
        }
    }

    #[tokio::test]
    async fn v150_api_keyset_cursor_walks_the_whole_result_and_keeps_the_v1_shape() {
        let state = test_api_state();
        v150_seed(&state, 120);
        let app = build_api_router(state.clone());
        for query in ["", "&band=20m", "&callsign=keyset", "&callsign=K1"] {
            let full: Vec<i64> = {
                let db = state.db.legacy_writer().lock().unwrap();
                let mut filter = AdvancedQsoFilter {
                    journal_id: Some("DEFAULT".into()),
                    ..Default::default()
                };
                if let Some(text) = query.strip_prefix("&callsign=") {
                    filter.callsign_query = Some(text.to_string());
                }
                db.search_qsos_advanced(&filter)
                    .unwrap()
                    .iter()
                    .map(|q| q.id.unwrap())
                    .collect()
            };
            // Bez kursora: dotychczasowa strona (goła tablica) + nagłówek, gdy jest dalej.
            let (status, mut next, first) =
                v150_get(&app, &format!("/api/v1/qsos?limit=7{query}")).await;
            assert_eq!(status, StatusCode::OK);
            let mut walked = first.clone();
            while let Some(cursor) = next {
                let (status, more, page) = v150_get(
                    &app,
                    &format!("/api/v1/qsos?limit=7&cursor={cursor}{query}"),
                )
                .await;
                assert_eq!(status, StatusCode::OK);
                assert!(!page.is_empty(), "no empty page behind a cursor");
                walked.extend(page);
                next = more;
            }
            assert_eq!(walked, full, "cursor walk {query}");
            // Tryb offset: ta sama treść co strona SQL; nagłówek tylko gdy jest następny wiersz.
            let (_, next, page) =
                v150_get(&app, &format!("/api/v1/qsos?limit=7&offset=7{query}")).await;
            assert_eq!(
                page,
                full.iter().skip(7).take(7).copied().collect::<Vec<_>>()
            );
            assert_eq!(next.is_some(), full.len() > 14);
        }
        // Dokładna wielokrotność: 120 QSO, strona 60 — druga strona bez nagłówka.
        let (_, next, page) = v150_get(&app, "/api/v1/qsos?limit=60").await;
        assert_eq!(page.len(), 60);
        let (_, last, page) = v150_get(
            &app,
            &format!("/api/v1/qsos?limit=60&cursor={}", next.unwrap()),
        )
        .await;
        assert_eq!(page.len(), 60);
        assert_eq!(last, None, "no cursor to an empty page");
    }

    #[tokio::test]
    async fn v150_api_keyset_rejects_bad_cursors_and_cursor_with_offset() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let state = test_api_state();
        v150_seed(&state, 10);
        let app = build_api_router(state);
        let (_, next, _) = v150_get(&app, "/api/v1/qsos?limit=3").await;
        let good = next.unwrap();
        let enc = |s: &str| URL_SAFE_NO_PAD.encode(s);
        for (uri, why) in [
            (
                format!("/api/v1/qsos?cursor={good}&offset=0"),
                "cursor + offset=0",
            ),
            (
                format!("/api/v1/qsos?cursor={good}&offset=3"),
                "cursor + offset",
            ),
            ("/api/v1/qsos?cursor=%%%".to_string(), "not base64"),
            (format!("/api/v1/qsos?cursor={good}="), "padding"),
            (format!("/api/v1/qsos?cursor={}", enc("v2:1:1")), "prefix"),
            (format!("/api/v1/qsos?cursor={}", enc("v1:abc:1")), "chrono"),
            (
                format!("/api/v1/qsos?cursor={}", enc("v1:+5:1")),
                "non-canonical",
            ),
            (format!("/api/v1/qsos?cursor={}", enc("v1:N:0")), "id 0"),
            (
                format!("/api/v1/qsos?cursor={}", enc("v1:N:-4")),
                "negative id",
            ),
            (
                format!("/api/v1/qsos?cursor={}", enc("v1:5:7:9")),
                "extra field",
            ),
            (format!("/api/v1/qsos?cursor={}", enc("v1:5")), "missing id"),
        ] {
            let (status, _, _) = v150_get(&app, &uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
        }
        assert_eq!(decode_cursor(&good).map(encode_cursor), Ok(good));
        let tail = QsoCursor {
            chrono: None,
            id: 42,
        };
        assert_eq!(decode_cursor(&encode_cursor(tail)), Ok(tail));
    }

    #[tokio::test]
    async fn v150_api_keyset_maps_a_suspended_handle_to_503() {
        let dir = tempfile::tempdir().unwrap();
        let db = LogDatabase::open(dir.path().join("log.db")).unwrap();
        let state = ApiState::new(
            DbHandle::new(Arc::new(Mutex::new(db))),
            "SP6INA".to_string(),
            Arc::new(Mutex::new(Vec::new())),
            "secret-key-123".to_string(),
            EventBus::default(),
        );
        v150_seed(&state, 5);
        let app = build_api_router(state.clone());
        let (status, _, page) = v150_get(&app, "/api/v1/qsos?limit=2").await;
        assert_eq!((status, page.len()), (StatusCode::OK, 2));
        let guard = state
            .db
            .suspend_for_file_swap(std::time::Duration::from_secs(5))
            .unwrap();
        let (status, _, _) = v150_get(&app, "/api/v1/qsos?limit=2").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        guard.resume().unwrap();
        let (status, _, _) = v150_get(&app, "/api/v1/qsos?limit=2").await;
        assert_eq!(status, StatusCode::OK);
    }

    /// `10B.1h` (`F-MED-18`): wspólny stan API opisuje radio aktywnego odbioru; bez warstwy CAT
    /// albo bez wybranego radia — `rig-1`.
    #[test]
    fn f_med_18_rig_state_follows_the_active_rig_only() {
        let rig1 = RigId::new("rig-1").unwrap();
        let rig2 = RigId::new("rig-2").unwrap();
        assert!(mirrors_rig_state(None, &rig1));
        assert!(!mirrors_rig_state(None, &rig2));
        let mut snapshot = crate::cat::hub::RigHub::new().snapshot();
        assert!(mirrors_rig_state(Some(&snapshot), &rig1));
        snapshot.active_rx = Some(crate::cat::routing::RigTarget::rig_only(rig2.clone()));
        assert!(mirrors_rig_state(Some(&snapshot), &rig2));
        assert!(!mirrors_rig_state(Some(&snapshot), &rig1));
    }

    /// `10B.1h` (`F-MED-18`): `limit`/`offset` ponad `i64` to błąd 400, a nie eksport całości.
    #[tokio::test]
    async fn f_med_18_export_rejects_page_bounds_beyond_i64() {
        let app = build_api_router(test_api_state());
        for query in [
            "limit=9223372036854775808",
            "offset=18446744073709551615&limit=1",
        ] {
            let req = Request::builder()
                .method("GET")
                .uri(format!("/api/v1/adif/export?{query}"))
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                call_router(&app, req).await.status(),
                StatusCode::BAD_REQUEST,
                "{query}"
            );
        }
    }

    /// `10B.1h` (`F-MED-18`): eksport z filtrem zachowuje pola spoza schematu (`qso_extra`).
    #[tokio::test]
    async fn f_med_18_filtered_export_keeps_extra_fields() {
        let state = test_api_state();
        let mut qso = QsoRecord::new("DL1ABC", "20m", "CW");
        qso.journal_id = Some("DEFAULT".to_string());
        qso.extra_fields = vec![("MY_CUSTOM".to_string(), "kept".to_string())];
        state.db.write(move |db| db.insert_qso(&qso)).await.unwrap();
        let app = build_api_router(state);
        let req = Request::builder()
            .method("GET")
            .uri("/api/v1/adif/export?callsign=DL1ABC")
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("<MY_CUSTOM:4>kept"), "{text}");
    }

    /// `5B`: eksport REST podaje znak dziennika przy QSO zapisanym bez własnego znaku.
    #[tokio::test]
    async fn v160_5b_export_names_the_station_of_old_qsos() {
        let state = test_api_state();
        state
            .db
            .write(|db| {
                let mut home = db.get_journal("DEFAULT")?.unwrap();
                home.station_callsign = "SP6INA".into();
                db.update_journal(&home)?;
                db.insert_qso(&QsoRecord::new("DL1ABC", "20m", "CW"))
            })
            .await
            .unwrap();
        let app = build_api_router(state);
        for query in ["", "?limit=5", "?callsign=DL1ABC"] {
            let req = Request::builder()
                .uri(format!("/api/v1/adif/export{query}"))
                .header("x-api-key", "secret-key-123")
                .body(Body::empty())
                .unwrap();
            let body = call_router(&app, req).await.into_body();
            let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
            let text = String::from_utf8_lossy(&body);
            assert!(
                text.contains("<STATION_CALLSIGN:6>SP6INA"),
                "{query}: {text}"
            );
        }
    }

    async fn v160_export(app: &Router, query: &str) -> Vec<QsoRecord> {
        let req = Request::builder()
            .uri(format!("/api/v1/adif/export{query}"))
            .header("x-api-key", "secret-key-123")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(app, req).await;
        assert_eq!(resp.status(), StatusCode::OK, "{query}");
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await;
        let text = String::from_utf8(body.unwrap().to_vec()).unwrap();
        adif::parse_adif(&text)
    }

    /// `R3-LOW-02`: każda strona eksportu ma pola dodatkowe, a `offset` działa z filtrem, bez
    /// filtra i bez `limit`. Strona bez filtra idzie jak dotąd od najnowszego QSO.
    #[tokio::test]
    async fn v160_5b_every_export_page_keeps_extra_fields_and_the_offset() {
        let state = test_api_state();
        let write = state.db.write(|db| {
            for n in 0..7 {
                let band = if n == 3 { "40m" } else { "20m" };
                let mut qso = QsoRecord::new(format!("DL{n}ABC"), band, "CW");
                qso.journal_id = Some("DEFAULT".to_string());
                (qso.qso_date, qso.time_on) = ("20261018".into(), format!("1{n}0000"));
                qso.extra_fields = vec![("MY_CUSTOM".to_string(), format!("nr {n}"))];
                db.insert_qso(&qso)?;
            }
            Ok(())
        });
        write.await.unwrap();
        let app = build_api_router(state);
        for filter in ["", "band=20m&"] {
            let mut all = v160_export(&app, &format!("?{filter}")).await;
            assert_eq!(all.len(), if filter.is_empty() { 7 } else { 6 });
            assert!(all.iter().all(|qso| {
                let extra = qso
                    .extra_fields
                    .iter()
                    .find(|(name, _)| name == "MY_CUSTOM");
                extra.is_some_and(|(_, value)| value[3..] == qso.callsign[2..3])
            }));
            if filter.is_empty() {
                assert_eq!(v160_export(&app, "?offset=0").await, all);
                all.reverse();
            }
            for (page, range) in [
                ("limit=2", 0..2),
                ("limit=2&offset=2", 2..4),
                ("offset=5", 5..all.len()),
                ("limit=50&offset=1", 1..all.len()),
                ("limit=2&offset=50", 0..0),
            ] {
                let got = v160_export(&app, &format!("?{filter}{page}")).await;
                assert_eq!(got, all[range], "{filter}{page}");
            }
        }
    }

    /// `F-LOW-08`: schemat `Bearer` bez rozróżniania wielkości liter, w bramce i w `/status`.
    #[tokio::test]
    async fn v160_5b_the_bearer_scheme_ignores_case() {
        let app = build_api_router(test_api_state());
        for (auth, ok) in [
            ("Bearer secret-key-123", true),
            ("BEARER secret-key-123", true),
            ("bEaReR  secret-key-123", true),
            ("Basic secret-key-123", false),
            ("Bearersecret-key-123", false),
            ("Bearer secret-key-12", false),
            ("Bearer secret-key-1234", false),
            ("Bearer SECRET-KEY-123", false),
            ("Bearer ", false),
        ] {
            let ask = |path: &str| {
                Request::builder()
                    .uri(path)
                    .header(header::AUTHORIZATION, auth)
                    .body(Body::empty())
                    .unwrap()
            };
            let resp = call_router(&app, ask("/api/v1/qsos")).await;
            assert_eq!(resp.status() == StatusCode::OK, ok, "{auth}");
            let resp = call_router(&app, ask("/api/v1/status")).await;
            let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await;
            let status: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
            assert_eq!(status["callsign"] != "", ok, "{auth}: {status}");
        }
    }

    /// `F-LOW-08`: z kilku nagłówków `Origin` każdy musi być dozwolony.
    #[tokio::test]
    async fn v160_5b_every_origin_header_must_be_allowed() {
        let app = build_api_router(test_api_state());
        let (local, other) = ("http://localhost:3000", "http://example.com");
        for (origins, allowed) in [
            (vec![local], true),
            (vec![local, "http://127.0.0.1:8080"], true),
            (vec![local, other], false),
            (vec![other, local], false),
            (vec![local, "null"], false),
            (vec![], false),
        ] {
            for method in ["GET", "OPTIONS"] {
                let mut req = Request::builder()
                    .method(method)
                    .uri("/api/v1/status")
                    .body(Body::empty())
                    .unwrap();
                for origin in &origins {
                    let value = HeaderValue::from_static(origin);
                    req.headers_mut().append(header::ORIGIN, value);
                }
                let resp = call_router(&app, req).await;
                let sent = resp.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN);
                let expected = allowed.then(|| origins[0]);
                assert_eq!(
                    sent.map(|v| v.to_str().unwrap()),
                    expected,
                    "{method} {origins:?}"
                );
            }
        }
    }

    /// Żądanie z kluczem; zwraca kod i treść JSON albo tekst.
    async fn ask(
        app: &Router,
        method: &str,
        uri: &str,
        body: impl Into<Body>,
    ) -> (StatusCode, serde_json::Value) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-api-key", "secret-key-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.into())
            .unwrap();
        let resp = call_router(app, req).await;
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
        });
        (status, body)
    }

    fn with_active_journal(id: &str) -> ApiState {
        let state = test_api_state();
        let id = id.to_string();
        state
            .db
            .write_blocking(move |db| {
                let mut journal = db.get_journal("DEFAULT")?.unwrap();
                journal.id.clone_from(&id);
                journal.name.clone_from(&id);
                db.create_journal(&journal)?;
                db.set_active_journal(&id)
                    .map_err(|_| rusqlite::Error::InvalidQuery)
            })
            .unwrap();
        state
    }

    /// `B15` (`D-07-MED-01`, `G-07-HIGH-02`): QSO bez dziennika trafia do aktywnego, a nieznany
    /// dziennik jest odmową z powodem.
    #[tokio::test]
    async fn v160_7b_a_posted_contact_goes_to_the_active_journal() {
        let state = with_active_journal("PORTABLE");
        let db = state.db.clone();
        let app = build_api_router(state);
        let qso = |call: &str, journal: serde_json::Value| {
            let mut qso = serde_json::json!({
                "callsign": call, "band": "20m", "mode": "CW",
                "qso_date": "20261228", "time_on": "120000",
            });
            if journal != "none" {
                qso["journal_id"] = journal;
            }
            qso.to_string()
        };
        for (call, journal, expected) in [
            ("DL1ABC", "none".into(), "PORTABLE"),
            ("DL2ABC", serde_json::Value::Null, "PORTABLE"),
            ("DL3ABC", "DEFAULT".into(), "DEFAULT"),
        ] {
            let (status, body) = ask(&app, "POST", "/api/v1/qsos", qso(call, journal)).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(body["journal_id"], expected, "{call}");
        }
        let (_, listed) = ask(&app, "GET", "/api/v1/qsos", "").await;
        assert_eq!(listed.as_array().unwrap().len(), 2);

        let (status, body) = ask(&app, "POST", "/api/v1/qsos", qso("DL4ABC", "BRAK".into())).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.as_str().unwrap().contains("BRAK"), "{body}");
        let adif = "<CALL:6>DL5ABC <BAND:3>20m <MODE:2>CW <QSO_DATE:8>20261228 \
                    <TIME_ON:6>120000 <EOR>";
        let uri = "/api/v1/adif/import?journal_id=BRAK";
        let (status, _) = ask(&app, "POST", uri, adif).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(db.read_blocking(LogDatabase::count_all).unwrap(), 3);
    }

    /// `D-07-MED-02`: zwykły dziennik ma więcej niż 2 MiB. Ponad limit jest powód i rada.
    #[tokio::test]
    async fn v160_7b_a_large_adif_is_imported() {
        let app = build_api_router(test_api_state());
        let record = |n: usize| {
            format!(
                "<CALL:6>DL{}ABC <BAND:3>20m <MODE:2>CW <QSO_DATE:8>20261228 \
                 <TIME_ON:6>12000{} <COMMENT:300000>{}<EOR>",
                n % 10,
                n % 10,
                "x".repeat(300_000)
            )
        };
        let adif: String = (0..10).map(record).collect();
        assert!(adif.len() > 2_900_000);
        let (status, body) = ask(&app, "POST", "/api/v1/adif/import", adif).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["imported"], 10, "{body}");

        let huge = " ".repeat(ADIF_BODY_LIMIT + 1);
        let (status, body) = ask(&app, "POST", "/api/v1/adif/import", huge).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(body.as_str().unwrap().contains("64 MiB"), "{body}");
        let huge = " ".repeat(QSO_BODY_LIMIT + 1);
        let (status, body) = ask(&app, "POST", "/api/v1/qsos", huge).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(body.as_str().unwrap().contains("8 MiB"), "{body}");
    }

    /// `D-07-MED-03`: stan bez klucza mówi, że go brakuje, zamiast udawać pusty dziennik.
    #[tokio::test]
    async fn v160_7b_a_status_without_the_key_says_so() {
        let app = build_api_router(test_api_state());
        let open = Request::builder()
            .uri("/api/v1/status")
            .body(Body::empty())
            .unwrap();
        let resp = call_router(&app, open).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.starts_with("{\"authenticated\":false,\"message\":"),
            "{text}"
        );
        assert!(text.contains("X-Api-Key"));
        let (_, body) = ask(&app, "GET", "/api/v1/status", "").await;
        assert_eq!(body["authenticated"], true);
        assert_eq!(body.get("message"), None);
    }

    /// `D-07-MED-05`: tylko pewny odbiór to `ptt: false`; nadawanie z mikrofonu też jest widoczne.
    #[test]
    fn v160_7b_an_unsure_transmitter_is_not_reported_as_receiving() {
        use crate::cat::routing::RigCommandId;
        use crate::cat::tx_arbiter::TxUnknownReason;
        let (one, two) = (RigId::new("rig-1").unwrap(), RigId::new("rig-2").unwrap());
        let command_id = RigCommandId::new(7);
        let unknown = |rig_id: Option<&RigId>| TxArbiterState::Unknown {
            rig_id: rig_id.cloned(),
            reason: TxUnknownReason::ReleaseTimeout,
        };
        let releasing = TxArbiterState::Releasing {
            rig_id: one.clone(),
            command_id,
        };
        let owned = TxArbiterState::Owned {
            rig_id: one.clone(),
            command_id,
        };
        for (tx, rig, reported, expected) in [
            (&TxArbiterState::Idle, &one, false, PttState::Off),
            (&TxArbiterState::Idle, &one, true, PttState::External),
            (&owned, &one, true, PttState::On),
            (&owned, &two, false, PttState::Off),
            (&releasing, &one, false, PttState::Releasing),
            (&unknown(Some(&one)), &one, false, PttState::Unknown),
            (&unknown(Some(&one)), &two, false, PttState::Off),
            (&unknown(None), &two, false, PttState::Unknown),
        ] {
            let state = PttState::of(tx, rig, reported);
            assert_eq!(state, expected, "{tx:?} {rig}");
            assert_eq!(state.may_transmit(), expected != PttState::Off);
        }
    }

    /// `G-07-MED-05`: polecenie dla radia nadawczego nie zmienia stanu radia odbiorczego. Sama
    /// szerokość filtru niczego nie wysyła, więc niczego nie zmienia.
    #[tokio::test]
    async fn v160_7b_a_command_for_the_other_radio_leaves_the_shared_state() {
        use crate::cat::hub::RigHub;
        use crate::cat::routing::RigTarget;
        use crate::cat::service::RigService;
        let mut hub = RigHub::new();
        for (id, freq) in [("rig-1", 14_025_000), ("rig-2", 7_025_000)] {
            let id = RigId::new(id).unwrap();
            let backend = SimpleMockBackend {
                freq,
                mode: "CW".to_string(),
                ptt: false,
            };
            let (service, mut handle) =
                RigService::spawn(id.clone(), Box::new(backend), Duration::from_millis(20));
            handle.attach_join_handle(tokio::spawn(service.run()));
            hub.register_rig(id, handle).unwrap();
        }
        let mut runtime = CatRuntime::with_hub(hub);
        runtime.set_active_rx(RigTarget::rig_only(RigId::new("rig-1").unwrap()));
        runtime.set_active_tx(RigTarget::rig_only(RigId::new("rig-2").unwrap()));
        for _ in 0..200 {
            let snap = runtime.snapshot();
            if snap.active_tx.is_some() && snap.rigs.values().all(|rig| rig.state.is_some()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let state = test_api_state().with_cat_runtime(runtime.clone());
        state.rig_state.write().unwrap().frequency_hz = 14_025_000;
        let mut events = state.events.subscribe();
        let app = build_api_router(state);
        let body = serde_json::json!({ "frequency_hz": 7_030_000 }).to_string();
        let (status, answer) = ask(&app, "POST", "/api/v1/rig", body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["frequency_hz"], 7_030_000);
        let (_, shared) = ask(&app, "GET", "/api/v1/rig", "").await;
        assert_eq!(shared["frequency_hz"], 14_025_000);
        assert_eq!(shared["ptt_state"], "off");
        assert!(events.try_recv().is_err(), "no event about the other radio");
        runtime.set_active_tx(RigTarget::rig_only(RigId::new("rig-1").unwrap()));
        let body = serde_json::json!({ "passband_hz": 500 }).to_string();
        let (status, answer) = ask(&app, "POST", "/api/v1/rig", body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["passband_hz"], shared["passband_hz"]);
        runtime.shutdown(Duration::from_millis(300)).await.unwrap();
    }

    /// `RG-3-LOW-01`: nieznany stan nadawania widać też bez aktywnego radia, a odpowiedź na
    /// polecenie mówi o radiu, którego dotyczyło.
    #[test]
    fn v160_7c_an_unknown_transmitter_is_told_without_a_chosen_radio() {
        use crate::cat::routing::RigCommandId;
        use crate::cat::tx_arbiter::TxUnknownReason;
        let (one, two) = (RigId::new("rig-1").unwrap(), RigId::new("rig-2").unwrap());
        let mut snap = CatRuntime::new().snapshot();
        assert!(snap.active_rx.is_none());
        assert_eq!(PttState::from_hub(Some(&snap), None, false), PttState::Off);
        snap.tx_state = TxArbiterState::Unknown {
            rig_id: Some(one.clone()),
            reason: TxUnknownReason::ReleaseTimeout,
        };
        let state = |rig: Option<&RigId>| PttState::from_hub(Some(&snap), rig, false);
        assert_eq!(state(None), PttState::Unknown);
        assert_eq!(state(Some(&one)), PttState::Unknown);
        assert_eq!(state(Some(&two)), PttState::Off);
        snap.tx_state = TxArbiterState::Releasing {
            rig_id: two.clone(),
            command_id: RigCommandId::new(7),
        };
        let state = PttState::from_hub(Some(&snap), Some(&two), false);
        assert_eq!(state, PttState::Releasing);
    }
}
