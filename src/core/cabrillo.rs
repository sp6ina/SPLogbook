// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Generator plików w formacie Cabrillo v3.0 dla zawodów krótkofalarskich.

use crate::core::contest_rules::ContestError;
use crate::core::qso::QsoRecord;
use jiff::civil::Date;
use std::fmt::Write;

/// Kategoria operatora w specyfikacji WWROF Cabrillo 3.0: `SINGLE-OP`, `MULTI-OP`, `CHECKLOG`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CabrilloOperatorCategory {
    #[default]
    SingleOp,
    MultiOp,
    Checklog,
}

impl CabrilloOperatorCategory {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::SingleOp => "SINGLE-OP",
            Self::MultiOp => "MULTI-OP",
            Self::Checklog => "CHECKLOG",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("SINGLE-OP") || t.eq_ignore_ascii_case("SINGLE") {
            Some(Self::SingleOp)
        } else if t.eq_ignore_ascii_case("MULTI-OP") || t.eq_ignore_ascii_case("MULTI") {
            Some(Self::MultiOp)
        } else if t.eq_ignore_ascii_case("CHECKLOG") {
            Some(Self::Checklog)
        } else {
            None
        }
    }
}

/// Kategoria nadajnika dla zawodów krótkofalarskich w formacie Cabrillo 3.0: `ONE`, `TWO`, `UNLIMITED`.
/// UWAGA: Wartość `MULTI` nie istnieje w specyfikacji Cabrillo dla nadajnika — kategoria Multi-Op
/// należy wyłącznie do `CATEGORY-OPERATOR`, a nie do `CATEGORY-TRANSMITTER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CabrilloTransmitterCategory {
    #[default]
    One,
    Two,
    Limited,
    Unlimited,
    Swl,
}

impl CabrilloTransmitterCategory {
    /// CQ WPX: czy ta kategoria numeruje każde pasmo osobno.
    #[must_use]
    pub const fn numbers_per_band(self) -> bool {
        matches!(self, Self::Two | Self::Unlimited)
    }

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::One => "ONE",
            Self::Two => "TWO",
            Self::Limited => "LIMITED",
            Self::Unlimited => "UNLIMITED",
            Self::Swl => "SWL",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("ONE") || t.eq_ignore_ascii_case("SINGLE") {
            Some(Self::One)
        } else if t.eq_ignore_ascii_case("TWO") || t.eq_ignore_ascii_case("MULTI-TWO") {
            Some(Self::Two)
        } else if t.eq_ignore_ascii_case("LIMITED") {
            Some(Self::Limited)
        } else if t.eq_ignore_ascii_case("SWL") {
            Some(Self::Swl)
        } else if t.eq_ignore_ascii_case("UNLIMITED")
            || t.eq_ignore_ascii_case("MULTI-MULTI")
            || t.eq_ignore_ascii_case("MULTI-UNLIMITED")
        {
            Some(Self::Unlimited)
        } else {
            None
        }
    }
}

/// Kolumna identyfikatora nadajnika `t` w wierszu `QSO:` (`v1.5.0` #7, WWROF Cabrillo v3:
/// `t` to 0 albo 1, używane w M/2 i CQWW M/S, „Not used in single-op or M/M”).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxColumn {
    /// Bez kolumny (single-op, `LIMITED`, `SWL`, `UNLIMITED` = M/M); `tx_id` w QSO pomijany.
    Absent,
    /// `TWO` (M/2): każde QSO musi mieć `tx_id` 0 albo 1.
    Required,
    /// `ONE` + `MULTI-OP` (CQWW M/S): kolumna, gdy wszystkie QSO mają `tx_id`; żadne — bez
    /// kolumny; część — błąd.
    WhenComplete,
}

/// Reguła kolumny `t` dla kategorii nadajnika i operatora.
#[must_use]
pub const fn transmitter_column(
    transmitter: CabrilloTransmitterCategory,
    operator: CabrilloOperatorCategory,
) -> TxColumn {
    match (transmitter, operator) {
        (CabrilloTransmitterCategory::Two, _) => TxColumn::Required,
        (CabrilloTransmitterCategory::One, CabrilloOperatorCategory::MultiOp) => {
            TxColumn::WhenComplete
        }
        _ => TxColumn::Absent,
    }
}

/// Identyfikatory nadajnika do kolumny `t` w kolejności `qsos` (`None` = bez kolumny).
/// Fail-closed: brak `tx_id` tam, gdzie jest wymagany, i wartość spoza 0/1 to błąd z
/// nazwą korespondenta.
pub fn transmitter_ids(
    column: TxColumn,
    transmitter: CabrilloTransmitterCategory,
    qsos: &[QsoRecord],
) -> Result<Option<Vec<u8>>, ContestError> {
    match column {
        TxColumn::Absent => return Ok(None),
        TxColumn::WhenComplete if qsos.iter().all(|q| q.tx_id.is_none()) => return Ok(None),
        TxColumn::Required | TxColumn::WhenComplete => {}
    }
    let mut ids = Vec::with_capacity(qsos.len());
    for qso in qsos {
        match qso.tx_id {
            Some(id @ (0 | 1)) => ids.push(id),
            Some(other) => {
                return Err(ContestError::InvalidContestExchange {
                    contest: "Cabrillo",
                    detail: format!(
                        "{}: transmitter ID {other} must be 0 or 1",
                        qso.callsign.trim()
                    ),
                });
            }
            None => {
                return Err(ContestError::MissingTransmitterId(format!(
                    "{}: {}",
                    transmitter.as_str(),
                    qso.callsign.trim()
                )));
            }
        }
    }
    Ok(Some(ids))
}

/// Numer nadany w QSO CQ WPX; `None` — nie zapisano żadnego.
fn cqwpx_serial(qso: &QsoRecord) -> Result<Option<u32>, ContestError> {
    // `10B.1a` (`C-08`): nienumeryczny `stx_string` i numer 0 to błąd (numeracja od 001),
    // a nie rekord cicho pominięty w kontroli kolejności.
    let serial = match qso.stx_string.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => Some(text.parse::<u32>().map_err(|_| {
            ContestError::InvalidSerialNumber(format!(
                "{}: serial number '{}' is not a number",
                qso.callsign.trim(),
                text.escape_debug()
            ))
        })?),
        _ => qso.stx,
    };
    if serial == Some(0) {
        return Err(ContestError::InvalidSerialNumber(format!(
            "{}: serial number 0 (CQ WPX serials start at 001)",
            qso.callsign.trim()
        )));
    }
    Ok(serial)
}

/// Sprawdza numery nadane w CQ WPX (`qsos` w kolejności chronologicznej).
/// - `per_band == false` (jeden operator, M/S): jedna rosnąca numeracja od 001.
/// - `per_band == true` (M/2, M/U, M/D): osobna rosnąca numeracja na każdym paśmie.
pub fn validate_cqwpx_serial_policy(
    per_band: bool,
    qsos: &[QsoRecord],
) -> Result<(), ContestError> {
    let mut previous: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for qso in qsos {
        let Some(serial) = cqwpx_serial(qso)? else {
            continue;
        };
        let band = if per_band {
            qso.band.trim().to_ascii_lowercase()
        } else {
            String::new()
        };
        if let Some(prev) = previous.insert(band, serial)
            && serial <= prev
        {
            return Err(ContestError::InvalidSerialNumber(format!(
                "Non-monotonic serial sequence: previous {prev}, current {serial} ({})",
                qso.callsign.trim()
            )));
        }
    }
    Ok(())
}

/// Czy numery nadane w sesji CQ WPX rosną tak, jak wymaga regulamin. QSO z tej samej minuty mogą
/// stać w dzienniku w dowolnej kolejności. Inne zawody nie są sprawdzane.
pub fn check_sent_serials(
    session: &crate::core::contest_session::ContestSession,
    qsos: &[QsoRecord],
) -> Result<(), ContestError> {
    if !session.contest_id.starts_with("CQ-WPX") {
        return Ok(());
    }
    let mut ordered = qsos.to_vec();
    ordered.sort_by_cached_key(|qso| {
        let (date, time, id) = canonical_qso_sort_key(qso);
        (date, time, cqwpx_serial(qso).ok().flatten(), id)
    });
    validate_cqwpx_serial_policy(session.numbers_per_band(), &ordered)
}

/// Formatuje i waliduje raport RST dla logu Cabrillo bez fałszowania wartości użytkownika.
/// - Jeśli pole RST jest puste, stosowany jest domyślny raport (599 dla CW/RY/DG, 59 dla PH/FM).
/// - Jeśli pole zawiera wartość użytkownika (np. 57, 579, 559, 51), jest ona zachowywana.
/// - Jeśli wartość zawiera niedozwolone znaki (nie-cyfry) lub nieprawidłową długość, zwracany jest błąd.
pub fn format_and_validate_rst(raw: &str, cab_mode: &str) -> Result<String, ContestError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(match cab_mode {
            "CW" | "RY" | "DG" => "599".to_string(),
            _ => "59".to_string(),
        });
    }

    // D6: emisje cyfrowe (FT8, FT4…) wymieniają raport w dB ze znakiem, np. `-10`, `+05`.
    if cab_mode == "DG" && is_signed_db_report(trimmed) {
        return Ok(trimmed.to_string());
    }

    if !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!("Malformed RST '{trimmed}': contains non-digit characters"),
        });
    }

    match cab_mode {
        "CW" | "RY" | "DG" => {
            if trimmed.len() < 2 || trimmed.len() > 3 {
                return Err(ContestError::InvalidContestExchange {
                    contest: "Cabrillo",
                    detail: format!(
                        "Malformed RST '{trimmed}': expected 2 or 3 digits for {cab_mode}"
                    ),
                });
            }
        }
        _ => {
            // Raport 3-cyfrowy w emisji fonicznej jest normalizowany do `59`.
            if trimmed.len() == 3 && trimmed.starts_with("59") {
                return Ok(trimmed[..2].to_string());
            }
            if trimmed.len() != 2 {
                return Err(ContestError::InvalidContestExchange {
                    contest: "Cabrillo",
                    detail: format!("Malformed RS '{trimmed}': expected 2 digits for {cab_mode}"),
                });
            }
        }
    }

    Ok(trimmed.to_string())
}

/// Raport w dB ze znakiem (`-24`, `+05`, `-5`): znak i 1–2 cyfry, wartość bezwzględna do 50.
fn is_signed_db_report(text: &str) -> bool {
    let Some(digits) = text.strip_prefix(['-', '+']) else {
        return false;
    };
    (1..=2).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits.parse::<u32>().is_ok_and(|db| db <= 50)
}

/// Ustala wymianę nadawaną (STX) z zachowaniem ścisłego priorytetu:
/// 1. `stx_string` (jeśli niepusty po trim);
/// 2. `stx` (np. `{stx:03}`);
/// 3. `fallback_index` (np. `format!("{fallback_index:03}")`).
pub fn resolve_sent_exchange(qso: &QsoRecord, fallback_index: usize) -> String {
    if let Some(ref s) = qso.stx_string {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(stx) = qso.stx {
        return format!("{stx:03}");
    }
    format!("{fallback_index:03}")
}

/// Ustala wymianę odebraną (SRX) z zachowaniem priorytetu:
/// 1. `srx_string` (jeśli niepusty po trim);
/// 2. `srx` (np. `{srx:03}`);
/// 3. fallback (domyślnie "001").
pub fn resolve_rcvd_exchange(qso: &QsoRecord, default_fallback: &str) -> String {
    if let Some(ref s) = qso.srx_string {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(srx) = qso.srx {
        return format!("{srx:03}");
    }
    default_fallback.to_string()
}

/// Najdłuższa wymiana w wierszu `QSO:` (`v1.5.0` #7, O3): kolumny wymiany mają szerokość
/// `max(6, najdłuższa)`, a pola rozdziela spacja (WWROF: szerokość nie jest ustalona).
pub const MAX_EXCHANGE_LEN: usize = 32;
/// Najmniejsza szerokość kolumny wymiany (dotychczasowy układ, bajt w bajt).
const MIN_EXCHANGE_WIDTH: usize = 6;

/// Wymiana po walidacji: niepusta po `trim()`, drukowalne ASCII (0x20..=0x7E), najwyżej
/// [`MAX_EXCHANGE_LEN`] znaków.
fn checked_exchange(raw: &str, his_call: &str, side: &str) -> Result<String, ContestError> {
    let text = raw.trim();
    let problem = if text.is_empty() {
        Some("is empty".to_string())
    } else if !text.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        Some("must be printable ASCII".to_string())
    } else if text.len() > MAX_EXCHANGE_LEN {
        Some(format!("exceeds {MAX_EXCHANGE_LEN} characters"))
    } else {
        None
    };
    match problem {
        Some(problem) => Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!(
                "{his_call}: {side} exchange '{}' {problem}",
                text.escape_debug()
            ),
        }),
        None => Ok(text.to_string()),
    }
}

/// Znak w wierszu `QSO:` / nagłówku (`10B.1a`, `C-06`): 1..=13 bajtów, wyłącznie drukowalne
/// ASCII bez białych znaków (`0x21..=0x7E`) — CR/LF/TAB/spacja łamałyby kolumny i strukturę
/// pliku (np. `SP1\nEND-OF-LOG`).
fn is_cabrillo_call(call: &str) -> bool {
    (1..=13).contains(&call.len()) && call.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

/// Pole nagłówka Cabrillo bez znaków sterujących (`10B.1a`, `C-06`, fail-closed): CR/LF
/// wstrzyknęłyby własne wiersze (`END-OF-LOG:`, `QSO:`). `breaks_allowed` — pole dzielone na
/// słowa (`SOAPBOX`, `OPERATORS`), w którym CR/LF/TAB są tylko separatorami słów.
fn check_header_text(tag: &str, value: &str, breaks_allowed: bool) -> Result<(), ContestError> {
    let bad = value
        .chars()
        .any(|c| c.is_control() && !(breaks_allowed && c.is_whitespace()));
    if bad {
        return Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!(
                "{tag}: '{}' must not contain control characters (CR, LF, TAB)",
                value.escape_debug()
            ),
        });
    }
    Ok(())
}

/// Pola wiersza `QSO:` po walidacji.
struct QsoLine {
    freq: String,
    mode: &'static str,
    date: String,
    time: String,
    my_call: String,
    my_rst: String,
    my_exch: String,
    his_call: String,
    his_rst: String,
    his_exch: String,
}

/// Waliduje pola wiersza `QSO:` (Cabrillo 3.0): częstotliwość, emisja, data i czas UTC, znaki,
/// raporty i wymiany. Data i czas są walidowane — nigdy nie są brane z zegara.
fn qso_line(
    my_callsign: &str,
    qso: &QsoRecord,
    my_exch: &str,
    his_exch: &str,
) -> Result<QsoLine, ContestError> {
    let my_call = my_callsign.trim();
    if !is_cabrillo_call(my_call) {
        return Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!(
                "station callsign '{}' must be 1..=13 printable ASCII characters without spaces",
                my_call.escape_debug()
            ),
        });
    }
    let his_call = qso.callsign.trim();
    if !is_cabrillo_call(his_call) {
        return Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!(
                "worked callsign '{}' must be 1..=13 printable ASCII characters without spaces",
                his_call.escape_debug()
            ),
        });
    }
    let my_exch = checked_exchange(my_exch, his_call, "sent")?;
    let his_exch = checked_exchange(his_exch, his_call, "received")?;
    let freq = cabrillo_frequency(qso)?;
    let with_call = |err: ContestError| match err {
        ContestError::InvalidQsoTimestamp { detail, .. } => ContestError::InvalidQsoTimestamp {
            callsign: qso.callsign.clone(),
            detail,
        },
        other => other,
    };
    let date = format_and_validate_cabrillo_date(&qso.qso_date).map_err(with_call)?;
    let time = format_and_validate_cabrillo_time(&qso.time_on).map_err(with_call)?;
    let mode = cabrillo_mode(&qso.mode);
    let my_rst = format_and_validate_rst(&qso.rst_sent, mode)?;
    let his_rst = format_and_validate_rst(&qso.rst_rcvd, mode)?;
    Ok(QsoLine {
        freq,
        mode,
        date,
        time,
        my_call: my_call.to_string(),
        my_rst,
        my_exch,
        his_call: his_call.to_string(),
        his_rst,
        his_exch,
    })
}

/// Zapisuje wiersze `QSO:` z kolumnami wymiany o szerokości `max(6, najdłuższa)` (osobno
/// nadanej i odebranej) i opcjonalną kolumną `t` (identyfikator nadajnika).
fn write_qso_lines(out: &mut String, lines: &[QsoLine], tx_ids: Option<&[u8]>) {
    let sent_width = lines
        .iter()
        .map(|l| l.my_exch.len())
        .fold(MIN_EXCHANGE_WIDTH, usize::max);
    let rcvd_width = lines
        .iter()
        .map(|l| l.his_exch.len())
        .fold(MIN_EXCHANGE_WIDTH, usize::max);
    for (n, l) in lines.iter().enumerate() {
        let _ = write!(
            out,
            "QSO: {:>5} {:2} {} {} {:13} {:3} {:sent_width$} {:13} {:3} {:rcvd_width$}",
            l.freq,
            l.mode,
            l.date,
            l.time,
            l.my_call,
            l.my_rst,
            l.my_exch,
            l.his_call,
            l.his_rst,
            l.his_exch
        );
        if let Some(t) = tx_ids.and_then(|ids| ids.get(n)) {
            let _ = write!(out, " {t}");
        }
        out.push('\n');
    }
}

/// Dane wejściowe do wygenerowania raportu zawodów w formacie Cabrillo 3.0.
#[derive(Debug, Clone)]
pub struct CabrilloInput<'a> {
    pub contest_name: &'a str,
    pub callsign: &'a str,
    pub operator: &'a str,
    pub city: &'a str,
    pub country: &'a str,
    pub claimed_score: u32,
    pub qsos: &'a [QsoRecord],
    pub transmitter_category: Option<CabrilloTransmitterCategory>,
    pub operator_category: Option<CabrilloOperatorCategory>,
}

/// Mapuje emisję QSO na kanoniczny kod Cabrillo 3.0: `CW`, `PH`, `FM`, `RY`, `DG`.
pub fn cabrillo_mode(mode: &str) -> &'static str {
    let m = mode.trim().to_ascii_uppercase();
    match m.as_str() {
        "CW" | "CW-R" => "CW",
        "SSB" | "USB" | "LSB" | "AM" => "PH",
        "FM" => "FM",
        "RTTY" | "RY" => "RY",
        "FT8" | "FT4" | "PSK" | "PSK31" | "PSK63" | "JT65" | "JT9" | "MFSK" | "JS8" | "DIGI" => {
            "DG"
        }
        _ => {
            if m.contains("SSB") || m.contains("PHONE") {
                "PH"
            } else if m.contains("RTTY") {
                "RY"
            } else if m.contains("CW") {
                "CW"
            } else if m.contains("FM") {
                "FM"
            } else {
                // Pozostałe emisje (OLIVIA, CONTESTIA, VARA, MFSK…) są cyfrowe.
                "DG"
            }
        }
    }
}

/// Oznaczenia pasm od 50 MHz w polu częstotliwości Cabrillo 3.0 (WWROF) i zakresy w MHz.
const CABRILLO_VHF_BANDS: &[(f64, f64, &str, &str)] = &[
    (50.0, 54.0, "6m", "50"),
    (69.9, 70.5, "4m", "70"),
    (144.0, 148.0, "2m", "144"),
    (219.0, 225.0, "1.25m", "222"),
    (420.0, 450.0, "70cm", "432"),
    (902.0, 928.0, "33cm", "902"),
    (1240.0, 1300.0, "23cm", "1.2G"),
    (2300.0, 2450.0, "13cm", "2.3G"),
    (3300.0, 3500.0, "9cm", "3.4G"),
    (5650.0, 5925.0, "6cm", "5.7G"),
    (10000.0, 10500.0, "3cm", "10G"),
    (24000.0, 24250.0, "1.25cm", "24G"),
    (47000.0, 47200.0, "6mm", "47G"),
    (75500.0, 81000.0, "4mm", "75G"),
    (119_980.0, 123_000.0, "2.5mm", "122G"),
    (134_000.0, 149_000.0, "2mm", "134G"),
    (241_000.0, 250_000.0, "1mm", "241G"),
    (300_000.0, f64::INFINITY, "submm", "LIGHT"),
];

/// Pole częstotliwości wiersza `QSO:` (Cabrillo 3.0, H-16): poniżej 50 MHz kHz, od 50 MHz
/// oznaczenie pasma (`50`, `144`, `432`, `1.2G`, `2.3G`, …, `LIGHT`) — z częstotliwości,
/// a bez niej z nazwy pasma.
pub fn cabrillo_frequency(qso: &QsoRecord) -> Result<String, ContestError> {
    let mhz = qso.freq.filter(|f| f.is_finite() && *f > 0.0);
    if let Some(mhz) = mhz {
        if mhz < 50.0 {
            return Ok(((mhz * 1000.0).round() as u64).to_string());
        }
        if let Some((_, _, _, designator)) = CABRILLO_VHF_BANDS
            .iter()
            .find(|(low, high, _, _)| (*low..=*high).contains(&mhz))
        {
            return Ok((*designator).to_string());
        }
    }
    let band = qso.band.trim().to_ascii_lowercase();
    if let Some((_, _, _, designator)) = CABRILLO_VHF_BANDS
        .iter()
        .find(|(_, _, name, _)| *name == band)
    {
        return Ok((*designator).to_string());
    }
    match mhz {
        Some(mhz) => Ok(((mhz * 1000.0).round() as u64).to_string()),
        None => Ok(band_to_cabrillo_freq(&qso.band)?.to_string()),
    }
}

/// Zwraca domyślną częstotliwość w kHz (lub MHz dla pasm VHF/UHF) dla danego pasma w Cabrillo.
///
/// Nieznane pasmo jest jawnym błędem: żadne QSO nie może po cichu zostać zaliczone na 20 m.
pub fn band_to_cabrillo_freq(band: &str) -> Result<u64, ContestError> {
    let b = band.trim().to_ascii_lowercase();
    let khz = match b.as_str() {
        "160m" => 1800,
        "80m" => 3500,
        "60m" => 5350,
        "40m" => 7000,
        "30m" => 10100,
        "20m" => 14000,
        "17m" => 18068,
        "15m" => 21000,
        "12m" => 24890,
        "10m" => 28000,
        "6m" => 50,
        "4m" => 70,
        "2m" => 144,
        "1.25m" => 222,
        "70cm" => 432,
        "33cm" => 902,
        "23cm" => 1296,
        "13cm" => 2300,
        "9cm" => 3400,
        "6cm" => 5760,
        "3cm" => 10368,
        "1.25cm" => 24048,
        "6mm" => 47088,
        "4mm" => 75500,
        "2.5mm" => 122_000,
        "2mm" => 134_000,
        "1mm" => 241_000,
        _ => {
            return Err(ContestError::InvalidContestExchange {
                contest: "Cabrillo",
                detail: format!("unknown band '{band}' cannot be mapped to a Cabrillo frequency"),
            });
        }
    };
    Ok(khz)
}

/// Waliduje i formatuje datę łączności dla Cabrillo v3.0 (`YYYY-MM-DD`).
/// Akceptuje formaty `YYYYMMDD` oraz `YYYY-MM-DD`, weryfikując poprawność daty kalendarzowej.
/// Nigdy nie podstawia bieżącego czasu zegara systemowego (Fail-Closed).
pub fn format_and_validate_cabrillo_date(raw: &str) -> Result<String, ContestError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ContestError::InvalidQsoTimestamp {
            callsign: String::new(),
            detail: "missing QSO date (expected YYYYMMDD or YYYY-MM-DD)".to_string(),
        });
    }

    let parsed = if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Date::strptime("%Y%m%d", trimmed).ok()
    } else if trimmed.len() == 10 {
        let bytes = trimmed.as_bytes();
        if bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes[0..4].iter().all(u8::is_ascii_digit)
            && bytes[5..7].iter().all(u8::is_ascii_digit)
            && bytes[8..10].iter().all(u8::is_ascii_digit)
        {
            Date::strptime("%Y-%m-%d", trimmed).ok()
        } else {
            None
        }
    } else {
        None
    };

    match parsed {
        Some(date) => Ok(date.strftime("%Y-%m-%d").to_string()),
        None => Err(ContestError::InvalidQsoTimestamp {
            callsign: String::new(),
            detail: format!("invalid QSO date '{trimmed}' (expected valid YYYYMMDD or YYYY-MM-DD)"),
        }),
    }
}

/// Waliduje i formatuje czas łączności (UTC) dla Cabrillo v3.0 (`HHMM`).
/// Akceptuje formaty `HHMM`, `HHMMSS`, `HH:MM` oraz `HH:MM:SS` z walidacją zakresów
/// (`HH < 24`, `MM < 60`, `SS < 60`). Nigdy nie podstawia bieżącego czasu zegara (Fail-Closed).
pub fn format_and_validate_cabrillo_time(raw: &str) -> Result<String, ContestError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ContestError::InvalidQsoTimestamp {
            callsign: String::new(),
            detail: "missing QSO time (expected HHMM, HHMMSS, HH:MM or HH:MM:SS)".to_string(),
        });
    }

    let digits = match trimmed.len() {
        4 if trimmed.bytes().all(|b| b.is_ascii_digit()) => trimmed.to_string(),
        6 if trimmed.bytes().all(|b| b.is_ascii_digit()) => trimmed.to_string(),
        5 => {
            let b = trimmed.as_bytes();
            if b[2] == b':'
                && b[0..2].iter().all(u8::is_ascii_digit)
                && b[3..5].iter().all(u8::is_ascii_digit)
            {
                format!("{}{}", &trimmed[0..2], &trimmed[3..5])
            } else {
                return Err(ContestError::InvalidQsoTimestamp {
                    callsign: String::new(),
                    detail: format!(
                        "invalid QSO time '{trimmed}' (expected HHMM, HHMMSS, HH:MM or HH:MM:SS)"
                    ),
                });
            }
        }
        8 => {
            let b = trimmed.as_bytes();
            if b[2] == b':'
                && b[5] == b':'
                && b[0..2].iter().all(u8::is_ascii_digit)
                && b[3..5].iter().all(u8::is_ascii_digit)
                && b[6..8].iter().all(u8::is_ascii_digit)
            {
                format!("{}{}{}", &trimmed[0..2], &trimmed[3..5], &trimmed[6..8])
            } else {
                return Err(ContestError::InvalidQsoTimestamp {
                    callsign: String::new(),
                    detail: format!(
                        "invalid QSO time '{trimmed}' (expected HHMM, HHMMSS, HH:MM or HH:MM:SS)"
                    ),
                });
            }
        }
        _ => {
            return Err(ContestError::InvalidQsoTimestamp {
                callsign: String::new(),
                detail: format!(
                    "invalid QSO time '{trimmed}' (expected HHMM, HHMMSS, HH:MM or HH:MM:SS)"
                ),
            });
        }
    };

    let hh: u32 = digits[0..2].parse().unwrap_or(99);
    let mm: u32 = digits[2..4].parse().unwrap_or(99);
    let ss: u32 = if digits.len() == 6 {
        digits[4..6].parse().unwrap_or(99)
    } else {
        0
    };

    if hh >= 24 || mm >= 60 || ss >= 60 {
        return Err(ContestError::InvalidQsoTimestamp {
            callsign: String::new(),
            detail: format!(
                "out-of-range QSO time '{trimmed}' (expected HH in 00..=23, MM in 00..=59, SS in 00..=59)"
            ),
        });
    }

    Ok(digits[0..4].to_string())
}

/// Wyznacza kanoniczny klucz porządkujący rekord QSO w kolejności chronologicznej rosnącej,
/// w 100% zgodny z klauzulą SQL `ORDER_CHRONO_ASC`:
/// `(REPLACE(qso_date, '-', ''), SUBSTR(REPLACE(time_on, ':', '') || '000000', 1, 6), id)`.
pub fn canonical_qso_sort_key(qso: &QsoRecord) -> (String, String, Option<i64>) {
    let norm_date = qso.qso_date.trim().replace('-', "");
    let raw_time = qso.time_on.trim().replace(':', "");
    let mut padded_time = String::with_capacity(6);
    for ch in raw_time.chars().take(6) {
        padded_time.push(ch);
    }
    while padded_time.len() < 6 {
        padded_time.push('0');
    }
    (norm_date, padded_time, qso.id)
}

/// Jeden operator nie pracuje na dwóch ani na dowolnej liczbie nadajników (WWROF).
fn check_operator_transmitter(
    operator: CabrilloOperatorCategory,
    transmitter: CabrilloTransmitterCategory,
) -> Result<(), ContestError> {
    if matches!(
        (operator, transmitter),
        (
            CabrilloOperatorCategory::SingleOp,
            CabrilloTransmitterCategory::Two | CabrilloTransmitterCategory::Unlimited,
        )
    ) {
        return Err(ContestError::UnsupportedContestCategory(format!(
            "CATEGORY-TRANSMITTER: {} contradicts CATEGORY-OPERATOR: {}",
            transmitter.as_str(),
            operator.as_str()
        )));
    }
    Ok(())
}

/// Czysta funkcja generująca tekst raportu Cabrillo 3.0 z pełną walidacją kategorii, znaczników czasu i raportów RST.
pub fn build(input: &CabrilloInput) -> Result<String, ContestError> {
    // `10B.1g` (`R2-03`): sprawdzana jest surowa nazwa, a zapisywana przycięta.
    check_header_text("CONTEST", input.contest_name, false)?;
    let contest_name = input.contest_name.trim();
    if contest_name.is_empty() || contest_name.len() > 64 {
        return Err(ContestError::UnsupportedContestCategory(format!(
            "CONTEST: {contest_name}"
        )));
    }
    // `10B.1a` (`C-06`): pola nagłówka bez znaków sterujących, znak stacji jak w `QSO:`.
    check_header_text("CALLSIGN", input.callsign, false)?;
    let callsign = input.callsign.trim();
    if !is_cabrillo_call(callsign) {
        return Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!(
                "CALLSIGN: '{}' must be 1..=13 printable ASCII characters without spaces",
                input.callsign.escape_debug()
            ),
        });
    }
    check_header_text("NAME", input.operator, false)?;
    check_header_text("ADDRESS", input.city, false)?;
    check_header_text("ADDRESS", input.country, false)?;
    let tx_category = input
        .transmitter_category
        .unwrap_or(CabrilloTransmitterCategory::One);
    let op_category = input
        .operator_category
        .unwrap_or(CabrilloOperatorCategory::SingleOp);
    check_operator_transmitter(op_category, tx_category)?;
    let mut sorted_qsos = input.qsos.to_vec();
    sorted_qsos.sort_by_key(canonical_qso_sort_key);
    let tx_ids = transmitter_ids(
        transmitter_column(tx_category, op_category),
        tx_category,
        &sorted_qsos,
    )?;
    let mut lines = Vec::with_capacity(sorted_qsos.len());
    for (idx, qso) in sorted_qsos.iter().enumerate() {
        let my_exch = resolve_sent_exchange(qso, idx + 1);
        let his_exch = resolve_rcvd_exchange(qso, "001");
        lines.push(qso_line(callsign, qso, &my_exch, &his_exch)?);
    }

    let mut out = String::new();
    out.push_str("START-OF-LOG: 3.0\n");
    let _ = writeln!(out, "CONTEST: {contest_name}");
    let _ = writeln!(out, "CALLSIGN: {callsign}");
    let _ = writeln!(out, "CATEGORY-OPERATOR: {}", op_category.as_str());
    let _ = writeln!(out, "CATEGORY-TRANSMITTER: {}", tx_category.as_str());
    out.push_str("CATEGORY-POWER: HIGH\n");
    out.push_str("CATEGORY-BAND: ALL\n");
    out.push_str("CATEGORY-MODE: MIXED\n");
    out.push_str("CATEGORY-STATION: FIXED\n");
    // CLAIMED-SCORE tylko dla zweryfikowanych regulaminów (D12).
    if crate::core::contest_rules::score_rule_verified(contest_name) {
        let _ = writeln!(out, "CLAIMED-SCORE: {}", input.claimed_score);
    }
    let _ = writeln!(out, "OPERATORS: {callsign}");
    let _ = writeln!(out, "NAME: {}", input.operator);
    let _ = writeln!(out, "ADDRESS: {}, {}", input.city, input.country);
    let _ = writeln!(out, "CREATED-BY: SPLogbook {}", env!("CARGO_PKG_VERSION"));

    // Łączności w kanonicznym porządku chronologicznym rosnącym (DATA-001 / FUNC-001 / F-21),
    // zwalidowane przed nagłówkiem.
    write_qso_lines(&mut out, &lines, tx_ids.as_deref());
    out.push_str("END-OF-LOG:\n");
    Ok(out)
}

/// Log sesji zawodów do wysłania organizatorowi (STAGE-V140-S7).
#[derive(Debug, Clone)]
pub struct CabrilloLog<'a> {
    /// Identyfikator zawodów w `CONTEST:` (A-Z, 0-9, `-`).
    pub contest_id: &'a str,
    pub callsign: &'a str,
    pub name: &'a str,
    /// Wiersze adresu (najwyżej 6, po 45 znaków).
    pub address: &'a [String],
    pub grid_locator: &'a str,
    pub email: &'a str,
    pub claimed_score: u32,
    pub categories: &'a crate::core::contest_session::CabrilloCategories,
    /// Program i wersja w `CREATED-BY:`.
    pub created_by: &'a str,
    pub qsos: &'a [QsoRecord],
}

fn check_category(tag: &str, value: &str, allowed: &[&str]) -> Result<(), ContestError> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(ContestError::UnsupportedContestCategory(format!(
            "{tag}: {value}"
        )))
    }
}

/// Operatorzy z pola `OPERATOR` łączności, w kolejności pierwszego QSO. QSO bez operatora
/// zrobił operator stacji. Pole, które nie jest znakiem (np. imię z importu), jest pomijane.
fn operators_of(qsos: &[QsoRecord], station: &str) -> String {
    let mut in_order: Vec<&QsoRecord> = qsos.iter().collect();
    in_order.sort_by_key(|qso| canonical_qso_sort_key(qso));
    let mut operators: Vec<String> = Vec::new();
    for qso in in_order {
        let operator = qso.operator.as_deref().unwrap_or_default().trim();
        let operator = if operator.is_empty() {
            station.to_string()
        } else {
            operator.to_ascii_uppercase()
        };
        let is_call =
            is_cabrillo_call(&operator) && operator.bytes().any(|byte| byte.is_ascii_digit());
        if is_call && !operators.contains(&operator) {
            operators.push(operator);
        }
    }
    if operators.is_empty() {
        operators.push(station.to_string());
    }
    operators.join(" ")
}

/// Dzieli tekst na wiersze `TAG: ...` o długości najwyżej `width` znaków wartości.
fn wrapped_lines(out: &mut String, tag: &str, text: &str, width: usize) {
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            let _ = writeln!(out, "{tag}: {line}");
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        let _ = writeln!(out, "{tag}: {line}");
    }
}

fn exchange_or_error(
    value: Option<String>,
    callsign: &str,
    side: &str,
) -> Result<String, ContestError> {
    value.ok_or_else(|| ContestError::InvalidContestExchange {
        contest: "Cabrillo",
        detail: format!("{callsign}: missing {side} exchange"),
    })
}

fn sent_exchange(qso: &QsoRecord) -> Option<String> {
    match qso.stx_string.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => Some(s.to_string()),
        _ => qso.stx.map(|stx| format!("{stx:03}")),
    }
}

fn rcvd_exchange(qso: &QsoRecord) -> Option<String> {
    match qso.srx_string.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => Some(s.to_string()),
        _ => qso.srx.map(|srx| format!("{srx:03}")),
    }
}

/// Buduje log Cabrillo 3.0 sesji zawodów. W odróżnieniu od [`build`] niczego nie
/// dopowiada: brak wymiany nadanej albo odebranej w którymś QSO jest błędem z nazwą
/// korespondenta, a kategorie muszą mieć wartości ze specyfikacji WWROF.
pub fn build_contest_log(log: &CabrilloLog) -> Result<String, ContestError> {
    use crate::core::contest_session::allowed;
    let c = log.categories;
    check_category("CATEGORY-OPERATOR", &c.operator, allowed::OPERATOR)?;
    // `10B.1a` (`C-09`): nadajnik ściśle według WWROF (jak operator) — bez aliasów `parse`
    // (`SINGLE`, `MULTI-TWO`, `MULTI-MULTI`).
    check_category("CATEGORY-TRANSMITTER", &c.transmitter, allowed::TRANSMITTER)?;
    let transmitter = CabrilloTransmitterCategory::parse(&c.transmitter).ok_or_else(|| {
        ContestError::UnsupportedContestCategory(format!("CATEGORY-TRANSMITTER: {}", c.transmitter))
    })?;
    let operator = CabrilloOperatorCategory::parse(&c.operator).ok_or_else(|| {
        ContestError::UnsupportedContestCategory(format!("CATEGORY-OPERATOR: {}", c.operator))
    })?;
    check_operator_transmitter(operator, transmitter)?;
    check_category("CATEGORY-POWER", &c.power, allowed::POWER)?;
    check_category("CATEGORY-BAND", &c.band, allowed::BAND)?;
    check_category("CATEGORY-MODE", &c.mode, allowed::MODE)?;
    check_category("CATEGORY-STATION", &c.station, allowed::STATION)?;
    check_category("CATEGORY-ASSISTED", &c.assisted, allowed::ASSISTED)?;
    check_category("CATEGORY-OVERLAY", &c.overlay, allowed::OVERLAY)?;
    // Jak w [`build`]: sprawdzana jest surowa nazwa, a zapisywana i oceniana przycięta.
    check_header_text("CONTEST", log.contest_id, false)?;
    let contest_id = log.contest_id.trim();
    if contest_id.is_empty()
        || contest_id.len() > 32
        || !contest_id
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '-')
    {
        return Err(ContestError::UnsupportedContestCategory(format!(
            "CONTEST: {contest_id}"
        )));
    }

    // `10B.1a` (`C-06`): pola nagłówka bez znaków sterujących (fail-closed, przed zapisem).
    let callsign = log.callsign.trim().to_ascii_uppercase();
    check_header_text("CALLSIGN", log.callsign, false)?;
    if !is_cabrillo_call(&callsign) {
        return Err(ContestError::InvalidContestExchange {
            contest: "Cabrillo",
            detail: format!(
                "CALLSIGN: '{}' must be 1..=13 printable ASCII characters without spaces",
                callsign.escape_debug()
            ),
        });
    }
    check_header_text("CREATED-BY", log.created_by, false)?;
    check_header_text("LOCATION", &c.location, false)?;
    check_header_text("CLUB", &c.club, false)?;
    check_header_text("NAME", log.name, false)?;
    for line in log.address {
        check_header_text("ADDRESS", line, false)?;
    }
    check_header_text("EMAIL", log.email, false)?;
    check_header_text("GRID-LOCATOR", log.grid_locator, false)?;
    check_header_text("OPERATORS", &c.operators, true)?;
    check_header_text("SOAPBOX", &c.soapbox, true)?;

    let mut out = String::new();
    out.push_str("START-OF-LOG: 3.0\n");
    let _ = writeln!(out, "CREATED-BY: {}", log.created_by);
    let _ = writeln!(out, "CONTEST: {contest_id}");
    let _ = writeln!(out, "CALLSIGN: {callsign}");
    if !c.location.trim().is_empty() {
        let _ = writeln!(out, "LOCATION: {}", c.location.trim());
    }
    let _ = writeln!(out, "CATEGORY-OPERATOR: {}", c.operator);
    let _ = writeln!(out, "CATEGORY-ASSISTED: {}", c.assisted);
    let _ = writeln!(out, "CATEGORY-BAND: {}", c.band);
    let _ = writeln!(out, "CATEGORY-MODE: {}", c.mode);
    let _ = writeln!(out, "CATEGORY-POWER: {}", c.power);
    let _ = writeln!(out, "CATEGORY-STATION: {}", c.station);
    let _ = writeln!(out, "CATEGORY-TRANSMITTER: {}", transmitter.as_str());
    if !c.overlay.is_empty() {
        let _ = writeln!(out, "CATEGORY-OVERLAY: {}", c.overlay);
    }
    if !log.grid_locator.trim().is_empty() {
        let _ = writeln!(
            out,
            "GRID-LOCATOR: {}",
            log.grid_locator.trim().to_ascii_uppercase()
        );
    }
    // CLAIMED-SCORE tylko dla zweryfikowanych regulaminów (D12).
    if crate::core::contest_rules::score_rule_verified(contest_id) {
        let _ = writeln!(out, "CLAIMED-SCORE: {}", log.claimed_score);
    }
    if !c.club.trim().is_empty() {
        let _ = writeln!(out, "CLUB: {}", c.club.trim());
    }
    let operators = if c.operators.trim().is_empty() {
        operators_of(log.qsos, &callsign)
    } else {
        c.operators.trim().to_ascii_uppercase()
    };
    wrapped_lines(&mut out, "OPERATORS", &operators, 64);
    if !log.name.trim().is_empty() {
        let name: String = log.name.trim().chars().take(75).collect();
        let _ = writeln!(out, "NAME: {name}");
    }
    for line in log
        .address
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .take(6)
    {
        let line: String = line.chars().take(45).collect();
        let _ = writeln!(out, "ADDRESS: {line}");
    }
    if !log.email.trim().is_empty() {
        let _ = writeln!(out, "EMAIL: {}", log.email.trim());
    }
    wrapped_lines(&mut out, "SOAPBOX", &c.soapbox, 64);

    let mut sorted_qsos = log.qsos.to_vec();
    sorted_qsos.sort_by_key(canonical_qso_sort_key);
    let tx_ids = transmitter_ids(
        transmitter_column(transmitter, operator),
        transmitter,
        &sorted_qsos,
    )?;
    let mut lines = Vec::with_capacity(sorted_qsos.len());
    for qso in &sorted_qsos {
        let my_exch = exchange_or_error(sent_exchange(qso), &qso.callsign, "sent")?;
        let his_exch = exchange_or_error(rcvd_exchange(qso), &qso.callsign, "received")?;
        lines.push(qso_line(&callsign, qso, &my_exch, &his_exch)?);
    }
    write_qso_lines(&mut out, &lines, tx_ids.as_deref());
    out.push_str("END-OF-LOG:\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s7_session_qso(call: &str, time: &str, stx: &str, srx: Option<&str>) -> QsoRecord {
        let mut q = sample_qso(call, "20m", "CW", "599", "599");
        q.time_on = time.to_string();
        q.stx_string = Some(stx.to_string());
        q.srx_string = srx.map(str::to_string);
        q
    }

    fn s7_log<'a>(
        qsos: &'a [QsoRecord],
        categories: &'a crate::core::contest_session::CabrilloCategories,
        address: &'a [String],
    ) -> CabrilloLog<'a> {
        CabrilloLog {
            contest_id: "CQ-WPX-CW",
            callsign: "sp6ina",
            name: "Mariusz",
            address,
            grid_locator: "jo81lc",
            email: "",
            claimed_score: 42,
            categories,
            created_by: "SPLogbook 1.4.0",
            qsos,
        }
    }

    #[test]
    fn contest_log_header_uses_the_session_categories() {
        let qsos = vec![s7_session_qso("K1ABC", "120000", "001", Some("015"))];
        let mut categories = crate::core::contest_session::CabrilloCategories::default();
        categories.power = "LOW".to_string();
        categories.mode = "CW".to_string();
        categories.band = "20M".to_string();
        categories.location = "DX".to_string();
        categories.club = "SP6 Contest Club".to_string();
        categories.soapbox = "Great conditions on 20m all weekend.".to_string();
        let address = vec!["Wroclaw".to_string(), "Poland".to_string()];
        let text = build_contest_log(&s7_log(&qsos, &categories, &address)).unwrap();
        for line in [
            "START-OF-LOG: 3.0\n",
            "CREATED-BY: SPLogbook 1.4.0\n",
            "CONTEST: CQ-WPX-CW\n",
            "CALLSIGN: SP6INA\n",
            "LOCATION: DX\n",
            "CATEGORY-OPERATOR: SINGLE-OP\n",
            "CATEGORY-ASSISTED: NON-ASSISTED\n",
            "CATEGORY-BAND: 20M\n",
            "CATEGORY-MODE: CW\n",
            "CATEGORY-POWER: LOW\n",
            "CATEGORY-STATION: FIXED\n",
            "CATEGORY-TRANSMITTER: ONE\n",
            "GRID-LOCATOR: JO81LC\n",
            "CLAIMED-SCORE: 42\n",
            "CLUB: SP6 Contest Club\n",
            "OPERATORS: SP6INA\n",
            "ADDRESS: Wroclaw\nADDRESS: Poland\n",
            "SOAPBOX: Great conditions on 20m all weekend.\n",
        ] {
            assert!(text.contains(line), "missing {line:?} in\n{text}");
        }
        assert!(text.contains(
            "QSO: 14000 CW 2026-04-04 1200 SP6INA        599 001    K1ABC         599 015   \n"
        ));
        assert!(text.ends_with("END-OF-LOG:\n"));
        assert!(
            !text.contains("CATEGORY-OVERLAY"),
            "empty overlay is omitted"
        );
    }

    #[test]
    fn contest_log_never_invents_a_missing_exchange() {
        let qsos = vec![
            s7_session_qso("K1ABC", "120000", "001", Some("015")),
            s7_session_qso("W1AW", "120100", "002", None),
        ];
        let categories = crate::core::contest_session::CabrilloCategories::default();
        let err = build_contest_log(&s7_log(&qsos, &categories, &[])).unwrap_err();
        assert!(err.to_string().contains("W1AW"), "{err}");
    }

    #[test]
    fn contest_log_rejects_values_outside_the_cabrillo_lists() {
        let qsos = vec![s7_session_qso("K1ABC", "120000", "001", Some("015"))];
        for (field, value) in [
            ("power", "MEDIUM"),
            ("mode", "PHONE"),
            ("transmitter", "FIVE"),
            ("station", "HOME"),
        ] {
            let mut categories = crate::core::contest_session::CabrilloCategories::default();
            match field {
                "power" => categories.power = value.to_string(),
                "mode" => categories.mode = value.to_string(),
                "transmitter" => categories.transmitter = value.to_string(),
                _ => categories.station = value.to_string(),
            }
            assert!(
                build_contest_log(&s7_log(&qsos, &categories, &[])).is_err(),
                "{field} = {value} must be rejected"
            );
        }
        let categories = crate::core::contest_session::CabrilloCategories::default();
        let mut log = s7_log(&qsos, &categories, &[]);
        log.contest_id = "cq ww";
        assert!(
            build_contest_log(&log).is_err(),
            "CONTEST: allows A-Z, 0-9 and '-' only"
        );
    }

    #[test]
    fn long_operator_and_soapbox_texts_are_wrapped_into_several_lines() {
        let qsos = vec![s7_session_qso("K1ABC", "120000", "001", Some("015"))];
        let mut categories = crate::core::contest_session::CabrilloCategories::default();
        categories.operator = "MULTI-OP".to_string();
        categories.operators = (1..=12)
            .map(|i| format!("SP6A{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        let text = build_contest_log(&s7_log(&qsos, &categories, &[])).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("OPERATORS: "))
            .collect();
        assert!(lines.len() >= 2, "{text}");
        assert!(lines.iter().all(|l| l.chars().count() <= 75));
    }

    /// Operatorzy z `OPERATOR` łączności (`OPON`), w kolejności pierwszego QSO; lista wpisana
    /// w kategoriach ma pierwszeństwo, a imię z importu nie jest znakiem.
    #[test]
    fn operators_line_follows_the_operators_of_the_qsos() {
        let qso = |call: &str, time: &str, operator: Option<&str>| QsoRecord {
            operator: operator.map(str::to_string),
            ..s7_session_qso(call, time, "001", Some("015"))
        };
        let mut categories = crate::core::contest_session::CabrilloCategories::default();
        let operators = |qsos: &[QsoRecord], categories: &_| {
            let text = build_contest_log(&s7_log(qsos, categories, &[])).unwrap();
            let line = text.lines().find(|l| l.starts_with("OPERATORS: "));
            line.unwrap().to_string()
        };
        // Lista QSO od najnowszego, jak w pamięci programu.
        let qsos = [
            qso("K1D", "120300", Some("Jan Kowalski")),
            qso("K1C", "120200", Some("sp6abc")),
            qso("K1B", "120100", None),
            qso("K1A", "120000", Some("SP9XYZ")),
        ];
        assert_eq!(
            operators(&qsos, &categories),
            "OPERATORS: SP9XYZ SP6INA SP6ABC"
        );
        assert_eq!(operators(&qsos[2..3], &categories), "OPERATORS: SP6INA");
        categories.operators = "SP6INA SQ6AAA".to_string();
        assert_eq!(operators(&qsos, &categories), "OPERATORS: SP6INA SQ6AAA");
    }

    #[test]
    fn unknown_digital_modes_map_to_dg() {
        assert_eq!(cabrillo_mode("OLIVIA"), "DG");
        assert_eq!(cabrillo_mode("VARA"), "DG");
        assert_eq!(cabrillo_mode("AM"), "PH");
        assert_eq!(cabrillo_mode("USB"), "PH");
    }
    use crate::core::contest_rules::{score_cqww, score_sp_dx};
    use crate::core::contest_stats::compute_scoreboard;

    fn sample_qso(call: &str, band: &str, mode: &str, rst_sent: &str, rst_rcvd: &str) -> QsoRecord {
        let mut q = QsoRecord::new(call, band, mode);
        q.freq = None;
        q.rst_sent = rst_sent.to_string();
        q.rst_rcvd = rst_rcvd.to_string();
        q.qso_date = "20260404".to_string();
        q.time_on = "120000".to_string();
        q.dxcc = Some(269);
        q.cqz = Some(15);
        q
    }

    #[test]
    fn cabrillo_claimed_score_equals_scoreboard_total() {
        let qsos = vec![
            sample_qso("SP1ABC", "20m", "CW", "599", "599"),
            sample_qso("DL1XYZ", "20m", "CW", "599", "599"),
        ];
        let sb = compute_scoreboard("SP DX Contest", &[], &qsos, 269, 15);
        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: sb.total,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let cabrillo = build(&input).expect("valid cabrillo");
        let expected_line = format!("CLAIMED-SCORE: {}\n", sb.total);
        assert!(
            cabrillo.contains(&expected_line),
            "Cabrillo must contain claimed score matching scoreboard total: {expected_line}"
        );
    }

    #[test]
    fn cabrillo_header_and_qso_lines_format() {
        let mut qso1 = sample_qso("DL1XYZ", "20m", "CW", "599", "599");
        qso1.freq = Some(14.025);
        qso1.srx = Some(42);

        let qsos = vec![qso1];
        let input = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Opole",
            country: "Poland",
            claimed_score: 1234,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");

        // Nagłówek
        assert!(text.starts_with("START-OF-LOG: 3.0\n"));
        assert!(text.contains("CONTEST: CQ WW CW\n"));
        assert!(text.contains("CALLSIGN: SP6INA\n"));
        assert!(text.contains("CATEGORY-OPERATOR: SINGLE-OP\n"));
        assert!(text.contains("CATEGORY-TRANSMITTER: ONE\n"));
        assert!(text.contains("CLAIMED-SCORE: 1234\n"));
        assert!(text.contains("OPERATORS: SP6INA\n"));
        assert!(text.contains("NAME: Mariusz\n"));
        assert!(text.contains("ADDRESS: Opole, Poland\n"));
        assert!(text.contains(&format!(
            "CREATED-BY: SPLogbook {}\n",
            env!("CARGO_PKG_VERSION")
        )));
        assert!(
            !text.contains("SOAPBOX:"),
            "no advertising in the operator's log"
        );

        // Linia QSO: 14025 CW 2026-04-04 1200 SP6INA     599 001  DL1XYZ     599 042
        assert!(
            text.contains(
                "QSO: 14025 CW 2026-04-04 1200 SP6INA        599 001    DL1XYZ        599 042   \n"
            ),
            "Generated text did not contain expected QSO line:\n{text}"
        );

        // Zakończenie
        assert!(text.ends_with("END-OF-LOG:\n"));
    }

    #[test]
    fn cabrillo_chronological_sorting_and_serial_assignment() {
        let mut q1 = sample_qso("DL1AAA", "20m", "CW", "599", "599");
        q1.qso_date = "20260404".to_string();
        q1.time_on = "120500".to_string();

        let mut q2 = sample_qso("DL2BBB", "40m", "SSB", "59", "59");
        q2.qso_date = "20260404".to_string();
        q2.time_on = "120000".to_string(); // Wcześniejsza niż q1!

        let mut q3 = sample_qso("DL3CCC", "15m", "FT8", "599", "599");
        q3.qso_date = "20260404".to_string();
        q3.time_on = "121000".to_string();

        // Przekazujemy w losowej kolejności [q3, q1, q2]
        let qsos = vec![q3, q1, q2];
        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("QSO:")).collect();
        assert_eq!(lines.len(), 3);

        // Pierwsza linia powinna być q2 (12:00) z serialem 001 i emisją PH
        assert!(
            lines[0].contains("DL2BBB"),
            "Expected DL2BBB in lines[0], got: '{}'",
            lines[0]
        );
        assert!(
            lines[0].contains("7000 PH 2026-04-04 1200"),
            "Expected 7000 PH 2026-04-04 1200 in lines[0], got: '{}'",
            lines[0]
        );
        // Druga linia powinna być q1 (12:05) z serialem 002 i emisją CW
        assert!(lines[1].contains("14000 CW 2026-04-04 1205 SP6INA"));
        assert!(lines[1].contains("DL1AAA"));
        assert!(lines[1].contains("002"));
        // Trzecia linia powinna być q3 (12:10) z serialem 003 i emisją DG
        assert!(lines[2].contains("21000 DG 2026-04-04 1210 SP6INA"));
        assert!(lines[2].contains("DL3CCC"));
        assert!(lines[2].contains("003"));
    }

    #[test]
    fn cabrillo_export_preserves_rst_digital_modes_and_custom_contest_exchanges() {
        let mut qso_sp_dx = sample_qso("SP6INA", "80m", "CW", "579", "589");
        qso_sp_dx.stx_string = Some("D".to_string()); // Dolnośląskie
        qso_sp_dx.srx_string = Some("001".to_string());

        let mut qso_cqww = sample_qso("W1AW", "20m", "RTTY", "599", "599");
        qso_cqww.stx_string = Some("15".to_string()); // Strefa 15
        qso_cqww.srx_string = Some("05".to_string()); // Strefa 5

        let mut qso_vhf = sample_qso("OK1KPA", "2m", "FM", "59", "59");
        qso_vhf.freq = Some(144.200);
        qso_vhf.stx_string = Some("JO80".to_string());
        qso_vhf.srx_string = Some("JN79".to_string());

        let qsos = vec![qso_sp_dx, qso_cqww, qso_vhf];
        let input = CabrilloInput {
            contest_name: "Mixed Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 500,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("QSO:")).collect();
        assert_eq!(lines.len(), 3);

        // 1. SP DX: CW, rst 579 / 589, wymiana "D" i "001"
        assert!(
            lines[0].contains("3500 CW 2026-04-04 1200 SP6INA")
                && lines[0].contains("579")
                && lines[0].contains('D')
                && lines[0].contains("589")
                && lines[0].contains("001"),
            "lines[0] unexpected: '{}'",
            lines[0]
        );
        // 2. CQ WW: RTTY zmapowane na "RY", rst 599 / 599, strefy 15 i 05
        assert!(
            lines[1].contains("14000 RY 2026-04-04 1200 SP6INA")
                && lines[1].contains("15")
                && lines[1].contains("W1AW")
                && lines[1].contains("05"),
            "lines[1] unexpected: '{}'",
            lines[1]
        );
        // 3. VHF: 2m jako oznaczenie pasma Cabrillo 3.0 "144" (H-16, nie kHz "144200"),
        //    rst 59 / 59, lokatory JO80 i JN79
        assert!(
            lines[2].starts_with("QSO:   144 FM 2026-04-04 1200 SP6INA")
                && lines[2].contains("JO80")
                && lines[2].contains("OK1KPA")
                && lines[2].contains("JN79"),
            "lines[2] unexpected: '{}'",
            lines[2]
        );
    }

    #[test]
    fn cqwpx_single_transmitter_uses_single_serial_sequence() {
        let mut q1 = sample_qso("W1AW", "20m", "CW", "599", "599");
        q1.stx = Some(1);
        let mut q2 = sample_qso("DL1XYZ", "40m", "CW", "599", "599");
        q2.stx = Some(2);
        let mut q3 = sample_qso("JA1ABC", "15m", "CW", "599", "599");
        q3.stx = Some(3);

        let qsos = vec![q1, q2, q3];
        assert!(validate_cqwpx_serial_policy(false, &qsos).is_ok());

        // Nie-monotoniczna sekwencja zwraca błąd InvalidSerialNumber
        let mut q_first = sample_qso("W1AW", "20m", "CW", "599", "599");
        q_first.stx = Some(2);
        let mut q_second = sample_qso("DL1XYZ", "20m", "CW", "599", "599");
        q_second.stx = Some(1);
        let res = validate_cqwpx_serial_policy(false, &[q_first, q_second]);
        assert!(matches!(res, Err(ContestError::InvalidSerialNumber(_))));
    }

    #[test]
    fn cqwpx_multi_one_uses_contract_serial_sequence() {
        // Multi-One stosuje jedną wspólną sekwencję numerów seryjnych
        let mut q1 = sample_qso("W1AW", "20m", "CW", "599", "599");
        q1.stx_string = Some("001".to_string());
        let mut q2 = sample_qso("DL1XYZ", "80m", "SSB", "59", "59");
        q2.stx_string = Some("002".to_string());

        let res = validate_cqwpx_serial_policy(false, &[q1, q2]);
        assert!(res.is_ok());
    }

    #[test]
    fn cqwpx_multi_two_without_transmitter_ids_is_rejected_fail_closed() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "CQ WPX CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::Two),
            operator_category: Some(CabrilloOperatorCategory::MultiOp),
        };
        // `v1.5.0` #7 (O1): M/2 jest obsługiwane, ale QSO bez `tx_id` 0/1 — fail-closed.
        assert!(matches!(
            build(&input),
            Err(ContestError::MissingTransmitterId(m)) if m == "TWO: W1AW"
        ));
    }

    #[test]
    fn cqwpx_single_tx_categories_accepted_and_multi_two_needs_tx_ids() {
        for category in [
            CabrilloTransmitterCategory::One,
            CabrilloTransmitterCategory::Limited,
            CabrilloTransmitterCategory::Swl,
            CabrilloTransmitterCategory::Unlimited,
        ] {
            assert_eq!(
                transmitter_column(category, CabrilloOperatorCategory::SingleOp),
                TxColumn::Absent,
                "{category:?}"
            );
            let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
            let input = CabrilloInput {
                contest_name: "CQ WPX CW",
                callsign: "SP6INA",
                operator: "Mariusz",
                city: "Wroclaw",
                country: "Poland",
                claimed_score: 100,
                qsos: &qsos,
                transmitter_category: Some(category),
                // `UNLIMITED` nie pasuje do jednego operatora (`R3-LOW-07`).
                operator_category: (category == CabrilloTransmitterCategory::Unlimited)
                    .then_some(CabrilloOperatorCategory::MultiOp),
            };
            let text = build(&input).expect("category must be accepted");
            assert!(
                text.contains(&format!("CATEGORY-TRANSMITTER: {}\n", category.as_str())),
                "{category:?}: {text}"
            );
        }
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        assert!(matches!(
            transmitter_ids(
                transmitter_column(
                    CabrilloTransmitterCategory::Two,
                    CabrilloOperatorCategory::MultiOp
                ),
                CabrilloTransmitterCategory::Two,
                &qsos
            ),
            Err(ContestError::MissingTransmitterId(_))
        ));
    }

    #[test]
    fn cabrillo_transmitter_id_is_emitted_only_when_required() {
        use CabrilloOperatorCategory as Op;
        use CabrilloTransmitterCategory as Tx;
        assert_eq!(transmitter_column(Tx::One, Op::SingleOp), TxColumn::Absent);
        assert_eq!(transmitter_column(Tx::Two, Op::MultiOp), TxColumn::Required);
        assert_eq!(
            transmitter_column(Tx::Two, Op::SingleOp),
            TxColumn::Required
        );
        assert_eq!(
            transmitter_column(Tx::One, Op::MultiOp),
            TxColumn::WhenComplete
        );
        assert_eq!(
            transmitter_column(Tx::Unlimited, Op::MultiOp),
            TxColumn::Absent
        );
        assert_eq!(
            transmitter_column(Tx::Limited, Op::MultiOp),
            TxColumn::Absent
        );
        assert_eq!(transmitter_column(Tx::Swl, Op::Checklog), TxColumn::Absent);

        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "CQ WPX CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 10,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: None,
        };
        let text = build(&input).expect("valid cabrillo");
        let qso_line = text.lines().find(|l| l.starts_with("QSO:")).unwrap();
        // Dla Single-Op / One wiersz zawiera 10 pól (brak pola transmitter ID na końcu)
        let cols: Vec<&str> = qso_line.split_whitespace().collect();
        assert_eq!(cols.len(), 11); // "QSO:" + 10 pól = 11 tokenów
    }

    #[test]
    fn cabrillo_single_transmitter_emits_one() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: Some(CabrilloOperatorCategory::SingleOp),
        };
        let out = build(&input).expect("valid cabrillo");
        assert!(out.contains("CATEGORY-OPERATOR: SINGLE-OP\n"));
        assert!(out.contains("CATEGORY-TRANSMITTER: ONE\n"));
    }

    #[test]
    fn cabrillo_multi_operator_one_transmitter_uses_operator_multi_op_and_transmitter_one() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Team SP6INA",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: Some(CabrilloOperatorCategory::MultiOp),
        };
        let out = build(&input).expect("valid cabrillo");
        assert!(out.contains("CATEGORY-OPERATOR: MULTI-OP\n"));
        assert!(out.contains("CATEGORY-TRANSMITTER: ONE\n"));
        assert!(!out.contains("CATEGORY-TRANSMITTER: MULTI"));
    }

    #[test]
    fn cabrillo_never_emits_category_transmitter_multi() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        for op in [
            CabrilloOperatorCategory::SingleOp,
            CabrilloOperatorCategory::MultiOp,
            CabrilloOperatorCategory::Checklog,
        ] {
            let input = CabrilloInput {
                contest_name: "SP DX Contest",
                callsign: "SP6INA",
                operator: "Mariusz",
                city: "Wroclaw",
                country: "Poland",
                claimed_score: 50,
                qsos: &qsos,
                transmitter_category: Some(CabrilloTransmitterCategory::One),
                operator_category: Some(op),
            };
            let out = build(&input).expect("valid cabrillo");
            assert!(!out.contains("CATEGORY-TRANSMITTER: MULTI"));
        }
        // Odrzucenie parsowania "MULTI" jako kategorii nadajnika
        assert_eq!(CabrilloTransmitterCategory::parse("MULTI"), None);
    }

    #[test]
    fn cabrillo_two_transmitters_is_rejected_without_tx_id() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "CQ WPX CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::Two),
            operator_category: Some(CabrilloOperatorCategory::MultiOp),
        };
        // `v1.5.0` #7 (O1): M/2 wymaga `tx_id` 0/1 w każdym QSO — brak jest fail-closed
        // z nazwą korespondenta.
        let result = build(&input);
        assert!(
            matches!(
                &result,
                Err(ContestError::MissingTransmitterId(msg)) if msg == "TWO: W1AW"
            ),
            "{result:?}"
        );
    }

    #[test]
    fn cabrillo_unlimited_transmitters_is_accepted_without_tx_column() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::Unlimited),
            operator_category: Some(CabrilloOperatorCategory::MultiOp),
        };
        // `v1.5.0` #7 (O1, WWROF): `t` „Not used in … M/M” — `UNLIMITED` bez kolumny `t`.
        let text = build(&input).expect("UNLIMITED needs no transmitter ID");
        assert!(text.contains("CATEGORY-TRANSMITTER: UNLIMITED\n"), "{text}");
        let line = text.lines().find(|l| l.starts_with("QSO:")).unwrap();
        assert_eq!(line.split_whitespace().count(), 11, "no t column: {line}");
    }

    #[test]
    fn cabrillo_does_not_confuse_operator_and_transmitter_categories() {
        let qsos = vec![sample_qso("W1AW", "20m", "CW", "599", "599")];
        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 27,
            qsos: &qsos,
            transmitter_category: Some(CabrilloTransmitterCategory::One),
            operator_category: Some(CabrilloOperatorCategory::MultiOp),
        };
        let out = build(&input).expect("valid cabrillo");
        let op_line = out
            .lines()
            .find(|l| l.starts_with("CATEGORY-OPERATOR:"))
            .unwrap();
        let tx_line = out
            .lines()
            .find(|l| l.starts_with("CATEGORY-TRANSMITTER:"))
            .unwrap();

        assert_eq!(op_line, "CATEGORY-OPERATOR: MULTI-OP");
        assert_eq!(tx_line, "CATEGORY-TRANSMITTER: ONE");
        assert_ne!(tx_line, "CATEGORY-TRANSMITTER: MULTI-OP");
        assert_ne!(tx_line, "CATEGORY-TRANSMITTER: MULTI");
        assert_ne!(op_line, "CATEGORY-OPERATOR: ONE");
    }

    #[test]
    fn cabrillo_preserves_non_default_rst() {
        let qso_cw = sample_qso("W1AW", "20m", "CW", "579", "589");
        let qso_ph = sample_qso("DL1XYZ", "40m", "SSB", "57", "51");
        let qsos = vec![qso_cw, qso_ph];

        let input = CabrilloInput {
            contest_name: "CQ WW DX",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("QSO:")).collect();
        assert_eq!(lines.len(), 2);
        // Sprawdź zachowanie 579 i 589 dla CW
        assert!(lines[0].contains("579") && lines[0].contains("589"));
        assert!(!lines[0].contains("599"));
        // Sprawdź zachowanie 57 i 51 dla SSB
        assert!(
            lines[1].contains(" 57 ")
                && (lines[1].contains(" 51\n")
                    || lines[1].ends_with(" 51")
                    || lines[1].contains(" 51 "))
        );
        assert!(!lines[1].contains(" 59 "));
    }

    #[test]
    fn cabrillo_uses_default_rst_only_when_missing() {
        let qso_cw = sample_qso("W1AW", "20m", "CW", "", "");
        let qso_ph = sample_qso("DL1XYZ", "40m", "SSB", "  ", "  ");
        let qsos = vec![qso_cw, qso_ph];

        let input = CabrilloInput {
            contest_name: "CQ WW DX",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 100,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("QSO:")).collect();
        assert_eq!(lines.len(), 2);
        // CW z pustym RST otrzymuje 599
        assert!(lines[0].contains(" 599 ") && lines[0].contains(" 599 "));
        // SSB z pustym RST otrzymuje 59
        assert!(
            lines[1].contains(" 59 ") && (lines[1].ends_with(" 59") || lines[1].contains(" 59 "))
        );
    }

    #[test]
    fn cabrillo_rejects_or_reports_malformed_rst_by_contract() {
        // Nie-cyfrowe znaki w RST
        let bad_cw = sample_qso("W1AW", "20m", "CW", "59A", "599");
        let input1 = CabrilloInput {
            contest_name: "CQ WW DX",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 10,
            qsos: &[bad_cw],
            transmitter_category: None,
            operator_category: None,
        };
        assert!(matches!(
            build(&input1),
            Err(ContestError::InvalidContestExchange { .. })
        ));

        // Za długi raport w SSB (np. 599 zamiast 2 cyfr)
        let bad_ssb = sample_qso("DL1XYZ", "40m", "SSB", "579", "59");
        let input2 = CabrilloInput {
            contest_name: "CQ WW DX",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 10,
            qsos: &[bad_ssb],
            transmitter_category: None,
            operator_category: None,
        };
        assert!(matches!(
            build(&input2),
            Err(ContestError::InvalidContestExchange { .. })
        ));
    }

    #[test]
    fn duplicate_qso_remains_in_cabrillo_log() {
        let q1 = sample_qso("DL1XYZ", "20m", "CW", "599", "599");
        let q2 = sample_qso("DL1XYZ", "20m", "CW", "599", "599"); // duplikat

        let qsos = vec![q1, q2];
        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 10,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let qso_lines: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("QSO:") && l.contains("DL1XYZ"))
            .collect();
        assert_eq!(
            qso_lines.len(),
            2,
            "Both duplicate QSO lines must remain in Cabrillo log"
        );
    }

    #[test]
    fn duplicate_qso_scores_according_to_contest_profile() {
        let mut q1 = sample_qso("DL1XYZ", "20m", "CW", "599", "599");
        q1.dxcc = Some(230); // Niemcy (Europa)
        let mut q2 = sample_qso("DL1XYZ", "20m", "CW", "599", "599"); // duplikat
        q2.dxcc = Some(230);

        let qsos = vec![q1, q2];
        let (pts, mults, final_score) = score_sp_dx(&qsos, 269, 15);
        // Pierwsze QSO z DL daje 1 pkt dla stacji SP, drugie to duplikat dający 0 pkt
        assert_eq!(pts, 1);
        assert_eq!(mults, 1);
        assert_eq!(final_score, 1);

        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: final_score,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        assert!(text.contains("CLAIMED-SCORE: 1\n"));
        let count = text.lines().filter(|l| l.contains("DL1XYZ")).count();
        assert_eq!(count, 2, "Duplicate remains in exported Cabrillo log");
    }

    #[test]
    fn zero_point_qso_remains_in_log_when_required() {
        // W CQ WW łączność w tym samym kraju daje 0 pkt, ale jest dozwolona i zostaje w logu
        let mut q = sample_qso("SP1ABC", "20m", "CW", "599", "599");
        q.dxcc = Some(269); // SP
        q.cqz = Some(15);
        q.stx_string = Some("15".to_string());
        q.srx_string = Some("15".to_string());

        let qsos = vec![q];
        let (pts, _mults, final_score) = score_cqww(&qsos, 269, 15);
        assert_eq!(pts, 0);

        let input = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: final_score,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        assert!(text.contains("CLAIMED-SCORE: 0\n"));
        assert!(
            text.lines()
                .any(|l| l.starts_with("QSO:") && l.contains("SP1ABC")),
            "Zero-point QSO must remain in Cabrillo log"
        );
    }

    #[test]
    fn unscored_qso_is_not_silently_deleted() {
        let q = sample_qso("SP1ABC", "20m", "CW", "599", "599");
        let qsos = vec![q];
        let input = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 0,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        assert!(
            text.contains("SP1ABC"),
            "Unscored QSO must not be silently deleted from log"
        );
    }

    #[test]
    fn spdx_duplicate_remains_in_cabrillo() {
        let mut q1 = sample_qso("DL1XYZ", "80m", "CW", "599", "599");
        q1.stx_string = Some("D".to_string());
        q1.srx_string = Some("001".to_string());
        let mut q2 = sample_qso("DL1XYZ", "80m", "CW", "599", "599");
        q2.stx_string = Some("D".to_string());
        q2.srx_string = Some("002".to_string());

        let qsos = vec![q1, q2];
        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 1,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("QSO:") && l.contains("DL1XYZ"))
            .collect();
        assert_eq!(
            lines.len(),
            2,
            "SP DX duplicate must remain in Cabrillo log"
        );
    }

    #[test]
    fn cabrillo_date_and_time_validation_is_fail_closed_and_never_uses_wall_clock() {
        // Akceptowane formaty daty: YYYYMMDD oraz YYYY-MM-DD
        assert_eq!(
            format_and_validate_cabrillo_date("20260404").unwrap(),
            "2026-04-04"
        );
        assert_eq!(
            format_and_validate_cabrillo_date(" 2026-04-04 ").unwrap(),
            "2026-04-04"
        );

        // Odrzucane puste i niepoprawne daty kalendarzowe
        for invalid_date in [
            "",
            "   ",
            "20261301",
            "2026-02-30",
            "2026/04/04",
            "ABCDEFGH",
        ] {
            assert!(
                matches!(
                    format_and_validate_cabrillo_date(invalid_date),
                    Err(ContestError::InvalidQsoTimestamp { .. })
                ),
                "invalid date '{invalid_date}' must be rejected fail-closed"
            );
        }

        // Akceptowane formaty czasu: HHMM, HHMMSS, HH:MM, HH:MM:SS -> emitowane 4 cyfry HHMM
        assert_eq!(format_and_validate_cabrillo_time("1234").unwrap(), "1234");
        assert_eq!(format_and_validate_cabrillo_time("123456").unwrap(), "1234");
        assert_eq!(format_and_validate_cabrillo_time("12:34").unwrap(), "1234");
        assert_eq!(
            format_and_validate_cabrillo_time("12:34:56").unwrap(),
            "1234"
        );
        assert_eq!(format_and_validate_cabrillo_time("000000").unwrap(), "0000");
        assert_eq!(
            format_and_validate_cabrillo_time("23:59:59").unwrap(),
            "2359"
        );

        // Odrzucane puste i niepoprawne godziny
        for invalid_time in [
            "", "   ", "123", "12345", "2400", "2360", "235960", "24:00", "12:60:00", "12:34:60",
            "ABCD",
        ] {
            assert!(
                matches!(
                    format_and_validate_cabrillo_time(invalid_time),
                    Err(ContestError::InvalidQsoTimestamp { .. })
                ),
                "invalid time '{invalid_time}' must be rejected fail-closed"
            );
        }

        // build() odrzuca rekord bez daty lub z błędnym czasem zamiast podstawiać Timestamp::now()
        let mut bad_date_qso = sample_qso("W1AW", "20m", "CW", "599", "599");
        bad_date_qso.qso_date.clear();
        let input_bad_date = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 3,
            qsos: &[bad_date_qso],
            transmitter_category: None,
            operator_category: None,
        };
        assert!(matches!(
            build(&input_bad_date),
            Err(ContestError::InvalidQsoTimestamp { ref callsign, .. }) if callsign == "W1AW"
        ));

        let mut bad_time_qso = sample_qso("DL1XYZ", "20m", "CW", "599", "599");
        bad_time_qso.time_on = "9999".to_string();
        let input_bad_time = CabrilloInput {
            contest_name: "CQ WW CW",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 1,
            qsos: &[bad_time_qso],
            transmitter_category: None,
            operator_category: None,
        };
        assert!(matches!(
            build(&input_bad_time),
            Err(ContestError::InvalidQsoTimestamp { ref callsign, .. }) if callsign == "DL1XYZ"
        ));
    }

    #[test]
    fn cabrillo_same_minute_mixed_time_formats_sort_deterministically_like_sql_order_chrono_asc() {
        // W tej samej minucie 12:00 różne reprezentacje czasu i identyfikatory
        // muszą sortować się identycznie jak SQL ORDER_CHRONO_ASC:
        // (REPLACE(qso_date, '-', ''), SUBSTR(REPLACE(time_on, ':', '') || '000000', 1, 6), id)
        let mut q_sec30 = sample_qso("DL3SEC", "20m", "CW", "599", "599");
        q_sec30.id = Some(10);
        q_sec30.qso_date = "2026-04-04".to_string();
        q_sec30.time_on = "120030".to_string();

        let mut q_sec05_colon = sample_qso("DL2COL", "20m", "CW", "599", "599");
        q_sec05_colon.id = Some(20);
        q_sec05_colon.qso_date = "20260404".to_string();
        q_sec05_colon.time_on = "12:00:05".to_string();

        let mut q_min_id2 = sample_qso("DL1ID2", "20m", "CW", "599", "599");
        q_min_id2.id = Some(2);
        q_min_id2.qso_date = "20260404".to_string();
        q_min_id2.time_on = "120000".to_string();

        let mut q_min_id1 = sample_qso("DL0ID1", "20m", "CW", "599", "599");
        q_min_id1.id = Some(1);
        q_min_id1.qso_date = "2026-04-04".to_string();
        q_min_id1.time_on = "1200".to_string(); // dopełniane do 120000, id=1 < id=2

        let qsos = vec![q_sec30, q_sec05_colon, q_min_id2, q_min_id1];
        let input = CabrilloInput {
            contest_name: "SP DX Contest",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 4,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };

        let text = build(&input).expect("valid cabrillo");
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("QSO:")).collect();
        assert_eq!(lines.len(), 4);

        // Oczekiwana kanoniczna kolejność:
        // 1. DL0ID1 (120000, id=1) -> serial 001
        // 2. DL1ID2 (120000, id=2) -> serial 002
        // 3. DL2COL (120005, id=20) -> serial 003
        // 4. DL3SEC (120030, id=10) -> serial 004
        assert!(
            lines[0].contains("2026-04-04 1200")
                && lines[0].contains("001")
                && lines[0].contains("DL0ID1")
        );
        assert!(
            lines[1].contains("2026-04-04 1200")
                && lines[1].contains("002")
                && lines[1].contains("DL1ID2")
        );
        assert!(
            lines[2].contains("2026-04-04 1200")
                && lines[2].contains("003")
                && lines[2].contains("DL2COL")
        );
        assert!(
            lines[3].contains("2026-04-04 1200")
                && lines[3].contains("004")
                && lines[3].contains("DL3SEC")
        );
    }
    // ---- `v1.5.0` #7 (7B.1): kolumna nadajnika `t`, dynamiczne kolumny wymiany, seriale.

    fn v150_categories(
        operator: &str,
        transmitter: &str,
    ) -> crate::core::contest_session::CabrilloCategories {
        crate::core::contest_session::CabrilloCategories {
            operator: operator.to_string(),
            transmitter: transmitter.to_string(),
            ..Default::default()
        }
    }

    fn v150_tx_qso(call: &str, time: &str, tx_id: Option<u8>) -> QsoRecord {
        let mut q = s7_session_qso(call, time, "001", Some("002"));
        q.tx_id = tx_id;
        q
    }

    fn v150_export(
        qsos: &[QsoRecord],
        operator: &str,
        transmitter: &str,
    ) -> Result<String, ContestError> {
        let categories = v150_categories(operator, transmitter);
        build_contest_log(&s7_log(qsos, &categories, &[]))
    }

    fn v150_qso_lines(text: &str) -> Vec<&str> {
        text.lines().filter(|l| l.starts_with("QSO:")).collect()
    }

    #[test]
    fn v150_cabrillo_transmitter_column_follows_the_category_matrix() {
        let both = [
            v150_tx_qso("W1AW", "1200", Some(0)),
            v150_tx_qso("K1ABC", "1201", Some(1)),
        ];
        // M/2: kolumna `t` w każdym wierszu (12 tokenów), wartości z QSO.
        let text = v150_export(&both, "MULTI-OP", "TWO").expect("M/2 with transmitter IDs");
        assert!(text.contains("CATEGORY-TRANSMITTER: TWO\n"), "{text}");
        let lines = v150_qso_lines(&text);
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].ends_with(" 0") && lines[1].ends_with(" 1"),
            "{lines:?}"
        );
        assert!(lines.iter().all(|l| l.split_whitespace().count() == 12));
        // M/2 bez `tx_id` albo z wartością spoza 0/1 — fail-closed ze znakiem.
        let missing = [
            v150_tx_qso("W1AW", "1200", Some(0)),
            v150_tx_qso("K1ABC", "1201", None),
        ];
        assert!(matches!(
            v150_export(&missing, "MULTI-OP", "TWO"),
            Err(ContestError::MissingTransmitterId(m)) if m == "TWO: K1ABC"
        ));
        let out_of_range = [v150_tx_qso("W1AW", "1200", Some(2))];
        assert!(matches!(
            v150_export(&out_of_range, "MULTI-OP", "TWO"),
            Err(ContestError::InvalidContestExchange { detail, .. })
                if detail.contains("W1AW") && detail.contains("0 or 1")
        ));
        // CQWW M/S: kolumna, gdy wszystkie QSO mają `tx_id`; żadne — bez kolumny; część — błąd.
        let text = v150_export(&both, "MULTI-OP", "ONE").expect("M/S complete");
        assert!(
            v150_qso_lines(&text)
                .iter()
                .all(|l| l.split_whitespace().count() == 12)
        );
        let none = [
            v150_tx_qso("W1AW", "1200", None),
            v150_tx_qso("K1ABC", "1201", None),
        ];
        let text = v150_export(&none, "MULTI-OP", "ONE").expect("M/S without IDs");
        assert!(
            v150_qso_lines(&text)
                .iter()
                .all(|l| l.split_whitespace().count() == 11)
        );
        assert!(matches!(
            v150_export(&missing, "MULTI-OP", "ONE"),
            Err(ContestError::MissingTransmitterId(m)) if m == "ONE: K1ABC"
        ));
        // Single-op, M/M (`UNLIMITED`), `LIMITED`, `SWL`: bez kolumny; `tx_id` pomijany.
        for (operator, transmitter) in [
            ("SINGLE-OP", "ONE"),
            ("MULTI-OP", "UNLIMITED"),
            ("SINGLE-OP", "LIMITED"),
            ("SINGLE-OP", "SWL"),
            ("CHECKLOG", "ONE"),
        ] {
            for qsos in [&both[..], &none[..], &missing[..]] {
                let text = v150_export(qsos, operator, transmitter)
                    .unwrap_or_else(|e| panic!("{operator}/{transmitter}: {e}"));
                assert!(
                    v150_qso_lines(&text)
                        .iter()
                        .all(|l| l.split_whitespace().count() == 11),
                    "{operator}/{transmitter}: {text}"
                );
            }
        }
    }

    #[test]
    fn v150_cabrillo_exchange_columns_are_dynamic_and_byte_identical_up_to_six() {
        // Wymiany ≤ 6 znaków: dokładnie dotychczasowy układ `{:6}` (bajt w bajt).
        let short = [
            s7_session_qso("W1AW", "1200", "001", Some("15")),
            s7_session_qso("K1ABC", "1201", "ABCDEF", Some("123456")),
        ];
        let text = v150_export(&short, "SINGLE-OP", "ONE").unwrap();
        let expected_short = [
            "QSO: 14000 CW 2026-04-04 1200 SP6INA        599 001    W1AW          599 15    ",
            "QSO: 14000 CW 2026-04-04 1201 SP6INA        599 ABCDEF K1ABC         599 123456",
        ];
        assert_eq!(v150_qso_lines(&text), expected_short);

        // Dłuższe wymiany: osobna szerokość kolumny nadanej i odebranej = najdłuższa wymiana.
        let long = [
            s7_session_qso("W1AW", "1200", "001 A 72 CT", Some("15")),
            s7_session_qso("K1ABC", "1201", "002", Some("ABCDEFGHIJ")),
        ];
        let text = v150_export(&long, "SINGLE-OP", "ONE").unwrap();
        let lines = v150_qso_lines(&text);
        assert_eq!(
            lines,
            [
                "QSO: 14000 CW 2026-04-04 1200 SP6INA        599 001 A 72 CT W1AW          599 15        ",
                "QSO: 14000 CW 2026-04-04 1201 SP6INA        599 002         K1ABC         599 ABCDEFGHIJ",
            ]
        );
        assert!(lines.iter().all(|l| l.len() == lines[0].len()), "aligned");
        // Najdłuższa dopuszczalna (32) przechodzi, dłuższa — błąd ze znakiem.
        let max = "Y".repeat(MAX_EXCHANGE_LEN);
        assert!(
            v150_export(
                &[s7_session_qso("W1AW", "1200", &max, Some("1"))],
                "SINGLE-OP",
                "ONE"
            )
            .is_ok()
        );
        let over = "Y".repeat(MAX_EXCHANGE_LEN + 1);
        assert!(matches!(
            v150_export(&[s7_session_qso("W1AW", "1200", "1", Some(&over))], "SINGLE-OP", "ONE"),
            Err(ContestError::InvalidContestExchange { detail, .. }) if detail.starts_with("W1AW: received")
        ));
    }

    /// Testowy parser tokenów wiersza `QSO:` (O5: SPLogbook nie importuje Cabrillo).
    fn v150_parse_qso_line(line: &str, with_t: bool) -> (Vec<String>, Option<u8>) {
        let tokens: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        assert_eq!(tokens[0], "QSO:");
        let expected = if with_t { 12 } else { 11 };
        assert_eq!(tokens.len(), expected, "{line}");
        let t = with_t.then(|| tokens[11].parse::<u8>().expect("t is a digit"));
        (tokens[1..11].to_vec(), t)
    }

    #[test]
    fn v150_cabrillo_round_trip_by_tokens_and_adif_keeps_the_transmitter_id() {
        let mut qsos = Vec::new();
        for (n, call) in ["W1AW", "K1ABC", "DL1XYZ", "JA1AAA"].iter().enumerate() {
            let mut q = v150_tx_qso(call, &format!("12{n:02}"), Some((n % 2) as u8));
            q.stx_string = Some(format!("{:03}", n + 1));
            q.srx_string = Some(format!("EXCH{n}LONGER"));
            qsos.push(q);
        }
        let text = v150_export(&qsos, "MULTI-OP", "TWO").unwrap();
        let lines = v150_qso_lines(&text);
        assert_eq!(lines.len(), qsos.len());
        for (line, q) in lines.iter().zip(&qsos) {
            let (fields, t) = v150_parse_qso_line(line, true);
            assert_eq!(fields[0], "14000");
            assert_eq!(fields[1], "CW");
            assert_eq!(fields[2], "2026-04-04");
            assert_eq!(fields[4], "SP6INA");
            assert_eq!(fields[5], q.rst_sent);
            assert_eq!(Some(fields[6].as_str()), q.stx_string.as_deref());
            assert_eq!(fields[7], q.callsign);
            assert_eq!(fields[8], q.rst_rcvd);
            assert_eq!(Some(fields[9].as_str()), q.srx_string.as_deref());
            assert_eq!(t, q.tx_id, "{line}");
        }
        // ADIF przenosi `tx_id` (APP_SPLOGBOOK_TX_ID), więc eksport po imporcie ADIF jest taki sam.
        let adif = crate::core::adif::export_adif(&qsos);
        let back = crate::core::adif::parse_adif(&adif);
        assert_eq!(
            back.iter().map(|q| q.tx_id).collect::<Vec<_>>(),
            qsos.iter().map(|q| q.tx_id).collect::<Vec<_>>()
        );
        let mut again = back;
        // Eksport ADIF dopisuje domyślną częstotliwość pasma — poza zakresem tego testu.
        for (a, q) in again.iter_mut().zip(&qsos) {
            a.freq = q.freq;
        }
        assert_eq!(v150_export(&again, "MULTI-OP", "TWO").unwrap(), text);
    }

    /// `D-05-MED-03`: w M/2, M/U i M/D każde pasmo ma własne numery od 001 (CQ WPX 2026, IV).
    #[test]
    fn v160_7b_cqwpx_serials_are_checked_per_band_with_many_transmitters() {
        let serial = |call: &str, band: &str, stx: &str| {
            let mut q = sample_qso(call, band, "CW", "599", "599");
            q.stx_string = Some(stx.to_string());
            q
        };
        let bands = [
            serial("A1A", "20m", "001"),
            serial("B1B", "40m", "001"),
            serial("C1C", "20M", "002"),
            serial("D1D", "40m", "002"),
        ];
        assert!(validate_cqwpx_serial_policy(true, &bands).is_ok());
        assert!(matches!(
            validate_cqwpx_serial_policy(false, &bands),
            Err(ContestError::InvalidSerialNumber(_))
        ));
        let repeated = [serial("A1A", "20m", "002"), serial("B1B", "20m", "002")];
        assert!(matches!(
            validate_cqwpx_serial_policy(true, &repeated),
            Err(ContestError::InvalidSerialNumber(_))
        ));
    }

    /// Eksport ostrzega o złym numerze i złej kolejności, ale nie zatrzymuje dziennika.
    #[test]
    fn v160_7b_the_export_checks_the_sent_serials() {
        let mut session = crate::core::contest_session::ContestSession::start(
            "CQ WPX Contest (CW)",
            "DEFAULT",
            "#".to_string(),
            0,
        );
        for bad in ["000", "ABC"] {
            let qsos = [s7_session_qso("K1ABC", "120000", bad, Some("015"))];
            assert!(
                matches!(
                    check_sent_serials(&session, &qsos),
                    Err(ContestError::InvalidSerialNumber(text)) if text.starts_with("K1ABC")
                ),
                "{bad}"
            );
            assert!(v150_export(&qsos, "SINGLE-OP", "ONE").is_ok(), "{bad}");
        }
        // Dwa QSO z tej samej minuty mogą stać w dzienniku w dowolnej kolejności.
        let same_minute = [
            s7_session_qso("K1ABC", "120000", "002", Some("015")),
            s7_session_qso("K2ABC", "120000", "001", Some("016")),
        ];
        assert!(check_sent_serials(&session, &same_minute).is_ok());
        let backwards = [
            s7_session_qso("K1ABC", "120000", "002", Some("015")),
            s7_session_qso("K2ABC", "120500", "001", Some("016")),
        ];
        assert!(check_sent_serials(&session, &backwards).is_err());
        assert!(
            v150_export(&backwards, "SINGLE-OP", "ONE").is_ok(),
            "the log is still exported"
        );
        session.contest_id = "CQ-WW-CW".to_string();
        assert!(check_sent_serials(&session, &backwards).is_ok());
    }
    fn c_06_input<'a>(
        qsos: &'a [QsoRecord],
        callsign: &'a str,
        name: &'a str,
    ) -> CabrilloInput<'a> {
        CabrilloInput {
            contest_name: "SP DX Contest",
            callsign,
            operator: name,
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 1,
            qsos,
            transmitter_category: None,
            operator_category: None,
        }
    }

    /// `10B.1a` (`C-06`): znak stacji i korespondenta tylko z drukowalnego ASCII bez białych
    /// znaków, a pola nagłówka bez znaków sterujących — CR/LF nie wstrzykną `END-OF-LOG:` ani
    /// dodatkowego `QSO:` (fail-closed w `build` i `build_contest_log`).
    #[test]
    fn c_06_control_characters_cannot_inject_cabrillo_lines() {
        let good = vec![sample_qso("K1ABC", "20m", "CW", "599", "599")];
        assert!(build(&c_06_input(&good, "SP6INA", "Mariusz")).is_ok());
        for his in [
            "SP1\nEND-OF-LOG",
            "SP1 ABC",
            "SP1\tABC",
            "SP1\rX",
            "SP\u{7f}1",
        ] {
            let qsos = vec![sample_qso(his, "20m", "CW", "599", "599")];
            let err = build(&c_06_input(&qsos, "SP6INA", "Mariusz")).unwrap_err();
            assert!(
                err.to_string().contains("printable ASCII"),
                "{his:?}: {err}"
            );
        }
        for (call, name) in [
            ("SP6\nINA", "Mariusz"),
            ("SP6 INA", "Mariusz"),
            (
                "SP6INA",
                "Mariusz\r\nQSO: 14000 CW 2026-04-04 1200 X 599 1 Y 599 1",
            ),
            ("SP6INA", "Tab\tName"),
        ] {
            assert!(
                build(&c_06_input(&good, call, name)).is_err(),
                "{call:?} / {name:?}"
            );
        }

        let qsos = vec![s7_session_qso("K1ABC", "120000", "001", Some("015"))];
        let categories = crate::core::contest_session::CabrilloCategories::default();
        let address = vec!["Wroclaw".to_string()];
        let base = s7_log(&qsos, &categories, &address);
        assert!(build_contest_log(&base).is_ok());
        let bad_address = vec!["Wroclaw\nEND-OF-LOG:".to_string()];
        let mut header_cases = vec![
            CabrilloLog {
                callsign: "SP6\rINA",
                ..base.clone()
            },
            CabrilloLog {
                name: "Jan\nQSO: x",
                ..base.clone()
            },
            CabrilloLog {
                address: &bad_address,
                ..base.clone()
            },
            CabrilloLog {
                email: "a@b.pl\r\nX-LOG: 1",
                ..base.clone()
            },
            CabrilloLog {
                grid_locator: "JO81\tLC",
                ..base.clone()
            },
        ];
        let mut location = categories.clone();
        location.location = "DX\nEND-OF-LOG:".to_string();
        let mut club = categories.clone();
        club.club = "Club\r".to_string();
        let mut soapbox_nul = categories.clone();
        soapbox_nul.soapbox = "great\u{0}conditions".to_string();
        header_cases.push(CabrilloLog {
            categories: &location,
            ..base.clone()
        });
        header_cases.push(CabrilloLog {
            categories: &club,
            ..base.clone()
        });
        header_cases.push(CabrilloLog {
            categories: &soapbox_nul,
            ..base.clone()
        });
        for case in &header_cases {
            assert!(build_contest_log(case).is_err(), "{case:?}");
        }
        // SOAPBOX z wieloma liniami (pole tekstowe) — nowe linie to tylko separatory słów.
        let mut soapbox = categories.clone();
        soapbox.soapbox = "Line one\nline two\r\n\tthree".to_string();
        let text = build_contest_log(&CabrilloLog {
            categories: &soapbox,
            ..base.clone()
        })
        .unwrap();
        assert!(
            text.contains("SOAPBOX: Line one line two three\n"),
            "{text}"
        );
        let his = vec![s7_session_qso("K1\nABC", "120000", "001", Some("015"))];
        assert!(build_contest_log(&CabrilloLog { qsos: &his, ..base }).is_err());
    }

    /// `10B.1g` (`R2-03`): nowa linia na brzegu nazwy zawodów nie przechodzi do `CONTEST:`,
    /// a spacje z brzegów nie trafiają do pliku.
    #[test]
    fn r2_03_contest_name_cannot_inject_a_header_line() {
        let qsos = vec![sample_qso("K1ABC", "20m", "CW", "599", "599")];
        let with_name = |contest_name| CabrilloInput {
            contest_name,
            ..c_06_input(&qsos, "SP6INA", "Mariusz")
        };
        for name in ["\nCQ-WW-CW", "CQ-WW-CW\r\n", "CQ-WW-CW\t", "CQ\nWW"] {
            assert!(build(&with_name(name)).is_err(), "{name:?}");
        }
        let text = build(&with_name("  CQ-WW-CW ")).unwrap();
        assert!(text.contains("\nCONTEST: CQ-WW-CW\n"), "{text}");
        assert_eq!(text, build(&with_name("CQ-WW-CW")).unwrap());
    }

    /// `10B.1a` (`C-08`): numer 0 i nienumeryczny `stx_string` są odrzucane przez
    /// `validate_cqwpx_serial_policy` (wcześniej: 0 przechodził, tekst był cicho pomijany).
    #[test]
    fn c_08_cqwpx_serial_policy_rejects_zero_and_non_numeric_serials() {
        let with_serial = |call: &str, time: &str, stx: Option<u32>, text: Option<&str>| {
            let mut q = sample_qso(call, "20m", "CW", "599", "599");
            q.time_on = time.to_string();
            q.stx = stx;
            q.stx_string = text.map(str::to_string);
            q
        };
        let one = false;
        let zero = [with_serial("K1A", "120000", Some(0), None)];
        let err = validate_cqwpx_serial_policy(one, &zero).unwrap_err();
        assert!(matches!(err, ContestError::InvalidSerialNumber(_)), "{err}");
        let zero_text = [with_serial("K1A", "120000", None, Some("000"))];
        assert!(validate_cqwpx_serial_policy(one, &zero_text).is_err());
        let text = [
            with_serial("K1A", "120000", None, Some("001")),
            with_serial("K1B", "120100", None, Some("ABC")),
        ];
        let err = validate_cqwpx_serial_policy(one, &text).unwrap_err();
        assert!(err.to_string().contains("not a number"), "{err}");
        // Pusty tekst — numer z pola `stx`; poprawna sekwencja przechodzi.
        let ok = [
            with_serial("K1A", "120000", None, Some("001")),
            with_serial("K1B", "120100", Some(2), Some("  ")),
            with_serial("K1C", "120200", Some(3), None),
        ];
        assert!(validate_cqwpx_serial_policy(one, &ok).is_ok());
    }

    /// `R3-LOW-07`: oba eksporty tak samo sprawdzają i przycinają nazwę zawodów oraz odrzucają
    /// jednego operatora na kilku nadajnikach.
    #[test]
    fn v160_5b_both_exports_check_the_header_the_same_way() {
        let qsos = vec![s7_session_qso("K1ABC", "120000", "001", Some("015"))];
        let address = vec!["Wroclaw".to_string()];
        let categories = crate::core::contest_session::CabrilloCategories::default();
        let session = |contest_id: &str| {
            let mut log = s7_log(&qsos, &categories, &address);
            log.contest_id = contest_id;
            build_contest_log(&log)
        };
        let plain = |contest_name: &str, transmitter, operator| {
            build(&CabrilloInput {
                contest_name,
                callsign: " SP6INA ",
                operator: "Jan",
                city: "Wroclaw",
                country: "Poland",
                claimed_score: 15,
                qsos: &qsos,
                transmitter_category: transmitter,
                operator_category: operator,
            })
        };
        for bad in ["CQ-WW-CW\n", "\tCQ-WW-CW", "CQ-WW-CW\r\nX: 1"] {
            assert!(session(bad).is_err(), "{bad:?}");
            assert!(plain(bad, None, None).is_err(), "{bad:?}");
        }
        // Spacje wokół nazwy nie zmieniają pliku, także wiersza `CLAIMED-SCORE`.
        assert_eq!(
            session("  CQ-WW-CW ").unwrap(),
            session("CQ-WW-CW").unwrap()
        );
        let text = plain("  CQ-WW-CW ", None, None).unwrap();
        assert_eq!(text, plain("CQ-WW-CW", None, None).unwrap());
        assert!(text.contains("\nCALLSIGN: SP6INA\n"), "{text}");
        assert!(text.contains("\nOPERATORS: SP6INA\n"), "{text}");

        for transmitter in [
            CabrilloTransmitterCategory::Two,
            CabrilloTransmitterCategory::Unlimited,
        ] {
            for operator in [None, Some(CabrilloOperatorCategory::SingleOp)] {
                let err = plain("CQ-WW-CW", Some(transmitter), operator).unwrap_err();
                assert!(err.to_string().contains("contradicts"), "{err}");
            }
        }
    }

    /// `10B.1a` (`C-09`): `CATEGORY-TRANSMITTER` ściśle według WWROF (bez aliasów `SINGLE`,
    /// `MULTI-TWO`, `MULTI-MULTI`) i bez sprzecznej pary `SINGLE-OP` + `TWO` / `UNLIMITED`.
    #[test]
    fn c_09_transmitter_category_is_strict_and_consistent() {
        let qsos = vec![s7_session_qso("K1ABC", "120000", "001", Some("015"))];
        let address = vec!["Wroclaw".to_string()];
        for alias in [
            "SINGLE",
            "MULTI-TWO",
            "MULTI-MULTI",
            "MULTI-UNLIMITED",
            "one",
        ] {
            let mut categories = crate::core::contest_session::CabrilloCategories::default();
            categories.transmitter = alias.to_string();
            let err = build_contest_log(&s7_log(&qsos, &categories, &address)).unwrap_err();
            assert!(
                matches!(err, ContestError::UnsupportedContestCategory(ref t) if t.contains("CATEGORY-TRANSMITTER")),
                "{alias}: {err}"
            );
        }
        let mut categories = crate::core::contest_session::CabrilloCategories::default();
        categories.operator = "SINGLE-OP".to_string();
        // `10B.1g` (`F-MED-23`): także `UNLIMITED`.
        for transmitter in ["TWO", "UNLIMITED"] {
            categories.transmitter = transmitter.to_string();
            let err = build_contest_log(&s7_log(&qsos, &categories, &address)).unwrap_err();
            assert!(err.to_string().contains("contradicts"), "{err}");
        }
        categories.transmitter = "TWO".to_string();
        let mut qsos_tx = qsos.clone();
        qsos_tx[0].tx_id = Some(0);
        categories.operator = "MULTI-OP".to_string();
        assert!(build_contest_log(&s7_log(&qsos_tx, &categories, &address)).is_ok());
    }
}

/// STAGE-V140-S17F (H-16): raporty w dB emisji cyfrowych (D6) i oznaczenia pasm od 50 MHz.
#[cfg(test)]
mod s17f_tests {
    use super::*;

    /// Jeden wiersz `QSO:` bez kolumny `t` (testy pól i walidacji).
    fn write_qso_line(
        out: &mut String,
        my_callsign: &str,
        qso: &QsoRecord,
        my_exch: &str,
        his_exch: &str,
    ) -> Result<(), ContestError> {
        let line = qso_line(my_callsign, qso, my_exch, his_exch)?;
        write_qso_lines(out, &[line], None);
        Ok(())
    }

    fn qso(band: &str, mode: &str, freq: Option<f64>, rst_sent: &str, rst_rcvd: &str) -> QsoRecord {
        let mut q = QsoRecord::new("DL1XYZ", band, mode);
        q.freq = freq;
        q.rst_sent = rst_sent.to_string();
        q.rst_rcvd = rst_rcvd.to_string();
        q.qso_date = "20260404".to_string();
        q.time_on = "120000".to_string();
        q
    }

    fn line(q: &QsoRecord) -> Result<String, ContestError> {
        let mut out = String::new();
        write_qso_line(&mut out, "SP6INA", q, "001", "042").map(|()| out)
    }

    #[test]
    fn h16_digital_modes_accept_signed_db_reports() {
        for (sent, rcvd) in [("-10", "+05"), ("+00", "-24"), ("-5", "+9"), ("-10", "599")] {
            let text = line(&qso("20m", "FT8", Some(14.074), sent, rcvd))
                .unwrap_or_else(|e| panic!("{sent}/{rcvd}: {e}"));
            assert!(text.contains(&format!(" {sent} ")), "{text}");
            assert!(text.contains(&format!(" {rcvd} ")), "{text}");
            assert!(text.trim_end().ends_with("042"), "{text}");
        }
        assert_eq!(format_and_validate_rst("-10", "DG"), Ok("-10".to_string()));
        assert_eq!(
            format_and_validate_rst(" +05 ", "DG"),
            Ok("+05".to_string())
        );
        for bad in ["-", "+", "--10", "-100", "10-", "-1a", "+51", "+-5"] {
            assert!(format_and_validate_rst(bad, "DG").is_err(), "{bad}");
        }
        for mode in ["CW", "PH", "RY", "FM"] {
            assert!(format_and_validate_rst("-10", mode).is_err(), "{mode}");
        }
        assert!(line(&qso("20m", "FT4", Some(14.080), "-12", "-07")).is_ok());
    }

    #[test]
    fn h16_bands_from_50_mhz_use_the_cabrillo_band_designators() {
        for (band, freq, expected) in [
            ("6m", Some(50.150), "50"),
            ("4m", Some(70.200), "70"),
            ("2m", Some(144.300), "144"),
            ("1.25m", Some(222.100), "222"),
            ("70cm", Some(432.200), "432"),
            ("33cm", Some(903.100), "902"),
            ("23cm", Some(1296.200), "1.2G"),
            ("13cm", Some(2320.100), "2.3G"),
            ("9cm", Some(3400.100), "3.4G"),
            ("6cm", Some(5760.100), "5.7G"),
            ("3cm", Some(10368.100), "10G"),
            ("1.25cm", Some(24048.100), "24G"),
            ("6mm", Some(47088.100), "47G"),
            ("4mm", Some(76032.100), "75G"),
            ("2.5mm", Some(122_250.100), "122G"),
            ("2mm", Some(134_928.100), "134G"),
            ("1mm", Some(241_920.100), "241G"),
            ("2m", None, "144"),
            ("70CM", None, "432"),
            ("23cm", None, "1.2G"),
            ("13cm", None, "2.3G"),
            ("3cm", None, "10G"),
        ] {
            let text = line(&qso(band, "CW", freq, "599", "599"))
                .unwrap_or_else(|e| panic!("{band}: {e}"));
            assert!(
                text.starts_with(&format!("QSO: {expected:>5} CW 2026-04-04 1200 ")),
                "{band} {freq:?}: {text}"
            );
        }
        for (band, freq, expected) in [
            ("20m", Some(14.025), "QSO: 14025 CW "),
            ("80m", Some(3.5251), "QSO:  3525 CW "),
            ("160m", None, "QSO:  1800 CW "),
        ] {
            let text = line(&qso(band, "CW", freq, "599", "599")).expect(band);
            assert!(text.starts_with(expected), "{band}: {text}");
        }
    }

    #[test]
    fn band_mapping_is_fail_closed_and_covers_microwave_bands() {
        assert_eq!(band_to_cabrillo_freq("20m").expect("20m"), 14000);
        assert!(band_to_cabrillo_freq("no-such-band").is_err());
        for band in [
            "33cm", "23cm", "13cm", "9cm", "6cm", "3cm", "1.25cm", "6mm", "4mm", "2.5mm", "2mm",
            "1mm",
        ] {
            assert!(band_to_cabrillo_freq(band).is_ok(), "{band}");
        }
    }

    #[test]
    fn phone_reports_are_59_and_cw_reports_are_599() {
        assert_eq!(format_and_validate_rst("599", "PH").expect("PH"), "59");
        assert_eq!(format_and_validate_rst("59", "FM").expect("FM"), "59");
        assert_eq!(format_and_validate_rst("", "PH").expect("PH default"), "59");
        assert_eq!(format_and_validate_rst("599", "CW").expect("CW"), "599");
        assert_eq!(
            format_and_validate_rst("", "CW").expect("CW default"),
            "599"
        );
        assert_eq!(format_and_validate_rst("599", "RY").expect("RY"), "599");
        assert_eq!(format_and_validate_rst("599", "DG").expect("DG"), "599");
    }

    #[test]
    fn unverified_contests_do_not_claim_a_score() {
        let mut qso = QsoRecord::new("W1AW", "20m", "CW");
        qso.rst_sent = "599".to_string();
        qso.rst_rcvd = "599".to_string();
        qso.stx = Some(1);
        qso.qso_date = "20260404".to_string();
        qso.time_on = "1200".to_string();
        let qsos = vec![qso];
        let unverified = CabrilloInput {
            contest_name: "ARRL DX",
            callsign: "SP6INA",
            operator: "Mariusz",
            city: "Wroclaw",
            country: "Poland",
            claimed_score: 500,
            qsos: &qsos,
            transmitter_category: None,
            operator_category: None,
        };
        let text = build(&unverified).expect("unverified log is still exported");
        assert!(!text.contains("CLAIMED-SCORE"), "{text}");
        assert!(text.contains("QSO: "), "{text}");

        let verified = CabrilloInput {
            contest_name: "SP DX Contest",
            ..unverified
        };
        let text = build(&verified).expect("verified log");
        assert!(text.contains("CLAIMED-SCORE: 500\n"), "{text}");
    }

    #[test]
    fn write_qso_line_rejects_oversized_callsign_and_exchange() {
        let mut qso = QsoRecord::new("VERYLONGCALL14", "20m", "CW");
        qso.qso_date = "20260404".to_string();
        qso.time_on = "1200".to_string();
        qso.rst_sent = "599".to_string();
        qso.rst_rcvd = "599".to_string();
        qso.stx_string = Some("001".to_string());
        qso.srx_string = Some("002".to_string());
        let mut out = String::new();
        assert!(matches!(
            write_qso_line(&mut out, "SP6INA", &qso, "001", "002"),
            Err(ContestError::InvalidContestExchange { .. })
        ));

        let mut qso_ok = QsoRecord::new("W1AW", "20m", "CW");
        qso_ok.qso_date = "20260404".to_string();
        qso_ok.time_on = "1200".to_string();
        qso_ok.rst_sent = "599".to_string();
        qso_ok.rst_rcvd = "599".to_string();
        // `v1.5.0` #7 (O3): wymiana do 32 znaków drukowalnego ASCII, niepusta po `trim()`.
        assert!(write_qso_line(&mut out, "SP6INA", &qso_ok, "1234567", "002").is_ok());
        assert!(write_qso_line(&mut out, "SP6INA", &qso_ok, "001", "ABCDEFG").is_ok());
        let longest = "X".repeat(MAX_EXCHANGE_LEN);
        assert!(write_qso_line(&mut out, "SP6INA", &qso_ok, &longest, "001").is_ok());
        let too_long = "X".repeat(MAX_EXCHANGE_LEN + 1);
        for (sent, rcvd) in [
            (too_long.as_str(), "001"),
            ("001", too_long.as_str()),
            ("  ", "001"),
            ("001", ""),
            ("00\t1", "001"),
            ("001", "0\r1"),
            ("001", "0\n1"),
            ("ŁÓDŹ", "001"),
            ("001", "\u{7f}"),
        ] {
            assert!(
                matches!(
                    write_qso_line(&mut out, "SP6INA", &qso_ok, sent, rcvd),
                    Err(ContestError::InvalidContestExchange { .. })
                ),
                "{sent:?} / {rcvd:?} must be rejected"
            );
        }
    }
}
