// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Klient Cloudlog API (Cloudlog REST API JSON)

use crate::core::adif::export_adif;
use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use serde_json::json;

#[derive(Debug)]
pub enum CloudlogError {
    NotConfigured,
    Http(String),
    Server { status: u16, body: String },
}

impl std::fmt::Display for CloudlogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => write!(f, "Cloudlog server URL or API key is not configured"),
            Self::Http(detail) => write!(f, "HTTP error: {detail}"),
            Self::Server { status, body } => write!(f, "Cloudlog server error [{status}]: {body}"),
        }
    }
}

impl std::error::Error for CloudlogError {}

impl CloudlogError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::NotConfigured => Msg::new(key::CLOUDLOG_ERR_NOT_CONFIGURED),
            Self::Http(detail) => Msg::new(key::CLOUDLOG_ERR_HTTP).arg("detail", detail),
            Self::Server { status, body } => Msg::new(key::CLOUDLOG_ERR_SERVER)
                .arg("status", *status)
                .arg("body", body),
        }
    }
}

/// Czy klucz API wolno wysłać pod ten adres (`10B.1h`, `F-MED-21`): `https://` zawsze, a
/// `http://` tylko w sieci lokalnej — adres pętli zwrotnej, prywatny (RFC 1918, ULA),
/// link-local albo nazwa bez domeny / w strefie lokalnej (`.local`, `.lan`, `.home.arpa`).
fn cleartext_allowed(server_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(server_url) else {
        return false;
    };
    match url.scheme() {
        "https" => true,
        "http" => {
            let Some(host) = url.host_str() else {
                return false;
            };
            let bare = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
                return match ip {
                    std::net::IpAddr::V4(v4) => {
                        v4.is_loopback() || v4.is_private() || v4.is_link_local()
                    }
                    std::net::IpAddr::V6(v6) => {
                        let first = v6.segments()[0];
                        v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
                    }
                };
            }
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            !name.contains('.')
                || ["local", "lan", "home.arpa", "internal", "localhost"]
                    .iter()
                    .any(|zone| name == *zone || name.ends_with(&format!(".{zone}")))
        }
        _ => false,
    }
}

pub struct CloudlogClient {
    pub server_url: String,
    pub api_key: String,
    pub station_id: String,
}

impl CloudlogClient {
    pub fn new(server_url: &str, api_key: String, station_id: String) -> Self {
        Self {
            server_url: server_url.trim_end_matches('/').to_string(),
            api_key,
            station_id,
        }
    }

    /// Wysyła łączność do Cloudlog przez oficjalne REST API
    pub async fn upload_qso(&self, qso: &QsoRecord) -> Result<String, CloudlogError> {
        if self.server_url.is_empty() || self.api_key.is_empty() {
            return Err(CloudlogError::NotConfigured);
        }
        if !cleartext_allowed(&self.server_url) {
            return Err(CloudlogError::Http(
                "Cloudlog: serwer w internecie wymaga adresu https:// (klucz API)".to_string(),
            ));
        }

        let station_call = if self.station_id.trim().is_empty() {
            "SPLogbook"
        } else {
            self.station_id.trim()
        };
        let adif_record = export_adif(std::slice::from_ref(qso), "SPLogbook", station_call);
        let endpoint = format!("{}/index.php/api/qso", self.server_url);

        let payload = json!({
            "key": self.api_key,
            "station_profile_id": self.station_id,
            "type": "adif",
            "string": adif_record
        });

        // Klucz API jest wysyłany w JSON: bez przekierowań i bez ponawiania POST.
        let resp = crate::core::http::http_client_no_redirect(30)
            .post(&endpoint)
            .header("Content-Type", "application/json")
            .json(&payload)
            .send()
            .await
            .map_err(|e| CloudlogError::Http(crate::core::http::sanitize_network_error(&e)))?;

        let status = resp.status();
        let body = crate::core::http::read_text_capped(resp, crate::core::http::API_RESPONSE_LIMIT)
            .await
            .unwrap_or_else(|_| "Brak treści odpowiedzi".to_string());

        if status.is_success() {
            Ok(format!("Pomyślnie przesłano do Cloudlog: {body}"))
        } else {
            Err(CloudlogError::Server {
                status: status.as_u16(),
                body,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `10B.1h` (`F-MED-21`): klucz API przez `http://` tylko w sieci lokalnej.
    #[test]
    fn f_med_21_cleartext_only_in_the_local_network() {
        for local in [
            "http://127.0.0.1/cloudlog",
            "http://localhost:8086",
            "http://192.168.1.20/wavelog",
            "http://10.0.0.5",
            "http://[::1]:8080",
            "http://[fd12::5]/",
            "http://nas",
            "http://wavelog.local",
            "http://server.home.arpa",
            "https://log.example.com",
            "https://203.0.113.5",
        ] {
            assert!(cleartext_allowed(local), "{local}");
        }
        for public in [
            "http://log.example.com",
            "http://203.0.113.5/cloudlog",
            "http://[2001:db8::5]/",
            "ftp://192.168.1.20",
            "not a url",
        ] {
            assert!(!cleartext_allowed(public), "{public}");
        }
    }
}
