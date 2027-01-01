// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use reqwest::Client;

use crate::cloud::classify;
use crate::core::upload_outcome::SendOutcome;
use crate::core::xml::extract_tag;

pub use crate::core::callbook::CallbookData;

/// Bezpieczny klient HTTPS do QRZ.COM XML Data Service
pub struct QrzClient {
    client: Client,
    username: String,
    password: String,
    session_key: Option<String>,
}

impl QrzClient {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        let client = crate::core::http::http_client_no_redirect(10);

        Self {
            client,
            username: username.into(),
            password: password.into(),
            session_key: None,
        }
    }

    /// Loguje się do QRZ.COM i pobiera token sesji
    pub async fn login(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let url = crate::core::http::SecretUrl::parse_with_params(
            "https://xmldata.qrz.com/xml/current/",
            &[
                ("username", self.username.as_str()),
                ("password", self.password.as_str()),
                ("agent", "SPLogbook"),
            ],
        )?;
        let response = url.get(&self.client).send().await.map_err(
            |e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            },
        )?;
        let resp = text_of(response).await?;

        self.session_key = Some(self.session_from(&resp)?);
        Ok(())
    }

    /// Klucz sesji z odpowiedzi na logowanie. Opis błędu traci hasło, gdyby serwis je odesłał.
    fn session_from(&self, resp: &str) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(key) = extract_tag(resp, "Key") {
            Ok(key)
        } else if let Some(err) = extract_tag(resp, "Error") {
            let err = crate::cloud::classify::redact(&err, &[&self.password]);
            Err(format!("Błąd logowania QRZ.COM: {err}").into())
        } else {
            Err("Nieznana odpowiedź serwera QRZ.COM".into())
        }
    }

    /// Dane stacji z odpowiedzi; opis błędu bez hasła i klucza sesji.
    fn station_from(
        &self,
        resp: &str,
        callsign: &str,
    ) -> Result<CallbookData, Box<dyn std::error::Error + Send + Sync>> {
        Self::parse_qrz_response(resp, callsign).map_err(|error| {
            let key = self.session_key.as_deref().unwrap_or_default();
            crate::cloud::classify::redact(&error.to_string(), &[&self.password, key]).into()
        })
    }

    /// Pobiera dane stacji po znaku wywoławczym
    pub async fn lookup(
        &mut self,
        callsign: &str,
    ) -> Result<CallbookData, Box<dyn std::error::Error + Send + Sync>> {
        if self.session_key.is_none() {
            self.login().await?;
        }

        let key = self
            .session_key
            .as_ref()
            .ok_or_else(|| "Nie udało się utworzyć sesji QRZ.COM".to_string())?;
        let url = crate::core::http::SecretUrl::parse_with_params(
            "https://xmldata.qrz.com/xml/current/",
            &[("s", key.as_str()), ("callsign", callsign)],
        )?;
        let response = url.get(&self.client).send().await.map_err(
            |e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            },
        )?;
        let resp = text_of(response).await?;

        // Jeśli sesja wygasła, zaloguj się ponownie i ponów
        if resp.contains("Session Timeout") || resp.contains("Invalid session key") {
            self.login().await?;
            let new_key = self
                .session_key
                .as_ref()
                .ok_or_else(|| "Nie udało się utworzyć sesji QRZ.COM".to_string())?;
            let retry_url = crate::core::http::SecretUrl::parse_with_params(
                "https://xmldata.qrz.com/xml/current/",
                &[("s", new_key.as_str()), ("callsign", callsign)],
            )?;
            let retry_response = retry_url.get(&self.client).send().await.map_err(
                |e| -> Box<dyn std::error::Error + Send + Sync> {
                    crate::core::http::sanitize_network_error(&e).into()
                },
            )?;
            let retry_resp = text_of(retry_response).await?;
            return self.station_from(&retry_resp, callsign);
        }

        self.station_from(&resp, callsign)
    }

    fn parse_qrz_response(
        xml: &str,
        callsign: &str,
    ) -> Result<CallbookData, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(err) = extract_tag(xml, "Error") {
            return Err(format!("QRZ: {err}").into());
        }
        // Rekord stacji ma pole `call`; bez niego to nie jest odpowiedź o stacji.
        if !xml.contains("<Callsign") || extract_tag(xml, "call").is_none() {
            return Err("QRZ: ?".into());
        }

        let fname = extract_tag(xml, "fname");
        let name = extract_tag(xml, "name");
        let full_name = match (fname, name) {
            (Some(f), Some(n)) => Some(format!("{f} {n}")),
            (Some(f), None) => Some(f),
            (None, Some(n)) => Some(n),
            (None, None) => None,
        };

        let qth = extract_tag(xml, "addr2");
        let gridsquare = extract_tag(xml, "grid");
        let state = extract_tag(xml, "state");
        let dxcc = extract_tag(xml, "dxcc").and_then(|d| d.parse().ok());
        let country = extract_tag(xml, "country");
        let qsl_manager = extract_tag(xml, "qslmgr");
        let email = extract_tag(xml, "email");
        let image_url = extract_tag(xml, "image");

        Ok(CallbookData {
            callsign: callsign.to_uppercase(),
            name: full_name,
            qth,
            gridsquare,
            state,
            dxcc,
            country,
            qsl_manager,
            email,
            image_url,
        })
    }
}

/// Treść odpowiedzi bazy znaków; strona błędu nie jest danymi stacji.
async fn text_of(resp: reqwest::Response) -> Result<String, crate::core::callbook::CallbookError> {
    let body = crate::core::callbook::read_ok(resp).await?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Adres QRZ Logbook API.
pub(crate) const QRZ_LOGBOOK_URL: &str = "https://logbook.qrz.com/api";

/// Dopisuje jedno QSO do dziennika QRZ (`ACTION=INSERT`), bez ponawiania i bez przekierowań.
/// `replace` zastępuje QSO, które już tam jest; tylko na wyraźne polecenie operatora.
pub async fn insert(endpoint: &str, api_key: &str, adif: &str, replace: bool) -> SendOutcome {
    let mut form = vec![
        ("KEY", api_key.trim()),
        ("ACTION", "INSERT"),
        ("ADIF", adif),
    ];
    if replace {
        form.push(("OPTION", "REPLACE"));
    }
    let request = crate::core::http::http_client_no_redirect(30)
        .post(endpoint)
        .form(&form);
    match classify::exchange(request, &[api_key]).await {
        Ok(reply) => classify::qrz_insert(&reply, replace),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strona bez rekordu stacji nie jest „znalezioną stacją bez danych”.
    #[test]
    fn v160_7b_a_qrz_answer_without_a_station_is_an_error() {
        for page in [
            "",
            "<html><body>maintenance</body></html>",
            "<QRZDatabase><Session><Key>a</Key></Session></QRZDatabase>",
        ] {
            assert!(
                QrzClient::parse_qrz_response(page, "K1AA").is_err(),
                "{page}"
            );
        }
        let good =
            "<QRZDatabase><Callsign><call>K1AA</call><fname>Ann</fname></Callsign></QRZDatabase>";
        let data = QrzClient::parse_qrz_response(good, "K1AA").unwrap();
        assert_eq!(data.name.as_deref(), Some("Ann"));
    }

    /// Serwis callbooka może odesłać w opisie błędu całe zapytanie z hasłem.
    #[test]
    fn v160_4b_a_qrz_callbook_error_never_shows_the_password() {
        let mut client = QrzClient::new("SP6INA", "TESTSECRET+/=&%");
        client.session_key = Some("KEYSECRET1".into());
        let answer = "<Error>?password=TESTSECRET%2B%2F%3D%26%25&s=KEYSECRET1</Error>";
        let login = client.session_from(answer).unwrap_err().to_string();
        let lookup = client.station_from(answer, "K1AA").unwrap_err().to_string();
        assert!(!login.contains("TESTSECRET"), "{login}");
        assert!(!lookup.contains("SECRET"), "{lookup}");
        assert!(login.contains("?password=<redacted>"), "{login}");
        assert_eq!(client.session_from("<Key>abc</Key>").unwrap(), "abc");
    }
}
