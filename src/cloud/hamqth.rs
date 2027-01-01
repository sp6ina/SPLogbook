// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Klient HamQTH.com (Realtime ADIF Upload & XML Callbook)

use crate::cloud::classify;
use crate::cloud::qrz::CallbookData;
use crate::core::callbook::read_ok;
use crate::core::i18n::{Msg, key};
use crate::core::upload_outcome::SendOutcome;
use crate::core::xml::extract_tag;

#[derive(Debug)]
pub enum HamQthError {
    NotConfigured,
    Http(String),
    Server(String),
    LoginFailed(String),
    SessionCreateFailed,
    EmptyCallsign,
    NotFound,
    UnknownAuthResponse,
}

impl std::fmt::Display for HamQthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => write!(f, "HamQTH.com username or password is not configured"),
            Self::Http(detail) => write!(f, "HTTP error: {detail}"),
            Self::Server(detail) => write!(f, "HamQTH.com response: {detail}"),
            Self::LoginFailed(detail) => write!(f, "HamQTH login failed: {detail}"),
            Self::SessionCreateFailed => write!(f, "Failed to create HamQTH session"),
            Self::EmptyCallsign => write!(f, "Empty callsign"),
            Self::NotFound => write!(f, "Callsign not found in HamQTH"),
            Self::UnknownAuthResponse => write!(f, "Unknown HamQTH authorization response"),
        }
    }
}

impl std::error::Error for HamQthError {}

impl HamQthError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::NotConfigured => Msg::new(key::HAMQTH_ERR_NOT_CONFIGURED),
            Self::Http(detail) => Msg::new(key::HAMQTH_ERR_HTTP).arg("detail", detail),
            Self::Server(detail) | Self::LoginFailed(detail) => {
                Msg::new(key::HAMQTH_ERR_SERVER).arg("detail", detail)
            }
            _ => Msg::new(key::HAMQTH_ERR_SERVER).arg("detail", self.to_string()),
        }
    }
}

/// Oficjalny endpoint dopisania jednego QSO.
pub(crate) const HAMQTH_UPLOAD_URL: &str = "https://www.hamqth.com/qso_realtime.php";

/// Wysyła jedno QSO do HamQTH: jeden POST bez ponawiania i bez przekierowań.
pub async fn send(endpoint: &str, username: &str, password: &str, adif: &str) -> SendOutcome {
    let request = crate::core::http::http_client_no_redirect(30)
        .post(endpoint)
        .form(&[("u", username.trim()), ("p", password), ("adif", adif)]);
    match classify::exchange(request, &[password]).await {
        Ok(reply) => classify::hamqth(&reply),
        Err(outcome) => outcome,
    }
}

pub struct HamQthXmlClient {
    client: reqwest::Client,
    pub username: String,
    pub password: String,
    session_id: Option<String>,
}

impl HamQthXmlClient {
    pub fn new(username: String, password: String) -> Self {
        let client = crate::core::http::http_client_no_redirect(10);

        Self {
            client,
            username,
            password,
            session_id: None,
        }
    }

    /// Logowanie do darmowego API XML HamQTH i pobranie session_id
    pub async fn login(&mut self) -> Result<String, HamQthError> {
        if self.username.is_empty() || self.password.is_empty() {
            return Err(HamQthError::NotConfigured);
        }

        let url = crate::core::http::SecretUrl::parse_with_params(
            "https://www.hamqth.com/xml.php",
            &[("u", self.username.as_str()), ("p", self.password.as_str())],
        )
        .map_err(|e| HamQthError::Http(e.to_string()))?;
        let resp = url
            .get(&self.client)
            .send()
            .await
            .map_err(|e| HamQthError::Http(crate::core::http::sanitize_network_error(&e)))?;
        let xml = text_of(resp).await?;

        let sid = self.session_from(&xml)?;
        self.session_id = Some(sid.clone());
        Ok(sid)
    }

    /// Numer sesji z odpowiedzi na logowanie. Opis błędu traci hasło, gdyby serwis je odesłał.
    fn session_from(&self, xml: &str) -> Result<String, HamQthError> {
        if let Some(sid) = extract_tag(xml, "session_id") {
            Ok(sid)
        } else if let Some(err) = extract_tag(xml, "error") {
            let err = crate::cloud::classify::redact(&err, &[&self.password]);
            Err(HamQthError::LoginFailed(err))
        } else {
            Err(HamQthError::UnknownAuthResponse)
        }
    }

    /// Pobiera pełne dane korespondenta (w tym zdjęcie profilowe) z bazy HamQTH
    pub async fn lookup_callsign(&mut self, callsign: &str) -> Result<CallbookData, HamQthError> {
        let clean = callsign.trim().to_uppercase();
        if clean.is_empty() {
            return Err(HamQthError::EmptyCallsign);
        }

        if self.session_id.is_none() {
            self.login().await?;
        }

        let sid = self
            .session_id
            .as_ref()
            .ok_or(HamQthError::SessionCreateFailed)?;

        let url = crate::core::http::SecretUrl::parse_with_params(
            "https://www.hamqth.com/xml.php",
            &[
                ("id", sid.as_str()),
                ("callsign", clean.as_str()),
                ("prg", "SPLogbook"),
            ],
        )
        .map_err(|e| HamQthError::Http(e.to_string()))?;
        let resp = url
            .get(&self.client)
            .send()
            .await
            .map_err(|e| HamQthError::Http(crate::core::http::sanitize_network_error(&e)))?;
        let xml = text_of(resp).await?;

        // Jeśli sesja wygasła, zaloguj się ponownie
        let is_session_error = extract_tag(&xml, "error")
            .is_some_and(|err| err.to_ascii_lowercase().contains("session"))
            || xml.to_ascii_lowercase().contains("session does not exist")
            || xml.to_ascii_lowercase().contains("session expired");
        if is_session_error {
            self.session_id = None;
            self.login().await?;
            let sid2 = self
                .session_id
                .as_ref()
                .ok_or(HamQthError::SessionCreateFailed)?;
            let url2 = crate::core::http::SecretUrl::parse_with_params(
                "https://www.hamqth.com/xml.php",
                &[
                    ("id", sid2.as_str()),
                    ("callsign", clean.as_str()),
                    ("prg", "SPLogbook"),
                ],
            )
            .map_err(|e| HamQthError::Http(e.to_string()))?;
            let resp2 =
                url2.get(&self.client).send().await.map_err(|e| {
                    HamQthError::Http(crate::core::http::sanitize_network_error(&e))
                })?;
            let xml2 = text_of(resp2).await?;
            return Self::parse_hamqth_xml(&xml2);
        }

        Self::parse_hamqth_xml(&xml)
    }

    fn parse_hamqth_xml(xml: &str) -> Result<CallbookData, HamQthError> {
        if xml.contains("<error>") {
            return Err(HamQthError::NotFound);
        }

        // Bez znaku to nie jest odpowiedź o stacji, np. strona błędu z kodem 200.
        let call = extract_tag(xml, "callsign").ok_or(HamQthError::NotFound)?;
        let name = extract_tag(xml, "nick").or_else(|| extract_tag(xml, "name"));
        let qth = extract_tag(xml, "qth");
        let grid = extract_tag(xml, "grid");
        let country = extract_tag(xml, "country");
        let dxcc = extract_tag(xml, "adif").and_then(|d| d.parse::<u32>().ok());
        let qsl_manager = extract_tag(xml, "qsl_via");
        let image_url = extract_tag(xml, "picture");

        Ok(CallbookData {
            callsign: call,
            name,
            qth,
            gridsquare: grid,
            state: extract_tag(xml, "us_state"),
            dxcc,
            country,
            qsl_manager,
            email: extract_tag(xml, "email"),
            image_url,
        })
    }
}

async fn text_of(resp: reqwest::Response) -> Result<String, HamQthError> {
    let body = read_ok(resp).await;
    body.map(|body| String::from_utf8_lossy(&body).into_owned())
        .map_err(|e| HamQthError::Http(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strona bez rekordu stacji nie jest odpowiedzią o stacji, a encje są rozkodowane.
    #[test]
    fn v160_7b_a_hamqth_answer_without_a_station_is_an_error() {
        for page in ["", "<html><body>maintenance</body></html>"] {
            assert!(HamQthXmlClient::parse_hamqth_xml(page).is_err(), "{page}");
        }
        let good = "<search><callsign>K1AA</callsign><nick>A &amp; B</nick><qth></qth></search>";
        let data = HamQthXmlClient::parse_hamqth_xml(good).unwrap();
        assert_eq!((data.name.as_deref(), data.qth), (Some("A & B"), None));
    }

    #[test]
    fn callbook_reads_qsl_via_field() {
        let xml = "<HamQTH><callsign>SP6INA</callsign><qsl_via>Via manager</qsl_via></HamQTH>";
        let data = HamQthXmlClient::parse_hamqth_xml(xml).expect("parse callbook");
        assert_eq!(data.qsl_manager.as_deref(), Some("Via manager"));
    }

    /// Serwis callbooka może odesłać w opisie błędu całe zapytanie z hasłem.
    #[test]
    fn v160_4b_a_hamqth_callbook_error_never_shows_the_password() {
        let client = HamQthXmlClient::new("SP6INA".into(), "TESTSECRET+/=&%".into());
        let answer = "<error>xml.php?p=TESTSECRET%2B%2F%3D%26%25 wrong</error>";
        let error = client.session_from(answer).unwrap_err().to_string();
        assert!(error.contains("?p=<redacted> wrong"), "{error}");
        let answer = "<session_id>abc</session_id>";
        assert_eq!(client.session_from(answer).unwrap(), "abc");
    }
}
