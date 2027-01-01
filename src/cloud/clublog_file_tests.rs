// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cloud::clublog::tests::{FakeApi, access};
use crate::core::database::LogDatabase;
use crate::core::database::upload_queue::Enqueue;
use crate::core::qso::QsoRecord;
use crate::core::upload_state::upload_status;
use std::sync::Mutex;

const FINISHED: &str =
    r#"{"status":"finished","accepted":2,"duplicates":0,"faults":0,"records":[]}"#;

fn log() -> (DbHandle, Vec<i64>) {
    let db = LogDatabase::open_in_memory().unwrap();
    let ids: Vec<i64> = ["K1AA", "K2BB", "K3CC"]
        .iter()
        .map(|call| {
            let mut qso = QsoRecord::new(*call, "20m", "CW");
            qso.qso_date = "20261225".into();
            qso.time_on = "120000".into();
            db.insert_qso(&qso).unwrap()
        })
        .collect();
    let target = UploadTarget::ClubLog;
    db.write_upload_status(target, &ids[2..], "N", None)
        .unwrap();
    db.enqueue_upload(ids[0], target, Enqueue::Now).unwrap();
    (DbHandle::new(Arc::new(Mutex::new(db))), ids)
}

fn status(db: &DbHandle, id: i64) -> Option<String> {
    db.read_blocking(move |db| {
        let qso = db.get_qso_by_id(id)?.unwrap();
        Ok(upload_status(&qso, UploadTarget::ClubLog).map(str::to_string))
    })
    .unwrap()
}

async fn send(db: &DbHandle, fake: &FakeApi, stop: bool) -> Result<FileSent, ClubLogError> {
    let endpoints = FetchEndpoints::fake_clublog(&fake.base);
    let journal = JournalId::new("DEFAULT").unwrap();
    let stop = Arc::new(AtomicBool::new(stop));
    let pause = |_| Duration::from_millis(1);
    send_whole_log(db.clone(), journal, access(), endpoints, stop, pause).await
}

/// Plik wychodzi raz, bez kasowania czegokolwiek, a QSO dostają znacznik dopiero po wyniku.
#[tokio::test(flavor = "multi_thread")]
async fn v160_4b_the_whole_log_goes_as_one_file() {
    let (db, ids) = log();
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let fake = FakeApi::start(move |line| {
        if line.starts_with("POST") {
            return (202, "", r#"{"upload_id":91,"status":"queued"}"#.into());
        }
        let waiting = asked.fetch_add(1, Ordering::SeqCst) < 2;
        let body = if waiting {
            r#"{"status":"queued"}"#
        } else {
            FINISHED
        };
        (200, "", body.into())
    });
    let sent = send(&db, &fake, false).await.unwrap();
    assert_eq!((sent.qsos, sent.marked.as_slice()), (2, &ids[..2]));
    let requests = fake.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].starts_with("POST /api/v1/logs/SP6INA/P/uploads HTTP"));
    assert!(requests[0].contains("filename=\"splogbook.adi\""));
    assert!(requests[0].contains("K1AA") && requests[0].contains("K2BB"));
    assert!(!requests[0].contains("K3CC"), "a private QSO stays here");
    let removal = concat!("cl", "ear");
    assert!(!requests[0].to_lowercase().contains(removal));
    assert!(requests[1].starts_with("GET /api/v1/logs/SP6INA/P/uploads/91?limit=1 "));
    for (id, expected) in ids.iter().zip(["Y", "Y", "N"]) {
        assert_eq!(status(&db, *id).as_deref(), Some(expected));
    }
    let queue = db.read_blocking(LogDatabase::upload_queue_summary).unwrap();
    let left = queue.get(UploadTarget::ClubLog.as_str());
    assert!(left.is_none_or(|queue| queue.total() == 0));
}

/// Błędy w pliku, brak wyniku i przerwanie nie oznaczają niczego jako wysłane.
#[tokio::test(flavor = "multi_thread")]
async fn v160_4b_an_uncertain_file_marks_nothing() {
    let faults = r#"{"status":"finished","accepted":1,"duplicates":0,"faults":1}"#;
    for (answer, state) in [
        (
            faults,
            Some(FileState::Finished {
                accepted: 1,
                duplicates: 0,
                faults: 1,
            }),
        ),
        (r#"{"status":"queued"}"#, Some(FileState::Waiting)),
        (r#"{"status":"finished"}"#, None),
        ("<html>", None),
    ] {
        let (db, ids) = log();
        let fake = FakeApi::start(move |line| {
            if line.starts_with("POST") {
                (202, "", r#"{"upload_id":"u-1","status":"queued"}"#.into())
            } else {
                (200, "", answer.into())
            }
        });
        let sent = send(&db, &fake, false).await;
        match state {
            Some(state) => assert_eq!(sent.unwrap().state, state),
            None => assert_eq!(sent, Err(ClubLogError::Shape)),
        }
        assert_ne!(status(&db, ids[0]).as_deref(), Some("Y"), "{answer}");
        assert!(fake.requests().len() <= 1 + QUESTIONS as usize);
    }
    let (db, _) = log();
    let fake = FakeApi::start(|_| (409, "", r#"{"error":{"message":"same file"}}"#.into()));
    assert_eq!(send(&db, &fake, true).await, Err(ClubLogError::Stopped));
    assert_eq!(fake.requests().len(), 0);
    let error = send(&db, &fake, false).await;
    assert_eq!(
        error,
        Err(ClubLogError::Failed("HTTP 409: same file".into()))
    );
    assert_eq!(fake.requests().len(), 1);
}

/// QSO poprawione, gdy plik był w drodze, nie jest wysłane w nowej postaci.
#[test]
fn v160_4b_a_qso_changed_during_the_file_upload_is_not_marked() {
    let (db, ids) = log();
    let journal = JournalId::new("DEFAULT").unwrap();
    let marked = db
        .write_blocking(move |db| {
            let log = db.whole_log(&journal, UploadTarget::ClubLog)?;
            let mut qso = db.get_qso_by_id(log.ids[0])?.unwrap();
            qso.time_on = "120100".into();
            db.update_qso(log.ids[0], &qso)?;
            db.mark_whole_log(&journal, UploadTarget::ClubLog, &log.ids, log.seq, 100)
        })
        .unwrap();
    assert_eq!(marked, ids[1..2]);
}

#[test]
fn v160_4b_questions_about_the_file_are_rare() {
    let waits: Vec<u64> = (0..6).map(|n| pause_before(n).as_secs()).collect();
    assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
}

/// Serwis policzył mniej QSO, niż było w pliku, albo odpowiedział niezrozumiale: nic nie jest
/// oznaczone jako wysłane, a QSO z kolejki nie idą drugi raz bez decyzji.
#[tokio::test(flavor = "multi_thread")]
async fn v160_7b_a_file_counted_differently_marks_nothing() {
    for (answer, readable) in [
        (
            r#"{"status":"finished","accepted":1,"duplicates":0,"faults":0}"#,
            true,
        ),
        (r#"{"status":"finished"}"#, false),
    ] {
        let (db, ids) = log();
        let fake = FakeApi::start(move |line| {
            if line.starts_with("POST") {
                (202, "", r#"{"upload_id":"u-1","status":"queued"}"#.into())
            } else {
                (200, "", answer.into())
            }
        });
        let sent = send(&db, &fake, false).await;
        if readable {
            let sent = sent.unwrap();
            assert_eq!((sent.counted(), sent.qsos), (Some(1), 2));
            assert!(sent.differs() && sent.marked.is_empty());
        } else {
            assert_eq!(sent, Err(ClubLogError::Shape));
        }
        for id in &ids[..2] {
            assert_ne!(status(&db, *id).as_deref(), Some("Y"), "{answer}");
        }
        let queue = db.read_blocking(LogDatabase::upload_queue_summary).unwrap();
        let queue = &queue[UploadTarget::ClubLog.as_str()];
        assert_eq!((queue.unknown, queue.waiting), (1, 0), "{answer}");
    }
}

/// `RG-3-MED-04`, `D-06-LOW-15`: plik poszedł, a wynik jest niepewny. QSO z kolejki czekają na
/// decyzję i nie idą drugi raz same.
#[tokio::test(flavor = "multi_thread")]
async fn v160_7c_an_uncertain_file_holds_its_contacts() {
    let queued = r#"{"upload_id":"u-1","status":"queued"}"#;
    let faults = r#"{"status":"finished","accepted":1,"duplicates":0,"faults":1}"#;
    for (post, get, questions) in [
        ((202, queued), (200, faults), 1),
        (
            (202, queued),
            (200, r#"{"status":"queued"}"#),
            QUESTIONS as usize,
        ),
        ((202, queued), (500, "broken"), 5),
        ((202, queued), (403, "blocked"), 1),
        ((202, queued), (429, "slow down"), 1),
        // Plik dotarł, ale serwis nie podał numeru albo padł w trakcie.
        ((202, "<html>"), (200, faults), 0),
        ((502, "broken"), (200, faults), 0),
    ] {
        let (db, ids) = log();
        let fake = FakeApi::start(move |line| {
            let (code, body) = if line.starts_with("POST") { post } else { get };
            (code, "", body.into())
        });
        let sent = send(&db, &fake, false).await;
        let name = format!("{post:?} {get:?}: {sent:?}");
        assert!(!sent.as_ref().is_ok_and(FileSent::whole), "{name}");
        assert_eq!(fake.requests().len(), 1 + questions, "{name}");
        assert_ne!(status(&db, ids[0]).as_deref(), Some("Y"), "{name}");
        let queue = db.read_blocking(LogDatabase::upload_queue_summary).unwrap();
        let queue = &queue[UploadTarget::ClubLog.as_str()];
        assert_eq!((queue.unknown, queue.waiting), (1, 0), "{name}");
    }
}

/// `RG-3-MED-04`: zmiana zbiorcza w czasie wysyłania. Program nie wie, których QSO dotyczyła, więc
/// nie mówi „gotowe”, a QSO z kolejki czekają na decyzję.
#[tokio::test(flavor = "multi_thread")]
async fn v160_7c_a_bulk_change_during_the_file_upload_is_said() {
    let (db, ids) = log();
    let change = db.clone();
    let fake = FakeApi::start(move |line| {
        if line.starts_with("POST") {
            return (202, "", r#"{"upload_id":"u-1","status":"queued"}"#.into());
        }
        let bulk = |db: &mut LogDatabase| {
            db.execute_batch_for_test(
                "INSERT INTO qso_history (action_id, qso_id, journal_id, op, origin, at_utc) \
                 VALUES (1, 0, 'DEFAULT', 'B', 'bulk_edit', 1)",
            )
        };
        change.write_blocking(bulk).unwrap();
        (200, "", FINISHED.into())
    });
    let sent = send(&db, &fake, false).await.unwrap();
    assert!(sent.whole() && sent.changed_meanwhile() && sent.marked.is_empty());
    assert_ne!(status(&db, ids[0]).as_deref(), Some("Y"));
    let queue = db.read_blocking(LogDatabase::upload_queue_summary).unwrap();
    assert_eq!(queue[UploadTarget::ClubLog.as_str()].unknown, 1);
}
