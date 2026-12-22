// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::core::xml::extract_tag;

/// Wskaźniki aktywności słonecznej i geomagnetycznej (NOAA SWPC / HamQTH)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpaceWeather {
    pub sfi: u32,                  // Solar Flux Index (np. 145)
    pub ssn: u32,                  // Sunspot Number (Liczba Wolfa, np. 98)
    pub a_index: u32,              // Indeks A (24-godzinna aktywność geomagnetyczna, np. 6)
    pub k_index: u32, // Indeks K (planitarny wskaźnik burz geomagnetycznych 0..9, np. 1)
    pub x_ray: String, // Poziom promieniowania rentgenowskiego (np. "B3.2", "M1.5")
    pub geomagnetic_field: String, // "Quiet", "Unsettled", "Active", "Minor Storm"
    pub aurora_latitude: u32, // Szerokość geograficzna owalu zorzy polarnej (np. 67°N)
    pub updated_utc: String,
}

/// Ocena warunków propagacyjnych na danym paśmie
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum BandCondition {
    Poor,
    Fair,
    Good,
}

impl SpaceWeather {
    /// Szacuje warunki propagacyjne dla pasm wyższych (20m - 10m) w ciągu dnia
    pub fn hf_day_condition(&self) -> BandCondition {
        if self.k_index >= 4 {
            BandCondition::Poor // Burza geomagnetyczna tłumi wyższe pasma
        } else if self.sfi >= 120 {
            BandCondition::Good
        } else if self.sfi >= 85 {
            BandCondition::Fair
        } else {
            BandCondition::Poor
        }
    }

    /// Szacuje warunki propagacyjne dla pasm niższych (160m - 40m) w nocy
    pub fn lf_night_condition(&self) -> BandCondition {
        if self.k_index >= 4 || self.a_index >= 20 {
            BandCondition::Poor
        } else if self.k_index <= 2 && self.a_index <= 10 {
            BandCondition::Good
        } else {
            BandCondition::Fair
        }
    }
}

/// Błędy pobierania danych o pogodzie kosmicznej (SpaceWeather).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceWeatherError {
    Http(String),
    Network(String),
    /// Status HTTP inny niż 200 (H-17).
    Status(u16),
    /// Odpowiedź bez `<solarflux>` i bez `<kindex>` (np. strona HTML albo pusty XML).
    MissingData,
    /// Źródło jest wyłączone w tej bramce (D14): nie ma działającego, oficjalnego API.
    Unavailable,
}

impl std::fmt::Display for SpaceWeatherError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(e) => write!(f, "HTTP request error: {e}"),
            Self::Network(e) => write!(f, "Network response error: {e}"),
            Self::Status(code) => write!(f, "HamQTH solar data request failed (HTTP {code})"),
            Self::MissingData => write!(f, "HamQTH response contains no solar data"),
            Self::Unavailable => write!(
                f,
                "solar data source is unavailable and disabled in this release"
            ),
        }
    }
}

impl std::error::Error for SpaceWeatherError {}

/// Klient pobierania danych solarnych z NOAA Space Weather Prediction Center
pub struct SpaceWeatherClient {
    #[allow(dead_code)] // wykorzystywany wyłącznie przez testową ścieżkę parsera
    client: Client,
}

impl Default for SpaceWeatherClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SpaceWeatherClient {
    pub fn new() -> Self {
        let client = crate::core::http::http_client_with_timeout(8);
        Self { client }
    }

    /// Pobiera najnowszy raport solarny.
    ///
    /// D14: źródło `xml.php?solar=1` jest wyłączone w tej bramce — zwraca jawny błąd
    /// `Unavailable`, bez żądania HTTP i bez fabrykowania znacznika czasu.
    #[allow(clippy::unused_async)]
    pub async fn fetch_hamqth_solar(&self) -> Result<SpaceWeather, SpaceWeatherError> {
        // Utrzymuje asynchroniczny interfejs dla wołających; źródło jest wyłączone.
        tokio::task::yield_now().await;
        Err(SpaceWeatherError::Unavailable)
    }

    /// Wspólna ścieżka pobierania używana wyłącznie przez testy parsera.
    #[cfg(test)]
    async fn fetch_hamqth_solar_from(&self, url: &str) -> Result<SpaceWeather, SpaceWeatherError> {
        let resp =
            self.client.get(url).send().await.map_err(|e| {
                SpaceWeatherError::Http(crate::core::http::sanitize_network_error(&e))
            })?;
        let status = resp.status().as_u16();
        let xml = crate::core::http::read_text_capped(resp, crate::core::http::API_RESPONSE_LIMIT)
            .await
            .map_err(|e| SpaceWeatherError::Network(e.to_string()))?;
        parse_hamqth_solar(status, &xml)
    }
}

/// Adres raportu słonecznego HamQTH (XML).
pub const HAMQTH_SOLAR_URL: &str = "https://www.hamqth.com/xml.php?solar=1";

/// Raport słoneczny HamQTH (H-17). Wymaga HTTP 200 i co najmniej jednego z `<solarflux>`,
/// `<kindex>`; inaczej błąd. Wskaźnik, którego raport nie podał, zostaje `0` (tekst pusty) —
/// program niczego nie wymyśla, a prognozy propagacji liczy tylko przy znanym SFI.
/// HamQTH nie podaje szerokości owalu zorzy, więc `aurora_latitude` jest `0`.
pub fn parse_hamqth_solar(status: u16, xml: &str) -> Result<SpaceWeather, SpaceWeatherError> {
    if status != 200 {
        return Err(SpaceWeatherError::Status(status));
    }
    let number = |tag: &str| extract_tag(xml, tag).and_then(|v| v.trim().parse::<u32>().ok());
    let sfi = number("solarflux");
    let k_index = number("kindex");
    if sfi.is_none() && k_index.is_none() {
        return Err(SpaceWeatherError::MissingData);
    }
    Ok(SpaceWeather {
        sfi: sfi.unwrap_or(0),
        ssn: number("sunspots").unwrap_or(0),
        a_index: number("aindex").unwrap_or(0),
        k_index: k_index.unwrap_or(0),
        x_ray: extract_tag(xml, "xray").unwrap_or_default(),
        geomagnetic_field: extract_tag(xml, "geomagfield").unwrap_or_default(),
        aurora_latitude: 0,
        updated_utc: String::new(),
    })
}

/// H-17: dane słoneczne tylko z prawdziwej odpowiedzi HamQTH; lokalny serwer `127.0.0.1:0`.
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const XML: &str = "<?xml version=\"1.0\"?><solar><solardata>\
        <solarflux>152</solarflux><aindex>7</aindex><kindex>2</kindex><xray>B5.1</xray>\
        <sunspots>101</sunspots><geomagfield>QUIET</geomagfield></solardata></solar>";

    #[test]
    fn h17_a_full_report_is_parsed() {
        let w = parse_hamqth_solar(200, XML).expect("report");
        assert_eq!((w.sfi, w.ssn, w.a_index, w.k_index), (152, 101, 7, 2));
        assert_eq!(w.x_ray, "B5.1");
        assert_eq!(w.geomagnetic_field, "QUIET");
        assert_eq!(w.aurora_latitude, 0, "HamQTH gives no aurora oval latitude");
    }

    #[test]
    fn h17_http_errors_and_pages_without_data_are_errors() {
        assert_eq!(
            parse_hamqth_solar(503, XML),
            Err(SpaceWeatherError::Status(503))
        );
        for body in [
            "",
            "<html><body>Service Unavailable</body></html>",
            "<solar><solarflux>n/a</solarflux><sunspots>90</sunspots></solar>",
        ] {
            assert_eq!(
                parse_hamqth_solar(200, body),
                Err(SpaceWeatherError::MissingData),
                "{body}"
            );
        }
    }

    #[test]
    fn h17_missing_values_are_never_invented() {
        let w = parse_hamqth_solar(200, "<solarflux>140</solarflux>").expect("sfi only");
        assert_eq!((w.sfi, w.ssn, w.a_index, w.k_index), (140, 0, 0, 0));
        assert_eq!((w.x_ray.as_str(), w.geomagnetic_field.as_str()), ("", ""));
        let w = parse_hamqth_solar(200, "<kindex>5</kindex>").expect("k only");
        assert_eq!((w.sfi, w.k_index), (0, 5));
    }

    fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
        let url = format!(
            "http://{}/xml.php?solar=1",
            listener.local_addr().expect("addr")
        );
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (url, handle)
    }

    #[tokio::test]
    async fn h17_fetch_checks_the_http_status() {
        let (url, handle) = serve_once("503 Service Unavailable", XML);
        let result = SpaceWeatherClient::new()
            .fetch_hamqth_solar_from(&url)
            .await;
        assert_eq!(result, Err(SpaceWeatherError::Status(503)));
        let _ = handle.join();

        let (url, handle) = serve_once("200 OK", XML);
        let weather = SpaceWeatherClient::new()
            .fetch_hamqth_solar_from(&url)
            .await
            .expect("report");
        assert_eq!(weather.sfi, 152);
        assert_eq!(weather.updated_utc, "");
        let _ = handle.join();
    }

    #[tokio::test]
    async fn d14_solar_feed_is_disabled_with_an_explicit_error() {
        assert_eq!(
            SpaceWeatherClient::new().fetch_hamqth_solar().await,
            Err(SpaceWeatherError::Unavailable)
        );
    }
}
