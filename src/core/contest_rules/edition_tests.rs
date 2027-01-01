// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Reguły zawodów według aktualnych regulaminów (`v1.6.0`, bramka 7B).

use super::{ContestId, ContestProfile, validate_exchange};
use crate::core::qso::QsoRecord;

fn qso(call: &str, on: (&str, &str), at: (u32, u32, &str), exchange: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, on.0, on.1);
    q.dxcc = Some(at.0);
    q.cqz = Some(at.1);
    q.continent = Some(at.2.to_string());
    q.srx_string = Some(exchange.to_string());
    q.qso_date = "20261017".to_string();
    q.time_on = "120000".to_string();
    q
}

fn score(id: ContestId, qsos: &[QsoRecord], my_dxcc: u32, my_zone: u32) -> (u64, u64, u64) {
    let scored =
        ContestProfile::for_id(id).score_qsos(qsos, my_dxcc, u8::try_from(my_zone).unwrap());
    let (points, mults, total) = scored.unwrap();
    (u64::from(points), mults as u64, total as u64)
}

/// `D-05-MED-04`: mnożnik WAG liczy się na paśmie raz w CW i raz w fonii.
#[test]
fn v160_7b_wag_counts_a_multiplier_once_in_cw_and_once_in_phone() {
    let dl = (230, 14, "EU");
    let doks = [
        qso("DL1AAA", ("20m", "CW"), dl, "A01"),
        qso("DL1AAA", ("20m", "SSB"), dl, "A01"),
        qso("DL2BBB", ("20m", "CW"), dl, "B02"),
        qso("DL2BBB", ("20m", "USB"), dl, "B02"),
    ];
    assert_eq!(score(ContestId::Wag, &doks, 269, 15).1, 4);
    let countries = [
        qso("K1ABC", ("20m", "CW"), (291, 5, "NA"), "001"),
        qso("K1ABC", ("20m", "SSB"), (291, 5, "NA"), "002"),
    ];
    assert_eq!(score(ContestId::Wag, &countries, 230, 14).1, 2);
}

/// `D-05-MED-05`: stacje DL liczą też kraje WAE oraz IG9/IH9.
#[test]
fn v160_7b_wag_counts_the_wae_countries_for_german_stations() {
    let italy = (248, 15, "EU");
    let qsos = [
        qso("I1ABC", ("20m", "CW"), italy, "001"),
        qso("IT9ABC", ("20m", "CW"), italy, "002"),
        qso("IH9ABC", ("20m", "CW"), (248, 33, "AF"), "003"),
    ];
    assert_eq!(score(ContestId::Wag, &qsos, 230, 14).1, 3);
}

/// `D-05-MED-06`: regulamin JARL dopuszcza 160 m także w SSB.
#[test]
fn v160_7b_all_asian_ssb_has_the_160_m_band() {
    let qsos = [qso("JA1ABC", ("160m", "SSB"), (339, 25, "AS"), "45")];
    assert_eq!(score(ContestId::AllAsianSsb, &qsos, 269, 15), (3, 1, 3));
}

/// `G-05-MED-05`: strefa CQ nie wyznacza kontynentu własnej stacji.
#[test]
fn v160_7b_the_own_continent_comes_from_the_country() {
    let japan = [qso("JA1ABC", ("20m", "CW"), (339, 25, "AS"), "001")];
    let germany = [qso("DL1ABC", ("20m", "CW"), (230, 14, "EU"), "001")];
    // Singapur, Malezja Zachodnia i Izrael: Azja, więc 1 punkt za Japonię.
    for (country, zone) in [(381, 28), (299, 28), (336, 20)] {
        assert_eq!(
            score(ContestId::CqWpxCw, &japan, country, zone).0,
            1,
            "{country}"
        );
        assert_eq!(
            score(ContestId::CqWpxCw, &germany, country, zone).0,
            3,
            "{country}"
        );
    }
    // Grenlandia: Ameryka Północna.
    assert_eq!(score(ContestId::CqWpxCw, &germany, 237, 40).0, 3);
    // Lampedusa: Afryka.
    assert_eq!(score(ContestId::CqWpxCw, &germany, 248, 33).0, 3);
    let lower = [qso("DL1ABC", ("20m", "CW"), (230, 14, "eu"), "001")];
    assert_eq!(score(ContestId::CqWpxCw, &lower, 269, 15).0, 1);
}

/// `G-05-MED-09`: liczy się strefa, którą podała stacja, a wymiana USA w RTTY zachowuje stan.
#[test]
fn v160_7b_cq_ww_takes_the_zone_from_the_exchange() {
    let usa = (291, 5, "NA");
    let qsos = [
        qso("K1ABC", ("20m", "CW"), usa, "05"),
        qso("K6ABC", ("20m", "CW"), usa, "03"),
    ];
    assert_eq!(score(ContestId::CqWwCw, &qsos, 269, 15).1, 3);

    let rtty = ContestProfile::for_id(ContestId::CqWwRtty);
    let mut call = qso("K1ABC", ("20m", "RTTY"), usa, "05 NY");
    assert_eq!(
        validate_exchange(&rtty, &call, false, 269).unwrap(),
        "05 NY"
    );
    call.cqz = None;
    assert_eq!(
        validate_exchange(&rtty, &call, false, 269).unwrap(),
        "05 NY"
    );
    call.stx_string = Some("04 ON".to_string());
    assert_eq!(validate_exchange(&rtty, &call, true, 1).unwrap(), "04 ON");
}
