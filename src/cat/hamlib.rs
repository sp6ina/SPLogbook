// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::tcp::{self, MAX_LINE_LEN};
use crate::cat::frame_log::{FrameDirection, FrameEncoding, FrameTap};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::broadcast;
use tokio::time::sleep;

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError};

const DAEMON: &str = "rigctld";

/// Poziom S9 na pasmach KF (IARU): -73 dBm. `l STRENGTH` w Hamlib podaje dB względem S9.
pub const S9_DBM: f32 = -73.0;

async fn connect_timeout(host: &str, port: u16) -> Result<TcpStream, std::io::Error> {
    tcp::connect_timeout(&format!("{host}:{port}"), DAEMON).await
}

/// Przerwa przed ponownym połączeniem z rigctld po jego braku albo utracie.
const RECONNECT_BACKOFF: Duration = Duration::from_secs(2);

async fn write_cmd<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    cmd: &[u8],
) -> Result<(), std::io::Error> {
    tcp::write_cmd(writer, cmd, DAEMON).await
}

async fn read_line_timeout<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    line: &mut String,
) -> Result<usize, std::io::Error> {
    tcp::read_line_timeout(reader, line, DAEMON).await
}

async fn send_setter_cmd(host: &str, port: u16, cmd: &str) -> Result<(), std::io::Error> {
    tcp::send_cmd_ignore_reply(&format!("{host}:{port}"), cmd, DAEMON).await
}

// Re-eksport przejściowy RigState z modułu domenowego crate::cat::rig
pub use crate::cat::rig::RigState;

/// Asynchroniczny klient do demona Hamlib (rigctld) wspierający rozszerzenia Hamlib 4.6+
pub struct HamlibClient {
    host: String,
    port: u16,
    state_sender: broadcast::Sender<RigState>,
}

impl HamlibClient {
    pub fn new(host: impl Into<String>, port: u16) -> (Self, broadcast::Receiver<RigState>) {
        let (tx, rx) = broadcast::channel(64);
        (
            Self {
                host: host.into(),
                port,
                state_sender: tx,
            },
            rx,
        )
    }

    /// Poziom sygnału w dBm z wartości `l STRENGTH` (dB względem S9).
    pub fn strength_to_dbm(db_over_s9: f32) -> f32 {
        db_over_s9 + S9_DBM
    }

    /// Konwertuje skalibrowaną wartość S-metra (dB względem S9, komenda `l STRENGTH`) na czytelny format S-unit
    pub fn raw_str_to_s_unit(db: f32) -> String {
        // W standardzie IARU S9 = 0 dB (względnie w Hamlib STRENGTH), a każdy stopień S poniżej S9 to 6 dB (-54..0 dB)
        if db >= 0.0 {
            format!("S9+{db:02.0}dB")
        } else {
            let s_val = ((db + 54.0) / 6.0).clamp(0.0, 9.0).round() as u8;
            format!("S{s_val}")
        }
    }

    /// Uruchamia pętlę ciągłego odpytywania stanu transceivera w tle
    pub async fn run_poll_loop(&self, poll_interval_ms: u64) {
        'poll: loop {
            if let Ok(stream) = connect_timeout(&self.host, self.port).await {
                let (reader, mut writer) = stream.into_split();
                let mut buf_reader = BufReader::new(reader);
                let mut current_state = RigState {
                    connected: true,
                    ..Default::default()
                };

                while current_state.connected {
                    // 1. Odpytaj o częstotliwość ('f')
                    if write_cmd(&mut writer, b"f\n").await.is_err() {
                        break;
                    }
                    let mut line = String::new();
                    if read_line_timeout(&mut buf_reader, &mut line).await.is_err()
                        || line.is_empty()
                        || line.len() > MAX_LINE_LEN
                    {
                        break;
                    }
                    if let Ok(freq) = line.trim().parse::<u64>() {
                        current_state.frequency_hz = freq;
                    }

                    // 2. Odpytaj o emisję i szerokość filtru ('m')
                    if write_cmd(&mut writer, b"m\n").await.is_err() {
                        break;
                    }
                    if read_line_timeout(&mut buf_reader, &mut line).await.is_err()
                        || line.is_empty()
                        || line.len() > MAX_LINE_LEN
                    {
                        break;
                    }
                    let trimmed_mode = line.trim();
                    if !trimmed_mode.starts_with("RPRT") {
                        current_state.mode = trimmed_mode.to_uppercase();
                        if read_line_timeout(&mut buf_reader, &mut line).await.is_ok()
                            && let Ok(pb) = line.trim().parse::<u32>()
                        {
                            current_state.passband_hz = pb;
                        }
                    }

                    // 3. Odpytaj o skalibrowany S-Meter ('l STRENGTH' — dB względem S9 w Hamlib)
                    if write_cmd(&mut writer, b"l STRENGTH\n").await.is_ok()
                        && read_line_timeout(&mut buf_reader, &mut line).await.is_ok()
                        && let Ok(val) = line.trim().parse::<f32>()
                    {
                        current_state.s_meter_dbm = Self::strength_to_dbm(val);
                        current_state.s_meter_unit = Self::raw_str_to_s_unit(val);
                    }

                    // 4. Odpytaj o Split ('s')
                    if write_cmd(&mut writer, b"s\n").await.is_ok()
                        && read_line_timeout(&mut buf_reader, &mut line).await.is_ok()
                    {
                        let trimmed = line.trim();
                        if !trimmed.starts_with("RPRT") {
                            let parts: Vec<&str> = trimmed.split_whitespace().collect();
                            if let Some(&s_flag) = parts.first() {
                                current_state.split_enabled = s_flag == "1";
                            }
                            // Druga linia odpowiedzi 's' w rigctld to TX VFO
                            let mut tx_vfo_line = String::new();
                            if read_line_timeout(&mut buf_reader, &mut tx_vfo_line)
                                .await
                                .is_ok()
                            {
                                let tx_vfo_trimmed = tx_vfo_line.trim();
                                if !tx_vfo_trimmed.is_empty() && !tx_vfo_trimmed.starts_with("RPRT")
                                {
                                    current_state.tx_vfo = tx_vfo_trimmed.to_string();
                                }
                            }
                        }
                    }

                    // 5. Odpytaj o moc RF ('l RFPOWER')
                    if write_cmd(&mut writer, b"l RFPOWER\n").await.is_ok()
                        && read_line_timeout(&mut buf_reader, &mut line).await.is_ok()
                        && let Ok(pwr) = line.trim().parse::<f32>()
                    {
                        current_state.rf_power_watts = pwr * 100.0; // Hamlib zwraca RFPOWER w zakresie 0.0–1.0; tutaj zachowujemy skalę 0–100.
                    }

                    // 6. Odpytaj o stan PTT ('t')
                    if write_cmd(&mut writer, b"t\n").await.is_ok()
                        && read_line_timeout(&mut buf_reader, &mut line).await.is_ok()
                        && let Some(ptt) = parse_hamlib_ptt(line.trim())
                    {
                        current_state.ptt = ptt;
                    }

                    if self.state_sender.send(current_state.clone()).is_err() {
                        break 'poll;
                    }
                    sleep(Duration::from_millis(poll_interval_ms)).await;
                }
            }
            // Brak połączenia albo jego utrata: stan offline i przerwa przed ponowną próbą.
            // Demon, który przyjmuje połączenie i od razu je zamyka, nie wywołuje pętli
            // połączeń bez przerwy (H-05).
            let offline = RigState {
                connected: false,
                ..Default::default()
            };
            if self.state_sender.send(offline).is_err() {
                break 'poll;
            }
            sleep(RECONNECT_BACKOFF).await;
        }
    }

    /// Przestawia częstotliwość radia (w Hz)
    pub async fn set_frequency(host: &str, port: u16, freq_hz: u64) -> Result<(), std::io::Error> {
        let cmd = format!("F {freq_hz}\n");
        send_setter_cmd(host, port, &cmd).await
    }

    /// Przestawia częstotliwość nadawania w trybie Split (w Hz)
    pub async fn set_split_frequency(
        host: &str,
        port: u16,
        freq_hz: u64,
    ) -> Result<(), std::io::Error> {
        let cmd = format!("\\set_split_freq {freq_hz}\n");
        send_setter_cmd(host, port, &cmd).await
    }

    /// Przestawia emisję i filtr radia
    pub async fn set_mode(
        host: &str,
        port: u16,
        mode: &str,
        passband_hz: u32,
    ) -> Result<(), std::io::Error> {
        let cmd = format!("M {mode} {passband_hz}\n");
        send_setter_cmd(host, port, &cmd).await
    }

    /// Włącza lub wyłącza tryb Split
    pub async fn set_split(
        host: &str,
        port: u16,
        enabled: bool,
        tx_vfo: &str,
    ) -> Result<(), std::io::Error> {
        let cmd = format!("S {} {}\n", i32::from(enabled), tx_vfo);
        send_setter_cmd(host, port, &cmd).await
    }

    /// Załącza lub wyłącza PTT (nadawanie)
    pub async fn set_ptt(host: &str, port: u16, ptt: bool) -> Result<(), std::io::Error> {
        let cmd = format!("T {}\n", i32::from(ptt));
        send_setter_cmd(host, port, &cmd).await
    }

    /// Wybiera aktywny VFO (np. "VFOA", "VFOB", "Main", "Sub")
    pub async fn set_vfo(host: &str, port: u16, vfo: &str) -> Result<(), std::io::Error> {
        let cmd = format!("V {vfo}\n");
        send_setter_cmd(host, port, &cmd).await
    }

    /// Ustawia przesunięcie RIT w Hz (może być ujemne)
    pub async fn set_rit(host: &str, port: u16, rit_hz: i32) -> Result<(), std::io::Error> {
        let cmd = format!("J {rit_hz}\n");
        send_setter_cmd(host, port, &cmd).await
    }

    /// Ustawia przesunięcie XIT w Hz (może być ujemne)
    pub async fn set_xit(host: &str, port: u16, xit_hz: i32) -> Result<(), std::io::Error> {
        let cmd = format!("Z {xit_hz}\n");
        send_setter_cmd(host, port, &cmd).await
    }

    /// Ustawia moc wyjściową (0–100 W), wysyłając znormalizowaną wartość 0.0–1.0
    pub async fn set_power(host: &str, port: u16, watts: f32) -> Result<(), std::io::Error> {
        let norm = (watts / 100.0).clamp(0.0, 1.0);
        let cmd = format!("L RFPOWER {norm:.4}\n");
        send_setter_cmd(host, port, &cmd).await
    }
}

/// Implementacja wspólnego interfejsu [`crate::cat::backend::CatBackend`]
/// dla demona Hamlib (`rigctld`).
impl crate::cat::backend::CatBackend for HamlibClient {
    fn kind(&self) -> crate::cat::backend::CatBackendKind {
        crate::cat::backend::CatBackendKind::Hamlib
    }

    async fn connect(&mut self) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        connect_timeout(&self.host, self.port)
            .await
            .map(|_| ())
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn poll_state(&mut self) -> Result<RigState, RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        let stream =
            connect_timeout(&self.host, self.port)
                .await
                .map_err(|e| RigError::Connect {
                    endpoint: addr,
                    detail: e.to_string(),
                })?;
        let (reader, mut writer) = stream.into_split();
        let mut buf_reader = BufReader::new(reader);
        let mut state = RigState {
            connected: true,
            ..Default::default()
        };

        // Częstotliwość ('f')
        if write_cmd(&mut writer, b"f\n").await.is_err() {
            return Err(RigError::Protocol {
                detail: "rigctld: brak odpowiedzi (częstotliwość)".to_string(),
            });
        }
        let mut line = String::new();
        if read_line_timeout(&mut buf_reader, &mut line).await.is_err()
            || line.is_empty()
            || line.len() > MAX_LINE_LEN
        {
            return Err(RigError::Protocol {
                detail: "rigctld: brak odpowiedzi (częstotliwość)".to_string(),
            });
        }
        if let Ok(freq) = line.trim().parse::<u64>() {
            state.frequency_hz = freq;
        }

        // Emisja i szerokość filtru ('m')
        if write_cmd(&mut writer, b"m\n").await.is_err() {
            return Err(RigError::Protocol {
                detail: "rigctld: brak odpowiedzi (emisja)".to_string(),
            });
        }
        if read_line_timeout(&mut buf_reader, &mut line).await.is_ok() {
            let trimmed_mode = line.trim();
            if !trimmed_mode.is_empty() && !trimmed_mode.starts_with("RPRT") {
                state.mode = trimmed_mode.to_uppercase();
                if read_line_timeout(&mut buf_reader, &mut line).await.is_ok()
                    && let Ok(pb) = line.trim().parse::<u32>()
                {
                    state.passband_hz = pb;
                }
            }
        }

        Ok(state)
    }

    async fn set_frequency(&self, freq_hz: u64) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_frequency(&self.host, self.port, freq_hz)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_mode(&self, mode: &str, passband_hz: u32) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_mode(&self.host, self.port, mode, passband_hz)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_split(&self, enabled: bool, tx_vfo: &str) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_split(&self.host, self.port, enabled, tx_vfo)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_ptt(&self, ptt: bool) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_ptt(&self.host, self.port, ptt)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_vfo(&self, vfo: &str) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_vfo(&self.host, self.port, vfo)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_rit(&self, rit_hz: i32) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_rit(&self.host, self.port, rit_hz)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_xit(&self, xit_hz: i32) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_xit(&self.host, self.port, xit_hz)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }

    async fn set_power(&self, watts: f32) -> Result<(), RigError> {
        let addr = format!("{}:{}", self.host, self.port);
        HamlibClient::set_power(&self.host, self.port, watts)
            .await
            .map_err(|e| RigError::Connect {
                endpoint: addr,
                detail: e.to_string(),
            })
    }
}

/// Najdłuższe oczekiwanie, aż `rigctld` odbierze `T 0` z zamykanego gniazda. Mniej niż 500 ms,
/// które sesja daje na rozłączenie przed ponownym łączeniem.
const RELEASE_DRAIN_LIMIT: Duration = Duration::from_millis(450);
/// Najwięcej danych odbieranych (i odrzucanych) z zamykanego gniazda.
const RELEASE_DRAIN_BYTES: u64 = 8 * 1024;

/// Zwalnia PTT gniazdem z niedokończoną wymianą i zamyka jego kierunek zapisu.
///
/// Gniazda nie wolno zamknąć od razu w całości: spóźniona odpowiedź `rigctld` na poprzednie
/// polecenie wywołałaby reset TCP, a Windows odrzuca przy nim dane jeszcze nieodczytane przez
/// `rigctld`, czyli właśnie `T 0`. Pozostałe odpowiedzi odbiera [`drain_until_eof`].
async fn write_release_and_half_close(mut writer: OwnedWriteHalf) -> Result<(), std::io::Error> {
    writer.write_all(b"T 0\n").await?;
    writer.flush().await?;
    writer.shutdown().await
}

/// Odrzuca dane, aż druga strona zamknie połączenie, najwyżej [`RELEASE_DRAIN_BYTES`] bajtów i
/// przez `limit`. Zwraca liczbę odrzuconych bajtów albo `None` po przekroczeniu czasu.
async fn drain_until_eof<R>(reader: R, limit: Duration) -> Option<u64>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut rest = reader.take(RELEASE_DRAIN_BYTES);
    tokio::time::timeout(limit, tokio::io::copy(&mut rest, &mut tokio::io::sink()))
        .await
        .ok()?
        .ok()
}

/// Trwały backend protokołu Hamlib (`rigctld`) utrzymujący pojedynczą sesję TCP.
pub struct HamlibBackend {
    host: String,
    port: u16,
    endpoint: String,
    timeout: Duration,
    reader: Option<BufReader<OwnedReadHalf>>,
    writer: Option<OwnedWriteHalf>,
    last_mode: Option<String>,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
    /// Wymiana polecenie–odpowiedź w toku. Zostaje `true`, gdy wywołujący przerwał ją po
    /// swoim limicie czasu: spóźniona odpowiedź może wtedy czekać w gnieździe.
    exchange_open: bool,
    /// Własny limit odczytu minął w trakcie bieżącej wymiany (`10B.1g`, `F-HIGH-01`).
    reply_late: bool,
    /// Wysłano polecenie PTT, a `rigctld` nie potwierdził jeszcze PTT OFF: nadajnik może być
    /// włączony, więc przed porzuceniem sesji trzeba wysłać `T 0`.
    ptt_unreleased: bool,
    /// Ostatni poprawnie odczytany stan PTT.
    last_ptt: bool,
    /// Czy ostatni [`RigBackend::poll`] odczytał PTT z radia (`F-MED-01`).
    ptt_read_in_poll: bool,
    /// Wynik ostatniego pełnego odczytu; krótki odczyt PTT zmienia w nim samo PTT.
    last_state: Option<RigState>,
}

impl HamlibBackend {
    /// Tworzy nowy backend Hamlib dla wskazanego hosta i portu.
    ///
    /// Konstruktor nie wykonuje operacji wejścia/wyjścia. Połączenie nawiązywane
    /// jest asynchronicznie przez [`RigBackend::connect`].
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        let host = host.into();
        let endpoint = format!("{host}:{port}");
        Self {
            host,
            port,
            endpoint,
            timeout: Duration::from_millis(1500),
            reader: None,
            writer: None,
            last_mode: None,
            frame_tap: None,
            exchange_open: false,
            reply_late: false,
            ptt_unreleased: false,
            last_ptt: false,
            ptt_read_in_poll: false,
            last_state: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(host: impl Into<String>, port: u16, timeout: Duration) -> Self {
        let mut backend = Self::new(host, port);
        backend.timeout = timeout;
        backend
    }

    /// Sprawdza, czy sesja TCP jest obecnie aktywna.
    pub fn is_connected(&self) -> bool {
        self.reader.is_some() && self.writer.is_some()
    }

    async fn write_cmd_internal(&mut self, cmd: &str) -> Result<(), RigError> {
        if let Some(tap) = &self.frame_tap {
            tap.record_lines(FrameDirection::Tx, cmd.as_bytes());
        }
        let Some(writer) = self.writer.as_mut() else {
            return Err(RigError::NotConnected);
        };
        match tokio::time::timeout(self.timeout, writer.write_all(cmd.as_bytes())).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.reader = None;
                self.writer = None;
                Err(RigError::Connect {
                    endpoint: self.endpoint.clone(),
                    detail: e.to_string(),
                })
            }
            Err(_) => {
                self.reader = None;
                self.writer = None;
                Err(RigError::Timeout {
                    endpoint: self.endpoint.clone(),
                    operation: "write",
                })
            }
        }
    }

    async fn read_line_internal(&mut self) -> Result<String, RigError> {
        let Some(reader) = self.reader.as_mut() else {
            return Err(RigError::NotConnected);
        };
        let mut line = String::new();
        let read_res = {
            let mut limited = reader.take((MAX_LINE_LEN + 1) as u64);
            tokio::time::timeout(self.timeout, limited.read_line(&mut line)).await
        };
        match read_res {
            Ok(Ok(0)) => {
                self.reader = None;
                self.writer = None;
                Err(RigError::Protocol {
                    detail: "connection closed by remote host (EOF)".to_string(),
                })
            }
            Ok(Ok(bytes_read)) => {
                if bytes_read > MAX_LINE_LEN
                    || (bytes_read == MAX_LINE_LEN + 1 && !line.ends_with('\n'))
                {
                    self.reader = None;
                    self.writer = None;
                    return Err(RigError::Protocol {
                        detail: format!(
                            "response line exceeded maximum length of {MAX_LINE_LEN} bytes"
                        ),
                    });
                }
                if let Some(tap) = &self.frame_tap {
                    tap.record_lines(FrameDirection::Rx, line.as_bytes());
                }
                Ok(line)
            }
            Ok(Err(e)) => {
                self.reader = None;
                self.writer = None;
                Err(RigError::Connect {
                    endpoint: self.endpoint.clone(),
                    detail: e.to_string(),
                })
            }
            Err(_) => {
                // `10B.1g` (`F-HIGH-01`): po poleceniu PTT gniazdo zostaje wyłącznie dla PTT OFF,
                // tak jak po przerwaniu przez wywołującego; następna wymiana otworzy nowe.
                if self.ptt_unreleased {
                    self.reply_late = true;
                } else {
                    self.reader = None;
                    self.writer = None;
                }
                Err(RigError::Timeout {
                    endpoint: self.endpoint.clone(),
                    operation: "read",
                })
            }
        }
    }

    async fn connect_internal(&mut self) -> Result<(), RigError> {
        self.disconnect_internal().await;
        self.last_ptt = false;
        self.last_state = None;
        self.ptt_read_in_poll = false;
        self.open_socket().await
    }

    /// Otwiera nowe gniazdo i zastępuje nim poprzednie. Nie wysyła żadnego polecenia.
    async fn open_socket(&mut self) -> Result<(), RigError> {
        let endpoint = format!("{}:{}", self.host, self.port);
        self.endpoint = endpoint;

        let connect_fut = TcpStream::connect(&self.endpoint);
        match tokio::time::timeout(self.timeout, connect_fut).await {
            Ok(Ok(stream)) => {
                // Bez łączenia małych pakietów: OFF po pytaniu bez odpowiedzi wychodzi od razu.
                let _ = stream.set_nodelay(true);
                let (reader, writer) = stream.into_split();
                self.reader = Some(BufReader::new(reader));
                self.writer = Some(writer);
                self.exchange_open = false;
                Ok(())
            }
            Ok(Err(e)) => Err(RigError::Connect {
                endpoint: self.endpoint.clone(),
                detail: e.to_string(),
            }),
            Err(_) => Err(RigError::Timeout {
                endpoint: self.endpoint.clone(),
                operation: "connect",
            }),
        }
    }

    /// Zaczyna wymianę polecenie–odpowiedź. Po wymianie przerwanej przez wywołującego
    /// przechodzi najpierw na nowe gniazdo, aby spóźniona odpowiedź nie trafiła do kolejnego
    /// zapytania. Nie wysyła przy tym PTT OFF: przerwany odczyt nie może zakończyć nadawania.
    /// Gdy nowe połączenie się nie uda, stare gniazdo zostaje wyłącznie dla PTT OFF.
    async fn begin_exchange(&mut self) -> Result<(), RigError> {
        if self.is_connected() && self.exchange_open {
            log::warn!(
                "[Hamlib] Przerwana wymiana z {}: nowe połączenie zamiast odczytu spóźnionej odpowiedzi",
                self.endpoint
            );
            self.open_socket().await?;
        }
        self.exchange_open = true;
        self.reply_late = false;
        Ok(())
    }

    /// Kończy wymianę. Zostaje otwarta, gdy odpowiedź nie przyszła w limicie odczytu.
    fn end_exchange(&mut self) {
        self.exchange_open = std::mem::take(&mut self.reply_late) && self.is_connected();
    }

    /// PTT OFF po przerwanej wymianie: `T 0` idzie natychmiast istniejącym gniazdem, zanim
    /// cokolwiek zacznie się łączyć — watchdog TX daje na całe zwolnienie 500 ms. Odpowiedzi
    /// starego gniazda mogą należeć do poprzedniego polecenia, więc odrzuca je zadanie w tle z
    /// limitem czasu i danych. Potwierdzenie daje dopiero `T 0` powtórzone na nowym połączeniu.
    async fn release_ptt_on_stale_socket(&mut self) {
        let reader = self.reader.take();
        if let Some(writer) = self.writer.take() {
            if let Some(tap) = &self.frame_tap {
                tap.record_lines(FrameDirection::Tx, b"T 0\n");
            }
            let _ = tokio::time::timeout(
                Duration::from_millis(250),
                write_release_and_half_close(writer),
            )
            .await;
        }
        if let Some(reader) = reader {
            tokio::spawn(drain_until_eof(reader, RELEASE_DRAIN_LIMIT));
        }
    }

    async fn poll_exchange(&mut self) -> Result<RigState, RigError> {
        self.ptt_read_in_poll = false;
        self.begin_exchange().await?;
        let result = self.poll_internal().await;
        self.end_exchange();
        if let Ok(state) = &result {
            self.last_state = Some(state.clone());
        }
        result
    }

    /// Samo `t`. Bez wcześniejszego pełnego odczytu nie ma czego uzupełnić, więc czyta wszystko.
    async fn verify_ptt_exchange(&mut self) -> Result<RigState, RigError> {
        let Some(mut state) = self.last_state.clone() else {
            return self.poll_exchange().await;
        };
        self.ptt_read_in_poll = false;
        self.begin_exchange().await?;
        let result = self.read_ptt_line().await;
        self.end_exchange();
        result?;
        state.ptt = self.last_ptt;
        self.last_state = Some(state.clone());
        Ok(state)
    }

    /// Stan PTT (`t`). `10B.1g` (`F-MED-01`): błąd odczytu nie jest stanem RX — zostaje
    /// ostatni znany stan, a odczyt nie jest świeży.
    async fn read_ptt_line(&mut self) -> Result<(), RigError> {
        self.write_cmd_internal("t\n").await?;
        let ptt_line = self.read_line_internal().await?;
        if let Some(ptt) = parse_hamlib_ptt(ptt_line.trim()) {
            self.last_ptt = ptt;
            self.ptt_read_in_poll = true;
        }
        Ok(())
    }

    async fn execute_exchange(&mut self, command: &RigCommand) -> Result<(), RigError> {
        if matches!(command, RigCommand::SetPtt(false)) {
            return self.release_ptt().await;
        }
        self.begin_exchange().await?;
        let result = self.execute_cmd(command).await;
        self.end_exchange();
        result
    }

    /// PTT OFF (`10B.1g`, `F-HIGH-01`): nigdy nie kończy się bez próby wysłania `T 0`. Stare
    /// gniazdo z niedokończoną wymianą dostaje `T 0` od razu, a potwierdzenie daje nowe. Gdy
    /// gniazda nie ma albo okaże się zerwane, polecenie idzie (raz) nowym połączeniem — PTT OFF
    /// jest idempotentne.
    async fn release_ptt(&mut self) -> Result<(), RigError> {
        self.ptt_unreleased = true;
        if self.is_connected() && self.exchange_open {
            self.release_ptt_on_stale_socket().await;
        }
        let reused = self.is_connected();
        if !reused {
            self.open_socket().await?;
        }
        let mut result = self.send_release().await;
        if reused && result.is_err() && !self.is_connected() {
            self.open_socket().await?;
            result = self.send_release().await;
        }
        result
    }

    async fn send_release(&mut self) -> Result<(), RigError> {
        self.begin_exchange().await?;
        let result = self.execute_cmd(&RigCommand::SetPtt(false)).await;
        self.end_exchange();
        result
    }

    /// Zamyka sesję po wysłaniu `T 0`. Program może zaraz potem zatrzymać proces `rigctld`,
    /// więc czekamy (z limitem), aż `rigctld` odbierze polecenie i zamknie swoją stronę —
    /// także bez przerwanej wymiany (`10B.1g`, `F-MED-03`).
    async fn disconnect_internal(&mut self) {
        self.exchange_open = false;
        self.reply_late = false;
        let _ = tokio::time::timeout(RELEASE_DRAIN_LIMIT, self.release_and_close()).await;
        self.reader = None;
        self.writer = None;
    }

    async fn release_and_close(&mut self) {
        // Gniazdo zniknęło w trakcie nadawania: `T 0` idzie nowym (`10B.1g`, `F-HIGH-01`).
        if !self.is_connected() && (!self.ptt_unreleased || self.open_socket().await.is_err()) {
            return;
        }
        let (Some(writer), Some(reader)) = (self.writer.take(), self.reader.take()) else {
            return;
        };
        if let Some(tap) = &self.frame_tap {
            tap.record_lines(FrameDirection::Tx, b"T 0\n");
        }
        // Odpowiedź i zamknięcie przez `rigctld` oznaczają, że przeczytał całe wejście.
        if write_release_and_half_close(writer).await.is_ok()
            && drain_until_eof(reader, RELEASE_DRAIN_LIMIT)
                .await
                .is_some_and(|bytes| bytes > 0)
        {
            self.ptt_unreleased = false;
        }
    }

    async fn execute_cmd(&mut self, command: &RigCommand) -> Result<(), RigError> {
        if !self.is_connected() {
            return Err(RigError::NotConnected);
        }

        let cmd_str = match command {
            RigCommand::ShowSpot(_) | RigCommand::ClearSpots => {
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::Hamlib,
                    command: "ShowSpot",
                });
            }
            // Klucz CW przez rigctld ma własne połączenie (`CwKeyerKind::Hamlib`).
            RigCommand::SendCw(_) | RigCommand::StopCw | RigCommand::SetCwSpeed(_) => {
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::Hamlib,
                    command: "SendCw",
                });
            }
            RigCommand::SwapVfo => {
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::Hamlib,
                    command: "SwapVfo",
                });
            }
            RigCommand::SetFrequency(hz) => format!("F {hz}\n"),
            RigCommand::SetSplitFrequency(hz) => return self.set_split_frequency(*hz).await,
            // rigctld czyta jedno polecenie na linię: tokeny tekstowe są walidowane, zanim
            // cokolwiek zostanie zapisane, aby nie przemycić drugiego polecenia (B-08).
            RigCommand::SetMode { mode, passband_hz } => {
                let mode = crate::cat::rig::validate_mode_token(mode)?;
                // W splicie emisja trafia najpierw na VFO nadawcze.
                if self.read_split().await?.0 == Some(true) {
                    self.command(&format!("X {mode} {passband_hz}\n")).await?;
                }
                format!("M {mode} {passband_hz}\n")
            }
            RigCommand::SetPassband(passband_hz) => {
                let mode = match &self.last_mode {
                    Some(m) if !m.is_empty() => crate::cat::rig::validate_mode_token(m)?,
                    _ => {
                        return Err(RigError::Protocol {
                            detail: "cannot set passband without previously known mode".to_string(),
                        });
                    }
                };
                format!("M {mode} {passband_hz}\n")
            }
            RigCommand::SetSplit {
                enabled: true,
                tx_vfo,
            } => return self.split_on(tx_vfo).await,
            RigCommand::SetSplit { enabled, tx_vfo } => {
                let flag = i32::from(*enabled);
                let tx_vfo = crate::cat::rig::validate_vfo_token(tx_vfo)?;
                format!("S {flag} {tx_vfo}\n")
            }
            RigCommand::SetPtt(enabled) => {
                // Przed zapisem: także przerwane polecenie mogło dotrzeć do `rigctld`.
                self.ptt_unreleased = true;
                let flag = i32::from(*enabled);
                format!("T {flag}\n")
            }
            RigCommand::SetVfo(vfo) => {
                let vfo = crate::cat::rig::validate_vfo_token(vfo)?;
                format!("V {vfo}\n")
            }
            RigCommand::SetRit(hz) => format!("J {hz}\n"),
            RigCommand::SetXit(hz) => format!("Z {hz}\n"),
            RigCommand::SetPower(watts) => {
                let norm = (watts / 100.0).clamp(0.0, 1.0);
                format!("L RFPOWER {norm:.4}\n")
            }
        };

        self.command(&cmd_str).await?;

        match command {
            RigCommand::SetMode { mode, .. } => {
                self.last_mode = Some(mode.trim().to_ascii_uppercase());
            }
            RigCommand::SetPtt(false) => self.ptt_unreleased = false,
            _ => {}
        }

        Ok(())
    }

    /// Jedno polecenie zakończone `RPRT`.
    async fn command(&mut self, line: &str) -> Result<(), RigError> {
        self.write_cmd_internal(line).await?;
        let reply = self.read_line_internal().await?;
        parse_rprt(&reply)
    }

    /// Hamlib przy wyłączonym splicie sam go włącza, zanim ustawi częstotliwość albo emisję
    /// nadawania. Dlatego split wraca do wyłączonego: włącza go dopiero [`Self::split_on`].
    async fn set_split_frequency(&mut self, hz: u64) -> Result<(), RigError> {
        let was_on = self.read_split().await?.0 == Some(true);
        let set = self.command(&format!("\\set_split_freq {hz}\n")).await;
        if !was_on {
            self.command("S 0 VFOA\n").await?;
        }
        set
    }

    /// Włącza split i od razu ustawia na VFO nadawczym emisję odbiorczego (`v1.6.0` 7A). Gdy
    /// `rigctld` nie umie jej ustawić, split zostaje wyłączony.
    async fn split_on(&mut self, tx_vfo: &str) -> Result<(), RigError> {
        let tx_vfo = crate::cat::rig::validate_vfo_token(tx_vfo)?;
        let receive = self.read_vfo_name().await?;
        let tx_vfo = match receive.to_ascii_uppercase().as_str() {
            "VFOB" | "SUB" | "MAINB" => "VFOA",
            // Drugi odbiornik ma własne VFO A i B.
            "SUBA" => "SubB",
            "SUBB" => "SubA",
            _ => tx_vfo,
        };
        let Some((mode, passband_hz)) = self.read_mode().await? else {
            return Err(RigError::Protocol {
                detail: "the mode of the receiving VFO is unknown".to_string(),
            });
        };
        let mode = crate::cat::rig::validate_mode_token(&mode)?;
        let mut set = self.command(&format!("S 1 {tx_vfo}\n")).await;
        if set.is_ok() {
            set = self.command(&format!("X {mode} {passband_hz}\n")).await;
        }
        // `rigctld` może przyjąć nazwę, a ustawić inne VFO: split na VFO odbioru to nie split.
        if set.is_ok() && self.read_split().await?.1.eq_ignore_ascii_case(&receive) {
            set = Err(RigError::Protocol {
                detail: format!("split would transmit on the receiving VFO {receive}"),
            });
        }
        if set.is_err() {
            self.command("S 0 VFOA\n").await?;
        }
        set
    }

    /// `true`, gdy radio odbiera na VFO B; `None`, gdy `rigctld` tego nie podaje.
    async fn read_vfo(&mut self) -> Result<Option<bool>, RigError> {
        let name = self.read_vfo_name().await?;
        Ok(match name.to_ascii_uppercase().as_str() {
            // `SubA` i `SubB` to VFO A i B drugiego odbiornika, a nie drugie VFO pierwszego.
            "VFOA" | "MAIN" | "MAINA" | "SUBA" => Some(false),
            "VFOB" | "SUB" | "MAINB" | "SUBB" => Some(true),
            _ => None,
        })
    }

    /// Nazwa VFO w użyciu (`v`), tak jak podaje ją `rigctld`.
    async fn read_vfo_name(&mut self) -> Result<String, RigError> {
        self.write_cmd_internal("v\n").await?;
        Ok(self.read_line_internal().await?.trim().to_string())
    }

    async fn read_mode(&mut self) -> Result<Option<(String, u32)>, RigError> {
        self.write_cmd_internal("m\n").await?;
        let line = self.read_line_internal().await?;
        let mode = line.trim();
        if mode.starts_with("RPRT") || mode.is_empty() {
            return Ok(None);
        }
        let passband = self.read_line_internal().await?;
        Ok(Some((
            mode.to_uppercase(),
            passband.trim().parse().unwrap_or(0),
        )))
    }

    /// Split i nazwa VFO nadawczego (`s`).
    async fn read_split(&mut self) -> Result<(Option<bool>, String), RigError> {
        self.write_cmd_internal("s\n").await?;
        let line = self.read_line_internal().await?;
        let flag = line.trim();
        if flag.starts_with("RPRT") || flag.is_empty() {
            return Ok((None, String::new()));
        }
        let split = match flag.split_whitespace().next() {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        };
        let line = self.read_line_internal().await?;
        let tx_vfo = line.trim();
        let named = split.is_some() && !tx_vfo.starts_with("RPRT");
        Ok((split, if named { tx_vfo } else { "" }.to_string()))
    }

    async fn read_frequency(&mut self) -> Result<u64, RigError> {
        self.write_cmd_internal("f\n").await?;
        let line = self.read_line_internal().await?;
        let trimmed = line.trim();
        if trimmed.starts_with("RPRT") {
            // `RPRT 0` potwierdza polecenie, a nie podaje częstotliwości.
            parse_rprt(trimmed)?;
        }
        trimmed.parse().map_err(|_| RigError::Protocol {
            detail: format!("invalid frequency response: '{trimmed}'"),
        })
    }

    async fn poll_internal(&mut self) -> Result<RigState, RigError> {
        if !self.is_connected() {
            return Err(RigError::NotConnected);
        }

        let mut state = RigState {
            connected: true,
            ..Default::default()
        };

        // 1. Częstotliwość ('f')
        state.frequency_hz = self.read_frequency().await?;

        // 2. Emisja i szerokość filtru ('m')
        if let Some((mode, passband_hz)) = self.read_mode().await? {
            state.mode.clone_from(&mode);
            state.passband_hz = passband_hz;
            self.last_mode = Some(mode);
        }

        // 3. S-Meter ('l STRENGTH')
        self.write_cmd_internal("l STRENGTH\n").await?;
        let s_line = self.read_line_internal().await?;
        let trimmed_s = s_line.trim();
        if !trimmed_s.starts_with("RPRT")
            && !trimmed_s.is_empty()
            && let Ok(db) = trimmed_s.parse::<f32>()
        {
            state.s_meter_dbm = HamlibClient::strength_to_dbm(db);
            state.s_meter_unit = HamlibClient::raw_str_to_s_unit(db);
        }

        // 4. VFO odbiorcze ('v') i split ('s')
        if let Some(vfo_b) = self.read_vfo().await? {
            state.note_vfo(vfo_b);
        }
        if let (Some(split), tx_vfo) = self.read_split().await? {
            state.note_split(split);
            if !tx_vfo.is_empty() {
                state.tx_vfo = tx_vfo;
            }
        }

        // 4a. Odczyt częstotliwości nadawczej Split TX ('i'), jeśli split jest aktywny
        if state.split_enabled {
            self.write_cmd_internal("i\n").await?;
            let i_line = self.read_line_internal().await?;
            let trimmed_i = i_line.trim();
            if !trimmed_i.starts_with("RPRT")
                && !trimmed_i.is_empty()
                && let Ok(split_freq) = trimmed_i.parse::<u64>()
            {
                state.tx_frequency_hz = Some(split_freq);
            }
        } else {
            state.tx_frequency_hz = None;
        }

        // 5. Moc RF ('l RFPOWER')
        self.write_cmd_internal("l RFPOWER\n").await?;
        let pwr_line = self.read_line_internal().await?;
        let trimmed_pwr = pwr_line.trim();
        if !trimmed_pwr.starts_with("RPRT")
            && !trimmed_pwr.is_empty()
            && let Ok(pwr) = trimmed_pwr.parse::<f32>()
        {
            state.rf_power_watts = pwr * 100.0;
        }

        // 6. Stan PTT ('t')
        self.read_ptt_line().await?;
        state.ptt = self.last_ptt;

        Ok(state)
    }
}

/// Zgodnie z `rigctld(1)`: 0 = RX, 1 = TX, 2 = TX_MIC, 3 = TX_DATA. `None` dla innej odpowiedzi
/// (np. `RPRT -11`: radio nie podaje stanu PTT).
fn parse_hamlib_ptt(trimmed: &str) -> Option<bool> {
    match trimmed {
        "0" => Some(false),
        "1" | "2" | "3" => Some(true),
        _ => None,
    }
}

/// Parsuje odpowiedź `RPRT <code>` demona rigctld.
fn parse_rprt(line: &str) -> Result<(), RigError> {
    let trimmed = line.trim();
    if !trimmed.starts_with("RPRT") {
        return Err(RigError::Protocol {
            detail: format!("expected RPRT response, got: '{trimmed}'"),
        });
    }
    let code_str = trimmed.strip_prefix("RPRT").unwrap_or("").trim();
    if code_str.is_empty() {
        return Err(RigError::Protocol {
            detail: "missing status code in RPRT response".to_string(),
        });
    }
    match code_str.parse::<i32>() {
        Ok(0) => Ok(()),
        Ok(code) => Err(RigError::Rejected { code }),
        Err(_) => Err(RigError::Protocol {
            detail: format!("invalid numeric status code in RPRT response: '{code_str}'"),
        }),
    }
}

impl RigBackend for HamlibBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        self.frame_tap = Some(tap.with_encoding(FrameEncoding::Text));
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Hamlib
    }

    fn capabilities(&self) -> RigCapabilities {
        // rigctld nie wyświetla spotów na panoramie: ShowSpot/ClearSpots są Unsupported (H-05).
        RigCapabilities {
            spots: false,
            ..RigCapabilities::ALL
        }
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(self.connect_internal())
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(self.poll_exchange())
    }

    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(self.verify_ptt_exchange())
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(self.execute_exchange(command))
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(self.disconnect_internal())
    }

    fn ptt_reading_fresh(&self) -> bool {
        self.ptt_read_in_poll
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            let was_connected = self.is_connected();
            if !was_connected {
                self.connect_internal().await?;
            }
            self.begin_exchange().await?;

            // Bezpieczny odczyt VFO/częstotliwości (strictly read-only)
            let mut state = RigState {
                frequency_hz: self.read_frequency().await?,
                ..Default::default()
            };

            // Opcjonalny odczyt emisji (strictly read-only). `m` zwraca dwie linie (Mode
            // i Passband); obie muszą zostać odczytane, inaczej passband zostałby w buforze
            // i przesunął odpowiedzi kolejnych poleceń (H-05).
            self.write_cmd_internal("m\n").await?;
            let mode_line = self.read_line_internal().await?;
            let trimmed = mode_line.trim();
            if !trimmed.starts_with("RPRT") && !trimmed.is_empty() {
                state.mode = trimmed.to_string();
                let pb_line = self.read_line_internal().await?;
                if let Ok(pb) = pb_line.trim().parse::<u32>() {
                    state.passband_hz = pb;
                }
            }

            state.connected = true;
            state.ptt = false;
            self.end_exchange();

            if !was_connected {
                // Probe jest ściśle tylko do odczytu — nie wysyłamy komend zapisu przy zamknięciu.
                self.reader = None;
                self.writer = None;
            }

            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("Hamlib rigctld ({})", self.endpoint)),
                model: None,
                firmware: None,
                capabilities: self.capabilities(),
                state: Some(state),
                safe_diagnostic: format!("Połączenie z Hamlib ({}) powiodło się", self.endpoint),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_str_to_s_unit_characteristics() {
        let cases: &[(f32, &str)] = &[
            (0.0, "S9+00dB"),
            (10.0, "S9+10dB"),
            (20.0, "S9+20dB"),
            (25.4, "S9+25dB"),
            (-6.0, "S8"),
            (-12.0, "S7"),
            (-54.0, "S0"),
            (-60.0, "S0"),
        ];

        for &(input, expected) in cases {
            let actual = HamlibClient::raw_str_to_s_unit(input);
            assert_eq!(
                actual, expected,
                "raw_str_to_s_unit({input}) expected {expected}, got {actual}"
            );
        }
    }

    /// B-08: rigctld reads one command per line, so a newline inside a mode or VFO token
    /// would smuggle a second command (`T 1` = PTT ON past `TxArbiter`). Such tokens are
    /// refused before a single byte is written.
    #[tokio::test]
    async fn hamlib_backend_refuses_tokens_that_carry_a_second_command() {
        let (port, server_task) = run_mock_server(move |stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "T 0\n", "nothing else may reach rigctld first");
            writer.write_all(b"RPRT 0\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        for command in [
            RigCommand::SetVfo("VFOA\nT 1".to_string()),
            RigCommand::SetMode {
                mode: "USB\nT 1".to_string(),
                passband_hz: 0,
            },
            RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB\nT 1".to_string(),
            },
            RigCommand::SetMode {
                mode: "USB;trx:0,true".to_string(),
                passband_hz: 0,
            },
        ] {
            assert!(
                matches!(
                    backend.execute(&command).await,
                    Err(RigError::Protocol { .. })
                ),
                "{command:?} must be refused"
            );
        }
        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        server_task.await.unwrap();
    }

    async fn run_mock_server<F, Fut>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
    where
        F: FnOnce(tokio::net::TcpStream) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock listener");
        let port = listener.local_addr().expect("local addr").port();
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept connection");
            handler(stream).await;
        });
        (port, handle)
    }

    #[tokio::test]
    async fn hamlib_poll_parses_all_fields() {
        let (port, server_task) = run_mock_server(|stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            // 1. f
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "f");
            line.clear();
            writer.write_all(b"14074000\n").await.unwrap();

            // 2. m
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "m");
            line.clear();
            writer.write_all(b"USB\n2400\n").await.unwrap();

            // 3. l STRENGTH
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "l STRENGTH");
            line.clear();
            writer.write_all(b"10.0\n").await.unwrap();

            // 3a. v (VFO odbiorcze)
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "v");
            line.clear();
            writer.write_all(b"VFOA\n").await.unwrap();

            // 4. s
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "s");
            line.clear();
            writer.write_all(b"1\nVFOB\n").await.unwrap();

            // 4a. i (split freq)
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "i");
            line.clear();
            writer.write_all(b"14075000\n").await.unwrap();

            // 5. l RFPOWER
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "l RFPOWER");
            line.clear();
            writer.write_all(b"0.5\n").await.unwrap();

            // 6. t
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "t");
            line.clear();
            writer.write_all(b"1\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let state = backend.poll().await.unwrap();
        backend.disconnect().await;
        server_task.await.unwrap();

        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.mode, "USB");
        assert_eq!(state.passband_hz, 2400);
        // `l STRENGTH` = 10 dB ponad S9 (-73 dBm).
        assert_eq!(state.s_meter_dbm, -63.0);
        assert_eq!(state.s_meter_unit, "S9+10dB");
        assert!(state.split_enabled);
        assert_eq!(state.tx_vfo, "VFOB");
        assert_eq!(state.tx_frequency_hz, Some(14_075_000));
        assert!((state.rf_power_watts - 50.0).abs() < 0.01);
        assert!(state.ptt);
        assert!(state.connected);
    }

    /// Polecenia odebrane przez atrapę `rigctld`: numer połączenia i linia.
    type RigctldLog = std::sync::Arc<std::sync::Mutex<Vec<(usize, String)>>>;

    fn received(log: &RigctldLog) -> Vec<(usize, String)> {
        log.lock().unwrap().clone()
    }

    /// Atrapa `rigctld` z opóźnioną odpowiedzią na wskazane polecenie (tylko za pierwszym
    /// razem). Zwraca port i dziennik odebranych poleceń.
    async fn run_late_server(late_command: &'static str, delay: Duration) -> (u16, RigctldLog) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = RigctldLog::default();
        let shared = std::sync::Arc::clone(&log);
        tokio::spawn(async move {
            let mut connection = 0;
            while let Ok((stream, _)) = listener.accept().await {
                let log = std::sync::Arc::clone(&shared);
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let (first, transmitting) = {
                            let mut log = log.lock().unwrap();
                            let first = !log.iter().any(|(_, l)| *l == line);
                            log.push((connection, line.clone()));
                            let ptt = log.iter().rev().find(|(_, l)| l.starts_with("T "));
                            (first, ptt.is_some_and(|(_, l)| l == "T 1"))
                        };
                        if first && line == late_command {
                            tokio::time::sleep(delay).await;
                        }
                        let reply = match line.as_str() {
                            "f" => "7030000\n",
                            "m" => "CW\n500\n",
                            "l STRENGTH" => "-20\n",
                            "s" => "0\nVFOA\n",
                            "l RFPOWER" => "0.5\n",
                            "t" if transmitting => "1\n",
                            "t" => "0\n",
                            _ => "RPRT 0\n",
                        };
                        if writer.write_all(reply.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
                connection += 1;
            }
        });
        (port, log)
    }

    const CALLER_LIMIT: Duration = Duration::from_millis(80);
    const LATE: Duration = Duration::from_millis(200);

    fn assert_true_state(state: &RigState, ptt: bool) {
        assert_eq!(
            (state.frequency_hz, state.mode.as_str(), state.passband_hz),
            (7_030_000, "CW", 500)
        );
        assert!((state.rf_power_watts - 50.0).abs() < 0.01);
        assert_eq!(state.ptt, ptt);
    }

    async fn interrupt(backend: &mut HamlibBackend, command: &RigCommand) {
        let cancelled = tokio::time::timeout(CALLER_LIMIT, backend.execute(command)).await;
        assert!(cancelled.is_err(), "the caller must give up first");
    }

    /// Odpowiedź na `F` po limicie wywołującego nie może przesunąć kolejnych odczytów.
    #[tokio::test]
    async fn d_02_late_command_reply_does_not_shift_later_polls() {
        let (port, _log) = run_late_server("F 7030000", LATE).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        interrupt(&mut backend, &RigCommand::SetFrequency(7_030_000)).await;
        tokio::time::sleep(LATE).await;

        assert_true_state(&backend.poll().await.unwrap(), false);
        assert_true_state(&backend.poll().await.unwrap(), false);
    }

    /// Przerwany odczyt podczas nadawania: stan PTT pozostaje prawdziwy, a program nie
    /// wysyła sam PTT OFF.
    #[tokio::test]
    async fn d_02_interrupted_poll_keeps_transmitting_and_reads_true_ptt() {
        let (port, log) = run_late_server("l STRENGTH", LATE).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();

        let cancelled = tokio::time::timeout(CALLER_LIMIT, backend.poll()).await;
        assert!(cancelled.is_err());
        tokio::time::sleep(LATE).await;

        assert_true_state(&backend.poll().await.unwrap(), true);
        assert!(!received(&log).iter().any(|(_, l)| l == "T 0"));
    }

    /// PTT OFF po przerwanym odczycie: `T 0` idzie starym gniazdem, potwierdzenie pochodzi z
    /// nowego połączenia, a stare gniazdo nie jest już używane.
    #[tokio::test]
    async fn d_02_ptt_off_after_interrupted_poll_uses_old_then_new_socket() {
        let (port, log) = run_late_server("l STRENGTH", LATE).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        let cancelled = tokio::time::timeout(CALLER_LIMIT, backend.poll()).await;
        assert!(cancelled.is_err());

        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        assert!(received(&log).contains(&(1, "T 0".to_string())));
        tokio::time::sleep(LATE).await;
        assert!(received(&log).contains(&(0, "T 0".to_string())));

        let before = received(&log).len();
        assert_true_state(&backend.poll().await.unwrap(), false);
        assert_true_state(&backend.poll().await.unwrap(), false);
        assert!(received(&log)[before..].iter().all(|(n, _)| *n == 1));
    }

    /// PTT OFF po przerwanym PTT ON nie bierze spóźnionego `RPRT 0` za własne potwierdzenie.
    #[tokio::test]
    async fn d_02_ptt_off_after_interrupted_ptt_on_is_delivered() {
        let (port, log) = run_late_server("T 1", LATE).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        interrupt(&mut backend, &RigCommand::SetPtt(true)).await;

        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        assert!(received(&log).contains(&(1, "T 0".to_string())));
        tokio::time::sleep(LATE).await;
        assert_eq!(received(&log).last().unwrap().1, "T 0");
        assert_true_state(&backend.poll().await.unwrap(), false);
    }

    /// Rozłączenie po przerwanym odczycie: `T 0` jest odebrane, zanim rozłączenie się skończy,
    /// bo program może zaraz potem zatrzymać proces `rigctld`.
    #[tokio::test]
    async fn d_10f_disconnect_after_interrupted_poll_delivers_ptt_off() {
        let (port, log) = run_late_server("l STRENGTH", LATE).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        let cancelled = tokio::time::timeout(CALLER_LIMIT, backend.poll()).await;
        assert!(cancelled.is_err());

        // Tyle czasu daje rozłączeniu sesja przed ponownym łączeniem.
        tokio::time::timeout(Duration::from_millis(500), backend.disconnect())
            .await
            .expect("the disconnect is bounded");
        assert_eq!(received(&log).last(), Some(&(0, "T 0".to_string())));
        assert!(!backend.is_connected());
    }

    /// Spóźniona odpowiedź `rigctld` po PTT OFF nie resetuje gniazda: przy resecie Windows gubi
    /// nieodczytane `T 0`. Dotyczy PTT OFF i rozłączenia.
    #[tokio::test]
    async fn d_10f_late_replies_never_reset_the_socket_carrying_ptt_off() {
        for disconnect in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let mut backend =
                HamlibBackend::with_timeout("127.0.0.1", port, Duration::from_millis(300));
            backend.connect().await.unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            interrupt(&mut backend, &RigCommand::SetPtt(true)).await;

            let release = tokio::spawn(async move {
                if disconnect {
                    backend.disconnect().await;
                } else {
                    // Nowe połączenie czeka w kolejce bez odpowiedzi.
                    let off = backend.execute(&RigCommand::SetPtt(false)).await;
                    assert!(off.is_err(), "an unconfirmed release is never a success");
                }
            });
            tokio::time::sleep(Duration::from_millis(60)).await;
            // `rigctld` odpowiada na poprzednie polecenie, zanim przeczyta `T 0`.
            let (reader, mut writer) = stream.into_split();
            for reply in [b"RPRT 0\n", b"RPRT 0\n"] {
                writer.write_all(reply).await.unwrap();
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            let mut lines = BufReader::new(reader).lines();
            for expected in [Some("T 1"), Some("T 0"), None] {
                let line = tokio::time::timeout(LATE, lines.next_line()).await;
                let line = line.expect("no waiting").expect("no reset");
                assert_eq!(line.as_deref(), expected, "disconnect: {disconnect}");
            }
            drop((lines, writer));
            tokio::time::timeout(Duration::from_secs(2), release)
                .await
                .expect("bounded")
                .unwrap();
        }
    }

    /// Odbiór reszty starego gniazda nie opóźnia PTT OFF i kończy się sam: po zamknięciu przez
    /// `rigctld`, po limicie danych i po limicie czasu.
    #[tokio::test]
    async fn d_10f_draining_the_old_socket_is_bounded() {
        let limit = Duration::from_millis(50);
        let (mut server, client) = tokio::io::duplex(64 * 1024);
        server.write_all(b"RPRT 0\n").await.unwrap();
        assert_eq!(drain_until_eof(client, limit).await, None, "time limit");

        let (mut server, client) = tokio::io::duplex(64 * 1024);
        server.write_all(b"RPRT 0\n").await.unwrap();
        drop(server);
        assert_eq!(drain_until_eof(client, limit).await, Some(7));

        let (mut server, client) = tokio::io::duplex(64 * 1024);
        server.write_all(&vec![b'x'; 32 * 1024]).await.unwrap();
        assert_eq!(
            drain_until_eof(client, limit).await,
            Some(RELEASE_DRAIN_BYTES),
            "data limit"
        );

        // Serwer, który nigdy nie odpowiada ani nie zamyka połączeń.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut backend =
            HamlibBackend::with_timeout("127.0.0.1", port, Duration::from_millis(250));
        backend.connect().await.unwrap();
        let alive = || {
            tokio::runtime::Handle::current()
                .metrics()
                .num_alive_tasks()
        };
        let before = alive();
        let poll = tokio::time::timeout(Duration::from_millis(20), backend.poll()).await;
        assert!(poll.is_err());
        let started = tokio::time::Instant::now();
        assert!(backend.execute(&RigCommand::SetPtt(false)).await.is_err());
        assert!(
            started.elapsed() < RELEASE_DRAIN_LIMIT,
            "PTT OFF never waits for the old socket"
        );
        assert_eq!(alive(), before + 1, "the old socket is drained");
        tokio::time::sleep(RELEASE_DRAIN_LIMIT + LATE).await;
        assert_eq!(alive(), before, "the drain ends at its limit");
    }

    /// `10B.1g` (`F-HIGH-01`): własny limit odczytu po `T 1` nie gubi gniazda przed PTT OFF.
    /// `T 0` idzie starym gniazdem i, z potwierdzeniem, nowym.
    #[tokio::test]
    async fn f_high_01_ptt_off_is_delivered_after_an_internal_read_timeout() {
        let (port, log) = run_late_server("T 1", LATE).await;
        let mut backend = HamlibBackend::with_timeout("127.0.0.1", port, CALLER_LIMIT);
        backend.connect().await.unwrap();
        let on = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(on, Err(RigError::Timeout { .. })), "{on:?}");

        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        assert!(received(&log).contains(&(1, "T 0".to_string())));
        tokio::time::sleep(LATE).await;
        assert!(received(&log).contains(&(0, "T 0".to_string())));
        assert_true_state(&backend.poll().await.unwrap(), false);
    }

    /// `10B.1g` (`F-HIGH-01`): to samo przy rozłączeniu (po nim program zatrzymuje `rigctld`).
    #[tokio::test]
    async fn f_high_01_disconnect_after_an_internal_read_timeout_delivers_ptt_off() {
        let (port, log) = run_late_server("T 1", LATE).await;
        let mut backend = HamlibBackend::with_timeout("127.0.0.1", port, CALLER_LIMIT);
        backend.connect().await.unwrap();
        assert!(backend.execute(&RigCommand::SetPtt(true)).await.is_err());
        tokio::time::timeout(Duration::from_millis(500), backend.disconnect())
            .await
            .expect("bounded");
        assert_eq!(received(&log).last(), Some(&(0, "T 0".to_string())));
    }

    /// `10B.1g` (`F-HIGH-01`): gniazdo zerwane w trakcie PTT ON — PTT OFF i rozłączenie otwierają
    /// nowe połączenie, żeby zwolnić nadajnik. Bez PTT w toku rozłączenie niczego nie otwiera.
    #[tokio::test]
    async fn f_high_01_release_uses_a_new_connection_when_the_old_one_is_gone() {
        for (commands, disconnect) in [
            (vec![RigCommand::SetPtt(true)], false),
            (vec![RigCommand::SetPtt(true)], true),
            (vec![RigCommand::SetFrequency(7_000_000)], true),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let log = RigctldLog::default();
            let shared = std::sync::Arc::clone(&log);
            tokio::spawn(async move {
                let mut connection = 0;
                while let Ok((stream, _)) = listener.accept().await {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        shared.lock().unwrap().push((connection, line));
                        // Pierwsze połączenie znika po pierwszym poleceniu.
                        if connection == 0 || writer.write_all(b"RPRT 0\n").await.is_err() {
                            break;
                        }
                    }
                    connection += 1;
                }
            });
            let mut backend = HamlibBackend::new("127.0.0.1", port);
            backend.connect().await.unwrap();
            for command in &commands {
                assert!(backend.execute(command).await.is_err());
            }
            assert!(!backend.is_connected());
            if disconnect {
                tokio::time::timeout(Duration::from_millis(500), backend.disconnect())
                    .await
                    .expect("bounded");
            } else {
                backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
            }
            let released = received(&log).contains(&(1, "T 0".to_string()));
            let keyed = commands == [RigCommand::SetPtt(true)];
            assert_eq!(released, keyed, "{commands:?}, disconnect: {disconnect}");
        }
    }

    /// `10B.1g` (`F-MED-03`): zwykłe rozłączenie kończy się dopiero po odebraniu `T 0` przez
    /// `rigctld`, bo program zaraz potem zatrzymuje jego proces.
    #[tokio::test]
    async fn f_med_03_plain_disconnect_waits_until_ptt_off_is_read() {
        let (port, log) = run_late_server("none", Duration::ZERO).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        assert_true_state(&backend.poll().await.unwrap(), false);
        backend.disconnect().await;
        assert_eq!(received(&log).last(), Some(&(0, "T 0".to_string())));
        assert!(!backend.is_connected());
    }

    /// `10B.1g` (`F-MED-01`): tylko poprawna odpowiedź na `t` jest świeżym odczytem PTT; przy
    /// błędzie zostaje ostatni znany stan, a nie zmyślone RX.
    #[tokio::test]
    async fn f_med_01_only_a_parsed_ptt_reply_is_a_fresh_reading() {
        let replies = ["1\n", "RPRT -11\n", "9\n", "0\n", "RPRT -5\n"];
        let (port, _server) = run_mock_server(move |stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            let mut ptt = replies.into_iter();
            while let Ok(Some(line)) = lines.next_line().await {
                let reply = match line.as_str() {
                    "f" => "7030000\n",
                    "m" => "CW\n500\n",
                    "l STRENGTH" => "-20\n",
                    "s" => "0\nVFOA\n",
                    "l RFPOWER" => "0.5\n",
                    "t" => ptt.next().unwrap(),
                    _ => "RPRT 0\n",
                };
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        })
        .await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        for (reply, fresh, ptt) in [
            (replies[0], true, true),
            (replies[1], false, true),
            (replies[2], false, true),
            (replies[3], true, false),
            (replies[4], false, false),
        ] {
            assert_true_state(&backend.poll().await.unwrap(), ptt);
            assert_eq!(backend.ptt_reading_fresh(), fresh, "{reply:?}");
        }
    }

    /// Zawieszone łączenie nie opóźnia PTT OFF: `T 0` dociera starym gniazdem w limicie
    /// watchdoga TX (500 ms), choć całe polecenie kończy się błędem.
    #[tokio::test]
    async fn d_02_ptt_off_reaches_the_old_socket_before_a_hanging_reconnect() {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = socket.listen(1).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut backend = HamlibBackend::new("127.0.0.1", addr.port());
        backend.connect().await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        // Pełna kolejka połączeń: kolejne `connect` wisi (Linux) albo jest odrzucane.
        let mut queued = Vec::new();
        while let Ok(Ok(filler)) =
            tokio::time::timeout(Duration::from_millis(100), TcpStream::connect(addr)).await
        {
            queued.push(filler);
            assert!(queued.len() < 1024, "the accept queue never fills");
        }

        interrupt(&mut backend, &RigCommand::SetPtt(true)).await;
        let watchdog = Duration::from_millis(500);
        let release = tokio::time::timeout(watchdog, backend.execute(&RigCommand::SetPtt(false)));
        assert!(
            !matches!(release.await, Ok(Ok(()))),
            "an unconfirmed release is never reported as success"
        );
        let mut lines = BufReader::new(stream).lines();
        for expected in ["T 1", "T 0"] {
            let line = tokio::time::timeout(watchdog, lines.next_line()).await;
            assert_eq!(line.unwrap().unwrap().as_deref(), Some(expected));
        }
        let end = tokio::time::timeout(watchdog, lines.next_line()).await;
        let end = end.expect("the out-of-step socket is closed");
        assert_eq!(end.unwrap(), None);
        drop(queued);
    }

    /// `RPRT 0` nie jest częstotliwością.
    #[tokio::test]
    async fn d_02_poll_rejects_a_confirmation_in_place_of_frequency() {
        let (port, server_task) = run_mock_server(|stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut line = String::new();
            BufReader::new(reader).read_line(&mut line).await.unwrap();
            writer.write_all(b"RPRT 0\n").await.unwrap();
        })
        .await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let Err(RigError::Protocol { detail }) = backend.poll().await else {
            panic!("a confirmation is not a frequency");
        };
        assert_eq!(detail, "invalid frequency response: 'RPRT 0'");
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn hamlib_setter_ok() {
        let (port, server_task) = run_mock_server(|stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "F 7074000");
            writer.write_all(b"RPRT 0\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let res = backend.execute(&RigCommand::SetFrequency(7_074_000)).await;
        backend.disconnect().await;
        server_task.await.unwrap();

        assert_eq!(res, Ok(()));
    }

    #[tokio::test]
    async fn hamlib_setter_rprt_error_is_rejected() {
        let (port, server_task) = run_mock_server(|stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "T 1");
            writer.write_all(b"RPRT -1\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        backend.disconnect().await;
        server_task.await.unwrap();

        assert_eq!(res, Err(RigError::Rejected { code: -1 }));
    }

    #[tokio::test]
    async fn hamlib_set_passband_uses_last_mode() {
        let (port, server_task) = run_mock_server(|stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            // 1. SetMode CW 500
            // Bez splitu emisja dotyczy tylko VFO w użyciu.
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "s");
            line.clear();
            writer.write_all(b"0\nVFOA\n").await.unwrap();
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "M CW 500");
            line.clear();
            writer.write_all(b"RPRT 0\n").await.unwrap();

            // 2. SetPassband 250 -> M CW 250
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "M CW 250");
            writer.write_all(b"RPRT 0\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 500,
            })
            .await
            .unwrap();
        let res = backend.execute(&RigCommand::SetPassband(250)).await;
        backend.disconnect().await;
        server_task.await.unwrap();

        assert_eq!(res, Ok(()));
    }

    #[tokio::test]
    async fn hamlib_connection_closed_is_error() {
        let (port, server_task) = run_mock_server(|stream| async move {
            drop(stream);
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let res = backend.execute(&RigCommand::SetFrequency(14_000_000)).await;
        backend.disconnect().await;
        server_task.await.unwrap();

        assert!(matches!(
            res,
            Err(RigError::Protocol { .. } | RigError::Connect { .. })
        ));
    }

    #[tokio::test]
    async fn hamlib_reuses_single_connection_for_poll_and_execute() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            for cmd in ["f", "m", "l STRENGTH", "v", "s", "l RFPOWER", "t"] {
                buf_reader.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim(), cmd);
                line.clear();
                match cmd {
                    "f" => writer.write_all(b"14000000\n").await.unwrap(),
                    "m" => writer.write_all(b"CW\n500\n").await.unwrap(),
                    "l STRENGTH" => writer.write_all(b"0.0\n").await.unwrap(),
                    "v" => writer.write_all(b"VFOA\n").await.unwrap(),
                    "s" => writer.write_all(b"0\nVFOA\n").await.unwrap(),
                    "l RFPOWER" => writer.write_all(b"1.0\n").await.unwrap(),
                    "t" => writer.write_all(b"0\n").await.unwrap(),
                    _ => unreachable!(),
                }
            }

            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "F 14050000");
            line.clear();
            writer.write_all(b"RPRT 0\n").await.unwrap();

            for cmd in ["f", "m", "l STRENGTH", "v", "s", "l RFPOWER", "t"] {
                buf_reader.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim(), cmd);
                line.clear();
                match cmd {
                    "f" => writer.write_all(b"14050000\n").await.unwrap(),
                    "m" => writer.write_all(b"CW\n500\n").await.unwrap(),
                    "l STRENGTH" => writer.write_all(b"0.0\n").await.unwrap(),
                    "v" => writer.write_all(b"VFOA\n").await.unwrap(),
                    "s" => writer.write_all(b"0\nVFOA\n").await.unwrap(),
                    "l RFPOWER" => writer.write_all(b"1.0\n").await.unwrap(),
                    "t" => writer.write_all(b"0\n").await.unwrap(),
                    _ => unreachable!(),
                }
            }
        });

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();

        let state1 = backend.poll().await.unwrap();
        assert_eq!(state1.frequency_hz, 14_000_000);

        backend
            .execute(&RigCommand::SetFrequency(14_050_000))
            .await
            .unwrap();

        let state2 = backend.poll().await.unwrap();
        assert_eq!(state2.frequency_hz, 14_050_000);

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn hamlib_execute_command_matrix() {
        // Każde polecenie i wszystkie linie, które program wtedy wysyła.
        const NO_SPLIT: (&str, &str) = ("s\n", "0\nVFOA\n");
        const DONE: &str = "RPRT 0\n";
        let expected_cmds: Vec<(Vec<(&str, &str)>, RigCommand)> = vec![
            (
                vec![("F 14074000\n", DONE)],
                RigCommand::SetFrequency(14_074_000),
            ),
            (
                vec![
                    NO_SPLIT,
                    ("\\set_split_freq 14075000\n", DONE),
                    ("S 0 VFOA\n", DONE),
                ],
                RigCommand::SetSplitFrequency(14_075_000),
            ),
            (
                vec![NO_SPLIT, ("M USB 2400\n", DONE)],
                RigCommand::SetMode {
                    mode: "USB".to_string(),
                    passband_hz: 2400,
                },
            ),
            (vec![("M USB 1800\n", DONE)], RigCommand::SetPassband(1800)),
            (
                vec![
                    ("v\n", "VFOA\n"),
                    ("m\n", "USB\n1800\n"),
                    ("S 1 VFOB\n", DONE),
                    ("X USB 1800\n", DONE),
                    ("s\n", "1\nVFOB\n"),
                ],
                RigCommand::SetSplit {
                    enabled: true,
                    tx_vfo: "VFOB".to_string(),
                },
            ),
            (
                vec![("S 0 VFOA\n", DONE)],
                RigCommand::SetSplit {
                    enabled: false,
                    tx_vfo: "VFOA".to_string(),
                },
            ),
            (vec![("T 1\n", DONE)], RigCommand::SetPtt(true)),
            (vec![("T 0\n", DONE)], RigCommand::SetPtt(false)),
            (
                vec![("V VFOA\n", DONE)],
                RigCommand::SetVfo("VFOA".to_string()),
            ),
            (vec![("J 50\n", DONE)], RigCommand::SetRit(50)),
            (vec![("J -50\n", DONE)], RigCommand::SetRit(-50)),
            (vec![("Z 100\n", DONE)], RigCommand::SetXit(100)),
            (
                vec![("L RFPOWER 0.5000\n", DONE)],
                RigCommand::SetPower(50.0),
            ),
            (
                vec![("L RFPOWER 1.0000\n", DONE)],
                RigCommand::SetPower(150.0),
            ),
        ];

        let server_expected = expected_cmds
            .iter()
            .flat_map(|(lines, _)| lines.clone())
            .collect::<Vec<_>>();

        let (port, server_task) = run_mock_server(move |stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            for (expected, reply) in server_expected {
                buf_reader.read_line(&mut line).await.unwrap();
                assert_eq!(line, expected);
                line.clear();
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();

        for (_, cmd) in expected_cmds {
            backend.execute(&cmd).await.unwrap();
        }

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn hamlib_not_connected_errors() {
        let mut backend = HamlibBackend::new("127.0.0.1", 4532);
        assert_eq!(backend.poll().await, Err(RigError::NotConnected));
        assert_eq!(
            backend.execute(&RigCommand::SetFrequency(14_000_000)).await,
            Err(RigError::NotConnected)
        );
    }

    #[tokio::test]
    async fn hamlib_set_passband_without_mode_is_error() {
        let (port, server_task) = run_mock_server(|_stream| async move {}).await;
        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();

        let res = backend.execute(&RigCommand::SetPassband(500)).await;
        assert!(matches!(res, Err(RigError::Protocol { .. })));

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn hamlib_protocol_errors() {
        let (port, server_task) = run_mock_server(|stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();

            buf_reader.read_line(&mut line).await.unwrap();
            line.clear();
            writer.write_all(b"SOMETHING_UNEXPECTED\n").await.unwrap();

            buf_reader.read_line(&mut line).await.unwrap();
            line.clear();
            writer.write_all(b"RPRT NaN\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();

        let res1 = backend.execute(&RigCommand::SetFrequency(14_000_000)).await;
        assert!(matches!(res1, Err(RigError::Protocol { .. })));

        let res2 = backend.execute(&RigCommand::SetFrequency(14_000_000)).await;
        assert!(matches!(res2, Err(RigError::Protocol { .. })));

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn hamlib_disconnect_is_idempotent() {
        let mut backend = HamlibBackend::new("127.0.0.1", 4532);
        backend.disconnect().await;
        backend.disconnect().await;
        assert!(!backend.is_connected());
    }

    #[tokio::test]
    async fn hamlib_connect_error_unreachable_endpoint() {
        let mut backend = HamlibBackend::with_timeout("127.0.0.1", 1, Duration::from_millis(50));
        let res = backend.connect().await;
        assert!(matches!(
            res,
            Err(RigError::Connect { .. } | RigError::Timeout { .. })
        ));
    }

    #[tokio::test]
    async fn hamlib_kind_and_capabilities() {
        let backend = HamlibBackend::new("127.0.0.1", 4532);
        assert_eq!(backend.kind(), CatBackendKind::Hamlib);
        // H-05: rigctld nie wyświetla spotów na panoramie (ShowSpot zwraca Unsupported).
        assert_eq!(
            backend.capabilities(),
            RigCapabilities {
                spots: false,
                ..RigCapabilities::ALL
            }
        );
    }

    /// H-05: `m` (get_mode) zwraca dwie linie: Mode i Passband (man rigctld: "Each value
    /// is returned on its own line"). Probe musi odczytać obie, inaczej passband zostaje
    /// w buforze i przesuwa odpowiedzi wszystkich kolejnych poleceń.
    #[tokio::test]
    async fn hamlib_probe_reads_both_lines_of_get_mode() {
        let (port, server_task) = run_mock_server(move |stream| async move {
            let (reader, mut writer) = stream.into_split();
            let mut buf_reader = BufReader::new(reader);
            let mut line = String::new();
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "f\n");
            writer.write_all(b"14074000\n").await.unwrap();
            line.clear();
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "m\n");
            writer.write_all(b"USB\n2400\n").await.unwrap();
            line.clear();
            buf_reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "F 7000000\n");
            writer.write_all(b"RPRT 0\n").await.unwrap();
        })
        .await;

        let mut backend = HamlibBackend::new("127.0.0.1", port);
        backend.connect().await.unwrap();
        let probe = backend.probe().await.unwrap();
        assert!(!probe.capabilities.spots);
        backend
            .execute(&RigCommand::SetFrequency(7_000_000))
            .await
            .expect("the reply must be RPRT 0, not the passband left over by probe");
        server_task.await.unwrap();
    }

    /// H-05: demon, który przyjmuje połączenie i od razu je zamyka, nie może wywołać pętli
    /// ponownych połączeń bez przerwy, a klient musi zgłosić `connected = false`.
    #[tokio::test]
    async fn hamlib_client_backs_off_and_reports_offline_when_the_link_drops() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = accepts.clone();
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(stream);
            }
        });

        let (client, mut states) = HamlibClient::new("127.0.0.1", port);
        let poll = tokio::spawn(async move { client.run_poll_loop(50).await });
        let offline = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(state) = states.recv().await
                    && !state.connected
                {
                    return;
                }
            }
        })
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        poll.abort();
        server.abort();
        assert!(offline.is_ok(), "the client must report connected = false");
        let count = accepts.load(std::sync::atomic::Ordering::SeqCst);
        assert!(
            count <= 2,
            "reconnected {count} times instead of backing off"
        );
    }

    #[tokio::test]
    async fn hamlib_get_ptt_treats_states_1_2_3_as_tx_and_0_as_rx() {
        assert_eq!(parse_hamlib_ptt("0"), Some(false));
        assert_eq!(parse_hamlib_ptt("1"), Some(true));
        assert_eq!(parse_hamlib_ptt("2"), Some(true));
        assert_eq!(parse_hamlib_ptt("3"), Some(true));
        assert_eq!(parse_hamlib_ptt("RPRT -11"), None);

        for (wire, expected_ptt) in [("0\n", false), ("1\n", true), ("2\n", true), ("3\n", true)] {
            let (port, server_task) = run_mock_server(move |stream| async move {
                let (reader, mut writer) = stream.into_split();
                let mut buf_reader = BufReader::new(reader);
                let mut line = String::new();

                buf_reader.read_line(&mut line).await.unwrap();
                line.clear();
                writer.write_all(b"14074000\n").await.unwrap();

                buf_reader.read_line(&mut line).await.unwrap();
                line.clear();
                writer.write_all(b"USB\n2400\n").await.unwrap();

                buf_reader.read_line(&mut line).await.unwrap();
                line.clear();
                writer.write_all(b"0\n").await.unwrap();

                buf_reader.read_line(&mut line).await.unwrap();
                line.clear();
                writer.write_all(b"VFOA\n").await.unwrap();

                buf_reader.read_line(&mut line).await.unwrap();
                line.clear();
                writer.write_all(b"0\nVFOA\n").await.unwrap();

                buf_reader.read_line(&mut line).await.unwrap();
                line.clear();
                writer.write_all(b"0.5\n").await.unwrap();

                buf_reader.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim(), "t");
                writer.write_all(wire.as_bytes()).await.unwrap();
            })
            .await;

            let mut backend = HamlibBackend::new("127.0.0.1", port);
            backend.connect().await.unwrap();
            let state = backend.poll().await.unwrap();
            backend.disconnect().await;
            server_task.await.unwrap();

            assert_eq!(
                state.ptt, expected_ptt,
                "get_ptt reply {wire:?} must map to ptt={expected_ptt}"
            );
        }
    }
}
