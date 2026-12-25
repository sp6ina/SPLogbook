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
        let resp =
            crate::core::http::read_text_capped(response, crate::core::http::API_RESPONSE_LIMIT)
                .await?;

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
        let response = url.get(&self.client).send().await.map_err(
            |e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            },
        )?;
        let resp =
            crate::core::http::read_text_capped(response, crate::core::http::API_RESPONSE_LIMIT)
                .await?;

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
            let retry_resp = crate::core::http::read_text_capped(
                retry_response,
                crate::core::http::API_RESPONSE_LIMIT,
            )
            .await?;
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
