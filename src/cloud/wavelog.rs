// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt z własnego serwera Wavelog albo Cloudlog (`v1.6.0` #4, `4B`): sprawdzenie połączenia,
//! lista profili stacji i dziennik po numerach QSO (tylko Wavelog).
//!
//! Klucz API jest w treści żądań albo w ścieżce adresu, więc każdy adres z kluczem jest w
//! [`SecretUrl`], a treść odpowiedzi traci klucz, zanim zobaczy ją reszta programu.

use crate::cloud::classify::{redact, retry_after_of, say};
use crate::cloud::cloudlog::cleartext_allowed;
use crate::core::confirm_sync::{ConfirmService, RemoteConfirmation};
use crate::core::http::SecretUrl;
use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use crate::core::upload_plan::UploadTarget;
use crate::core::upload_state::{QRZ_CONFIRMED, QRZ_CONFIRMED_DATE, extra, sent_field};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Ile QSO na stronę.
pub const PAGE: usize = 1_000;
/// Milion QSO; więcej stron oznacza błąd serwera albo pętlę.
const MAX_PAGES: usize = 1_000;
const WHOLE_TIME: Duration = Duration::from_hours(2);
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 250 });

/// Dlaczego serwer nie dał tego, o co program pytał.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WavelogError {
    /// Brak adresu, klucza albo profilu.
    Missing,
    /// Klucz poszedłby przez internet otwartym tekstem.
    Cleartext,
    /// 401 i 403: zły klucz, brak praw albo cudzy profil.
    Refused(String),
    Later(u64),
    Failed(String),
    /// Pod adresem nie ma API Wavelog ani Cloudlog.
    NoApi,
    /// Odpowiedź ucięta albo w nieznanej postaci.
    Shape,
    TooLong,
    Stopped,
}

impl WavelogError {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::Missing => Msg::new(key::SYNC_CLOUDLOG_MISSING_CREDS),
            Self::Cleartext => Msg::new(key::WAVELOG_ERR_CLEARTEXT),
            Self::Refused(error) => Msg::new(key::WAVELOG_ERR_REFUSED).arg("err", error),
            Self::Later(secs) => {
                Msg::new(key::WAVELOG_ERR_LATER).arg("minutes", secs.div_ceil(60).max(1))
            }
            Self::Failed(error) => Msg::new(key::CONFIRM_ERR_SERVICE).arg("err", error),
            Self::NoApi => Msg::new(key::WAVELOG_ERR_NO_API),
            Self::Shape => Msg::new(key::WAVELOG_ERR_SHAPE),
            Self::TooLong => Msg::new(key::WAVELOG_ERR_TOO_LONG),
            Self::Stopped => Msg::new(key::CONFIRM_ERR_STOPPED),
        }
    }
}

/// Początek adresów API: `…/index.php/api`, chyba że operator podał go sam. Adres skopiowany z
/// przeglądarki kończy się różnie, więc końcówka `index.php` nie jest powtarzana.
#[must_use]
pub fn api_base(address: &str) -> String {
    let address = address.trim().trim_end_matches('/');
    if address.ends_with("/api") {
        address.to_string()
    } else if address.ends_with("/index.php") {
        format!("{address}/api")
    } else {
        format!("{address}/index.php/api")
    }
}

/// Ten sam serwer bez `index.php` w adresie, gdy jest co usunąć.
fn without_index(base: &str) -> Option<String> {
    let root = base.strip_suffix("/index.php/api")?;
    Some(format!("{root}/api"))
}

/// Serwer, klucz i profil stacji.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    base: String,
    key: String,
    station: String,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("base", &self.base)
            .field("key", &"<redacted>")
            .field("station", &self.station)
            .finish()
    }
}

/// Profil stacji na serwerze.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Station {
    pub id: String,
    pub name: String,
    pub callsign: String,
    pub grid: String,
    pub active: bool,
}

/// Co wiadomo po sprawdzeniu połączenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// Początek adresów API, który zadziałał.
    pub base: String,
    /// Wersja Wavelog; `None`, gdy to Cloudlog albo starszy Wavelog.
    pub wavelog: Option<String>,
    /// Czy klucz pozwala zapisywać; `None`, gdy serwer tego nie mówi.
    pub can_write: Option<bool>,
    pub stations: Vec<Station>,
}

/// Jedno QSO z serwera.
#[derive(Debug, Clone, PartialEq)]
pub struct WavelogRecord(pub QsoRecord);

impl WavelogRecord {
    /// QSO do dziennika: jest już na serwerze, więc nie wróci tam z kolejki wysyłki.
    #[must_use]
    pub fn into_qso(self) -> QsoRecord {
        let mut qso = self.0;
        let field = sent_field(UploadTarget::Cloudlog).status_extra;
        qso.extra_fields.retain(|(name, _)| name != field);
        qso.extra_fields.push((field.to_string(), "Y".to_string()));
        qso
    }

    /// Potwierdzenia zapisane przy QSO, każde w swoim serwisie. Karta papierowa jest pod
    /// [`ConfirmService::Wavelog`], bo innego źródła nie ma.
    #[must_use]
    pub fn confirmations(&self) -> Vec<(ConfirmService, RemoteConfirmation)> {
        let qso = &self.0;
        let qrz = extra(qso, QRZ_CONFIRMED).unwrap_or_default();
        let qrz_date = extra(qso, QRZ_CONFIRMED_DATE).map(str::to_string);
        [
            (
                ConfirmService::Lotw,
                qso.lotw_qsl_rcvd.as_str(),
                qso.lotw_qslrdate.clone(),
            ),
            (
                ConfirmService::Eqsl,
                qso.eqsl_qsl_rcvd.as_str(),
                qso.eqsl_qslrdate.clone(),
            ),
            (
                ConfirmService::Wavelog,
                qso.qsl_rcvd.as_str(),
                qso.qsl_rcvd_date.clone(),
            ),
            (ConfirmService::Qrz, qrz, qrz_date),
        ]
        .into_iter()
        .filter(|(_, status, _)| matches!(status.trim(), "Y" | "y" | "V" | "v"))
        .map(|(service, _, date)| {
            let confirmation = RemoteConfirmation {
                callsign: qso.callsign.clone(),
                band: qso.band.to_lowercase(),
                mode: qso.mode.clone(),
                qso_date: qso.qso_date.clone(),
                time_on: Some(qso.time_on.clone()),
                rdate: date.as_deref().and_then(crate::core::adif::adif_date_part),
                own_call: qso.station_callsign.clone(),
                detail: Vec::new(),
                credit: None,
            };
            (service, confirmation)
        })
        .collect()
    }
}

/// Strona dziennika.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub records: Vec<WavelogRecord>,
    /// Numer ostatniego QSO na stronie.
    pub last: i64,
    /// Ile QSO jest na stronie według serwera.
    pub declared: usize,
    /// Ile z nich program nie umiał przeczytać.
    pub unreadable: usize,
}

struct Answer {
    status: u16,
    body: String,
}

impl Server {
    /// `None`, gdy brakuje adresu albo klucza.
    #[must_use]
    pub fn new(address: &str, key: &str, station: &str) -> Option<Self> {
        let (address, key) = (address.trim(), key.trim());
        (!address.is_empty() && !key.is_empty()).then(|| Self {
            base: api_base(address),
            key: key.to_string(),
            station: station.trim().to_string(),
        })
    }

    /// Po czym poznać znacznik: serwer i profil, bez klucza.
    #[must_use]
    pub fn login(&self) -> String {
        format!("{}#{}", self.base, self.station)
    }

    async fn ask(
        &self,
        request: reqwest::RequestBuilder,
        limit: usize,
    ) -> Result<Answer, WavelogError> {
        let secrets = [self.key.as_str()];
        let failed = |text: String| WavelogError::Failed(redact(&text, &secrets));
        let response = request
            .send()
            .await
            .map_err(|e| failed(crate::core::http::sanitize_network_error(&e)))?;
        let status = response.status().as_u16();
        let retry_after = retry_after_of(&response);
        let body = crate::core::http::read_text_capped(response, limit)
            .await
            .map_err(|e| failed(e.to_string()))?;
        let body = redact(&body, &secrets);
        match status {
            401 | 403 => Err(WavelogError::Refused(reason(status, &body))),
            429 => Err(WavelogError::Later(retry_after.unwrap_or(300))),
            _ => Ok(Answer { status, body }),
        }
    }

    /// `GET` z kluczem w ścieżce.
    async fn get(&self, base: &str, operation: &str) -> Result<Answer, WavelogError> {
        let address = format!("{base}/{operation}/{}", self.key);
        let url = SecretUrl::parse_with_params(&address, &[]).map_err(|_| WavelogError::NoApi)?;
        let client = crate::core::http::http_client_no_redirect(30);
        self.ask(url.get(&client), crate::core::http::API_RESPONSE_LIMIT)
            .await
    }

    async fn post(
        &self,
        base: &str,
        operation: &str,
        body: &Value,
        limit: usize,
    ) -> Result<Answer, WavelogError> {
        let client = crate::core::http::http_client_no_redirect(120);
        let request = client.post(format!("{base}/{operation}")).json(body);
        self.ask(request, limit).await
    }

    /// Lista profili pod tym adresem; `None`, gdy to nie jest API.
    async fn stations(&self, base: &str) -> Result<Option<Vec<Station>>, WavelogError> {
        let answer = self.get(base, "station_info").await?;
        if answer.status >= 500 {
            return Err(WavelogError::Failed(reason(answer.status, &answer.body)));
        }
        Ok((answer.status == 200)
            .then(|| read_stations(&answer.body))
            .flatten())
    }

    /// Sprawdza adres, klucz i rodzaj programu. Odmowa kończy sprawdzanie po jednym żądaniu.
    pub async fn check(&self) -> Result<ServerInfo, WavelogError> {
        if !cleartext_allowed(&self.base) {
            return Err(WavelogError::Cleartext);
        }
        let mut found = None;
        for base in std::iter::once(self.base.clone()).chain(without_index(&self.base)) {
            if let Some(stations) = self.stations(&base).await? {
                found = Some((base, stations));
                break;
            }
        }
        let (base, stations) = found.ok_or(WavelogError::NoApi)?;
        let limit = crate::core::http::API_RESPONSE_LIMIT;
        let version = self
            .post(&base, "version", &json!({ "key": self.key }), limit)
            .await;
        let wavelog = version.ok().and_then(|answer| read_version(&answer));
        let rights = self.get(&base, "auth").await;
        let can_write = rights.ok().and_then(|answer| read_rights(&answer.body));
        Ok(ServerInfo {
            base,
            wavelog,
            can_write,
            stations,
        })
    }

    /// QSO profilu o numerach większych niż `after`, od najstarszego.
    async fn page(&self, after: i64) -> Result<Page, WavelogError> {
        let body = json!({
            "key": self.key,
            "station_id": self.station,
            "fetchfromid": after,
            "limit": PAGE,
        });
        let limit = crate::core::http::LOG_DOWNLOAD_LIMIT;
        let answer = self
            .post(&self.base, "get_contacts_adif", &body, limit)
            .await?;
        match answer.status {
            200 => {}
            404 => return Err(WavelogError::NoApi),
            status => return Err(WavelogError::Failed(reason(status, &answer.body))),
        }
        tokio::task::spawn_blocking(move || read_page(&answer.body))
            .await
            .ok()
            .flatten()
            .ok_or(WavelogError::Shape)
    }

    /// Czyta dziennik od numeru `after` i oddaje każdą stronę do `take`, które mówi, czy chce
    /// następną. Zwraca numer ostatniego oddanego QSO.
    pub async fn read_log(
        &self,
        after: i64,
        stop: &AtomicBool,
        mut take: impl FnMut(Vec<WavelogRecord>) -> bool,
    ) -> Result<i64, WavelogError> {
        self.read_pages(after, stop, |page| take(page.records))
            .await
    }

    /// Jak [`Self::read_log`], ale z całą stroną: także z liczbą nieczytelnych QSO.
    pub async fn read_pages(
        &self,
        after: i64,
        stop: &AtomicBool,
        mut take: impl FnMut(Page) -> bool,
    ) -> Result<i64, WavelogError> {
        if self.station.is_empty() {
            return Err(WavelogError::Missing);
        }
        if !cleartext_allowed(&self.base) {
            return Err(WavelogError::Cleartext);
        }
        let started = Instant::now();
        let mut after = after;
        for _ in 0..MAX_PAGES {
            if stop.load(Ordering::SeqCst) {
                return Err(WavelogError::Stopped);
            }
            if started.elapsed() > WHOLE_TIME {
                return Err(WavelogError::TooLong);
            }
            let page = self.page(after).await?;
            if page.declared == 0 {
                return Ok(after);
            }
            // Numer musi rosnąć, inaczej następna strona byłaby taka sama.
            if page.last <= after {
                return Err(WavelogError::Shape);
            }
            after = page.last;
            let short = page.declared < PAGE;
            if !take(page) || short {
                return Ok(after);
            }
            tokio::time::sleep(PAUSE).await;
        }
        Err(WavelogError::TooLong)
    }
}

/// Powód z odpowiedzi: pole `reason`, a gdy go nie ma, początek treści.
fn reason(status: u16, body: &str) -> String {
    let json: Option<Value> = serde_json::from_str(body.trim()).ok();
    let told = json.as_ref().and_then(|json| json.get("reason")?.as_str());
    say(status, told.unwrap_or(body))
}

/// Tekst albo liczba: serwery oddają numery w obu postaciach.
fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(true)) => "1".to_string(),
        _ => String::new(),
    }
}

/// Lista profili; `None`, gdy odpowiedź nią nie jest.
fn read_stations(body: &str) -> Option<Vec<Station>> {
    let json: Value = serde_json::from_str(body.trim()).ok()?;
    let read = |row: &Value| {
        let field = |name: &str| text_of(row.get(name));
        let station = Station {
            id: field("station_id"),
            name: field("station_profile_name"),
            callsign: field("station_callsign").to_uppercase(),
            grid: field("station_gridsquare"),
            active: field("station_active") == "1",
        };
        (!station.id.is_empty()).then_some(station)
    };
    json.as_array()?.iter().map(read).collect()
}

/// Wersja Wavelog. Cloudlog nie zna tego pytania.
fn read_version(answer: &Answer) -> Option<String> {
    let json: Value = serde_json::from_str(answer.body.trim()).ok()?;
    let ok = answer.status == 200 && json.get("status")?.as_str()? == "ok";
    let version = text_of(json.get("version"));
    (ok && !version.is_empty()).then(|| version.chars().take(20).collect())
}

/// Prawa klucza z odpowiedzi `auth` (XML).
fn read_rights(body: &str) -> Option<bool> {
    let (_, rest) = body.split_once("<rights>")?;
    let (rights, _) = rest.split_once("</rights>")?;
    match rights.trim() {
        "" => None,
        rights => Some(rights.eq_ignore_ascii_case("rw")),
    }
}

/// Strona dziennika; `None`, gdy czegoś brakuje albo rekordów jest mniej, niż zapowiada serwer.
fn read_page(body: &str) -> Option<Page> {
    let json: Value = serde_json::from_str(body.trim()).ok()?;
    if json.get("status")?.as_str()? != "successful" {
        return None;
    }
    let declared = text_of(json.get("exported_qsos")).parse().ok()?;
    let last = text_of(json.get("lastfetchedid")).parse().ok()?;
    if declared == 0 {
        return Some(Page {
            last,
            ..Page::default()
        });
    }
    let adif = json.get("adif")?.as_str()?;
    let ends = adif.to_ascii_uppercase().matches("<EOR>").count();
    if ends < declared {
        return None;
    }
    let records = crate::core::adif::parse_adif(adif);
    Some(Page {
        unreadable: declared.saturating_sub(records.len()),
        records: records.into_iter().map(WavelogRecord).collect(),
        last,
        declared,
    })
}

#[cfg(test)]
#[path = "wavelog_tests.rs"]
pub(crate) mod tests;
