// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Klasyfikacja odpowiedzi serwisów na wysłane QSO (`v1.6.0` #4, `4B`).
//!
//! Czyste funkcje: z kodu HTTP i treści powstaje [`SendOutcome`]. Źródła i poziom pewności każdej
//! reguły opisuje `docs/CLOUD_SERVICES_CONTRACT.md`. Odpowiedź, której nie znamy, jest wynikiem
//! nieznanym, nigdy sukcesem.

use crate::core::database::upload_queue::OtherCall;
use crate::core::upload_outcome::{SendOutcome, other_call_reason};

/// Odpowiedź serwisu. Brak treści oznacza, że nie dało się jej przeczytać do końca.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub retry_after: Option<u64>,
    pub body: Option<String>,
}

const REASON_CHARS: usize = 200;

/// Wysyła jedno żądanie, bez ponawiania i bez przekierowań. Sekrety znikają z treści, zanim
/// zobaczy ją reszta programu.
pub async fn exchange(
    request: reqwest::RequestBuilder,
    secrets: &[&str],
) -> Result<Reply, SendOutcome> {
    exchange_with(request, secrets, |_| {}).await
}

/// Jak [`exchange`], a `headers` widzi nagłówki odpowiedzi.
pub(crate) async fn exchange_with(
    request: reqwest::RequestBuilder,
    secrets: &[&str],
    headers: impl FnOnce(&reqwest::header::HeaderMap),
) -> Result<Reply, SendOutcome> {
    let response = request.send().await.map_err(|error| {
        let reason = redact(&crate::core::http::sanitize_network_error(&error), secrets);
        // Połączenie nie powstało albo żądania nie dało się zbudować: serwis nic nie dostał.
        if error.is_connect() || error.is_builder() {
            SendOutcome::NotSent(reason)
        } else {
            SendOutcome::Unknown(reason)
        }
    })?;
    let status = response.status().as_u16();
    let retry_after = retry_after_of(&response);
    headers(response.headers());
    let body = crate::core::http::read_text_capped(response, crate::core::http::API_RESPONSE_LIMIT)
        .await
        .ok()
        .map(|body| redact(&body, secrets));
    Ok(Reply {
        status,
        retry_after,
        body,
    })
}

/// Nagłówek `Retry-After` odpowiedzi, w sekundach od teraz.
#[must_use]
pub fn retry_after_of(response: &reqwest::Response) -> Option<u64> {
    let value = response.headers().get(reqwest::header::RETRY_AFTER)?;
    parse_retry_after(value.to_str().ok()?, jiff::Timestamp::now().as_second())
}

/// `Retry-After` jako liczba sekund albo data HTTP.
#[must_use]
pub fn parse_retry_after(value: &str, now: i64) -> Option<u64> {
    let value = value.trim();
    value.parse().ok().or_else(|| {
        let at = jiff::fmt::rfc2822::DateTimeParser::new()
            .parse_timestamp(value)
            .ok()?;
        Some(u64::try_from(at.as_second() - now).unwrap_or(0))
    })
}

const REDACTED: &str = "<redacted>";

/// Usuwa sekrety z tekstu, także zapisane jak w adresie, w HTML albo w JSON: serwis potrafi
/// odesłać w opisie błędu całe żądanie.
#[must_use]
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        let secret = secret.trim();
        if !secret.is_empty() {
            out = hide_encoded(&out.replace(secret, REDACTED), secret.as_bytes());
        }
    }
    out
}

fn hide_encoded(text: &str, secret: &[u8]) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if let Some(length) = encoded_length(&bytes[at..], secret) {
            out.extend_from_slice(REDACTED.as_bytes());
            at += length;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Ile bajtów tekstu zajmuje sekret, którego każdy znak może być zapisany inaczej.
fn encoded_length(text: &[u8], secret: &[u8]) -> Option<usize> {
    let mut at = 0;
    for byte in secret {
        at += byte_length(text.get(at..)?, *byte)?;
    }
    Some(at)
}

fn byte_length(text: &[u8], byte: u8) -> Option<usize> {
    if let [b'%', high, low, ..] = text
        && let (Some(high), Some(low)) = (hex(*high), hex(*low))
        && high * 16 + low == byte
    {
        return Some(3);
    }
    let entities: &[&[u8]] = match byte {
        b'&' => &[b"&amp;", b"\\u0026"],
        b'<' => &[b"&lt;", b"\\u003C", b"\\u003c"],
        b'>' => &[b"&gt;", b"\\u003E", b"\\u003e"],
        b'"' => &[b"&quot;", b"&#34;", b"\\\""],
        b'\'' => &[b"&#39;", b"&#039;", b"&apos;"],
        b'/' => &[b"\\/"],
        b'\\' => &[b"\\\\"],
        b' ' => &[b"+"],
        _ => &[],
    };
    entities
        .iter()
        .find(|entity| text.starts_with(entity))
        .map(|entity| entity.len())
        .or_else(|| (text.first() == Some(&byte)).then_some(1))
}

fn hex(digit: u8) -> Option<u8> {
    char::from(digit)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}

/// Krótki powód w jednym wierszu: kod HTTP i treść bez znaczników HTML.
pub(crate) fn say(status: u16, body: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            _ if in_tag => {}
            c if c.is_whitespace() || c.is_control() => text.push(' '),
            c => text.push(c),
        }
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut short: String = words.join(" ").chars().take(REASON_CHARS).collect();
    if short.is_empty() {
        short = "-".to_string();
    }
    if status == 200 {
        short
    } else {
        format!("HTTP {status}: {short}")
    }
}

/// Reguły wspólne dla kodów HTTP; `None` = zależy od serwisu.
fn by_status(reply: &Reply) -> Option<SendOutcome> {
    let reason = || say(reply.status, reply.body.as_deref().unwrap_or(""));
    match reply.status {
        200..=299 | 400 | 409 | 422 => None,
        // Cały serwis odmawia albo adres jest zły: następne żądanie dałoby to samo.
        300..=399 | 401 | 403 | 404 | 405 | 410 | 444 => Some(SendOutcome::Suspend(reason())),
        429 => Some(SendOutcome::TooEarly {
            reason: reason(),
            retry_after: reply.retry_after,
        }),
        408 | 500.. => Some(SendOutcome::Unknown(reason())),
        _ => Some(SendOutcome::Rejected(reason())),
    }
}

/// Kod wspólny albo reguła serwisu dla przeczytanej treści.
pub(crate) fn classify(reply: &Reply, service: impl FnOnce(&str) -> SendOutcome) -> SendOutcome {
    by_status(reply).unwrap_or_else(|| match &reply.body {
        Some(body) => service(body),
        None if reply.status < 300 => SendOutcome::Unknown(format!("HTTP {}: ?", reply.status)),
        None => SendOutcome::Rejected(say(reply.status, "")),
    })
}

fn has(text: &str, words: &[&str]) -> bool {
    let text = text.to_ascii_lowercase();
    words.iter().any(|word| text.contains(word))
}

fn looks_like_html(body: &str) -> bool {
    has(body, &["<html", "<!doctype", "<body"])
}

/// Club Log `putlogs.php`: 200 to przyjęty plik; 400 odrzucenie; 403 zły login lub klucz.
#[must_use]
pub fn clublog_file(reply: &Reply) -> SendOutcome {
    classify(reply, |body| match reply.status {
        200 if looks_like_html(body) => SendOutcome::Unknown(say(200, body)),
        200 => SendOutcome::Accepted,
        201..=299 => SendOutcome::Unknown(say(reply.status, body)),
        status => SendOutcome::Rejected(say(status, body)),
    })
}

/// Pola odpowiedzi QRZ Logbook (`RESULT=…&COUNT=…&REASON=…`), nazwy wielkimi literami.
fn qrz_field<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    body.trim()
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// QRZ Logbook `INSERT` jednego QSO. `replace`: operator kazał nadpisać istniejące QSO.
#[must_use]
pub fn qrz_insert(reply: &Reply, replace: bool) -> SendOutcome {
    classify(reply, |body| {
        let result = qrz_field(body, "RESULT").map(str::to_ascii_uppercase);
        let reason = qrz_field(body, "REASON").unwrap_or("").replace('+', " ");
        let count = qrz_field(body, "COUNT");
        match result.as_deref() {
            Some("OK") if count == Some("1") => SendOutcome::Accepted,
            Some("REPLACE") if replace => SendOutcome::Accepted,
            Some("FAIL") if has(&reason, &["duplicate"]) => SendOutcome::AlreadyThere,
            Some("AUTH") => SendOutcome::Suspend(say(reply.status, body)),
            Some("FAIL")
                if has(
                    &reason,
                    &[
                        "api key",
                        "access key",
                        "invalid key",
                        "subscription",
                        "auth",
                    ],
                ) =>
            {
                SendOutcome::Suspend(say(reply.status, &reason))
            }
            Some("FAIL") if reason.is_empty() => SendOutcome::Rejected(say(reply.status, body)),
            Some("FAIL") => SendOutcome::Rejected(say(reply.status, &reason)),
            _ if reply.status >= 400 => SendOutcome::Rejected(say(reply.status, body)),
            _ => SendOutcome::Unknown(say(reply.status, body)),
        }
    })
}

/// HamQTH `qso_realtime.php`: wynik jest kodem HTTP; 400 z informacją o duplikacie to „już jest”.
#[must_use]
pub fn hamqth(reply: &Reply) -> SendOutcome {
    classify(reply, |body| match reply.status {
        200 if looks_like_html(body) => SendOutcome::Unknown(say(200, body)),
        200 => SendOutcome::Accepted,
        201..=299 => SendOutcome::Unknown(say(reply.status, body)),
        _ if has(body, &["duplicate", "dupe", "already"]) => SendOutcome::AlreadyThere,
        status => SendOutcome::Rejected(say(status, body)),
    })
}

/// HRDLog `NewEntry.aspx`: `<insert>1</insert>` zapisane, `<insert>0</insert>` już było,
/// `<error>` odmowa (zły znak lub kod dotyczą całego konta).
#[must_use]
pub fn hrdlog(reply: &Reply) -> SendOutcome {
    classify(reply, |body| {
        let tag = |name: &str| {
            let lower = body.to_ascii_lowercase();
            let start = lower.find(&format!("<{name}>"))? + name.len() + 2;
            let end = lower[start..].find(&format!("</{name}>"))? + start;
            body.get(start..end).map(str::trim)
        };
        if let Some(error) = tag("error") {
            return if has(error, &["unknown user", "invalid token", "code", "auth"]) {
                SendOutcome::Suspend(say(reply.status, error))
            } else {
                SendOutcome::Rejected(say(reply.status, error))
            };
        }
        match tag("insert").and_then(|count| count.parse::<u32>().ok()) {
            Some(1) => SendOutcome::Accepted,
            Some(0) => SendOutcome::AlreadyThere,
            _ if reply.status >= 400 => SendOutcome::Rejected(say(reply.status, body)),
            _ => SendOutcome::Unknown(say(reply.status, body)),
        }
    })
}

/// Czy każdy wiersz komunikatów mówi o duplikacie; jeden tekst może mieć ich kilka po `<br>`.
fn only_duplicates(messages: &[String]) -> bool {
    let mut lines = messages
        .iter()
        .flat_map(|message| message.split("<br"))
        .map(|line| line.trim_start_matches([' ', '/', '>']).trim())
        .filter(|line| !line.is_empty())
        .peekable();
    lines.peek().is_some() && lines.all(|line| has(line, &["duplicate"]))
}

/// Wavelog i Cloudlog `api/qso`: 201 `created`; `messages` przy 201 znaczą „sprawdź”, bo program
/// zapisuje w nich duplikaty i błędy pojedynczych QSO.
#[must_use]
pub fn cloudlog(reply: &Reply, records: usize) -> SendOutcome {
    classify(reply, |body| {
        let json: Option<serde_json::Value> = serde_json::from_str(body.trim()).ok();
        let status = json
            .as_ref()
            .and_then(|json| json.get("status")?.as_str().map(str::to_ascii_lowercase));
        let messages: Vec<String> = json
            .as_ref()
            .and_then(|json| json.get("messages")?.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .map(|message| {
                message
                    .as_str()
                    .map_or_else(|| message.to_string(), str::to_string)
            })
            .filter(|message| !message.trim().is_empty())
            .collect();
        let told = || say(reply.status, &messages.join("; "));
        match status.as_deref() {
            Some("created") if messages.is_empty() => SendOutcome::Accepted,
            Some("created")
                if messages
                    .iter()
                    .all(|message| has(message, &["duplicate", "already"])) =>
            {
                if records == 1 {
                    SendOutcome::AlreadyThere
                } else {
                    SendOutcome::Accepted
                }
            }
            // Wavelog odpowiada 400 `abort`, gdy choć jedno QSO się nie nadaje albo już jest,
            // a dobre z tej samej paczki zapisuje. Same duplikaty znaczą więc, że w serwisie
            // są już wszystkie; przy innym błędzie mniejsze paczki pokażą, które QSO jest złe.
            Some("abort") if records > 1 && only_duplicates(&messages) => SendOutcome::Accepted,
            Some("abort" | "created") if records > 1 => SendOutcome::Mixed(told()),
            Some("abort") if messages.iter().any(|message| has(message, &["duplicate"])) => {
                SendOutcome::AlreadyThere
            }
            Some("created") => SendOutcome::Unknown(told()),
            _ if reply.status >= 400 => SendOutcome::Rejected(say(reply.status, body)),
            _ => SendOutcome::Unknown(say(reply.status, body)),
        }
    })
}

/// eQSL `ImportADIF`: treść jest rozstrzygana przez [`crate::cloud::eqsl`], tu dochodzi znaczenie
/// ostrzeżeń: rekord „Duplicate” jest już w serwisie.
#[must_use]
pub fn eqsl(reply: &Reply, records: usize) -> SendOutcome {
    use crate::cloud::eqsl::{EqslClassification, classify_eqsl_response};
    classify(reply, |body| {
        if has(body, &["error: no match on eqsl_user/eqsl_pswd"]) {
            return SendOutcome::Suspend(say(reply.status, body));
        }
        if has(body, &["error: the system is down"]) {
            return SendOutcome::TooEarly {
                reason: say(reply.status, body),
                retry_after: None,
            };
        }
        // Ostrzeżenia bywają w jednym wierszu, rozdzielone `<BR>`.
        let lower = body.to_ascii_lowercase();
        let warnings: Vec<&str> = lower.split("warning:").skip(1).collect();
        let duplicates = warnings
            .iter()
            .filter(|warning| {
                has(
                    warning.split("result:").next().unwrap_or(""),
                    &["duplicate"],
                )
            })
            .count();
        let reason = say(reply.status, body);
        match classify_eqsl_response(reply.status, body) {
            EqslClassification::RecordsResult { added, total } if total == records => {
                if added == records {
                    SendOutcome::Accepted
                } else if added < records && added + duplicates == records {
                    if records == 1 {
                        SendOutcome::AlreadyThere
                    } else {
                        SendOutcome::Accepted
                    }
                } else if added > records {
                    SendOutcome::Unknown(reason)
                } else if records == 1 {
                    SendOutcome::Rejected(reason)
                } else {
                    SendOutcome::Mixed(reason)
                }
            }
            // Błąd jednego rekordu („… for date …”) zatrzymuje całą paczkę: mniejsze pokażą,
            // które QSO jest złe.
            _ if reply.status == 200 && has(body, &["error:"]) && has(body, &["for date"]) => {
                if records > 1 {
                    SendOutcome::Mixed(reason)
                } else {
                    SendOutcome::Rejected(reason)
                }
            }
            EqslClassification::FatalNothingImported { .. } => SendOutcome::Rejected(reason),
            EqslClassification::WarningsOnly { .. } if records == 1 => {
                if duplicates == 1 {
                    SendOutcome::AlreadyThere
                } else {
                    SendOutcome::Rejected(reason)
                }
            }
            EqslClassification::WarningsOnly { .. } => SendOutcome::Mixed(reason),
            EqslClassification::RecordsResult { .. }
            | EqslClassification::FatalAmbiguous { .. }
            | EqslClassification::NoResult { .. } => SendOutcome::Unknown(reason),
        }
    })
}

/// TQSL: tylko kod 0 to sukces. Błędy certyfikatu, lokalizacji i odmowa LoTW dotyczą całej
/// konfiguracji, więc wstrzymują serwis; kod 9 nie mówi, które QSO pominięto.
///
/// Paczka zrobiona innym znakiem niż znak dziennika (`other`) nie pasuje do wybranej lokalizacji
/// stacji, więc odmowa dotyczy tylko jej: QSO czekają na decyzję, a reszta kolejki idzie dalej.
#[must_use]
pub fn lotw(run: &crate::cloud::lotw::TqslRun, other: Option<&OtherCall>) -> SendOutcome {
    use crate::cloud::lotw::TqslStatus;
    let reason = say(200, &run.describe());
    if let Some(other) = other
        && matches!(
            run.status,
            TqslStatus::NoQsosProcessed
                | TqslStatus::RejectedByLotw
                | TqslStatus::TqslError
                | TqslStatus::TqslLibError
        )
    {
        return SendOutcome::Rejected(other_call_reason(&other.own, &other.journal, &reason));
    }
    match run.status {
        TqslStatus::Success => SendOutcome::Accepted,
        TqslStatus::NoQsosProcessed => SendOutcome::Rejected(reason),
        TqslStatus::SomeQsosProcessed => SendOutcome::Mixed(reason),
        TqslStatus::ConnectionError | TqslStatus::InputFileError | TqslStatus::OutputFileError => {
            SendOutcome::NotSent(reason)
        }
        TqslStatus::CancelledByUser
        | TqslStatus::RejectedByLotw
        | TqslStatus::TqslError
        | TqslStatus::TqslLibError
        | TqslStatus::SyntaxError => SendOutcome::Suspend(reason),
        TqslStatus::UnexpectedResponse | TqslStatus::TimedOut | TqslStatus::Unknown => {
            SendOutcome::Unknown(reason)
        }
    }
}

#[cfg(test)]
#[path = "classify_tests.rs"]
mod tests;
