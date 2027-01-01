// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Club Log: REST API v1 z tokenem oraz starsza wysyłka pliku dla ustawień sprzed `v1.6.0` #4.
//!
//! Źródła i to, czego opis serwisu nie mówi: `docs/CLOUD_SERVICES_CONTRACT.md`. Trzy zasady:
//!
//! - każde żądanie przechodzi przez wspólny licznik [`Budget`]: po odmowie albo po wyczerpaniu
//!   limitu program nie wysyła już nic, bo seria takich żądań kończy się blokadą adresu,
//! - `User-Agent` z nazwą programu i znakiem konta wychodzi tylko do Club Log i tylko wtedy, gdy
//!   operator podał ten znak,
//! - program tylko dopisuje do logu; niczego w nim nie usuwa.

use crate::cloud::classify::{self, Reply};
use crate::core::adif::AdifEngine;
use crate::core::confirm_sync::RemoteConfirmation;
use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use crate::core::upload_outcome::SendOutcome;
use serde_json::{Value, json};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Starsza wysyłka pliku ADIF (e-mail, hasło i klucz).
pub(crate) const CLUBLOG_UPLOAD_URL: &str = "https://clublog.org/putlogs.php";
/// REST API v1 (token).
pub(crate) const CLUBLOG_API_URL: &str = "https://clublog.org/api/v1";
/// Najwięcej QSO w jednym `POST /qso/batch`.
pub const CLUBLOG_API_BATCH: usize = 100;

const TIMEOUT_SECS: u64 = 60;
const FILE_TIMEOUT_SECS: u64 = 600;

/// Wysyła plik ADIF do Club Log: jeden POST bez ponawiania i bez przekierowań. Plik jest
/// dopisywany do logu; niczego w nim nie usuwa.
pub async fn send_file(
    endpoint: &str,
    callsign: &str,
    email: &str,
    password: &str,
    api_key: &str,
    adif: &str,
) -> SendOutcome {
    let file =
        reqwest::multipart::Part::bytes(adif.as_bytes().to_vec()).file_name("clublog_upload.adi");
    let form = reqwest::multipart::Form::new()
        .text("email", email.trim().to_string())
        .text("password", password.to_string())
        .text("callsign", callsign.trim().to_uppercase())
        .text("api", api_key.trim().to_string())
        .part("file", file);
    let request = crate::core::http::http_client_no_redirect(TIMEOUT_SECS)
        .post(endpoint)
        .multipart(form);
    match classify::exchange(request, &[password, api_key]).await {
        Ok(reply) => classify::clublog_file(&reply),
        Err(outcome) => outcome,
    }
}

/// Dostęp przez token. `Debug` go nie pokazuje.
#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    token: String,
    account_call: String,
    log_call: String,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access")
            .field("token", &"<redacted>")
            .field("account_call", &self.account_call)
            .field("log_call", &self.log_call)
            .finish()
    }
}

/// Znak krótkofalowca wielkimi literami; `None`, gdy tekst nim nie jest.
fn callsign(text: &str) -> Option<String> {
    let call = text.trim().to_ascii_uppercase();
    let fits = (3..=20).contains(&call.len())
        && call.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        && call.chars().any(|c| c.is_ascii_digit())
        && call.chars().any(|c| c.is_ascii_alphabetic());
    fits.then_some(call)
}

impl Access {
    /// `None`, gdy brakuje tokenu, znaku konta albo znaku logu.
    #[must_use]
    pub fn new(token: &str, account_call: &str, log_call: &str) -> Option<Self> {
        let token = token.trim();
        let usable = !token.is_empty() && token.chars().all(|c| c.is_ascii_graphic());
        Some(Self {
            token: usable.then(|| token.to_string())?,
            account_call: callsign(account_call)?,
            log_call: callsign(log_call)?,
        })
    }

    /// Znak logu, do którego idą QSO.
    #[must_use]
    pub fn log_call(&self) -> &str {
        &self.log_call
    }

    /// Club Log wymaga nazwy programu, wersji i znaku konta, do którego należy token.
    fn user_agent(&self) -> String {
        format!(
            "SPLogbook/{} ({})",
            env!("CARGO_PKG_VERSION"),
            self.account_call
        )
    }
}

/// Rodzaj żądania: wysyłki QSO mają osobny limit dobowy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    General,
    Upload,
}

/// Limity z opisu serwisu; odpowiedź może je zmienić.
const PER_MINUTE: u64 = 60;
const GENERAL_PER_DAY: u64 = 500;
const UPLOADS_PER_DAY: u64 = 10_000;
const DAY_SECS: u64 = 86_400;

#[derive(Default)]
struct Counters {
    /// Minuta UTC i liczba żądań w niej.
    minute: (u64, u64),
    /// Doba UTC, żądania ogólne i wysyłki QSO.
    day: (u64, [u64; 2]),
    /// Serwis prosił o przerwę do tej chwili.
    closed_until: u64,
    /// Odmowa i dostęp, którego dotyczyła.
    refused: Option<(Access, String)>,
}

/// Wspólny licznik żądań do Club Log: kolejka, pobory i okno liczą razem. Minuta i doba są
/// według UTC, jak w serwisie. Po ponownym starcie programu liczby poprawia pierwsza odpowiedź.
#[derive(Default)]
pub struct Budget(Mutex<Counters>);

impl std::fmt::Debug for Budget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Budget").finish_non_exhaustive()
    }
}

/// Nagłówki `X-RateLimit-*` odpowiedzi.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RateHeaders {
    remaining: Option<u64>,
    remaining_day: Option<u64>,
    /// `qso-uploads` albo `general`; bez niego liczy się rodzaj żądania.
    scope: Option<Kind>,
}

impl RateHeaders {
    fn read(headers: &reqwest::header::HeaderMap) -> Self {
        let text = |name: &str| headers.get(name)?.to_str().ok().map(str::trim);
        let number = |name: &str| text(name)?.parse().ok();
        Self {
            remaining: number("x-ratelimit-remaining"),
            remaining_day: number("x-ratelimit-remaining-day"),
            scope: match text("x-ratelimit-scope") {
                Some("qso-uploads") => Some(Kind::Upload),
                Some("general") => Some(Kind::General),
                _ => None,
            },
        }
    }
}

const fn day_limit(kind: Kind) -> u64 {
    match kind {
        Kind::General => GENERAL_PER_DAY,
        Kind::Upload => UPLOADS_PER_DAY,
    }
}

impl Budget {
    fn lock(&self) -> MutexGuard<'_, Counters> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Liczy żądanie albo mówi, dlaczego nie wolno go wysłać.
    fn admit(&self, kind: Kind, access: &Access, now: u64) -> Result<(), SendOutcome> {
        let mut counters = self.lock();
        if let Some((refused, reason)) = &counters.refused
            && refused == access
        {
            return Err(SendOutcome::Suspend(reason.clone()));
        }
        let later = |until: u64, why: &str| {
            Err(SendOutcome::TooEarly {
                reason: format!("Club Log: {why}"),
                retry_after: Some(until.saturating_sub(now).max(1)),
            })
        };
        if counters.closed_until > now {
            return later(counters.closed_until, "Retry-After");
        }
        let (minute, day) = (now / 60, now / DAY_SECS);
        if counters.minute.0 != minute {
            counters.minute = (minute, 0);
        }
        if counters.day.0 != day {
            counters.day = (day, [0, 0]);
        }
        if counters.day.1[kind as usize] >= day_limit(kind) {
            let why = format!("{} / 24 h", day_limit(kind));
            return later((day + 1) * DAY_SECS, &why);
        }
        if counters.minute.1 >= PER_MINUTE {
            return later((minute + 1) * 60, &format!("{PER_MINUTE} / min"));
        }
        counters.minute.1 += 1;
        counters.day.1[kind as usize] += 1;
        Ok(())
    }

    /// Uczy się z odpowiedzi: odmowa zamyka drogę dla tego dostępu, 429 na czas z odpowiedzi,
    /// a nagłówki poprawiają liczniki, gdy z tego samego konta korzysta inny program.
    fn note(&self, kind: Kind, access: &Access, reply: &Reply, rate: &RateHeaders, now: u64) {
        let mut counters = self.lock();
        match reply.status {
            401 | 403 | 444 => {
                let body = reply.body.as_deref().unwrap_or("");
                let reason = classify::say(reply.status, &message_of(body));
                counters.refused = Some((access.clone(), reason));
            }
            429 => {
                let wait = reply.retry_after.unwrap_or(60).clamp(1, DAY_SECS);
                counters.closed_until = counters.closed_until.max(now.saturating_add(wait));
            }
            _ => {}
        }
        if let Some(left) = rate.remaining {
            counters.minute.1 = counters.minute.1.max(PER_MINUTE.saturating_sub(left));
        }
        if let Some(left) = rate.remaining_day {
            let kind = rate.scope.unwrap_or(kind);
            let used = day_limit(kind).saturating_sub(left);
            let counted = &mut counters.day.1[kind as usize];
            *counted = (*counted).max(used);
        }
    }

    /// Operator sprawdza połączenie albo wznawia kolejkę: wolno zapytać jeszcze raz.
    pub fn allow_again(&self) {
        self.lock().refused = None;
    }
}

/// Dlaczego odczyt z Club Log się nie udał.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClubLogError {
    /// Odmowa: zły token, cudzy znak, blokada.
    Refused(String),
    /// Limit albo prośba o przerwę, w sekundach.
    Later(u64),
    /// Inna odpowiedź albo brak połączenia.
    Failed(String),
    /// Plik poszedł, a programowi nie udało się dowiedzieć, co serwis z nim zrobił.
    Unsure(String),
    /// Odpowiedź przyszła, ale w kształcie, którego program nie zna.
    Shape,
    /// Znacznik strony wygasł: trzeba zacząć od początku.
    Cursor,
    Stopped,
}

impl ClubLogError {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::Refused(reason) => Msg::new(key::CLUBLOG_ERR_REFUSED).arg("err", reason),
            Self::Later(secs) => Msg::new(key::CLUBLOG_ERR_LATER).arg("minutes", secs.div_ceil(60)),
            Self::Failed(reason) => Msg::new(key::CONFIRM_ERR_SERVICE).arg("err", reason),
            Self::Unsure(reason) => Msg::new(key::CLUBLOG_FILE_NO_RESULT).arg("err", reason),
            Self::Shape | Self::Cursor => Msg::new(key::CLUBLOG_ERR_SHAPE),
            Self::Stopped => Msg::new(key::CONFIRM_ERR_STOPPED),
        }
    }

    fn of(outcome: SendOutcome) -> Self {
        match outcome {
            SendOutcome::Suspend(reason) => Self::Refused(reason),
            SendOutcome::TooEarly { retry_after, .. } => Self::Later(retry_after.unwrap_or(60)),
            other => Self::Failed(other.reason().to_string()),
        }
    }
}

/// Jedna strona trafień albo próśb o kartę.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowsPage {
    pub rows: Vec<RemoteConfirmation>,
    /// Wiersze, w których brakuje znaku, czasu, pasma albo emisji.
    pub unreadable: usize,
    pub next: Option<String>,
}

/// Lista, którą oddaje Club Log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Matches,
    Oqrs,
}

/// Stan pliku przyjętego do importu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    Waiting,
    Finished {
        accepted: u64,
        duplicates: u64,
        faults: u64,
    },
}

/// Klient REST API v1.
#[derive(Debug, Clone, Copy)]
pub struct ClubLogApi<'a> {
    pub base: &'a str,
    pub budget: &'a Budget,
    pub access: &'a Access,
}

fn now() -> u64 {
    crate::cloud::scheduler::now_unix()
}

impl ClubLogApi<'_> {
    /// Adres logu. Opis API każe zostawić ukośnik znaku bez kodowania, więc znak z ukośnikiem
    /// to kilka odcinków ścieżki.
    fn log_path<'p>(&'p self, rest: &[&'p str]) -> Vec<&'p str> {
        let call = self
            .access
            .log_call
            .split('/')
            .filter(|part| !part.is_empty());
        std::iter::once("logs")
            .chain(call)
            .chain(rest.iter().copied())
            .collect()
    }

    /// Jedno żądanie: licznik, nagłówki, odpowiedź, licznik.
    async fn call(
        &self,
        kind: Kind,
        method: reqwest::Method,
        path: &[&str],
        timeout: u64,
        fill: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Reply, SendOutcome> {
        let bad = |reason: &str| SendOutcome::NotSent(reason.to_string());
        let mut url = reqwest::Url::parse(self.base).map_err(|_| bad("address"))?;
        url.path_segments_mut()
            .map_err(|()| bad("address"))?
            .extend(path);
        self.budget.admit(kind, self.access, now())?;
        let request = crate::core::http::http_client_no_redirect(timeout)
            .request(method, url)
            .header(reqwest::header::USER_AGENT, self.access.user_agent())
            .bearer_auth(&self.access.token);
        let mut rate = RateHeaders::default();
        let secrets = [self.access.token.as_str()];
        let reply = classify::exchange_with(fill(request), &secrets, |headers| {
            rate = RateHeaders::read(headers);
        })
        .await?;
        self.budget.note(kind, self.access, &reply, &rate, now());
        Ok(reply)
    }

    /// Dopisuje QSO: jedno przez `POST /qso`, więcej przez `POST /qso/batch` z osobnym wynikiem
    /// dla każdego.
    pub async fn insert(&self, qsos: &[QsoRecord]) -> Vec<(i64, SendOutcome)> {
        let ids: Vec<i64> = qsos.iter().filter_map(|qso| qso.id).collect();
        let items: Vec<Value> = qsos.iter().map(|qso| self.item(qso)).collect();
        let outcomes = match items.as_slice() {
            [] => Vec::new(),
            [item] => {
                let sent = self.post(&["qso"], item).await;
                vec![sent.map_or_else(|outcome| outcome, |reply| one_outcome(&reply))]
            }
            items => match self
                .post(&["qso", "batch"], &json!({ "qsos": items }))
                .await
            {
                Ok(reply) => batch_outcomes(&reply, items.len()),
                Err(outcome) => vec![outcome; items.len()],
            },
        };
        ids.into_iter().zip(outcomes).collect()
    }

    fn item(&self, qso: &QsoRecord) -> Value {
        let mut adif = Vec::new();
        // Zapis do pamięci się nie psuje.
        let _ = AdifEngine::write_adif_record(&mut adif, qso);
        json!({
            "call": self.access.log_call,
            "adif": String::from_utf8_lossy(&adif).trim(),
        })
    }

    async fn post(&self, path: &[&str], body: &Value) -> Result<Reply, SendOutcome> {
        let post = reqwest::Method::POST;
        self.call(Kind::Upload, post, path, TIMEOUT_SECS, |r| r.json(body))
            .await
    }

    async fn get(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<(u16, Value), ClubLogError> {
        let get = reqwest::Method::GET;
        let reply = self
            .call(Kind::General, get, path, TIMEOUT_SECS, |r| r.query(query))
            .await
            .map_err(ClubLogError::of)?;
        read_json(&reply)
    }

    /// Sprawdza token zapytaniem, które serwis poleca na początek: niczego nie zmienia w logu.
    pub async fn test(&self) -> Result<(), ClubLogError> {
        let call = self.access.log_call.as_str();
        let (_, json) = self.get(&["dxcc", "lookup"], &[("call", call)]).await?;
        if json.is_object() {
            Ok(())
        } else {
            Err(ClubLogError::Shape)
        }
    }

    /// Jedna strona listy. Koniec jest dopiero wtedy, gdy nie ma [`RowsPage::next`].
    pub async fn page(&self, list: List, cursor: Option<&str>) -> Result<RowsPage, ClubLogError> {
        let name = match list {
            List::Matches => "matches",
            List::Oqrs => "oqrs-matches",
        };
        // Bez `since` znaczenie daty nie jest opisane, więc pytamy zawsze o wszystko.
        let mut query = vec![("since", "2000-01-01")];
        query.extend(cursor.map(|cursor| ("cursor", cursor)));
        let path = self.log_path(&[name]);
        let get = reqwest::Method::GET;
        let reply = self
            .call(Kind::General, get, &path, TIMEOUT_SECS, |r| r.query(&query))
            .await
            .map_err(ClubLogError::of)?;
        if reply.status == 422 && cursor.is_some() {
            return Err(ClubLogError::Cursor);
        }
        let (_, json) = read_json(&reply)?;
        read_rows(&json, &self.access.log_call).ok_or(ClubLogError::Shape)
    }

    /// Oddaje cały plik ADIF do importu; wynikiem jest numer, pod którym widać postęp. Serwis
    /// dopisuje QSO z pliku do logu.
    ///
    /// [`ClubLogError::Unsure`] i [`ClubLogError::Shape`]: serwis mógł przyjąć plik.
    pub async fn upload_file(&self, adif: Vec<u8>) -> Result<String, ClubLogError> {
        let part = reqwest::multipart::Part::bytes(adif).file_name("splogbook.adi");
        let form = reqwest::multipart::Form::new().part("file", part);
        let path = self.log_path(&["uploads"]);
        let post = reqwest::Method::POST;
        let reply = self
            .call(Kind::General, post, &path, FILE_TIMEOUT_SECS, |r| {
                r.multipart(form)
            })
            .await
            .map_err(|outcome| match outcome {
                SendOutcome::Unknown(reason) => ClubLogError::Unsure(reason),
                other => ClubLogError::of(other),
            })?;
        let (_, json) = read_json(&reply).map_err(|error| match error {
            ClubLogError::Failed(reason) if reply.status >= 500 => ClubLogError::Unsure(reason),
            other => other,
        })?;
        match json.get("upload_id") {
            Some(Value::String(id)) if !id.trim().is_empty() => Ok(id.trim().to_string()),
            Some(Value::Number(id)) => Ok(id.to_string()),
            _ if is_test(&json) => Err(ClubLogError::Refused(TEST_TOKEN.to_string())),
            _ => Err(ClubLogError::Shape),
        }
    }

    /// Co serwis zrobił z plikiem.
    pub async fn file_state(&self, upload: &str) -> Result<FileState, ClubLogError> {
        let path = self.log_path(&["uploads", upload]);
        let (_, json) = self.get(&path, &[("limit", "1")]).await?;
        let number = |name: &str| json.get(name).and_then(whole);
        match text_of(&json, "status").to_ascii_lowercase().as_str() {
            "finished" => match (number("accepted"), number("duplicates"), number("faults")) {
                (Some(accepted), Some(duplicates), Some(faults)) => Ok(FileState::Finished {
                    accepted,
                    duplicates,
                    faults,
                }),
                _ => Err(ClubLogError::Shape),
            },
            "" => Err(ClubLogError::Shape),
            _ => Ok(FileState::Waiting),
        }
    }
}

const TEST_TOKEN: &str = "test token: Club Log stored nothing";

fn whole(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

fn text_of<'a>(json: &'a Value, name: &str) -> &'a str {
    json.get(name).and_then(Value::as_str).unwrap_or("").trim()
}

/// Token testowy odpowiada jak prawdziwy, ale niczego nie zapisuje.
fn is_test(json: &Value) -> bool {
    json.get("test_mode").and_then(Value::as_bool) == Some(true)
        || text_of(json, "status").eq_ignore_ascii_case("test")
}

/// Powód słowami serwisu: `error.message`, `message` albo sama treść.
fn message_of(body: &str) -> String {
    let json: Option<Value> = serde_json::from_str(body.trim()).ok();
    let text = json.as_ref().and_then(|json| {
        let error = json.get("error").unwrap_or(json);
        let message = text_of(error, "message");
        (!message.is_empty()).then(|| message.to_string())
    });
    text.unwrap_or_else(|| body.to_string())
}

fn read_json(reply: &Reply) -> Result<(u16, Value), ClubLogError> {
    let body = reply.body.as_deref();
    if !(200..300).contains(&reply.status) {
        let reason = classify::say(reply.status, &message_of(body.unwrap_or("")));
        return Err(match reply.status {
            401 | 403 | 444 => ClubLogError::Refused(reason),
            429 => ClubLogError::Later(reply.retry_after.unwrap_or(60)),
            _ => ClubLogError::Failed(reason),
        });
    }
    let json = body.and_then(|body| serde_json::from_str(body.trim()).ok());
    json.map(|json| (reply.status, json))
        .ok_or(ClubLogError::Shape)
}

/// Wynik jednego QSO z pola `status`.
fn item_outcome(json: &Value) -> SendOutcome {
    if is_test(json) {
        return SendOutcome::Suspend(TEST_TOKEN.to_string());
    }
    let said = || classify::say(200, &message_of(&json.to_string()));
    match text_of(json, "status").to_ascii_lowercase().as_str() {
        "created" | "updated" => SendOutcome::Accepted,
        "duplicate" => SendOutcome::AlreadyThere,
        "rejected" => SendOutcome::Rejected(said()),
        _ => SendOutcome::Unknown(said()),
    }
}

fn one_outcome(reply: &Reply) -> SendOutcome {
    classify::classify(reply, |body| {
        if reply.status >= 300 {
            return SendOutcome::Rejected(classify::say(reply.status, &message_of(body)));
        }
        serde_json::from_str::<Value>(body.trim()).map_or_else(
            |_| SendOutcome::Unknown(classify::say(reply.status, body)),
            |json| item_outcome(&json),
        )
    })
}

/// Wyniki paczki w kolejności QSO. Lista innej długości nie mówi, co stało się z którym QSO.
fn batch_outcomes(reply: &Reply, sent: usize) -> Vec<SendOutcome> {
    let mut each = None;
    let whole = classify::classify(reply, |body| {
        let reason = classify::say(reply.status, &message_of(body));
        if reply.status >= 300 {
            // Odmowa całej paczki, choć złe QSO ma własny wynik: nic nie zapisano, a dzielenie
            // paczki dałoby serię odmów. Kolejka staje i czeka na operatora.
            return SendOutcome::Suspend(reason);
        }
        let json: Option<Value> = serde_json::from_str(body.trim()).ok();
        let results = json
            .as_ref()
            .and_then(|json| json.get("results")?.as_array());
        match results {
            Some(results) if results.len() == sent => {
                each = Some(results.iter().map(item_outcome).collect());
                SendOutcome::Accepted
            }
            _ => SendOutcome::Unknown(reason),
        }
    });
    each.unwrap_or_else(|| vec![whole; sent])
}

/// Nazwy, pod którymi wiersz może podawać drugą stację. Opis serwisu ich nie wymienia.
const STATION_FIELDS: [&str; 10] = [
    "dxcall",
    "dx_call",
    "callsign",
    "station",
    "other_call",
    "their_call",
    "with",
    "from",
    "requester",
    "call",
];
const MOMENT_FIELDS: [&str; 6] = [
    "datetime",
    "qso_datetime",
    "date_time",
    "timestamp",
    "qso_date",
    "date",
];
const TIME_FIELDS: [&str; 3] = ["time_on", "qso_time", "time"];
const LIST_FIELDS: [&str; 8] = [
    "matches", "results", "rows", "data", "qsos", "items", "requests", "records",
];

/// Czyta listę wierszy bez pewności co do nazw pól. `None`: nie wiadomo, co przyszło, więc
/// wywołujący mówi o tym wprost, zamiast pokazać zero trafień.
fn read_rows(json: &Value, own: &str) -> Option<RowsPage> {
    let list = json.as_array().or_else(|| {
        let known = LIST_FIELDS
            .iter()
            .find_map(|name| json.get(name)?.as_array());
        known.or_else(|| {
            let mut lists = json.as_object()?.values().filter_map(Value::as_array);
            let only = lists.next()?;
            let rows = !only.is_empty() && only.iter().all(Value::is_object);
            (rows && lists.next().is_none()).then_some(only)
        })
    })?;
    let mut page = RowsPage {
        next: match json.get("next_cursor") {
            Some(Value::String(cursor)) if !cursor.is_empty() => Some(cursor.clone()),
            Some(Value::Number(cursor)) => Some(cursor.to_string()),
            _ => None,
        },
        ..RowsPage::default()
    };
    for row in list {
        match read_row(row, own) {
            Some(row) => page.rows.push(row),
            None => page.unreadable += 1,
        }
    }
    (page.unreadable == 0 || !page.rows.is_empty()).then_some(page)
}

fn read_row(row: &Value, own: &str) -> Option<RemoteConfirmation> {
    let text = |name: &str| row.get(name).and_then(Value::as_str);
    let station = STATION_FIELDS
        .iter()
        .filter_map(|name| callsign(text(name)?))
        .find(|call| !call.eq_ignore_ascii_case(own))?;
    let moment = MOMENT_FIELDS.iter().find_map(|name| row.get(name))?;
    let time = TIME_FIELDS.iter().find_map(|name| text(name));
    let (qso_date, time_on) = read_moment(moment, time)?;
    Some(RemoteConfirmation {
        callsign: station,
        band: read_band(row.get("band")?)?,
        mode: read_mode(text("mode")?)?,
        qso_date,
        time_on: Some(time_on),
        own_call: Some(own.to_string()),
        ..RemoteConfirmation::default()
    })
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// Data `RRRRMMDD` i godzina `GGMMSS` UTC z tekstu ISO, z osobnych pól albo z sekund uniksowych.
fn read_moment(moment: &Value, time: Option<&str>) -> Option<(String, String)> {
    if let Some(at) = moment.as_i64().filter(|at| *at > 100_000_000) {
        let at = jiff::Timestamp::from_second(at).ok()?;
        return Some((
            at.strftime("%Y%m%d").to_string(),
            at.strftime("%H%M%S").to_string(),
        ));
    }
    let text = moment.as_str()?.trim();
    // Czas z przesunięciem strefy innym niż UTC.
    if let Ok(at) = text.parse::<jiff::Timestamp>() {
        return Some((
            at.strftime("%Y%m%d").to_string(),
            at.strftime("%H%M%S").to_string(),
        ));
    }
    let (date, rest) = text
        .split_once(['T', ' '])
        .map_or((text, None), |(date, rest)| (date, Some(rest)));
    let date = digits(date);
    let clock = digits(rest.or(time)?.split('.').next()?);
    let clock = match clock.len() {
        4 => format!("{clock}00"),
        6 => clock,
        _ => return None,
    };
    (date.len() == 8).then_some((date, clock))
}

/// Pasmo jako `20m`; Club Log podaje też samą liczbę, a pasma centymetrowe to 70, 23 i 13.
fn read_band(value: &Value) -> Option<String> {
    let text = value
        .as_str()
        .map_or_else(|| value.to_string(), |text| text.trim().to_lowercase());
    if text.is_empty() || !text.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    if !text.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Some(text);
    }
    let unit = match text.as_str() {
        "70" | "33" | "23" | "13" | "9" | "3" | "1.2" => "cm",
        _ => "m",
    };
    Some(format!("{text}{unit}"))
}

/// Emisja albo jej rodzaj: `CW`, `PHONE`, `DATA`.
fn read_mode(text: &str) -> Option<String> {
    let mode = text.trim().to_ascii_uppercase();
    match mode.as_str() {
        "" => None,
        "C" => Some("CW".into()),
        "P" | "PH" | "PHONE" | "VOICE" => Some("SSB".into()),
        "D" | "DIGITAL" | "DIGI" => Some("DATA".into()),
        _ => Some(mode),
    }
}

#[cfg(test)]
#[path = "clublog_tests.rs"]
pub(crate) mod tests;
