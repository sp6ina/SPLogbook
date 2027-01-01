// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO wchodzi do dziennika prawdziwe i raz (`v1.6.0`, `7B`): raporty, stacje poza krajami,
//! wielkość liter, polecenia w polu znaku i import ADIF, który mówi prawdę o swoim wyniku.

use super::adif_file::{
    AdifImportEnd, AdifImportJob, AdifImportOutcome, AdifSource, ImportControl, ImportMarker, run,
};
use super::tests::{TestFixture, sample_valid_qso};
use super::{ImportOptions, IngestError, QsoOrigin};
use crate::core::adif::{MAX_ADIF_FILE_SIZE, export_adif, export_adx, parse_adif_with_report};
use crate::core::awards::AwardsEngine;
use crate::core::database::{AdvancedQsoFilter, ChangeOrigin};
use crate::core::qso::{QsoIssue, QsoRecord};
use std::path::PathBuf;

fn record(call: &str, fields: &str) -> String {
    let len = call.len();
    format!("<CALL:{len}>{call}<QSO_DATE:8>20261201<TIME_ON:6>120000{fields}<EOR>\n")
}

fn job(source: AdifSource) -> AdifImportJob {
    AdifImportJob {
        source,
        journal_id: "DEFAULT".to_string(),
        journal_name: "Dom".to_string(),
        marker: None,
    }
}

fn text(content: String) -> AdifSource {
    AdifSource::Text {
        name: "test.adi".to_string(),
        content,
    }
}

fn import(fixture: &TestFixture, content: String) -> AdifImportOutcome {
    run(
        &fixture.ingestor,
        job(text(content)),
        &ImportControl::default(),
    )
}

/// Raportu, którego nie ma w pliku, nie ma też w dzienniku ani w następnym eksporcie.
#[test]
fn v160_7b_an_import_never_invents_a_report() {
    let fixture = TestFixture::new();
    let content = [
        record("SP1AA", "<BAND:3>20m<MODE:3>SSB"),
        record("SP2AA", "<BAND:3>20m<MODE:2>CW"),
        record("SP3AA", "<BAND:3>20m<MODE:3>FT8<RST_SENT:3>-07"),
    ]
    .concat();
    let outcome = import(&fixture, content);
    assert_eq!(outcome.report.inserted, 3);
    let mut stored = fixture.qsos_for_journal("DEFAULT");
    stored.sort_by(|a, b| a.callsign.cmp(&b.callsign));
    let reports: Vec<_> = stored
        .iter()
        .map(|qso| (qso.rst_sent.as_str(), qso.rst_rcvd.as_str()))
        .collect();
    assert_eq!(reports, [("", ""), ("", ""), ("-07", "")]);
    assert!(!export_adif(&stored[..2]).contains("<RST_"));
}

/// Stacja z morza albo z powietrza nie ma kraju; wartości podane wprost zostają.
#[test]
fn v160_7b_a_station_at_sea_or_in_the_air_has_no_country() {
    let fixture = TestFixture::new();
    for (n, call) in ["SP6MM/MM", "K1ABC/AM", "SP6INA/MM/QRP"].iter().enumerate() {
        let mut qso = sample_valid_qso(call);
        qso.time_on = format!("12{n:02}00");
        let saved = fixture.ingestor.ingest(qso, QsoOrigin::WsjtX).unwrap().qso;
        let place = (&saved.country, &saved.continent);
        assert_eq!(
            (saved.dxcc, saved.cqz, saved.ituz),
            (None, None, None),
            "{call}"
        );
        assert_eq!(place, (&None, &None), "{call}");
        let mut awards = AwardsEngine::new();
        awards.register_qso_record(&saved);
        assert!(awards.worked_dxcc_all().is_empty(), "{call}");
        assert!(awards.worked_sp_districts().is_empty(), "{call}");
    }
    let given = record(
        "SP6MM/MM",
        "<BAND:3>40m<MODE:2>CW<DXCC:3>269<CQZ:2>14<CONT:2>EU",
    );
    assert_eq!(import(&fixture, given).report.inserted, 1);
    let stored = fixture.qsos_for_journal("DEFAULT");
    let kept = stored.iter().find(|qso| qso.band == "40m").unwrap();
    assert_eq!((kept.dxcc, kept.cqz), (Some(269), Some(14)));
    // Szkocja to prefiks, a nie sufiks.
    let home = fixture
        .ingestor
        .ingest(sample_valid_qso("SP6MM"), QsoOrigin::WsjtX);
    assert_eq!(home.unwrap().qso.dxcc, Some(269));
}

/// `20M` z pliku i `20m` z formularza to to samo pasmo w filtrze, statystyce, duplikatach i
/// dyplomach. Zapisane wcześniej QSO zostaje, jakie było.
#[test]
fn v160_7b_the_case_of_a_band_or_mode_does_not_matter() {
    let fixture = TestFixture::new();
    let content = record("SP1AA", "<BAND:3>20M<MODE:3>ssb<FREQ:6>14.200");
    assert_eq!(import(&fixture, content).report.inserted, 1);
    assert_eq!(fixture.qsos_for_journal("DEFAULT")[0].band, "20m");

    let slot = fixture.ingestor.db().legacy_writer();
    let db = slot.lock().unwrap();
    let mut old = sample_valid_qso("SP1AA");
    (old.band, old.mode) = ("20M".into(), "ssb".into());
    old.qso_date = "20250101".into();
    old.freq = None;
    old.dxcc = Some(269);
    db.insert_qso(&old).unwrap();
    let filter = AdvancedQsoFilter {
        journal_id: Some("DEFAULT".into()),
        bands: vec!["20m".into()],
        modes: vec!["SSB".into()],
        ..Default::default()
    };
    assert_eq!(db.search_qsos_advanced(&filter).unwrap().len(), 2);
    let bands = db.stats_qso_per_band_for_journal("DEFAULT").unwrap();
    assert_eq!(bands, [("20m".to_string(), 2)]);
    let modes = db.stats_qso_per_mode_for_journal("DEFAULT").unwrap();
    assert_eq!(modes, [("SSB".to_string(), 2)]);
    let doubles = db.find_duplicate_qsos("DEFAULT", false).unwrap();
    assert_eq!(doubles.iter().map(Vec::len).collect::<Vec<_>>(), [2]);
    let stored = db.get_all_qsos_for_journal("DEFAULT").unwrap();
    assert!(stored.iter().any(|qso| qso.band == "20M"));

    let mut awards = AwardsEngine::new();
    awards.register_qso_record(&old);
    let status = awards.check_status("SP1AA", "20m", "SSB", Some(269), None);
    assert!(status.is_worked_b4 && !status.is_new_band && !status.is_new_mode);
}

/// QSO zapisane jako `USB` albo `MFSK/FT4` to nie nowa emisja, gdy formularz mówi `SSB` i `FT4`.
#[test]
fn v160_7b_a_sideband_is_not_a_new_mode() {
    let mut awards = AwardsEngine::new();
    let mut qso = sample_valid_qso("SP1AA");
    qso.dxcc = Some(269);
    qso.mode = "USB".into();
    awards.register_qso_record(&qso);
    (qso.mode, qso.submode) = ("MFSK".into(), Some("FT4".into()));
    awards.register_qso_record(&qso);
    for mode in ["SSB", "FT4"] {
        let status = awards.check_status("SP2BB", &qso.band, mode, Some(269), None);
        assert!(!status.is_new_mode, "{mode}");
    }
    let status = awards.check_status("SP2BB", &qso.band, "CW", Some(269), None);
    assert!(status.is_new_mode);
}

/// Niepełna data „do” obejmuje cały podany miesiąc albo rok.
#[test]
fn v160_7b_a_partial_end_date_covers_the_whole_period() {
    let fixture = TestFixture::new();
    let slot = fixture.ingestor.db().legacy_writer();
    let db = slot.lock().unwrap();
    for (call, date) in [
        ("SP1AA", "20260831"),
        ("SP2AA", "20260915"),
        ("SP3AA", "20261001"),
        ("SP4AA", "20270101"),
    ] {
        let mut qso = sample_valid_qso(call);
        qso.qso_date = date.into();
        db.insert_qso(&qso).unwrap();
    }
    for (to, count) in [("2026-09", 2), ("2026", 3), ("2026-08", 1), ("20260915", 2)] {
        let filter = AdvancedQsoFilter {
            journal_id: Some("DEFAULT".into()),
            date_to: Some(to.into()),
            ..Default::default()
        };
        assert_eq!(
            db.search_qsos_advanced(&filter).unwrap().len(),
            count,
            "{to}"
        );
    }
}

/// `CW` albo `20M` w polu znaku to polecenie: import i edycja go nie przyjmują.
#[test]
fn v160_7b_a_command_is_never_stored_as_a_callsign() {
    let fixture = TestFixture::new();
    let content = [
        record("CW", "<BAND:3>20m<MODE:2>CW"),
        record("SP1AA", "<BAND:3>20m<MODE:2>CW"),
    ]
    .concat();
    let outcome = import(&fixture, content);
    assert_eq!(
        (outcome.report.inserted, outcome.report.rejected_invalid),
        (1, 1)
    );
    let api = fixture
        .ingestor
        .ingest(sample_valid_qso("FT8"), QsoOrigin::RestApi);
    assert!(
        matches!(api, Err(IngestError::Invalid(QsoIssue::CallsignChars(_)))),
        "{api:?}"
    );
    let mut stored = fixture.qsos_for_journal("DEFAULT").remove(0);
    let id = stored.id.unwrap();
    stored.callsign = "20M".into();
    let edited = fixture
        .ingestor
        .update_existing_scoped(id, "DEFAULT", stored);
    assert!(edited.is_err(), "{edited:?}");
    assert_eq!(fixture.get_qso(id).unwrap().callsign, "SP1AA");
}

/// Za duży plik i za duży nagłówek to błąd, a nie „zaimportowano 0”.
#[test]
fn v160_7b_a_file_over_the_limit_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = TestFixture::new();
    let path = dir.path().join("duzy.adi");
    let file = std::fs::File::create(&path).unwrap();
    // Plik rzadki: zajmuje miejsce tylko na papierze.
    file.set_len(MAX_ADIF_FILE_SIZE as u64 + 1).unwrap();
    let outcome = run(
        &fixture.ingestor,
        job(AdifSource::File(path)),
        &ImportControl::default(),
    );
    assert!(
        matches!(outcome.end, AdifImportEnd::Invalid(_)),
        "{outcome:?}"
    );
    let header = format!("{}<EOH>", "x".repeat(2 * 1024 * 1024));
    let outcome = import(
        &fixture,
        header + record("SP1AA", "<BAND:3>20m<MODE:2>CW").as_str(),
    );
    assert!(
        matches!(outcome.end, AdifImportEnd::Invalid(_)),
        "{outcome:?}"
    );
    assert_eq!(fixture.count_qsos(), 0);
}

/// „Przerwij” działa także po odczycie pliku, gdy są w nim same duplikaty.
#[test]
fn v160_7b_a_cancel_after_reading_is_not_a_success() {
    let fixture = TestFixture::new();
    let qso = sample_valid_qso("SP1AA");
    let options = ImportOptions {
        origin: ChangeOrigin::Import,
        journal_id: "DEFAULT".to_string(),
        enrich: true,
        keep_probable_duplicates: false,
    };
    fixture
        .ingestor
        .import_batch(vec![qso.clone()], &options)
        .unwrap();
    let control = ImportControl::default();
    control.cancel();
    let outcome = run(
        &fixture.ingestor,
        job(AdifSource::Records {
            name: "serwis".into(),
            qsos: vec![qso],
        }),
        &control,
    );
    assert!(
        matches!(outcome.end, AdifImportEnd::Cancelled),
        "{outcome:?}"
    );
}

/// QSO z formularza zapisane w trakcie importu, różne o sekundę, nie wchodzi drugi raz z pliku.
#[test]
fn v160_7b_a_probable_duplicate_saved_during_an_import_is_skipped() {
    let fixture = TestFixture::new();
    let options = ImportOptions {
        origin: ChangeOrigin::Import,
        journal_id: "DEFAULT".to_string(),
        enrich: true,
        keep_probable_duplicates: false,
    };
    let mut twin = sample_valid_qso("SP1AA");
    twin.time_on = "120001".into();
    let mut from_file = twin.clone();
    from_file.time_on = "120000".into();
    let mut other = twin.clone();
    other.callsign = "SP2BB".into();
    let mut raced = false;
    let done = fixture
        .ingestor
        .import_in_chunks(vec![from_file, other], &options, &mut |_, _| {
            if !std::mem::replace(&mut raced, true) {
                let saved = fixture.ingestor.ingest(twin.clone(), QsoOrigin::Form);
                saved.unwrap();
            }
            true
        });
    assert_eq!(done.report.inserted, 1);
    assert_eq!(done.report.probable_duplicates, 1);
    assert_eq!(fixture.count_qsos(), 2);
}

/// Ślad przerwanego importu wie, do którego dziennika szły QSO; stary ślad dalej się czyta.
#[test]
fn v160_7b_an_interrupted_import_remembers_its_journal() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("import.json");
    let fixture = TestFixture::new();
    fixture.create_journal("DX");
    let file: PathBuf = dir.path().join("qso.adi");
    let qsos: Vec<QsoRecord> = (0..2500)
        .map(|n| {
            let mut qso = sample_valid_qso(&format!("SP{}AA{n}", n % 10));
            qso.time_on = format!("{:02}{:02}00", n / 60 % 24, n % 60);
            qso.qso_date = format!("202601{:02}", 1 + n / 1440);
            qso
        })
        .collect();
    std::fs::write(&file, export_adif(&qsos)).unwrap();
    let control = ImportControl::default();
    let mut order = job(AdifSource::File(file.clone()));
    order.journal_id = "DX".into();
    order.marker = Some(marker.clone());
    let ingestor = fixture.ingestor.clone();
    std::thread::scope(|scope| {
        scope.spawn(|| run(&ingestor, order, &control));
        while !matches!(
            control.stage(),
            super::adif_file::ImportStage::Storing { .. }
        ) {
            std::thread::yield_now();
        }
        control.close();
    });
    let left = ImportMarker::load(&marker).unwrap();
    assert_eq!(left.journal_id, "DX");
    assert_eq!(left.file, Some(file));
    let old = br#"{"source":"a.adi","journal":"Dom","stored":1,"total":2}"#;
    std::fs::write(&marker, old).unwrap();
    let old = ImportMarker::load(&marker).unwrap();
    assert_eq!((old.journal_id.as_str(), old.file), ("", None));
}

/// ADIF 3.1.8 pozwala na tekst między polami; numer błędnego rekordu liczy się od jednego.
#[test]
fn v160_7b_text_between_fields_does_not_reject_a_record() {
    let report = parse_adif_with_report(
        "<CALL:6>SP6INA // mobile <BAND:3>20m note\n<MODE:2>CW <QSO_DATE:8>20261201<TIME_ON:4>1200<EOR>",
    );
    assert_eq!(
        (report.qsos.len(), report.rejected),
        (1, 0),
        "{:?}",
        report.errors
    );
    assert_eq!(report.qsos[0].callsign, "SP6INA");
    assert_eq!(report.qsos[0].band, "20m");
    let broken = parse_adif_with_report("<CALL:-1>SP6INA<BAND:3>20m<EOR>");
    assert!(
        broken.errors[0].starts_with("Rekord 1"),
        "{:?}",
        broken.errors
    );
}

/// Niepełna para `SIG`/`SIG_INFO` przechodzi przez import i eksport, a operator dostaje uwagę.
#[test]
fn v160_7b_half_of_a_sig_pair_survives() {
    let fixture = TestFixture::new();
    let content = [
        record("SP1AA", "<BAND:3>20m<MODE:2>CW<SIG_INFO:9>SPFF-0001"),
        record("SP2AA", "<BAND:3>20m<MODE:2>CW<MY_SIG:4>POTA"),
    ]
    .concat();
    let outcome = import(&fixture, content);
    assert_eq!(outcome.report.inserted, 2);
    let slot = fixture.ingestor.db().legacy_writer();
    let db = slot.lock().unwrap();
    let stored = db.get_all_qsos_for_journal_with_extras("DEFAULT").unwrap();
    let out = export_adif(&stored);
    assert!(out.contains("<SIG_INFO:9>SPFF-0001"), "{out}");
    assert!(out.contains("<MY_SIG:4>POTA"), "{out}");
    assert_eq!(outcome.notices, 2);
}

/// Własne pole z obcego programu ma w eksporcie deklarację w nagłówku; pola ADIF i `APP_` jej
/// nie potrzebują.
#[test]
fn v160_7b_a_foreign_field_is_declared_in_the_header() {
    let fixture = TestFixture::new();
    let content = format!(
        "x<USERDEF1:3:S>EPC<EOH>{}",
        record(
            "SP1AA",
            "<BAND:3>20m<MODE:2>CW<EPC:5>12345<DARC_DOK:3>A01<APP_X_Y:1>1"
        )
    );
    assert_eq!(import(&fixture, content).report.inserted, 1);
    let slot = fixture.ingestor.db().legacy_writer();
    let db = slot.lock().unwrap();
    let stored = db.get_all_qsos_for_journal_with_extras("DEFAULT").unwrap();
    let mut streamed = Vec::new();
    db.export_journal_adif("DEFAULT", &mut streamed).unwrap();
    for out in [export_adif(&stored), String::from_utf8(streamed).unwrap()] {
        let header = out.split("<EOH>").next().unwrap();
        assert!(header.contains("<USERDEF1:3:S>EPC"), "{out}");
        assert!(
            !header.contains("DARC_DOK") && !header.contains("APP_X"),
            "{out}"
        );
        assert!(out.contains("<EPC:5>12345"), "{out}");
    }
    let adx = export_adx(&stored);
    assert!(
        adx.contains("<USERDEF FIELDID=\"1\" TYPE=\"S\">EPC</USERDEF>"),
        "{adx}"
    );
    assert!(
        adx.contains("<USERDEF FIELDNAME=\"EPC\">12345</USERDEF>"),
        "{adx}"
    );
}

/// `RD-2-LOW-08`: zapora działa dla każdego źródła, także programów cyfrowych i sieci LAN.
#[test]
fn v160_7c_no_source_stores_a_command_as_a_callsign() {
    for origin in [
        QsoOrigin::WsjtX,
        QsoOrigin::Js8Call,
        QsoOrigin::Fldigi,
        QsoOrigin::LanPeer,
    ] {
        for call in ["CW", "20M", "14074"] {
            let fixture = TestFixture::new();
            let qso = sample_valid_qso(call);
            let stored = fixture.ingestor.ingest(qso, origin);
            assert!(
                matches!(
                    stored,
                    Err(IngestError::Invalid(QsoIssue::CallsignChars(_)))
                ),
                "{origin:?} {call}: {stored:?}"
            );
        }
    }
}
