// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn qso(call: &str) -> QsoRecord {
    QsoRecord {
        id: Some(7),
        callsign: call.to_string(),
        band: "20m".to_string(),
        mode: "CW".to_string(),
        freq: Some(14.025),
        qso_date: "20261224".to_string(),
        time_on: "120000".to_string(),
        rst_sent: "599".to_string(),
        rst_rcvd: "579".to_string(),
        ..QsoRecord::default()
    }
}

fn prefix(call: &str, country: &str, dxcc: u32, cqz: u32, ituz: u32) -> PrefixInfo {
    PrefixInfo {
        callsign: call.to_string(),
        country: country.to_string(),
        arrl_prefix: String::new(),
        dxcc,
        cqz,
        ituz,
        continent: "EU".to_string(),
        latitude: 0.0,
        longitude: 0.0,
        wpx_prefix: String::new(),
        province: None,
        subdivision_code: None,
        location_precision: crate::core::prefix::LocationPrecision::EntityCentroid,
    }
}

fn lookup(call: &str) -> Option<PrefixInfo> {
    match call.get(..2) {
        Some("SP") => Some(prefix(call, "Poland", 269, 15, 28)),
        Some("JA") => Some(PrefixInfo {
            continent: "AS".to_string(),
            ..prefix(call, "Japan", 339, 25, 45)
        }),
        _ => None,
    }
}

fn accept(_: &QsoRecord, qso: &mut QsoRecord) -> Result<(), QsoIssue> {
    qso.validate()
}

#[test]
fn v160_2b_every_editable_column_writes_and_reads_its_own_field() {
    for (field, text) in [
        (CellField::Date, "20261225"),
        (CellField::Time, "130000"),
        (CellField::Call, "SP6XYZ"),
        (CellField::Mode, "SSB"),
        (CellField::RstSent, "59"),
        (CellField::RstRcvd, "57"),
        (CellField::Name, "Jan"),
        (CellField::Freq, "14.03"),
        (CellField::CqZone, "15"),
        (CellField::Iota, "EU-132"),
        (CellField::Comment, "5W"),
    ] {
        assert_eq!(CellField::from_column(field.column()), Some(field));
        let after = edit_cell(&qso("SP6ABC"), field, text).unwrap();
        assert_eq!(field.text(&after), text);
        for other in CellField::ALL.into_iter().filter(|other| *other != field) {
            assert_eq!(other.text(&after), other.text(&qso("SP6ABC")), "{field:?}");
        }
    }
    for computed in ["nr", "country", "qsl"] {
        assert_eq!(CellField::from_column(computed), None);
    }
}

#[test]
fn v160_2b_a_band_and_a_frequency_must_agree() {
    let conflict = |band: &str, mhz| {
        Err(CellIssue::Qso(QsoIssue::BandFrequency {
            band: band.to_string(),
            mhz,
        }))
    };
    let before = qso("SP6ABC");
    assert_eq!(
        edit_cell(&before, CellField::Band, "40"),
        conflict("40m", 14.025)
    );
    assert_eq!(
        edit_cell(&before, CellField::Freq, "7,01"),
        conflict("20m", 7.01)
    );
    // Kiloherce wpisane zamiast megaherców też są sprzecznością, a nie zgadywaniem.
    assert_eq!(
        edit_cell(&before, CellField::Freq, "14025"),
        conflict("20m", 14025.0)
    );
    let none = edit_cell(&before, CellField::Freq, "").unwrap();
    assert_eq!(none.freq, None);
    assert_eq!(edit_cell(&none, CellField::Band, "40").unwrap().band, "40m");
    // Stary rekord ze sprzecznością można poprawić w innym polu.
    let mut old = before;
    old.band = "15m".to_string();
    assert!(edit_cell(&old, CellField::Name, "Jan").is_ok());
}

#[test]
fn v160_2b_a_wrong_value_is_named_and_an_untouched_one_passes() {
    let before = qso("SP6ABC");
    let issue = |field, text| edit_cell(&before, field, text).unwrap_err();
    assert_eq!(
        issue(CellField::Freq, "abc"),
        CellIssue::Frequency("abc".into())
    );
    assert_eq!(
        issue(CellField::Freq, "-7"),
        CellIssue::Frequency("-7".into())
    );
    assert_eq!(issue(CellField::CqZone, "x"), CellIssue::Zone("x".into()));
    assert_eq!(issue(CellField::Band, "19m"), CellIssue::Band("19m".into()));
    assert_eq!(issue(CellField::Mode, "C W"), CellIssue::Mode("C W".into()));
    assert_eq!(
        issue(CellField::Band, ""),
        CellIssue::Qso(QsoIssue::EmptyBand)
    );
    let mut odd = before;
    odd.band = "LIGHT".to_string();
    assert_eq!(edit_cell(&odd, CellField::Band, "LIGHT"), Ok(odd.clone()));
}

#[test]
fn v160_2b_a_new_callsign_recounts_only_computed_values() {
    let computed = QsoRecord {
        country: Some("Poland".to_string()),
        continent: Some("EU".to_string()),
        dxcc: Some(269),
        cqz: Some(15),
        ituz: Some(28),
        ..qso("SP6ABC")
    };
    let recount = |before: &QsoRecord, edit: &dyn Fn(&mut QsoRecord)| {
        let mut after = before.clone();
        after.callsign = "JA1ABC".to_string();
        edit(&mut after);
        (recount_station(before, &mut after, &lookup), after)
    };
    let (what, after) = recount(&computed, &|_| {});
    assert_eq!(what, Recount::Recounted);
    assert_eq!(
        (after.dxcc, after.cqz, after.ituz),
        (Some(339), Some(25), Some(45))
    );
    assert_eq!(after.country.as_deref(), Some("Japan"));
    assert_eq!(after.continent.as_deref(), Some("AS"));

    // Strefa wpisana ręcznie, wcześniej albo w tej samej edycji, zostaje.
    let by_hand = QsoRecord {
        cqz: Some(16),
        ..computed.clone()
    };
    assert_eq!(recount(&by_hand, &|_| {}).1.cqz, Some(16));
    assert_eq!(
        recount(&computed, &|qso| qso.cqz = Some(24)).1.cqz,
        Some(24)
    );

    // Kraj wpisany ręcznie zostaje razem ze strefami.
    let abroad = QsoRecord {
        country: Some("Germany".to_string()),
        dxcc: Some(230),
        ..computed.clone()
    };
    let (what, after) = recount(&abroad, &|_| {});
    assert_eq!(what, Recount::KeptByHand);
    assert_eq!((after.dxcc, after.cqz), (Some(230), Some(15)));

    let (what, after) = recount(&computed, &|qso| qso.callsign = "sp6abc".to_string());
    assert_eq!((what, after.dxcc), (Recount::Same, Some(269)));
}

#[test]
fn v160_2b_a_bulk_change_rejects_only_the_wrong_records() {
    let at = |call: &str, time: &str, freq| QsoRecord {
        time_on: time.to_string(),
        freq,
        ..qso(call)
    };
    let records = vec![
        at("SP1AA", "120000", None),
        at("SP2BB", "120100", Some(14.025)),
        at("SP3CC", "120200", None),
        QsoRecord {
            band: "40m".to_string(),
            ..at("SP4DD", "120300", None)
        },
    ];
    let mut twin = records[2].clone();
    twin.band = "40m".to_string();
    let taken: HashSet<QsoIdentity> = records.iter().map(QsoRecord::identity).collect();
    let taken: HashSet<_> = taken.into_iter().chain([twin.identity()]).collect();
    let plan = plan_bulk(records, CellField::Band, "40m", taken, &accept);
    let calls: Vec<&str> = plan
        .accepted
        .iter()
        .map(|(_, q)| q.callsign.as_str())
        .collect();
    assert_eq!(calls, ["SP1AA"]);
    assert_eq!(plan.unchanged, 1);
    let rejected: Vec<_> = plan
        .rejected
        .iter()
        .map(|(q, issue)| (q.callsign.as_str(), issue))
        .collect();
    assert_eq!(rejected[0].0, "SP2BB");
    assert!(matches!(
        rejected[0].1,
        CellIssue::Qso(QsoIssue::BandFrequency { .. })
    ));
    assert_eq!(rejected[1], ("SP3CC", &CellIssue::AlreadyInLog));

    // Dwa QSO z tej samej zmiany nie mogą stać się jednym.
    let pair = vec![at("SP1AA", "120000", None), at("SP1AA", "120500", None)];
    let plan = plan_bulk(pair, CellField::Time, "1300", HashSet::new(), &accept);
    assert_eq!((plan.accepted.len(), plan.rejected.len()), (1, 1));
}

/// Nazwa kraju i kontynent inne niż w regułach prefiksów to dane operatora albo z importu:
/// poprawka znaku ich nie nadpisuje, nawet gdy numer DXCC się zgadza.
#[test]
fn v160_7b_a_new_callsign_keeps_a_country_name_typed_by_hand() {
    let base = QsoRecord {
        country: Some("Polska (SP6)".to_string()),
        continent: Some("EU".to_string()),
        dxcc: Some(269),
        cqz: Some(15),
        ituz: Some(28),
        ..qso("SP6ABC")
    };
    let recount = |before: &QsoRecord, call: &str| {
        let mut after = before.clone();
        after.callsign = call.to_string();
        (recount_station(before, &mut after, &lookup), after)
    };
    let (what, after) = recount(&base, "SP6XYZ");
    assert_eq!(what, Recount::KeptByHand);
    assert_eq!(after.country.as_deref(), Some("Polska (SP6)"));
    let odd = QsoRecord {
        country: Some("Poland".to_string()),
        continent: Some("AF".to_string()),
        ..base
    };
    let (what, after) = recount(&odd, "SP6XYZ");
    assert_eq!(what, Recount::KeptByHand);
    assert_eq!(after.continent.as_deref(), Some("AF"));
}
