// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! RDA, DOK, inny program i pola ADIF dodawane ręcznie (`v1.6.0`, `7B`).

use super::*;
use crate::core::adif::{export_adif, parse_adif};
use crate::core::csv_export::CsvColumn;
use crate::core::database::{AdvancedQsoFilter, LogDatabase};

fn qso(call: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, "20m", "CW");
    q.qso_date = "20260105".to_string();
    q.time_on = "1200".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q
}

#[test]
fn v160_7b_a_dok_has_a_known_shape() {
    for dok in ["A01", "z99", "B09"] {
        assert_eq!(dok_kind(dok), Dok::Regular, "{dok}");
    }
    for dok in ["75DARC", "65A01", "DOK", "2A"] {
        assert_eq!(dok_kind(dok), Dok::Special, "{dok}");
    }
    for dok in ["", "123", "A-01", "75DARCX", "ÄB1"] {
        assert_eq!(dok_kind(dok), Dok::Unknown, "{dok}");
    }
}

/// Numer programu, który ma własne pole, jest zapisany raz i niczego nie nadpisuje.
#[test]
fn v160_7b_a_known_programme_goes_to_its_own_field() {
    let mut q = qso("DL1ABC");
    set_programme(&mut q, "pota", "de-0001");
    set_programme(&mut q, "POTA", "DE-0002, DE-0001");
    assert_eq!(q.pota_ref.as_deref(), Some("DE-0001,DE-0002"));
    set_programme(&mut q, "SOTA", "dm/bw-001");
    set_programme(&mut q, "WWFF", "DLFF-0001");
    set_programme(&mut q, "IOTA", "EU-047");
    assert_eq!(q.sota_ref.as_deref(), Some("DM/BW-001"));
    assert_eq!(q.wwff_ref.as_deref(), Some("DLFF-0001"));
    assert_eq!(q.iota.as_deref(), Some("EU-047"));
    assert_eq!((&q.sig, &q.sig_info), (&None, &None));

    // Inny szczyt niż w polu SOTA nie ginie i nie zmienia tego pola.
    set_programme(&mut q, "SOTA", "DM/BW-002");
    assert_eq!(q.sota_ref.as_deref(), Some("DM/BW-001"));
    assert_eq!(q.sig_info.as_deref(), Some("DM/BW-002"));

    set_programme(&mut q, " WCA ", " DL-00123 ");
    assert_eq!(q.sig.as_deref(), Some("WCA"));
    assert_eq!(q.sig_info.as_deref(), Some("DL-00123"));
}

#[test]
fn v160_7b_an_added_field_is_checked() {
    let mut q = qso("DL1ABC");
    let before = q.clone();
    for (name, value) in [
        ("NO_SUCH_FIELD", "1"),
        ("APP_ONLY", "1"),
        ("APP_X_A B", "1"),
        ("AGE", "121"),
        ("AGE", "old"),
        ("AGE", " "),
        ("SWL", "maybe"),
        ("DCL_QSLRDATE", "20261301"),
        ("NOTES", "two\nlines"),
        ("CQZ", "41"),
        ("CQZ", "x"),
        ("SFI", "NaN"),
    ] {
        assert!(add_field(&mut q, name, value).is_err(), "{name}={value}");
    }
    assert!(add_field(&mut q, "NOTES", &"x".repeat(2001)).is_err());
    assert_eq!(q, before, "a refused field changes nothing");

    for (name, value, stored) in [
        ("age", "44", "44"),
        ("SWL", "y", "Y"),
        ("DCL_QSLRDATE", "2026-02-03", "20260203"),
        ("APP_MYLOG_COLOUR", "żółty", "żółty"),
        ("darc_dok", "75DARC", "75DARC"),
    ] {
        add_field(&mut q, name, value).unwrap();
        assert_eq!(field_value(&q, &name.to_uppercase()), stored, "{name}");
    }
    add_field(&mut q, "AGE", "45").unwrap();
    let ages = q.extra_fields.iter().filter(|(name, _)| name == "AGE");
    assert_eq!(ages.count(), 1, "a field is never doubled");
    let back = parse_adif(&export_adif(std::slice::from_ref(&q))).remove(0);
    assert_eq!(back.extra_fields, q.extra_fields);
}

/// Pole, które dziennik ma w kolumnie, trafia do kolumny, a reszta QSO zostaje.
#[test]
fn v160_7b_a_field_with_a_column_goes_to_that_column() {
    let mut q = qso("UA9ABC");
    q.name = Some("Ivan".to_string());
    for (name, value) in [
        ("NAME", "Igor"),
        ("CNTY", "MA-01"),
        ("CQZ", "17"),
        ("SAT_NAME", "QO-100"),
        ("BAND", "20m"),
        ("SIG", "WCA"),
        ("SIG_INFO", "UA-00001"),
    ] {
        add_field(&mut q, name, value).unwrap_or_else(|issue| panic!("{name}: {issue:?}"));
        assert_eq!(field_value(&q, name), value, "{name}");
    }
    assert!(q.extra_fields.is_empty(), "{:?}", q.extra_fields);
    assert_eq!((q.name.as_deref(), q.cqz), (Some("Igor"), Some(17)));
    assert_eq!(
        (q.callsign.as_str(), q.time_on.as_str()),
        ("UA9ABC", "1200")
    );
    assert_eq!(q.journal_id.as_deref(), Some("DEFAULT"));
    assert_eq!(q.sig.as_deref(), Some("WCA"));
}

#[test]
fn v160_7b_a_field_is_found_by_a_part_of_its_name() {
    let names = matching_names("dok");
    assert_eq!(names, ["DARC_DOK", "MY_DARC_DOK"]);
    assert_eq!(matching_names("age")[0], "AGE");
}

/// Nowe pola są w filtrze zaawansowanym i w CSV.
#[test]
fn v160_7b_the_filter_and_csv_know_the_new_fields() {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut rda = qso("UA3ABC");
    rda.cnty = Some("MA-01".to_string());
    let mut dok = qso("DL1ABC");
    set_extra(&mut dok, DOK_FIELD, "75DARC");
    let mut castle = qso("OK1ABC");
    set_programme(&mut castle, "WCA", "OK-00123");
    let ids: Vec<i64> = [&rda, &dok, &castle, &qso("SP6ABC")]
        .map(|q| db.insert_qso(q).unwrap())
        .to_vec();
    for (text, expected) in [
        ("ma-0", vec![ids[0]]),
        ("75darc", vec![ids[1]]),
        ("wca", vec![ids[2]]),
        ("00123", vec![ids[2]]),
        ("%", vec![]),
    ] {
        let filter = AdvancedQsoFilter {
            reference_query: Some(text.to_string()),
            journal_id: Some("DEFAULT".to_string()),
            ..AdvancedQsoFilter::default()
        };
        let found = db.advanced_ids(&filter).unwrap();
        assert_eq!(found, expected.iter().copied().collect(), "{text}");
        assert_eq!(
            db.reference_ids("DEFAULT", text).unwrap(),
            expected,
            "{text}"
        );
    }
    assert_eq!(CsvColumn::Cnty.value(&rda), "MA-01");
    assert_eq!(CsvColumn::Dok.value(&dok), "75DARC");
    assert_eq!(CsvColumn::Sig.value(&castle), "WCA");
    assert_eq!(CsvColumn::SigInfo.value(&castle), "OK-00123");
    for column in CsvColumn::ALL {
        assert_eq!(CsvColumn::from_id(column.id()), Some(*column));
    }
    let mut file = Vec::new();
    let columns = [CsvColumn::Dok, CsvColumn::Callsign];
    let comma = crate::core::csv_export::CsvDelimiter::Comma;
    let chosen = |q: &QsoRecord| q.id == Some(ids[1]);
    db.export_journal_csv("DEFAULT", &columns, comma, true, chosen, &mut file)
        .unwrap();
    assert_eq!(
        String::from_utf8(file).unwrap(),
        "DARC_DOK,CALL\r\n75DARC,DL1ABC\r\n"
    );
}

/// DOK-i w dyplomach: na pasmo, specjalne osobno, potwierdzenie także z DCL.
#[test]
fn v160_7b_doks_are_counted_per_band_with_special_ones_apart() {
    use crate::core::awards::Sponsor;
    use crate::core::awards::views::AwardViews;
    let db = LogDatabase::open_in_memory().unwrap();
    for (call, band, dok, confirmed) in [
        ("DL1ABC", "20m", "a01", ""),
        ("DL2ABC", "20m", "A01", "DCL_QSL_RCVD"),
        ("DL3ABC", "40m", "A01", ""),
        ("DL0DARC", "13cm", "75DARC", "LOTW"),
        ("DL4ABC", "20m", "", ""),
    ] {
        let mut q = qso(call);
        q.band = band.to_string();
        set_extra(&mut q, DOK_FIELD, dok);
        match confirmed {
            "LOTW" => q.lotw_qsl_rcvd = "Y".to_string(),
            "" => {}
            field => set_extra(&mut q, field, "Y"),
        }
        db.insert_qso(&q).unwrap();
    }
    let doks = AwardViews::load(&db, "DEFAULT").unwrap().doks;
    let totals = |grid: &crate::core::awards::views::BandGrid| grid.slot_totals(Sponsor::Any);
    assert_eq!(
        (doks.regular.rows.len(), totals(&doks.regular)),
        (1, (2, 1))
    );
    assert_eq!(
        (doks.special.rows.len(), totals(&doks.special)),
        (1, (1, 1))
    );
    assert_eq!(doks.special.rows[0].entity, "75DARC");
    assert_eq!(doks.contacts["A01"].len(), 3);
}
