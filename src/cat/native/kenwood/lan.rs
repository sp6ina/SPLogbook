// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Asynchroniczny transport sieciowy Kenwood Network Command System (KNS LAN).
//!
//! Dedykowany dla transceiverów z wbudowanym interfejsem Ethernet (TS-890S, TS-990S).
//! Działa w oparciu o protokół TCP na porcie 60000 z sekwencją handshake `##CN`,
//! opcjonalnym uwierzytelnianiem `##ID` oraz bezpiecznym maskowaniem haseł.

use crate::cat::frame_log::{FrameEncoding, FrameTap, KNS_ID_REDACTED};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::cat::backend::CatBackendKind;
use crate::cat::native::kenwood::codec::{KenwoodCodec, KenwoodFrame};
use crate::cat::native::transport::AsyncFramedTransport;
use crate::cat::rig::{LoginProblem, RigError};

/// Domyślny port TCP dla systemu Kenwood Network Command System.
pub const KENWOOD_KNS_DEFAULT_PORT: u16 = 60000;

/// Cecha strumienia we/wy dla testów deterministycznych i połączeń TCP.
pub trait AsyncReaderWriter: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncReaderWriter for T {}

fn is_ts990(model: &str) -> bool {
    model.to_ascii_uppercase().contains("990")
}

/// Najdłuższe konto i najdłuższe hasło KNS tego modelu, w znakach.
#[must_use]
pub fn kns_login_limit(model: &str) -> usize {
    if is_ts990(model) { 8 } else { 32 }
}

/// Czy radio tego modelu przyjmie taki tekst jako konto albo hasło: długość bez znaków, które
/// kończą albo psują ramkę.
#[must_use]
pub fn kns_login_text_fits(model: &str, text: &str) -> bool {
    (1..=kns_login_limit(model)).contains(&text.chars().count())
        && !text.chars().any(|c| c == ';' || c.is_control())
}

/// Konfiguracja połączenia sieciowego KNS LAN.
#[derive(Clone, PartialEq, Eq)]
pub struct KenwoodLanConfig {
    /// Adres IP lub nazwa hosta transceivera.
    pub host: String,
    /// Numer portu TCP (domyślnie 60000).
    pub port: u16,
    /// Opcjonalna nazwa użytkownika (jeśli skonfigurowana w menu radia).
    pub username: Option<String>,
    /// Opcjonalne hasło dostępowe do transceivera.
    pub password: Option<String>,
    /// Limit czasu nawiązywania połączenia TCP.
    pub connect_timeout: Duration,
    /// Limit czasu odczytu danych.
    pub read_timeout: Duration,
    /// Limit czasu zapisu danych.
    pub write_timeout: Duration,
    /// Maksymalny rozmiar bufora odbiorczego.
    pub max_buffer_size: usize,
    /// Identyfikator modelu radia; wybiera składnię logowania KNS.
    pub model_id: Option<String>,
}

impl std::fmt::Debug for KenwoodLanConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KenwoodLanConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("connect_timeout", &self.connect_timeout)
            .field("read_timeout", &self.read_timeout)
            .field("write_timeout", &self.write_timeout)
            .field("max_buffer_size", &self.max_buffer_size)
            .field("model_id", &self.model_id)
            .finish()
    }
}

impl KenwoodLanConfig {
    /// Tworzy domyślną konfigurację LAN dla zadanego hosta.
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: KENWOOD_KNS_DEFAULT_PORT,
            username: None,
            password: None,
            connect_timeout: Duration::from_millis(3000),
            read_timeout: Duration::from_millis(1000),
            write_timeout: Duration::from_millis(1000),
            max_buffer_size: 4096,
            model_id: None,
        }
    }

    /// Ustawia model radia, aby dobrać składnię logowania `##ID`.
    pub fn with_model(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = Some(model_id.into());
        self
    }

    /// Buduje komendę logowania zgodnie z dokumentacją modelu.
    ///
    /// TS-890S: `##ID` + typ konta (0 = administrator, 1 = użytkownik) + 2-cyfrowa
    /// długość konta + 2-cyfrowa długość hasła + konto + hasło + `;`.
    /// TS-990S: `##ID` + 1-cyfrowa długość konta + 1-cyfrowa długość hasła + konto
    /// + hasło + `;` (bez typu konta).
    fn id_command(&self, user: &str, pass: &str) -> Result<String, RigError> {
        let model = self.model_id.as_deref().unwrap_or_default();
        let user_len = user.chars().count();
        let pass_len = pass.chars().count();
        if !kns_login_text_fits(model, user) || !kns_login_text_fits(model, pass) {
            return Err(RigError::Connect {
                endpoint: self.host.clone(),
                detail: format!(
                    "KNS account and password must be 1..{} characters without `;`",
                    kns_login_limit(model)
                ),
            });
        }

        if is_ts990(model) {
            Ok(format!("##ID{user_len}{pass_len}{user}{pass};"))
        } else {
            // 0 = Administrator ID; jednoosobowa stacja loguje się kontem administratora.
            Ok(format!("##ID0{user_len:02}{pass_len:02}{user}{pass};"))
        }
    }

    /// Ustawia poświadczenia uwierzytelniania KNS.
    pub fn with_credentials(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }
}

/// Asynchroniczny transport KNS LAN dla protokołu Kenwood.
pub struct KenwoodLanTransport {
    framed: AsyncFramedTransport<Box<dyn AsyncReaderWriter>>,
    endpoint: String,
    codec: KenwoodCodec,
    /// TS-990S używa UTF-16LE na całej sesji LAN; TS-890S pozostaje przy ASCII/UTF-8.
    utf16: bool,
}

impl std::fmt::Debug for KenwoodLanTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KenwoodLanTransport")
            .field("endpoint", &self.endpoint)
            .field("connected", &self.framed.is_connected())
            .finish_non_exhaustive()
    }
}

impl KenwoodLanTransport {
    /// Nawiązuje rzeczywiste połączenie TCP i przeprowadza sekwencję powitania.
    pub async fn connect(config: &KenwoodLanConfig) -> Result<Self, RigError> {
        Self::connect_tapped(config, None).await
    }

    /// Jak [`Self::connect`], z rejestracją ramek od pierwszego bajtu powitania (`##CN`);
    /// logowanie `##ID` trafia do diagnostyki wyłącznie jako `##ID[REDACTED];` (O7).
    pub async fn connect_tapped(
        config: &KenwoodLanConfig,
        frame_tap: Option<FrameTap>,
    ) -> Result<Self, RigError> {
        let endpoint = format!("{}:{}", config.host, config.port);
        let connect_fut = tokio::net::TcpStream::connect(&endpoint);

        let stream = match tokio::time::timeout(config.connect_timeout, connect_fut).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                return Err(RigError::Connect {
                    endpoint,
                    detail: format!("TCP connect failed: {e}"),
                });
            }
            Err(_) => {
                return Err(RigError::Timeout {
                    endpoint,
                    operation: "tcp_connect",
                });
            }
        };

        let boxed_stream: Box<dyn AsyncReaderWriter> = Box::new(stream);
        let framed = AsyncFramedTransport::from_stream(
            boxed_stream,
            config.max_buffer_size,
            config.read_timeout,
            config.write_timeout,
        );

        let mut transport = Self {
            framed,
            endpoint,
            codec: KenwoodCodec::new(),
            utf16: config
                .model_id
                .as_deref()
                .is_some_and(|model| model.to_ascii_uppercase().contains("990")),
        };

        let encoding = if transport.utf16 {
            FrameEncoding::Utf16Le
        } else {
            FrameEncoding::Text
        };
        transport
            .framed
            .set_frame_tap(frame_tap.map(|tap| tap.with_encoding(encoding)));
        transport.handshake(config).await?;
        Ok(transport)
    }

    /// Tworzy transport KNS z wstrzykniętego strumienia I/O (dla testów).
    pub async fn from_stream(
        stream: Box<dyn AsyncReaderWriter>,
        config: &KenwoodLanConfig,
    ) -> Result<Self, RigError> {
        Self::from_stream_tapped(stream, config, None).await
    }

    /// Jak [`Self::from_stream`], z rejestracją ramek (testy i atrapy).
    pub async fn from_stream_tapped(
        stream: Box<dyn AsyncReaderWriter>,
        config: &KenwoodLanConfig,
        frame_tap: Option<FrameTap>,
    ) -> Result<Self, RigError> {
        let endpoint = format!("{}:{}", config.host, config.port);
        let framed = AsyncFramedTransport::from_stream(
            stream,
            config.max_buffer_size,
            config.read_timeout,
            config.write_timeout,
        );

        let mut transport = Self {
            framed,
            endpoint,
            codec: KenwoodCodec::new(),
            utf16: config
                .model_id
                .as_deref()
                .is_some_and(|model| model.to_ascii_uppercase().contains("990")),
        };

        let encoding = if transport.utf16 {
            FrameEncoding::Utf16Le
        } else {
            FrameEncoding::Text
        };
        transport
            .framed
            .set_frame_tap(frame_tap.map(|tap| tap.with_encoding(encoding)));
        transport.handshake(config).await?;
        Ok(transport)
    }

    /// Koduje tekst do postaci wymaganej przez model: UTF-16LE dla TS-990S, ASCII/UTF-8
    /// dla TS-890S.
    fn encode_text(&self, text: &str) -> Vec<u8> {
        if self.utf16 {
            text.encode_utf16().flat_map(u16::to_le_bytes).collect()
        } else {
            text.as_bytes().to_vec()
        }
    }

    /// Dekoduje kompletną ramkę z bufora, respektując kodowanie modelu.
    ///
    /// W UTF-16LE bajty są czytane parami; nieparzysta końcówka (cząstkowy znak TCP)
    /// pozostaje w buforze do następnego odczytu. Zwrócona liczba bajtów do zużycia
    /// jest zawsze w skali surowego bufora.
    fn decode_buffer(
        &self,
        buffer: &[u8],
    ) -> Result<Option<(KenwoodFrame, usize)>, crate::cat::native::kenwood::codec::KenwoodCodecError>
    {
        if !self.utf16 {
            return self.codec.decode_frame(buffer);
        }
        self.codec.decode_utf16le_frame(buffer)
    }
    async fn handshake(&mut self, config: &KenwoodLanConfig) -> Result<(), RigError> {
        // 1. Wyślij zapytanie o połączenie
        let cn = self.encode_text("##CN;\r\n");
        self.framed
            .write_all(&cn)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &self.endpoint))?;

        // 2. Oczekuj odpowiedzi na ##CN
        let cn_resp = self.read_frame().await?;
        match cn_resp.command.as_str() {
            "##CN" => {
                match cn_resp.argument.as_str() {
                    // 1 = połączenie zaakceptowane (radio gotowe na ##ID)
                    "1" => {
                        let user = config.username.as_deref().unwrap_or("");
                        let pass = config.password.as_deref().unwrap_or("");
                        if user.is_empty() || pass.is_empty() {
                            return Err(RigError::Login {
                                endpoint: self.endpoint.clone(),
                                problem: LoginProblem::Required,
                            });
                        }

                        let auth_cmd = format!("{}\r\n", config.id_command(user, pass)?);

                        // Bezpieczny zapis poświadczeń (bez ich logowania)
                        let auth_bytes = self.encode_text(&auth_cmd);
                        self.framed
                            .write_all_redacted(&auth_bytes, KNS_ID_REDACTED)
                            .await
                            .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &self.endpoint))?;

                        // 1 = zalogowano; 0 = odmowa poświadczeń.
                        if self.read_login_reply().await? {
                            Ok(())
                        } else {
                            Err(RigError::Login {
                                endpoint: self.endpoint.clone(),
                                problem: LoginProblem::Refused,
                            })
                        }
                    }
                    // 0 = połączenie odrzucone przez radio
                    "0" => Err(RigError::Connect {
                        endpoint: self.endpoint.clone(),
                        detail: "Kenwood LAN connection denied (##CN0)".to_string(),
                    }),
                    // 2 = radio zajęte (limit połączeń)
                    "2" => Err(RigError::Connect {
                        endpoint: self.endpoint.clone(),
                        detail: "Kenwood LAN connection rejected (radio busy / maximum connections reached)"
                            .to_string(),
                    }),
                    other => Err(RigError::Protocol {
                        detail: format!("unexpected Kenwood LAN handshake response: ##CN{other}"),
                    }),
                }
            }
            other => Err(RigError::Protocol {
                detail: format!("expected ##CN handshake response, got: {other}"),
            }),
        }
    }

    /// Odpowiedź na logowanie: czy radio je przyjęło.
    ///
    /// Zamiast `##ID0;`/`##ID1;` może przyjść echo ramki `##ID<konto><hasło>`, także ucięte
    /// (`F-LOW-07`). Bez początku `##ID` nie da się go rozpoznać, więc treść innej odpowiedzi
    /// nie trafia ani do błędu, ani do diagnostyki.
    async fn read_login_reply(&mut self) -> Result<bool, RigError> {
        let unexpected = || RigError::Protocol {
            detail: "unexpected Kenwood LAN login response".to_string(),
        };
        loop {
            let Some((frame, consumed)) = self
                .decode_buffer(self.framed.buffer())
                .map_err(|_| unexpected())?
            else {
                self.framed
                    .read_chunk()
                    .await
                    .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &self.endpoint))?;
                continue;
            };
            let accepted = match (frame.command.as_str(), frame.argument.as_str()) {
                ("", _) => {
                    self.framed.consume(consumed);
                    continue;
                }
                ("##ID", "1") => true,
                ("##ID", "0") => false,
                _ => {
                    self.framed.consume_redacted(consumed, KNS_ID_REDACTED);
                    return Err(unexpected());
                }
            };
            self.framed.consume(consumed);
            return Ok(accepted);
        }
    }

    /// Odczytuje kolejną ramkę z bufora lub oczekuje na dane z sieci.
    pub async fn read_frame(&mut self) -> Result<KenwoodFrame, RigError> {
        loop {
            // Spróbuj zdekodować z aktualnego bufora (UTF-16LE dla TS-990S).
            let decoded = self.decode_buffer(self.framed.buffer());
            match decoded {
                Ok(Some((frame, consumed))) => {
                    self.framed.consume(consumed);
                    if frame.command.is_empty() {
                        continue;
                    }
                    return Ok(frame);
                }
                Ok(None) => {
                    // Pobierz kolejną porcję danych
                    self.framed
                        .read_chunk()
                        .await
                        .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &self.endpoint))?;
                }
                Err(e) => {
                    return Err(RigError::Protocol {
                        detail: format!("Kenwood LAN codec error: {e}"),
                    });
                }
            }
        }
    }

    /// Zapisuje tekst komendy do transceivera.
    pub async fn write_command(&mut self, cmd: &str) -> Result<(), RigError> {
        let bytes = self.encode_text(cmd);
        self.framed
            .write_all(&bytes)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &self.endpoint))
    }

    /// Rozłącza sesję sieciową. KNS nie dokumentuje komendy zamykania, więc wystarcza
    /// zamknięcie gniazda TCP (idempotentne).
    pub async fn disconnect(&mut self) {
        if self.framed.is_connected() {
            self.framed.close().await;
        }
    }

    /// Zwraca referencję do wewnętrznego transportu ramkowego.
    pub fn framed_mut(&mut self) -> &mut AsyncFramedTransport<Box<dyn AsyncReaderWriter>> {
        &mut self.framed
    }

    /// Przekształca transport KNS w bazowy transport ramkowy.
    pub fn into_framed(self) -> AsyncFramedTransport<Box<dyn AsyncReaderWriter>> {
        self.framed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    #[tokio::test]
    async fn test_kenwood_lan_connect_and_auth_success() {
        let (client_io, mut radio_io) = duplex(512);
        let config = KenwoodLanConfig::new("192.168.1.50").with_credentials("sp6ina", "secretpass");

        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            // 1. Odczytaj ##CN;
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"##CN;\r\n");

            // 2. Zażądaj hasła: ##CN1;
            radio_io.write_all(b"##CN1;").await.unwrap();

            // 3. Odczytaj poświadczenia: ##ID0 + 2-cyfrowe długości + konto + hasło
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"##ID00610sp6inasecretpass;\r\n");

            // 4. Potwierdź logowanie: ##ID1;
            radio_io.write_all(b"##ID1;").await.unwrap();
        });

        let mut transport = KenwoodLanTransport::from_stream(Box::new(client_io), &config)
            .await
            .expect("lan handshake success");

        assert!(transport.framed.is_connected());
        transport.disconnect().await;
    }

    #[tokio::test]
    async fn test_kenwood_lan_ts990s_session_is_utf16le() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        fn utf16(text: &str) -> Vec<u8> {
            text.encode_utf16().flat_map(u16::to_le_bytes).collect()
        }

        let (client_io, mut radio_io) = duplex(1024);
        let config = KenwoodLanConfig::new("192.168.1.50")
            .with_model("TS-990S")
            .with_credentials("kenwood", "admin");

        tokio::spawn(async move {
            let mut buf = [0u8; 256];

            // 1. ##CN; w UTF-16LE.
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], utf16("##CN;\r\n").as_slice());

            // 2. Zgoda na połączenie, także UTF-16LE.
            radio_io.write_all(&utf16("##CN1;")).await.unwrap();

            // 3. Logowanie z 1-cyfrowymi długościami, UTF-16LE.
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], utf16("##ID75kenwoodadmin;\r\n").as_slice());
            radio_io.write_all(&utf16("##ID1;")).await.unwrap();

            // 4. Komenda CAT i odpowiedź podzielona w środku znaku UTF-16.
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], utf16("FA;").as_slice());
            let reply = utf16("FA00014074000;");
            let split = 5; // nieparzysty podział: połowa jednostki UTF-16
            radio_io.write_all(&reply[..split]).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            radio_io.write_all(&reply[split..]).await.unwrap();
        });

        let mut transport = KenwoodLanTransport::from_stream(Box::new(client_io), &config)
            .await
            .expect("TS-990S login");
        transport.write_command("FA;").await.expect("write FA");
        let frame = transport.read_frame().await.expect("read FA");
        assert_eq!(frame.command, "FA");
        assert_eq!(frame.raw, "FA00014074000;");
        transport.disconnect().await;
    }

    #[tokio::test]
    async fn test_kenwood_lan_ts890s_session_stays_ascii() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (client_io, mut radio_io) = duplex(1024);
        let config = KenwoodLanConfig::new("192.168.1.50")
            .with_model("TS-890S")
            .with_credentials("sp6ina", "secretpass");

        tokio::spawn(async move {
            let mut buf = [0u8; 256];
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"##CN;\r\n");
            radio_io.write_all(b"##CN1;").await.unwrap();
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"##ID00610sp6inasecretpass;\r\n");
            radio_io.write_all(b"##ID1;").await.unwrap();

            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"FA;");
            radio_io.write_all(b"FA00014074000;").await.unwrap();
        });

        let mut transport = KenwoodLanTransport::from_stream(Box::new(client_io), &config)
            .await
            .expect("TS-890S login");
        transport.write_command("FA;").await.expect("write FA");
        let frame = transport.read_frame().await.expect("read FA");
        assert_eq!(frame.raw, "FA00014074000;");
        transport.disconnect().await;
    }

    #[tokio::test]
    async fn test_kenwood_lan_connect_denied() {
        let (client_io, mut radio_io) = duplex(512);
        let config = KenwoodLanConfig::new("192.168.1.50");

        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"##CN;\r\n");

            // Odmowa połączenia: ##CN0;
            radio_io.write_all(b"##CN0;").await.unwrap();
        });

        let res = KenwoodLanTransport::from_stream(Box::new(client_io), &config).await;
        match res {
            Err(RigError::Connect { detail, .. }) => {
                assert!(detail.contains("denied"));
            }
            _ => panic!("expected connection denial, got: {res:?}"),
        }
    }

    #[tokio::test]
    async fn test_kenwood_lan_credentials_required_when_radio_asks() {
        let (client_io, mut radio_io) = duplex(512);
        let config = KenwoodLanConfig::new("192.168.1.50");

        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"##CN1;").await.unwrap();
        });

        let res = KenwoodLanTransport::from_stream(Box::new(client_io), &config).await;
        let problem = res.err().and_then(|e| e.login_problem());
        assert_eq!(problem, Some(LoginProblem::Required));
    }

    #[tokio::test]
    async fn test_kenwood_lan_auth_rejected() {
        let (client_io, mut radio_io) = duplex(512);
        let config = KenwoodLanConfig::new("192.168.1.50").with_credentials("admin", "wrong");

        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"##CN1;").await.unwrap();

            let _ = radio_io.read(&mut buf).await.unwrap();
            // Odrzuć poświadczenia: ##ID0;
            radio_io.write_all(b"##ID0;").await.unwrap();
        });

        let res = KenwoodLanTransport::from_stream(Box::new(client_io), &config).await;
        let problem = res.err().and_then(|e| e.login_problem());
        assert_eq!(problem, Some(LoginProblem::Refused));
    }

    #[tokio::test]
    async fn test_kenwood_lan_radio_busy() {
        let (client_io, mut radio_io) = duplex(512);
        let config = KenwoodLanConfig::new("192.168.1.50");

        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let _ = radio_io.read(&mut buf).await.unwrap();
            // Radio zajęte: ##CN2;
            radio_io.write_all(b"##CN2;").await.unwrap();
        });

        let res = KenwoodLanTransport::from_stream(Box::new(client_io), &config).await;
        match res {
            Err(RigError::Connect { detail, .. }) => {
                assert!(detail.contains("radio busy"));
            }
            _ => panic!("expected busy connect error, got: {res:?}"),
        }
    }

    #[test]
    fn test_kenwood_lan_password_masked_in_debug() {
        let config =
            KenwoodLanConfig::new("10.0.0.1").with_credentials("operator", "supersecret12345");

        let debug_str = format!("{config:?}");
        assert!(!debug_str.contains("supersecret12345"));
        assert!(debug_str.contains("***"));
    }

    #[tokio::test]
    async fn test_kenwood_lan_timeout_handling() {
        let (client_io, _radio_io) = duplex(512);
        let mut config = KenwoodLanConfig::new("192.168.1.50");
        config.read_timeout = Duration::from_millis(50);

        let res = KenwoodLanTransport::from_stream(Box::new(client_io), &config).await;
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn test_kenwood_lan_disconnect_idempotent() {
        let (client_io, mut radio_io) = duplex(512);
        let config = KenwoodLanConfig::new("192.168.1.50").with_credentials("sp6ina", "secretpass");

        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"##CN1;").await.unwrap();
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"##ID1;").await.unwrap();
        });

        let mut transport = KenwoodLanTransport::from_stream(Box::new(client_io), &config)
            .await
            .expect("connected");

        transport.disconnect().await;
        transport.disconnect().await; // Idempotent
    }
}
