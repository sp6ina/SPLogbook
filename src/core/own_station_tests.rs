// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::awards::AwardsEngine;
use crate::core::csv_export::{CsvColumn, CsvDelimiter};
use crate::core::database::upload_queue::Enqueue;
use crate::core::database::{AdvancedQsoFilter, DbHandle, LogDatabase};
use crate::core::events::EventBus;
use crate::core::ingest::{QsoIngestor, QsoOrigin};
use crate::core::prefix::PrefixMatcher;
use crate::core::scp::ScpEngine;
use crate::core::upload_outcome::SendOutcome;
use crate::core::upload_plan::{JournalId, UploadTarget};
use crate::core::upload_state::upload_status;
use std::sync::Mutex;

const NOW: u64 = 1_798_200_000;

fn journal(id: &str, call: &str, operator: &str) -> Journal {
    Journal {
        id: id.into(),
        name: id.into(),
        station_callsign: call.into(),
        operator: operator.into(),
        is_default: false,
        ..Journal::default()
    }
}

/// Potok zapisu z dziennikiem `DEFAULT` znaku `SP6INA` i klubowym `KLUB` znaku `SP6ZDA`.
fn pipeline() -> QsoIngestor {
    let db = LogDatabase::open_in_memory().unwrap();
    let mut home = db.get_journal("DEFAULT").unwrap().unwrap();
    home.station_callsign = "SP6INA".into();
    db.update_journal(&home).unwrap();
    db.create_journal(&journal("KLUB", "SP6ZDA", "SP9XYZ"))
        .unwrap();
    let ingestor = QsoIngestor::new(
        DbHandle::new(Arc::new(Mutex::new(db))),
        Arc::new(Mutex::new(AwardsEngine::new())),
        Arc::new(Mutex::new(ScpEngine::new())),
        Arc::new(PrefixMatcher::empty()),
        EventBus::new(16),
    );
    ingestor.station().set(station("SP6INA", "SP6INA", ""));
    ingestor
}

fn station(call: &str, operator: &str, on_duty: &str) -> Station {
    Station {
        journal_id: "DEFAULT".into(),
        callsign: call.into(),
        operator: operator.into(),
        on_duty: on_duty.into(),
    }
}

fn qso(call: &str, minute: u32) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261225".into();
    qso.time_on = format!("12{minute:02}00");
    qso
}

fn on_db<T: Send + 'static>(
    ingestor: &QsoIngestor,
    f: impl FnOnce(&LogDatabase) -> rusqlite::Result<T> + Send + 'static,
) -> T {
    ingestor.db().write_blocking(|db| f(db)).unwrap()
}

fn stored(ingestor: &QsoIngestor, id: i64) -> QsoRecord {
    on_db(ingestor, move |db| db.get_qso_by_id(id)).unwrap()
}

#[test]
fn v160_5b_only_a_real_callsign_is_an_own_call() {
    for (text, expected) in [
        (" sp6ina/p ", Some("SP6INA/P")),
        ("SP6INA", Some("SP6INA")),
        ("", None),
        ("  ", None),
        ("N0CALL", None),
        ("n0call", None),
        ("Mariusz", None),
        ("Mariusz SP6INA", None),
        ("SP6INA Ł", None),
        ("14025", None),
    ] {
        assert_eq!(own_call(text).as_deref(), expected, "{text:?}");
    }
}

/// Ustalenie A: QSO z każdej drogi ma własny znak i operatora, a QSO innej stacji w sieci nie.
#[test]
fn v160_5b_a_new_qso_has_the_station_call_from_every_source() {
    for (minute, origin) in [
        QsoOrigin::Form,
        QsoOrigin::PaperLog,
        QsoOrigin::Contest,
        QsoOrigin::WsjtX,
        QsoOrigin::Js8Call,
        QsoOrigin::Fldigi,
        QsoOrigin::RestApi,
        QsoOrigin::LanPeer,
    ]
    .into_iter()
    .enumerate()
    {
        let ingestor = pipeline();
        let sent = qso("DL1AAA", minute as u32);
        let identity = sent.identity();
        let saved = ingestor.ingest(sent, origin).unwrap().qso;
        let row = stored(&ingestor, saved.id.unwrap());
        let expected = (origin != QsoOrigin::LanPeer).then_some("SP6INA");
        for qso in [&saved, &row] {
            assert_eq!(qso.station_callsign.as_deref(), expected, "{origin:?}");
            assert_eq!(qso.operator.as_deref(), expected, "{origin:?}");
        }
        assert_eq!(row.identity(), identity, "{origin:?}");
        // Drugie takie samo QSO to nadal duplikat.
        assert!(
            ingestor
                .ingest(qso("DL1AAA", minute as u32), origin)
                .is_err()
        );
    }
}

/// Znak i operator: pola z QSO, `OPON`, dane dziennika, do którego QSO trafia, puste pola.
#[test]
fn v160_5b_the_call_and_the_operator_come_from_the_right_place() {
    // (dziennik QSO, znak i operator w QSO, znak, operator i `OPON` stacji) → znak i operator.
    type Row = (
        &'static str,
        (&'static str, &'static str),
        (&'static str, &'static str, &'static str),
        (Option<&'static str>, Option<&'static str>),
    );
    let rows: [Row; 9] = [
        (
            "DEFAULT",
            ("", ""),
            ("SP6INA/P", "Jan", ""),
            (Some("SP6INA/P"), None),
        ),
        (
            "DEFAULT",
            ("", ""),
            ("sp6ina", "sp6abc", ""),
            (Some("SP6INA"), Some("SP6ABC")),
        ),
        (
            "DEFAULT",
            ("", ""),
            ("SP6INA", "SP6INA", "SP6ABC"),
            (Some("SP6INA"), Some("SP6ABC")),
        ),
        ("DEFAULT", ("", ""), ("", "", ""), (None, None)),
        ("DEFAULT", ("", ""), ("N0CALL", "", ""), (None, None)),
        (
            "DEFAULT",
            ("SN6A", ""),
            ("SP6INA", "SP6INA", ""),
            (Some("SN6A"), None),
        ),
        (
            "DEFAULT",
            ("SN6A", ""),
            ("SP6INA", "SP6INA", "SP6ABC"),
            (Some("SN6A"), Some("SP6ABC")),
        ),
        (
            "DEFAULT",
            ("", "SP1ZZ"),
            ("SP6INA", "", "SP6ABC"),
            (Some("SP6INA"), Some("SP1ZZ")),
        ),
        // Dziennik inny niż aktywny ma swój znak i swojego operatora.
        (
            "KLUB",
            ("", ""),
            ("SP6INA", "SP6INA", ""),
            (Some("SP6ZDA"), Some("SP9XYZ")),
        ),
    ];
    for (journal, given, (call, operator, on_duty), expected) in rows {
        let ingestor = pipeline();
        ingestor.station().set(station(call, operator, on_duty));
        let mut sent = qso("DL1AAA", 0);
        sent.journal_id = Some(journal.into());
        sent.station_callsign = (!given.0.is_empty()).then(|| given.0.to_string());
        sent.operator = (!given.1.is_empty()).then(|| given.1.to_string());
        let saved = ingestor.ingest(sent, QsoOrigin::RestApi).unwrap().qso;
        let row = stored(&ingestor, saved.id.unwrap());
        let got = (row.station_callsign.as_deref(), row.operator.as_deref());
        assert_eq!(
            got, expected,
            "{journal} {given:?} {call} {operator} {on_duty}"
        );
    }
}

/// Niezmiennik 1: klient REST, który nie zna pola, nie kasuje znaku; pusty tekst kasuje jawnie.
#[test]
fn v160_5b_a_rest_edit_keeps_the_call_it_does_not_mention() {
    let ingestor = pipeline();
    let id = ingestor
        .ingest(qso("DL1AAA", 0), QsoOrigin::Form)
        .unwrap()
        .qso
        .id
        .unwrap();
    ingestor.station().set(station("SP6INA/P", "SP6ABC", ""));
    let mut edited = qso("DL1AAB", 0);
    edited.comment = Some("fixed".into());
    let returned = ingestor
        .update_existing_scoped(id, "DEFAULT", edited)
        .unwrap()
        .unwrap();
    for qso in [returned, stored(&ingestor, id)] {
        assert_eq!(qso.callsign, "DL1AAB");
        assert_eq!(qso.station_callsign.as_deref(), Some("SP6INA"));
        assert_eq!(qso.operator.as_deref(), Some("SP6INA"));
    }
    let mut cleared = qso("DL1AAB", 0);
    cleared.station_callsign = Some(String::new());
    ingestor
        .update_existing_scoped(id, "DEFAULT", cleared)
        .unwrap();
    assert!(lacks_own_call(&stored(&ingestor, id)));
}

/// Ustalenie C, siedem serwisów: QSO zapisane jako `SP6INA` wychodzi jako `SP6INA`, choć stacja i
/// dziennik mają już znak `SP6INA/P`.
#[test]
fn v160_5b_a_queued_qso_keeps_the_call_it_was_made_with() {
    for target in UploadTarget::ALL {
        let ingestor = pipeline();
        let id = ingestor
            .ingest(qso("DL1AAA", 0), QsoOrigin::Form)
            .unwrap()
            .qso
            .id
            .unwrap();
        ingestor.station().set(station("SP6INA/P", "", ""));
        let attempt = on_db(&ingestor, move |db| {
            let mut home = db.get_journal("DEFAULT")?.unwrap();
            home.station_callsign = "SP6INA/P".into();
            db.update_journal(&home)?;
            db.enqueue_upload(id, target, Enqueue::Now)?;
            Ok(db
                .take_upload_attempt(target, 10, NOW, &|qsos| {
                    crate::core::adif::export_adif(qsos)
                })
                .unwrap()
                .unwrap())
        });
        assert!(
            attempt.payload.contains("<STATION_CALLSIGN:6>SP6INA<"),
            "{target:?}: {}",
            attempt.payload
        );
        assert_eq!(
            attempt.other_call.is_some(),
            target == UploadTarget::Lotw,
            "{target:?}"
        );
        // Wysłanie niczego w QSO nie zmienia poza znacznikiem serwisu.
        let after = on_db(&ingestor, move |db| {
            db.finish_upload_attempt(
                &attempt.plan_id,
                &attempt.all(&SendOutcome::Accepted),
                NOW + 1,
            )
            .unwrap();
            db.get_qso_by_id(id)
        })
        .unwrap();
        assert_eq!(upload_status(&after, target), Some("Y"), "{target:?}");
        assert_eq!(after.station_callsign.as_deref(), Some("SP6INA"));
    }
}

/// LoTW: paczka ma jeden własny znak. Zgodna z dziennikiem idzie bez niego, a także bez
/// operatora, którego TQSL wziąłby za znak stacji.
#[test]
fn v160_5b_a_lotw_batch_has_one_own_call() {
    let ingestor = pipeline();
    for (minute, call, operator) in [
        (0, None, Some("SP9XYZ")),
        (1, Some("SP6INA/P"), Some("SP9XYZ")),
        (2, Some("sp6ina"), None),
        (3, Some("SP6INA/P"), None),
        (4, Some("SN6A"), None),
        (5, Some(""), None),
    ] {
        on_db(&ingestor, move |db| {
            let mut qso = qso("DL1AAA", minute);
            qso.station_callsign = call.map(Into::into);
            qso.operator = operator.map(Into::into);
            let id = db.insert_qso(&qso)?;
            db.enqueue_upload(id, UploadTarget::Lotw, Enqueue::Now)
        });
    }
    let mut batches = Vec::new();
    while let Some(attempt) = on_db(&ingestor, |db| {
        Ok(db
            .take_upload_attempt(UploadTarget::Lotw, 10, NOW, &|qsos| {
                crate::core::adif::export_adif(qsos)
            })
            .unwrap())
    }) {
        batches.push(attempt);
    }
    let times: Vec<Vec<&str>> = batches
        .iter()
        .map(|b| b.qsos.iter().map(|q| &q.time_on[2..4]).collect())
        .collect();
    assert_eq!(
        times,
        [vec!["00", "02", "05"], vec!["01", "03"], vec!["04"]]
    );
    assert!(!batches[0].payload.contains("STATION_CALLSIGN"));
    assert!(!batches[0].payload.contains("OPERATOR"));
    assert_eq!(batches[0].other_call, None);
    for (batch, own) in batches[1..].iter().zip(["SP6INA/P", "SN6A"]) {
        let field = format!("<STATION_CALLSIGN:{}>{own}<", own.len());
        assert_eq!(batch.payload.matches(&field).count(), batch.qsos.len());
        let other = batch.other_call.as_ref().unwrap();
        assert_eq!(
            (other.own.as_str(), other.journal.as_str()),
            (own, "SP6INA")
        );
    }
}

/// Ustalenie B: pliki ADI, ADX, filtra i całego dziennika podają znak dziennika przy starych QSO,
/// a w bazie nic się nie zmienia.
#[test]
fn v160_5b_exports_name_the_station_of_old_qsos() {
    let ingestor = pipeline();
    let texts = on_db(&ingestor, |db| {
        let old = db.insert_qso(&qso("DL1OLD", 0))?;
        let mut own = qso("DL1OWN", 1);
        own.station_callsign = Some("SP6INA/P".into());
        db.insert_qso(&own)?;
        let mut club = qso("DL1CLB", 2);
        club.journal_id = Some("KLUB".into());
        db.insert_qso(&club)?;
        let mut texts = Vec::new();
        let filter = AdvancedQsoFilter {
            journal_id: Some("DEFAULT".into()),
            ..AdvancedQsoFilter::default()
        };
        for form in 0..4 {
            let mut out = Vec::new();
            match form {
                0 => drop(db.export_journal_adif("DEFAULT", &mut out).unwrap()),
                1 => drop(db.export_filtered_adif(&filter, &mut out).unwrap()),
                2 => drop(db.export_journal_adx("DEFAULT", &mut out).unwrap()),
                _ => {
                    out = db
                        .whole_log(&JournalId::new("DEFAULT").unwrap(), UploadTarget::ClubLog)?
                        .adif;
                }
            }
            texts.push(String::from_utf8(out).unwrap());
        }
        let mut everything = Vec::new();
        let filter = AdvancedQsoFilter::default();
        db.export_filtered_adif(&filter, &mut everything).unwrap();
        texts.push(String::from_utf8(everything).unwrap());
        assert!(lacks_own_call(&db.get_qso_by_id(old)?.unwrap()));
        Ok(texts)
    });
    for (n, text) in texts.iter().enumerate() {
        let own = if n == 2 {
            ["<STATION_CALLSIGN>SP6INA<", "<STATION_CALLSIGN>SP6INA/P<"]
        } else {
            [
                "<STATION_CALLSIGN:6>SP6INA<",
                "<STATION_CALLSIGN:8>SP6INA/P<",
            ]
        };
        for own in own {
            assert_eq!(text.matches(own).count(), 1, "{n} {own}: {text}");
        }
    }
    assert_eq!(texts[4].matches("<STATION_CALLSIGN:6>SP6ZDA<").count(), 1);
}

/// Pola, których wymaga POTA, w eksporcie aktywacji: znak stacji (i operatora stacji klubowej),
/// znak, data, godzina, pasmo i emisja.
#[test]
fn v160_5b_a_pota_activation_has_the_required_fields() {
    let ingestor = pipeline();
    ingestor.station().set(station("SP6ZDA/P", "Jan", "SP6INA"));
    for (minute, mode) in [(0, "SSB"), (1, "FT4")] {
        let mut sent = qso("DL1AAA", minute);
        sent.mode = mode.into();
        sent.my_pota_ref = Some("PL-0001".into());
        ingestor.ingest(sent, QsoOrigin::Form).unwrap();
    }
    let text = on_db(&ingestor, |db| {
        let mut out = Vec::new();
        db.export_journal_adif("DEFAULT", &mut out).unwrap();
        Ok(String::from_utf8(out).unwrap())
    });
    let records: Vec<&str> = text
        .split("<EOH>")
        .nth(1)
        .unwrap()
        .split("<EOR>")
        .filter(|record| record.contains("<CALL:"))
        .collect();
    assert_eq!(records.len(), 2);
    for record in records {
        for field in [
            "<STATION_CALLSIGN:8>SP6ZDA/P",
            "<OPERATOR:6>SP6INA",
            "<CALL:6>DL1AAA",
            "<QSO_DATE:8>20261225",
            "<TIME_ON:",
            "<BAND:3>20m",
            "<MODE:",
        ] {
            assert!(record.contains(field), "{field}: {record}");
        }
    }
}

/// CSV pokazuje dane z bazy, nie uzupełnione.
#[test]
fn v160_5b_csv_export_is_unchanged() {
    let ingestor = pipeline();
    let text = on_db(&ingestor, |db| {
        db.insert_qso(&qso("DL1OLD", 0))?;
        let mut out = Vec::new();
        db.export_journal_csv(
            "DEFAULT",
            CsvColumn::ALL,
            CsvDelimiter::Comma,
            true,
            |_| true,
            &mut out,
        )
        .unwrap();
        Ok(String::from_utf8(out).unwrap())
    });
    assert!(!text.contains("SP6INA"), "{text}");
}
