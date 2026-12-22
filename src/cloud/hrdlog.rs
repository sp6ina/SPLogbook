// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Klient serwisu HRDLog.net (XML Upload)

use crate::core::adif::export_adif;
use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;

#[derive(Debug)]
pub enum HrdlogError {
    NotConfigured,
    Http(String),
    Server(String),
}

impl std::fmt::Display for HrdlogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => {
                write!(
                    f,
                    "HRDLog.net callsign or authorization code is not configured"
                )
            }
            Self::Http(detail) => write!(f, "HTTP error: {detail}"),
            Self::Server(detail) => write!(f, "HRDLog.net response: {detail}"),
        }
    }
}

impl std::error::Error for HrdlogError {}

impl HrdlogError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::NotConfigured => Msg::new(key::HRDLOG_ERR_NOT_CONFIGURED),
            Self::Http(detail) => Msg::new(key::HRDLOG_ERR_HTTP).arg("detail", detail),
            Self::Server(detail) => Msg::new(key::HRDLOG_ERR_SERVER).arg("detail", detail),
        }
    }
}

pub struct HrdlogClient {
    pub callsign: String,
    pub upload_code: String,
}

impl HrdlogClient {
    pub fn new(callsign: String, upload_code: String) -> Self {
        Self {
            callsign,
            upload_code,
        }
    }

    /// Wysyła łączność do serwisu HRDLog.net
    pub async fn upload_qso(&self, qso: &QsoRecord) -> Result<String, HrdlogError> {
        if self.callsign.is_empty() || self.upload_code.is_empty() {
            return Err(HrdlogError::NotConfigured);
        }

        let adif_text = export_adif(std::slice::from_ref(qso), "SPLogbook", &self.callsign);
        let endpoint = "https://robot.hrdlog.net/NewEntry.aspx";

        let params = [
            ("Callsign", self.callsign.as_str()),
            ("Code", self.upload_code.as_str()),
            ("ADIFData", adif_text.as_str()),
        ];

        // Pojedynczy POST bez przekierowań: odpowiedź strukturalna `<insert>N</insert>`
        // jest jedynym potwierdzeniem zapisu, a ponowienie mogłoby zdublować QSO.
        let resp = crate::core::http::http_client_no_redirect(30)
            .post(endpoint)
            .form(&params)
            .send()
            .await
            .map_err(|e| HrdlogError::Http(crate::core::http::sanitize_network_error(&e)))?;

        let status = resp.status();
        let text = crate::core::http::read_text_capped(resp, crate::core::http::API_RESPONSE_LIMIT)
            .await
            .unwrap_or_else(|_| "Brak treści odpowiedzi".to_string());

        match parse_insert_count(&text) {
            Some(inserted) if inserted >= 1 && status.is_success() => Ok(format!(
                "Pomyślnie dodano {inserted} łączność(i) do HRDLog.net"
            )),
            _ => Err(HrdlogError::Server(format!("{status}: {text}"))),
        }
    }
}

/// Odczytuje liczbę wstawionych rekordów z odpowiedzi `<insert>N</insert>`.
fn parse_insert_count(text: &str) -> Option<u32> {
    let start = text.find("<insert>")? + "<insert>".len();
    let end = text[start..].find("</insert>")? + start;
    text[start..end].trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::parse_insert_count;

    #[test]
    fn insert_count_is_read_from_the_structural_answer() {
        assert_eq!(parse_insert_count("<insert>1</insert>"), Some(1));
        assert_eq!(
            parse_insert_count("<result><insert>3</insert></result>"),
            Some(3)
        );
        assert_eq!(parse_insert_count("<insert>0</insert>"), Some(0));
        assert_eq!(parse_insert_count("<insert>ok</insert>"), None);
        assert_eq!(parse_insert_count("OK"), None);
    }
}
