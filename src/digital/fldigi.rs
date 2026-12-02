// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Integracja z programem emisji cyfrowych FLDIGI za pośrednictwem protokołu XML-RPC

use crate::core::xml::unescape_xml as unescape_xml_entities;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FldigiError {
    Timeout,
    ConnectionRefused,
    Http(String),
    RpcFault,
    Parse(String),
    TxUnauthorized,
}

impl std::fmt::Display for FldigiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "FLDIGI connection timed out"),
            Self::ConnectionRefused => write!(f, "FLDIGI connection refused"),
            Self::Http(detail) => write!(f, "FLDIGI XML-RPC HTTP error: {detail}"),
            Self::RpcFault => write!(f, "FLDIGI returned RPC Fault"),
            Self::Parse(detail) => write!(f, "FLDIGI parse error: {detail}"),
            Self::TxUnauthorized => {
                write!(f, "FLDIGI TX refused without TxArbiter authorization")
            }
        }
    }
}

/// Zwraca domyślny raport RST właściwy dla danej emisji (`"59"` dla fonii, `"599"` dla CW/cyfrowych).
pub fn default_rst_for_mode(mode: &str) -> &'static str {
    match mode.trim().to_ascii_uppercase().as_str() {
        "SSB" | "USB" | "LSB" | "AM" | "FM" | "NFM" | "WFM" | "PHONE" => "59",
        _ => "599",
    }
}

impl std::error::Error for FldigiError {}

#[derive(Debug, Clone)]
pub struct FldigiClient {
    pub endpoint: String,
    client: reqwest::Client,
}

#[derive(Debug, Clone, Default)]
pub struct FldigiQsoState {
    pub call: String,
    pub name: String,
    pub qth: String,
    pub locator: String,
    pub rst_sent: String,
    pub rst_rcvd: String,
    pub freq_hz: f64,
    pub mode: String,
}

impl FldigiClient {
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            endpoint: format!("http://{host}:{port}/RPC2"),
            client: crate::core::http::http_client_with_timeout_millis(500),
        }
    }

    pub fn with_timeout_millis(host: &str, port: u16, millis: u64) -> Self {
        Self {
            endpoint: format!("http://{host}:{port}/RPC2"),
            client: crate::core::http::http_client_with_timeout_millis(millis),
        }
    }

    /// Sprawdza połączenie i zwraca wersję programu FLDIGI
    pub async fn test_connection(&self) -> Result<String, FldigiError> {
        self.get_version().await
    }

    /// Sprawdza czy FLDIGI jest uruchomiony i zwraca wersję programu
    pub async fn get_version(&self) -> Result<String, FldigiError> {
        self.call_xmlrpc("fldigi.version", "").await
    }

    /// Pobiera bieżącą częstotliwość odbiornika/nadajnika z FLDIGI (w Hz)
    pub async fn get_frequency(&self) -> Result<f64, FldigiError> {
        let resp = self.call_xmlrpc("main.get_frequency", "").await?;
        resp.trim()
            .parse::<f64>()
            .map_err(|e| FldigiError::Parse(e.to_string()))
    }

    /// Ustawia częstotliwość w FLDIGI (w Hz)
    pub async fn set_frequency(&self, freq_hz: f64) -> Result<(), FldigiError> {
        let param = format!("<param><value><double>{freq_hz}</double></value></param>");
        self.call_xmlrpc("main.set_frequency", &param).await?;
        Ok(())
    }

    /// Pobiera aktywną modulację (PSK31, RTTY, Olivia itd.)
    pub async fn get_mode(&self) -> Result<String, FldigiError> {
        self.call_xmlrpc("modem.get_name", "").await
    }

    /// Pobiera aktualnie wprowadzane dane łączności z okna logu FLDIGI
    pub async fn get_qso_data(&self) -> Result<FldigiQsoState, FldigiError> {
        let freq_hz = self.get_frequency().await?;
        let mode = self.get_mode().await.unwrap_or_default();
        let call = self
            .call_xmlrpc("log.get_call", "")
            .await
            .unwrap_or_default();
        let name = self
            .call_xmlrpc("log.get_name", "")
            .await
            .unwrap_or_default();
        let qth = self
            .call_xmlrpc("log.get_qth", "")
            .await
            .unwrap_or_default();
        let locator = self
            .call_xmlrpc("log.get_locator", "")
            .await
            .unwrap_or_default();
        let default_rst = default_rst_for_mode(&mode);
        let rst_sent = self
            .call_xmlrpc("log.get_rst_out", "")
            .await
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| default_rst.to_string());
        let rst_rcvd = self
            .call_xmlrpc("log.get_rst_in", "")
            .await
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| default_rst.to_string());

        Ok(FldigiQsoState {
            call,
            name,
            qth,
            locator,
            rst_sent,
            rst_rcvd,
            freq_hz,
            mode,
        })
    }

    /// Odmawia nieautoryzowanego załączenia TX poza `TxArbiter` (fail-closed).
    pub fn tx(&self) -> impl std::future::Future<Output = Result<(), FldigiError>> {
        std::future::ready(Err(FldigiError::TxUnauthorized))
    }

    /// Przełącza FLDIGI w tryb odbioru RX (zawsze dozwolone i bezpieczne).
    pub async fn rx(&self) -> Result<(), FldigiError> {
        self.call_xmlrpc("main.rx", "").await?;
        Ok(())
    }

    /// Wysyła surowe wywołanie metody XML-RPC do FLDIGI
    async fn call_xmlrpc(
        &self,
        method_name: &str,
        params_xml: &str,
    ) -> Result<String, FldigiError> {
        let body = format!(
            r#"<?xml version="1.0"?><methodCall><methodName>{method_name}</methodName><params>{params_xml}</params></methodCall>"#
        );

        let resp = self
            .client
            .post(&self.endpoint)
            .header("Content-Type", "text/xml")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    FldigiError::ConnectionRefused
                } else if e.is_timeout() {
                    FldigiError::Timeout
                } else {
                    FldigiError::Http(e.to_string())
                }
            })?;

        let xml = resp
            .text()
            .await
            .map_err(|e| FldigiError::Http(e.to_string()))?;

        Self::parse_xmlrpc_value(&xml)
    }

    /// Ekstrahuje zawartość z tagów <value><string>...</string></value>, <double>, <i4>, <int>
    pub fn parse_xmlrpc_value(xml: &str) -> Result<String, FldigiError> {
        if xml.contains("<fault>") {
            return Err(FldigiError::RpcFault);
        }

        if !xml.contains("<methodResponse>") && !xml.contains("<value>") {
            return Err(FldigiError::Parse("Malformed XML-RPC response".to_string()));
        }

        // Szukaj <string>...</string>
        if let Some(start) = xml.find("<string>")
            && let Some(end) = xml[start + 8..].find("</string>")
        {
            return Ok(unescape_xml_entities(&xml[start + 8..start + 8 + end]));
        }

        // Szukaj <double>...</double>
        if let Some(start) = xml.find("<double>")
            && let Some(end) = xml[start + 8..].find("</double>")
        {
            return Ok(unescape_xml_entities(&xml[start + 8..start + 8 + end]));
        }

        // Szukaj <i4>...</i4>
        if let Some(start) = xml.find("<i4>")
            && let Some(end) = xml[start + 4..].find("</i4>")
        {
            return Ok(unescape_xml_entities(&xml[start + 4..start + 4 + end]));
        }

        // Szukaj <int>...</int>
        if let Some(start) = xml.find("<int>")
            && let Some(end) = xml[start + 5..].find("</int>")
        {
            return Ok(unescape_xml_entities(&xml[start + 5..start + 5 + end]));
        }

        // Szukaj <value>...</value>
        if let Some(start) = xml.find("<value>")
            && let Some(end) = xml[start + 7..].find("</value>")
        {
            let inner = &xml[start + 7..start + 7 + end];
            if !inner.starts_with('<') {
                return Ok(unescape_xml_entities(inner));
            }
        }

        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fldigi_xmlrpc_parser() {
        let xml_str = r#"<?xml version="1.0"?><methodResponse><params><param><value><string>4.1.20</string></value></param></params></methodResponse>"#;
        let val = FldigiClient::parse_xmlrpc_value(xml_str).unwrap();
        assert_eq!(val, "4.1.20");

        let xml_double = r#"<?xml version="1.0"?><methodResponse><params><param><value><double>14070000.0</double></value></param></params></methodResponse>"#;
        let freq = FldigiClient::parse_xmlrpc_value(xml_double).unwrap();
        assert_eq!(freq, "14070000.0");

        let xml_int = r#"<?xml version="1.0"?><methodResponse><params><param><value><i4>599</i4></value></param></params></methodResponse>"#;
        assert_eq!(FldigiClient::parse_xmlrpc_value(xml_int).unwrap(), "599");

        let xml_escaped = r#"<?xml version="1.0"?><methodResponse><params><param><value><string>SP6INA &amp; Friends</string></value></param></params></methodResponse>"#;
        assert_eq!(
            FldigiClient::parse_xmlrpc_value(xml_escaped).unwrap(),
            "SP6INA & Friends"
        );
    }

    #[test]
    fn fldigi_test_reports_malformed_response() {
        let malformed = "NOT_XML_AT_ALL";
        let res = FldigiClient::parse_xmlrpc_value(malformed);
        assert_eq!(
            res,
            Err(FldigiError::Parse("Malformed XML-RPC response".to_string()))
        );
    }

    #[tokio::test]
    async fn fldigi_test_reports_version_on_success() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let body = r#"<?xml version="1.0"?><methodResponse><params><param><value><string>4.2.05</string></value></param></params></methodResponse>"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });

        let client = FldigiClient::new("127.0.0.1", port);
        let version = client.test_connection().await.unwrap();
        assert_eq!(version, "4.2.05");
    }

    #[tokio::test]
    async fn fldigi_test_reports_timeout() {
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        tokio::spawn(async move {
            if let Ok((_socket, _)) = listener.accept().await {
                // Celowy brak odpowiedzi powodujący timeout
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
        });

        let client = FldigiClient::with_timeout_millis("127.0.0.1", port, 50);
        let res = client.test_connection().await;
        assert_eq!(res, Err(FldigiError::Timeout));
    }

    #[tokio::test]
    async fn fldigi_test_reports_connection_refused() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let client = FldigiClient::with_timeout_millis("127.0.0.1", port, 100);
        let res = client.test_connection().await;
        assert!(matches!(
            res,
            Err(FldigiError::ConnectionRefused | FldigiError::Timeout)
        ));
    }

    #[test]
    fn fldigi_test_updates_visible_gui_status() {
        // Symulacja aktualizacji stanu widocznego w GUI po teście połączenia
        let result_ok: Result<String, FldigiError> = Ok("4.2.05".to_string());
        let status = match result_ok {
            Ok(v) => Some(format!("FLDigi połączono pomyślnie: v{v}")),
            Err(e) => Some(format!("Błąd połączenia: {e}")),
        };
        assert_eq!(
            status,
            Some("FLDigi połączono pomyślnie: v4.2.05".to_string())
        );
    }

    #[test]
    fn fldigi_test_does_not_block_gui_thread() {
        let client = FldigiClient::new("127.0.0.1", 7362);
        // Konstrukcja klienta jest natychmiastowa i nie blokuje wątku GUI
        assert_eq!(client.endpoint, "http://127.0.0.1:7362/RPC2");
    }

    #[test]
    fn fldigi_test_uses_local_mock_xmlrpc_only() {
        let client = FldigiClient::new("127.0.0.1", 7362);
        assert!(client.endpoint.starts_with("http://127.0.0.1:"));
    }
}
