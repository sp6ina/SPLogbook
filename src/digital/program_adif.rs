// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Rekord ADIF łączności zapisanej w innym programie (WSJT-X, JS8Call, FLDigi).

use crate::core::adif::AdifEngine;
use crate::core::qso::QsoRecord;

/// Najdłuższy przyjmowany rekord: programy wysyłają jedno QSO w jednym pakiecie UDP albo
/// w jednej linii, więc dłuższy tekst nie jest rekordem.
pub const MAX_RECORD_LEN: usize = 64 * 1024;

/// Pierwsze QSO z tekstu ADIF. Znacznik `<EOR>` może nie wystąpić (JS8Call go nie wysyła).
/// Raport, którego w rekordzie nie ma, zostaje pusty: domyślne `599` nie jest raportem.
pub fn qso_from_record(text: &str) -> Option<QsoRecord> {
    if text.len() > MAX_RECORD_LEN {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let closed = if lower.contains("<eor>") {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(format!("{text}<EOR>"))
    };
    let mut qso = AdifEngine::parse_reader(std::io::Cursor::new(closed.as_bytes()))
        .into_iter()
        .next()
        .filter(|qso| !qso.callsign.trim().is_empty())?;
    if !lower.contains("<rst_sent:") {
        qso.rst_sent.clear();
    }
    if !lower.contains("<rst_rcvd:") {
        qso.rst_rcvd.clear();
    }
    // Pusta wartość pola to brak danych.
    for field in [
        &mut qso.time_off,
        &mut qso.name,
        &mut qso.qth,
        &mut qso.gridsquare,
        &mut qso.state,
        &mut qso.country,
        &mut qso.comment,
        &mut qso.my_gridsquare,
        &mut qso.tx_pwr,
        &mut qso.operator,
        &mut qso.station_callsign,
        &mut qso.srx_string,
        &mut qso.stx_string,
        &mut qso.cnty,
        &mut qso.iota,
        &mut qso.qsl_via,
    ] {
        if field.as_deref().is_some_and(|v| v.trim().is_empty()) {
            *field = None;
        }
    }
    Some(qso)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_without_a_report_has_no_report() {
        let head = "<CALL:5>K1ABC<BAND:3>20m<MODE:3>FT8<QSO_DATE:8>20260102<TIME_ON:4>1015";
        let qso = qso_from_record(head).unwrap();
        assert_eq!((qso.rst_sent.as_str(), qso.rst_rcvd.as_str()), ("", ""));
        let qso = qso_from_record(&format!("{head}<rst_sent:3>-07<NAME:0><eor>")).unwrap();
        assert_eq!((qso.rst_sent.as_str(), qso.rst_rcvd.as_str()), ("-07", ""));
        assert_eq!(qso.name, None);
    }

    #[test]
    fn text_that_is_not_one_record_gives_nothing() {
        for text in [
            "",
            "<EOR>",
            "garbage",
            "<BAND:3>20m<MODE:3>FT8<QSO_DATE:8>20260102<TIME_ON:4>1015<EOR>",
            "<CALL:0><BAND:3>20m<QSO_DATE:8>20260102<TIME_ON:4>1015<EOR>",
            "<CALL:9999>K1ABC<EOR>",
            "<FLDIGI_TEST:4>Test<STATION_CALLSIGN:5>W1HKJ<EOR>",
        ] {
            assert!(qso_from_record(text).is_none(), "{text}");
        }
        assert!(qso_from_record(&"x".repeat(MAX_RECORD_LEN + 1)).is_none());
    }
}
