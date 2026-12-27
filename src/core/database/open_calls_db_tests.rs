// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dziennik, który czeka na odpowiedź o znaku, od strony bazy (`v1.6.0`, `5B.1`).

use super::journal_change::STAMP_CHUNK;
use super::journals::JournalError;
use super::upload_queue::Enqueue;
use super::{Journal, LogDatabase};
use crate::core::open_calls::OpenCall;
use crate::core::qso::QsoRecord;
use crate::core::upload_plan::{JournalId, UploadTarget};

fn qso(call: &str, date: &str, own: Option<&str>) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = date.into();
    qso.time_on = "120000".into();
    qso.journal_id = Some("DEFAULT".into());
    qso.station_callsign = own.map(str::to_string);
    qso
}

/// Dziennik `DEFAULT` ze znakiem `SP6IN`, który czeka na odpowiedź; nowe QSO mają `SP6INA`.
fn open_log() -> LogDatabase {
    let db = LogDatabase::open_in_memory().unwrap();
    db.update_journal_station(&home(&db, "SP6IN")).unwrap();
    db.open_calls().set(&[OpenCall {
        journal_id: "DEFAULT".into(),
        settings_call: "SP6INA".into(),
        current_call: "SP6INA".into(),
    }]);
    db
}

fn home(db: &LogDatabase, call: &str) -> Journal {
    let mut home = db.get_journal("DEFAULT").unwrap().unwrap();
    home.station_callsign = call.into();
    home
}

fn own(db: &LogDatabase, id: i64) -> Option<String> {
    db.get_qso_by_id(id).unwrap().unwrap().station_callsign
}

/// Punkt 4: QSO bez znaku nie wychodzi do żadnego serwisu, a reszta kolejki tak.
#[test]
fn v160_5b1_only_qsos_without_a_call_wait_in_the_queue() {
    for target in UploadTarget::ALL {
        let db = open_log();
        let old = db.insert_qso(&qso("SP1AAA", "20250102", None)).unwrap();
        let blank = db
            .insert_qso(&qso("SP2BBB", "20250103", Some(" ")))
            .unwrap();
        let new = db.insert_qso(&qso("SP3CCC", "20261226", Some("SP6INA")));
        let new = new.unwrap();
        for id in [old, blank, new] {
            db.enqueue_upload(id, target, Enqueue::Now).unwrap();
        }
        let queue = db.upload_queue_summary().unwrap()[target.as_str()].clone();
        assert_eq!((queue.waiting, queue.held), (1, 2), "{target:?}");
        let items = db.upload_queue_items(target, 10).unwrap();
        let held: Vec<bool> = items.iter().map(|item| item.held).collect();
        assert_eq!(held, [true, true, false], "{target:?}");

        let take = || {
            db.take_upload_attempt(target, 10, 1000, &|_| String::new())
                .unwrap()
        };
        let attempt = take().unwrap();
        assert_eq!(attempt.ids(), [new], "{target:?}");
        // Stacja pracuje znakiem z ustawień, więc TQSL nie dostaje ostrzeżenia o innym znaku.
        assert_eq!(attempt.other_call, None, "{target:?}");
        assert!(take().is_none(), "{target:?}");
        let queue = db.upload_queue_summary().unwrap()[target.as_str()].clone();
        assert_eq!((queue.held, queue.next_at), (2, None), "{target:?}");

        let upto = db.blank_calls("DEFAULT").unwrap().upto;
        assert!(
            db.settle_own_call(&home(&db, "SP6INA"), Some("SP6IN"), upto)
                .unwrap()
        );
        db.open_calls().set(&[]);
        let queue = db.upload_queue_summary().unwrap()[target.as_str()].clone();
        assert_eq!((queue.waiting, queue.held), (2, 0), "{target:?}");
        assert_eq!(take().unwrap().ids(), [old, blank], "{target:?}");
    }
}

/// Punkt 4: plik nie zawiera niepewnego znaku, a QSO w nim zostaje.
#[test]
fn v160_5b1_a_file_does_not_guess_the_call() {
    let db = open_log();
    db.insert_qso(&qso("SP1AAA", "20250102", None)).unwrap();
    db.insert_qso(&qso("SP3CCC", "20261226", Some("SP6INA")))
        .unwrap();
    let files = || {
        let (mut adif, mut adx, mut some) = (Vec::new(), Vec::new(), Vec::new());
        assert_eq!(db.export_journal_adif("DEFAULT", &mut adif).unwrap(), 2);
        assert_eq!(db.export_journal_adx("DEFAULT", &mut adx).unwrap(), 2);
        db.export_filtered_adif(&super::search::AdvancedQsoFilter::default(), &mut some)
            .unwrap();
        let whole = db.journal_adx_export("DEFAULT").unwrap().1;
        [adif, adx, some, whole.into_bytes()].map(|file| String::from_utf8(file).unwrap())
    };
    for file in files() {
        assert!(file.contains("SP1AAA") && file.contains("SP6INA"), "{file}");
        assert_eq!(file.matches("SP6IN").count(), 1, "{file}");
    }
    let club = db
        .whole_log(&JournalId::new("DEFAULT").unwrap(), UploadTarget::ClubLog)
        .unwrap();
    assert_eq!((club.ids.len(), club.held), (1, 1));

    db.open_calls().set(&[]);
    for file in files() {
        assert_eq!(file.matches("SP6IN").count(), 2, "{file}");
    }
}

/// Punkt 5: żaden zapis dziennika nie omija pytania.
#[test]
fn v160_5b1_no_journal_change_goes_around_the_question() {
    let db = open_log();
    let id = db.insert_qso(&qso("SP1AAA", "20250102", None)).unwrap();
    let new = home(&db, "SP6INA");
    let saved = db.save_journal(&new);
    assert!(matches!(saved, Err(JournalError::OpenCall(_))), "{saved:?}");
    assert!(db.update_journal_station(&new).is_err());
    assert!(db.update_journal(&new).is_err());
    assert_eq!(db.keep_own_call_ahead("DEFAULT", 0).unwrap(), None);
    // Reszta danych stacji zapisuje się normalnie.
    let mut grid = home(&db, "SP6IN");
    grid.my_gridsquare = "JO80".into();
    db.update_journal_station(&grid).unwrap();
    assert_eq!(own(&db, id), None);

    let club = Journal {
        id: "CLUB".into(),
        station_callsign: "SP6KLB".into(),
        is_default: false,
        ..Journal::default()
    };
    db.create_journal(&club).unwrap();
    db.open_calls().set(&[OpenCall {
        journal_id: "CLUB".into(),
        ..OpenCall::default()
    }]);
    let removed = db.delete_journal_into("CLUB", "DEFAULT");
    assert!(
        matches!(removed, Err(JournalError::OpenCall(_))),
        "{removed:?}"
    );
}

/// Punkt 6: odpowiedź idzie porcjami i nie obejmuje QSO, których operator nie widział.
#[test]
fn v160_5b1_an_answer_covers_only_the_counted_qsos() {
    let db = open_log();
    let count = STAMP_CHUNK + 2;
    let mut qsos: Vec<QsoRecord> = (0..count)
        .map(|n| qso(&format!("SP1A{n}"), "20250102", None))
        .collect();
    qsos[count - 1].qso_date = "20260304".into();
    let tx = db.write_tx().unwrap();
    for qso in &qsos {
        db.insert_qso(qso).unwrap();
    }
    tx.commit().unwrap();
    let blank = db.blank_calls("DEFAULT").unwrap();
    assert_eq!(blank.count, count);
    assert_eq!((&*blank.first, &*blank.last), ("20250102", "20260304"));

    let after = db
        .give_own_call_ahead("DEFAULT", "SP6IN", 0, blank.upto)
        .unwrap();
    assert!(after.is_some());
    // Przerwane: zostaje reszta, o którą program zapyta jeszcze raz.
    let rest = db.blank_calls("DEFAULT").unwrap();
    assert_eq!(rest.count, 2);

    let late = db.insert_qso(&qso("SP9ZZZ", "20261227", None)).unwrap();
    let new = home(&db, "SP6INA");
    let settled = |upto| db.settle_own_call(&new, Some("SP6IN"), upto).unwrap();
    assert!(!settled(blank.upto));
    assert_eq!(db.blank_calls("DEFAULT").unwrap().count, 3);
    let row = db.journal_own_call("DEFAULT").unwrap();
    assert_eq!(row.as_deref(), Some("SP6IN"));
    assert!(!db.settle_own_call(&new, None, late).unwrap());
    assert!(settled(late));
    assert_eq!(own(&db, late).as_deref(), Some("SP6IN"));
    assert_eq!(
        db.journal_own_call("DEFAULT").unwrap().as_deref(),
        Some("SP6INA")
    );
}
