// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zmiana danych dziennika i jego usunięcie (`v1.6.0`, `5B`).

use super::*;
use crate::core::database::DeltaHub;
use crate::core::database::history::{ChangeOutcome, StackEntry};
use crate::core::database::upload_queue::Enqueue;
use crate::core::qso::QsoRecord;
use crate::core::qso_change::{OnConflict, diff};
use crate::core::upload_plan::UploadTarget;
use crate::core::upload_state::{changed_after_upload, upload_status};
use std::sync::Arc;
use std::time::Duration;

const NOW: u64 = 1_798_200_000;

fn journal(id: &str, call: &str) -> Journal {
    Journal {
        id: id.into(),
        name: format!("Dziennik {id}"),
        station_callsign: call.into(),
        is_default: false,
        ..Journal::default()
    }
}

fn qso(journal: &str, call: &str, own: Option<&str>) -> QsoRecord {
    QsoRecord {
        journal_id: Some(journal.into()),
        station_callsign: own.map(str::to_string),
        qso_date: "20261225".into(),
        time_on: "120000".into(),
        ..QsoRecord::new(call, "20m", "CW")
    }
}

fn own(db: &LogDatabase, id: i64) -> Option<String> {
    db.get_qso_by_id(id).unwrap().unwrap().station_callsign
}

/// Dziennik `HOME` ze znakiem `SP6INA`: QSO bez własnego znaku, z pustym i zrobione jako `/P`.
fn home() -> (LogDatabase, [i64; 3]) {
    let db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&journal("HOME", "sp6ina")).unwrap();
    let ids = [
        ("SP1AAA", None),
        ("SP2BBB", Some(" ")),
        ("SP3CCC", Some("SP6INA/P")),
    ]
    .map(|(call, own)| db.insert_qso(&qso("HOME", call, own)).unwrap());
    (db, ids)
}

/// Niezmiennik 1: każda droga zmiany danych dziennika zostawia zapisanym QSO ich znak.
#[test]
fn v160_5b_a_new_journal_call_applies_to_new_qsos_only() {
    type Save = fn(&LogDatabase, &Journal);
    let ways: [(&str, Save); 3] = [
        ("window", |db, j| {
            db.save_journal(j).unwrap();
        }),
        ("whole row", |db, j| db.update_journal(j).unwrap()),
        ("station", |db, j| db.update_journal_station(j).unwrap()),
    ];
    for (way, save) in ways {
        for new in ["SP9XYZ", "", "SP6INA/9"] {
            let (db, ids) = home();
            save(&db, &journal("HOME", new));
            let calls = ids.map(|id| own(&db, id).unwrap());
            assert_eq!(calls, ["SP6INA", "SP6INA", "SP6INA/P"], "{way}: {new:?}");
            // Następna zmiana nie ma już czego uzupełniać.
            save(&db, &journal("HOME", "SP1QQQ"));
            assert_eq!(own(&db, ids[0]).as_deref(), Some("SP6INA"), "{way}");
        }
        // Zmiana innych danych i wielkości liter znaku nie rusza QSO.
        let (db, ids) = home();
        let mut same = journal("HOME", "SP6INA");
        same.operator = "SP6ABC".into();
        save(&db, &same);
        assert_eq!(own(&db, ids[0]), None, "{way}");
        assert_eq!(db.get_journal("HOME").unwrap().unwrap().operator, "SP6ABC");
    }
}

/// Dziennik, który nie miał znaku, nie wie, jakim znakiem zrobiono jego QSO.
#[test]
fn v160_5b_a_journal_without_a_call_stamps_nothing() {
    let db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&journal("HOME", "")).unwrap();
    let id = db.insert_qso(&qso("HOME", "SP1AAA", None)).unwrap();
    assert_eq!(db.save_journal(&journal("HOME", "SP6INA")).unwrap(), 0);
    assert_eq!(own(&db, id), None);
    let missing = db.save_journal(&journal("NONE", "SP6INA"));
    assert!(matches!(missing, Err(JournalError::NotFound(_))));
}

/// Uzupełnienie znaku nie jest zmianą po wysłaniu, a do serwisu idzie ta sama treść co przedtem.
#[test]
fn v160_5b_a_new_journal_call_changes_nothing_for_the_services() {
    for target in UploadTarget::ALL {
        let payload = |change: bool| {
            let (db, ids) = home();
            db.enqueue_upload(ids[0], target, Enqueue::Now).unwrap();
            db.write_upload_status(target, &[ids[1]], "Y", Some(NOW))
                .unwrap();
            if change {
                db.save_journal(&journal("HOME", "SP9XYZ")).unwrap();
            }
            let sent = db.get_qso_by_id(ids[1]).unwrap().unwrap();
            assert_eq!(upload_status(&sent, target), Some("Y"), "{target:?}");
            assert!(!changed_after_upload(&sent, target), "{target:?}");
            let text = |qsos: &[QsoRecord]| crate::core::adif::export_adif(qsos);
            db.take_upload_attempt(target, 1, NOW, &text)
                .unwrap()
                .unwrap()
        };
        let (before, after) = (payload(false), payload(true));
        // LoTW: przed zmianą znak dziennika podaje TQSL, po zmianie musi go podać plik.
        if target != UploadTarget::Lotw {
            assert_eq!(before.payload, after.payload, "{target:?}");
        }
        assert_eq!(
            after.qsos[0].station_callsign.as_deref(),
            Some("SP6INA"),
            "{target:?}"
        );
    }
}

fn reverse(db: &LogDatabase, entry: StackEntry) -> ChangeOutcome {
    db.reverse_action("HOME", entry, true, OnConflict::Ask)
        .unwrap()
}

/// Cofnięcie zrobione po zmianie znaku nie przywraca QSO bez znaku.
#[test]
fn v160_5b_undo_after_a_new_journal_call_keeps_the_former_one() {
    let (db, ids) = home();
    let before = db.get_qso_by_id(ids[1]).unwrap().unwrap();
    let mut after = before.clone();
    after.rst_sent = "559".into();
    let change = crate::core::database::history::RecordChange {
        id: ids[1],
        changes: diff(&before, &after),
    };
    db.with_origin(ChangeOrigin::Edit, |db| {
        db.change_records("HOME", &[change], OnConflict::Ask, &|_, _| Ok(()))
            .unwrap()
    });
    db.delete_records("HOME", &[ids[0]]).unwrap().unwrap();
    let edited = db
        .history_page(
            &crate::core::database::history::HistoryFilter {
                journal_id: "HOME".into(),
                qso_id: Some(ids[1]),
                call: String::new(),
            },
            i64::MAX,
            10,
        )
        .unwrap();
    let seq = edited.actions[0].rows[0].seq;

    db.save_journal(&journal("HOME", "SP9XYZ")).unwrap();
    let mut stack = db.history_stack("HOME").unwrap();
    let deleted = stack.undo.pop().unwrap();
    assert!(matches!(reverse(&db, deleted), ChangeOutcome::Done(_)));
    assert_eq!(own(&db, ids[0]).as_deref(), Some("SP6INA"));
    let restored = db.restore_version("HOME", seq, false).unwrap();
    assert!(matches!(restored, ChangeOutcome::Done(_)), "{restored:?}");
    let restored = db.get_qso_by_id(ids[1]).unwrap().unwrap();
    assert_eq!(restored.rst_sent, before.rst_sent);
    assert_eq!(restored.station_callsign.as_deref(), Some("SP6INA"));
}

/// Dopisuje `count` QSO bez własnego znaku jednym poleceniem.
fn many(db: &LogDatabase, count: usize) {
    db.conn
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) \
             INSERT INTO qso_records (callsign, band, mode, qso_date, time_on, rst_sent, rst_rcvd, \
             journal_id, identity_key) \
             SELECT 'SP' || i || 'A', '20m', 'CW', '20260101', '120000', '599', '599', 'HOME', \
             'test-' || i FROM n",
            [count as i64],
        )
        .unwrap();
}

fn blank(db: &LogDatabase) -> usize {
    blank_ids(&db.conn, "HOME", 0, usize::MAX).unwrap().len()
}

/// Duży dziennik uzupełnia się porcjami; między nimi można zapisywać QSO. Odbiorcy zmian dostają
/// jedną wiadomość po ostatniej porcji.
#[test]
fn v160_5b_a_large_journal_is_stamped_in_portions() {
    let mut db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&journal("HOME", "SP6INA")).unwrap();
    many(&db, STAMP_CHUNK * 2 + 7);
    let hub = Arc::new(DeltaHub::default());
    let deltas = hub.subscribe(Box::new(|| {}));
    db.attach_delta_hub(hub);

    let first = db.keep_own_call_ahead("HOME", 0).unwrap().unwrap();
    assert_eq!(blank(&db), STAMP_CHUNK + 7);
    assert!(deltas.try_recv().is_err());
    let second = db.keep_own_call_ahead("HOME", first).unwrap().unwrap();
    assert_eq!(db.keep_own_call_ahead("HOME", second).unwrap(), None);
    assert_eq!(blank(&db), 0);
    let delta = deltas.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(delta.touches("HOME"));
    assert_eq!(delta.seq(), db.history_seq().unwrap());
    assert!(deltas.try_recv().is_err());
    assert_eq!(db.save_journal(&journal("HOME", "SP9XYZ")).unwrap(), 0);
}

/// Usunięcie: liczby przed decyzją, wybrany dziennik docelowy, znak usuwanego dziennika na QSO.
#[test]
fn v160_5b_deleting_a_journal_keeps_the_qsos_and_their_calls() {
    let (db, ids) = home();
    db.create_journal(&journal("CLUB", "SP6KLB")).unwrap();
    for target in [UploadTarget::Qrz, UploadTarget::Lotw] {
        db.enqueue_upload(ids[0], target, Enqueue::Now).unwrap();
    }
    let found = db.journal_removal("HOME", "CLUB").unwrap();
    assert_eq!((found.qsos, found.queued), (3, 1), "{found:?}");
    assert_eq!((found.duplicates, found.without_call), (0, 0));

    assert_eq!(db.delete_journal_into("HOME", "CLUB").unwrap(), 3);
    assert!(db.get_journal("HOME").unwrap().is_none());
    assert_eq!(db.get_all_qsos_for_journal("CLUB").unwrap().len(), 3);
    let calls = ids.map(|id| own(&db, id).unwrap());
    assert_eq!(calls, ["SP6INA", "SP6INA", "SP6INA/P"]);
    // Pozycje kolejki zostają przy QSO.
    let waiting = db.journal_removal("CLUB", "DEFAULT").unwrap().queued;
    assert_eq!(waiting, 1);
}

/// Duplikat w dzienniku docelowym jest pokazany przed usunięciem, a usunięcie niczego nie rusza.
#[test]
fn v160_5b_a_duplicate_stops_the_deletion_of_a_journal() {
    let (db, ids) = home();
    let twin = db.insert_qso(&qso("DEFAULT", "SP1AAA", None)).unwrap();
    let found = db.journal_removal("HOME", "DEFAULT").unwrap();
    assert_eq!(found.duplicates, 1);
    assert_eq!(found.examples.len(), 1);
    assert_eq!(found.examples[0].id, ids[0]);
    let refused = db.delete_journal_into("HOME", "DEFAULT");
    assert!(
        matches!(refused, Err(JournalError::Duplicates { count: 1, .. })),
        "{refused:?}"
    );
    assert!(db.get_journal("HOME").unwrap().is_some());
    assert_eq!(own(&db, ids[0]), None);
    assert!(db.get_qso_by_id(twin).unwrap().is_some());
    // Do innego dziennika przejdą.
    db.create_journal(&journal("CLUB", "")).unwrap();
    assert_eq!(db.delete_journal_into("HOME", "CLUB").unwrap(), 3);
}

/// QSO bez znaku z dziennika bez znaku wyszłyby ze znakiem dziennika docelowego: program mówi o
/// tym przed usunięciem.
#[test]
fn v160_5b_a_borrowed_call_is_announced() {
    let db = LogDatabase::open_in_memory().unwrap();
    db.create_journal(&journal("HOME", "")).unwrap();
    db.create_journal(&journal("CLUB", "SP6KLB")).unwrap();
    db.insert_qso(&qso("HOME", "SP1AAA", None)).unwrap();
    db.insert_qso(&qso("HOME", "SP2BBB", Some("SP6INA")))
        .unwrap();
    assert_eq!(db.journal_removal("HOME", "CLUB").unwrap().without_call, 1);
    assert_eq!(
        db.journal_removal("HOME", "DEFAULT").unwrap().without_call,
        0
    );
}

#[test]
fn v160_5b_only_a_spare_journal_can_be_deleted() {
    let (db, _) = home();
    let to = |id: &str, target: &str| db.delete_journal_into(id, target);
    assert!(matches!(
        to("DEFAULT", "HOME"),
        Err(JournalError::CannotDeleteDefault)
    ));
    assert!(matches!(to("HOME", "HOME"), Err(JournalError::NotFound(_))));
    assert!(matches!(to("HOME", "NONE"), Err(JournalError::NotFound(_))));
    assert!(matches!(to("NONE", "HOME"), Err(JournalError::NotFound(_))));
    db.set_active_journal("HOME").unwrap();
    assert!(matches!(
        to("HOME", "DEFAULT"),
        Err(JournalError::CannotDeleteActive)
    ));
}
