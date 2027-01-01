// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zdjęcie stacji z adresu podanego przez callbook. Adres pochodzi z zewnątrz, więc pobieranie ma
//! ograniczony rozmiar i czas, nie idzie za przekierowaniami i nie sięga do sieci lokalnej.

use crate::core::http::{CappedReadError, read_response_capped};
use std::io::Cursor;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// Największy pobierany plik.
const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
/// Największe zdjęcie po rozpakowaniu: mały plik może opisywać ogromny obraz.
const MAX_PIXELS: u64 = 24_000_000;
/// Dłuższy bok zdjęcia w oknie; większe jest pomniejszane.
const MAX_SIDE: u32 = 1024;
const TIMEOUT_SECS: u64 = 20;

/// Zdjęcie gotowe do pokazania: piksele RGBA bez mnożenia przez przezroczystość.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationPhoto {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhotoFetchError {
    /// Nazwa prowadzi do sieci lokalnej albo tego komputera.
    Address,
    /// Serwer odsyła pod inny adres, którego nikt nie sprawdził.
    Moved,
    TooBig,
    /// To nie jest JPEG ani PNG.
    NotImage,
    Download(String),
}

impl std::fmt::Display for PhotoFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Address => f.write_str("the address is not public"),
            Self::Moved => f.write_str("the server redirects to another address"),
            Self::TooBig => f.write_str("the photo is too large"),
            Self::NotImage => f.write_str("not a JPEG or PNG photo"),
            Self::Download(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for PhotoFetchError {}

impl From<reqwest::Error> for PhotoFetchError {
    fn from(error: reqwest::Error) -> Self {
        // Bez adresu w treści błędu.
        Self::Download(error.without_url().to_string())
    }
}

/// Czy adres należy do sieci publicznej.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let shared = a == 100 && (64..128).contains(&b); // CGNAT, RFC 6598
            !(a == 0
                || shared
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast())
        }
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(
            || (v6.segments()[0] & 0xe000) == 0x2000, // adresy globalne: 2000::/3
            |v4| is_public_ip(v4.into()),
        ),
    }
}

/// Pobiera zdjęcie spod sprawdzonego adresu `https://`.
pub async fn fetch(url: &str) -> Result<StationPhoto, PhotoFetchError> {
    let url = reqwest::Url::parse(url).map_err(|_| PhotoFetchError::Address)?;
    let host = url.host_str().ok_or(PhotoFetchError::Address)?.to_string();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let port = url.port_or_known_default().unwrap_or(443);
    let found: Vec<SocketAddr> = tokio::net::lookup_host((bare, port))
        .await
        .map_err(|e| PhotoFetchError::Download(e.to_string()))?
        .collect();
    // Połączenie idzie dokładnie pod te adresy, które tu sprawdzono.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .user_agent(crate::core::http::USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .resolve_to_addrs(&host, only_public(&found)?)
        .build()?;
    download(&client, url).await
}

/// Jeden adres lokalny wśród publicznych wystarczy, żeby odmówić.
fn only_public(found: &[SocketAddr]) -> Result<&[SocketAddr], PhotoFetchError> {
    if found.is_empty() || !found.iter().all(|addr| is_public_ip(addr.ip())) {
        return Err(PhotoFetchError::Address);
    }
    Ok(found)
}

async fn download(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<StationPhoto, PhotoFetchError> {
    let response = client.get(url).send().await?;
    let status = response.status();
    if status.is_redirection() {
        return Err(PhotoFetchError::Moved);
    }
    if !status.is_success() {
        return Err(PhotoFetchError::Download(format!("HTTP {status}")));
    }
    let file = read_response_capped(response, MAX_FILE_BYTES)
        .await
        .map_err(|error| match error {
            CappedReadError::TooLarge { .. } => PhotoFetchError::TooBig,
            other => PhotoFetchError::Download(other.to_string()),
        })?;
    tokio::task::spawn_blocking(move || decode(&file))
        .await
        .map_err(|e| PhotoFetchError::Download(e.to_string()))?
}

/// Rozpakowuje JPEG albo PNG, obraca według zapisu aparatu i pomniejsza do okna.
fn decode(file: &[u8]) -> Result<StationPhoto, PhotoFetchError> {
    use image::{DynamicImage, ImageDecoder as _, ImageError, ImageReader, Limits};
    let fault = |error: ImageError| match error {
        ImageError::Limits(_) => PhotoFetchError::TooBig,
        _ => PhotoFetchError::NotImage,
    };
    let mut reader = ImageReader::new(Cursor::new(file))
        .with_guessed_format()
        .map_err(|_| PhotoFetchError::NotImage)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 8);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(fault)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(PhotoFetchError::TooBig);
    }
    let orientation = decoder.orientation().ok();
    let mut photo = DynamicImage::from_decoder(decoder).map_err(fault)?;
    if photo.width().max(photo.height()) > MAX_SIDE {
        photo = photo.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    if let Some(orientation) = orientation {
        photo.apply_orientation(orientation);
    }
    let photo = photo.into_rgba8();
    let size = [photo.width() as usize, photo.height() as usize];
    Ok(StationPhoto {
        size,
        rgba: photo.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, RgbImage};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    fn picture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]))
            .write_to(&mut file, format)
            .unwrap();
        file.into_inner()
    }

    /// Jedna odpowiedź atrapy serwera na `127.0.0.1`.
    async fn answer(head: String, body: Vec<u8>) -> Result<StationPhoto, PhotoFetchError> {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut link, _) = server.accept().await.unwrap();
            let mut request = [0_u8; 2048];
            let _ = link.read(&mut request).await;
            let _ = link.write_all(head.as_bytes()).await;
            let _ = link.write_all(&body).await;
        });
        let client = crate::core::http::http_client_no_redirect(10);
        let url = format!("http://{address}/a.jpg");
        download(&client, url.parse().unwrap()).await
    }

    fn ok(length: usize) -> String {
        format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n")
    }

    /// `D-13-MED-03`: zdjęcie JPEG i PNG z serwera zamienia się w piksele dla okna.
    #[tokio::test]
    async fn v160_7b_a_photo_is_downloaded_and_made_to_fit() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            let file = picture(40, 20, format);
            let photo = answer(ok(file.len()), file).await.unwrap();
            assert_eq!(photo.size, [40, 20], "{format:?}");
            assert_eq!(photo.rgba.len(), 40 * 20 * 4);
            assert!(photo.rgba[0] > 180 && photo.rgba[1] < 60, "{format:?}");
            assert_eq!(photo.rgba[3], 255);
        }
        let wide = picture(4000, 1000, ImageFormat::Jpeg);
        let photo = answer(ok(wide.len()), wide).await.unwrap();
        assert_eq!(photo.size, [1024, 256]);
    }

    /// Przekierowanie, błąd serwera, za duży plik i coś innego niż zdjęcie są odrzucane.
    #[tokio::test]
    async fn v160_7b_a_photo_that_cannot_be_trusted_is_refused() {
        let moved =
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 0\r\n\r\n";
        let moved = answer(moved.to_string(), Vec::new()).await;
        assert_eq!(moved, Err(PhotoFetchError::Moved));
        let gone = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n";
        let gone = answer(gone.to_string(), Vec::new()).await;
        assert!(matches!(gone, Err(PhotoFetchError::Download(text)) if text.contains("404")));
        let page = b"<html>not a photo</html>".to_vec();
        let page = answer(ok(page.len()), page).await;
        assert_eq!(page, Err(PhotoFetchError::NotImage));
        // Rozmiar z nagłówka oraz plik dłuższy, niż serwer zapowiedział.
        let declared = answer(ok(MAX_FILE_BYTES + 1), Vec::new()).await;
        assert_eq!(declared, Err(PhotoFetchError::TooBig));
        let silent = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_string();
        let silent = answer(silent, vec![0; MAX_FILE_BYTES + 1]).await;
        assert_eq!(silent, Err(PhotoFetchError::TooBig));
    }

    /// Mały plik może opisywać obraz, który zająłby całą pamięć.
    #[test]
    fn v160_7b_a_small_file_cannot_unpack_into_a_huge_photo() {
        let file = picture(6000, 5000, ImageFormat::Png);
        assert!(file.len() < MAX_FILE_BYTES);
        assert_eq!(decode(&file), Err(PhotoFetchError::TooBig));
    }

    /// Nazwa z publicznego callbooka może prowadzić do routera albo tego komputera.
    #[tokio::test]
    async fn v160_7b_a_photo_never_comes_from_the_local_network() {
        for local in [
            "https://localhost/a.jpg",
            "https://127.0.0.1/a.jpg",
            "https://[::1]/a.jpg",
            "https://192.168.1.1/a.jpg",
        ] {
            assert_eq!(fetch(local).await, Err(PhotoFetchError::Address), "{local}");
        }
        let addr = |text: &str| text.parse::<SocketAddr>().unwrap();
        let mixed = [addr("203.0.114.5:443"), addr("10.0.0.1:443")];
        assert_eq!(only_public(&mixed), Err(PhotoFetchError::Address));
        assert_eq!(only_public(&[]), Err(PhotoFetchError::Address));
        assert!(only_public(&mixed[..1]).is_ok());
    }
}
