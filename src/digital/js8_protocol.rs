// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Protokół API JS8Call: wiadomości JSON, zapytania i zapisane QSO. Bez sieci i zegara.
//!
//! Fakty z kodu źródłowego JS8Call są w `docs/DIGITAL_MODES_CONTRACT.md`.

use crate::core::qso::QsoRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wiadomość API JS8Call (JSON w jednej linii).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Js8Message {
    #[serde(rename = "type")]
    pub msg_type: String,
    #[serde(default)]
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl Js8Message {
    /// Identyfikator `_ID`: odpowiedź powtarza go z zapytania, wiadomości własne mają `-1`.
    pub fn id(&self) -> Option<i64> {
        let id = self.params.as_ref()?.get("_ID")?;
        id.as_i64()
            .or_else(|| id.as_str().and_then(|s| s.trim().parse().ok()))
    }

    pub fn param(&self, name: &str) -> Option<&Value> {
        self.params.as_ref()?.get(name)
    }

    /// Niepusty tekst parametru bez spacji na brzegach (`CMD` i `GRID` miewają ją na początku).
    pub fn text(&self, name: &str) -> Option<String> {
        text_of(self.params.as_ref()?, name)
    }
}

/// Zapytania, po których JS8Call tylko odpowiada. Żadne nie zmienia jego stanu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Js8Query {
    Callsign,
    Grid,
    Frequency,
    /// Tylko nowsza wersja (API 3.0); starsza zostawia zapytanie bez odpowiedzi.
    Version,
    /// Opis stacji operatora.
    Info,
    /// Status operatora.
    Status,
    /// Ustawienia: Auto Reply, heartbeat, grupy (tylko nowsza wersja).
    Config,
    /// Czy JS8Call nadaje (tylko nowsza wersja).
    Ptt,
}

impl Js8Query {
    pub const AFTER_CONNECT: [Self; 4] =
        [Self::Callsign, Self::Grid, Self::Frequency, Self::Version];

    pub const fn message_type(self) -> &'static str {
        match self {
            Self::Callsign => "STATION.GET_CALLSIGN",
            Self::Grid => "STATION.GET_GRID",
            Self::Frequency => "RIG.GET_FREQ",
            Self::Version => "STATION.VERSION",
            Self::Info => "STATION.GET_INFO",
            Self::Status => "STATION.GET_STATUS",
            Self::Config => "STATION.GET_CONFIG",
            Self::Ptt => "RIG.GET_PTT",
        }
    }
}

/// Polecenia dla JS8Call. Jedno polecenie to jedno działanie operatora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Js8Command {
    /// Wypełnia pole nadawania; nadaje operator w JS8Call.
    SetText(String),
    /// Pyta o zawartość pola nadawania.
    ReadText,
    /// Wiadomość do nadania.
    Send(String),
    /// Jeden heartbeat (nowsza wersja).
    Heartbeat,
    /// Zatrzymanie nadawania (nowsza wersja).
    Halt,
}

impl Js8Command {
    /// Polecenia, po których JS8Call może włączyć nadawanie.
    #[must_use]
    pub const fn transmits(&self) -> bool {
        matches!(self, Self::Send(_) | Self::Heartbeat)
    }

    const fn message_type(&self) -> &'static str {
        match self {
            Self::SetText(_) => "TX.SET_TEXT",
            Self::ReadText => "TX.GET_TEXT",
            Self::Send(_) => "TX.SEND_MESSAGE",
            Self::Heartbeat => "STATION.SEND_HB",
            Self::Halt => "RIG.TX_HALT",
        }
    }
}

/// Wiadomość do nadania; wolno ją zbudować tylko z kliknięcia operatora.
#[must_use]
pub const fn order_message(text: String) -> Js8Command {
    Js8Command::Send(text)
}

/// Jeden heartbeat; wolno go zbudować tylko z kliknięcia operatora.
#[must_use]
pub const fn order_heartbeat() -> Js8Command {
    Js8Command::Heartbeat
}

/// Linia JSON polecenia zakończona `\n`.
pub fn encode_command(command: &Js8Command, id: i64) -> String {
    let value = match command {
        Js8Command::SetText(text) | Js8Command::Send(text) => text.as_str(),
        Js8Command::ReadText | Js8Command::Heartbeat | Js8Command::Halt => "",
    };
    let line = serde_json::json!({
        "type": command.message_type(),
        "value": value,
        "params": { "_ID": id },
    });
    format!("{line}\n")
}

/// Ustawienia, które podaje nowsza wersja JS8Call (`STATION.CONFIG`). `None`: nie podano.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Js8Config {
    pub auto_reply: Option<bool>,
    /// Heartbeat nadawany co pewien czas.
    pub heartbeat_repeats: Option<bool>,
    /// Automatyczne potwierdzanie heartbeatów.
    pub heartbeat_acks: Option<bool>,
    pub tx_enabled: Option<bool>,
    /// Czy przy tej prędkości da się nadać heartbeat.
    pub can_heartbeat: Option<bool>,
    pub groups: Vec<String>,
}

/// Najwięcej grup przyjętych z JS8Call.
const MAX_GROUPS: usize = 50;

/// Ustawienia z wiadomości `STATION.CONFIG`.
pub fn config_of(message: &Js8Message) -> Option<Js8Config> {
    if message.msg_type != "STATION.CONFIG" {
        return None;
    }
    let flag = |name| message.param(name).and_then(Value::as_bool);
    let groups = message.param("MY_GROUPS").and_then(Value::as_array);
    let groups = groups.into_iter().flatten().filter_map(Value::as_str);
    Some(Js8Config {
        auto_reply: flag("AUTO_REPLY"),
        heartbeat_repeats: flag("HB_TIMER_ACTIVE"),
        heartbeat_acks: flag("HBACK"),
        tx_enabled: flag("TX_ENABLED"),
        can_heartbeat: flag("CAN_HB"),
        groups: groups.take(MAX_GROUPS).map(str::to_string).collect(),
    })
}

/// Linia JSON zapytania zakończona `\n`.
pub fn encode_query(query: Js8Query, id: i64) -> String {
    let line = serde_json::json!({
        "type": query.message_type(),
        "value": "",
        "params": { "_ID": id },
    });
    format!("{line}\n")
}

/// Niepusty tekst pola `name`.
pub fn text_of(params: &Value, name: &str) -> Option<String> {
    params
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Liczba całkowita z pola JSON (liczba albo napis).
pub fn int_of(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.round() as i64)
        })
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
}

/// Częstotliwość w Hz; wartość poniżej 1000 jest w MHz.
pub fn value_as_u64_hz(val: &Value) -> Option<u64> {
    let from_f64 = |f: f64| {
        (f.is_finite() && f > 0.0).then(|| {
            if f < 1000.0 {
                (f * 1_000_000.0).round() as u64
            } else {
                f.round() as u64
            }
        })
    };
    val.as_u64()
        .or_else(|| val.as_f64().and_then(from_f64))
        .or_else(|| {
            val.as_str()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .and_then(from_f64)
        })
        .filter(|&hz| hz > 0)
}

/// Częstotliwość wybierania z `RIG.FREQ` i `STATION.STATUS`. `FREQ` jest u JS8Call sumą `DIAL`
/// i `OFFSET`, więc liczy się tylko wtedy, gdy `DIAL` nie ma.
pub fn dial_of(message: &Js8Message) -> Option<u64> {
    if let Some(dial) = message.param("DIAL").and_then(value_as_u64_hz) {
        return Some(dial);
    }
    let offset = message
        .param("OFFSET")
        .and_then(int_of)
        .and_then(|offset| u64::try_from(offset).ok())
        .unwrap_or(0);
    value_as_u64_hz(&message.value)
        .or_else(|| message.param("FREQ").and_then(value_as_u64_hz))
        .map(|freq| freq.saturating_sub(offset))
        .filter(|&hz| hz > 0)
}

/// Data i godzina UTC z milisekund od 1970 r.; `0` i wartości ujemne to brak czasu.
fn date_time_of(params: &Value, name: &str) -> Option<(String, String)> {
    let ms = params.get(name).and_then(int_of).filter(|&ms| ms > 0)?;
    let at = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some((
        at.strftime("%Y%m%d").to_string(),
        at.strftime("%H%M%S").to_string(),
    ))
}

/// Raport z pierwszego pola, które go zawiera; liczba jest zapisywana jak w JS8Call (`-07`).
fn report_of(params: &Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        text_of(params, name).or_else(|| {
            params
                .get(name)
                .filter(|v| v.is_number())
                .and_then(int_of)
                .map(|n| format!("{n:+03}"))
        })
    })
}

/// QSO z wiadomości `LOG.QSO`: pola `params`, a czego w nich nie ma, z rekordu ADIF w `value`.
///
/// Brak raportu to pusty raport. `None`, gdy nie ma znaku stacji. JS8Call wysyła `LOG.QSO`
/// w chwili zapisu, więc bez żadnego czasu w wiadomości zostaje chwila odbioru `now`.
/// `dial_hz` i `my_grid` to ostatni znany stan programu.
pub fn build_qso_from_js8(
    params: &Value,
    adif: &str,
    dial_hz: u64,
    my_grid: &str,
    now: jiff::Timestamp,
) -> Option<QsoRecord> {
    let call = text_of(params, "CALL").map(|call| call.to_uppercase());
    let record = super::program_adif::qso_from_record(adif).filter(|record| {
        call.as_ref()
            .is_none_or(|call| record.callsign.trim().eq_ignore_ascii_case(call))
    });
    let has_record = record.is_some();
    let mut qso = record.unwrap_or_else(|| QsoRecord {
        band: String::new(),
        mode: String::new(),
        rst_sent: String::new(),
        rst_rcvd: String::new(),
        ..QsoRecord::default()
    });
    qso.callsign = call.unwrap_or_else(|| qso.callsign.trim().to_uppercase());
    if qso.callsign.is_empty() {
        return None;
    }

    let freq_hz = params
        .get("FREQ")
        .or_else(|| params.get("DIAL"))
        .and_then(value_as_u64_hz)
        .or_else(|| {
            qso.freq
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(|f| (f * 1_000_000.0).round() as u64)
        })
        .or_else(|| (dial_hz > 0).then_some(dial_hz));
    qso.freq = freq_hz.map(|hz| hz as f64 / 1_000_000.0);
    if let Some(band) = text_of(params, "BAND") {
        qso.band = band;
    } else if let Some(band) = freq_hz.and_then(crate::core::bandplan::get_band_by_freq) {
        qso.band = band.name.to_string();
    } else if qso.band.trim().is_empty() {
        qso.band = "Other".to_string();
    }

    let mode = text_of(params, "MODE").unwrap_or_else(|| qso.mode.clone());
    let submode = text_of(params, "SUBMODE").or_else(|| qso.submode.clone());
    let is_js8 = |name: &str| name.eq_ignore_ascii_case("JS8");
    if mode.is_empty() || is_js8(&mode) || submode.as_deref().is_some_and(is_js8) {
        qso.mode = "JS8".to_string();
        qso.submode = None;
    } else {
        qso.mode = mode;
        qso.submode = submode;
    }

    let on = date_time_of(params, "UTC.ON").or_else(|| {
        let time = text_of(params, "TIME_ON")?;
        let date =
            text_of(params, "QSO_DATE").unwrap_or_else(|| now.strftime("%Y%m%d").to_string());
        Some((date, time))
    });
    let off = date_time_of(params, "UTC.OFF");
    if let Some((_, time)) = &off {
        qso.time_off = Some(time.clone());
    }
    if let Some((date, time)) = on {
        (qso.qso_date, qso.time_on) = (date, time);
    } else if !has_record {
        (qso.qso_date, qso.time_on) = off.unwrap_or_else(|| {
            (
                now.strftime("%Y%m%d").to_string(),
                now.strftime("%H%M%S").to_string(),
            )
        });
    }

    if let Some(report) = report_of(params, &["RPT.SENT", "RST_SENT"]) {
        qso.rst_sent = report;
    }
    if let Some(report) = report_of(params, &["RPT.RECV", "RST_RCVD"]) {
        qso.rst_rcvd = report;
    } else if qso.rst_rcvd.is_empty()
        && let Some(report) = report_of(params, &["SNR"])
    {
        qso.rst_rcvd = report;
    }

    let fill = |field: &mut Option<String>, names: &[&str]| {
        if let Some(value) = names.iter().find_map(|name| text_of(params, name)) {
            *field = Some(value);
        }
    };
    fill(&mut qso.gridsquare, &["GRID"]);
    fill(&mut qso.name, &["NAME"]);
    fill(&mut qso.comment, &["COMMENTS", "COMMENT"]);
    fill(&mut qso.operator, &["STATION.OP"]);
    fill(&mut qso.station_callsign, &["STATION.CALL"]);
    fill(&mut qso.my_gridsquare, &["STATION.GRID"]);
    if qso.my_gridsquare.is_none() && !my_grid.trim().is_empty() {
        qso.my_gridsquare = Some(my_grid.trim().to_string());
    }
    Some(qso)
}
