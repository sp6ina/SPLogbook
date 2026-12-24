// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Cyfry skrócone w wymianie odbieranej na CW, dla wszystkich zawodów z listy.

use super::*;
use crate::core::contest_rules::{RULES, received_exchange_fields};
use ExchangeField as F;

fn read(fields: &[F], text: &str) -> ParsedExchange {
    parse_received(fields, text, true).unwrap_or_else(|e| panic!("{text}: {e}"))
}

#[test]
fn cut_numbers_are_read_like_digits() {
    let zone = [F::Rst, F::Zone];
    let serial = [F::Rst, F::Serial];
    for (fields, cut, plain) in [
        (&zone[..], "5NN15", "59915"),
        (&zone, "5NN A5", "599 15"),
        (&zone, "5nna5", "599 15"),
        (&zone, "ENN TE", "599 05"),
        (&serial, "5NNTT1", "599001"),
        (&serial, "5NN OO1", "599 001"),
        (&serial, "5NN ATTT", "599 1000"),
        (&[F::Rst, F::ItuZone], "5NN U8", "599 28"),
        (&[F::Rst, F::ZoneOrHq], "5NN U8", "599 28"),
        (&[F::Rst, F::StateOrZone], "5NN A4", "599 14"),
        (&[F::Rst, F::StateOrPower], "5NN ATT", "599 100"),
        (&[F::Rst, F::StateOrPower], "5NN 1TT", "599 100"),
        (&[F::Rst, F::Power], "5NN ATT", "599 100"),
        (&[F::Rst, F::EaProvinceOrSerial], "5NN TT1", "599 001"),
        (&[F::Rst, F::CantonOrSerial], "5NN TT1", "599 001"),
        (&[F::Rst, F::SerialOrVoivodeship], "5NN TT1", "599 001"),
        (&[F::Rst, F::Age], "5NN 4G", "599 47"),
        (&[F::Rst, F::Year], "5NN NB", "599 97"),
        (
            &[F::Rst, F::Serial, F::Time],
            "5NN TT1 AU3T",
            "599 001 1230",
        ),
    ] {
        let (cut_read, plain_read) = (read(fields, cut), read(fields, plain));
        assert_eq!(cut_read.raw, cut, "the entry is kept");
        assert_eq!(plain_read.read, None, "{plain}");
        let mut in_log = [QsoRecord::default(), QsoRecord::default()];
        apply_to_qso(&cut_read, &mut in_log[0]);
        apply_to_qso(&plain_read, &mut in_log[1]);
        assert_eq!(in_log[0].rst_rcvd, "599");
        assert_eq!(in_log[0], in_log[1], "{cut}: the log gets digits");
        // Tylko CW.
        assert!(parse_received(fields, cut, false).is_err(), "{cut}");
    }
}

/// Pola tekstowe nigdy nie są liczbą: imię, lokator, IOTA, sekcja, okręg.
#[test]
fn only_numeric_fields_are_converted() {
    for (fields, text) in [
        (vec![F::Rst, F::Grid], "5NN JOTA"),
        (vec![F::Rst, F::Serial, F::Iota], "5NN TT1 EUTT5"),
        (vec![F::Rst, F::Zone], "5NN KT"),
        (vec![F::Category, F::Section], "NA CT"),
    ] {
        let read = parse_received(&fields, text, true);
        let literal = parse_exchange(&fields, text);
        assert_eq!(read.is_ok(), literal.is_ok(), "{text}");
    }
    let name = read(&[F::Rst, F::Serial, F::Name, F::Qth], "5NN TT1 ED BONN");
    assert_eq!(name.name.as_deref(), Some("Ed"));
    assert_eq!(name.qth.as_deref(), Some("Bonn"));
}

/// Pola dwuznaczne: najpierw znaczenie dosłowne, drugie jest do pokazania.
#[test]
fn an_ambiguous_field_keeps_its_literal_meaning() {
    for state in ["TN", "NE", "ND", "NV"] {
        let parsed = read(&[F::Rst, F::StateOrPower], &format!("5NN {state}"));
        assert_eq!(parsed.state.as_deref(), Some(state));
        assert_eq!(parsed.power, None);
    }
    let parsed = read(&[F::Rst, F::StateOrPower], "5NN KW");
    assert_eq!(parsed.power.as_deref(), Some("KW"));
    assert_eq!(parsed.other.len(), 0);

    for (field, token, other) in [
        (F::SerialOrVoivodeship, "D", "8"),
        (F::StateOrZone, "AE", "15"),
        (F::StateOrPower, "NE", "95"),
        (F::EaProvinceOrSerial, "AV", "13"),
        (F::CantonOrSerial, "BE", "75"),
        (F::ZoneOrHq, "UE", "25"),
    ] {
        let parsed = read(&[F::Rst, field], &format!("5NN {token}"));
        let literal = parse_exchange(&[F::Rst, field], &format!("599 {token}")).unwrap();
        assert_eq!(
            (&parsed.state, &parsed.hq, parsed.serial),
            (&literal.state, &literal.hq, None),
            "{token}"
        );
        assert_eq!(parsed.other, [(field, other.to_string())], "{token}");
    }
    // Strefy 95 nie ma, więc nie ma czego pokazać.
    let nebraska = read(&[F::Rst, F::StateOrZone], "5NN NE");
    assert_eq!(nebraska.other.len(), 0);
}

/// Wymiana poprawna bez skrótów daje dokładnie ten sam wynik — w każdych zawodach z listy, po
/// każdej ze stron SP DX, dla wszystkich krótkich wpisów z liter i cyfr.
#[test]
fn an_exchange_valid_today_is_read_the_same_in_every_contest() {
    let mut tokens: Vec<String> = Vec::new();
    let letters: Vec<char> = ('A'..='Z').chain('0'..='9').collect();
    for a in &letters {
        tokens.push(a.to_string());
        for b in &letters {
            tokens.push(format!("{a}{b}"));
        }
    }
    for a in "TOAUVEBGDN159".chars() {
        for b in "TOAUVEBGDN159".chars() {
            for c in "TOAUVEBGDN159".chars() {
                tokens.push(format!("{a}{b}{c}"));
                tokens.push(format!("59{a}{b}{c}"));
                tokens.push(format!("5{a}{b}{c}{a}1"));
            }
        }
    }
    tokens.extend(
        [
            "EU-115", "EU115", "JO81", "JO81LC", "1234", "100W", "1KW", "KW", "QRP", "2A", "EPA",
        ]
        .map(String::from),
    );
    let good = |field: F| match field {
        F::Rst => "599",
        F::Grid => "JO81",
        F::State | F::OptionalState | F::StateOrPower | F::StateOrZone | F::Section => "CT",
        F::Iota => "EU-115",
        F::Name | F::Qth | F::Hq => "JAN",
        F::Time => "1234",
        F::Category => "2A",
        F::Voivodeship => "D",
        _ => "15",
    };
    let mut valid = 0usize;
    for rule in RULES {
        for own_is_sp in [None, Some(false), Some(true)] {
            let fields = received_exchange_fields(rule, own_is_sp);
            for at in 0..=fields.len() {
                for token in &tokens {
                    // `at == len`: cały wpis to jeden element, np. `59915`.
                    let text = if at == fields.len() {
                        token.clone()
                    } else {
                        let elements = fields.iter().enumerate();
                        elements
                            .map(|(i, f)| if i == at { token } else { good(*f) })
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let Ok(today) = parse_exchange(&fields, &text) else {
                        continue;
                    };
                    valid += 1;
                    let mut cw = read(&fields, &text);
                    cw.other.clear();
                    assert_eq!(cw, today, "{}: {text}", rule.name);
                }
            }
            if own_is_sp.is_none() && rule.name != "SP DX Contest" {
                break;
            }
        }
    }
    assert!(valid > 20_000, "{valid}");
}
