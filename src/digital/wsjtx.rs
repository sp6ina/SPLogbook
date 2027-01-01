// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dwukierunkowa współpraca z WSJT-X / JTDX przez protokół UDP (`NetworkMessage.hpp`).
//!
//! Program odbiera stan, dekody i zalogowane QSO, a odsyła polecenia Reply (odpowiedź na
//! CQ jak dwuklik w oknie Band Activity) i HighlightCallsign (kolorowanie znaków).

use crate::core::adif::AdifEngine;
use crate::core::own_station::own_call;
use crate::core::qso::{QsoRecord, station_mode};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

use super::qso_source::OwnAddresses;
use super::wsjtx_queue::{CommandReceiver, InboxError, InboxSender};

const WSJTX_MAGIC: u32 = 0xadbc_cbda;
/// Schemat 2 (Qt 5.2) rozumie każda wersja WSJT-X od 1.5 oraz JTDX.
const WSJTX_SCHEMA: u32 = 2;
/// Najdłuższy akceptowany napis w pakiecie — ochrona przed zniekształconą ramką UDP.
const MAX_STRING_LEN: usize = 4096;
/// Domyślny port serwera UDP w WSJT-X (Settings → Reporting → UDP Server).
pub const DEFAULT_WSJTX_PORT: u16 = 2237;

fn read_u8(rdr: &mut Cursor<&[u8]>) -> Option<u8> {
    let mut buf = [0u8; 1];
    rdr.read_exact(&mut buf).ok()?;
    Some(buf[0])
}

fn read_bool(rdr: &mut Cursor<&[u8]>) -> Option<bool> {
    read_u8(rdr).map(|b| b != 0)
}

fn read_u32_be(rdr: &mut Cursor<&[u8]>) -> Option<u32> {
    let mut buf = [0u8; 4];
    rdr.read_exact(&mut buf).ok()?;
    Some(u32::from_be_bytes(buf))
}

fn read_i32_be(rdr: &mut Cursor<&[u8]>) -> Option<i32> {
    let mut buf = [0u8; 4];
    rdr.read_exact(&mut buf).ok()?;
    Some(i32::from_be_bytes(buf))
}

fn read_u64_be(rdr: &mut Cursor<&[u8]>) -> Option<u64> {
    let mut buf = [0u8; 8];
    rdr.read_exact(&mut buf).ok()?;
    Some(u64::from_be_bytes(buf))
}

fn read_i64_be(rdr: &mut Cursor<&[u8]>) -> Option<i64> {
    let mut buf = [0u8; 8];
    rdr.read_exact(&mut buf).ok()?;
    Some(i64::from_be_bytes(buf))
}

fn read_f64_be(rdr: &mut Cursor<&[u8]>) -> Option<f64> {
    read_u64_be(rdr).map(f64::from_bits)
}

/// Błąd odczytu napisu Qt z pakietu UDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QtStringError {
    /// Pakiet kończy się przed końcem napisu (kursor przechodzi na koniec pakietu).
    Truncated,
    /// Napis dłuższy niż [`MAX_STRING_LEN`]; kursor przechodzi za jego bajty.
    TooLong,
    /// Bajty napisu nie są poprawnym UTF-8 (kursor jest już za nimi).
    InvalidUtf8,
}

/// Napis UTF-8 w formacie Qt: długość `quint32` i bajty; `0xffffffff` oznacza napis pusty (null).
/// M-03: każdy błąd zostawia kursor za napisem (albo na końcu pakietu), więc kolejne pola nie
/// są czytane z niewłaściwego miejsca.
fn read_qt_string(rdr: &mut Cursor<&[u8]>) -> Result<Option<String>, QtStringError> {
    let len = read_u32_be(rdr).ok_or(QtStringError::Truncated)?;
    if len == 0xffff_ffff {
        return Ok(None);
    }
    let len = len as usize;
    let total = rdr.get_ref().len();
    let start = usize::try_from(rdr.position()).unwrap_or(total).min(total);
    if len > total - start {
        rdr.set_position(total as u64);
        return Err(QtStringError::Truncated);
    }
    if len > MAX_STRING_LEN {
        rdr.set_position((start + len) as u64);
        return Err(QtStringError::TooLong);
    }
    let mut buf = vec![0u8; len];
    rdr.read_exact(&mut buf)
        .map_err(|_| QtStringError::Truncated)?;
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| QtStringError::InvalidUtf8)
}

/// [`read_qt_string`] dla pól, w których błąd i napis pusty znaczą to samo („brak wartości”).
fn read_utf8_string(rdr: &mut Cursor<&[u8]>) -> Option<String> {
    read_qt_string(rdr).ok().flatten()
}

/// Program po drugiej stronie, rozpoznany po identyfikatorze (`WSJT-X`, `WSJT-X - radio2`,
/// `JTDX`). Od niego zależy znaczenie końca ramki `Status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsjtxProgram {
    Wsjtx,
    Jtdx,
    Unknown,
}

impl WsjtxProgram {
    pub fn of(id: &str) -> Self {
        let id = id.trim().to_ascii_uppercase();
        if id.starts_with("JTDX") {
            Self::Jtdx
        } else if id.starts_with("WSJT-X") {
            Self::Wsjtx
        } else {
            Self::Unknown
        }
    }
}

/// „Special operating activity” z WSJT-X. JTDX nie wysyła tego pola.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialOperation {
    None,
    NaVhf,
    EuVhf,
    FieldDay,
    RttyRoundup,
    WwDigi,
    Fox,
    Hound,
    ArrlDigi,
    /// Wartość z nowszej wersji.
    Other(u8),
}

impl SpecialOperation {
    const fn of(value: u8) -> Self {
        match value {
            0 => Self::None,
            1 => Self::NaVhf,
            2 => Self::EuVhf,
            3 => Self::FieldDay,
            4 => Self::RttyRoundup,
            5 => Self::WwDigi,
            6 => Self::Fox,
            7 => Self::Hound,
            8 => Self::ArrlDigi,
            other => Self::Other(other),
        }
    }
}

/// Stan instancji WSJT-X (typ 1). Pola dopisane w nowszych wersjach mają wartości
/// domyślne albo `None`, gdy krótsza ramka ich nie zawiera.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WsjtxStatus {
    /// Identyfikator instancji nadany przez [`PeerTable::label`].
    pub id: String,
    pub dial_freq: u64,
    pub mode: String,
    pub dx_call: String,
    pub report: String,
    pub tx_mode: String,
    pub tx_enabled: bool,
    pub transmitting: bool,
    /// Pakiet nie miał pól nadawania: nie wiadomo, czy program nadaje.
    pub tx_unknown: bool,
    pub decoding: bool,
    pub de_call: String,
    pub de_grid: String,
    pub dx_grid: String,
    pub rx_df: u32,
    pub tx_df: u32,
    /// Nadawanie zatrzymał zegar bezpieczeństwa programu.
    pub tx_watchdog: bool,
    pub sub_mode: String,
    pub fast_mode: bool,
    /// `None`: nieznane (JTDX, krótka ramka albo nieznany program).
    pub special: Option<SpecialOperation>,
    /// Tylko JTDX: nadaje w pierwszym okresie.
    pub tx_first: Option<bool>,
    pub freq_tolerance: Option<u32>,
    /// Okres T/R w sekundach.
    pub tr_period: Option<u32>,
    pub config_name: String,
    pub tx_message: String,
}

impl WsjtxStatus {
    fn read(id: String, rdr: &mut Cursor<&[u8]>) -> Self {
        let mut status = Self {
            id,
            ..Self::default()
        };
        status.dial_freq = read_u64_be(rdr).unwrap_or(0);
        status.mode = read_utf8_string(rdr).unwrap_or_default();
        status.dx_call = read_utf8_string(rdr).unwrap_or_default();
        status.report = read_utf8_string(rdr).unwrap_or_default();
        status.tx_mode = read_utf8_string(rdr).unwrap_or_default();
        let (tx_enabled, transmitting) = (read_bool(rdr), read_bool(rdr));
        status.tx_enabled = tx_enabled.unwrap_or(false);
        status.transmitting = transmitting.unwrap_or(false);
        status.tx_unknown = tx_enabled.is_none() || transmitting.is_none();
        status.decoding = read_bool(rdr).unwrap_or(false);
        status.rx_df = read_u32_be(rdr).unwrap_or(0);
        status.tx_df = read_u32_be(rdr).unwrap_or(0);
        status.de_call = read_utf8_string(rdr).unwrap_or_default();
        status.de_grid = read_utf8_string(rdr).unwrap_or_default();
        status.dx_grid = read_utf8_string(rdr).unwrap_or_default();
        status.tx_watchdog = read_bool(rdr).unwrap_or(false);
        status.sub_mode = read_utf8_string(rdr).unwrap_or_default();
        status.fast_mode = read_bool(rdr).unwrap_or(false);
        // Następny bajt znaczy co innego w JTDX (`Tx first`) i w WSJT-X (rodzaj zawodów).
        // Program nieznany, który kończy ramkę na tym bajcie, nie mówi, co miał na myśli.
        let left = rdr
            .get_ref()
            .len()
            .saturating_sub(usize::try_from(rdr.position()).unwrap_or(usize::MAX));
        match WsjtxProgram::of(&status.id) {
            WsjtxProgram::Jtdx => {
                status.tx_first = read_bool(rdr);
                return status;
            }
            WsjtxProgram::Unknown if left < 9 => return status,
            WsjtxProgram::Wsjtx | WsjtxProgram::Unknown => {}
        }
        // Największa wartość `quint32` znaczy „nie dotyczy”.
        let applicable = |value: Option<u32>| value.filter(|&v| v != u32::MAX);
        status.special = read_u8(rdr).map(SpecialOperation::of);
        status.freq_tolerance = applicable(read_u32_be(rdr));
        status.tr_period = applicable(read_u32_be(rdr)).filter(|&s| s > 0);
        status.config_name = read_utf8_string(rdr).unwrap_or_default();
        status.tx_message = read_utf8_string(rdr).unwrap_or_default();
        status
    }

    /// Długość okresu nadawania i odbioru: z programu albo znana dla emisji.
    pub fn period(&self) -> Duration {
        self.tr_period.map_or_else(
            || match self.mode.trim().to_ascii_uppercase().as_str() {
                "FT4" => Duration::from_millis(7_500),
                "FT2" => Duration::from_millis(3_750),
                "FT8" | "MSK144" => Duration::from_secs(15),
                _ => Duration::from_secs(60),
            },
            |seconds| Duration::from_secs(u64::from(seconds.min(3_600))),
        )
    }
}

/// Dekod nadany przez WSJT-X / JTDX (typ 2).
#[derive(Debug, Clone, PartialEq)]
pub struct WsjtxDecode {
    pub id: String,
    /// `false` dla dekodów powtórzonych po żądaniu Replay.
    pub is_new: bool,
    /// Czas UTC dekodu w milisekundach od północy.
    pub time_ms: u32,
    pub snr: i32,
    pub delta_time: f64,
    pub delta_freq: u32,
    /// Symbol emisji z WSJT-X (np. `~` FT8, `+` FT4) — odsyłany bez zmian w Reply.
    pub mode: String,
    pub message: String,
    pub low_confidence: bool,
    pub off_air: bool,
}

/// Znak bez nawiasów skrótu (`<SP6INA>` → `SP6INA`), jeśli wygląda na znak.
fn clean_call(token: &str) -> Option<&str> {
    let call = token.trim_matches(|c| c == '<' || c == '>');
    let has_digit = call.bytes().any(|b| b.is_ascii_digit());
    let has_letter = call.bytes().any(|b| b.is_ascii_alphabetic());
    (call.len() >= 3
        && has_digit
        && has_letter
        && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/'))
    .then_some(call)
}

impl WsjtxDecode {
    fn read(id: String, rdr: &mut Cursor<&[u8]>) -> Option<Self> {
        Some(Self {
            id,
            is_new: read_bool(rdr)?,
            time_ms: read_u32_be(rdr)?,
            snr: read_i32_be(rdr)?,
            delta_time: read_f64_be(rdr)?,
            delta_freq: read_u32_be(rdr)?,
            mode: read_utf8_string(rdr).unwrap_or_default(),
            message: read_utf8_string(rdr)?,
            low_confidence: read_bool(rdr).unwrap_or(false),
            off_air: read_bool(rdr).unwrap_or(false),
        })
    }

    /// Znak stacji wołającej CQ/QRZ (`CQ K1ABC FN42`, `CQ DX K1ABC FN42`, `CQ POTA …`).
    pub fn cq_caller(&self) -> Option<&str> {
        let mut tokens = self.message.split_whitespace();
        let first = tokens.next()?;
        if !(first.eq_ignore_ascii_case("CQ") || first.eq_ignore_ascii_case("QRZ")) {
            return None;
        }
        let second = tokens.next()?;
        // Dopisek CQ: kierunek (DX, EU, NA), program (POTA, SOTA, TEST) albo częstotliwość.
        let is_modifier = second.len() <= 4
            && (second.bytes().all(|b| b.is_ascii_alphabetic())
                || second.bytes().all(|b| b.is_ascii_digit()));
        if is_modifier {
            tokens.next().and_then(clean_call)
        } else {
            clean_call(second)
        }
    }

    /// Znak nadawcy komunikatu: wołający CQ albo druga pozycja (`K1ABC SP6INA -10`).
    pub fn sender(&self) -> Option<&str> {
        if let Some(caller) = self.cq_caller() {
            return Some(caller);
        }
        self.message.split_whitespace().nth(1).and_then(clean_call)
    }

    /// Lokator w komunikacie (ostatni token w formacie Maidenhead 4-znakowym). Znaczniki
    /// niepewnego dekodu za nim (`?`, `a1`, `q35`) nie są częścią komunikatu.
    pub fn grid(&self) -> Option<&str> {
        let marker = |word: &&str| {
            *word == "?"
                || (word.len() <= 3
                    && word.starts_with(['a', 'q'])
                    && word.bytes().skip(1).all(|b| b.is_ascii_digit()))
        };
        let last = self
            .message
            .split_whitespace()
            .rev()
            .find(|word| !marker(word))?;
        let b = last.as_bytes();
        (b.len() == 4
            && b[0].is_ascii_uppercase()
            && b[1].is_ascii_uppercase()
            && b[0] <= b'R'
            && b[1] <= b'R'
            && b[2].is_ascii_digit()
            && b[3].is_ascii_digit()
            && last != "RR73")
            .then_some(last)
    }

    /// Czas dekodu jako `HHMMSS` UTC.
    pub fn time_hhmmss(&self) -> String {
        let secs = self.time_ms / 1000;
        format!(
            "{:02}{:02}{:02}",
            (secs / 3600) % 24,
            (secs / 60) % 60,
            secs % 60
        )
    }
}

/// Pakiet zdekodowany z WSJT-X / JTDX.
#[derive(Debug, Clone)]
pub enum WsjtxMessage {
    Heartbeat {
        id: String,
    },
    Status(Box<WsjtxStatus>),
    Decode(WsjtxDecode),
    /// WSJT-X wyczyścił okno Band Activity.
    Clear {
        id: String,
    },
    QsoLogged {
        id: String,
        qso: Box<QsoRecord>,
        /// Adres komputera spoza listy operatora: program pyta, zanim zapisze QSO.
        from: Option<IpAddr>,
    },
    /// Odezwał się komputer spoza listy operatora; jego pakiety są pomijane.
    Stranger {
        id: String,
        address: IpAddr,
    },
    /// Instancja WSJT-X kończy pracę.
    Close {
        id: String,
    },
}

impl WsjtxMessage {
    /// Instancja, od której przyszła wiadomość; `None` dla komputera spoza listy operatora.
    #[must_use]
    pub fn sender(&self) -> Option<&str> {
        match self {
            Self::Status(status) => Some(&status.id),
            Self::Decode(decode) => Some(&decode.id),
            Self::Heartbeat { id }
            | Self::Clear { id }
            | Self::QsoLogged { id, .. }
            | Self::Close { id } => Some(id),
            Self::Stranger { .. } => None,
        }
    }
}

impl WsjtxMessage {
    /// Identyfikator instancji (nazwa konfiguracji WSJT-X, np. `WSJT-X` albo `JTDX`).
    pub fn client_id(&self) -> &str {
        match self {
            Self::Heartbeat { id }
            | Self::Clear { id }
            | Self::Close { id }
            | Self::Stranger { id, .. }
            | Self::QsoLogged { id, .. } => id,
            Self::Status(status) => &status.id,
            Self::Decode(decode) => &decode.id,
        }
    }

    fn set_client_id(&mut self, label: String) {
        match self {
            Self::Heartbeat { id }
            | Self::Clear { id }
            | Self::Close { id }
            | Self::Stranger { id, .. }
            | Self::QsoLogged { id, .. } => *id = label,
            Self::Status(status) => status.id = label,
            Self::Decode(decode) => decode.id = label,
        }
    }
}

/// Dekoduje strukturę QDateTime ze strumienia Qt QDataStream.
/// Obsługuje wszystkie 4 warianty Qt::TimeSpec (0 = LocalTime, 1 = UTC, 2 = OffsetFromUTC, 3 = TimeZone).
/// Zwraca `(YYYYMMDD, HHMMSS)` w UTC zgodnie ze standardem ADIF i bazą SQLite.
fn read_qdatetime(rdr: &mut Cursor<&[u8]>) -> Option<(String, String)> {
    enum Spec {
        Local,
        Utc,
        Offset(i64),
        TimeZone(String),
    }
    let julian_day = read_i64_be(rdr)?;
    let ms_since_midnight = read_u32_be(rdr)?;
    let timespec = read_u8(rdr)?;
    let spec = match timespec {
        0 => Spec::Local,
        1 => Spec::Utc,
        2 => Spec::Offset(i64::from(read_i32_be(rdr)?)),
        3 => Spec::TimeZone(read_utf8_string(rdr)?),
        _ => return None,
    };
    if julian_day <= 0 || ms_since_midnight >= 86_400_000 {
        return None;
    }

    // Julian Day Number (JDN) 2440588 to 1970-01-01 (Unix Epoch)
    let days_from_epoch = julian_day.checked_sub(2_440_588)?;
    let wall_secs = days_from_epoch
        .checked_mul(86400)?
        .checked_add(i64::from(ms_since_midnight / 1000))?;

    let dt = match spec {
        Spec::Utc => jiff::Timestamp::from_second(wall_secs).ok()?,
        Spec::Offset(offset_secs) => {
            jiff::Timestamp::from_second(wall_secs.checked_sub(offset_secs)?).ok()?
        }
        Spec::Local => {
            let wall_ts = jiff::Timestamp::from_second(wall_secs).ok()?;
            let civil = jiff::tz::TimeZone::UTC.to_datetime(wall_ts);
            jiff::tz::TimeZone::system()
                .to_ambiguous_timestamp(civil)
                .compatible()
                .unwrap_or(wall_ts)
        }
        Spec::TimeZone(tz_id) => {
            let wall_ts = jiff::Timestamp::from_second(wall_secs).ok()?;
            if !tz_id.is_empty()
                && let Ok(tz) = jiff::tz::TimeZone::get(&tz_id)
            {
                let civil = jiff::tz::TimeZone::UTC.to_datetime(wall_ts);
                tz.to_ambiguous_timestamp(civil)
                    .compatible()
                    .unwrap_or(wall_ts)
            } else {
                wall_ts
            }
        }
    };
    let date_str = dt.strftime("%Y%m%d").to_string();
    let time_str = dt.strftime("%H%M%S").to_string();
    Some((date_str, time_str))
}

fn freq_to_band(freq_hz: u64) -> String {
    crate::core::bandplan::get_band_by_freq(freq_hz)
        .map_or_else(|| UNKNOWN_BAND.to_string(), |b| b.name.to_string())
}

/// Pasmo QSO, którego częstotliwości program nie podał.
const UNKNOWN_BAND: &str = "OTHER";

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}

/// QSO Logged (typ 5). Raporty, których WSJT-X nie podał, zostają puste — program
/// niczego nie dopisuje za operatora.
fn read_qso_logged(rdr: &mut Cursor<&[u8]>) -> Option<QsoRecord> {
    let (date_off, time_off) = read_qdatetime(rdr)?;
    let dx_call = read_utf8_string(rdr)?;
    let dx_grid = read_utf8_string(rdr).unwrap_or_default();
    let dial_freq = read_u64_be(rdr).unwrap_or(0);
    let mode = non_empty(read_utf8_string(rdr))?;
    let rst_sent = read_utf8_string(rdr).unwrap_or_default();
    let rst_rcvd = read_utf8_string(rdr).unwrap_or_default();
    let tx_power = read_utf8_string(rdr);
    let comments = read_utf8_string(rdr);
    let name = read_utf8_string(rdr);
    // Pola 11..17 specyfikacji (opcjonalne w krótszych ramkach starszych wersji)
    let dt_on = read_qdatetime(rdr);
    let operator_call = read_utf8_string(rdr);
    let my_call = read_utf8_string(rdr);
    let my_grid = read_utf8_string(rdr);
    let exch_sent = read_utf8_string(rdr);
    let exch_rcvd = read_utf8_string(rdr);
    let prop_mode = read_utf8_string(rdr);

    let (qso_date, time_on) = dt_on.unwrap_or_else(|| (date_off.clone(), time_off.clone()));

    let mut qso = QsoRecord::new(dx_call, freq_to_band(dial_freq), mode);
    // Te same nazwy co w pliku ADIF: `FST4`, `FST4W` i `FT2` to `MFSK` z `SUBMODE`.
    if let Some((mode, submode)) = AdifEngine::normalize_mode_submode(&qso.mode, None)
        .or_else(|| AdifEngine::normalize_mode_submode(&qso.mode, Some(&qso.mode)))
    {
        (qso.mode, qso.submode) = (mode.to_string(), submode.map(str::to_string));
    }
    qso.qso_date = qso_date;
    qso.time_on = time_on;
    qso.time_off = Some(time_off);
    qso.freq = (dial_freq > 0).then(|| dial_freq as f64 / 1_000_000.0);
    qso.rst_sent = rst_sent;
    qso.rst_rcvd = rst_rcvd;
    qso.gridsquare = non_empty(Some(dx_grid));
    qso.name = non_empty(name);
    qso.tx_pwr = non_empty(tx_power);
    qso.comment = non_empty(comments);
    // WSJT-X wie, jakim znakiem nadawał.
    qso.operator = operator_call.and_then(|call| own_call(&call));
    qso.station_callsign = my_call.and_then(|call| own_call(&call));
    qso.my_gridsquare = non_empty(my_grid);
    qso.stx_string = non_empty(exch_sent);
    qso.srx_string = non_empty(exch_rcvd);
    qso.prop_mode = non_empty(prop_mode);
    Some(qso)
}

/// Dekoduje binarny pakiet Qt QDataStream z WSJT-X. Nieznane typy i pakiety
/// wejściowe innych programów są pomijane.
pub fn parse_packet(data: &[u8]) -> Option<WsjtxMessage> {
    let mut rdr = Cursor::new(data);
    if read_u32_be(&mut rdr)? != WSJTX_MAGIC {
        return None;
    }
    let _schema = read_u32_be(&mut rdr)?;
    let packet_type = read_u32_be(&mut rdr)?;
    let id = read_utf8_string(&mut rdr)?;

    match packet_type {
        0 => Some(WsjtxMessage::Heartbeat { id }),
        1 => Some(WsjtxMessage::Status(Box::new(WsjtxStatus::read(
            id, &mut rdr,
        )))),
        2 => WsjtxDecode::read(id, &mut rdr).map(WsjtxMessage::Decode),
        3 => Some(WsjtxMessage::Clear { id }),
        5 => read_qso_logged(&mut rdr).map(|qso| WsjtxMessage::QsoLogged {
            id,
            qso: Box::new(qso),
            from: None,
        }),
        6 => Some(WsjtxMessage::Close { id }),
        12 => {
            // Logged ADIF (WSJT-X 2.0+)
            let adif_text = read_utf8_string(&mut rdr)?;
            super::program_adif::qso_from_record(&adif_text).map(|qso| WsjtxMessage::QsoLogged {
                id,
                qso: Box::new(qso),
                from: None,
            })
        }
        _ => None,
    }
}

/// To, po czym poznaje się dwa pakiety o jednej łączności.
#[derive(Debug, PartialEq, Eq)]
struct LoggedQso {
    call: String,
    mode: String,
    /// Data i czas do minuty.
    begun: String,
    /// `None`: program nie znał częstotliwości.
    band: Option<String>,
}

impl LoggedQso {
    fn of(qso: &QsoRecord) -> Self {
        let digits = |s: &str, n: usize| -> String {
            s.chars().filter(char::is_ascii_digit).take(n).collect()
        };
        let band = qso.band.trim();
        Self {
            call: qso.callsign.trim().to_uppercase(),
            mode: station_mode(&qso.mode, qso.submode.as_deref()),
            begun: format!("{}{}", digits(&qso.qso_date, 8), digits(&qso.time_on, 4)),
            band: (!lacks_band(qso)).then(|| band.to_lowercase()),
        }
    }

    /// Czy `later` podaje pasmo, którego tu brakuje.
    fn lacks_the_band_of(&self, later: &Self) -> bool {
        self.band.is_none()
            && later.band.is_some()
            && self.call == later.call
            && self.mode == later.mode
            && self.begun == later.begun
    }
}

/// QSO bez częstotliwości i pasma; pasmo może podać drugi pakiet.
fn lacks_band(qso: &QsoRecord) -> bool {
    matches!(qso.band.trim(), "" | UNKNOWN_BAND)
}

/// QSO odebrane przed chwilą od jednego programu.
#[derive(Debug)]
struct RecentQso {
    logged: LoggedQso,
    at: Instant,
    /// `QSO Logged` bez pasma, które czeka na bliźniaczy `Logged ADIF`.
    held: Option<WsjtxMessage>,
}

/// Pakiety o QSO od jednego programu. WSJT-X wysyła jedną łączność dwa razy: jako QSO Logged
/// (typ 5) i Logged ADIF (typ 12). Drugi pakiet z tym samym znakiem, pasmem, emisją i czasem
/// w ciągu kilku sekund jest pomijany. QSO bez pasma czeka chwilę, aż poda je drugi pakiet.
/// Gdy nie wiadomo, czy to ta sama łączność, zostają oba QSO.
#[derive(Debug, Default)]
struct LoggedPackets {
    recent: std::collections::VecDeque<RecentQso>,
}

impl LoggedPackets {
    const WINDOW: Duration = Duration::from_secs(5);
    /// Oba pakiety wychodzą z programu jeden po drugim.
    const WAIT: Duration = Duration::from_secs(1);
    /// Najwięcej pamiętanych QSO jednego programu.
    const REMEMBERED: usize = 32;

    /// Przyjmuje QSO; zwraca te, które można już przekazać.
    fn take(&mut self, message: WsjtxMessage, now: Instant) -> Vec<WsjtxMessage> {
        let WsjtxMessage::QsoLogged { qso, .. } = &message else {
            return vec![message];
        };
        let mut ready = self.release(now);
        self.recent
            .retain(|known| now.saturating_duration_since(known.at) < Self::WINDOW);
        let logged = LoggedQso::of(qso);
        if self.recent.iter().any(|known| known.logged == logged) {
            log::debug!("WSJT-X: skipped repeated QSO packet ({logged:?})");
            return ready;
        }
        let mut recent = self.recent.iter_mut();
        let twin =
            recent.find(|known| known.held.is_some() && known.logged.lacks_the_band_of(&logged));
        if let Some(twin) = twin {
            twin.logged = logged;
            if let Some(WsjtxMessage::QsoLogged { qso: held, .. }) = &mut twin.held {
                held.band.clone_from(&qso.band);
                held.freq = held.freq.or(qso.freq);
            }
            ready.extend(twin.held.take());
            return ready;
        }
        if self.recent.len() == Self::REMEMBERED {
            ready.extend(self.recent.pop_front().and_then(|oldest| oldest.held));
        }
        let (held, whole) = if logged.band.is_none() {
            (Some(message), None)
        } else {
            (None, Some(message))
        };
        ready.extend(whole);
        self.recent.push_back(RecentQso {
            logged,
            at: now,
            held,
        });
        ready
    }

    /// Kiedy przestać czekać na drugi pakiet.
    fn deadline(&self) -> Option<Instant> {
        let waiting = self.recent.iter().filter(|known| known.held.is_some());
        waiting.map(|known| known.at + Self::WAIT).min()
    }

    /// QSO, których drugi pakiet nie przyszedł na czas.
    fn release(&mut self, now: Instant) -> Vec<WsjtxMessage> {
        let late = self
            .recent
            .iter_mut()
            .filter(|known| now >= known.at + Self::WAIT);
        late.filter_map(|known| known.held.take()).collect()
    }

    /// Nie ma już czego pamiętać.
    fn is_idle(&self, now: Instant) -> bool {
        self.recent.iter().all(|known| {
            known.held.is_none() && now.saturating_duration_since(known.at) >= Self::WINDOW
        })
    }
}

/// Kolor RGB dla polecenia HighlightCallsign.
pub type Rgb = (u8, u8, u8);

/// Zapis pól w formacie Qt QDataStream (big-endian), jak w `NetworkMessage.hpp` WSJT-X.
struct QtWriter(Vec<u8>);

impl QtWriter {
    /// Nagłówek: magic, schemat, typ, identyfikator klienta.
    fn header(packet_type: u32, id: &str) -> Self {
        let mut w = Self(Vec::with_capacity(128));
        w.u32(WSJTX_MAGIC);
        w.u32(WSJTX_SCHEMA);
        w.u32(packet_type);
        w.utf8(wire_id(id));
        w
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn bool(&mut self, v: bool) {
        self.0.push(u8::from(v));
    }

    fn utf8(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
    }

    /// QColor w strumieniu Qt 5: spec (1 = RGB, 0 = niepoprawny), alfa, R, G, B, wypełnienie;
    /// składowe 16-bitowe (wartość 8-bitowa × 257). Kolor niepoprawny oznacza brak koloru.
    fn color(&mut self, color: Option<Rgb>) {
        let (spec, alpha, (r, g, b)) = match color {
            Some(rgb) => (1, 0xffff, rgb),
            None => (0, 0xffff, (0, 0, 0)),
        };
        self.u8(spec);
        self.u16(alpha);
        self.u16(u16::from(r) * 257);
        self.u16(u16::from(g) * 257);
        self.u16(u16::from(b) * 257);
        self.u16(0);
    }
}

/// Reply (typ 4): prośba o odpowiedź na dekod — jak dwuklik w oknie Band Activity.
/// WSJT-X honoruje ją tylko dla dekodu CQ/QRZ albo skierowanego do operatora.
pub fn encode_reply(decode: &WsjtxDecode, modifiers: u8) -> Vec<u8> {
    let mut w = QtWriter::header(4, &decode.id);
    w.u32(decode.time_ms);
    w.i32(decode.snr);
    w.f64(decode.delta_time);
    w.u32(decode.delta_freq);
    w.utf8(&decode.mode);
    w.utf8(&decode.message);
    w.bool(decode.low_confidence);
    w.u8(modifiers);
    w.0
}

/// HaltTx (typ 8). `after_message == false` zatrzymuje nadawanie od razu i wyłącza Tx, a `true`
/// tylko wyłącza „Enable Tx”, więc trwające nadawanie dobiega końca.
pub fn encode_halt_tx(id: &str, after_message: bool) -> Vec<u8> {
    let mut w = QtWriter::header(8, id);
    w.bool(after_message);
    w.0
}

/// Replay (typ 7): prośba o ponowne przysłanie dekodów z okna (z `New = false`). Nic nie nadaje.
pub fn encode_replay(id: &str) -> Vec<u8> {
    QtWriter::header(7, id).0
}

/// HighlightCallsign (typ 13): kolory znaku w oknie Band Activity. Brak obu kolorów
/// usuwa wyróżnienie znaku; pusty znak `""` usuwa wszystkie wyróżnienia (NetworkMessage.hpp).
pub fn encode_highlight(
    id: &str,
    callsign: &str,
    background: Option<Rgb>,
    foreground: Option<Rgb>,
    highlight_last: bool,
) -> Vec<u8> {
    let mut w = QtWriter::header(13, id);
    w.utf8(callsign);
    w.color(background);
    w.color(foreground);
    w.bool(highlight_last);
    w.0
}

/// Usuwa wszystkie wyróżnienia ustawione przez ten program zgodnie z `NetworkMessage.hpp`
/// (HighlightCallsign typ 13 z pustym znakiem i nieprawidłowymi kolorami QColor).
pub fn encode_clear_highlights(id: &str) -> Vec<u8> {
    encode_highlight(id, "", None, None, false)
}

/// Clear (typ 3): czyści okno WSJT-X (`window`: 0 = Band Activity, 1 = Rx Frequency, 2 = oba).
pub fn encode_clear_window(id: &str, window: u8) -> Vec<u8> {
    let mut w = QtWriter::header(3, id);
    w.u8(window);
    w.0
}

/// Najwięcej znaków wyróżnionych naraz w jednej instancji — WSJT-X przechowuje każde
/// wyróżnienie, więc po przekroczeniu limitu lista jest czyszczona i budowana od nowa.
pub const MAX_HIGHLIGHTS: usize = 100;

/// Znaczenie stacji dla operatora, sygnalizowane kolorem w oknie Band Activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsjtxMark {
    NewDxcc,
    NewBand,
    NewMode,
    NewSlot,
    WorkedBefore,
    Unconfirmed,
    Other,
}

impl WsjtxMark {
    /// Nazwa oznaczenia przekazywana pluginom (`on_wsjtx_decode`). Wtyczki znają cztery nazwy;
    /// pozostałe oznaczenia to dla nich `other`.
    pub const fn id(self) -> &'static str {
        match self {
            WsjtxMark::NewDxcc => "new_dxcc",
            WsjtxMark::NewBand => "new_band",
            WsjtxMark::WorkedBefore => "worked",
            WsjtxMark::NewMode | WsjtxMark::NewSlot | WsjtxMark::Unconfirmed | WsjtxMark::Other => {
                "other"
            }
        }
    }

    /// Kolory (tło, tekst) polecenia HighlightCallsign; `None` oznacza brak wyróżnienia.
    pub fn colors(self) -> Option<(Option<Rgb>, Option<Rgb>)> {
        match self {
            Self::NewDxcc => Some((Some((220, 40, 40)), Some((255, 255, 255)))),
            Self::NewBand => Some((Some((255, 165, 0)), Some((0, 0, 0)))),
            Self::WorkedBefore => Some((None, Some((128, 128, 128)))),
            Self::NewMode | Self::NewSlot | Self::Unconfirmed | Self::Other => None,
        }
    }
}

/// Ustawienia połączenia z WSJT-X / JTDX (zapisywane w konfiguracji).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WsjtxSettings {
    pub enabled: bool,
    /// Port UDP, na który WSJT-X wysyła pakiety (Settings → Reporting → UDP Server).
    pub port: u16,
    /// Adres grupy multicast (np. `224.0.0.1`), gdy kilka programów słucha jednocześnie;
    /// pusty oznacza zwykły unicast.
    pub multicast_group: String,
    /// Kolorowanie znaków w oknie Band Activity programu WSJT-X.
    pub highlight: bool,
    /// Adresy innych komputerów, z których program przyjmuje dane WSJT-X, JTDX i JS8Call
    /// (po przecinku). Ten komputer nie wymaga wpisu.
    pub sources: String,
}

impl Default for WsjtxSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            port: DEFAULT_WSJTX_PORT,
            multicast_group: String::new(),
            highlight: true,
            sources: String::new(),
        }
    }
}

/// Błąd uruchomienia nasłuchu WSJT-X.
#[derive(Debug)]
pub enum WsjtxLinkError {
    /// Adres grupy multicast jest niepoprawny albo spoza zakresu 224.0.0.0/4.
    InvalidGroup(String),
    Bind {
        port: u16,
        source: std::io::Error,
    },
    Join {
        group: Ipv4Addr,
        source: std::io::Error,
    },
}

impl std::fmt::Display for WsjtxLinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidGroup(group) => write!(f, "invalid multicast group: {group}"),
            Self::Bind { port, source } => write!(f, "UDP port {port}: {source}"),
            Self::Join { group, source } => write!(f, "multicast group {group}: {source}"),
        }
    }
}

impl std::error::Error for WsjtxLinkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidGroup(_) => None,
            Self::Bind { source, .. } | Self::Join { source, .. } => Some(source),
        }
    }
}

/// Grupa multicast z ustawień: `None` dla pustego pola, błąd dla adresu spoza 224.0.0.0/4.
fn multicast_group(settings: &WsjtxSettings) -> Result<Option<Ipv4Addr>, WsjtxLinkError> {
    let group = settings.multicast_group.trim();
    if group.is_empty() {
        return Ok(None);
    }
    match group.parse::<Ipv4Addr>() {
        Ok(addr) if addr.is_multicast() => Ok(Some(addr)),
        _ => Err(WsjtxLinkError::InvalidGroup(group.to_string())),
    }
}

/// Gniazdo multicast współdzielone z innymi programami (np. GridTracker, JTAlert):
/// `SO_REUSEADDR` pozwala kilku odbiorcom na jednym komputerze zająć ten sam port
/// i odbierać tę samą grupę.
fn shared_socket(addr: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

/// Gniazdo UDP do odbioru pakietów i odsyłania poleceń do nadawców. Port unicast jest
/// zajmowany na wyłączność — pakiety skierowane do jednego odbiorcy nie mogą trafić
/// do innego programu.
pub async fn bind_socket(settings: &WsjtxSettings) -> Result<UdpSocket, WsjtxLinkError> {
    let group = multicast_group(settings)?;
    // Bez grupy multicast odbiornik ma być osiągalny wyłącznie lokalnie; tryb multicast
    // wymaga gniazda na wszystkich interfejsach, innego wariantu nie dokumentuje WSJT-X.
    let bind_ip = if group.is_some() {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let addr = SocketAddr::from((bind_ip, settings.port));
    let bind_error = |source| WsjtxLinkError::Bind {
        port: settings.port,
        source,
    };
    let Some(group) = group else {
        return UdpSocket::bind(addr).await.map_err(bind_error);
    };
    let socket = shared_socket(addr).map_err(bind_error)?;
    socket
        .join_multicast_v4(group, Ipv4Addr::UNSPECIFIED)
        .map_err(|source| WsjtxLinkError::Join { group, source })?;
    Ok(socket)
}

/// Pakiet do wysłania do konkretnej instancji WSJT-X (po jej identyfikatorze).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsjtxOutgoing {
    pub client_id: String,
    pub packet: Vec<u8>,
}

impl WsjtxOutgoing {
    /// Czy to `HaltTx`: ma pierwszeństwo i osobne miejsce w kolejce.
    pub fn is_halt(&self) -> bool {
        self.packet_type() == Some(8)
    }

    /// Czy to `Reply`, po którym program zaczyna nadawać.
    pub fn is_reply(&self) -> bool {
        self.packet_type() == Some(4)
    }

    /// Rodzaj pakietu z nagłówka.
    pub fn packet_type(&self) -> Option<u32> {
        let bytes = self.packet.get(8..12)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    }
}

/// Oddziela identyfikator od adresu w nazwie drugiej instancji o tym samym identyfikatorze.
const ADDRESS_MARK: &str = " @ ";

/// Identyfikator, którym przedstawia się program: nazwa instancji bez dopisanego adresu.
pub fn wire_id(label: &str) -> &str {
    match label.rsplit_once(ADDRESS_MARK) {
        Some((id, address)) if address.parse::<SocketAddr>().is_ok() => id,
        _ => label,
    }
}

/// Maksymalna liczba zapamiętanych instancji WSJT-X w tabeli peerów UDP (ochrona przed nieograniczonym wzrostem).
pub const MAX_PEERS: usize = 64;

/// Ograniczona tabela adresów zwrotnych instancji WSJT-X (eviction najstarszego wpisu po przekroczeniu [`MAX_PEERS`]).
#[derive(Debug, Default)]
pub struct PeerTable {
    entries: HashMap<String, (SocketAddr, Instant)>,
    /// Własne adresy komputera inne niż pętla zwrotna.
    own: std::collections::HashSet<IpAddr>,
    /// Instancje usunięte z braku miejsca; okno programu też ma je zapomnieć.
    evicted: Vec<String>,
}

impl PeerTable {
    /// Po takiej ciszy instancję uważamy za zamkniętą (`Heartbeat` przychodzi co 15 s).
    const ALIVE: Duration = Duration::from_secs(60);

    /// Nazwa instancji dla pakietu z `addr`. Zwykle to jej identyfikator. Druga działająca
    /// instancja o tym samym identyfikatorze dostaje nazwę z adresem, żeby polecenie nigdy nie
    /// poszło do niewłaściwej.
    pub fn label(&mut self, id: &str, addr: SocketAddr, now: Instant) -> String {
        // Ten sam pakiet wysłany naraz przez pętlę zwrotną i kartę sieciową to jeden program.
        let own = &self.own;
        let here = |addr: &SocketAddr| addr.ip().is_loopback() || own.contains(&addr.ip());
        if let Some((known, heard)) = self.entries.get_mut(id)
            && known.port() == addr.port()
            && here(known)
            && here(&addr)
        {
            *heard = now;
            return id.to_string();
        }
        let with_address = format!("{id}{ADDRESS_MARK}{addr}");
        let taken = self.entries.get(id).is_some_and(|(known, heard)| {
            *known != addr && now.saturating_duration_since(*heard) < Self::ALIVE
        });
        let label = if taken || self.entries.contains_key(&with_address) {
            with_address
        } else {
            id.to_string()
        };
        self.insert(label.clone(), addr, now);
        label
    }

    /// Adres należy do tego komputera.
    pub fn note_own(&mut self, address: IpAddr) {
        if !address.is_loopback() {
            self.own.insert(address);
        }
    }

    /// Instancje usunięte z braku miejsca od ostatniego pytania.
    pub fn take_evicted(&mut self) -> Vec<String> {
        std::mem::take(&mut self.evicted)
    }

    pub fn remove(&mut self, client_id: &str) {
        self.entries.remove(client_id);
    }

    pub fn insert(&mut self, client_id: String, addr: SocketAddr, now: Instant) {
        if !self.entries.contains_key(&client_id)
            && self.entries.len() >= MAX_PEERS
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, ts))| *ts)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
            self.evicted.push(oldest_key);
        }
        self.entries.insert(client_id, (addr, now));
    }

    pub fn get(&self, client_id: &str) -> Option<SocketAddr> {
        self.entries.get(client_id).map(|(addr, _)| *addr)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Program, który przysłał QSO.
#[derive(Debug, PartialEq, Eq, Hash)]
enum Sender {
    /// Dopuszczony, pod nazwą z [`PeerTable::label`].
    Known(String),
    /// Z innego komputera, który czeka na zgodę operatora.
    Stranger(SocketAddr, String),
}

/// Odebrane pakiety, zanim trafią do programu: adres, nazwa instancji i powtórzone QSO.
#[derive(Default)]
struct Intake {
    peers: PeerTable,
    /// QSO każdego programu osobno: pakiet jednego nigdy nie zmienia ani nie usuwa QSO innego.
    logged: HashMap<Sender, LoggedPackets>,
    own: OwnAddresses,
    /// Obce adresy, o których program już wie.
    strangers: std::collections::HashSet<IpAddr>,
    replayed: std::collections::HashSet<String>,
    /// Nowa instancja, którą trzeba poprosić o dekody z jej okna.
    greet: Option<String>,
}

impl Intake {
    fn take(
        &mut self,
        mut msg: WsjtxMessage,
        from: SocketAddr,
        trusted: &[IpAddr],
        now: Instant,
    ) -> Vec<WsjtxMessage> {
        let address = from.ip().to_canonical();
        if self.own.contains(address, now) {
            self.peers.note_own(address);
        } else if !trusted.contains(&address) {
            return self.stranger_packet(msg, from, address, now);
        }
        let label = self.peers.label(msg.client_id(), from, now);
        let mut messages = Vec::new();
        for id in self.peers.take_evicted() {
            self.replayed.remove(&id);
            messages.push(WsjtxMessage::Close { id });
        }
        if matches!(msg, WsjtxMessage::Close { .. }) {
            self.peers.remove(&label);
            self.replayed.remove(&label);
        } else if self.replayed.len() < MAX_PEERS && self.replayed.insert(label.clone()) {
            self.greet = Some(label.clone());
        }
        msg.set_client_id(label.clone());
        messages.extend(self.take_logged(Sender::Known(label), msg, now));
        messages
    }

    fn take_logged(
        &mut self,
        sender: Sender,
        message: WsjtxMessage,
        now: Instant,
    ) -> Vec<WsjtxMessage> {
        if !matches!(message, WsjtxMessage::QsoLogged { .. }) {
            return vec![message];
        }
        self.logged.retain(|_, packets| !packets.is_idle(now));
        // Obce adresy nie mogą zapełnić pamięci: nadmiarowe QSO idzie dalej bez porównania.
        let full = self.logged.len() >= 2 * MAX_PEERS;
        if full && matches!(sender, Sender::Stranger(..)) && !self.logged.contains_key(&sender) {
            return vec![message];
        }
        self.logged.entry(sender).or_default().take(message, now)
    }

    /// Kiedy oddać QSO, które czekają na drugi pakiet.
    fn deadline(&self) -> Option<Instant> {
        self.logged
            .values()
            .filter_map(LoggedPackets::deadline)
            .min()
    }

    fn release(&mut self, now: Instant) -> Vec<WsjtxMessage> {
        let packets = self.logged.values_mut();
        packets.flat_map(|packets| packets.release(now)).collect()
    }

    /// Obcy komputer nie dostaje nazwy instancji ani poleceń; z jego pakietów zostają QSO.
    fn stranger_packet(
        &mut self,
        mut msg: WsjtxMessage,
        from: SocketAddr,
        address: IpAddr,
        now: Instant,
    ) -> Vec<WsjtxMessage> {
        let id = msg.client_id().to_string();
        if let WsjtxMessage::QsoLogged { from: asked, .. } = &mut msg {
            *asked = Some(address);
            return self.take_logged(Sender::Stranger(from, id), msg, now);
        }
        if self.strangers.len() >= MAX_PEERS || !self.strangers.insert(address) {
            return Vec::new();
        }
        log::warn!("WSJT-X: packets from {from} are skipped");
        vec![WsjtxMessage::Stranger { id, address }]
    }
}

/// Odbiera pakiety WSJT-X i wysyła polecenia na adres, z którego przyszedł ostatni pakiet
/// danej instancji. Po pierwszym pakiecie instancji raz prosi ją o dekody z jej okna (Replay).
/// Z adresu spoza tego komputera i spoza `trusted` przechodzą tylko QSO, z adresem do pytania.
/// `wake` budzi program po każdym pakiecie. Kończy się, gdy program zamknie którąś kolejkę.
pub async fn run_link(
    socket: UdpSocket,
    inbox: InboxSender,
    mut outgoing: CommandReceiver,
    trusted: tokio::sync::watch::Receiver<Vec<IpAddr>>,
    wake: impl Fn() + Send,
) {
    /// Przerwa, zanim program zrobi miejsce na pakiet, którego nie wolno zgubić.
    const RETRY: Duration = Duration::from_millis(20);
    let mut buf = vec![0u8; 8192];
    let mut intake = Intake::default();
    let mut waiting = std::collections::VecDeque::new();
    'link: loop {
        while let Some(message) = waiting.pop_front() {
            match inbox.send(message) {
                Ok(()) => wake(),
                Err(InboxError::Full(message)) => {
                    waiting.push_front(message);
                    break;
                }
                Err(InboxError::Closed(_)) => break 'link,
            }
        }
        tokio::select! {
            // `HaltTx` nie czeka na odbiór.
            biased;
            packet = outgoing.recv() => {
                let Some(packet) = packet else { break };
                match intake.peers.get(&packet.client_id) {
                    Some(addr) => send_packet(&socket, &packet.packet, addr).await,
                    None => log::debug!("WSJT-X: no address for client {}", packet.client_id),
                }
            }
            () = tokio::time::sleep(RETRY), if !waiting.is_empty() => {}
            () = tokio::time::sleep_until(intake.deadline().unwrap_or_else(Instant::now).into()),
                if intake.deadline().is_some() => waiting.extend(intake.release(Instant::now())),
            received = socket.recv_from(&mut buf), if waiting.is_empty() => {
                let (len, from) = match received {
                    Ok(v) => v,
                    Err(e) => {
                        // Windows zgłasza ICMP "port unreachable" po wysłaniu na zamknięty
                        // port jako błąd odbioru — to nie kończy nasłuchu.
                        log::debug!("WSJT-X: UDP receive error: {e}");
                        continue;
                    }
                };
                let Some(msg) = parse_packet(&buf[..len]) else {
                    continue;
                };
                let messages = intake.take(msg, from, &trusted.borrow(), Instant::now());
                waiting.extend(messages);
                if let Some(label) = intake.greet.take() {
                    send_packet(&socket, &encode_replay(&label), from).await;
                }
            }
        }
        if inbox.is_closed() {
            break;
        }
    }
}

/// Wysyła polecenie tylko pod adres jednej instancji, nigdy do grupy multicast.
async fn send_packet(socket: &UdpSocket, packet: &[u8], addr: SocketAddr) {
    if addr.ip().is_multicast() {
        log::warn!("WSJT-X: command to a multicast address refused");
    } else if let Err(e) = socket.send_to(packet, addr).await {
        log::warn!("WSJT-X: cannot send to {addr}: {e}");
    }
}

#[cfg(test)]
#[path = "wsjtx_tests.rs"]
mod v160_tests;

#[cfg(test)]
mod tests {
    use super::v160_tests::nobody_else;
    use super::*;
    use crate::digital::wsjtx_queue::{commands, inbox};

    fn header(packet_type: u32, id: &str) -> QtWriter {
        QtWriter::header(packet_type, id)
    }

    fn logged_packet(rst: bool) -> Vec<u8> {
        let mut w = header(5, "WSJT-X");
        // QDateTime Off: QDate (8 bajtów) + QTime (4 bajty) + timespec (1 bajt)
        w.0.extend_from_slice(&2_460_000u64.to_be_bytes()); // 2023-02-24
        w.u32(43_260_000); // 12:01:00.000
        w.u8(1); // UTC
        w.utf8("K1ABC");
        w.utf8("FN31pr");
        w.0.extend_from_slice(&14_074_000u64.to_be_bytes());
        w.utf8("FT8");
        if !rst {
            return w.0;
        }
        w.utf8("-05");
        w.utf8("-12");
        w.utf8("50");
        w.utf8("73 TU");
        w.utf8("John");
        // QDateTime On (pole 11): 12:00:00 UTC
        w.0.extend_from_slice(&2_460_000u64.to_be_bytes());
        w.u32(43_200_000);
        w.u8(1);
        for field in ["SP6INA", "SP6INA", "JO81WA", "599 15", "599 05", "F2"] {
            w.utf8(field);
        }
        w.0
    }

    fn decode(message: &str) -> WsjtxDecode {
        WsjtxDecode {
            id: "WSJT-X".to_string(),
            is_new: true,
            time_ms: 45_015_000,
            snr: -12,
            delta_time: 0.2,
            delta_freq: 1234,
            mode: "~".to_string(),
            message: message.to_string(),
            low_confidence: false,
            off_air: false,
        }
    }

    fn decode_packet(d: &WsjtxDecode) -> Vec<u8> {
        let mut w = header(2, &d.id);
        w.bool(d.is_new);
        w.u32(d.time_ms);
        w.i32(d.snr);
        w.f64(d.delta_time);
        w.u32(d.delta_freq);
        w.utf8(&d.mode);
        w.utf8(&d.message);
        w.bool(d.low_confidence);
        w.bool(d.off_air);
        w.0
    }

    #[test]
    fn qso_logged_packet_keeps_every_field() {
        let Some(WsjtxMessage::QsoLogged { id, qso, .. }) = parse_packet(&logged_packet(true))
        else {
            panic!("expected QsoLogged");
        };
        assert_eq!(id, "WSJT-X");
        assert_eq!(qso.callsign, "K1ABC");
        assert_eq!(qso.gridsquare.as_deref(), Some("FN31pr"));
        assert_eq!(qso.band, "20m");
        assert_eq!(qso.mode, "FT8");
        assert_eq!(qso.freq, Some(14.074));
        assert_eq!(qso.rst_sent, "-05");
        assert_eq!(qso.rst_rcvd, "-12");
        assert_eq!(qso.qso_date, "20230224");
        assert_eq!(qso.time_on, "120000");
        assert_eq!(qso.time_off.as_deref(), Some("120100"));
        assert_eq!(qso.name.as_deref(), Some("John"));
        assert_eq!(qso.comment.as_deref(), Some("73 TU"));
        assert_eq!(qso.my_gridsquare.as_deref(), Some("JO81WA"));
        assert_eq!(qso.stx_string.as_deref(), Some("599 15"));
        assert_eq!(qso.srx_string.as_deref(), Some("599 05"));
        assert_eq!(qso.prop_mode.as_deref(), Some("F2"));
    }

    #[test]
    fn missing_reports_stay_empty_instead_of_being_invented() {
        let Some(WsjtxMessage::QsoLogged { qso, .. }) = parse_packet(&logged_packet(false)) else {
            panic!("expected QsoLogged");
        };
        assert_eq!(qso.rst_sent, "");
        assert_eq!(qso.rst_rcvd, "");
        assert_eq!(qso.time_on, "120100");
    }

    #[test]
    fn qso_logged_without_mode_is_rejected() {
        let mut w = header(5, "WSJT-X");
        w.0.extend_from_slice(&2_460_000u64.to_be_bytes());
        w.u32(43_260_000);
        w.u8(1);
        w.utf8("K1ABC");
        w.utf8("");
        w.0.extend_from_slice(&14_074_000u64.to_be_bytes());
        w.utf8("");
        assert!(parse_packet(&w.0).is_none());
    }

    #[test]
    fn decode_packet_round_trips() {
        let original = decode("CQ DX K1ABC FN42");
        let Some(WsjtxMessage::Decode(parsed)) = parse_packet(&decode_packet(&original)) else {
            panic!("expected Decode");
        };
        assert_eq!(parsed, original);
        assert_eq!(parsed.time_hhmmss(), "123015");
    }

    #[test]
    fn status_packet_reads_the_extended_fields() {
        let mut w = header(1, "JTDX");
        w.0.extend_from_slice(&7_074_000u64.to_be_bytes());
        w.utf8("FT8");
        w.utf8("K1ABC");
        w.utf8("-07");
        w.utf8("FT8");
        w.bool(true);
        w.bool(true);
        w.bool(false);
        w.u32(1500);
        w.u32(1200);
        w.utf8("SP6INA");
        w.utf8("JO81");
        w.utf8("FN42");
        let Some(WsjtxMessage::Status(status)) = parse_packet(&w.0) else {
            panic!("expected Status");
        };
        assert_eq!(status.id, "JTDX");
        assert_eq!(status.dial_freq, 7_074_000);
        assert_eq!(status.dx_call, "K1ABC");
        assert!(status.tx_enabled && status.transmitting && !status.decoding);
        assert!(!status.tx_unknown);
        assert_eq!(status.de_call, "SP6INA");
        assert_eq!(status.de_grid, "JO81");
        assert_eq!(status.dx_grid, "FN42");
    }

    #[test]
    fn short_status_packet_from_older_versions_still_parses() {
        let mut w = header(1, "WSJT-X");
        w.0.extend_from_slice(&14_074_000u64.to_be_bytes());
        w.utf8("FT8");
        let Some(WsjtxMessage::Status(status)) = parse_packet(&w.0) else {
            panic!("expected Status");
        };
        assert_eq!(status.mode, "FT8");
        assert!(status.dx_call.is_empty() && !status.transmitting);
        assert!(status.tx_unknown, "missing fields are not a confirmed stop");
    }

    #[test]
    fn clear_close_and_unknown_packets() {
        assert!(matches!(
            parse_packet(&header(3, "A").0),
            Some(WsjtxMessage::Clear { id }) if id == "A"
        ));
        assert!(matches!(
            parse_packet(&header(6, "A").0),
            Some(WsjtxMessage::Close { id }) if id == "A"
        ));
        assert!(parse_packet(&header(9, "A").0).is_none());
        let mut bad = header(0, "A").0;
        bad[0] = 0;
        assert!(parse_packet(&bad).is_none());
    }

    #[test]
    fn oversized_string_is_rejected() {
        let mut w = header(2, "A");
        w.bool(true);
        w.u32(0);
        w.i32(0);
        w.f64(0.0);
        w.u32(0);
        w.utf8("~");
        w.u32(1_000_000);
        assert!(parse_packet(&w.0).is_none());
    }

    #[test]
    fn cq_caller_handles_modifiers_and_hashed_calls() {
        assert_eq!(decode("CQ K1ABC FN42").cq_caller(), Some("K1ABC"));
        assert_eq!(decode("CQ DX K1ABC FN42").cq_caller(), Some("K1ABC"));
        assert_eq!(decode("CQ POTA W1AW/P FN31").cq_caller(), Some("W1AW/P"));
        assert_eq!(decode("CQ 290 VK2XYZ QF56").cq_caller(), Some("VK2XYZ"));
        assert_eq!(decode("QRZ <PJ4/K1ABC>").cq_caller(), Some("PJ4/K1ABC"));
        assert_eq!(decode("SP6INA K1ABC -10").cq_caller(), None);
        assert_eq!(decode("SP6INA K1ABC -10").sender(), Some("K1ABC"));
        assert_eq!(decode("CQ").cq_caller(), None);
    }

    #[test]
    fn grid_is_only_a_real_maidenhead_square() {
        assert_eq!(decode("CQ K1ABC FN42").grid(), Some("FN42"));
        assert_eq!(decode("K1ABC SP6INA RR73").grid(), None);
        assert_eq!(decode("K1ABC SP6INA JO81").grid(), Some("JO81"));
        assert_eq!(decode("K1ABC SP6INA ZZ99").grid(), None);
        assert_eq!(decode("K1ABC SP6INA -10").grid(), None);
    }

    #[test]
    fn reply_packet_matches_the_wsjtx_layout() {
        let d = decode("CQ K1ABC FN42");
        let packet = encode_reply(&d, 0x02);
        let mut expected = Vec::new();
        expected.extend_from_slice(&WSJTX_MAGIC.to_be_bytes());
        expected.extend_from_slice(&2u32.to_be_bytes());
        expected.extend_from_slice(&4u32.to_be_bytes());
        expected.extend_from_slice(&6u32.to_be_bytes());
        expected.extend_from_slice(b"WSJT-X");
        expected.extend_from_slice(&45_015_000u32.to_be_bytes());
        expected.extend_from_slice(&(-12i32).to_be_bytes());
        expected.extend_from_slice(&0.2f64.to_be_bytes());
        expected.extend_from_slice(&1234u32.to_be_bytes());
        expected.extend_from_slice(&1u32.to_be_bytes());
        expected.extend_from_slice(b"~");
        expected.extend_from_slice(&13u32.to_be_bytes());
        expected.extend_from_slice(b"CQ K1ABC FN42");
        expected.push(0);
        expected.push(0x02);
        assert_eq!(packet, expected);
    }

    #[test]
    fn highlight_packet_encodes_qt5_colors() {
        let packet = encode_highlight("A", "K1ABC", Some((255, 0, 128)), None, true);
        let tail = &packet[packet.len() - 23..];
        assert_eq!(
            tail,
            [
                1, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x80, 0x80, 0, 0, // tło RGB
                0, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, // brak koloru tekstu
                1, // highlight last
            ]
        );
        let clear = encode_clear_highlights("A");
        assert!(!clear.windows(9).any(|w| w == b"CLEARALL!"));
        assert_eq!(clear, encode_highlight("A", "", None, None, false));
    }

    #[test]
    fn logged_dedup_skips_the_adif_twin_only_within_the_window() {
        let Some(msg) = parse_packet(&logged_packet(true)) else {
            panic!("expected QsoLogged");
        };
        let mut packets = LoggedPackets::default();
        let start = Instant::now();
        let mut passed = |msg: &WsjtxMessage, after: u64| {
            let now = start + Duration::from_secs(after);
            packets.take(msg.clone(), now).len()
        };
        assert_eq!(passed(&msg, 0), 1);
        assert_eq!(passed(&msg, 1), 0);
        assert_eq!(passed(&msg, 10), 1);
        let heartbeat = WsjtxMessage::Heartbeat { id: "A".into() };
        assert_eq!(passed(&heartbeat, 0), 1);
    }

    #[test]
    fn multicast_group_is_validated() {
        let mut settings = WsjtxSettings::default();
        assert!(matches!(multicast_group(&settings), Ok(None)));
        settings.multicast_group = " 224.0.0.1 ".into();
        assert_eq!(
            multicast_group(&settings).ok().flatten(),
            Some(Ipv4Addr::new(224, 0, 0, 1))
        );
        for bad in ["192.168.1.10", "nonsense", "300.0.0.1"] {
            settings.multicast_group = bad.into();
            assert!(matches!(
                multicast_group(&settings),
                Err(WsjtxLinkError::InvalidGroup(_))
            ));
        }
    }

    #[tokio::test]
    async fn multicast_receivers_share_the_port_but_unicast_keeps_it() {
        let first = shared_socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).unwrap();
        let port = first.local_addr().unwrap().port();
        let second = shared_socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)));
        assert!(
            second.is_ok(),
            "a second multicast receiver can bind the same port"
        );

        let unicast = WsjtxSettings {
            port: UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
                .await
                .unwrap()
                .local_addr()
                .unwrap()
                .port(),
            ..WsjtxSettings::default()
        };
        let owner = bind_socket(&unicast).await.unwrap();
        assert!(matches!(
            bind_socket(&unicast).await,
            Err(WsjtxLinkError::Bind { .. })
        ));
        drop(owner);
    }

    /// Wirtualny WSJT-X na pętli zwrotnej: dekod trafia do programu, a Reply wraca
    /// na adres nadawcy.
    #[tokio::test]
    async fn link_forwards_decodes_and_replies_to_the_sending_instance() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let link_addr = socket.local_addr().unwrap();
        let (tx, mut rx) = inbox();
        let (out_tx, out_rx) = commands();
        let link = tokio::spawn(run_link(socket, tx, out_rx, nobody_else(), || {}));

        let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let cq = decode("CQ K1ABC FN42");
        peer.send_to(&decode_packet(&cq), link_addr).await.unwrap();
        let mut buf = [0u8; 512];
        // Pierwszy pakiet instancji: prośba o dekody z jej okna.
        let (len, _) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..len], encode_replay("WSJT-X").as_slice());
        let received = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(message) = rx.try_recv() {
                    break message;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        let WsjtxMessage::Decode(received) = received.await.unwrap() else {
            panic!("expected Decode");
        };
        assert_eq!(received, cq);

        assert!(out_tx.send(WsjtxOutgoing {
            client_id: "WSJT-X".into(),
            packet: encode_reply(&received, 0),
        }));
        let (len, from) = tokio::time::timeout(Duration::from_secs(5), peer.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(from, link_addr);
        assert_eq!(&buf[..len], encode_reply(&cq, 0).as_slice());

        drop(out_tx);
        tokio::time::timeout(Duration::from_secs(5), link)
            .await
            .unwrap()
            .unwrap();
    }
}

/// STAGE-V140-S17F (M-03): napis dłuższy niż `MAX_STRING_LEN` nie rozsynchronizowuje kursora.
#[cfg(test)]
mod s17f_tests {
    use super::*;

    #[test]
    fn m03_an_oversized_string_is_skipped_and_the_next_fields_stay_aligned() {
        let mut w = QtWriter::header(1, "WSJT-X");
        w.0.extend_from_slice(&14_074_000u64.to_be_bytes());
        w.utf8(&"X".repeat(MAX_STRING_LEN + 1)); // mode: too long
        w.utf8("K1ABC"); // dx_call
        w.utf8("-10"); // report
        w.utf8("FT8"); // tx_mode
        let Some(WsjtxMessage::Status(status)) = parse_packet(&w.0) else {
            panic!("status packet");
        };
        assert_eq!(status.dial_freq, 14_074_000);
        assert_eq!(status.mode, "");
        assert_eq!(status.dx_call, "K1ABC");
        assert_eq!(status.report, "-10");
        assert_eq!(status.tx_mode, "FT8");
    }

    #[test]
    fn m03_read_qt_string_moves_past_an_oversized_string() {
        let mut data = Vec::new();
        let long = vec![b'X'; MAX_STRING_LEN + 1];
        data.extend_from_slice(&(long.len() as u32).to_be_bytes());
        data.extend_from_slice(&long);
        data.extend_from_slice(&3u32.to_be_bytes());
        data.extend_from_slice(b"ABC");
        data.extend_from_slice(&0xffff_ffffu32.to_be_bytes());
        data.extend_from_slice(&2u32.to_be_bytes());
        data.extend_from_slice(&[0xff, 0xfe]);
        data.extend_from_slice(&9u32.to_be_bytes());
        data.extend_from_slice(b"short");
        let mut rdr = Cursor::new(data.as_slice());
        assert_eq!(read_qt_string(&mut rdr), Err(QtStringError::TooLong));
        assert_eq!(read_qt_string(&mut rdr), Ok(Some("ABC".to_string())));
        assert_eq!(read_qt_string(&mut rdr), Ok(None));
        assert_eq!(read_qt_string(&mut rdr), Err(QtStringError::InvalidUtf8));
        assert_eq!(read_qt_string(&mut rdr), Err(QtStringError::Truncated));
        assert_eq!(rdr.position() as usize, data.len());
        assert_eq!(read_qt_string(&mut rdr), Err(QtStringError::Truncated));
    }

    #[test]
    fn m03_required_strings_that_cannot_be_read_reject_the_message() {
        // Decode with a message longer than the limit.
        let mut w = QtWriter::header(2, "WSJT-X");
        w.bool(true);
        w.u32(45_000_000);
        w.i32(-10);
        w.f64(0.1);
        w.u32(1200);
        w.utf8("~");
        w.utf8(&"C".repeat(MAX_STRING_LEN + 1));
        assert!(parse_packet(&w.0).is_none());

        // Declared length past the end of the packet.
        let mut w = QtWriter::header(2, "WSJT-X");
        w.bool(true);
        w.u32(45_000_000);
        w.i32(-10);
        w.f64(0.1);
        w.u32(1200);
        w.utf8("~");
        w.u32(10_000);
        w.0.extend_from_slice(b"CQ K1ABC FN42");
        assert!(parse_packet(&w.0).is_none());

        // An oversized client id rejects every packet type.
        let w = QtWriter::header(0, &"I".repeat(MAX_STRING_LEN + 1));
        assert!(parse_packet(&w.0).is_none());
    }
}
