// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::upload_state::changed_after_upload;
use UploadTarget::{Cloudlog, ClubLog, Eqsl, HamQth, HrdLog, Lotw, Qrz};

const NOW: u64 = 1_798_200_000;

fn log(calls: &[&str]) -> (LogDatabase, Vec<i64>) {
    let db = LogDatabase::open_in_memory().unwrap();
    let ids = calls
        .iter()
        .enumerate()
        .map(|(n, call)| {
            let mut qso = QsoRecord::new(*call, "20m", "CW");
            qso.qso_date = "20261225".into();
            qso.time_on = format!("12{n:02}00");
            db.insert_qso(&qso).unwrap()
        })
        .collect();
    (db, ids)
}

fn journal() -> JournalId {
    JournalId::new("DEFAULT").unwrap()
}

fn take(db: &LogDatabase, target: UploadTarget, most: usize, now: u64) -> Option<UploadAttempt> {
    db.take_upload_attempt(target, most, now, &|qsos| format!("{}", qsos.len()))
        .unwrap()
}

fn finish(db: &LogDatabase, attempt: &UploadAttempt, outcome: &SendOutcome) -> AttemptResult {
    db.finish_upload_attempt(&attempt.plan_id, &attempt.all(outcome), NOW + 5)
        .unwrap()
}

fn status(db: &LogDatabase, id: i64, target: UploadTarget) -> Option<String> {
    let qso = db.get_qso_by_id(id).unwrap().unwrap();
    upload_status(&qso, target).map(str::to_string)
}

fn queue(db: &LogDatabase, target: UploadTarget) -> ServiceQueue {
    db.upload_queue_summary()
        .unwrap()
        .remove(target.as_str())
        .unwrap_or_default()
}

/// Błąd B: przyjęte QSO ma znacznik w każdym serwisie i nie wychodzi drugi raz.
#[test]
fn v160_4b_a_sent_qso_never_goes_out_twice() {
    for target in UploadTarget::ALL {
        let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
        assert_eq!(db.enqueue_unsent(&journal(), target).unwrap(), 2);
        assert_eq!(db.enqueue_unsent(&journal(), target).unwrap(), 0);
        let attempt = take(&db, target, 10, NOW).unwrap();
        assert_eq!(attempt.ids(), ids);
        assert_eq!(queue(&db, target).sending, 2);
        assert!(take(&db, target, 10, NOW).is_none(), "already in flight");
        let result = finish(&db, &attempt, &SendOutcome::Accepted);
        assert_eq!(result.sent, ids);
        assert_eq!(queue(&db, target).total(), 0);
        for id in &ids {
            assert_eq!(status(&db, *id, target).as_deref(), Some("Y"), "{target:?}");
        }
        assert_eq!(
            db.enqueue_unsent(&journal(), target).unwrap(),
            0,
            "{target:?}"
        );
        // Ręcznie dopisane, choć już wysłane: znika bez wysyłania.
        assert!(db.enqueue_upload(ids[0], target, Enqueue::Now).unwrap());
        assert!(take(&db, target, 10, NOW).is_none());
        assert_eq!(queue(&db, target).total(), 0);
        // Data próby, nie data QSO ani zegar.
        let qso = db.get_qso_by_id(ids[0]).unwrap().unwrap();
        let field = sent_field(target);
        let date = match target {
            Lotw => qso.lotw_qslsdate.clone(),
            Eqsl => qso.eqsl_qslsdate.clone(),
            _ => qso
                .extra_fields
                .iter()
                .find(|(name, _)| name == field.date_extra)
                .map(|(_, value)| value.clone()),
        };
        assert_eq!(
            date,
            crate::core::upload_checkpoint::adif_date_from_unix(NOW as i64 + 5),
            "{target:?}"
        );
    }
}

/// Błąd F: do serwisu idzie treść z chwili wysłania, a usunięte QSO znika z kolejki.
#[test]
fn v160_4b_the_queue_holds_the_qso_not_its_text() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
    for id in &ids {
        db.enqueue_upload(*id, Qrz, Enqueue::Now).unwrap();
    }
    let text: String = db
        .conn
        .query_row(
            "SELECT group_concat(adif_data) FROM upload_queue",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(text, ",");
    let mut fixed = db.get_qso_by_id(ids[0]).unwrap().unwrap();
    fixed.callsign = "SP6FIX".into();
    db.update_qso(ids[0], &fixed).unwrap();
    db.delete_qso(ids[1]).unwrap();
    let attempt = take(&db, Qrz, 10, NOW).unwrap();
    assert_eq!(attempt.qsos.len(), 1);
    assert_eq!(attempt.qsos[0].callsign, "SP6FIX");
    // Usunięte w trakcie wysyłania: wynik zapisuje się bez niego.
    db.delete_qso(ids[0]).unwrap();
    let result = finish(&db, &attempt, &SendOutcome::Accepted);
    assert_eq!(result.sent, Vec::<i64>::new());
    assert_eq!(queue(&db, Qrz).total(), 0);
}

/// Błąd D: po częściowym wyniku drugi raz idą tylko te QSO, których serwis nie ma.
#[test]
fn v160_4b_a_partial_result_is_remembered_per_qso() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB", "SP6CCC", "SP6DDD"]);
    db.enqueue_unsent(&journal(), ClubLog).unwrap();
    let attempt = take(&db, ClubLog, 10, NOW).unwrap();
    let outcomes = [
        (ids[0], SendOutcome::Accepted),
        (ids[1], SendOutcome::Rejected("bad band".into())),
        (ids[2], SendOutcome::NotSent("offline".into())),
        // ids[3] bez wyniku: nieznany.
    ];
    let result = db
        .finish_upload_attempt(&attempt.plan_id, &outcomes, NOW)
        .unwrap();
    assert_eq!(result.sent, [ids[0]]);
    assert_eq!((result.rejected, result.waiting), (1, 2));
    let batch = db.load_batch(&attempt.plan_id, 0).unwrap();
    assert_eq!(batch.state, BatchState::PartiallyAccepted);
    assert_eq!(status(&db, ids[0], ClubLog).as_deref(), Some("Y"));
    assert_eq!(status(&db, ids[1], ClubLog), None);
    assert!(take(&db, ClubLog, 10, NOW).is_none(), "not due yet");
    let again = take(&db, ClubLog, 10, NOW + 30).unwrap();
    assert_eq!(again.ids(), ids[2..]);
    let items = db.upload_queue_items(ClubLog, 10).unwrap();
    assert_eq!(items[0].callsign, "SP6BBB");
    assert_eq!(items[0].note.why.as_deref(), Some("bad band"));
}

/// Błąd A: odmowa wstrzymuje serwis trwale; nic nie idzie, dopóki operator go nie wznowi.
#[test]
fn v160_4b_a_refusing_service_stays_suspended_until_resumed() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
    db.enqueue_unsent(&journal(), Qrz).unwrap();
    db.enqueue_unsent(&journal(), HrdLog).unwrap();
    let attempt = take(&db, Qrz, 1, NOW).unwrap();
    let result = finish(&db, &attempt, &SendOutcome::Suspend("HTTP 403".into()));
    assert_eq!(result.suspended.as_deref(), Some("HTTP 403"));
    for later in [NOW, NOW + 1_000_000] {
        assert!(take(&db, Qrz, 1, later).is_none());
    }
    // Nowe próby i odzyskiwanie po starcie niczego nie odblokowują.
    db.recover_upload_queue(NOW).unwrap();
    db.recover_upload_checkpoints(NOW).unwrap();
    db.delete_qso(ids[0]).unwrap();
    assert!(take(&db, Qrz, 1, NOW).is_none(), "the held QSO is gone");
    assert!(queue(&db, Qrz).suspended.is_some());
    assert!(take(&db, HrdLog, 1, NOW).is_some(), "other services work");
    assert!(db.resume_upload_service(Qrz).unwrap());
    assert!(!db.resume_upload_service(Qrz).unwrap());
    assert_eq!(take(&db, Qrz, 1, NOW).unwrap().ids(), [ids[1]]);
}

/// Kryterium 4: przerwanie w locie daje wynik nieznany. Sam powtarza się tylko tam, gdzie serwis
/// rozpoznaje duplikaty; gdzie indziej czeka na operatora.
#[test]
fn v160_4b_an_interrupted_attempt_is_unknown_after_a_restart() {
    for target in UploadTarget::ALL {
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), target).unwrap();
        let attempt = take(&db, target, 1, NOW).unwrap();
        let recovered = db.recover_upload_queue(NOW).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(
            db.load_batch(&attempt.plan_id, 0).unwrap().state,
            BatchState::Unknown
        );
        assert_eq!(db.recover_upload_queue(NOW).unwrap().len(), 0);
        assert_eq!(db.interrupted_upload_plans().unwrap().len(), 0);
        assert_ne!(status(&db, ids[0], target).as_deref(), Some("Y"));
        let next = take(&db, target, 1, NOW + 100_000);
        assert_eq!(next.is_some(), detects_duplicates(target), "{target:?}");
        if next.is_none() {
            assert_eq!(queue(&db, target).unknown, 1);
            let decided = |action| db.decide_queue_items(target, None, action).unwrap();
            assert_eq!(decided(QueueAction::SendAgain), ids);
            assert!(take(&db, target, 1, NOW).is_some());
            db.recover_upload_queue(NOW).unwrap();
            assert_eq!(decided(QueueAction::TreatAsSent), ids);
            assert_eq!(status(&db, ids[0], target).as_deref(), Some("Y"));
            assert_eq!(queue(&db, target).total(), 0);
        }
    }
}

#[test]
fn v160_4b_a_bad_qso_is_found_by_halving_the_batch() {
    let calls: Vec<String> = (0..9).map(|n| format!("SP{n}BAD")).collect();
    let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
    let (db, ids) = log(&calls);
    db.enqueue_unsent(&journal(), Eqsl).unwrap();
    let bad = ids[6];
    let mut attempts = 0;
    while let Some(attempt) = take(&db, Eqsl, 250, NOW) {
        attempts += 1;
        assert!(attempts < 20);
        let there = attempt.ids();
        let outcome = match there.contains(&bad) {
            false => SendOutcome::Accepted,
            true if there.len() == 1 => SendOutcome::Rejected("bad mode".into()),
            true => SendOutcome::Mixed("8 of 9".into()),
        };
        db.finish_upload_attempt(&attempt.plan_id, &attempt.all(&outcome), NOW)
            .unwrap();
    }
    for id in ids {
        let expected = if id == bad { "N" } else { "Y" };
        assert_eq!(status(&db, id, Eqsl).as_deref(), Some(expected));
    }
    assert_eq!(queue(&db, Eqsl).rejected, 1);
}

#[test]
fn v160_4b_lotw_collects_until_the_agreed_time() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB", "SP6CCC"]);
    let collect = |id, at| {
        db.enqueue_upload(id, Lotw, Enqueue::CollectUntil(at))
            .unwrap()
    };
    collect(ids[0], NOW + 600);
    collect(ids[1], NOW + 900);
    assert_eq!(queue(&db, Lotw).next_at, Some(NOW + 600));
    assert!(take(&db, Lotw, 500, NOW + 599).is_none());
    // Minął czas pierwszego: idą wszystkie zebrane.
    let attempt = take(&db, Lotw, 500, NOW + 600).unwrap();
    assert_eq!(attempt.ids(), ids[..2]);
    finish(&db, &attempt, &SendOutcome::Accepted);
    // Kliknięcie „wyślij” nie czeka na czas zbierania.
    collect(ids[2], NOW + 5000);
    db.enqueue_unsent(&journal(), Lotw).unwrap();
    assert_eq!(take(&db, Lotw, 500, NOW).unwrap().ids(), ids[2..]);
}

#[test]
fn v160_4b_an_edit_after_sending_is_noted_and_offered_again() {
    for target in UploadTarget::ALL {
        let (db, ids) = log(&["SP6AAA"]);
        db.write_upload_status(target, &ids, "Y", Some(NOW))
            .unwrap();
        let load = || db.get_qso_by_id(ids[0]).unwrap().unwrap();
        let mut confirmed = load();
        confirmed.lotw_qsl_rcvd = "Y".into();
        db.update_qso(ids[0], &confirmed).unwrap();
        assert!(!changed_after_upload(&load(), target), "{target:?}");
        let mut edited = load();
        edited.rst_sent = "559".into();
        db.update_qso(ids[0], &edited).unwrap();
        assert!(changed_after_upload(&load(), target), "{target:?}");
        assert_eq!(db.enqueue_unsent(&journal(), target).unwrap(), 0);
        db.enqueue_upload(ids[0], target, Enqueue::Again).unwrap();
        let attempt = take(&db, target, 1, NOW).unwrap();
        assert!(attempt.again);
        finish(&db, &attempt, &SendOutcome::Accepted);
        assert_eq!(status(&db, ids[0], target).as_deref(), Some("Y"));
        assert!(!changed_after_upload(&load(), target), "{target:?}");
    }
}

#[test]
fn v160_4b_a_corrected_qso_leaves_the_rejected_list() {
    let (db, ids) = log(&["SP6AAA"]);
    db.enqueue_unsent(&journal(), HamQth).unwrap();
    let attempt = take(&db, HamQth, 1, NOW).unwrap();
    finish(&db, &attempt, &SendOutcome::Rejected("band".into()));
    assert!(take(&db, HamQth, 1, NOW + 1_000_000).is_none());
    let mut edited = db.get_qso_by_id(ids[0]).unwrap().unwrap();
    edited.band = "40m".into();
    db.update_qso(ids[0], &edited).unwrap();
    assert_eq!(take(&db, HamQth, 1, NOW).unwrap().qsos[0].band, "40m");
}

#[test]
fn v160_4b_older_qsos_can_be_treated_as_sent_and_n_is_respected() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB", "SP6CCC"]);
    let mut old = db.get_qso_by_id(ids[0]).unwrap().unwrap();
    old.qso_date = "2020-01-01".into();
    db.update_qso(ids[0], &old).unwrap();
    for target in [ClubLog, Qrz, HamQth, HrdLog, Cloudlog] {
        db.write_upload_status(target, &ids[2..], "N", None)
            .unwrap();
        assert_eq!(db.upload_history(&journal(), target).unwrap(), (2, 0));
        let treated = db
            .treat_older_as_sent(&journal(), target, "20210101")
            .unwrap();
        assert_eq!(treated, ids[..1]);
        assert_eq!(db.upload_history(&journal(), target).unwrap(), (1, 1));
        db.enqueue_unsent(&journal(), target).unwrap();
        assert_eq!(take(&db, target, 9, NOW).unwrap().ids(), ids[1..2]);
    }
}

#[test]
fn v160_4b_a_restored_backup_does_not_resend_where_duplicates_are_not_recognised() {
    let (db, _) = log(&["SP6AAA"]);
    for target in UploadTarget::ALL {
        db.enqueue_unsent(&journal(), target).unwrap();
    }
    assert_eq!(db.distrust_restored_queue().unwrap(), 3);
    for target in UploadTarget::ALL {
        assert_eq!(
            take(&db, target, 1, NOW).is_some(),
            detects_duplicates(target)
        );
    }
}

#[test]
fn v160_4b_finished_attempts_are_limited_and_the_queue_can_be_cleared() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
    for n in 0..KEPT_ATTEMPTS as u64 + 40 {
        db.enqueue_upload(ids[0], HrdLog, Enqueue::Again).unwrap();
        let attempt = take(&db, HrdLog, 1, NOW + n).unwrap();
        db.finish_upload_attempt(
            &attempt.plan_id,
            &attempt.all(&SendOutcome::Accepted),
            NOW + n,
        )
        .unwrap();
    }
    assert_eq!(db.count_upload_plans().unwrap(), KEPT_ATTEMPTS);
    assert_eq!(db.count_upload_batches().unwrap(), KEPT_ATTEMPTS);
    db.enqueue_upload(ids[1], HrdLog, Enqueue::Now).unwrap();
    assert_eq!(db.clear_waiting_uploads(HrdLog).unwrap(), 1);
    assert_eq!(queue(&db, HrdLog), ServiceQueue::default());
}

/// Dopisanie do kolejki jest w tej samej transakcji co zapis QSO.
#[test]
fn v160_4b_a_rolled_back_save_leaves_no_queue_item() {
    let (db, _) = log(&[]);
    {
        let _tx = db.write_tx().unwrap();
        let id = db
            .insert_qso(&QsoRecord::new("SP6AAA", "20m", "CW"))
            .unwrap();
        db.enqueue_upload(id, Qrz, Enqueue::Now).unwrap();
        assert_eq!(queue(&db, Qrz).waiting, 1);
    }
    assert_eq!(queue(&db, Qrz).total(), 0);
}

/// QSO, których serwis nie ma, wracają do kolejki także ze znacznikiem „wysłane”; „nie wysyłać”
/// i QSO innego dziennika zostają.
#[test]
fn v160_4b_missing_qsos_are_queued_again_unless_marked_as_private() {
    let (db, ids) = log(&["K1AA", "K2BB", "K3CC", "K4DD"]);
    let target = UploadTarget::Qrz;
    for (id, status) in [(ids[0], "Y"), (ids[1], "M"), (ids[2], "N")] {
        db.write_upload_status(target, &[id], status, None).unwrap();
    }
    assert_eq!(db.enqueue_missing(&journal(), target, &ids).unwrap(), 3);
    let attempt = take(&db, target, 10, 100).unwrap();
    assert_eq!(attempt.ids(), [ids[0], ids[1], ids[3]]);
    assert!(!attempt.again, "a missing QSO is inserted, never replaced");
    assert_eq!(status(&db, ids[2], target).as_deref(), Some("N"));
    let other = JournalId::new("OTHER").unwrap();
    assert_eq!(db.enqueue_missing(&other, target, &ids).unwrap(), 0);
}

/// Nadpisanie w QRZ dotyczy dokładnie wskazanego QSO.
#[test]
fn v160_4b_one_changed_qso_is_overwritten_on_command() {
    let (db, ids) = log(&["K1AA", "K2BB", "K3CC"]);
    let target = UploadTarget::Qrz;
    db.write_upload_status(target, &ids[..2], "M", None)
        .unwrap();
    let changed = db.changed_after_upload(&journal(), target, 10).unwrap();
    let mut listed: Vec<i64> = changed.iter().map(|qso| qso.qso_id).collect();
    listed.sort_unstable();
    assert_eq!(listed, ids[..2]);
    assert!(
        take(&db, target, 10, 100).is_none(),
        "nothing goes out by itself"
    );
    db.enqueue_upload(ids[1], target, Enqueue::Again).unwrap();
    let attempt = take(&db, target, 10, 100).unwrap();
    assert_eq!(attempt.ids(), [ids[1]]);
    assert!(attempt.again);
}
