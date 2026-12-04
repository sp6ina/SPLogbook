// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Klucz CW działający w tle: K1EL WinKeyer, linia DTR/RTS portu szeregowego, polecenie
//! `send_morse` demona rigctld (Hamlib) albo enkoder CW radia SDR przez aktywne połączenie
//! CAT (TCI `cw_macros`, FlexRadio SmartSDR `cwx`), zawsze przez arbiter TX.
//!
//! Każdy rodzaj klucza to zadanie tokio, które przyjmuje polecenia [`CwCommand`]
//! i zgłasza zdarzenia [`CwEvent`]. Postęp nadawania jest liczony w znakach tekstu
//! przekazanego w [`CwCommand::Send`], więc terminal CW może pokazać, co już poszło
//! w eter. Zamknięcie uchwytu kończy zadanie i zawsze zwalnia klucz.

use crate::cat::config::{CatStationConfig, RigBackendConfig};
use crate::cat::hub::{RigHubError, RigHubSnapshot};
use crate::cat::morse;
use crate::cat::rig::RigCommand;
use crate::cat::routing::RigId;
use crate::cat::runtime::{CatRuntime, CatRuntimeError};
use crate::cat::winkeyer::{WinkeyerByte, WinkeyerProtocol};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

/// Czas na odpowiedź WinKeyera po `Host Open` (bajt wersji firmware).
const WINKEYER_OPEN_TIMEOUT: Duration = Duration::from_secs(2);
/// Brak jakiejkolwiek odpowiedzi WinKeyera przy niepustym buforze przez ten czas = awaria.
const WINKEYER_STALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Rodzaj klucza CW.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CwKeyerKind {
    #[default]
    WinKeyer,
    /// Kluczowanie linią DTR portu szeregowego.
    SerialDtr,
    /// Kluczowanie linią RTS portu szeregowego.
    SerialRts,
    /// `send_morse` przez rigctld (radio nadaje tekst swoim kluczem).
    Hamlib,
    /// Enkoder CW radia SDR przez aktywne połączenie TCI (`cw_macros`).
    Tci,
    /// Enkoder CWX radia FlexRadio przez aktywne połączenie SmartSDR (`cwx send`).
    FlexCwx,
}

impl CwKeyerKind {
    pub const ALL: [Self; 6] = [
        Self::WinKeyer,
        Self::SerialDtr,
        Self::SerialRts,
        Self::Hamlib,
        Self::Tci,
        Self::FlexCwx,
    ];

    /// Klucz nadaje przez aktywne połączenie CAT radia (bez własnego portu).
    pub const fn uses_cat_runtime(self) -> bool {
        matches!(self, Self::Tci | Self::FlexCwx)
    }

    /// Klucz potrzebuje portu szeregowego z ustawień.
    pub const fn needs_port(self) -> bool {
        matches!(self, Self::WinKeyer | Self::SerialDtr | Self::SerialRts)
    }
}

/// Ustawienia klucza zapisywane w konfiguracji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CwKeyerSettings {
    pub kind: CwKeyerKind,
    /// Port szeregowy WinKeyera albo kluczowanej linii, np. `COM5` lub `/dev/ttyUSB0`.
    pub port: String,
    pub wpm: u8,
    pub sidetone_hz: u16,
    /// Kluczowanie linią: druga linia portu (RTS przy DTR, DTR przy RTS) jako PTT.
    pub line_ptt: bool,
    /// Wyprzedzenie PTT przed pierwszym elementem (kluczowanie linią), najwyżej
    /// [`MAX_PTT_LEAD_MS`].
    #[serde(deserialize_with = "deserialize_ptt_lead_ms")]
    pub ptt_lead_ms: u16,
    /// Opóźnienie zwolnienia PTT po ostatnim elemencie (kluczowanie linią), najwyżej
    /// [`MAX_PTT_TAIL_MS`].
    #[serde(deserialize_with = "deserialize_ptt_tail_ms")]
    pub ptt_tail_ms: u16,
}

/// Najdłuższe wyprzedzenie PTT (taki sam limit jak w oknie terminala CW).
pub const MAX_PTT_LEAD_MS: u16 = 500;
/// Najdłuższy ogon PTT (taki sam limit jak w oknie terminala CW).
pub const MAX_PTT_TAIL_MS: u16 = 2000;

/// Wartość z pliku konfiguracji jest ograniczana przy wczytaniu: ręcznie wpisane 65 535 ms
/// trzymałoby nadajnik na PTT ponad minutę (B-06).
fn deserialize_ptt_lead_ms<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Ok(u16::deserialize(d)?.min(MAX_PTT_LEAD_MS))
}

fn deserialize_ptt_tail_ms<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Ok(u16::deserialize(d)?.min(MAX_PTT_TAIL_MS))
}

impl Default for CwKeyerSettings {
    fn default() -> Self {
        Self {
            kind: CwKeyerKind::WinKeyer,
            port: String::new(),
            wpm: 24,
            sidetone_hz: 700,
            line_ptt: false,
            ptt_lead_ms: 50,
            ptt_tail_ms: 150,
        }
    }
}

/// Polecenie dla klucza.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwCommand {
    Send(String),
    /// Natychmiastowe przerwanie: bufor klucza jest czyszczony, klucz zwolniony.
    Abort,
    SetSpeed(u8),
}

/// Zdarzenie zgłaszane przez klucz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwEvent {
    /// Klucz gotowy; opis (np. wersja firmware WinKeyera).
    Ready(String),
    /// Nadano kolejne `n` znaków tekstu z [`CwCommand::Send`].
    Sent(usize),
    /// Bufor pusty, klucz zwolniony.
    Idle,
    Error(CwKeyerError),
    /// Zadanie klucza zakończyło się (po zamknięciu uchwytu albo błędzie połączenia).
    Closed,
}

/// Błąd klucza.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwKeyerError {
    /// Nie udało się otworzyć portu.
    Open { port: String, detail: String },
    /// WinKeyer nie odpowiedział na `Host Open`.
    NoAnswer,
    /// WinKeyer przestał odpowiadać w trakcie nadawania.
    Stalled,
    /// Błąd odczytu lub zapisu.
    Io(String),
    /// rigctld odrzucił polecenie (`RPRT <kod>`).
    Rejected(i32),
    /// Arbiter TX nie pozwolił nadać tekstu (inne radio nadaje, trwa żądanie albo stan TX
    /// jest nieznany).
    TxRefused(String),
    /// Brak połączonego radia wymaganego rodzaju jako aktywnego celu CAT.
    NoCatRig,
}

impl std::fmt::Display for CwKeyerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open { port, detail } => write!(f, "{port}: {detail}"),
            Self::NoAnswer => write!(f, "no answer to Host Open"),
            Self::Stalled => write!(f, "the keyer stopped answering"),
            Self::Io(detail) => write!(f, "{detail}"),
            Self::Rejected(code) => write!(f, "RPRT {code}"),
            Self::TxRefused(detail) => write!(f, "TX refused by the arbiter: {detail}"),
            Self::NoCatRig => write!(
                f,
                "no connected radio of this kind is the active CAT target"
            ),
        }
    }
}

impl std::error::Error for CwKeyerError {}

/// Uchwyt działającego klucza. Upuszczenie uchwytu zamyka klucz.
pub struct CwKeyerHandle {
    commands: mpsc::UnboundedSender<CwCommand>,
    events: std::sync::mpsc::Receiver<CwEvent>,
}

impl CwKeyerHandle {
    /// Wysyła polecenie; `false`, gdy zadanie klucza już się zakończyło.
    pub fn send(&self, command: CwCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Zdarzenia zebrane od ostatniego wywołania.
    pub fn drain_events(&self) -> Vec<CwEvent> {
        self.events.try_iter().collect()
    }

    /// Zamyka klucz przy wyjściu z programu: zamyka kanał poleceń (co przerywa każde
    /// opóźnienie nadawania) i czeka (najwyżej `timeout`) na [`CwEvent::Closed`], czyli na
    /// zwolnienie klucza i PTT przez zadanie. Zwraca `true`, gdy zamknięcie zostało
    /// potwierdzone.
    ///
    /// Funkcja blokuje bieżący wątek; nie wolno jej wołać z wątku roboczego tokio.
    pub fn shutdown(self, timeout: Duration) -> bool {
        let Self { commands, events } = self;
        drop(commands);
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match events.recv_timeout(left) {
                Ok(CwEvent::Closed) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return true;
                }
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return false,
            }
        }
    }
}

type EventSink = std::sync::mpsc::Sender<CwEvent>;

fn channels() -> (
    mpsc::UnboundedSender<CwCommand>,
    mpsc::UnboundedReceiver<CwCommand>,
    EventSink,
    std::sync::mpsc::Receiver<CwEvent>,
) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    (cmd_tx, cmd_rx, ev_tx, ev_rx)
}

// ---------------------------------------------------------------------------------------------
// Tekst → bajty WinKeyera ze śledzeniem znaków źródłowych
// ---------------------------------------------------------------------------------------------

/// Bajty dla WinKeyera wraz z liczbą znaków tekstu źródłowego, którą każdy z nich
/// „pokrywa”. Znaki odrzucone (bez odpowiednika w WinKeyerze) doliczają się do
/// następnego bajtu, a na końcu tekstu — do ostatniego. `leftover` to znaki, którym
/// nie odpowiada żaden bajt (tekst bez znaków do nadania).
fn encode_with_spans(text: &str) -> (Vec<(u8, usize)>, usize) {
    let mut out: Vec<(u8, usize)> = Vec::new();
    let mut pending = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        if c == '<'
            && let Some(rel_end) = text[idx..].find('>')
        {
            let token = &text[idx..=idx + rel_end];
            let encoded = WinkeyerProtocol::encode_text(token);
            if encoded.len() == 1 {
                let span = token.chars().count();
                for _ in 1..span {
                    chars.next();
                }
                out.push((encoded[0], pending + span));
                pending = 0;
                continue;
            }
        }
        let mut buf = [0u8; 4];
        let encoded = WinkeyerProtocol::encode_text(c.encode_utf8(&mut buf));
        match encoded.first() {
            Some(&b) => {
                out.push((b, pending + 1));
                pending = 0;
            }
            None => pending += 1,
        }
    }
    match out.last_mut() {
        Some(last) => {
            last.1 += pending;
            (out, 0)
        }
        None => (out, pending),
    }
}

// ---------------------------------------------------------------------------------------------
// WinKeyer
// ---------------------------------------------------------------------------------------------

/// Otwiera WinKeyera na porcie szeregowym (1200 Bd, 8N2) i uruchamia jego zadanie.
pub fn open_winkeyer(settings: &CwKeyerSettings) -> Result<CwKeyerHandle, CwKeyerError> {
    use tokio_serial::SerialPortBuilderExt;
    let stream = tokio_serial::new(&settings.port, 1200)
        .data_bits(tokio_serial::DataBits::Eight)
        .stop_bits(tokio_serial::StopBits::Two)
        .parity(tokio_serial::Parity::None)
        .flow_control(tokio_serial::FlowControl::None)
        .open_native_async()
        .map_err(|e| CwKeyerError::Open {
            port: settings.port.clone(),
            detail: e.to_string(),
        })?;
    Ok(spawn_winkeyer(stream, settings.clone()))
}

/// Uruchamia zadanie WinKeyera na dowolnym strumieniu (port szeregowy albo, w testach,
/// wirtualny port w pamięci).
pub fn spawn_winkeyer<S>(stream: S, settings: CwKeyerSettings) -> CwKeyerHandle
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (cmd_tx, cmd_rx, ev_tx, ev_rx) = channels();
    tokio::spawn(async move {
        if let Err(e) = run_winkeyer(stream, settings, cmd_rx, &ev_tx).await {
            let _ = ev_tx.send(CwEvent::Error(e));
        }
        let _ = ev_tx.send(CwEvent::Closed);
    });
    CwKeyerHandle {
        commands: cmd_tx,
        events: ev_rx,
    }
}

async fn write_all<S: AsyncWrite + Unpin>(
    stream: &mut S,
    bytes: &[u8],
) -> Result<(), CwKeyerError> {
    stream
        .write_all(bytes)
        .await
        .map_err(|e| CwKeyerError::Io(e.to_string()))?;
    stream
        .flush()
        .await
        .map_err(|e| CwKeyerError::Io(e.to_string()))
}

/// Odbiera numer wersji po Host Open i ustawia tryb, prędkość i sidetone.
async fn initialise_winkeyer<S>(
    stream: &mut S,
    settings: &CwKeyerSettings,
) -> Result<u8, CwKeyerError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut first = [0u8; 1];
    let version = match tokio::time::timeout(WINKEYER_OPEN_TIMEOUT, stream.read(&mut first)).await {
        Ok(Ok(1)) => first[0],
        Ok(Ok(_)) | Err(_) => return Err(CwKeyerError::NoAnswer),
        Ok(Err(e)) => return Err(CwKeyerError::Io(e.to_string())),
    };
    // Po Host Open WinKeyer (WK2 i WK3) pracuje w trybie zgodności WK1, więc sidetone
    // ustawia się z tabeli WK1/WK2.
    write_all(stream, &WinkeyerProtocol::set_mode_serial_echo()).await?;
    write_all(stream, &WinkeyerProtocol::set_speed(settings.wpm)).await?;
    write_all(
        stream,
        &WinkeyerProtocol::set_sidetone(settings.sidetone_hz, false),
    )
    .await?;
    write_all(
        stream,
        &WinkeyerProtocol::set_pin_config(settings.line_ptt, settings.sidetone_hz > 0),
    )
    .await?;
    write_all(
        stream,
        &WinkeyerProtocol::set_ptt_timing(settings.ptt_lead_ms, settings.ptt_tail_ms),
    )
    .await?;
    Ok(version)
}

async fn run_winkeyer<S>(
    mut stream: S,
    settings: CwKeyerSettings,
    mut commands: mpsc::UnboundedReceiver<CwCommand>,
    events: &EventSink,
) -> Result<(), CwKeyerError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Host Open: WinKeyer odsyła numer wersji firmware; dopiero potem przyjmuje polecenia.
    write_all(&mut stream, &WinkeyerProtocol::host_open()).await?;
    // Inicjalizacja, która się nie powiodła, kończy się Host Close: WinKeyer nie zostaje
    // w trybie hosta po odłączeniu programu (H-05).
    let version = match initialise_winkeyer(&mut stream, &settings).await {
        Ok(version) => version,
        Err(e) => {
            let _ = write_all(&mut stream, &WinkeyerProtocol::host_close()).await;
            return Err(e);
        }
    };
    let _ = events.send(CwEvent::Ready(format!("WinKeyer v{version}")));

    let mut queued: VecDeque<(u8, usize)> = VecDeque::new();
    let mut in_flight: VecDeque<usize> = VecDeque::new();
    let mut xoff = false;
    let mut busy = false;
    let mut buf = [0u8; 64];

    let result = loop {
        // Bajty do bufora WinKeyera, dopóki nie ma XOFF i jest miejsce.
        let mut chunk = Vec::new();
        while !xoff && in_flight.len() < WinkeyerProtocol::MAX_IN_FLIGHT {
            let Some((byte, span)) = queued.pop_front() else {
                break;
            };
            chunk.push(byte);
            in_flight.push_back(span);
        }
        if !chunk.is_empty()
            && let Err(e) = write_all(&mut stream, &chunk).await
        {
            break Err(e);
        }

        let waiting = !in_flight.is_empty();
        tokio::select! {
            command = commands.recv() => match command {
                Some(CwCommand::Send(text)) => {
                    let (bytes, leftover) = encode_with_spans(&text);
                    if leftover > 0 {
                        let _ = events.send(CwEvent::Sent(leftover));
                    }
                    queued.extend(bytes);
                }
                Some(CwCommand::Abort) => {
                    queued.clear();
                    in_flight.clear();
                    if let Err(e) = write_all(&mut stream, &WinkeyerProtocol::abort_buffer()).await {
                        break Err(e);
                    }
                    let _ = events.send(CwEvent::Idle);
                }
                Some(CwCommand::SetSpeed(wpm)) => {
                    if let Err(e) = write_all(&mut stream, &WinkeyerProtocol::set_speed(wpm)).await {
                        break Err(e);
                    }
                }
                None => break Ok(()),
            },
            read = tokio::time::timeout(WINKEYER_STALL_TIMEOUT, stream.read(&mut buf)) => match read {
                Ok(Ok(0)) => break Err(CwKeyerError::Io("port closed".to_string())),
                Ok(Ok(n)) => {
                    for &byte in &buf[..n] {
                        match WinkeyerProtocol::classify(byte) {
                            WinkeyerByte::Echo(_) => {
                                if let Some(span) = in_flight.pop_front() {
                                    let _ = events.send(CwEvent::Sent(span));
                                }
                            }
                            // Sesja pracuje w trybie zgodności WK1 (bez <00><0B> WK2 mode),
                            // gdzie bit 3 (0x08) to KEYDOWN, a nie bajt stanu przycisków.
                            WinkeyerByte::Status(status) if !status.is_pushbutton(false) => {
                                xoff = status.xoff();
                                let was_busy = busy;
                                busy = status.busy();
                                // Koniec nadawania: znaki bez echa (np. odstępy) też poszły.
                                if was_busy && !busy && queued.is_empty() {
                                    let rest: usize = in_flight.drain(..).sum();
                                    if rest > 0 {
                                        let _ = events.send(CwEvent::Sent(rest));
                                    }
                                    let _ = events.send(CwEvent::Idle);
                                }
                            }
                            WinkeyerByte::Status(_) | WinkeyerByte::SpeedPot(_) => {}
                        }
                    }
                }
                Ok(Err(e)) => break Err(CwKeyerError::Io(e.to_string())),
                Err(_) if waiting => break Err(CwKeyerError::Stalled),
                Err(_) => {}
            },
        }
    };

    // Zawsze: przerwij bufor i oddaj WinKeyera do trybu samodzielnego.
    let _ = write_all(&mut stream, &WinkeyerProtocol::abort_buffer()).await;
    let _ = write_all(&mut stream, &WinkeyerProtocol::host_close()).await;
    result
}

// ---------------------------------------------------------------------------------------------
// Kluczowanie linią DTR/RTS
// ---------------------------------------------------------------------------------------------

/// Linie portu szeregowego używane do kluczowania i PTT.
pub trait KeyLines: Send + 'static {
    fn set_key(&mut self, down: bool) -> std::io::Result<()>;
    fn set_ptt(&mut self, on: bool) -> std::io::Result<()>;
}

struct SerialKeyLines {
    port: tokio_serial::SerialStream,
    key_on_dtr: bool,
    line_ptt: bool,
}

impl KeyLines for SerialKeyLines {
    fn set_key(&mut self, down: bool) -> std::io::Result<()> {
        use tokio_serial::SerialPort;
        let result = if self.key_on_dtr {
            self.port.write_data_terminal_ready(down)
        } else {
            self.port.write_request_to_send(down)
        };
        result.map_err(std::io::Error::other)
    }

    fn set_ptt(&mut self, on: bool) -> std::io::Result<()> {
        use tokio_serial::SerialPort;
        if !self.line_ptt {
            return Ok(());
        }
        let result = if self.key_on_dtr {
            self.port.write_request_to_send(on)
        } else {
            self.port.write_data_terminal_ready(on)
        };
        result.map_err(std::io::Error::other)
    }
}

impl Drop for SerialKeyLines {
    /// Zadanie klucza może zostać anulowane bez dojścia do końcowego zwolnienia linii
    /// (np. przy zamykaniu runtime tokio). Upuszczenie linii zawsze zwalnia klucz i PTT.
    fn drop(&mut self) {
        use tokio_serial::SerialPort;
        let _ = self.port.write_data_terminal_ready(false);
        let _ = self.port.write_request_to_send(false);
    }
}

/// Otwiera port szeregowy do kluczowania linią DTR albo RTS.
pub fn open_serial_line(settings: &CwKeyerSettings) -> Result<CwKeyerHandle, CwKeyerError> {
    use tokio_serial::{SerialPort, SerialPortBuilderExt};
    let mut port = tokio_serial::new(&settings.port, 9600)
        .open_native_async()
        .map_err(|e| CwKeyerError::Open {
            port: settings.port.clone(),
            detail: e.to_string(),
        })?;
    // Port otwiera się z liniami w stanie zależnym od sterownika — najpierw je zwolnij.
    // Port, którego linii nie da się zwolnić, nie nadaje się do kluczowania (fail-closed).
    let released = port
        .write_data_terminal_ready(false)
        .and_then(|()| port.write_request_to_send(false));
    if let Err(e) = released {
        return Err(CwKeyerError::Open {
            port: settings.port.clone(),
            detail: e.to_string(),
        });
    }
    let lines = SerialKeyLines {
        port,
        key_on_dtr: settings.kind != CwKeyerKind::SerialRts,
        line_ptt: settings.line_ptt,
    };
    Ok(spawn_line_keyer(lines, settings.clone()))
}

/// Uruchamia kluczowanie dowolnymi liniami (port szeregowy albo, w testach, atrapa).
pub fn spawn_line_keyer<L: KeyLines>(lines: L, settings: CwKeyerSettings) -> CwKeyerHandle {
    let (cmd_tx, cmd_rx, ev_tx, ev_rx) = channels();
    tokio::spawn(async move {
        let _ = ev_tx.send(CwEvent::Ready(String::new()));
        if let Err(e) = run_line_keyer(lines, settings, cmd_rx, &ev_tx).await {
            let _ = ev_tx.send(CwEvent::Error(e));
        }
        let _ = ev_tx.send(CwEvent::Closed);
    });
    CwKeyerHandle {
        commands: cmd_tx,
        events: ev_rx,
    }
}

/// Znak (albo prosign) do zakluczowania razem z liczbą znaków źródłowych.
fn line_tokens(text: &str) -> VecDeque<(String, usize)> {
    let mut out = VecDeque::new();
    let mut chars = text.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        if c == '<'
            && let Some(rel_end) = text[idx..].find('>')
        {
            let token = &text[idx..=idx + rel_end];
            for _ in 1..token.chars().count() {
                chars.next();
            }
            out.push_back((token.to_string(), token.chars().count()));
            continue;
        }
        out.push_back((c.to_string(), 1));
    }
    out
}

async fn run_line_keyer<L: KeyLines>(
    mut lines: L,
    settings: CwKeyerSettings,
    mut commands: mpsc::UnboundedReceiver<CwCommand>,
    events: &EventSink,
) -> Result<(), CwKeyerError> {
    let io = |e: std::io::Error| CwKeyerError::Io(e.to_string());
    let tail = Duration::from_millis(settings.ptt_tail_ms.min(MAX_PTT_TAIL_MS).into());
    let mut keying = LineKeying {
        lead: Duration::from_millis(settings.ptt_lead_ms.min(MAX_PTT_LEAD_MS).into()),
        line_ptt: settings.line_ptt,
        wpm: settings.wpm,
        queue: VecDeque::new(),
        transmitting: false,
        previous_was_char: false,
    };

    let result: Result<(), CwKeyerError> = 'run: loop {
        if keying.queue.is_empty() {
            if keying.transmitting {
                // Ogon PTT; nowy tekst w tym czasie podtrzymuje nadawanie, Abort kończy je
                // natychmiast (bez ogona i bez ponownego odliczania).
                match pause_with_commands(tail, true, &mut commands, &mut keying).await {
                    PauseEnd::Elapsed => {
                        if let Err(e) = lines.set_ptt(false) {
                            break 'run Err(io(e));
                        }
                        keying.transmitting = false;
                        keying.previous_was_char = false;
                        let _ = events.send(CwEvent::Idle);
                    }
                    PauseEnd::NewText => {}
                    PauseEnd::Aborted => {
                        if let Err(e) = keying.abort(&mut lines, events) {
                            break 'run Err(io(e));
                        }
                    }
                    PauseEnd::Closed => break 'run Ok(()),
                }
                continue 'run;
            }
            match commands.recv().await {
                Some(command) => {
                    apply_line_command(command, &mut keying.queue, &mut keying.wpm, events);
                    continue 'run;
                }
                None => break 'run Ok(()),
            }
        }

        match keying
            .transmit_next(&mut lines, &mut commands, events)
            .await
        {
            Ok(PauseEnd::Elapsed | PauseEnd::NewText) => {}
            Ok(PauseEnd::Aborted) => {
                if let Err(e) = keying.abort(&mut lines, events) {
                    break 'run Err(io(e));
                }
            }
            Ok(PauseEnd::Closed) => break 'run Ok(()),
            Err(e) => break 'run Err(io(e)),
        }
    };

    // Zawsze zwolnij klucz i PTT.
    let _ = lines.set_key(false);
    let _ = lines.set_ptt(false);
    result
}

/// Stan kluczowania linią portu między kolejnymi znakami.
struct LineKeying {
    lead: Duration,
    line_ptt: bool,
    wpm: u8,
    queue: VecDeque<(String, usize)>,
    /// Trwa nadawanie (PTT linią albo sam klucz): po ostatnim znaku czekamy ogon PTT.
    transmitting: bool,
    previous_was_char: bool,
}

/// Jak skończyła się przerwa (wyprzedzenie, odstęp albo element znaku).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PauseEnd {
    /// Minął pełny czas.
    Elapsed,
    /// Do kolejki doszedł nowy tekst (tylko przy `wake_on_text`).
    NewText,
    /// Przyszło `Abort`: nadawanie trzeba przerwać natychmiast.
    Aborted,
    /// Uchwyt klucza został zamknięty.
    Closed,
}

/// Czeka `duration`, obsługując w tym czasie polecenia. Każde opóźnienie nadawania
/// (wyprzedzenie PTT, odstępy, elementy znaku, ogon) jest przerywane przez `Abort` (B-06).
async fn pause_with_commands(
    duration: Duration,
    wake_on_text: bool,
    commands: &mut mpsc::UnboundedReceiver<CwCommand>,
    keying: &mut LineKeying,
) -> PauseEnd {
    let pause = tokio::time::sleep(duration);
    tokio::pin!(pause);
    loop {
        tokio::select! {
            () = &mut pause => return PauseEnd::Elapsed,
            command = commands.recv() => match command {
                Some(CwCommand::Abort) => return PauseEnd::Aborted,
                Some(CwCommand::Send(text)) => {
                    keying.queue.extend(line_tokens(&text));
                    if wake_on_text {
                        return PauseEnd::NewText;
                    }
                }
                Some(CwCommand::SetSpeed(new)) => {
                    keying.wpm = new.clamp(morse::MIN_WPM, morse::MAX_WPM);
                }
                None => return PauseEnd::Closed,
            },
        }
    }
}

impl LineKeying {
    /// Przerwanie nadawania: klucz w górę, potem PTT, bez ogona (B-06).
    fn abort<L: KeyLines>(&mut self, lines: &mut L, events: &EventSink) -> std::io::Result<()> {
        self.queue.clear();
        self.transmitting = false;
        self.previous_was_char = false;
        lines.set_key(false)?;
        if self.line_ptt {
            lines.set_ptt(false)?;
        }
        let _ = events.send(CwEvent::Idle);
        Ok(())
    }

    /// Nadaje następny znak z kolejki (z wyprzedzeniem PTT przy pierwszym znaku).
    async fn transmit_next<L: KeyLines>(
        &mut self,
        lines: &mut L,
        commands: &mut mpsc::UnboundedReceiver<CwCommand>,
        events: &EventSink,
    ) -> std::io::Result<PauseEnd> {
        if !self.transmitting {
            self.transmitting = true;
            if self.line_ptt {
                lines.set_ptt(true)?;
                let end = pause_with_commands(self.lead, false, commands, self).await;
                if matches!(end, PauseEnd::Aborted | PauseEnd::Closed) {
                    return Ok(end);
                }
            }
        }

        let Some((token, span)) = self.queue.pop_front() else {
            return Ok(PauseEnd::Elapsed);
        };
        let steps = morse::keying_steps(&token);
        // Odstęp słów: 7 jednostek po znaku; między znakami 3. Znak bez kodu Morse'a jest
        // pomijany.
        let word_gap = steps.is_empty() && token.trim().is_empty() && self.previous_was_char;
        let gap_units: u32 = if word_gap {
            7
        } else if !steps.is_empty() && self.previous_was_char {
            3
        } else {
            0
        };
        if gap_units > 0 {
            let end =
                pause_with_commands(morse::unit(self.wpm) * gap_units, false, commands, self).await;
            if matches!(end, PauseEnd::Aborted | PauseEnd::Closed) {
                return Ok(end);
            }
        }
        if steps.is_empty() {
            if word_gap {
                self.previous_was_char = false;
            }
            let _ = events.send(CwEvent::Sent(span));
            return Ok(PauseEnd::Elapsed);
        }
        for step in steps {
            lines.set_key(step.key_down)?;
            let end =
                pause_with_commands(morse::unit(self.wpm) * step.units, false, commands, self)
                    .await;
            if matches!(end, PauseEnd::Aborted | PauseEnd::Closed) {
                return Ok(end);
            }
        }
        lines.set_key(false)?;
        self.previous_was_char = true;
        let _ = events.send(CwEvent::Sent(span));
        Ok(PauseEnd::Elapsed)
    }
}

fn apply_line_command(
    command: CwCommand,
    queue: &mut VecDeque<(String, usize)>,
    wpm: &mut u8,
    events: &EventSink,
) {
    match command {
        CwCommand::Send(text) => queue.extend(line_tokens(&text)),
        CwCommand::Abort => {
            queue.clear();
            let _ = events.send(CwEvent::Idle);
        }
        CwCommand::SetSpeed(new) => *wpm = new.clamp(morse::MIN_WPM, morse::MAX_WPM),
    }
}

// ---------------------------------------------------------------------------------------------
// rigctld (Hamlib) send_morse
// ---------------------------------------------------------------------------------------------

/// Tekst dla enkodera CW radia (rigctld `send_morse`, TCI `cw_macros`, SmartSDR `cwx`):
/// wielkie litery, tylko znaki z kodem Morse'a i pojedyncze spacje; prosigny są zapisywane
/// literami (`<SK>` → `SK`), bo żaden z tych protokołów nie zna nawiasów.
pub(crate) fn morse_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_uppercase();
        if c == ' ' || (morse::code(c).is_some() && c != ';') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Tekst dla TCI `cw_macros`: jak [`morse_text`], ale zachowuje znaczniki prosignów TCI (`|SK|`, `|AR|`, itd.).
pub fn tci_morse_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_uppercase();
        if c == '|' || c == ' ' || (morse::code(c).is_some() && c != ';') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Uruchamia klucz nadający przez rigctld pod adresem `host:port`.
pub fn spawn_hamlib(host: String, port: u16, wpm: u8) -> CwKeyerHandle {
    let (cmd_tx, mut cmd_rx, ev_tx, ev_rx) = channels();
    tokio::spawn(async move {
        let addr = format!("{host}:{port}");
        let send = |cmd: String| {
            let addr = addr.clone();
            async move {
                let reply = crate::cat::tcp::send_cmd_read_reply(&addr, &cmd, "rigctld")
                    .await
                    .map_err(|e| CwKeyerError::Io(e.to_string()))?;
                match reply.as_deref().and_then(rprt_code) {
                    Some(code) if code != 0 => Err(CwKeyerError::Rejected(code)),
                    _ => Ok(()),
                }
            }
        };
        let speed = send(format!("L KEYSPD {wpm}\n")).await;
        match speed {
            Ok(()) => {
                let _ = ev_tx.send(CwEvent::Ready(addr.clone()));
            }
            Err(e) => {
                let _ = ev_tx.send(CwEvent::Error(e));
                let _ = ev_tx.send(CwEvent::Closed);
                return;
            }
        }
        // rigctld potwierdza `b` po przyjęciu tekstu do bufora radia, a nie po jego nadaniu:
        // `Idle` (koniec nadawania) przychodzi dopiero po szacowanym czasie kluczowania.
        let mut wpm = wpm;
        let mut keying_until: Option<tokio::time::Instant> = None;
        loop {
            let command = tokio::select! {
                command = cmd_rx.recv() => match command {
                    Some(command) => command,
                    None => break,
                },
                () = sleep_until_some(keying_until) => {
                    keying_until = None;
                    let _ = ev_tx.send(CwEvent::Idle);
                    continue;
                }
            };
            let outcome = match command {
                CwCommand::Send(text) => {
                    let total = text.chars().count();
                    let morse = morse_text(&text);
                    let result = if morse.is_empty() {
                        Ok(())
                    } else {
                        send(format!("b {morse}\n")).await
                    };
                    if result.is_ok() {
                        let _ = ev_tx.send(CwEvent::Sent(total));
                        if !morse.is_empty() {
                            keying_until = Some(keying_end(keying_until, &morse, wpm));
                        } else if keying_until.is_none() {
                            let _ = ev_tx.send(CwEvent::Idle);
                        }
                    }
                    result
                }
                CwCommand::Abort => {
                    keying_until = None;
                    let result = send("\\stop_morse\n".to_string()).await;
                    let _ = ev_tx.send(CwEvent::Idle);
                    result
                }
                CwCommand::SetSpeed(new_wpm) => {
                    let result = send(format!("L KEYSPD {new_wpm}\n")).await;
                    if result.is_ok() {
                        wpm = new_wpm;
                    }
                    result
                }
            };
            if let Err(e) = outcome {
                let _ = ev_tx.send(CwEvent::Error(e));
            }
        }
        // Zamknięcie uchwytu przerywa nadawanie, które radio może jeszcze mieć w kolejce
        // `send_morse` (H-05). Odpowiedź nie zmienia wyniku zamknięcia.
        let _ = send("\\stop_morse\n".to_string()).await;
        let _ = ev_tx.send(CwEvent::Closed);
    });
    CwKeyerHandle {
        commands: cmd_tx,
        events: ev_rx,
    }
}

fn rprt_code(reply: &str) -> Option<i32> {
    reply.trim().strip_prefix("RPRT")?.trim().parse().ok()
}

/// Czeka do `deadline`; bez terminu nigdy się nie kończy.
async fn sleep_until_some(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Szacowany koniec kluczowania tekstu `morse` przekazanego radiu, które nadaje
/// z prędkością `wpm`. Radio (albo rigctld) potwierdza samo przyjęcie tekstu do bufora,
/// więc kolejny tekst zaczyna się dopiero po zakończeniu poprzedniego.
fn keying_end(
    keying_until: Option<tokio::time::Instant>,
    morse: &str,
    wpm: u8,
) -> tokio::time::Instant {
    let now = tokio::time::Instant::now();
    keying_until.map_or(now, |until| until.max(now))
        + crate::cat::morse::estimated_duration(morse, wpm)
}

// ---------------------------------------------------------------------------------------------
// Enkoder CW radia przez CAT (TCI `cw_macros`, SmartSDR `cwx`)
// ---------------------------------------------------------------------------------------------

/// Czas na przyjęcie jednego polecenia CW przez radio.
const CAT_CW_TIMEOUT: Duration = Duration::from_millis(1500);

/// Radio dla klucza `kind` nadającego przez CAT: aktywny cel TX (albo RX, gdy TX nie jest
/// ustawiony), zarejestrowany w hubie i skonfigurowany jako radio tego rodzaju (TCI dla
/// [`CwKeyerKind::Tci`], FlexRadio dla [`CwKeyerKind::FlexCwx`]). Inne radio nie dostaje
/// poleceń CW, nawet gdy jest aktywne.
pub fn cat_keyer_rig(
    station: Option<&CatStationConfig>,
    snapshot: &RigHubSnapshot,
    kind: CwKeyerKind,
) -> Option<RigId> {
    let target = snapshot
        .active_tx
        .as_ref()
        .or(snapshot.active_rx.as_ref())?;
    if !snapshot.rigs.contains_key(&target.rig_id) {
        return None;
    }
    let rig = station?
        .rigs
        .iter()
        .find(|rig| rig.enabled && rig.id == target.rig_id)?;
    let matching = matches!(
        (&rig.backend, kind),
        (RigBackendConfig::Tci(_), CwKeyerKind::Tci)
            | (RigBackendConfig::FlexRadio(_), CwKeyerKind::FlexCwx)
    );
    matching.then(|| target.rig_id.clone())
}

fn cat_cw_error(error: CatRuntimeError) -> CwKeyerError {
    match error {
        CatRuntimeError::Hub(RigHubError::TxArbiter(reason)) => {
            CwKeyerError::TxRefused(reason.to_string())
        }
        other => CwKeyerError::Io(other.to_string()),
    }
}

/// Polecenia z jednej porcji kolejki: przerwanie unieważnia tekst, który czekał przed nim
/// i nie trafił jeszcze do radia, więc `Abort` działa od razu, a nie po zaległych makrach.
/// Zmiany prędkości zostają.
fn pending_after_abort(batch: Vec<CwCommand>) -> Vec<CwCommand> {
    let Some(last_abort) = batch.iter().rposition(|c| *c == CwCommand::Abort) else {
        return batch;
    };
    batch
        .into_iter()
        .enumerate()
        .filter(|(index, command)| *index >= last_abort || !matches!(command, CwCommand::Send(_)))
        .map(|(_, command)| command)
        .collect()
}

/// Uruchamia klucz, który nadaje tekst enkoderem CW radia `rig_id` przez aktywne
/// połączenie CAT (TCI albo SmartSDR, zależnie od `kind`).
///
/// Każde polecenie idzie przez [`crate::cat::hub::RigHub`]: tekst (`SendCw`) przechodzi
/// tylko wtedy, gdy arbiter TX przyjąłby żądanie nadawania tego radia, a przerwanie
/// (`StopCw`) nigdy nie jest blokowane. Zamknięcie uchwytu zatrzymuje nadawanie w radiu.
pub fn spawn_cat_keyer(
    runtime: CatRuntime,
    rig_id: RigId,
    kind: CwKeyerKind,
    wpm: u8,
) -> CwKeyerHandle {
    let (cmd_tx, mut cmd_rx, ev_tx, ev_rx) = channels();
    tokio::spawn(async move {
        let label = match kind {
            CwKeyerKind::FlexCwx => "SmartSDR CWX",
            _ => "TCI cw_macros",
        };
        let send = |command: RigCommand| {
            let runtime = runtime.clone();
            let rig_id = rig_id.clone();
            async move {
                runtime
                    .execute_cmd_for_rig(rig_id, command, CAT_CW_TIMEOUT)
                    .await
                    .map_err(cat_cw_error)
            }
        };
        match send(RigCommand::SetCwSpeed(wpm)).await {
            Ok(()) => {
                let _ = ev_tx.send(CwEvent::Ready(format!("{label} · {rig_id}")));
            }
            Err(e) => {
                let _ = ev_tx.send(CwEvent::Error(e));
                let _ = ev_tx.send(CwEvent::Closed);
                return;
            }
        }
        // Radio potwierdza przyjęcie tekstu do bufora enkodera, a nie jego nadanie: `Idle`
        // (koniec nadawania) przychodzi dopiero po szacowanym czasie kluczowania.
        let mut wpm = wpm;
        let mut keying_until: Option<tokio::time::Instant> = None;
        loop {
            let first = tokio::select! {
                command = cmd_rx.recv() => match command {
                    Some(command) => command,
                    None => break,
                },
                () = sleep_until_some(keying_until) => {
                    keying_until = None;
                    let _ = ev_tx.send(CwEvent::Idle);
                    continue;
                }
            };
            let mut batch = vec![first];
            while let Ok(next) = cmd_rx.try_recv() {
                batch.push(next);
            }
            for command in pending_after_abort(batch) {
                let outcome = match command {
                    CwCommand::Send(text) => {
                        let total = text.chars().count();
                        let morse = match kind {
                            CwKeyerKind::Tci => tci_morse_text(&text),
                            _ => morse_text(&text),
                        };
                        let result = if morse.is_empty() {
                            Ok(())
                        } else {
                            send(RigCommand::SendCw(morse.clone())).await
                        };
                        if result.is_ok() {
                            let _ = ev_tx.send(CwEvent::Sent(total));
                            if !morse.is_empty() {
                                keying_until = Some(keying_end(keying_until, &morse, wpm));
                            } else if keying_until.is_none() {
                                let _ = ev_tx.send(CwEvent::Idle);
                            }
                        }
                        result
                    }
                    CwCommand::Abort => {
                        keying_until = None;
                        let result = send(RigCommand::StopCw).await;
                        let _ = ev_tx.send(CwEvent::Idle);
                        result
                    }
                    CwCommand::SetSpeed(new_wpm) => {
                        let result = send(RigCommand::SetCwSpeed(new_wpm)).await;
                        if result.is_ok() {
                            wpm = new_wpm;
                        }
                        result
                    }
                };
                if let Err(e) = outcome {
                    let _ = ev_tx.send(CwEvent::Error(e));
                }
            }
        }
        // Zamknięcie uchwytu przerywa tekst, który radio może jeszcze nadawać.
        let _ = send(RigCommand::StopCw).await;
        let _ = ev_tx.send(CwEvent::Closed);
    });
    CwKeyerHandle {
        commands: cmd_tx,
        events: ev_rx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::DuplexStream;

    /// Odbiór zdarzeń klucza po kolei (bez gubienia zdarzeń zebranych naraz).
    struct Events<'a> {
        handle: &'a CwKeyerHandle,
        pending: VecDeque<CwEvent>,
    }

    impl<'a> Events<'a> {
        fn new(handle: &'a CwKeyerHandle) -> Self {
            Self {
                handle,
                pending: VecDeque::new(),
            }
        }

        async fn next(&mut self) -> CwEvent {
            for _ in 0..20_000 {
                self.pending.extend(self.handle.drain_events());
                if let Some(event) = self.pending.pop_front() {
                    return event;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            panic!("no keyer event");
        }

        /// Zdarzenia aż do `until` włącznie.
        async fn until(&mut self, until: &CwEvent) -> Vec<CwEvent> {
            let mut seen = Vec::new();
            loop {
                let event = self.next().await;
                let done = event == *until;
                seen.push(event);
                if done {
                    return seen;
                }
            }
        }
    }

    async fn read_exact(device: &mut DuplexStream, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        device.read_exact(&mut buf).await.unwrap();
        buf
    }

    #[test]
    fn text_spans_cover_every_source_character() {
        let (bytes, leftover) = encode_with_spans("TU <SK>");
        assert_eq!(bytes, vec![(b'T', 1), (b'U', 1), (b' ', 1), (b'>', 4)]);
        assert_eq!(leftover, 0);
        // Znaki odrzucone doliczają się do następnego bajtu, a na końcu do ostatniego.
        let (bytes, _) = encode_with_spans("Ł5NN#");
        assert_eq!(bytes, vec![(b'5', 2), (b'N', 1), (b'N', 2)]);
        let (bytes, leftover) = encode_with_spans("ŁÓ");
        assert_eq!((bytes, leftover), (Vec::new(), 2));
    }

    #[tokio::test]
    async fn winkeyer_opens_sends_reports_echo_and_closes_cleanly() {
        let (host, mut device) = tokio::io::duplex(256);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);

        assert_eq!(
            read_exact(&mut device, 2).await,
            vec![0x00, 0x02],
            "Host Open"
        );
        device.write_all(&[31]).await.unwrap();
        // Tryb z echem, prędkość 24 WPM, sidetone 700 Hz (tabela WK1/WK2: n = 6),
        // PinConfig (Key Out 1 + sidetone, bez PTT = 0x06), PTT Lead/Tail (50/150 ms = 5/15).
        assert_eq!(
            read_exact(&mut device, 11).await,
            vec![0x0E, 0x04, 0x02, 24, 0x01, 6, 0x09, 0x06, 0x04, 5, 15]
        );
        assert_eq!(ev.next().await, CwEvent::Ready("WinKeyer v31".into()));

        assert!(handle.send(CwCommand::Send("CQ <SK>".to_string())));
        assert_eq!(read_exact(&mut device, 4).await, b"CQ >".to_vec());
        device
            .write_all(&[0xC4, b'C', b'Q', b'>', 0xC0])
            .await
            .unwrap();
        let events = ev.until(&CwEvent::Idle).await;
        assert_eq!(
            events,
            vec![
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Sent(4),
                CwEvent::Idle
            ],
            "the space has no echo and is accounted for when the keyer goes idle"
        );

        drop(ev);
        drop(handle);
        assert_eq!(
            read_exact(&mut device, 3).await,
            vec![0x0A, 0x00, 0x03],
            "Clear Buffer and Host Close on shutdown"
        );
    }

    #[tokio::test]
    async fn winkeyer_abort_clears_the_buffer_immediately() {
        let (host, mut device) = tokio::io::duplex(256);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        device.write_all(&[23]).await.unwrap();
        read_exact(&mut device, 11).await;
        ev.next().await;

        handle.send(CwCommand::Send("TEST".to_string()));
        assert_eq!(read_exact(&mut device, 4).await, b"TEST".to_vec());
        handle.send(CwCommand::Abort);
        assert_eq!(read_exact(&mut device, 1).await, vec![0x0A]);
        assert_eq!(ev.next().await, CwEvent::Idle);
    }

    #[tokio::test]
    async fn winkeyer_respects_xoff_and_the_in_flight_limit() {
        let (host, mut device) = tokio::io::duplex(1024);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        device.write_all(&[31]).await.unwrap();
        read_exact(&mut device, 11).await;
        ev.next().await;

        handle.send(CwCommand::Send("E".repeat(100)));
        let first = read_exact(&mut device, WinkeyerProtocol::MAX_IN_FLIGHT).await;
        assert_eq!(first.len(), WinkeyerProtocol::MAX_IN_FLIGHT);
        // Nic więcej, dopóki nic nie zostało nadane.
        let mut probe = [0u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(50), device.read(&mut probe))
                .await
                .is_err()
        );
        // XOFF, potem echo jednego znaku: wciąż wstrzymane.
        device.write_all(&[0xC5, b'E']).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), device.read(&mut probe))
                .await
                .is_err()
        );
        // Zdjęcie XOFF: host dosyła jeden bajt w miejsce nadanego.
        device.write_all(&[0xC4]).await.unwrap();
        assert_eq!(read_exact(&mut device, 1).await, b"E".to_vec());
    }

    #[tokio::test(start_paused = true)]
    async fn winkeyer_that_does_not_answer_is_reported() {
        let (host, mut device) = tokio::io::duplex(64);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        assert_eq!(ev.next().await, CwEvent::Error(CwKeyerError::NoAnswer));
        assert_eq!(ev.next().await, CwEvent::Closed);
    }

    /// Atrapa linii portu: zapisuje zmiany stanu z czasem od startu.
    #[derive(Clone, Default)]
    struct RecordingLines {
        log: Arc<Mutex<Vec<(Duration, &'static str, bool)>>>,
        start: Arc<Mutex<Option<tokio::time::Instant>>>,
    }

    impl RecordingLines {
        fn record(&self, line: &'static str, state: bool) {
            let now = tokio::time::Instant::now();
            let start = *self.start.lock().unwrap().get_or_insert(now);
            self.log.lock().unwrap().push((now - start, line, state));
        }
        fn entries(&self) -> Vec<(Duration, &'static str, bool)> {
            self.log.lock().unwrap().clone()
        }
    }

    impl KeyLines for RecordingLines {
        fn set_key(&mut self, down: bool) -> std::io::Result<()> {
            self.record("key", down);
            Ok(())
        }
        fn set_ptt(&mut self, on: bool) -> std::io::Result<()> {
            self.record("ptt", on);
            Ok(())
        }
    }

    fn key_downs(entries: &[(Duration, &'static str, bool)]) -> Vec<(u128, u128)> {
        let mut out = Vec::new();
        let mut down_at = None;
        for &(t, line, state) in entries {
            if line != "key" {
                continue;
            }
            match (state, down_at) {
                (true, None) => down_at = Some(t),
                (false, Some(d)) => {
                    out.push((d.as_millis(), t.saturating_sub(d).as_millis()));
                    down_at = None;
                }
                _ => {}
            }
        }
        out
    }

    #[tokio::test(start_paused = true)]
    async fn line_keying_uses_paris_timing_and_ptt_lead_and_tail() {
        let lines = RecordingLines::default();
        let settings = CwKeyerSettings {
            kind: CwKeyerKind::SerialDtr,
            wpm: 20, // kropka = 60 ms
            line_ptt: true,
            ptt_lead_ms: 50,
            ptt_tail_ms: 150,
            ..CwKeyerSettings::default()
        };
        let handle = spawn_line_keyer(lines.clone(), settings);
        let mut ev = Events::new(&handle);
        assert_eq!(ev.next().await, CwEvent::Ready(String::new()));
        handle.send(CwCommand::Send("A E".to_string()));
        let events = ev.until(&CwEvent::Idle).await;
        assert_eq!(
            events,
            vec![
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Idle
            ]
        );

        let entries = lines.entries();
        assert_eq!(entries.first(), Some(&(Duration::ZERO, "ptt", true)));
        // A = kropka (60) + przerwa (60) + kreska (180); po 7 jednostkach odstępu E.
        assert_eq!(key_downs(&entries), vec![(50, 60), (170, 180), (770, 60)]);
        let ptt_off = entries
            .iter()
            .find(|(_, line, state)| *line == "ptt" && !*state)
            .unwrap();
        assert_eq!(
            ptt_off.0.as_millis(),
            830 + 150,
            "PTT tail after the last element"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_releases_the_key_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(
            lines.clone(),
            CwKeyerSettings {
                kind: CwKeyerKind::SerialRts,
                wpm: 12,
                ..CwKeyerSettings::default()
            },
        );
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TTTTTTTT".to_string()));
        tokio::time::sleep(Duration::from_millis(150)).await;
        handle.send(CwCommand::Abort);
        let events = ev.until(&CwEvent::Idle).await;
        assert!(events.len() <= 2, "{events:?}");
        let entries = lines.entries();
        let (t, line, state) = *entries.last().unwrap();
        assert_eq!((line, state), ("key", false));
        assert!(t.as_millis() <= 200, "released {t:?} after start");
    }

    #[tokio::test(start_paused = true)]
    async fn closing_the_line_keyer_always_releases_key_and_ptt() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(
            lines.clone(),
            CwKeyerSettings {
                line_ptt: true,
                ..CwKeyerSettings::default()
            },
        );
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TEST".to_string()));
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(ev);
        drop(handle);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let entries = lines.entries();
        let last_key = entries.iter().rev().find(|e| e.1 == "key").unwrap();
        let last_ptt = entries.iter().rev().find(|e| e.1 == "ptt").unwrap();
        assert!(!last_key.2 && !last_ptt.2, "{entries:?}");
    }

    /// Line keying with a PTT line and a long tail, so that a delayed release is visible.
    fn line_ptt_settings(wpm: u8, lead_ms: u16) -> CwKeyerSettings {
        CwKeyerSettings {
            kind: CwKeyerKind::SerialDtr,
            wpm,
            line_ptt: true,
            ptt_lead_ms: lead_ms,
            ptt_tail_ms: 2000,
            ..CwKeyerSettings::default()
        }
    }

    fn last_state(entries: &[(Duration, &'static str, bool)], line: &str) -> (Duration, bool) {
        let entry = entries
            .iter()
            .rev()
            .find(|e| e.1 == line)
            .unwrap_or_else(|| panic!("no {line} entry in {entries:?}"));
        (entry.0, entry.2)
    }

    /// B-06: Abort while a character is keyed releases the key and the PTT line at once;
    /// the PTT tail applies only to a transmission that ended normally.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_while_keying_drops_ptt_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 50));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TTTTTTTT".to_string()));
        tokio::time::sleep(Duration::from_millis(150)).await;
        handle.send(CwCommand::Abort);
        ev.until(&CwEvent::Idle).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        let entries = lines.entries();
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on, "PTT must be released after Abort: {entries:?}");
        assert!(t.as_millis() <= 200, "PTT released {t:?} after start");
        assert!(!last_state(&entries, "key").1);
    }

    /// B-06: Abort during the PTT tail drops PTT at once, and a second Abort neither keys
    /// the line again nor extends the tail.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_during_ptt_tail_drops_ptt_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 50));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("E".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(1));
        tokio::time::sleep(Duration::from_millis(100)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_millis(10)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let entries = lines.entries();
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on, "{entries:?}");
        assert!(t.as_millis() <= 300, "PTT released {t:?} after start");
        let ptt_on_count = entries.iter().filter(|e| e.1 == "ptt" && e.2).count();
        assert_eq!(
            ptt_on_count, 1,
            "Abort must never key PTT again: {entries:?}"
        );
    }

    /// B-06: Abort during the PTT lead time keys nothing and drops PTT at once.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_during_ptt_lead_keys_nothing() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 500));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TEST".to_string()));
        tokio::time::sleep(Duration::from_millis(100)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let entries = lines.entries();
        assert!(
            key_downs(&entries).is_empty(),
            "nothing may be keyed after Abort: {entries:?}"
        );
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on && t.as_millis() <= 150, "{entries:?}");
    }

    /// B-06: Abort during the gap between words stops at once; the next word is never keyed.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_during_word_gap_keys_nothing_more() {
        let lines = RecordingLines::default();
        // 5 WPM: one unit is 240 ms, the word gap 1680 ms.
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(5, 0));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("E E".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(1));
        tokio::time::sleep(Duration::from_millis(200)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let entries = lines.entries();
        assert_eq!(key_downs(&entries).len(), 1, "{entries:?}");
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on && t.as_millis() <= 500, "{entries:?}");
    }

    /// B-06: wartości lead/tail z pliku konfiguracji są ograniczane przy wczytaniu.
    #[test]
    fn ptt_lead_and_tail_are_clamped_when_the_config_is_loaded() {
        let loaded: CwKeyerSettings =
            serde_json::from_str(r#"{"ptt_lead_ms":65000,"ptt_tail_ms":65535}"#).unwrap();
        assert_eq!(loaded.ptt_lead_ms, MAX_PTT_LEAD_MS);
        assert_eq!(loaded.ptt_tail_ms, MAX_PTT_TAIL_MS);
        let kept: CwKeyerSettings =
            serde_json::from_str(r#"{"ptt_lead_ms":40,"ptt_tail_ms":300}"#).unwrap();
        assert_eq!((kept.ptt_lead_ms, kept.ptt_tail_ms), (40, 300));
    }

    /// B-06: zamknięcie przy wyjściu przerywa nadawanie i czeka, aż linie są zwolnione.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_aborts_and_confirms_that_key_and_ptt_are_released() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 50));
        handle.send(CwCommand::Send("TEST TEST".to_string()));
        tokio::time::sleep(Duration::from_millis(120)).await;
        let confirmed =
            tokio::task::spawn_blocking(move || handle.shutdown(Duration::from_secs(2)))
                .await
                .unwrap();
        assert!(confirmed, "the keyer task must confirm shutdown");
        let entries = lines.entries();
        assert!(!last_state(&entries, "key").1, "{entries:?}");
        assert!(!last_state(&entries, "ptt").1, "{entries:?}");
    }

    async fn fake_rigctld(replies: Vec<&'static str>) -> (u16, Arc<Mutex<Vec<String>>>) {
        use tokio::io::AsyncBufReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for reply in replies {
                let (stream, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                tokio::io::BufReader::new(reader)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                log.lock().unwrap().push(line);
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (port, seen)
    }

    /// H-05: zamknięcie klucza rigctld przerywa nadawanie w radiu (`\stop_morse`).
    #[tokio::test]
    async fn hamlib_keyer_stops_morse_when_it_is_closed() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT 0\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 24);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        drop(ev);
        drop(handle);
        for _ in 0..100 {
            if seen.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 24\n", "\\stop_morse\n"]
        );
    }

    /// H-05: WinKeyer, który nie dokończył inicjalizacji, dostaje Host Close, żeby nie
    /// został w trybie hosta.
    #[tokio::test(start_paused = true)]
    async fn winkeyer_that_fails_to_initialise_gets_host_close() {
        let (host, mut device) = tokio::io::duplex(64);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        assert_eq!(read_exact(&mut device, 2).await, vec![0x00, 0x02]);
        assert_eq!(ev.next().await, CwEvent::Error(CwKeyerError::NoAnswer));
        let mut close = [0u8; 2];
        let read =
            tokio::time::timeout(Duration::from_secs(1), device.read_exact(&mut close)).await;
        assert!(
            matches!(read, Ok(Ok(_))),
            "Host Close expected after a failed initialisation, got {read:?}"
        );
        assert_eq!(close, [0x00, 0x03]);
    }

    // -----------------------------------------------------------------------------------------
    // F-06: enkoder CW radia przez CAT (TCI `cw_macros`, SmartSDR `cwx`) i arbiter TX
    // -----------------------------------------------------------------------------------------

    fn rig_config(id: &str, backend: RigBackendConfig) -> crate::cat::config::RigConfig {
        crate::cat::config::RigConfig {
            id: RigId::new(id).unwrap(),
            enabled: true,
            display_name: id.to_string(),
            backend,
            poll_interval_ms: 200,
            command_timeout_ms: 1500,
        }
    }

    fn snapshot_with(
        ids: &[&str],
        active_tx: Option<&str>,
        active_rx: Option<&str>,
    ) -> RigHubSnapshot {
        let target = |id: &str| crate::cat::routing::RigTarget::rig_only(RigId::new(id).unwrap());
        RigHubSnapshot {
            rigs: ids
                .iter()
                .map(|id| {
                    let rig_id = RigId::new(*id).unwrap();
                    (
                        rig_id.clone(),
                        crate::cat::service::RigServiceSnapshot::initial(
                            rig_id,
                            crate::cat::rig::RigCapabilities::ALL,
                        ),
                    )
                })
                .collect(),
            active_rx: active_rx.map(target),
            active_tx: active_tx.map(target),
            tx_state: crate::cat::tx_arbiter::TxArbiterState::Idle,
            shutting_down: false,
        }
    }

    #[test]
    fn cat_keyer_uses_only_the_active_radio_of_its_kind() {
        let mut station = CatStationConfig::default();
        station.rigs = vec![
            rig_config(
                "sdr",
                RigBackendConfig::Tci(crate::cat::config::TciConfig::default()),
            ),
            rig_config(
                "flex",
                RigBackendConfig::FlexRadio(crate::cat::config::FlexRadioConfig::default()),
            ),
            rig_config(
                "ft",
                RigBackendConfig::Hamlib(crate::cat::config::HamlibConfig::default()),
            ),
        ];
        let all = ["sdr", "flex", "ft"];
        let id = |s: &str| Some(RigId::new(s).unwrap());

        let tx_sdr = snapshot_with(&all, Some("sdr"), Some("ft"));
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_sdr, CwKeyerKind::Tci),
            id("sdr")
        );
        // Aktywny TX to radio TCI: klucz FlexCwx go nie użyje.
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_sdr, CwKeyerKind::FlexCwx),
            None
        );
        // Bez celu TX klucz bierze aktywny RX.
        let rx_flex = snapshot_with(&all, None, Some("flex"));
        assert_eq!(
            cat_keyer_rig(Some(&station), &rx_flex, CwKeyerKind::FlexCwx),
            id("flex")
        );
        // Radio Hamlib nie ma enkodera CW przez CAT.
        let tx_ft = snapshot_with(&all, Some("ft"), None);
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_ft, CwKeyerKind::Tci),
            None
        );
        // Brak celu, brak radia w hubie, brak konfiguracji albo radio wyłączone.
        assert_eq!(
            cat_keyer_rig(
                Some(&station),
                &snapshot_with(&all, None, None),
                CwKeyerKind::Tci
            ),
            None
        );
        let not_running = snapshot_with(&["flex"], Some("sdr"), None);
        assert_eq!(
            cat_keyer_rig(Some(&station), &not_running, CwKeyerKind::Tci),
            None
        );
        assert_eq!(cat_keyer_rig(None, &tx_sdr, CwKeyerKind::Tci), None);
        station.rigs[0].enabled = false;
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_sdr, CwKeyerKind::Tci),
            None
        );
    }

    #[test]
    fn abort_drops_text_queued_before_it_but_keeps_speed_changes() {
        let batch = vec![
            CwCommand::Send("CQ".into()),
            CwCommand::SetSpeed(30),
            CwCommand::Send("TEST".into()),
            CwCommand::Abort,
            CwCommand::Send("TU".into()),
        ];
        assert_eq!(
            pending_after_abort(batch),
            vec![
                CwCommand::SetSpeed(30),
                CwCommand::Abort,
                CwCommand::Send("TU".into())
            ]
        );
        let plain = vec![CwCommand::Send("CQ".into()), CwCommand::SetSpeed(20)];
        assert_eq!(pending_after_abort(plain.clone()), plain);
        assert!(CwKeyerKind::Tci.uses_cat_runtime() && !CwKeyerKind::Tci.needs_port());
        assert!(CwKeyerKind::FlexCwx.uses_cat_runtime() && !CwKeyerKind::Hamlib.needs_port());
        assert!(CwKeyerKind::WinKeyer.needs_port() && !CwKeyerKind::WinKeyer.uses_cat_runtime());
    }

    /// Serwer TCI zapisujący każdą ramkę tekstową od klienta (po `ready;`).
    async fn recording_tci_server() -> (u16, Arc<Mutex<Vec<String>>>) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let seen = frames.clone();
        tokio::spawn(async move {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                return;
            };
            let _ = ws.send(Message::Text("ready;".into())).await;
            while let Some(Ok(message)) = ws.next().await {
                if let Message::Text(text) = message {
                    seen.lock().unwrap().push(text.to_string());
                }
            }
        });
        (port, frames)
    }

    async fn wait_count(frames: &Arc<Mutex<Vec<String>>>, frame: &str, count: usize) -> bool {
        for _ in 0..300 {
            if frames
                .lock()
                .unwrap()
                .iter()
                .filter(|f| *f == frame)
                .count()
                >= count
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    async fn wait_ready(runtime: &CatRuntime, rig_id: &RigId) {
        for _ in 0..300 {
            let lifecycle = runtime
                .hub()
                .lock()
                .await
                .snapshot()
                .rigs
                .get(rig_id)
                .map(|rig| rig.lifecycle);
            if lifecycle == Some(crate::cat::service::RigServiceState::Ready) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the TCI session did not become ready");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tci_keyer_sends_speed_macros_and_stop_through_the_hub() {
        let (port, frames) = recording_tci_server().await;
        let rig_id = RigId::new("sdr-1").unwrap();
        let mut hub = crate::cat::hub::RigHub::new();
        let backend = crate::cat::tci::TciBackend::with_timeout(
            "127.0.0.1",
            port,
            Duration::from_millis(500),
        );
        let (service, mut handle) = crate::cat::service::RigService::spawn(
            rig_id.clone(),
            Box::new(backend),
            Duration::from_millis(50),
        );
        let worker = tokio::spawn(service.run());
        handle.attach_join_handle(worker);
        hub.register_rig(rig_id.clone(), handle).unwrap();
        hub.set_active_tx_target(crate::cat::routing::RigTarget::rig_only(rig_id.clone()))
            .unwrap();
        let runtime = CatRuntime::with_hub(hub);
        wait_ready(&runtime, &rig_id).await;

        let keyer = spawn_cat_keyer(runtime.clone(), rig_id.clone(), CwKeyerKind::Tci, 22);
        let mut events = Events::new(&keyer);
        assert_eq!(
            events.next().await,
            CwEvent::Ready("TCI cw_macros · sdr-1".to_string())
        );
        assert!(wait_count(&frames, "cw_macros_speed:22;", 1).await);

        // Tekst: wielkie litery, tylko znaki Morse'a; `,` zakodowany według TCI 1.6.
        assert!(keyer.send(CwCommand::Send("cq test, 5nn".into())));
        assert_eq!(
            events.until(&CwEvent::Idle).await,
            vec![CwEvent::Sent(12), CwEvent::Idle]
        );
        assert!(wait_count(&frames, "cw_macros:0,CQ TEST~ 5NN;", 1).await);

        assert!(keyer.send(CwCommand::SetSpeed(30)));
        assert!(wait_count(&frames, "cw_macros_speed:30;", 1).await);
        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_count(&frames, "cw_macros_stop;", 1).await);

        // Arbiter TX w stanie Unknown: tekst nie trafia do radia, przerwanie tak.
        runtime
            .hub()
            .lock()
            .await
            .tx_arbiter_mut_for_test()
            .set_unknown(
                None,
                crate::cat::tx_arbiter::TxUnknownReason::ManualResyncRequired,
            );
        assert!(keyer.send(CwCommand::Send("TEST".into())));
        match events.next().await {
            CwEvent::Error(CwKeyerError::TxRefused(_)) => {}
            other => panic!("expected TxRefused, got {other:?}"),
        }
        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_count(&frames, "cw_macros_stop;", 2).await);
        assert!(
            !frames
                .lock()
                .unwrap()
                .iter()
                .any(|f| f == "cw_macros:0,TEST;"),
            "text reached the radio while the TX state was unknown"
        );

        // Zamknięcie uchwytu zatrzymuje nadawanie w radiu.
        drop(events);
        drop(keyer);
        assert!(wait_count(&frames, "cw_macros_stop;", 3).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cat_keyer_text_waits_for_the_tx_arbiter_but_abort_never_does() {
        use crate::cat::test_support::{counting_station, wait_for_entry};
        let (runtime, rigs) = counting_station(&["rig-a", "rig-b"]).await;
        let (rig_a, log_a) = rigs[0].clone();
        let (rig_b, _) = rigs[1].clone();

        let keyer = spawn_cat_keyer(runtime.clone(), rig_a.clone(), CwKeyerKind::FlexCwx, 25);
        let mut events = Events::new(&keyer);
        assert_eq!(
            events.next().await,
            CwEvent::Ready("SmartSDR CWX · rig-a".to_string())
        );
        assert!(wait_for_entry(&log_a, "SetCwSpeed(25)").await);

        // Radio B nadaje: tekst dla A jest odrzucony i nie dociera do backendu A.
        runtime
            .request_tx_confirmed(rig_b.clone(), Duration::from_millis(1500))
            .await
            .expect("rig B on TX");
        assert!(keyer.send(CwCommand::Send("CQ TEST".into())));
        match events.next().await {
            CwEvent::Error(CwKeyerError::TxRefused(_)) => {}
            other => panic!("expected TxRefused, got {other:?}"),
        }
        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_for_entry(&log_a, "StopCw").await);
        assert!(
            !log_a
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.starts_with("SendCw")),
            "CW text reached rig A while rig B owned TX"
        );

        // Po zwolnieniu TX przez B tekst przechodzi.
        runtime
            .release_tx_confirmed(rig_b, Duration::from_millis(1500))
            .await
            .expect("rig B off TX");
        assert!(keyer.send(CwCommand::Send("cq test".into())));
        assert_eq!(
            events.until(&CwEvent::Idle).await,
            vec![CwEvent::Sent(7), CwEvent::Idle]
        );
        assert!(wait_for_entry(&log_a, "SendCw(\"CQ TEST\")").await);

        // Radio A samo jest właścicielem TX: jego tekst też przechodzi.
        runtime
            .request_tx_confirmed(rig_a.clone(), Duration::from_millis(1500))
            .await
            .expect("rig A on TX");
        assert!(keyer.send(CwCommand::Send("tu".into())));
        assert_eq!(
            events.until(&CwEvent::Idle).await,
            vec![CwEvent::Sent(2), CwEvent::Idle]
        );
        assert!(wait_for_entry(&log_a, "SendCw(\"TU\")").await);
        runtime
            .release_tx_confirmed(rig_a, Duration::from_millis(1500))
            .await
            .expect("rig A off TX");
    }

    #[test]
    fn hamlib_text_keeps_only_morse_characters() {
        assert_eq!(morse_text("cq  de sp6ina <SK>\t#%"), "CQ DE SP6INA SK");
    }

    #[tokio::test]
    async fn hamlib_keyer_sets_speed_sends_morse_and_reports_rejections() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT 0\n", "RPRT -11\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 24);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        handle.send(CwCommand::Send("cq test".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(7));
        assert_eq!(ev.next().await, CwEvent::Idle);
        handle.send(CwCommand::Send("tu".to_string()));
        assert_eq!(ev.next().await, CwEvent::Error(CwKeyerError::Rejected(-11)));
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 24\n", "b CQ TEST\n", "b TU\n"]
        );
    }

    /// Brak `Idle` przez `window`: klucz nie zgłasza końca nadawania.
    async fn no_idle_within(events: &mut Events<'_>, window: Duration) {
        let deadline = tokio::time::Instant::now() + window;
        while tokio::time::Instant::now() < deadline {
            events.pending.extend(events.handle.drain_events());
            assert!(
                !events.pending.contains(&CwEvent::Idle),
                "Idle reported while the radio is still keying: {:?}",
                events.pending
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn hamlib_keyer_reports_idle_only_after_the_text_is_keyed() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT 0\n", "RPRT 0\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 5);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));

        // "CQ" przy 5 WPM trwa kilka sekund; potwierdzenie `b` nie jest końcem nadawania.
        assert!(crate::cat::morse::estimated_duration("CQ", 5) > Duration::from_secs(4));
        handle.send(CwCommand::Send("cq".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(2));
        no_idle_within(&mut ev, Duration::from_millis(1500)).await;

        // Jawne przerwanie kończy nadawanie od razu.
        handle.send(CwCommand::Abort);
        assert_eq!(ev.next().await, CwEvent::Idle);
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 5\n", "b CQ\n", "\\stop_morse\n"]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cat_keyer_keeps_the_cw_lease_until_the_text_is_keyed() {
        use crate::cat::test_support::{counting_station, wait_for_entry};
        let (runtime, rigs) = counting_station(&["rig-a", "rig-b"]).await;
        let (rig_a, log_a) = rigs[0].clone();
        let (rig_b, log_b) = rigs[1].clone();

        let keyer = spawn_cat_keyer(runtime.clone(), rig_a.clone(), CwKeyerKind::FlexCwx, 5);
        let mut events = Events::new(&keyer);
        assert!(matches!(events.next().await, CwEvent::Ready(_)));
        assert!(wait_for_entry(&log_a, "SetCwSpeed(5)").await);

        assert!(keyer.send(CwCommand::Send("cq".into())));
        assert_eq!(events.next().await, CwEvent::Sent(2));
        assert!(wait_for_entry(&log_a, "SendCw(\"CQ\")").await);
        no_idle_within(&mut events, Duration::from_millis(1500)).await;

        // Radio A wciąż kluczuje: PTT radia B jest odrzucone.
        assert_eq!(
            runtime.hub().lock().await.tx_arbiter().cw_lease_rig(),
            Some(&rig_a)
        );
        assert!(
            runtime
                .request_tx_confirmed(rig_b.clone(), Duration::from_millis(500))
                .await
                .is_err()
        );
        assert!(!log_b.lock().unwrap().iter().any(|l| l == "SetPtt(true)"));

        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_for_entry(&log_a, "StopCw").await);
        assert_eq!(runtime.hub().lock().await.tx_arbiter().cw_lease_rig(), None);
    }
}
