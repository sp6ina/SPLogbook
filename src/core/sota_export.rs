// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Dedykowany eksport łączności do oficjalnego formatu SOTA V2 CSV (Summits on the Air)

use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use std::fmt::Write as _;

#[derive(Debug)]
pub enum SotaExportError {
    InvalidDate {
        callsign: String,
    },
    InvalidTime {
        callsign: String,
    },
    /// Znak albo szczyt z niedozwolonym znakiem (`F-MED-22`); znaki sterujące zapisane jawnie.
    InvalidField {
        callsign: String,
        value: String,
    },
}

impl std::fmt::Display for SotaExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDate { callsign } => write!(f, "Invalid date in QSO with {callsign}"),
            Self::InvalidTime { callsign } => write!(f, "Invalid time in QSO with {callsign}"),
            Self::InvalidField { callsign, value } => {
                write!(
                    f,
                    "Invalid characters in \"{value}\" in QSO with {callsign}"
                )
            }
        }
    }
}

impl std::error::Error for SotaExportError {}

impl SotaExportError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::InvalidField { callsign, value } => Msg::new(key::SOTA_ERR_FIELD)
                .arg("call", callsign)
                .arg("value", value),
            Self::InvalidDate { .. } | Self::InvalidTime { .. } => {
                Msg::new(key::SOTA_ERR_EXPORT).arg("err", self.to_string())
            }
        }
    }
}

/// Eksportuje wektor łączności do oficjalnego formatu SOTA Database V2 CSV
/// Specyfikacja formatu:
/// V2,[MyCall],[MySOTA],[Date:DD/MM/YY],[Time:HH:MM],[Band:e.g. 14MHz],[Mode],[HisCall],[HisSOTA],[Notes]
///
/// Strony QSO (F-19): kolumna `[MySOTA]` zawsze opisuje **własny** szczyt stacji
/// logującej (`QsoRecord::my_sota_ref`), a kolumna `[HisSOTA]` szczyt
/// korespondenta (`QsoRecord::sota_ref`). `my_sota` jest wyłącznie wartością
/// domyślną kontekstu aktywacji — używana tylko wtedy, gdy rekord nie niesie
/// własnej referencji. Dzięki temu log z wieloma szczytami i log S2S eksportują
/// rzeczywistą referencję każdego rekordu, a nie jedną wartość dla całego pliku.
///
/// `F-MED-22`: V2 nie ma cytowania pól, więc uwagi, pasmo i emisja są czyszczone ze znaków, które
/// zaczęłyby nowe pole albo wiersz, a znak lub szczyt z takim znakiem to błąd z nazwą QSO.
pub fn export_sota_csv(
    qsos: &[QsoRecord],
    my_call: &str,
    my_sota: &str,
) -> Result<String, SotaExportError> {
    let mut out = String::new();

    for q in qsos {
        let clean_my_call = reference(my_call, q)?;
        let own_summit = q
            .my_sota_ref
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(my_sota);
        let clean_my_sota = reference(own_summit, q)?;
        let date_formatted =
            format_sota_date(&q.qso_date).map_err(|()| SotaExportError::InvalidDate {
                callsign: visible(&q.callsign),
            })?;
        let time_formatted =
            format_sota_time(&q.time_on).map_err(|()| SotaExportError::InvalidTime {
                callsign: visible(&q.callsign),
            })?;
        let band_formatted = format_sota_band(&free_text(&q.band));
        let mode_formatted = free_text(&q.mode).to_uppercase();
        let his_call = reference(&q.callsign, q)?;
        let his_sota = reference(q.sota_ref.as_deref().unwrap_or(""), q)?;
        let notes = free_text(q.comment.as_deref().unwrap_or(""));

        let _ = writeln!(
            out,
            "V2,{clean_my_call},{clean_my_sota},{date_formatted},{time_formatted},{band_formatted},{mode_formatted},{his_call},{his_sota},{notes}"
        );
    }

    Ok(out)
}

/// Znak albo szczyt: litery i cyfry ASCII, `/` i `-`. Inny znak to błąd, a nie cicha zmiana.
fn reference(value: &str, qso: &QsoRecord) -> Result<String, SotaExportError> {
    let value = value.trim();
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-'))
    {
        Ok(value.to_ascii_uppercase())
    } else {
        Err(SotaExportError::InvalidField {
            callsign: visible(&qso.callsign),
            value: visible(value),
        })
    }
}

/// Tekst operatora: przecinek zmienia się w średnik, a ciąg pozostałych znaków łamiących wiersz
/// w jedną spację.
fn free_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut gap = false;
    for c in value.chars() {
        if c != ',' && breaks_the_row(c) {
            gap = true;
            continue;
        }
        if std::mem::take(&mut gap) && !out.ends_with(' ') && c != ' ' {
            out.push(' ');
        }
        out.push(if c == ',' { ';' } else { c });
    }
    out.trim().to_string()
}

/// Wartość do komunikatu: znaki niewidoczne jako `\n`, `\u{2028}` itd.
fn visible(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if c != ',' && breaks_the_row(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn format_sota_date(adif_date: &str) -> Result<String, ()> {
    let digits: String = adif_date.chars().filter(char::is_ascii_digit).collect();
    if digits.len() == 8 {
        // YYYYMMDD -> DD/MM/YY
        let year = &digits[2..4];
        let month = &digits[4..6];
        let day = &digits[6..8];
        Ok(format!("{day}/{month}/{year}"))
    } else {
        Err(())
    }
}

fn format_sota_time(adif_time: &str) -> Result<String, ()> {
    let digits: String = adif_time.chars().filter(char::is_ascii_digit).collect();
    if digits.len() >= 4 {
        // HHMM -> HH:MM
        Ok(format!("{}:{}", &digits[0..2], &digits[2..4]))
    } else {
        Err(())
    }
}

fn format_sota_band(band: &str) -> String {
    let clean = band.trim().to_lowercase();
    match clean.as_str() {
        "160m" => "1.8MHz".to_string(),
        "80m" => "3.5MHz".to_string(),
        "60m" => "5.3MHz".to_string(),
        "40m" => "7MHz".to_string(),
        "30m" => "10MHz".to_string(),
        "20m" => "14MHz".to_string(),
        "17m" => "18MHz".to_string(),
        "15m" => "21MHz".to_string(),
        "12m" => "24MHz".to_string(),
        "10m" => "28MHz".to_string(),
        "6m" => "50MHz".to_string(),
        "4m" => "70MHz".to_string(),
        "2m" => "144MHz".to_string(),
        "1.25m" => "220MHz".to_string(),
        "70cm" => "432MHz".to_string(),
        "33cm" => "900MHz".to_string(),
        "23cm" => "1240MHz".to_string(),
        "13cm" => "2300MHz".to_string(),
        "9cm" => "3400MHz".to_string(),
        "6cm" => "5650MHz".to_string(),
        "3cm" => "10000MHz".to_string(),
        "1.25cm" => "24000MHz".to_string(),
        other => {
            if other.ends_with("mhz") {
                other.to_uppercase()
            } else {
                format!("{}MHz", other.replace('m', ""))
            }
        }
    }
}

/// Znaki, które w pliku mogłyby zacząć nowe pole albo wiersz lub są niewidoczne.
fn breaks_the_row(c: char) -> bool {
    c.is_control() || matches!(c, ',' | '\u{2028}' | '\u{2029}')
}

pub struct SotaExporter;

impl SotaExporter {
    pub fn export_csv_v2(
        qsos: &[QsoRecord],
        my_call: &str,
        my_sota: &str,
    ) -> Result<String, SotaExportError> {
        export_sota_csv(qsos, my_call, my_sota)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sota_csv_export() {
        let mut q = QsoRecord::new("OE/SP6INA/P", "20m", "CW");
        q.qso_date = "20260920".to_string();
        q.time_on = "1430".to_string();
        q.sota_ref = Some("OE/TI-123".to_string());
        q.comment = Some("Peak summit activation".to_string());

        let csv = export_sota_csv(&[q], "SP6INA", "SP/SS-001").unwrap();
        assert!(csv.starts_with("V2,SP6INA,SP/SS-001,20/09/26,14:30,14MHz,CW,OE/SP6INA/P,OE/TI-123,Peak summit activation"));
    }

    #[test]
    fn record_local_summit_wins_over_the_activation_default() {
        let mut q = QsoRecord::new("TSTREMOTE", "20m", "CW");
        q.qso_date = "20260101".to_string();
        q.time_on = "1200".to_string();
        q.my_sota_ref = Some("aa/bb-001".to_string());
        q.sota_ref = Some("cc/dd-999".to_string());

        let csv = export_sota_csv(&[q], "TSTLOCAL", "ZZ/XX-777").expect("csv");
        // Column 3 is the record's own summit (upper-cased per the SOTA validator),
        // column 9 is the correspondent's summit. The dialog default must not win.
        assert!(
            csv.starts_with("V2,TSTLOCAL,AA/BB-001,01/01/26,12:00,14MHz,CW,TSTREMOTE,CC/DD-999,")
        );
        assert!(!csv.contains("ZZ/XX-777"));
    }

    #[test]
    fn chaser_record_leaves_the_local_column_empty() {
        let mut q = QsoRecord::new("TSTREMOTE", "20m", "CW");
        q.qso_date = "20260101".to_string();
        q.time_on = "1200".to_string();
        q.sota_ref = Some("CC/DD-999".to_string());

        let csv = export_sota_csv(&[q], "TSTLOCAL", "").expect("csv");
        // A chaser log has a blank [My Summit] and the chased summit in [His Summit].
        assert!(csv.starts_with("V2,TSTLOCAL,,01/01/26,12:00,14MHz,CW,TSTREMOTE,CC/DD-999,"));
    }

    #[test]
    fn summit_to_summit_keeps_both_distinct_references() {
        let mut q = QsoRecord::new("TSTREMOTE", "20m", "CW");
        q.qso_date = "20260101".to_string();
        q.time_on = "1200".to_string();
        q.my_sota_ref = Some("AA/BB-001".to_string());
        q.sota_ref = Some("CC/DD-999".to_string());

        let csv = export_sota_csv(&[q], "TSTLOCAL", "ZZ/XX-777").expect("csv");
        let line = csv.trim_end();
        let cols: Vec<&str> = line.split(',').collect();
        assert_eq!(cols.len(), 10, "V2 row has ten columns: {line}");
        assert_eq!(cols[2], "AA/BB-001", "local summit column");
        assert_eq!(cols[8], "CC/DD-999", "correspondent summit column");
        assert_ne!(cols[2], cols[8]);
    }

    #[test]
    fn multiple_activations_keep_their_own_local_summit_per_row() {
        let mut first = QsoRecord::new("TSTAAA", "20m", "CW");
        first.qso_date = "20260101".to_string();
        first.time_on = "1200".to_string();
        first.my_sota_ref = Some("AA/BB-001".to_string());

        let mut second = QsoRecord::new("TSTBBB", "20m", "CW");
        second.qso_date = "20260102".to_string();
        second.time_on = "1300".to_string();
        second.my_sota_ref = Some("EE/FF-002".to_string());

        let csv = export_sota_csv(&[first, second], "TSTLOCAL", "").expect("csv");
        let lines: Vec<&str> = csv.lines().collect();
        assert!(lines[0].contains(",AA/BB-001,"));
        assert!(lines[1].contains(",EE/FF-002,"));
    }

    fn sota_qso(call: &str) -> QsoRecord {
        let mut q = QsoRecord::new(call, "20m", "CW");
        q.qso_date = "20260101".to_string();
        q.time_on = "1200".to_string();
        q
    }

    /// `F-MED-22`: nowa linia, tabulator i przecinek w uwagach nie tworzą pola ani wiersza.
    #[test]
    fn v160_4b_notes_never_add_a_field_or_a_row() {
        let mut q = sota_qso("TSTREMOTE");
        q.comment = Some("pierwsza\r\nV2,FAKE,\tdruga\u{2028}trzecia\u{85}".to_string());
        let csv = export_sota_csv(&[q], "TSTLOCAL", "").expect("csv");
        assert_eq!(csv.lines().count(), 1, "{csv:?}");
        assert_eq!(csv.matches(',').count(), 9, "{csv:?}");
        assert!(csv.contains("pierwsza V2;FAKE; druga trzecia"), "{csv:?}");
    }

    /// Znak i szczyt z niedozwolonym znakiem to błąd z nazwą QSO, a nie cicha zmiana.
    #[test]
    fn v160_4b_a_damaged_call_or_summit_names_the_qso() {
        let mut call = sota_qso("TST,REMOTE");
        let error = export_sota_csv(&[call.clone()], "TSTLOCAL", "").unwrap_err();
        assert!(error.to_string().contains("TST,REMOTE"), "{error}");
        call.callsign = "TSTREMOTE".to_string();
        call.sota_ref = Some("SP/BZ-001\nV2".to_string());
        let error = export_sota_csv(&[call.clone()], "TSTLOCAL", "").unwrap_err();
        assert!(error.to_string().contains("TSTREMOTE"), "{error}");
        assert!(!error.to_string().contains('\n'), "{error}");
        call.sota_ref = None;
        call.my_sota_ref = Some("SP BZ".to_string());
        assert!(export_sota_csv(&[call.clone()], "TSTLOCAL", "").is_err());
        call.my_sota_ref = None;
        assert!(export_sota_csv(&[call.clone()], "TST;LOCAL", "").is_err());
        assert!(export_sota_csv(&[call], "TSTLOCAL", "SP/BZ,001").is_err());
    }

    /// Losowe dane w każdym polu: błąd albo dokładnie jeden wiersz z 10 polami na QSO.
    #[test]
    fn v160_4b_random_fields_keep_ten_columns_and_one_row() {
        const ALPHABET: &[char] = &[
            'A', 'z', '0', '9', '/', '-', ' ', ',', ';', '"', '\'', '\r', '\n', '\t', '\0',
            '\u{b}', '\u{c}', '\u{1b}', '\u{7f}', '\u{85}', '\u{2028}', '\u{2029}', 'ł', 'Ż',
        ];
        let mut seed = 0x4b_u64;
        let mut next = move |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % limit as u64) as usize
        };
        let mut exported = 0;
        for _ in 0..20_000 {
            let mut text = |max: usize| -> String {
                let length = next(max + 1);
                (0..length)
                    .map(|_| ALPHABET[next(ALPHABET.len())])
                    .collect()
            };
            let mut q = sota_qso("TSTREMOTE");
            q.band = text(5);
            q.mode = text(5);
            q.comment = Some(text(30));
            q.sota_ref = Some(text(1));
            q.my_sota_ref = Some(text(1));
            let Ok(csv) = export_sota_csv(&[q.clone(), q], "TSTLOCAL", "") else {
                continue;
            };
            exported += 1;
            assert!(csv.ends_with('\n'));
            let rows: Vec<&str> = csv[..csv.len() - 1].split('\n').collect();
            assert_eq!(rows.len(), 2, "{csv:?}");
            for row in rows {
                assert_eq!(row.split(',').count(), 10, "{csv:?}");
                assert!(
                    !row.chars().any(|c| c != ',' && breaks_the_row(c)),
                    "{csv:?}"
                );
            }
        }
        assert!(exported > 5_000, "{exported}");
    }
}
