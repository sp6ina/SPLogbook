// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odpytywanie zewnętrznej bazy POTA (tryb tylko do odczytu).
//! Używane przez akcję pluginów `pota_lookup`; wynik trafia do haka `on_pota_info` w silniku
//! Rhai. Akcja `sota_lookup` istnieje, ale nie wysyła zapytania: serwis SOTA wymaga
//! wcześniejszej zgody na łączenie się programów.

use serde::Deserialize;

/// Błędy zapytań do zewnętrznych serwisów referencyjnych.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookupError {
    /// Po odrzuceniu obcych znaków nic nie zostało, więc nie ma o co pytać.
    InvalidReference(String),
    Http(String),
    HttpStatus {
        service: &'static str,
        status: u16,
    },
    JsonParse {
        service: &'static str,
        detail: String,
    },
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidReference(text) => write!(f, "Invalid reference: {text}"),
            Self::Http(e) => write!(f, "HTTP request error: {e}"),
            Self::HttpStatus { service, status } => {
                write!(f, "{service} server returned status {status}")
            }
            Self::JsonParse { service, detail } => {
                write!(f, "Failed to parse {service} response: {detail}")
            }
        }
    }
}

impl std::error::Error for LookupError {}

/// Informacja o parku POTA.
#[derive(Debug, Clone, Default)]
pub struct PotaInfo {
    pub reference: String,
    pub name: String,
    pub active: bool,
}

#[derive(Debug, Deserialize)]
struct PotaResponse {
    #[serde(default)]
    reference: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    active: bool,
}

/// Referencja bez obcych znaków, wielkimi literami; `None`, gdy nie ma w niej nic.
pub fn clean_reference(reference: &str) -> Option<String> {
    let clean: String = reference
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    clean
        .contains(|c: char| c.is_ascii_alphanumeric())
        .then(|| clean.to_ascii_uppercase())
}

/// Pobiera dane parku POTA z `api.pota.app/park/{reference}`.
pub async fn lookup_pota(reference: &str) -> Result<PotaInfo, LookupError> {
    let clean = clean_reference(reference)
        .ok_or_else(|| LookupError::InvalidReference(reference.to_string()))?;
    let url = format!("https://api.pota.app/park/{clean}");
    let client = crate::core::http::http_client_with_timeout(15);
    let resp = client
        .get(&url)
        .header("User-Agent", crate::core::http::USER_AGENT)
        .send()
        .await
        .map_err(|e| LookupError::Http(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(LookupError::HttpStatus {
            service: "POTA",
            status: resp.status().as_u16(),
        });
    }

    // Odpowiedź z limitem wielkości, jak w usługach z `src/cloud/` (`R3-LOW-08`).
    let body = crate::core::http::read_response_capped(resp, crate::core::http::API_RESPONSE_LIMIT)
        .await
        .map_err(|e| LookupError::Http(e.to_string()))?;
    let data: PotaResponse = serde_json::from_slice(&body).map_err(|e| LookupError::JsonParse {
        service: "POTA",
        detail: e.to_string(),
    })?;
    Ok(PotaInfo {
        reference: if data.reference.is_empty() {
            clean
        } else {
            data.reference
        },
        name: data.name,
        active: data.active,
    })
}
