// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Klient Cloudlog API (Cloudlog REST API JSON)

use crate::cloud::classify;
use crate::core::upload_outcome::{REASON_HTTPS, SendOutcome};
use serde_json::json;

/// Czy klucz API wolno wysłać pod ten adres (`10B.1h`, `F-MED-21`): `https://` zawsze, a
/// `http://` tylko w sieci lokalnej — adres pętli zwrotnej, prywatny (RFC 1918, ULA),
/// link-local albo nazwa bez domeny / w strefie lokalnej (`.local`, `.lan`, `.home.arpa`).
pub(crate) fn cleartext_allowed(server_url: &str) -> bool {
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

    /// Wysyła `records` QSO jednym żądaniem, bez ponawiania i bez przekierowań. Klucz API jest w
    /// treści JSON, więc `http://` jest dozwolone tylko w sieci lokalnej.
    pub async fn send(&self, adif: &str, records: usize) -> SendOutcome {
        if !cleartext_allowed(&self.server_url) {
            return SendOutcome::Suspend(REASON_HTTPS.to_string());
        }
        let profile = match self.station_id.trim() {
            "" => "1",
            profile => profile,
        };
        let request = crate::core::http::http_client_no_redirect(30)
            .post(format!(
                "{}/qso",
                crate::cloud::wavelog::api_base(&self.server_url)
            ))
            .json(&json!({
                "key": self.api_key,
                "station_profile_id": profile,
                "type": "adif",
                "string": adif
            }));
        match classify::exchange(request, &[&self.api_key]).await {
            Ok(reply) => classify::cloudlog(&reply, records),
            Err(outcome) => outcome,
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
