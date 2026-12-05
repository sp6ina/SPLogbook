// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::core::xml::extract_tag;

/// Dane korespondenta pobrane z internetowej bazy danych (QRZ.COM / HamQTH)
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct CallbookData {
    pub callsign: String,
    pub name: Option<String>,
    pub qth: Option<String>,
    pub gridsquare: Option<String>,
    pub state: Option<String>,
    pub dxcc: Option<u32>,
    pub country: Option<String>,
    pub qsl_manager: Option<String>,
    pub email: Option<String>,
    pub image_url: Option<String>,
}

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
        let resp = url
            .get(&self.client)
            .send()
            .await
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            })?
            .text()
            .await
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            })?;

        if let Some(key) = extract_tag(&resp, "Key") {
            self.session_key = Some(key);
            Ok(())
        } else if let Some(err) = extract_tag(&resp, "Error") {
            Err(format!("Błąd logowania QRZ.COM: {err}").into())
        } else {
            Err("Nieznana odpowiedź serwera QRZ.COM".into())
        }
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
        let resp = url
            .get(&self.client)
            .send()
            .await
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            })?
            .text()
            .await
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            })?;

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
            let retry_resp = retry_url
                .get(&self.client)
                .send()
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                    crate::core::http::sanitize_network_error(&e).into()
                })?
                .text()
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                    crate::core::http::sanitize_network_error(&e).into()
                })?;
            return Self::parse_qrz_response(&retry_resp, callsign);
        }

        Self::parse_qrz_response(&resp, callsign)
    }

    fn parse_qrz_response(
        xml: &str,
        callsign: &str,
    ) -> Result<CallbookData, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(err) = extract_tag(xml, "Error") {
            return Err(format!("QRZ: {err}").into());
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

    /// Przesyła rekordy ADIF do QRZ.com Logbook API za pomocą klucza API.
    ///
    /// QRZ potwierdza pojedynczy przebieg `RESULT=OK` oraz `COUNT=1`; `COUNT=0` oznacza
    /// odrzucenie. Żądania nie są ponawiane automatycznie, bo ponowienie `INSERT` po
    /// utracie odpowiedzi mogłoby zdublować QSO.
    pub async fn upload_to_logbook(
        api_key: &str,
        adif_content: &str,
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let client = crate::core::http::http_client_no_redirect(30);

        let resp = client
            .post("https://logbook.qrz.com/api")
            .form(&[
                ("KEY", api_key),
                ("ACTION", "INSERT"),
                ("ADIF", adif_content),
            ])
            .send()
            .await
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            })?;

        let status = resp.status();
        let body = resp.text().await?;
        classify_logbook_http_response(status, &body)?;
        Ok(format!("QRZ Logbook sukces: {}", body.trim()))
    }
}

/// Weryfikuje kod HTTP i treść odpowiedzi QRZ Logbook.
pub(crate) fn classify_logbook_http_response(
    status: reqwest::StatusCode,
    body: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !status.is_success() {
        return Err(format!("QRZ Logbook błąd HTTP {}: {}", status.as_u16(), body.trim()).into());
    }
    parse_logbook_response(body).map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
        format!("QRZ Logbook błąd: {error}; odpowiedź: {}", body.trim()).into()
    })
}

/// Błąd klasyfikacji odpowiedzi QRZ Logbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogbookResponseError {
    /// Radio odrzuciło operację (`RESULT=FAIL`/`RESULT=REPLACE`).
    Rejected,
    /// Brak wymaganego potwierdzenia `RESULT=OK` i `COUNT=1`.
    MissingConfirmation,
}

impl std::fmt::Display for LogbookResponseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => write!(f, "operacja odrzucona"),
            Self::MissingConfirmation => {
                write!(f, "brak potwierdzenia RESULT=OK i COUNT=1")
            }
        }
    }
}

/// Klasyfikuje odpowiedź QRZ Logbook: sukces wymaga dokładnie `RESULT=OK` i `COUNT=1`.
pub(crate) fn parse_logbook_response(body: &str) -> Result<(), LogbookResponseError> {
    let mut result_val: Option<String> = None;
    let mut count_val: Option<String> = None;

    for pair in body.trim().split('&') {
        let Some((key, val)) = pair.split_once('=') else {
            continue;
        };
        let key_upper = key.trim().to_ascii_uppercase();
        let val_upper = val.trim().to_ascii_uppercase();
        match key_upper.as_str() {
            "RESULT" => result_val = Some(val_upper),
            "COUNT" => count_val = Some(val_upper),
            _ => {}
        }
    }

    match result_val.as_deref() {
        Some("FAIL" | "REPLACE") => Err(LogbookResponseError::Rejected),
        Some("OK") if count_val.as_deref() == Some("1") => Ok(()),
        _ => Err(LogbookResponseError::MissingConfirmation),
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_logbook_http_response, parse_logbook_response};

    #[test]
    fn logbook_response_requires_ok_and_one_inserted_record() {
        assert!(parse_logbook_response("RESULT=OK&COUNT=1&LOGID=123").is_ok());
        assert!(parse_logbook_response("RESULT=FAIL&COUNT=0&REASON=bad").is_err());
        assert!(parse_logbook_response("RESULT=OK&COUNT=0").is_err());
        assert!(parse_logbook_response("RESULT=OK&COUNT=10").is_err());
        assert!(parse_logbook_response("RESULT=OK&COUNT=11&LOGID=99").is_err());
        assert!(parse_logbook_response("STATUS=OK").is_err());
        assert!(parse_logbook_response("RESULT=REPLACE&COUNT=1").is_err());

        assert!(
            classify_logbook_http_response(
                reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                "RESULT=OK&COUNT=1"
            )
            .is_err()
        );
        assert!(
            classify_logbook_http_response(reqwest::StatusCode::OK, "RESULT=OK&COUNT=1").is_ok()
        );
    }
}
