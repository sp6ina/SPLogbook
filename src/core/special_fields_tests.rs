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

/// `RD-2-MED-02`: numer należy do swojego programu. Zmiana samej nazwy go nie przenosi.
#[test]
fn v160_7c_another_programme_does_not_take_the_number() {
    let mut q = qso("DL1ABC");
    (q.sig, q.sig_info) = (Some("WCA".into()), Some("DL-00123".into()));
    let before = q.clone();
    assert!(add_field(&mut q, "SIG", "POTA").is_err());
    assert_eq!(q, before);
    add_field(&mut q, "SIG_INFO", "DL-00124").unwrap();
    assert_eq!(q.sig.as_deref(), Some("WCA"));
    assert_eq!(q.sig_info.as_deref(), Some("DL-00124"));
}

/// `RD-2-MED-03`: POTA, SOTA, WWFF i IOTA bez numeru nie zostawiają połowy pary.
#[test]
fn v160_7c_a_programme_without_a_number_is_not_saved() {
    let mut q = qso("DL1ABC");
    q.pota_ref = Some("DE-0001".into());
    assert!(add_field(&mut q, "SIG", "SOTA").is_err());
    set_programme(&mut q, "pota", " ");
    assert_eq!((&q.sig, &q.sig_info), (&None, &None));
    let text = export_adif(&[q]);
    assert_eq!(text.matches("<SIG:").count(), 1, "{text}");
    assert!(crate::core::qso::programme_warning("pota", "").is_some());
    assert!(crate::core::qso::programme_warning("WCA", "").is_none());
}

/// `RG-2-MED-04`: własny program trafia do swojej kolumny i wychodzi w eksporcie.
#[test]
fn v160_7c_the_own_programme_is_exported() {
    let mut q = qso("DL1ABC");
    (q.my_sig, q.my_sig_info) = (Some("WCA".into()), Some("SP-0001".into()));
    add_field(&mut q, "MY_SIG_INFO", "SP-0042").unwrap();
    assert_eq!(q.my_sig_info.as_deref(), Some("SP-0042"));
    assert_eq!(extra(&q, "MY_SIG_INFO"), None);
    add_field(&mut q, "MY_SIG", "GMA").unwrap();
    let text = export_adif(&[q]);
    assert!(text.contains("<MY_SIG_INFO:7>SP-0042"), "{text}");
    assert!(text.contains("<MY_SIG:3>GMA"), "{text}");
}

/// `RD-2-LOW-09`: znacznik w komentarzu nie jest polem.
#[test]
fn v160_7c_a_tag_in_a_comment_is_not_a_field() {
    let mut q = qso("DL1ABC");
    q.comment = Some("<CALL:4>XXXX <AGE:2>99".into());
    assert_eq!(field_value(&q, "CALL"), "DL1ABC");
    assert_eq!(field_value(&q, "AGE"), "");
}

/// `RD-2-MED-11`: filtr i licznik RDA czytają te same pola.
#[test]
fn v160_7c_the_filter_finds_the_old_rda_areas() {
    let db = LogDatabase::open_in_memory().unwrap();
    let station = |call: &str, dxcc: u32, cnty: &str, comment: &str, state: &str| {
        let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
        let mut q = qso(call);
        (q.dxcc, q.cnty) = (Some(dxcc), some(cnty));
        (q.comment, q.state) = (some(comment), some(state));
        db.insert_qso(&q).unwrap()
    };
    let comment = station("UA3ABC", 54, "", "RDA mo-12 tnx", "");
    let state = station("UA3ABD", 54, "", "", "MO-12");
    // `CNTY` jest ważniejsze, a poza Rosją to nie RDA.
    station("UA3ABE", 54, "MA-01", "MO-12", "");
    station("SP6ABC", 269, "", "MO-12", "");
    for text in ["MO-12", "mo-1"] {
        let filter = AdvancedQsoFilter {
            reference_query: Some(text.to_string()),
            journal_id: Some("DEFAULT".to_string()),
            ..AdvancedQsoFilter::default()
        };
        let expected = [comment, state];
        assert_eq!(db.advanced_ids(&filter).unwrap(), expected.into(), "{text}");
        assert_eq!(
            db.reference_ids("DEFAULT", text).unwrap(),
            expected,
            "{text}"
        );
    }
}

/// `RG-2-MED-05`, `RD-2-LOW-12`: puste potwierdzenie nie psuje widoku, `V` z DCL jest
/// potwierdzeniem, a DOK ma tylko stacja z Niemiec.
#[test]
fn v160_7c_the_dok_view_survives_empty_confirmations() {
    use crate::core::awards::Sponsor;
    use crate::core::awards::views::AwardViews;
    let db = LogDatabase::open_in_memory().unwrap();
    for (call, dxcc, dok, dcl) in [
        ("DL1ABC", 230, "A01", ""),
        ("DL2ABC", 230, "B02", "V"),
        ("K1ABC", 291, "C03", ""),
    ] {
        let mut q = qso(call);
        q.dxcc = Some(dxcc);
        set_extra(&mut q, DOK_FIELD, dok);
        set_extra(&mut q, "DCL_QSL_RCVD", dcl);
        db.insert_qso(&q).unwrap();
    }
    db.execute_batch_for_test(
        "UPDATE qso_records SET qsl_rcvd = NULL, lotw_qsl_rcvd = NULL, eqsl_qsl_rcvd = NULL",
    )
    .unwrap();
    let doks = AwardViews::load(&db, "DEFAULT").unwrap().doks;
    assert_eq!(doks.regular.rows.len(), 2);
    assert_eq!(doks.regular.slot_totals(Sponsor::Any), (2, 1));
    // `RG-2-LOW-01`: licznik niepotwierdzonych zna też puste pola.
    assert_eq!(db.stats_qsl_summary_for_journal("DEFAULT").unwrap().4, 3);
}
