// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Msg, key};

#[derive(Debug, Clone, serde::Deserialize)]
pub struct WsprSpot {
    pub callsign: String,
    pub frequency: f64,
    pub snr: i32,
    pub gridsquare: String,
}

#[derive(Debug, Clone)]
pub enum WsprError {
    InvalidCallsign,
    Http(String),
    Server(u16),
    /// Odpowiedź nie jest listą spotów (np. strona o przerwie w pracy serwisu).
    Format,
}

impl std::fmt::Display for WsprError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCallsign => write!(f, "Invalid or empty callsign"),
            Self::Http(detail) => write!(f, "HTTP error: {detail}"),
            Self::Server(status) => write!(f, "Server returned: {status}"),
            Self::Format => write!(f, "Unexpected response"),
        }
    }
}

impl std::error::Error for WsprError {}

impl WsprError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::InvalidCallsign => Msg::new(key::WSPR_ERR_INVALID_CALLSIGN),
            Self::Http(detail) => Msg::new(key::WSPR_ERR_HTTP).arg("detail", detail),
            Self::Server(status) => Msg::new(key::WSPR_ERR_SERVER).arg("status", *status),
            Self::Format => Msg::new(key::FEED_ERROR_FORMAT),
        }
    }
}

pub async fn fetch_wspr_spots(my_callsign: &str) -> Result<Vec<WsprSpot>, WsprError> {
    fetch_from("https://db1.wspr.live/", my_callsign).await
}

async fn fetch_from(server: &str, my_callsign: &str) -> Result<Vec<WsprSpot>, WsprError> {
    let sanitized: String = my_callsign
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '/')
        .collect();
    if sanitized.is_empty() {
        return Err(WsprError::InvalidCallsign);
    }
    let encoded_call = sanitized.replace('/', "%2F");
    let url = format!(
        "{server}?query=SELECT+callsign,frequency,snr,drift,gridsquare+FROM+wspr.rx+WHERE+rx_sign%3D%27{encoded_call}%27+ORDER+BY+time+DESC+LIMIT+50+FORMAT+JSONEachRow"
    );
    let resp = crate::core::http::http_client_no_redirect(30)
        .get(&url)
        .send()
        .await
        .map_err(|e| WsprError::Http(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(WsprError::Server(resp.status().as_u16()));
    }

    // Odpowiedź tekstowa WSPRnet; większa niż 16 MiB nie jest listą spotów.
    let body = crate::core::http::read_text_capped(resp, 16 * 1024 * 1024)
        .await
        .map_err(|e| WsprError::Http(e.to_string()))?;
    parse_spots(&body)
}

/// Spoty z odpowiedzi, po jednym w linii. Pusta odpowiedź to brak spotów; linie, których nie da
/// się odczytać, to błąd, chyba że obok są poprawne.
fn parse_spots(body: &str) -> Result<Vec<WsprSpot>, WsprError> {
    let lines: Vec<&str> = body
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let read = lines.iter().map(|line| serde_json::from_str(line));
    let spots: Vec<WsprSpot> = read.filter_map(Result::ok).collect();
    if spots.len() < lines.len() {
        log::warn!("WSPR: {} unreadable lines", lines.len() - spots.len());
    }
    if spots.is_empty() && !lines.is_empty() {
        return Err(WsprError::Format);
    }
    Ok(spots)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: &str =
        r#"{"callsign":"K1ABC","frequency":14.0971,"snr":-21,"drift":0,"gridsquare":"FN42"}"#;

    /// `G-10-MED-02`: strona o przerwie w pracy to błąd, a nie „brak spotów”.
    #[tokio::test]
    async fn v160_7b_a_page_instead_of_spots_is_an_error() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (status, body, expected) in [
            ("200 OK", "<html>maintenance</html>".to_string(), None),
            ("200 OK", "Code: 60. DB::Exception".to_string(), None),
            ("302 Found", String::new(), None),
            ("200 OK", String::new(), Some(0)),
            ("200 OK", format!("{SPOT}\nbroken\n{SPOT}\n"), Some(2)),
        ] {
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = server.local_addr().unwrap();
            let task = tokio::spawn(async move {
                let (mut stream, _) = server.accept().await.unwrap();
                let mut request = [0; 2048];
                let _ = stream.read(&mut request).await.unwrap();
                let head = format!(
                    "HTTP/1.1 {status}\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(body.as_bytes()).await.unwrap();
            });
            let spots = fetch_from(&format!("http://{address}/"), "SP0TST").await;
            task.await.unwrap();
            assert_eq!(spots.ok().map(|spots| spots.len()), expected, "{status}");
        }
    }
}
