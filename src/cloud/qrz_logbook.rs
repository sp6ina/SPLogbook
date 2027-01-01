// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt dziennika QRZ (`ACTION=FETCH`, `v1.6.0` #4, `4B`): strony po 250 QSO, od najstarszego.
//!
//! Źródła i poziom pewności: `docs/CLOUD_SERVICES_CONTRACT.md`. Opis mówi, że `AFTERLOGID` daje
//! numery **większe** niż podany, a inne programy dodają do niego 1. Tu wysyłany jest największy
//! numer bez dodawania: przy obu znaczeniach nic nie ginie, a powtórzony rekord jest pomijany.

use crate::core::confirm_sync::RemoteConfirmation;
use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use crate::core::upload_state::{QRZ_CONFIRMED, QRZ_CONFIRMED_DATE};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PAGE: usize = 250;
/// Milion QSO; więcej stron oznacza błąd serwisu albo pętlę.
const MAX_PAGES: usize = 4_000;
const PAGE_BYTES: usize = 8 * 1024 * 1024;
const WHOLE_TIME: Duration = Duration::from_hours(2);
const PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(1)
} else {
    Duration::from_secs(1)
};

/// Dlaczego odczyt się nie udał.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrzError {
    /// Odczyt dziennika wymaga abonamentu QRZ.
    NoSubscription,
    BadKey,
    Refused(String),
    HttpStatus(u16),
    Network(String),
    /// Odpowiedź ucięta albo w nieznanej postaci.
    Unreadable(String),
    /// Za dużo stron, za długo albo numery rekordów nie rosną.
    TooLong,
    Stopped,
}

impl QrzError {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::NoSubscription => Msg::new(key::QRZ_ERR_SUBSCRIPTION),
            Self::BadKey => Msg::new(key::QRZ_ERR_KEY),
            Self::Refused(reason) => Msg::new(key::QRZ_ERR_REFUSED).arg("reason", reason),
            Self::HttpStatus(status) => {
                Msg::new(key::CONFIRM_ERR_SERVICE).arg("err", format!("HTTP {status}"))
            }
            Self::Network(error) => Msg::new(key::CONFIRM_ERR_SERVICE).arg("err", error),
            Self::Unreadable(text) => Msg::new(key::QRZ_ERR_UNREADABLE).arg("text", text),
            Self::TooLong => Msg::new(key::QRZ_ERR_TOO_LONG),
            Self::Stopped => Msg::new(key::CONFIRM_ERR_STOPPED),
        }
    }
}

/// Jedno QSO z dziennika QRZ.
#[derive(Debug, Clone, PartialEq)]
pub struct QrzRecord {
    pub qso: QsoRecord,
    pub log_id: Option<u64>,
    /// `APP_QRZLOG_STATUS=C`.
    pub confirmed: bool,
    /// `APP_QRZLOG_QSLDATE`.
    pub confirmed_on: Option<String>,
}

impl QrzRecord {
    /// QSO do dziennika: jest już w QRZ, więc nie wróci tam z kolejki wysyłki.
    #[must_use]
    pub fn into_qso(mut self) -> QsoRecord {
        self.qso.qrzcom_upload_status = Some("Y".to_string());
        if self.confirmed {
            let mut put = |name: &str, value: String| {
                self.qso.extra_fields.push((name.to_string(), value));
            };
            put(QRZ_CONFIRMED, "Y".to_string());
            if let Some(date) = self.confirmed_on.take() {
                put(QRZ_CONFIRMED_DATE, date);
            }
        }
        self.qso
    }

    /// Potwierdzenie do zapisania przy QSO; `None`, gdy QRZ go nie ma.
    #[must_use]
    pub fn confirmation(&self) -> Option<RemoteConfirmation> {
        self.confirmed.then(|| RemoteConfirmation {
            callsign: self.qso.callsign.clone(),
            band: self.qso.band.to_lowercase(),
            mode: self.qso.mode.clone(),
            qso_date: self.qso.qso_date.clone(),
            time_on: Some(self.qso.time_on.clone()),
            rdate: self.confirmed_on.clone(),
            own_call: self.qso.station_callsign.clone(),
            detail: Vec::new(),
            credit: None,
        })
    }
}

/// Strona odpowiedzi.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub records: Vec<QrzRecord>,
    /// Rekordy w odpowiedzi, także nieczytelne dla parsera ADIF.
    pub received: usize,
}

/// Czyta odpowiedź `FETCH`. `ADIF` jest ostatnim polem i zajmuje całą resztę treści, więc
/// wartości mogą zawierać `&`, `=` i `%`.
pub fn parse_fetch(body: &str) -> Result<Page, QrzError> {
    let body = body.trim_start_matches('\u{feff}').trim();
    let (fields, adif) = split_adif(body);
    let field = |name: &str| {
        fields
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim())
    };
    let short = || -> String {
        let one_line = fields.split_whitespace().collect::<Vec<_>>().join(" ");
        one_line.chars().take(200).collect()
    };
    let Some(result) = field("RESULT").map(str::to_ascii_uppercase) else {
        return Err(QrzError::Unreadable(short()));
    };
    let count = field("COUNT").and_then(|count| count.parse::<usize>().ok());
    let reason = field("REASON").unwrap_or_default().replace('+', " ");
    if result != "OK" {
        let lower = reason.to_ascii_lowercase();
        let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
        return if says(&["subscri", "privilege"]) {
            Err(QrzError::NoSubscription)
        } else if says(&["api key", "access key", "invalid key"]) {
            Err(QrzError::BadKey)
        } else if result == "FAIL"
            && ((count == Some(0) && reason.trim().is_empty()) || says(&["no result", "no record"]))
        {
            Ok(Page::default())
        } else {
            let said = if reason.is_empty() { short() } else { reason };
            Err(QrzError::Refused(said))
        };
    }
    let Some(adif) = adif else {
        return match count {
            Some(0) => Ok(Page::default()),
            _ => Err(QrzError::Unreadable(short())),
        };
    };
    let (text, received) =
        canonical_adif(adif).ok_or_else(|| QrzError::Unreadable("ADIF".to_string()))?;
    if count.is_some_and(|count| received < count.min(PAGE)) {
        return Err(QrzError::Unreadable(format!(
            "{received} / {}",
            count.unwrap_or_default()
        )));
    }
    let parsed = crate::core::adif::parse_adif(&text);
    Ok(Page {
        records: parsed.into_iter().map(record).collect(),
        received,
    })
}

/// Dzieli odpowiedź na pola i treść po `ADIF=`.
fn split_adif(body: &str) -> (&str, Option<&str>) {
    let lower = body.to_ascii_lowercase();
    let at = if lower.starts_with("adif=") {
        Some(0)
    } else {
        lower.find("&adif=").map(|at| at + 1)
    };
    at.map_or((body, None), |at| {
        (body[..at].trim_end_matches('&'), Some(&body[at + 5..]))
    })
}

fn record(mut qso: QsoRecord) -> QrzRecord {
    let mut log_id = None;
    let mut confirmed = false;
    let mut confirmed_on = None;
    qso.extra_fields.retain(|(name, value)| {
        let name = name.to_ascii_uppercase();
        match name.as_str() {
            "APP_QRZLOG_LOGID" => log_id = value.trim().parse().ok(),
            "APP_QRZLOG_STATUS" => confirmed = value.trim().eq_ignore_ascii_case("C"),
            "APP_QRZLOG_QSLDATE" => confirmed_on = crate::core::adif::adif_date_part(value),
            _ => {}
        }
        !name.starts_with("APP_QRZLOG_")
    });
    QrzRecord {
        qso,
        log_id,
        confirmed,
        confirmed_on,
    }
}

/// Znacznik ADIF na początku tekstu, zapisany jako `<…>` albo `&lt;…&gt;`: treść i długość.
fn tag_at(text: &str) -> Option<(&str, usize)> {
    let (rest, close) = if let Some(rest) = text.strip_prefix('<') {
        (rest, ">")
    } else if text.get(..4)?.eq_ignore_ascii_case("&lt;") {
        (&text[4..], "&gt;")
    } else {
        return None;
    };
    // Nazwa, długość i typ mieszczą się w 80 znakach; dalej to już zwykły znak `<` w treści.
    let window: usize = rest.chars().take(80).map(char::len_utf8).sum();
    let end = rest[..window].find(close)?;
    let inside = &rest[..end];
    let named = inside
        .split(':')
        .next()
        .is_some_and(|name| !name.trim().is_empty() && !name.contains(['<', '&', '\n']));
    named.then_some((inside, text.len() - rest.len() + end + close.len()))
}

fn decode_entities(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Wartość o podanej długości: ile bajtów tekstu zajmuje i jaka jest. Długość liczy znaki; gdy
/// po niej nie ma następnego znacznika, sprawdzane są bajty i znaki po rozkodowaniu encji.
fn value_at(text: &str, length: usize) -> Option<(usize, String)> {
    let ends_well = |at: usize| {
        let rest = text.get(at..)?.trim_start();
        (rest.is_empty() || tag_at(rest).is_some()).then_some(at)
    };
    let by_chars = text
        .char_indices()
        .map(|(at, _)| at)
        .chain([text.len()])
        .nth(length);
    if let Some(end) = by_chars.and_then(ends_well) {
        return Some((end, text[..end].to_string()));
    }
    if let Some(end) = Some(length).and_then(ends_well) {
        return Some((end, text[..end].to_string()));
    }
    let mut at = 0;
    for _ in 0..length {
        let rest = &text[at..];
        let entity = ["&lt;", "&gt;", "&quot;", "&#39;", "&amp;"]
            .into_iter()
            .find(|entity| rest.starts_with(entity));
        at += match entity {
            Some(entity) => entity.len(),
            None => rest.chars().next()?.len_utf8(),
        };
    }
    let end = ends_well(at)?;
    Some((end, decode_entities(&text[..end])))
}

/// Zapisuje ADIF z odpowiedzi z długościami w bajtach. `None`, gdy treść jest ucięta.
fn canonical_adif(text: &str) -> Option<(String, usize)> {
    let mut out = String::with_capacity(text.len());
    let mut records = 0;
    let mut open = false;
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let Some((tag, used)) = tag_at(rest) else {
            at += rest.chars().next()?.len_utf8();
            continue;
        };
        at += used;
        let mut parts = tag.split(':');
        let name = parts.next()?.trim().to_ascii_uppercase();
        match (name.as_str(), parts.next()) {
            ("EOR", _) => {
                records += 1;
                open = false;
                out.push_str("<EOR>\n");
            }
            ("EOH", _) => {
                out.clear();
                (records, open) = (0, false);
            }
            (_, Some(length)) => {
                let (used, value) = value_at(&text[at..], length.trim().parse().ok()?)?;
                at += used;
                open = true;
                let _ = write!(out, "<{name}:{}>{value}", value.len());
            }
            _ => {}
        }
    }
    (!open).then_some((out, records))
}

/// Które QSO pobrać.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Confirmed,
    Everything,
}

/// Pobiera dziennik strona po stronie i oddaje każdą do `take`. Zwraca liczbę rekordów.
pub async fn fetch_all(
    endpoint: &str,
    api_key: &str,
    which: Which,
    stop: &AtomicBool,
    mut take: impl FnMut(Vec<QrzRecord>),
) -> Result<usize, QrzError> {
    let started = Instant::now();
    let client = crate::core::http::http_client_no_redirect(60);
    let mut after = 0_u64;
    let mut received = 0;
    for _ in 0..MAX_PAGES {
        if stop.load(Ordering::SeqCst) {
            return Err(QrzError::Stopped);
        }
        if started.elapsed() > WHOLE_TIME {
            return Err(QrzError::TooLong);
        }
        let status = match which {
            Which::Confirmed => "STATUS:CONFIRMED,",
            Which::Everything => "",
        };
        let option = format!("{status}MAX:{PAGE},AFTERLOGID:{after}");
        let form = [
            ("KEY", api_key.trim()),
            ("ACTION", "FETCH"),
            ("OPTION", option.as_str()),
        ];
        let network =
            |text: &str| QrzError::Network(crate::cloud::classify::redact(text, &[api_key]));
        let response = client
            .post(endpoint)
            .form(&form)
            .send()
            .await
            .map_err(|e| network(&crate::core::http::sanitize_network_error(&e)))?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(QrzError::BadKey),
            status => return Err(QrzError::HttpStatus(status)),
        }
        let body = crate::core::http::read_text_capped(response, PAGE_BYTES)
            .await
            .map_err(|e| network(&e.to_string()))?;
        let body = crate::cloud::classify::redact(&body, &[api_key]);
        let page = tokio::task::spawn_blocking(move || parse_fetch(&body))
            .await
            .map_err(|e| QrzError::Unreadable(e.to_string()))??;
        let full = page.received >= PAGE;
        let last = page.records.iter().filter_map(|r| r.log_id).max();
        let new: Vec<QrzRecord> = page
            .records
            .into_iter()
            .filter(|record| record.log_id.is_none_or(|id| id > after))
            .collect();
        received += new.len();
        take(new);
        if !full {
            return Ok(received);
        }
        // Pełna strona bez większego numeru: następna byłaby taka sama.
        match last {
            Some(last) if last > after => after = last,
            _ => return Err(QrzError::TooLong),
        }
        tokio::time::sleep(PAUSE).await;
    }
    Err(QrzError::TooLong)
}

#[cfg(test)]
#[path = "qrz_logbook_tests.rs"]
mod tests;
