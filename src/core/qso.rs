// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::core::i18n::{Language, Msg, key};

/// Reprezentacja pojedynczego rekordu łączności (QSO) w standardzie ADIF 3.1.7
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct QsoRecord {
    pub id: Option<i64>,
    pub callsign: String,
    pub band: String,
    pub mode: String,
    pub submode: Option<String>,
    pub qso_date: String, // YYYYMMDD (standard ADIF)
    pub time_on: String,  // HHMMSS lub HHMM (standard ADIF)
    pub time_off: Option<String>,
    pub freq: Option<f64>,    // Częstotliwość TX w MHz
    pub freq_rx: Option<f64>, // Częstotliwość RX w MHz (np. split/satelity)
    pub rst_sent: String,
    pub rst_rcvd: String,
    pub name: Option<String>,
    pub qth: Option<String>,
    pub gridsquare: Option<String>,
    pub state: Option<String>,
    pub iota: Option<String>,
    pub sota_ref: Option<String>,
    pub pota_ref: Option<String>,
    pub pga_ref: Option<String>, // Polska Gmina Award (np. WR01)
    pub dxcc: Option<u32>,
    pub country: Option<String>,
    pub continent: Option<String>,
    pub cqz: Option<u32>,
    pub ituz: Option<u32>,
    pub comment: Option<String>,
    pub qsl_via: Option<String>,
    pub qsl_manager: Option<String>,
    pub qsl_sent: String,
    pub qsl_rcvd: String,
    pub qsl_sent_date: Option<String>,
    pub qsl_rcvd_date: Option<String>,
    pub lotw_qsl_sent: String,
    pub lotw_qsl_rcvd: String,
    pub lotw_qslrdate: Option<String>,
    /// ADIF `LOTW_QSLSDATE` — data wysłania do LoTW (`Date`: UTC, `YYYYMMDD`).
    /// Ustawiana wyłącznie przy potwierdzonej akceptacji paczki; historyczne
    /// `lotw_qsl_sent = Y` bez tej daty pozostaje `None`.
    pub lotw_qslsdate: Option<String>,
    pub eqsl_qsl_sent: String,
    pub eqsl_qsl_rcvd: String,
    pub eqsl_qslrdate: Option<String>,
    /// ADIF `EQSL_QSLSDATE` — data wysłania do eQSL.cc (`Date`: UTC, `YYYYMMDD`).
    /// Ustawiana wyłącznie przy potwierdzonej akceptacji paczki; historyczne
    /// `eqsl_qsl_sent = Y` bez tej daty pozostaje `None`.
    pub eqsl_qslsdate: Option<String>,
    pub clublog_upload_status: Option<String>,
    pub qrzcom_upload_status: Option<String>,
    pub sat_name: Option<String>,
    pub sat_mode: Option<String>,
    pub prop_mode: Option<String>,
    pub srx: Option<u32>,
    pub stx: Option<u32>,
    pub srx_string: Option<String>,
    pub stx_string: Option<String>,
    pub my_gridsquare: Option<String>,
    pub my_state: Option<String>,
    pub my_pota_ref: Option<String>, // ADIF: MY_POTA_REF
    pub my_sota_ref: Option<String>, // ADIF: MY_SOTA_REF
    pub vucc_grids: Option<String>,  // ADIF: VUCC_GRIDS (np. dla satelitów/VHF)
    pub audio_file: Option<String>,  // Powiązany plik audio nagrania łączności
    pub journal_id: Option<String>, // Identyfikator profilu/dziennika (np. DEFAULT, PORTABLE, CONTEST)
    pub tx_pwr: Option<String>,
    pub operator: Option<String>,
    pub station_callsign: Option<String>,
    pub contest_id: Option<String>,
    pub my_rig: Option<String>,
    pub my_antenna: Option<String>,
    pub cnty: Option<String>,
    /// Special-interest activity other than POTA (POTA is kept in `pota_ref`).
    pub sig: Option<String>,
    pub sig_info: Option<String>,
    pub my_sig: Option<String>,
    pub my_sig_info: Option<String>,
    pub wwff_ref: Option<String>,
    pub my_wwff_ref: Option<String>,
    pub email: Option<String>,
    /// Identyfikator nadajnika Cabrillo (`0..=9`, Multi-Two/Unlimited; Migracja 12, D-33:
    /// pole pomijane w JSON, gdy puste).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_id: Option<u8>,
    /// ADIF fields without a dedicated column, kept verbatim (`qso_extra`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_fields: Vec<(String, String)>,
}

impl Default for QsoRecord {
    fn default() -> Self {
        // A single clock read, so `qso_date` and `time_on` describe the same instant.
        let now = jiff::Timestamp::now();
        Self {
            id: None,
            callsign: String::new(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            submode: None,
            qso_date: now.strftime("%Y%m%d").to_string(),
            time_on: now.strftime("%H%M%S").to_string(),
            time_off: None,
            // Nieznana częstotliwość to brak wartości: domyślna liczba trafiłaby do dziennika
            // i eksportów jako prawdziwa, także dla QSO z innego pasma.
            freq: None,
            freq_rx: None,
            rst_sent: "599".to_string(),
            rst_rcvd: "599".to_string(),
            name: None,
            qth: None,
            gridsquare: None,
            state: None,
            iota: None,
            sota_ref: None,
            pota_ref: None,
            pga_ref: None,
            dxcc: None,
            country: None,
            continent: None,
            cqz: None,
            ituz: None,
            comment: None,
            qsl_via: None,
            qsl_manager: None,
            qsl_sent: "N".to_string(),
            qsl_rcvd: "N".to_string(),
            qsl_sent_date: None,
            qsl_rcvd_date: None,
            lotw_qsl_sent: "N".to_string(),
            lotw_qsl_rcvd: "N".to_string(),
            lotw_qslrdate: None,
            lotw_qslsdate: None,
            eqsl_qsl_sent: "N".to_string(),
            eqsl_qsl_rcvd: "N".to_string(),
            eqsl_qslrdate: None,
            eqsl_qslsdate: None,
            clublog_upload_status: None,
            qrzcom_upload_status: None,
            sat_name: None,
            sat_mode: None,
            prop_mode: None,
            srx: None,
            stx: None,
            srx_string: None,
            stx_string: None,
            my_pota_ref: None,
            my_sota_ref: None,
            vucc_grids: None,
            my_gridsquare: None,
            my_state: None,
            audio_file: None,
            journal_id: Some("DEFAULT".to_string()),
            tx_pwr: None,
            operator: None,
            station_callsign: None,
            contest_id: None,
            my_rig: None,
            my_antenna: None,
            cnty: None,
            sig: None,
            sig_info: None,
            my_sig: None,
            my_sig_info: None,
            wwff_ref: None,
            my_wwff_ref: None,
            email: None,
            tx_id: None,
            extra_fields: Vec::new(),
        }
    }
}

/// Pole czasu podlegające walidacji
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeField {
    On,
    Off,
}

/// Składnik pola czasu podlegający walidacji
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimePart {
    Format,
    Hour,
    Minute,
    Second,
}

/// Błędy walidacji rekordu QSO blokujące zapis
#[derive(Debug, Clone, PartialEq)]
pub enum QsoIssue {
    EmptyCallsign,
    CallsignChars(String),
    EmptyBand,
    EmptyMode,
    DateFormat(String),
    DateInvalid(String),
    Time {
        field: TimeField,
        part: TimePart,
        raw: String,
    },
    FreqTx(f64),
    FreqRx(f64),
    CqZone(u32),
    ItuZone(u32),
    /// Identyfikator nadajnika poza zakresem `0..=9`.
    TxId(u8),
    /// Pasmo i częstotliwość (MHz) nie należą do siebie; tylko przy zmianie jednego z nich.
    BandFrequency {
        band: String,
        mhz: f64,
    },
}

impl QsoIssue {
    pub fn msg(&self) -> Msg {
        match self {
            Self::EmptyCallsign => Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN),
            Self::CallsignChars(v) => Msg::new(key::QSO_ISSUE_CALLSIGN_CHARS).arg("value", v),
            Self::EmptyBand => Msg::new(key::QSO_ISSUE_EMPTY_BAND),
            Self::EmptyMode => Msg::new(key::QSO_ISSUE_EMPTY_MODE),
            Self::DateFormat(v) => Msg::new(key::QSO_ISSUE_DATE_FORMAT).arg("value", v),
            Self::DateInvalid(v) => Msg::new(key::QSO_ISSUE_DATE_INVALID).arg("value", v),
            Self::Time { field, part, raw } => {
                let k = match (field, part) {
                    (TimeField::On, TimePart::Format) => key::QSO_ISSUE_TIME_ON_FORMAT,
                    (TimeField::On, TimePart::Hour) => key::QSO_ISSUE_TIME_ON_HOUR,
                    (TimeField::On, TimePart::Minute) => key::QSO_ISSUE_TIME_ON_MINUTE,
                    (TimeField::On, TimePart::Second) => key::QSO_ISSUE_TIME_ON_SECOND,
                    (TimeField::Off, TimePart::Format) => key::QSO_ISSUE_TIME_OFF_FORMAT,
                    (TimeField::Off, TimePart::Hour) => key::QSO_ISSUE_TIME_OFF_HOUR,
                    (TimeField::Off, TimePart::Minute) => key::QSO_ISSUE_TIME_OFF_MINUTE,
                    (TimeField::Off, TimePart::Second) => key::QSO_ISSUE_TIME_OFF_SECOND,
                };
                Msg::new(k).arg("value", raw)
            }
            Self::FreqTx(v) => Msg::new(key::QSO_ISSUE_FREQ_TX).arg("value", v),
            Self::FreqRx(v) => Msg::new(key::QSO_ISSUE_FREQ_RX).arg("value", v),
            Self::CqZone(v) => Msg::new(key::QSO_ISSUE_CQ_ZONE).arg("value", v),
            Self::ItuZone(v) => Msg::new(key::QSO_ISSUE_ITU_ZONE).arg("value", v),
            Self::TxId(v) => Msg::new(key::QSO_ISSUE_TX_ID).arg("value", v),
            Self::BandFrequency { band, mhz } => Msg::new(key::QSO_ISSUE_BAND_FREQUENCY)
                .arg("band", band)
                .arg("freq", mhz),
        }
    }
}

impl std::fmt::Display for QsoIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg().text(Language::En))
    }
}

impl std::error::Error for QsoIssue {}

/// Miękkie ostrzeżenia walidacyjne rekordu QSO (nie blokują zapisu)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QsoWarning {
    Iota(String),
    Sota(String),
    Pota(String),
    Wwff(String),
    Rda(String),
    Dok(String),
    /// Numer innego programu bez jego nazwy.
    Programme(String),
    /// POTA, SOTA, WWFF albo IOTA bez numeru.
    ProgrammeNumber(String),
}

impl QsoWarning {
    pub fn msg(&self) -> Msg {
        match self {
            Self::Iota(v) => Msg::new(key::QSO_WARNING_IOTA).arg("value", v),
            Self::Sota(v) => Msg::new(key::QSO_WARNING_SOTA).arg("value", v),
            Self::Pota(v) => Msg::new(key::QSO_WARNING_POTA).arg("value", v),
            Self::Wwff(v) => Msg::new(key::QSO_WARNING_WWFF).arg("value", v),
            Self::Rda(v) => Msg::new(key::QSO_WARNING_RDA).arg("value", v),
            Self::Dok(v) => Msg::new(key::QSO_WARNING_DOK).arg("value", v),
            Self::Programme(v) => Msg::new(key::QSO_WARNING_PROGRAMME).arg("value", v),
            Self::ProgrammeNumber(v) => Msg::new(key::QSO_WARNING_PROGRAMME_NUMBER).arg("value", v),
        }
    }
}

impl std::fmt::Display for QsoWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg().text(Language::En))
    }
}

/// Waliduje pojedyncze pole czasu w formacie HHMM lub HHMMSS.
/// Sprawdza format (długość 4/6, same cyfry) oraz zakresy: godzina 00–23,
/// minuty 00–59, sekundy 00–59 (tylko dla HHMMSS).
fn validate_time_field(raw: &str, field: TimeField) -> Result<(), QsoIssue> {
    let normalized = raw.trim().replace(':', "");
    let valid_len = normalized.len() == 4 || normalized.len() == 6;
    let valid_digits = normalized.chars().all(|c| c.is_ascii_digit());
    if !valid_len || !valid_digits {
        return Err(QsoIssue::Time {
            field,
            part: TimePart::Format,
            raw: raw.to_string(),
        });
    }

    let hh: u32 = normalized[0..2].parse().unwrap();
    let mm: u32 = normalized[2..4].parse().unwrap();
    if hh > 23 {
        return Err(QsoIssue::Time {
            field,
            part: TimePart::Hour,
            raw: raw.to_string(),
        });
    }
    if mm > 59 {
        return Err(QsoIssue::Time {
            field,
            part: TimePart::Minute,
            raw: raw.to_string(),
        });
    }
    if normalized.len() == 6 {
        let ss: u32 = normalized[4..6].parse().unwrap();
        if ss > 59 {
            return Err(QsoIssue::Time {
                field,
                part: TimePart::Second,
                raw: raw.to_string(),
            });
        }
    }
    Ok(())
}

/// Zwraca ostrzeżenie, jeśli niepusty napis nie pasuje do formatu IOTA (XX-NNN,
/// np. EU-001). Walidacja miękka — nie blokuje zapisu.
fn validate_iota_format(value: &str) -> Option<QsoWarning> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[A-Za-z]{2}-\d{3}$").unwrap());
    let trimmed = value.trim();
    if trimmed.is_empty() || re.is_match(trimmed) {
        None
    } else {
        Some(QsoWarning::Iota(value.to_string()))
    }
}

/// Zwraca ostrzeżenie, jeśli niepusty napis nie pasuje do formatu SOTA
/// (XX/YY-NNN, np. SP/TA-001). Walidacja miękka — nie blokuje zapisu.
fn validate_sota_format(value: &str) -> Option<QsoWarning> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9]{1,3}/[A-Za-z0-9]{2,3}-\d{3}$").unwrap());
    let trimmed = value.trim();
    if trimmed.is_empty() || re.is_match(trimmed) {
        None
    } else {
        Some(QsoWarning::Sota(value.to_string()))
    }
}

/// Zwraca ostrzeżenie, jeśli niepusty napis nie pasuje do formatu POTA (`POTARefList` w ADIF
/// 3.1.8: parki po przecinku, numer z 4 albo 5 cyfr, opcjonalna `@lokalizacja` ISO 3166-2).
/// Walidacja miękka — nie blokuje zapisu.
fn validate_pota_format(value: &str) -> Option<QsoWarning> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9]{1,4}-\d{4,5}(@[A-Za-z]{2}-[A-Za-z0-9]{1,3})?$").unwrap()
    });
    let parks = crate::core::award_refs::split_reference_list(value);
    if value.trim().is_empty() || (!parks.is_empty() && parks.iter().all(|p| re.is_match(p))) {
        None
    } else {
        Some(QsoWarning::Pota(value.to_string()))
    }
}

/// Zwraca ostrzeżenie, jeśli niepusty napis nie pasuje do formatu WWFF
/// (XXFF-NNNN, np. SPFF-0001). Walidacja miękka — nie blokuje zapisu.
fn validate_wwff_format(value: &str) -> Option<QsoWarning> {
    let trimmed = value.trim();
    let ok = trimmed.is_empty() || crate::core::awards::normalize_wwff_ref(trimmed).is_some();
    (!ok).then(|| QsoWarning::Wwff(value.to_string()))
}

/// Uwaga o formacie referencji wpisywanej w polu formularza; ta sama reguła co
/// [`QsoRecord::warnings`].
#[must_use]
pub fn reference_warning(
    program: crate::cluster::award_spots::AwardProgram,
    value: &str,
) -> Option<QsoWarning> {
    use crate::cluster::award_spots::AwardProgram;
    match program {
        AwardProgram::Pota => validate_pota_format(value),
        AwardProgram::Sota => validate_sota_format(value),
        AwardProgram::Wwff => validate_wwff_format(value),
    }
}

/// Uwaga o rejonie RDA spoza listy rejonów.
#[must_use]
pub fn rda_warning(value: &str) -> Option<QsoWarning> {
    let value = value.trim();
    let known = value.is_empty() || crate::core::awards::normalize_rda_ref(value).is_some();
    (!known).then(|| QsoWarning::Rda(value.to_string()))
}

/// Uwaga o DOK-u, który nie wygląda na DOK.
#[must_use]
pub fn dok_warning(value: &str) -> Option<QsoWarning> {
    use crate::core::special_fields::{Dok, dok_kind};
    let value = value.trim();
    let known = value.is_empty() || dok_kind(value) != Dok::Unknown;
    (!known).then(|| QsoWarning::Dok(value.to_string()))
}

/// Uwaga o numerze programu, którego nazwy nie podano: eksport ADIF go pominie. Program z
/// własnym polem nie jest zapisywany bez numeru.
#[must_use]
pub fn programme_warning(name: &str, number: &str) -> Option<QsoWarning> {
    let (name, number) = (name.trim(), number.trim());
    if number.is_empty() {
        let known = crate::core::special_fields::own_field(name);
        return known.map(|_| QsoWarning::ProgrammeNumber(name.to_uppercase()));
    }
    name.is_empty()
        .then(|| QsoWarning::Programme(number.to_string()))
}

impl QsoRecord {
    /// Tworzy nowy rekord QSO z podstawowymi parametrami
    pub fn new(
        callsign: impl Into<String>,
        band: impl Into<String>,
        mode: impl Into<String>,
    ) -> Self {
        let mode_str = mode.into().to_uppercase();
        let (rst_sent, rst_rcvd) = if matches!(
            mode_str.as_str(),
            "SSB" | "LSB" | "USB" | "FM" | "AM" | "DV" | "DMR" | "C4FM" | "DSTAR"
        ) {
            ("59".to_string(), "59".to_string())
        } else if matches!(
            mode_str.as_str(),
            "FT8"
                | "FT4"
                | "FT2"
                | "JS8"
                | "Q65"
                | "JT65"
                | "JT9"
                | "FST4"
                | "FST4W"
                | "WSPR"
                | "FREEDATA"
        ) {
            ("-10".to_string(), "-10".to_string())
        } else {
            ("599".to_string(), "599".to_string())
        };
        Self {
            callsign: callsign.into().to_uppercase(),
            band: band.into(),
            mode: mode_str,
            rst_sent,
            rst_rcvd,
            ..Default::default()
        }
    }

    /// Zwraca znormalizowany format daty YYYYMMDD dla ADIF
    pub fn adif_date(&self) -> String {
        self.qso_date.replace(['-', '.', '/'], "")
    }

    /// Zwraca znormalizowany format czasu HHMMSS lub HHMM dla ADIF
    pub fn adif_time(&self) -> String {
        self.time_on.replace(':', "")
    }

    /// Zwraca znormalizowaną tożsamość QSO (`QsoIdentity`).
    pub fn identity(&self) -> QsoIdentity {
        QsoIdentity::from_qso(self)
    }
}

/// UTC instant in seconds of a `YYYYMMDD` date and an `HHMM`/`HHMMSS` time (separators are
/// ignored); `None` when either part is not a valid ADIF value.
pub fn utc_epoch_seconds(date: &str, time: &str) -> Option<i64> {
    let date: String = date.chars().filter(char::is_ascii_digit).collect();
    let time: String = time.chars().filter(char::is_ascii_digit).collect();
    let date = jiff::civil::Date::strptime("%Y%m%d", &date).ok()?;
    let time = match time.len() {
        6 => jiff::civil::Time::strptime("%H%M%S", &time).ok()?,
        4 => jiff::civil::Time::strptime("%H%M", &time).ok()?,
        _ => return None,
    };
    jiff::tz::TimeZone::UTC
        .to_timestamp(date.to_datetime(time))
        .ok()
        .map(jiff::Timestamp::as_second)
}

/// Poziom precyzji znacznika czasu łączności (TIME_ON).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum QsoTimePrecision {
    Minute,
    Second,
}

/// Normalizuje parę (MODE, SUBMODE) do postaci kanonicznej dla tożsamości QSO.
///
/// Zasady:
/// - FT8/FT4/Q65/WSPR/MSK144: kanonicznie MODE = emisja cyfrowa, SUBMODE = None
///   (niezależnie od tego, czy źródło zapisało MODE=MFSK + SUBMODE=FT8, czy MODE=FT8).
/// - USB/LSB: kanonicznie MODE = "SSB", SUBMODE = Some("USB" / "LSB").
/// - CW-R/CWR/CW-REV/CW-L: transceivery i formaty CAT dla CW reverse normalizują się do MODE = "CW", SUBMODE = None.
/// - PCW: MODE = "CW", SUBMODE = Some("PCW").
/// - PSK31/BPSK31: MODE = "PSK", SUBMODE = Some("PSK31").
pub fn normalize_mode_and_submode(mode: &str, submode: Option<&str>) -> (String, Option<String>) {
    let m = mode.trim().to_uppercase();
    let s = submode.and_then(|sub| {
        let trimmed = sub.trim().to_uppercase();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });

    if m == "CW-R" || m == "CWR" || m == "CW-REV" || m == "CW-L" {
        return ("CW".to_string(), s);
    }
    if m == "USB" {
        return ("SSB".to_string(), Some("USB".to_string()));
    }
    if m == "LSB" {
        return ("SSB".to_string(), Some("LSB".to_string()));
    }
    if m == "PCW" {
        return ("CW".to_string(), Some("PCW".to_string()));
    }
    if m == "PSK31" || m == "BPSK31" {
        return ("PSK".to_string(), Some("PSK31".to_string()));
    }
    if matches!(m.as_str(), "FT8" | "FT4" | "Q65" | "WSPR" | "MSK144") {
        return (m, None);
    }

    if let Some((norm_mode, norm_sub)) =
        crate::core::adif::AdifEngine::normalize_mode_submode(&m, s.as_deref())
    {
        (norm_mode.to_string(), norm_sub.map(str::to_string))
    } else {
        (m, s)
    }
}

/// Emisja ADIF dla nazwy emisji podanej przez radio (`v1.6.0` 7A).
///
/// Radio zna wstęgę i szerokość (`CW-U`, `RTTY-L`, `FM-N`), a nie emisję cyfrową: z `DATA-U`,
/// `PKTUSB` ani `DIGU` nie wynika, czy to FT8, PSK31 czy SSTV. Dla takiej nazwy wynik to `None`
/// i emisję podaje operator.
#[must_use]
pub fn log_mode_of_radio(radio: &str) -> Option<&'static str> {
    let name: String = radio
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '_'))
        .collect();
    Some(match name.as_str() {
        "USB" | "ECSSUSB" => "USB",
        "LSB" | "ECSSLSB" => "LSB",
        "SSB" => "SSB",
        "FM" | "FMN" | "NFM" | "FMW" | "WFM" => "FM",
        "AM" | "AMN" | "AMS" | "SAM" | "SAL" | "SAH" => "AM",
        "FT8" => "FT8",
        "FT4" => "FT4",
        "JS8" => "JS8",
        "PSK" | "PSKR" | "PSKD" | "PSKDR" => "PSK",
        "PSK31" => "PSK31",
        "DV" | "DSTAR" => "DSTAR",
        "C4FM" => "C4FM",
        "FDV" | "FREEDV" => "FREEDV",
        name if name.starts_with("CW") => "CW",
        name if name.starts_with("RTTY") || name.starts_with("AFSK") => "RTTY",
        "FSK" | "FSKR" | "FSKD" | "FSKDR" | "FSKU" | "FSKL" => "RTTY",
        _ => return None,
    })
}

/// Emisja stacji do porównywania QSO, spotu i dekodu: jedna nazwa bez względu na to, czy podało ją
/// radio (`USB`, `CW-U`), spot (`SSB`, `PSK31`), czy import ADIF (`PSK` + `SUBMODE=PSK31`).
///
/// Liczona z [`normalize_mode_and_submode`]. Emisję z rodziny (`PSK`, `MFSK`, `DYNAMIC`) nazywa
/// `SUBMODE`, a wstęga z radia (`CW-U`, `RTTY-R`, `FM-N`) nie jest osobną emisją.
pub fn station_mode(mode: &str, submode: Option<&str>) -> String {
    // Najczęstsze nazwy są już kanoniczne (pełna przebudowa dyplomów liczy je dla każdego QSO).
    if submode.is_none() && matches!(mode, "CW" | "SSB" | "FT8" | "FT4" | "RTTY" | "FM" | "AM") {
        return mode.to_string();
    }
    let (mode, submode) = normalize_mode_and_submode(mode, submode);
    if matches!(mode.as_str(), "PSK" | "MFSK" | "DYNAMIC") {
        return submode.unwrap_or(mode);
    }
    // Hamlib, FlexRadio i TCI zapisują wstęgę bez kreski.
    match mode.as_str() {
        "CWU" | "CWL" | "CWN" => return "CW".to_string(),
        "FMN" | "NFM" => return "FM".to_string(),
        "AMN" => return "AM".to_string(),
        "RTTYR" => return "RTTY".to_string(),
        "PSK-R" | "PSKR" => return "PSK".to_string(),
        _ => {}
    }
    match mode.split_once('-') {
        Some((name @ ("CW" | "RTTY" | "FM" | "AM"), _)) => name.to_string(),
        _ => mode,
    }
}

/// Klucz jednoznaczności łączności (znormalizowana tożsamość QSO)
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QsoIdentity {
    pub callsign: String,
    pub band: String,
    pub freq_hz: Option<u64>,
    pub mode: String,
    pub submode: Option<String>,
    pub date: String,
    pub time: String,
    pub minute: String,
    pub precision: Option<QsoTimePrecision>,
}

impl QsoIdentity {
    /// Tworzy tożsamość QSO na podstawie podstawowych pól (zgodność wsteczna).
    pub fn from_fields(callsign: &str, band: &str, mode: &str, date: &str, time: &str) -> Self {
        Self::from_detailed_fields(callsign, band, None, mode, None, date, time)
    }

    /// Tworzy tożsamość QSO ze wszystkich istotnych pól kontaktu:
    /// znak, pasmo, częstotliwość (opcjonalnie w MHz), emisja, subemisja, data i czas.
    pub fn from_detailed_fields(
        callsign: &str,
        band: &str,
        freq: Option<f64>,
        mode: &str,
        submode: Option<&str>,
        date: &str,
        time: &str,
    ) -> Self {
        let callsign = callsign.trim().to_uppercase();
        let (mode, submode) = normalize_mode_and_submode(mode, submode);

        let freq_hz = freq.and_then(|f| {
            if f.is_finite() && f > 0.0 {
                Some((f * 1_000_000.0).round() as u64)
            } else {
                None
            }
        });

        let band_trimmed = band.trim().to_uppercase();
        let band = if band_trimmed.is_empty() {
            if let Some(hz) = freq_hz {
                if let Some(b) = crate::core::bandplan::get_band_by_freq(hz) {
                    b.name.to_uppercase()
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        } else {
            band_trimmed
        };

        let date_digits: String = date.chars().filter(char::is_ascii_digit).collect();
        let date = if date_digits.len() >= 8 {
            date_digits[..8].to_string()
        } else {
            format!("?{}", date.trim())
        };

        let time_digits: String = time.chars().filter(char::is_ascii_digit).collect();
        let (time, minute, precision) = if time_digits.len() >= 6 {
            (
                time_digits[..6].to_string(),
                time_digits[..4].to_string(),
                Some(QsoTimePrecision::Second),
            )
        } else if time_digits.len() == 4 || time_digits.len() == 5 {
            (
                time_digits[..4].to_string(),
                time_digits[..4].to_string(),
                Some(QsoTimePrecision::Minute),
            )
        } else {
            (
                format!("?{}", time.trim()),
                format!("?{}", time.trim()),
                None,
            )
        };

        Self {
            callsign,
            band,
            freq_hz,
            mode,
            submode,
            date,
            time,
            minute,
            precision,
        }
    }

    /// Tworzy kanoniczną tożsamość QSO bezpośrednio z rekordu `QsoRecord`.
    pub fn from_qso(qso: &QsoRecord) -> Self {
        Self::from_detailed_fields(
            &qso.callsign,
            &qso.band,
            qso.freq,
            &qso.mode,
            qso.submode.as_deref(),
            &qso.qso_date,
            &qso.time_on,
        )
    }

    /// Czy tożsamość posiada komplet wymaganych pól (nie zawiera braków ani znaków zapytania).
    pub fn is_complete(&self) -> bool {
        !self.callsign.is_empty()
            && !self.band.is_empty()
            && !self.mode.is_empty()
            && self.date.len() == 8
            && !self.date.starts_with('?')
            && self.precision.is_some()
            && !self.time.starts_with('?')
    }

    /// Zwraca kanoniczny klucz tekstowy w formacie v2 dla unikalnego indeksu SQLite lub `None`,
    /// gdy tożsamość jest niekompletna.
    pub fn canonical_key(&self) -> Option<String> {
        if !self.is_complete() {
            return None;
        }
        let time_tag = match self.precision {
            Some(QsoTimePrecision::Second) => format!("S{}", self.time),
            Some(QsoTimePrecision::Minute) => format!("M{}", self.time),
            None => return None,
        };
        let freq_str = self.freq_hz.map(|f| f.to_string()).unwrap_or_default();
        let submode_str = self.submode.as_deref().unwrap_or_default();

        Some(format!(
            "v2|{}|{}|{}|{}|{}|{}|{}",
            self.callsign, self.band, freq_str, self.mode, submode_str, self.date, time_tag
        ))
    }

    /// Sprawdza, czy klucz tożsamości jest w formacie v2.
    pub fn is_v2_key(key: &str) -> bool {
        key.starts_with("v2|")
    }
}

impl std::fmt::Display for QsoIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(key) = self.canonical_key() {
            write!(f, "{key}")
        } else {
            let freq_str = self
                .freq_hz
                .map(|freq| freq.to_string())
                .unwrap_or_default();
            let submode_str = self.submode.as_deref().unwrap_or_default();
            write!(
                f,
                "v2|{}|{}|{}|{}|{}|{}|?",
                self.callsign, self.band, freq_str, self.mode, submode_str, self.date
            )
        }
    }
}

impl QsoRecord {
    /// Centralna walidacja domenowa rekordu QSO. Zwraca `Ok(())` gdy rekord
    /// nadaje się do zapisania, lub `Err` z opisem pierwszego wykrytego błędu.
    /// Wywoływana przy zapisie z formularza, edycji i imporcie, aby uniemożliwić
    /// zapis błędnej daty, czasu, pasma, częstotliwości i stref.
    pub fn validate(&self) -> Result<(), QsoIssue> {
        let callsign = self.callsign.trim();
        if callsign.is_empty() {
            return Err(QsoIssue::EmptyCallsign);
        }
        if !callsign
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '/')
        {
            return Err(QsoIssue::CallsignChars(callsign.to_string()));
        }

        if self.band.trim().is_empty() {
            return Err(QsoIssue::EmptyBand);
        }
        if self.mode.trim().is_empty() {
            return Err(QsoIssue::EmptyMode);
        }

        let date = self.qso_date.trim().replace(['-', '.', '/'], "");
        if date.len() != 8 || !date.chars().all(|c| c.is_ascii_digit()) {
            return Err(QsoIssue::DateFormat(self.qso_date.clone()));
        }
        if jiff::civil::Date::strptime("%Y%m%d", &date).is_err() {
            return Err(QsoIssue::DateInvalid(self.qso_date.clone()));
        }

        validate_time_field(&self.time_on, TimeField::On)?;

        if let Some(ref toff) = self.time_off {
            validate_time_field(toff, TimeField::Off)?;
        }

        if let Some(f) = self.freq
            && (!f.is_finite() || f <= 0.0)
        {
            return Err(QsoIssue::FreqTx(f));
        }
        if let Some(f) = self.freq_rx
            && (!f.is_finite() || f < 0.0)
        {
            return Err(QsoIssue::FreqRx(f));
        }

        if let Some(cqz) = self.cqz
            && !(1..=40).contains(&cqz)
        {
            return Err(QsoIssue::CqZone(cqz));
        }
        if let Some(ituz) = self.ituz
            && !(1..=90).contains(&ituz)
        {
            return Err(QsoIssue::ItuZone(ituz));
        }
        if let Some(tx_id) = self.tx_id
            && tx_id > 9
        {
            return Err(QsoIssue::TxId(tx_id));
        }

        Ok(())
    }

    /// Zwraca miękkie ostrzeżenia walidacyjne (nie blokują zapisu). Służą do
    /// sygnalizowania wartości o podejrzanym formacie (IOTA/SOTA/POTA), które
    /// warto skorygować, ale które nie powinny uniemożliwiać zapisu.
    ///
    /// Walidowane są obie strony QSO (F-19): referencja stacji lokalnej
    /// (`my_sota_ref`, `my_pota_ref`) i referencja korespondenta (`sota_ref`,
    /// `pota_ref`). Kolejność jest deterministyczna: najpierw strona lokalna.
    pub fn warnings(&self) -> Vec<QsoWarning> {
        let mut warnings = Vec::new();
        if let Some(ref value) = self.iota
            && let Some(w) = validate_iota_format(value)
        {
            warnings.push(w);
        }
        for value in [&self.my_sota_ref, &self.sota_ref].into_iter().flatten() {
            if let Some(w) = validate_sota_format(value) {
                warnings.push(w);
            }
        }
        for value in [&self.my_pota_ref, &self.pota_ref].into_iter().flatten() {
            if let Some(w) = validate_pota_format(value) {
                warnings.push(w);
            }
        }
        for value in [&self.my_wwff_ref, &self.wwff_ref].into_iter().flatten() {
            warnings.extend(validate_wwff_format(value));
        }
        let text = |value: &Option<String>| value.as_deref().unwrap_or_default().to_string();
        if self
            .dxcc
            .is_some_and(|dxcc| crate::core::awards::RDA_ENTITIES.contains(&dxcc))
        {
            warnings.extend(rda_warning(&text(&self.cnty)));
        }
        let dok = crate::core::special_fields::extra(self, crate::core::special_fields::DOK_FIELD);
        warnings.extend(dok_warning(dok.unwrap_or_default()));
        warnings.extend(programme_warning(&text(&self.sig), &text(&self.sig_info)));
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_qso() -> QsoRecord {
        let mut q = QsoRecord::new("SP6INA", "20m", "CW");
        q.qso_date = "20260928".to_string();
        q.time_on = "1830".to_string();
        q.freq = Some(14.025);
        q
    }

    #[test]
    fn validate_accepts_valid_qso() {
        assert!(valid_qso().validate().is_ok());
    }

    #[test]
    fn validate_rejects_empty_callsign() {
        let mut q = valid_qso();
        q.callsign = "   ".to_string();
        assert_eq!(q.validate(), Err(QsoIssue::EmptyCallsign));
    }

    #[test]
    fn validate_rejects_bad_date() {
        let mut q = valid_qso();
        q.qso_date = "20261340".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::DateInvalid("20261340".to_string()))
        );
    }

    #[test]
    fn validate_rejects_bad_time() {
        let mut q = valid_qso();
        q.time_on = "12:3".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Format,
                raw: "12:3".to_string(),
            })
        );
    }

    #[test]
    fn validate_rejects_hour_out_of_range() {
        let mut q = valid_qso();
        q.time_on = "2460".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Hour,
                raw: "2460".to_string(),
            })
        );
    }

    #[test]
    fn validate_rejects_minute_out_of_range() {
        let mut q = valid_qso();
        q.time_on = "1860".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Minute,
                raw: "1860".to_string(),
            })
        );
    }

    #[test]
    fn validate_rejects_second_out_of_range() {
        let mut q = valid_qso();
        q.time_on = "183060".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Second,
                raw: "183060".to_string(),
            })
        );
    }

    #[test]
    fn validate_accepts_edge_times() {
        let mut q = valid_qso();
        q.time_on = "0000".to_string();
        q.time_off = Some("235959".to_string());
        assert!(q.validate().is_ok());
    }

    #[test]
    fn validate_rejects_nan_freq() {
        let mut q = valid_qso();
        q.freq = Some(f64::NAN);
        assert!(matches!(q.validate(), Err(QsoIssue::FreqTx(f)) if f.is_nan()));
    }

    #[test]
    fn validate_rejects_out_of_range_zone() {
        let mut q = valid_qso();
        q.cqz = Some(99);
        assert_eq!(q.validate(), Err(QsoIssue::CqZone(99)));
    }

    #[test]
    fn warnings_accepts_valid_refs() {
        let mut q = valid_qso();
        q.iota = Some("EU-001".to_string());
        q.sota_ref = Some("SP/TA-001".to_string());
        q.pota_ref = Some("SP-0001".to_string());
        assert_eq!(q.warnings(), [] as [QsoWarning; 0]);
    }

    #[test]
    fn warnings_flags_invalid_iota() {
        let mut q = valid_qso();
        q.iota = Some("EU12".to_string());
        let w = q.warnings();
        assert_eq!(w, vec![QsoWarning::Iota("EU12".to_string())]);
        assert!(w[0].to_string().contains("IOTA"));
    }

    #[test]
    fn warnings_flags_invalid_sota() {
        let mut q = valid_qso();
        q.sota_ref = Some("SPTA-001".to_string());
        assert_eq!(q.warnings(), vec![QsoWarning::Sota("SPTA-001".to_string())]);
    }

    #[test]
    fn warnings_flags_invalid_pota() {
        let mut q = valid_qso();
        q.pota_ref = Some("SP-001".to_string());
        assert_eq!(q.warnings(), vec![QsoWarning::Pota("SP-001".to_string())]);
    }

    /// ADIF 3.1.8 `POTARefList`: kilka parków, numer z 4 albo 5 cyfr, opcjonalna lokalizacja.
    #[test]
    fn v160_2c_a_list_of_pota_parks_is_a_valid_reference() {
        for good in [
            "US-0001,US-0002",
            "US-0001, us-0002",
            "US-12345",
            "US-4578@US-WY",
            "VE-5082@CA-AB,K-0817",
        ] {
            let mut q = valid_qso();
            q.pota_ref = Some(good.to_string());
            q.my_pota_ref = Some(good.to_string());
            assert_eq!(q.warnings(), [], "{good}");
        }
        for bad in [
            "US-0001,US-1",
            "US-0001;US-0002",
            "US-123456",
            "US-0001@",
            "US-0001@Wyoming",
            ",",
        ] {
            let mut q = valid_qso();
            q.pota_ref = Some(bad.to_string());
            assert_eq!(q.warnings(), [QsoWarning::Pota(bad.to_string())], "{bad}");
        }
    }

    #[test]
    fn warnings_ignore_empty_and_none() {
        let mut q = valid_qso();
        q.iota = Some("   ".to_string());
        q.sota_ref = None;
        q.pota_ref = Some(String::new());
        assert_eq!(q.warnings(), [] as [QsoWarning; 0]);
    }

    #[test]
    fn validate_reports_empty_callsign() {
        let mut q = valid_qso();
        q.callsign = String::new();
        assert_eq!(q.validate(), Err(QsoIssue::EmptyCallsign));
    }

    #[test]
    fn validate_reports_callsign_chars() {
        let mut q = valid_qso();
        q.callsign = "SP6INA@".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::CallsignChars("SP6INA@".to_string()))
        );
    }

    #[test]
    fn validate_reports_empty_band() {
        let mut q = valid_qso();
        q.band = "   ".to_string();
        assert_eq!(q.validate(), Err(QsoIssue::EmptyBand));
    }

    #[test]
    fn validate_reports_empty_mode() {
        let mut q = valid_qso();
        q.mode = String::new();
        assert_eq!(q.validate(), Err(QsoIssue::EmptyMode));
    }

    #[test]
    fn validate_reports_date_format() {
        let mut q = valid_qso();
        q.qso_date = "2026-09".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::DateFormat("2026-09".to_string()))
        );
    }

    #[test]
    fn validate_reports_date_invalid() {
        let mut q = valid_qso();
        q.qso_date = "20260230".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::DateInvalid("20260230".to_string()))
        );
    }

    #[test]
    fn validate_reports_time_on_format() {
        let mut q = valid_qso();
        q.time_on = "12:3".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Format,
                raw: "12:3".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_on_hour() {
        let mut q = valid_qso();
        q.time_on = "2400".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Hour,
                raw: "2400".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_on_minute() {
        let mut q = valid_qso();
        q.time_on = "1260".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Minute,
                raw: "1260".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_on_second() {
        let mut q = valid_qso();
        q.time_on = "123060".to_string();
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Second,
                raw: "123060".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_off_format() {
        let mut q = valid_qso();
        q.time_off = Some("99".to_string());
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Format,
                raw: "99".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_off_hour() {
        let mut q = valid_qso();
        q.time_off = Some("2500".to_string());
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Hour,
                raw: "2500".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_off_minute() {
        let mut q = valid_qso();
        q.time_off = Some("1265".to_string());
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Minute,
                raw: "1265".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_time_off_second() {
        let mut q = valid_qso();
        q.time_off = Some("123075".to_string());
        assert_eq!(
            q.validate(),
            Err(QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Second,
                raw: "123075".to_string(),
            })
        );
    }

    #[test]
    fn validate_reports_freq_tx() {
        let mut q = valid_qso();
        q.freq = Some(0.0);
        assert_eq!(q.validate(), Err(QsoIssue::FreqTx(0.0)));
    }

    #[test]
    fn validate_reports_freq_rx() {
        let mut q = valid_qso();
        q.freq_rx = Some(-1.0);
        assert_eq!(q.validate(), Err(QsoIssue::FreqRx(-1.0)));
    }

    #[test]
    fn validate_reports_cq_zone() {
        let mut q = valid_qso();
        q.cqz = Some(41);
        assert_eq!(q.validate(), Err(QsoIssue::CqZone(41)));
    }

    #[test]
    fn validate_reports_itu_zone() {
        let mut q = valid_qso();
        q.ituz = Some(91);
        assert_eq!(q.validate(), Err(QsoIssue::ItuZone(91)));
    }

    #[test]
    fn issue_messages_have_no_unsubstituted_placeholders() {
        let sample_issues = [
            QsoIssue::EmptyCallsign,
            QsoIssue::CallsignChars("SP6INA/P".to_string()),
            QsoIssue::EmptyBand,
            QsoIssue::EmptyMode,
            QsoIssue::DateFormat("2026-09".to_string()),
            QsoIssue::DateInvalid("20260230".to_string()),
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Format,
                raw: "12:3".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Hour,
                raw: "2500".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Minute,
                raw: "1260".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Second,
                raw: "123060".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Format,
                raw: "99".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Hour,
                raw: "2500".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Minute,
                raw: "1260".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Second,
                raw: "123060".to_string(),
            },
            QsoIssue::FreqTx(0.0),
            QsoIssue::FreqRx(-1.0),
            QsoIssue::CqZone(45),
            QsoIssue::ItuZone(95),
        ];

        let sample_warnings = [
            QsoWarning::Iota("EU-9999".to_string()),
            QsoWarning::Sota("SP/TA-9999".to_string()),
            QsoWarning::Pota("SP-9999".to_string()),
        ];

        for lang in Language::ALL {
            for issue in &sample_issues {
                let text = issue.msg().text(lang);
                assert!(
                    !text.contains('{') && !text.contains('}'),
                    "Unsubstituted placeholder in issue {issue:?} for language {lang:?}: '{text}'"
                );
            }
            for warning in &sample_warnings {
                let text = warning.msg().text(lang);
                assert!(
                    !text.contains('{') && !text.contains('}'),
                    "Unsubstituted placeholder in warning {warning:?} for language {lang:?}: '{text}'"
                );
            }
        }
    }

    #[test]
    fn qso_issue_display_is_english() {
        let sample_issues = [
            QsoIssue::EmptyCallsign,
            QsoIssue::CallsignChars("SP6INA/P".to_string()),
            QsoIssue::EmptyBand,
            QsoIssue::EmptyMode,
            QsoIssue::DateFormat("2026-09".to_string()),
            QsoIssue::DateInvalid("20260230".to_string()),
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Format,
                raw: "12:3".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Hour,
                raw: "2500".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Minute,
                raw: "1260".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::On,
                part: TimePart::Second,
                raw: "123060".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Format,
                raw: "99".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Hour,
                raw: "2500".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Minute,
                raw: "1260".to_string(),
            },
            QsoIssue::Time {
                field: TimeField::Off,
                part: TimePart::Second,
                raw: "123060".to_string(),
            },
            QsoIssue::FreqTx(0.0),
            QsoIssue::FreqRx(-1.0),
            QsoIssue::CqZone(45),
            QsoIssue::ItuZone(95),
        ];

        for issue in &sample_issues {
            let display_text = issue.to_string();
            assert_eq!(display_text, issue.msg().text(Language::En));
            assert!(
                !display_text.contains('{') && !display_text.contains('}'),
                "Display for {issue:?} contains unformatted placeholder: '{display_text}'"
            );
        }

        let sample_warnings = [
            QsoWarning::Iota("EU-9999".to_string()),
            QsoWarning::Sota("SP/TA-9999".to_string()),
            QsoWarning::Pota("SP-9999".to_string()),
        ];
        for warning in &sample_warnings {
            let display_text = warning.to_string();
            assert_eq!(display_text, warning.msg().text(Language::En));
            assert!(
                !display_text.contains('{') && !display_text.contains('}'),
                "Display for {warning:?} contains unformatted placeholder: '{display_text}'"
            );
        }
    }

    #[test]
    fn qso_issue_implements_error() {
        let issue = QsoIssue::EmptyCallsign;
        let err: &dyn std::error::Error = &issue;
        assert!(err.source().is_none());
        let boxed: Box<dyn std::error::Error> = Box::new(issue);
        assert_eq!(boxed.to_string(), "callsign cannot be empty");
    }
}
