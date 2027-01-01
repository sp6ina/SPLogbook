// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Asynchroniczny transport szeregowy dla protokołów radiowych (Rust 2024 / Tokio).
//!
//! Zapewnia strumieniowe buforowanie, precyzyjne limity rozmiaru ramki,
//! odporność na fragmentację, asynchroniczne timeouty oraz pełną testowalność
//! bez konieczności podłączania fizycznego sprzętu.

use std::collections::VecDeque;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::cat::backend::CatBackendKind;
use crate::cat::frame_log::{FrameDirection, FrameTap};
use crate::cat::rig::RigError;

/// Bity danych portu szeregowego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SerialDataBits {
    Five,
    Six,
    Seven,
    #[default]
    Eight,
}

impl From<SerialDataBits> for tokio_serial::DataBits {
    fn from(db: SerialDataBits) -> Self {
        match db {
            SerialDataBits::Five => Self::Five,
            SerialDataBits::Six => Self::Six,
            SerialDataBits::Seven => Self::Seven,
            SerialDataBits::Eight => Self::Eight,
        }
    }
}

/// Bity stopu portu szeregowego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SerialStopBits {
    #[default]
    One,
    Two,
}

impl From<SerialStopBits> for tokio_serial::StopBits {
    fn from(sb: SerialStopBits) -> Self {
        match sb {
            SerialStopBits::One => Self::One,
            SerialStopBits::Two => Self::Two,
        }
    }
}

/// Parzystość transmisji szeregowej.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SerialParity {
    #[default]
    None,
    Odd,
    Even,
}

impl From<SerialParity> for tokio_serial::Parity {
    fn from(p: SerialParity) -> Self {
        match p {
            SerialParity::None => Self::None,
            SerialParity::Odd => Self::Odd,
            SerialParity::Even => Self::Even,
        }
    }
}

/// Kontrola przepływu portu szeregowego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SerialFlowControl {
    #[default]
    None,
    Software,
    Hardware,
}

impl From<SerialFlowControl> for tokio_serial::FlowControl {
    fn from(fc: SerialFlowControl) -> Self {
        match fc {
            SerialFlowControl::None => Self::None,
            SerialFlowControl::Software => Self::Software,
            SerialFlowControl::Hardware => Self::Hardware,
        }
    }
}

/// Konfiguracja parametrów portu szeregowego.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialConfig {
    pub port_name: String,
    pub baud_rate: u32,
    pub data_bits: SerialDataBits,
    pub stop_bits: SerialStopBits,
    pub parity: SerialParity,
    pub flow_control: SerialFlowControl,
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    pub max_buffer_size: usize,
}

impl SerialConfig {
    pub fn new(port_name: impl Into<String>, baud_rate: u32) -> Self {
        Self {
            port_name: port_name.into(),
            baud_rate,
            data_bits: SerialDataBits::Eight,
            stop_bits: SerialStopBits::One,
            parity: SerialParity::None,
            flow_control: SerialFlowControl::None,
            connect_timeout: Duration::from_millis(2000),
            read_timeout: Duration::from_millis(600),
            write_timeout: Duration::from_millis(600),
            max_buffer_size: 4096,
        }
    }
}

/// Typowane błędy transportu szeregowego.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Connect { port: String, detail: String },
    Read { detail: String },
    Write { detail: String },
    Timeout { operation: &'static str },
    BufferOverflow { max: usize },
    Closed,
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect { port, detail } => {
                write!(f, "cannot open serial port '{port}': {detail}")
            }
            Self::Read { detail } => write!(f, "serial read error: {detail}"),
            Self::Write { detail } => write!(f, "serial write error: {detail}"),
            Self::Timeout { operation } => {
                write!(f, "serial operation '{operation}' timed out")
            }
            Self::BufferOverflow { max } => {
                write!(f, "serial buffer overflow (limit {max} bytes)")
            }
            Self::Closed => write!(f, "serial transport is closed"),
        }
    }
}

impl std::error::Error for TransportError {}

impl TransportError {
    pub fn to_rig_error(&self, backend: CatBackendKind, endpoint: &str) -> RigError {
        match self {
            Self::Connect { detail, .. } => RigError::Connect {
                endpoint: endpoint.to_string(),
                detail: detail.clone(),
            },
            Self::Timeout { operation } => RigError::Timeout {
                endpoint: endpoint.to_string(),
                operation,
            },
            Self::Read { detail } | Self::Write { detail } => RigError::Protocol {
                detail: format!("{backend:?} I/O failure: {detail}"),
            },
            Self::BufferOverflow { max } => RigError::Protocol {
                detail: format!("{backend:?} buffer overflow exceeding limit of {max} bytes"),
            },
            Self::Closed => RigError::NotConnected,
        }
    }
}

/// Limit odczytu, bez którego sesja może trwać (miernik, VFO, split) albo który sprawdza wynik
/// ustawienia. Krótszy niż limit całego cyklu odczytów (1500 ms).
pub(crate) const OPTIONAL_READ_TIMEOUT: Duration = Duration::from_millis(400);
/// Tyle razy czytamy ustawioną wartość, zanim uznamy, że radio jej nie przyjęło.
pub(crate) const READ_BACK_TRIES: u8 = 3;
/// Przerwa między odczytami sprawdzającymi.
pub(crate) const READ_BACK_PAUSE: Duration = Duration::from_millis(60);

/// Czy radio ustawiło żądaną częstotliwość. Część radiów pomija cyfrę pojedynczych Hz.
pub(crate) fn same_frequency(read: u64, wanted: u64) -> bool {
    read.abs_diff(wanted) < 10
}

/// Tyle cykli z samymi odmowami (`?;`) znaczy, że stan radia nie jest już świeży.
const REFUSED_CYCLES: u8 = 3;

/// Wynik jednego cyklu odczytów (`v1.6.0` 7A): radio, które milczy, nie jest „połączone ze
/// świeżym stanem”, ale pojedyncza odmowa niczego nie zrywa.
#[derive(Debug, Default)]
pub(crate) struct PollHealth {
    answered: bool,
    refusal: Option<RigError>,
    refused_cycles: u8,
}

impl PollHealth {
    pub(crate) fn start(&mut self) {
        self.answered = false;
        self.refusal = None;
    }

    /// Odczyt, bez którego nie ma świeżego stanu: brak odpowiedzi jest błędem cyklu.
    pub(crate) fn required<T>(
        &mut self,
        reply: Result<T, RigError>,
    ) -> Result<Option<T>, RigError> {
        self.note(reply, false)
    }

    /// Odczyt, którego radio może nie znać albo na który chwilowo nie odpowiada.
    pub(crate) fn optional<T>(
        &mut self,
        reply: Result<T, RigError>,
    ) -> Result<Option<T>, RigError> {
        self.note(reply, true)
    }

    fn note<T>(
        &mut self,
        reply: Result<T, RigError>,
        may_be_silent: bool,
    ) -> Result<Option<T>, RigError> {
        match reply {
            Ok(value) => {
                self.answered = true;
                Ok(Some(value))
            }
            Err(refused @ (RigError::Protocol { .. } | RigError::Rejected { .. })) => {
                self.refusal = Some(refused);
                Ok(None)
            }
            Err(silent @ RigError::Timeout { .. }) if may_be_silent => {
                log::debug!("CAT: an optional reading got no answer: {silent}");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Koniec cyklu. Kilka kolejnych cykli z samymi odmowami to błąd.
    pub(crate) fn finish(&mut self) -> Result<(), RigError> {
        match self.refusal.take() {
            Some(refusal) if !self.answered => {
                self.refused_cycles += 1;
                if self.refused_cycles >= REFUSED_CYCLES {
                    self.refused_cycles = 0;
                    return Err(refusal);
                }
            }
            _ => self.refused_cycles = 0,
        }
        Ok(())
    }
}

/// Tyle czekamy na odpowiedź, na którą nikt już nie czeka. Później uznajemy ją za straconą.
const LATE_REPLY_LIFETIME: Duration = Duration::from_secs(2);
/// Tyle czekamy na własną odpowiedź po pominięciu spóźnionej, zanim zapytamy jeszcze raz.
const REPEAT_QUERY_AFTER: Duration = Duration::from_millis(300);

/// Rachunek odpowiedzi w protokołach bez numerów poleceń (`v1.6.0` 5A, `3.1`).
///
/// Radio odpowiada po kolei. Pytanie przerwane przez `PTT OFF` (albo po limicie czasu) zostaje
/// tu jako porzucone, więc jego spóźniona odpowiedź nie jest brana za odpowiedź na następne
/// pytanie o to samo. Zgubiona odpowiedź nie przesuwa rachunku na zawsze: porzucone pytanie
/// wygasa po [`LATE_REPLY_LIFETIME`], a odpowiedź na nowsze pytanie kasuje wszystkie starsze.
#[derive(Debug, Default)]
pub struct ReplyLedger {
    /// Pytanie, na które właśnie czekamy.
    open: Option<String>,
    abandoned: Vec<(String, tokio::time::Instant)>,
    /// Kiedy zapytać jeszcze raz: własną odpowiedź mogliśmy wziąć za spóźnioną.
    repeat_at: Option<tokio::time::Instant>,
}

impl ReplyLedger {
    /// Zaczyna pytanie, na które odpowiedź ma przedrostek `prefix`. Poprzednie bez odpowiedzi
    /// zostaje porzucone.
    fn ask(&mut self, prefix: &str) {
        self.abandon();
        self.open = Some(prefix.to_string());
    }

    /// Nikt już nie czeka na odpowiedź na bieżące pytanie: następna ramka to polecenie.
    fn abandon(&mut self) {
        if let Some(previous) = self.open.take() {
            let until = tokio::time::Instant::now() + LATE_REPLY_LIFETIME;
            self.abandoned.push((previous, until));
        }
        self.repeat_at = None;
    }

    /// Rozlicza odebraną ramkę. `true`: to odpowiedź na porzucone pytanie, trzeba ją pominąć.
    /// `answers` mówi, czy ramka odpowiada na pytanie o podanym przedrostku.
    pub fn is_late(&mut self, answers: impl Fn(&str) -> bool) -> bool {
        let now = tokio::time::Instant::now();
        self.abandoned.retain(|(_, until)| *until > now);
        if let Some(index) = self
            .abandoned
            .iter()
            .position(|(prefix, _)| answers(prefix))
        {
            self.abandoned.drain(..=index);
            if self.open.as_deref().is_some_and(&answers) {
                self.repeat_at = Some(now + REPEAT_QUERY_AFTER);
            }
            return true;
        }
        if self.open.as_deref().is_some_and(&answers) {
            self.abandoned.clear();
            self.open = None;
            self.repeat_at = None;
        }
        false
    }

    /// Radio odmówiło (`?;`): odpowiedź na najstarsze pytanie bez odpowiedzi. `true`, gdy
    /// dotyczyła pytania porzuconego.
    pub fn refusal_is_late(&mut self) -> bool {
        let now = tokio::time::Instant::now();
        self.abandoned.retain(|(_, until)| *until > now);
        if self.abandoned.is_empty() {
            self.open = None;
            return false;
        }
        self.abandoned.remove(0);
        if self.open.is_some() {
            self.repeat_at = Some(now + REPEAT_QUERY_AFTER);
        }
        true
    }

    /// Chwila, w której trzeba powtórzyć odczyt; `None`, gdy nie trzeba.
    pub fn repeat_at(&self) -> Option<tokio::time::Instant> {
        self.repeat_at
    }

    /// Czy właśnie trzeba powtórzyć odczyt (najwyżej raz po każdej pominiętej odpowiedzi).
    pub fn take_repeat(&mut self) -> bool {
        let due = self
            .repeat_at
            .is_some_and(|at| at <= tokio::time::Instant::now());
        if due {
            self.repeat_at = None;
        }
        due
    }
}

/// Ile ostatnich ramek programu może czekać na swoje echo.
const WRITTEN_FRAMES: usize = 32;

/// Asynchroniczny transport ramkowy buforujący dane ze strumienia we/wy.
pub struct AsyncFramedTransport<IO> {
    stream: IO,
    /// Reszta ramki, której zapis przerwano: następny zapis zaczyna się od niej, więc na łączu
    /// nigdy nie ma sklejonych ani uciętych poleceń (`v1.6.0` 5A, `3.1`).
    unsent: Vec<u8>,
    /// Czy choć jeden bajt z `unsent` już wyszedł. Ramka, której nie zaczęto wysyłać, przepada.
    unsent_started: bool,
    /// Czy `unsent` to nowe pytanie: gdy przepadnie, nie będzie na nie odpowiedzi.
    unsent_is_question: bool,
    /// Pytania bez odpowiedzi w protokołach tekstowych.
    pub replies: ReplyLedger,
    /// Ramki programu w protokołach tekstowych, które łącze może jeszcze oddać; `true`: pytanie.
    written: VecDeque<(Vec<u8>, bool)>,
    /// Łącze oddaje programowi to, co wysłał.
    echoes: bool,
    buffer: Vec<u8>,
    max_buffer_size: usize,
    read_timeout: Duration,
    write_timeout: Duration,
    closed: bool,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9); `None` = brak rejestracji.
    frame_tap: Option<FrameTap>,
}

impl<IO> AsyncFramedTransport<IO>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send,
{
    /// Tworzy transport z istniejącego strumienia asynchronicznego.
    pub fn from_stream(
        stream: IO,
        max_buffer_size: usize,
        read_timeout: Duration,
        write_timeout: Duration,
    ) -> Self {
        Self {
            stream,
            unsent: Vec::new(),
            unsent_started: false,
            unsent_is_question: false,
            replies: ReplyLedger::default(),
            written: VecDeque::new(),
            echoes: false,
            buffer: Vec::with_capacity(1024.min(max_buffer_size)),
            max_buffer_size,
            read_timeout,
            write_timeout,
            closed: false,
            frame_tap: None,
        }
    }

    /// Ten sam transport z rejestracją ramek (TX przy zapisie, RX przy zdjęciu ramki
    /// z bufora przez kodek w [`Self::consume`]).
    #[must_use]
    pub fn with_frame_tap(mut self, tap: Option<FrameTap>) -> Self {
        self.frame_tap = tap;
        self
    }

    /// Ustawia (lub zdejmuje) rejestrację ramek w działającym transporcie.
    pub fn set_frame_tap(&mut self, tap: Option<FrameTap>) {
        self.frame_tap = tap;
    }

    /// Sprawdza, czy połączenie jest otwarte.
    pub fn is_connected(&self) -> bool {
        !self.closed
    }

    /// Bieżąca zawartość bufora odbiorczego.
    pub fn buffer(&self) -> &[u8] {
        &self.buffer
    }

    /// Usuwa `amount` przetworzonych bajtów z początku bufora.
    pub fn consume(&mut self, amount: usize) {
        let count = amount.min(self.buffer.len());
        if let Some(tap) = &self.frame_tap {
            tap.record(FrameDirection::Rx, &self.buffer[..count]);
        }
        self.buffer.drain(..count);
    }

    /// Jak [`Self::consume`], ale do diagnostyki trafia `placeholder` zamiast treści.
    pub fn consume_redacted(&mut self, amount: usize, placeholder: &str) {
        let count = amount.min(self.buffer.len());
        if let Some(tap) = &self.frame_tap {
            tap.record_redacted(FrameDirection::Rx, count, placeholder);
        }
        self.buffer.drain(..count);
    }

    /// Czyści bufor odbiorczy.
    pub fn clear_buffer(&mut self) {
        self.buffer.clear();
    }

    /// Wysyła pytanie, na które odpowiedź ma przedrostek `prefix`.
    pub async fn write_question(
        &mut self,
        prefix: &str,
        data: &[u8],
    ) -> Result<(), TransportError> {
        self.drop_unstarted_frame();
        self.replies.ask(prefix);
        self.unsent_is_question = self.unsent.is_empty();
        self.write_all(data).await
    }

    /// Wysyła polecenie, na które nie ma odpowiedzi o znanym przedrostku. Odpowiedź na
    /// poprzednie pytanie, jeżeli jeszcze przyjdzie, jest spóźniona.
    pub async fn write_command(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.drop_unstarted_frame();
        self.replies.abandon();
        self.write_all(data).await
    }

    /// Czy odebrana ramka to własna ramka programu, oddana przez łącze (konwerter, izolator,
    /// serwer portu). Yaesu odpowiada na odczyt PTT tym samym `TX0;`, które wyłącza nadawanie,
    /// więc rozstrzyga łącze: radio nigdy nie wysyła samego pytania, a echo tak. `frame` to bajty
    /// z łącza: TS-990S w sieci używa UTF-16.
    pub fn is_own_echo(&mut self, frame: &[u8]) -> bool {
        let found = self
            .written
            .iter()
            .position(|(written, _)| written == frame);
        let Some(at) = found else {
            return false;
        };
        self.echoes |= self.written[at].1;
        if self.echoes {
            self.written.drain(..=at);
        }
        self.echoes
    }

    fn remember_written(&mut self, data: &[u8]) {
        // W UTF-16LE po każdym znaku ASCII, także po średniku, jest bajt zerowy.
        let end: &[u8] = if data.get(1) == Some(&0) {
            b";\0"
        } else {
            b";"
        };
        let mut rest = data;
        while !rest.is_empty() {
            let size = (rest.windows(end.len()).position(|bytes| bytes == end))
                .map_or(rest.len(), |at| at + end.len());
            let (frame, next) = rest.split_at(size);
            rest = next;
            let name = frame.strip_suffix(end).unwrap_or(frame);
            let question = self.replies.open.as_deref();
            let question = question
                .is_some_and(|prefix| name.iter().filter(|byte| **byte != 0).eq(prefix.as_bytes()));
            if self.written.len() == WRITTEN_FRAMES {
                self.written.pop_front();
            }
            self.written.push_back((frame.to_vec(), question));
        }
    }

    /// Porzuca przerwaną ramkę, z której nie wyszedł ani jeden bajt. `true`, gdy taka była.
    pub(crate) fn discard_unstarted(&mut self) -> bool {
        let unstarted = !self.unsent_started && !self.unsent.is_empty();
        self.drop_unstarted_frame();
        unstarted
    }

    fn drop_unstarted_frame(&mut self) {
        if !self.unsent_started && !self.unsent.is_empty() {
            self.unsent.clear();
            if self.unsent_is_question {
                self.replies.open = None;
            }
        }
        self.unsent_is_question = false;
    }

    /// Asynchronicznie zapisuje całość bufora danych z limitem czasu.
    ///
    /// Bezpieczne do przerwania: zaczęta ramka zostanie dokończona przed następną, a ramka,
    /// z której nie wyszedł ani jeden bajt, nie zostanie wysłana wcale.
    pub async fn write_all(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if let Some(tap) = &self.frame_tap {
            tap.record(FrameDirection::Tx, data);
        }
        self.remember_written(data);
        self.write_untapped(data).await
    }

    /// Zapis ramki z danymi poufnymi (logowanie KNS): w buforze diagnostyki zamiast bajtów
    /// ląduje wyłącznie `placeholder` (O7).
    pub async fn write_all_redacted(
        &mut self,
        data: &[u8],
        placeholder: &str,
    ) -> Result<(), TransportError> {
        if let Some(tap) = &self.frame_tap {
            tap.record_redacted(FrameDirection::Tx, data.len(), placeholder);
        }
        self.write_untapped(data).await
    }

    async fn write_untapped(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }

        if !self.unsent_started {
            let question = self.unsent_is_question && self.unsent.is_empty();
            self.drop_unstarted_frame();
            self.unsent_is_question = question;
        }
        self.unsent.extend_from_slice(data);
        match tokio::time::timeout(self.write_timeout, self.write_unsent()).await {
            Ok(Ok(())) => {
                let flush_future = self.stream.flush();
                match tokio::time::timeout(self.write_timeout, flush_future).await {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(e)) => Err(TransportError::Write {
                        detail: e.to_string(),
                    }),
                    Err(_) => Err(TransportError::Timeout { operation: "flush" }),
                }
            }
            Ok(Err(e)) => Err(TransportError::Write {
                detail: e.to_string(),
            }),
            Err(_) => Err(TransportError::Timeout { operation: "write" }),
        }
    }

    /// Wysyła [`Self::unsent`]. Postęp jest zapisywany po każdym kawałku.
    async fn write_unsent(&mut self) -> std::io::Result<()> {
        while !self.unsent.is_empty() {
            let written = self.stream.write(&self.unsent).await?;
            if written == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            self.unsent.drain(..written);
            self.unsent_started = !self.unsent.is_empty();
        }
        Ok(())
    }

    /// Asynchronicznie odczytuje kolejny fragment danych ze strumienia do bufora.
    pub async fn read_chunk(&mut self) -> Result<usize, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }

        if self.buffer.len() >= self.max_buffer_size {
            return Err(TransportError::BufferOverflow {
                max: self.max_buffer_size,
            });
        }

        let mut temp = [0u8; 1024];
        let read_future = self.stream.read(&mut temp);
        match tokio::time::timeout(self.read_timeout, read_future).await {
            Ok(Ok(0)) => {
                self.closed = true;
                Err(TransportError::Closed)
            }
            Ok(Ok(n)) => {
                if self.buffer.len().saturating_add(n) > self.max_buffer_size {
                    return Err(TransportError::BufferOverflow {
                        max: self.max_buffer_size,
                    });
                }
                self.buffer.extend_from_slice(&temp[..n]);
                Ok(n)
            }
            Ok(Err(e)) => Err(TransportError::Read {
                detail: e.to_string(),
            }),
            Err(_) => Err(TransportError::Timeout { operation: "read" }),
        }
    }

    /// Bezpiecznie zamyka połączenie (idempotentne).
    pub async fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            let _ = tokio::time::timeout(self.write_timeout, self.stream.shutdown()).await;
        }
        self.buffer.clear();
    }
}

/// Otwiera asynchroniczny strumień portu szeregowego.
pub fn open_serial_stream(
    config: &SerialConfig,
) -> Result<tokio_serial::SerialStream, TransportError> {
    use tokio_serial::SerialPortBuilderExt;

    let builder = tokio_serial::new(&config.port_name, config.baud_rate)
        .data_bits(config.data_bits.into())
        .stop_bits(config.stop_bits.into())
        .parity(config.parity.into())
        .flow_control(config.flow_control.into())
        .timeout(config.read_timeout);

    builder
        .open_native_async()
        .map_err(|e| TransportError::Connect {
            port: config.port_name.clone(),
            detail: e.to_string(),
        })
}

/// Otwiera fizyczny port szeregowy za pomocą biblioteki `tokio-serial`.
pub fn open_serial_port(
    config: &SerialConfig,
) -> Result<AsyncFramedTransport<tokio_serial::SerialStream>, TransportError> {
    let stream = open_serial_stream(config)?;

    Ok(AsyncFramedTransport::from_stream(
        stream,
        config.max_buffer_size,
        config.read_timeout,
        config.write_timeout,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn transport_write_and_read_roundtrip() {
        let (client_io, mut server_io) = duplex(256);
        let mut transport = AsyncFramedTransport::from_stream(
            client_io,
            1024,
            Duration::from_millis(200),
            Duration::from_millis(200),
        );

        assert!(transport.is_connected());
        transport.write_all(b"PING").await.expect("write failed");

        let mut server_buf = [0u8; 4];
        server_io
            .read_exact(&mut server_buf)
            .await
            .expect("server read failed");
        assert_eq!(&server_buf, b"PING");

        server_io
            .write_all(b"PONG")
            .await
            .expect("server write failed");
        let n = transport.read_chunk().await.expect("transport read failed");
        assert_eq!(n, 4);
        assert_eq!(transport.buffer(), b"PONG");

        transport.consume(2);
        assert_eq!(transport.buffer(), b"NG");
        transport.consume(10);
        assert_eq!(transport.buffer(), b"");
    }

    #[tokio::test]
    async fn transport_enforces_buffer_overflow_limit() {
        let (client_io, mut server_io) = duplex(256);
        let mut transport = AsyncFramedTransport::from_stream(
            client_io,
            8, // Maksymalnie 8 bajtów
            Duration::from_millis(200),
            Duration::from_millis(200),
        );

        server_io
            .write_all(b"123456789")
            .await
            .expect("server write failed");
        let res = transport.read_chunk().await;
        assert!(matches!(
            res,
            Err(TransportError::BufferOverflow { max: 8 })
        ));
    }

    #[tokio::test]
    async fn transport_handles_read_timeout() {
        let (client_io, _server_io) = duplex(256);
        let mut transport = AsyncFramedTransport::from_stream(
            client_io,
            1024,
            Duration::from_millis(50),
            Duration::from_millis(50),
        );

        let res = transport.read_chunk().await;
        assert_eq!(res, Err(TransportError::Timeout { operation: "read" }));
    }

    #[tokio::test]
    async fn transport_detects_clean_stream_closure() {
        let (client_io, server_io) = duplex(256);
        let mut transport = AsyncFramedTransport::from_stream(
            client_io,
            1024,
            Duration::from_millis(200),
            Duration::from_millis(200),
        );

        drop(server_io); // Zamknięcie po stronie serwera
        let res = transport.read_chunk().await;
        assert_eq!(res, Err(TransportError::Closed));
        assert!(!transport.is_connected());
    }

    #[tokio::test]
    async fn transport_close_is_idempotent() {
        let (client_io, _server_io) = duplex(256);
        let mut transport = AsyncFramedTransport::from_stream(
            client_io,
            1024,
            Duration::from_millis(200),
            Duration::from_millis(200),
        );

        transport.close().await;
        assert!(!transport.is_connected());
        transport.close().await; // Powtórne zamknięcie nie powinno panikować
        assert!(!transport.is_connected());
    }
}
