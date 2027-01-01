// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pola QSO bez własnego miejsca w tabeli: rejon RDA (`CNTY`), DOK (`DARC_DOK`), inny program
//! dyplomowy (`SIG` + `SIG_INFO`) i dowolne pole ADIF dodane w oknie edycji.

use crate::core::adif::parse_adif;
use crate::core::adif_names::ADIF_QSO_FIELDS;
use crate::core::award_refs::normalize_pota_list;
use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use crate::core::qso_change;
use std::fmt::Write;

/// DOK korespondenta w ADIF 3.1.8; w dzienniku pole dodatkowe.
pub const DOK_FIELD: &str = "DARC_DOK";
/// DXCC Niemiec: tylko tam są DOK-i.
pub const GERMANY: u32 = 230;
/// Najdłuższy DOK specjalny (DARC, „Vergabeordnung Sonder-DOK”, stan 15.03.2019).
const LONGEST_DOK: usize = 6;
/// Najdłuższa wartość pola dodanego ręcznie (znaki).
const LONGEST_VALUE: usize = 2000;
const LONGEST_NAME: usize = 64;

/// Wartość pola dodatkowego.
#[must_use]
pub fn extra<'a>(qso: &'a QsoRecord, name: &str) -> Option<&'a str> {
    let mut fields = qso.extra_fields.iter();
    let found = fields.find(|(field, _)| field.eq_ignore_ascii_case(name));
    found.map(|(_, value)| value.as_str())
}

/// Wpisuje pole dodatkowe; pusta wartość je usuwa.
pub fn set_extra(qso: &mut QsoRecord, name: &str, value: &str) {
    let place = qso
        .extra_fields
        .iter()
        .position(|(field, _)| field.eq_ignore_ascii_case(name));
    match (place, value.is_empty()) {
        (Some(place), true) => _ = qso.extra_fields.remove(place),
        (Some(place), false) => qso.extra_fields[place].1 = value.to_string(),
        (None, true) => {}
        (None, false) => {
            qso.extra_fields.push((name.to_string(), value.to_string()));
            qso.extra_fields.sort();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dok {
    /// Litera i dwie cyfry, np. `A01`.
    Regular,
    /// DOK specjalny, np. `75DARC`.
    Special,
    /// Nie wygląda na DOK; zostaje w dzienniku tak, jak go wpisano.
    Unknown,
}

#[must_use]
pub fn dok_kind(dok: &str) -> Dok {
    let dok = dok.trim().as_bytes();
    let letter = |c: &u8| c.is_ascii_alphabetic();
    if let [area, club @ ..] = dok
        && letter(area)
        && club.len() == 2
        && club.iter().all(u8::is_ascii_digit)
    {
        return Dok::Regular;
    }
    let allowed = dok.iter().all(u8::is_ascii_alphanumeric) && dok.iter().any(letter);
    if allowed && dok.len() <= LONGEST_DOK {
        Dok::Special
    } else {
        Dok::Unknown
    }
}

/// Program, który ma w dzienniku własne pole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnField {
    Pota,
    Sota,
    Wwff,
    Iota,
}

#[must_use]
pub fn own_field(programme: &str) -> Option<OwnField> {
    match programme.trim().to_ascii_uppercase().as_str() {
        "POTA" => Some(OwnField::Pota),
        "SOTA" => Some(OwnField::Sota),
        "WWFF" => Some(OwnField::Wwff),
        "IOTA" => Some(OwnField::Iota),
        _ => None,
    }
}

/// Wpisuje „inny program” korespondenta. Numer programu z własnym polem trafia do tego pola.
/// Gdy stoi tam już inna wartość, para zostaje w `SIG`, żeby nic nie zginęło. Sama nazwa takiego
/// programu bez numeru nic nie mówi, więc jej nie zapisuje.
pub fn set_programme(qso: &mut QsoRecord, name: &str, number: &str) {
    let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
    let (name, number) = (name.trim(), number.trim());
    if own_field(name).is_some() && number.is_empty() {
        (qso.sig, qso.sig_info) = (None, None);
        return;
    }
    if let (Some(own), false) = (own_field(name), number.is_empty()) {
        let number = number.to_uppercase();
        let field = match own {
            OwnField::Pota => &mut qso.pota_ref,
            OwnField::Sota => &mut qso.sota_ref,
            OwnField::Wwff => &mut qso.wwff_ref,
            OwnField::Iota => &mut qso.iota,
        };
        let present = field.as_deref().unwrap_or_default().trim().to_uppercase();
        let moved = if own == OwnField::Pota {
            // Park może mieć kilka numerów naraz.
            let mut parks: Vec<String> = Vec::new();
            for park in normalize_pota_list(&format!("{present},{number}")).split(',') {
                let park = park.trim().to_string();
                if !park.is_empty() && !parks.contains(&park) {
                    parks.push(park);
                }
            }
            Some(parks.join(","))
        } else {
            (present.is_empty() || present == number).then_some(number)
        };
        if moved.is_some() {
            *field = moved;
            (qso.sig, qso.sig_info) = (None, None);
            return;
        }
    }
    (qso.sig, qso.sig_info) = (some(name), some(number));
}

/// Dlaczego nie da się dodać pola.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldIssue {
    /// Nazwy nie ma w ADIF 3.1.8, a własna nie ma postaci `APP_PROGRAM_POLE`.
    Name(String),
    Empty,
    TooLong,
    /// Znak końca wiersza albo inny znak sterujący.
    Control,
    Number(String),
    Date(String),
    /// Dozwolone wartości.
    Choice(String),
    /// Wartość ma inną postać, niż ADIF wymaga dla tego pola.
    Value(String),
    /// Zmiana samej nazwy programu oddałaby mu numer innego programu albo zostawiła go bez numeru.
    Pair,
}

impl FieldIssue {
    #[must_use]
    pub fn msg(&self) -> Msg {
        match self {
            Self::Name(name) => Msg::new(key::QSO_ADD_FIELD_BAD_NAME).arg("field", name),
            Self::Empty => Msg::new(key::QSO_ADD_FIELD_EMPTY),
            Self::TooLong => Msg::new(key::QSO_ADD_FIELD_TOO_LONG).arg("max", LONGEST_VALUE),
            Self::Control => Msg::new(key::QSO_ADD_FIELD_CONTROL),
            Self::Number(range) => Msg::new(key::QSO_ADD_FIELD_NUMBER).arg("range", range),
            Self::Date(value) => Msg::new(key::QSO_ADD_FIELD_DATE).arg("value", value),
            Self::Choice(allowed) => Msg::new(key::QSO_ADD_FIELD_CHOICE).arg("allowed", allowed),
            Self::Value(value) => Msg::new(key::QSO_ADD_FIELD_VALUE).arg("value", value),
            Self::Pair => Msg::new(key::QSO_ADD_FIELD_PAIR),
        }
    }
}

/// Nazwa pola wielkimi literami, gdy da się je zapisać.
pub fn field_name(typed: &str) -> Result<String, FieldIssue> {
    let name = typed.trim().to_ascii_uppercase();
    let own = name.strip_prefix("APP_").is_some_and(|rest| {
        let parts = rest.split_once('_');
        parts.is_some_and(|(program, field)| !program.is_empty() && !field.is_empty())
            && rest.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && name.len() <= LONGEST_NAME
    });
    if own || ADIF_QSO_FIELDS.contains(&name.as_str()) {
        Ok(name)
    } else {
        Err(FieldIssue::Name(typed.trim().to_string()))
    }
}

/// Nazwy z ADIF pasujące do wpisanego fragmentu: najpierw te, które się nim zaczynają.
#[must_use]
pub fn matching_names(typed: &str) -> Vec<&'static str> {
    let part = typed.trim().to_ascii_uppercase();
    let names = ADIF_QSO_FIELDS.iter().copied();
    let mut found: Vec<&str> = names.filter(|name| name.contains(&part)).collect();
    found.sort_by_key(|name| !name.starts_with(&part));
    found
}

fn number_range(name: &str) -> Option<(f64, f64)> {
    Some(match name {
        "AGE" => (0.0, 120.0),
        "A_INDEX" => (0.0, 400.0),
        "K_INDEX" => (0.0, 9.0),
        "SFI" => (0.0, 300.0),
        "ANT_AZ" => (0.0, 360.0),
        "ANT_EL" => (-90.0, 90.0),
        "CQZ" | "MY_CQ_ZONE" => (1.0, 40.0),
        "ITUZ" | "MY_ITU_ZONE" => (1.0, 90.0),
        "ALTITUDE" | "MY_ALTITUDE" => (-11_000.0, 1_000_000.0),
        "DISTANCE" | "FREQ" | "FREQ_RX" | "MAX_BURSTS" | "NR_BURSTS" | "NR_PINGS" | "RX_PWR"
        | "TX_PWR" | "DXCC" | "MY_DXCC" | "FISTS" | "MY_FISTS" | "TEN_TEN" | "UKSMG" | "SRX"
        | "STX" => (0.0, f64::from(u32::MAX)),
        _ => return None,
    })
}

fn choices(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "FORCE_INIT" | "QSO_RANDOM" | "SILENT_KEY" | "SWL" => &["Y", "N"],
        "QSO_COMPLETE" => &["Y", "N", "NIL", "?"],
        "ANT_PATH" => &["G", "O", "S", "L"],
        "EQSL_AG" => &["Y", "N", "U"],
        "QSL_RCVD" | "LOTW_QSL_RCVD" | "EQSL_QSL_RCVD" | "DCL_QSL_RCVD" => {
            &["Y", "N", "R", "I", "V"]
        }
        "QSL_SENT" | "LOTW_QSL_SENT" | "EQSL_QSL_SENT" | "DCL_QSL_SENT" => {
            &["Y", "N", "R", "Q", "I"]
        }
        "QSL_RCVD_VIA" | "QSL_SENT_VIA" => &["B", "D", "E", "M"],
        _ if name.ends_with("_UPLOAD_STATUS") => &["Y", "N", "M"],
        _ if name.ends_with("_DOWNLOAD_STATUS") => &["Y", "N", "I"],
        _ => return None,
    })
}

fn is_date_field(name: &str) -> bool {
    name.ends_with("_DATE")
        || name.ends_with("QSLRDATE")
        || name.ends_with("QSLSDATE")
        || name == "QSO_DATE_OFF"
}

/// Sprawdza wartość pola ze standardu; zwraca ją w postaci do zapisu.
fn checked_value(name: &str, value: &str) -> Result<String, FieldIssue> {
    let value = value.trim();
    if value.is_empty() {
        return Err(FieldIssue::Empty);
    }
    if value.chars().count() > LONGEST_VALUE {
        return Err(FieldIssue::TooLong);
    }
    if value.chars().any(char::is_control) {
        return Err(FieldIssue::Control);
    }
    if let Some((from, to)) = number_range(name) {
        let number = value.replace(',', ".");
        let inside = number.parse::<f64>().is_ok_and(|n| n >= from && n <= to);
        return if inside {
            Ok(number)
        } else {
            Err(FieldIssue::Number(format!("{from}–{to}")))
        };
    }
    if let Some(allowed) = choices(name) {
        let value = value.to_ascii_uppercase();
        return if allowed.contains(&value.as_str()) {
            Ok(value)
        } else {
            Err(FieldIssue::Choice(allowed.join(", ")))
        };
    }
    if is_date_field(name) {
        let date = value.replace('-', "");
        return if crate::core::database::schema::chrono_utc(&date, "000000").is_some() {
            Ok(date)
        } else {
            Err(FieldIssue::Date(value.to_string()))
        };
    }
    Ok(value.to_string())
}

/// Dwa różne wzorce: wartość równa polu jednego z nich różni się od drugiego.
const TEMPLATES: [[(&str, &str); 5]; 2] = [
    [
        ("CALL", "SP1AAA"),
        ("QSO_DATE", "20260101"),
        ("TIME_ON", "0000"),
        ("BAND", "20m"),
        ("MODE", "CW"),
    ],
    [
        ("CALL", "SP2BBB"),
        ("QSO_DATE", "20250202"),
        ("TIME_ON", "0101"),
        ("BAND", "40m"),
        ("MODE", "SSB"),
    ],
];

/// QSO wczytane z jednego pola ADIF: ten sam odczyt co przy imporcie pliku.
fn read_back(
    template: &[(&'static str, &'static str)],
    fields: &[(&str, &str)],
) -> Option<QsoRecord> {
    let mut text = String::from("<EOH>");
    let base = template.iter().copied();
    let base = base.filter(|(name, _)| fields.iter().all(|(field, _)| field != name));
    for (name, value) in base.chain(fields.iter().copied()) {
        let length = value.len();
        _ = write!(text, "<{name}:{length}>{value}");
    }
    text.push_str("<EOR>");
    parse_adif(&text).pop()
}

/// Wartość pola `name` w QSO, taka jak w eksporcie ADIF.
#[must_use]
pub fn field_value(qso: &QsoRecord, name: &str) -> String {
    if let Some(value) = extra(qso, name) {
        return value.to_string();
    }
    crate::core::adif::field_of(qso, name).unwrap_or_default()
}

/// Dodaje pole ADIF do QSO. Pole, które dziennik ma w swojej kolumnie, trafia do tej kolumny,
/// a nie obok niej.
pub fn add_field(qso: &mut QsoRecord, name: &str, value: &str) -> Result<(), FieldIssue> {
    let name = field_name(name)?;
    let value = checked_value(&name, value)?;
    let bad = || FieldIssue::Value(value.clone());
    match name.as_str() {
        // Para `SIG` ma w imporcie znaczenie dopiero razem.
        "SIG" => {
            let number = qso.sig_info.clone().unwrap_or_default();
            let old = qso.sig.as_deref().unwrap_or_default().trim();
            let other = !old.is_empty() && !old.eq_ignore_ascii_case(value.trim());
            let numbered = !number.trim().is_empty();
            if (other && numbered) || (own_field(&value).is_some() && !numbered) {
                return Err(FieldIssue::Pair);
            }
            set_programme(qso, &value, &number);
            return Ok(());
        }
        "SIG_INFO" => {
            let programme = qso.sig.clone().unwrap_or_default();
            set_programme(qso, &programme, &value);
            return Ok(());
        }
        "MY_SIG" | "MY_SIG_INFO" => {
            let column = if name == "MY_SIG" {
                &mut qso.my_sig
            } else {
                &mut qso.my_sig_info
            };
            *column = Some(value);
            // Starsza wersja zapisywała to pole obok kolumny i eksport je pomijał.
            set_extra(qso, &name, "");
            return Ok(());
        }
        _ => {}
    }
    let mut changes = Vec::new();
    for template in &TEMPLATES {
        let before = read_back(template, &[]).ok_or_else(bad)?;
        let after = read_back(template, &[(&name, &value)]).ok_or_else(bad)?;
        if extra(&after, &name).is_some() {
            set_extra(qso, &name, &value);
            return Ok(());
        }
        changes = qso_change::diff(&before, &after);
        if !changes.is_empty() {
            break;
        }
    }
    // Import pominął tę wartość.
    if changes.is_empty() {
        return Err(bad());
    }
    for change in &mut changes {
        change.before = serde_json::Value::Null;
    }
    let merged = qso_change::merge(qso, &changes, qso_change::OnConflict::Overwrite);
    *qso = merged.map_err(|_| bad())?.record;
    Ok(())
}

#[cfg(test)]
#[path = "special_fields_tests.rs"]
mod tests;
