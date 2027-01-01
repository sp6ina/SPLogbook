// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::upload_state::must_not_send;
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

fn get(db: &LogDatabase, id: i64) -> QsoRecord {
    db.get_qso_by_id(id).unwrap().unwrap()
}

/// Poprawka operatora, która zmienia treść QSO.
fn correct(db: &LogDatabase, id: i64, rst: &str) {
    let mut qso = get(db, id);
    qso.rst_sent = rst.into();
    db.update_qso(id, &qso).unwrap();
}

fn changed(db: &LogDatabase, id: i64, target: UploadTarget) -> bool {
    changed_after_upload(&get(db, id), target)
}

/// Zakaz wysyłki wpisany w formularzu edycji QSO.
fn forbid_by_edit(db: &LogDatabase, id: i64, target: UploadTarget) {
    let mut qso = get(db, id);
    match target {
        Lotw => qso.lotw_qsl_sent = "I".into(),
        Eqsl => qso.eqsl_qsl_sent = "I".into(),
        ClubLog => qso.clublog_upload_status = Some("N".into()),
        Qrz => qso.qrzcom_upload_status = Some("N".into()),
        HamQth | HrdLog | Cloudlog => {
            let field = sent_field(target).status_extra;
            qso.extra_fields.retain(|(name, _)| name != field);
            qso.extra_fields.push((field.into(), "N".into()));
        }
    }
    db.update_qso(id, &qso).unwrap();
}

/// Serwis dostał treść sprzed poprawki, więc QSO jest „zmienione po wysłaniu”.
#[test]
fn v160_4b1_a_correction_during_sending_is_marked() {
    for target in UploadTarget::ALL {
        for again in [false, true] {
            for outcome in [SendOutcome::Accepted, SendOutcome::AlreadyThere] {
                let label = format!("{target:?} again={again} {outcome:?}");
                let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
                if again {
                    db.write_upload_status(target, &ids, "Y", Some(NOW))
                        .unwrap();
                    for id in &ids {
                        correct(&db, *id, "589");
                        db.enqueue_upload(*id, target, Enqueue::Again).unwrap();
                    }
                } else {
                    db.enqueue_unsent(&journal(), target).unwrap();
                }
                let attempt = take(&db, target, 2, NOW).unwrap();
                assert_eq!((attempt.ids(), attempt.again), (ids.clone(), again));
                correct(&db, ids[0], "559");
                assert_eq!(finish(&db, &attempt, &outcome).sent, ids, "{label}");
                assert!(changed(&db, ids[0], target), "{label}: lost");
                // Serwis, który ma już wysłane ponownie QSO, mógł zostawić jego starą treść.
                let unsure = again && outcome == SendOutcome::AlreadyThere;
                assert_eq!(
                    changed(&db, ids[1], target),
                    unsure,
                    "{label}: not corrected"
                );
                // Pole bez osobnego znacznika zmiany ma wtedy „M” (ADIF: zmienione po wysłaniu).
                let own_mark = crate::core::upload_state::sent_field(target).changed_extra;
                let sent = if unsure && own_mark.is_none() {
                    "M"
                } else {
                    "Y"
                };
                assert_eq!(status(&db, ids[1], target).as_deref(), Some(sent));
                assert_eq!(queue(&db, target).total(), 0, "{label}");
                let listed = db.changed_after_upload(&journal(), target, 9).unwrap();
                assert_eq!(listed.len(), 1 + usize::from(unsure), "{label}");
                // Ponowna wysyłka niesie nową treść i kończy sprawę.
                db.enqueue_upload(ids[0], target, Enqueue::Again).unwrap();
                let next = take(&db, target, 2, NOW).unwrap();
                assert_eq!(next.qsos[0].rst_sent, "559", "{label}");
                finish(&db, &next, &SendOutcome::Accepted);
                assert!(!changed(&db, ids[0], target), "{label}");
            }
        }
    }
}

#[test]
fn v160_4b1_a_confirmation_during_sending_is_not_a_correction() {
    for target in UploadTarget::ALL {
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), target).unwrap();
        let attempt = take(&db, target, 1, NOW).unwrap();
        let mut qso = get(&db, ids[0]);
        qso.lotw_qsl_rcvd = "Y".into();
        qso.qsl_sent = "Y".into();
        qso.dxcc = Some(269);
        qso.extra_fields
            .push(("QRZCOM_QSO_DOWNLOAD_STATUS".into(), "Y".into()));
        db.update_qso(ids[0], &qso).unwrap();
        for other in UploadTarget::ALL.into_iter().filter(|t| *t != target) {
            db.write_upload_status(other, &ids, "Y", Some(NOW)).unwrap();
        }
        finish(&db, &attempt, &SendOutcome::Accepted);
        assert!(!changed(&db, ids[0], target), "{target:?}");
        assert_eq!(status(&db, ids[0], target).as_deref(), Some("Y"));
    }
}

/// Próba przerwana albo bez odpowiedzi: serwis może mieć starą treść, więc późniejsze „już jest”
/// i „uznaj za wysłane” nie mogą ukryć poprawki.
#[test]
fn v160_4b1_a_correction_around_an_unknown_result_is_marked() {
    for target in UploadTarget::ALL {
        for before_restart in [true, false] {
            let label = format!("{target:?} before_restart={before_restart}");
            let prepare = || {
                let (db, ids) = log(&["SP6AAA"]);
                db.enqueue_unsent(&journal(), target).unwrap();
                take(&db, target, 1, NOW).unwrap();
                if before_restart {
                    correct(&db, ids[0], "559");
                }
                db.recover_upload_queue(NOW).unwrap();
                if !before_restart {
                    correct(&db, ids[0], "559");
                }
                (db, ids[0])
            };
            let (db, id) = prepare();
            if !detects_duplicates(target) {
                assert!(take(&db, target, 1, NOW + 1_000_000).is_none(), "{label}");
                assert_eq!(queue(&db, target).unknown, 1, "{label}: operator decides");
                db.decide_queue_items(target, None, QueueAction::TreatAsSent)
                    .unwrap();
                assert!(changed(&db, id, target), "{label}: treated as sent");
                let (db, id) = prepare();
                db.decide_queue_items(target, None, QueueAction::SendAgain)
                    .unwrap();
                let next = take(&db, target, 1, NOW).unwrap();
                finish(&db, &next, &SendOutcome::AlreadyThere);
                assert!(changed(&db, id, target), "{label}: sent again");
                continue;
            }
            // „Wyślij niewysłane” przyspiesza próbę, ale nie zaciera śladu.
            db.enqueue_unsent(&journal(), target).unwrap();
            let next = take(&db, target, 1, NOW).unwrap();
            assert_eq!(next.qsos[0].rst_sent, "559", "{label}");
            finish(&db, &next, &SendOutcome::NotSent("offline".into()));
            let next = take(&db, target, 1, NOW + 1_000_000).unwrap();
            finish(&db, &next, &SendOutcome::AlreadyThere);
            assert!(changed(&db, id, target), "{label}: already there");
            // Przyjęta nowa treść to już nie jest zmiana.
            let (db, id) = prepare();
            let next = take(&db, target, 1, NOW + 1_000_000).unwrap();
            finish(&db, &next, &SendOutcome::Accepted);
            assert!(!changed(&db, id, target), "{label}: accepted");
            assert_eq!(status(&db, id, target).as_deref(), Some("Y"), "{label}");
        }
        // Bez poprawki nie ma czego oznaczać.
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), target).unwrap();
        take(&db, target, 1, NOW).unwrap();
        db.recover_upload_queue(NOW).unwrap();
        db.decide_queue_items(target, Some(ids[0]), QueueAction::TreatAsSent)
            .unwrap();
        assert!(!changed(&db, ids[0], target), "{target:?}");
        assert_eq!(status(&db, ids[0], target).as_deref(), Some("Y"));
    }
}

#[test]
fn v160_4b1_a_partial_result_and_corrections() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB", "SP6CCC", "SP6DDD", "SP6EEE"]);
    db.enqueue_unsent(&journal(), ClubLog).unwrap();
    let attempt = take(&db, ClubLog, 10, NOW).unwrap();
    for id in &ids[..4] {
        correct(&db, *id, "559");
    }
    let outcomes = [
        (ids[0], SendOutcome::Accepted),
        (ids[1], SendOutcome::Rejected("bad band".into())),
        (ids[2], SendOutcome::NotSent("offline".into())),
        // ids[3] bez wyniku: nieznany.
        (ids[4], SendOutcome::Accepted),
    ];
    let result = db
        .finish_upload_attempt(&attempt.plan_id, &outcomes, NOW)
        .unwrap();
    assert_eq!(result.sent, [ids[0], ids[4]]);
    assert_eq!((result.rejected, result.waiting), (0, 3));
    assert!(changed(&db, ids[0], ClubLog));
    assert!(!changed(&db, ids[4], ClubLog));
    let rest = take(&db, ClubLog, 10, NOW + 60).unwrap();
    assert_eq!(rest.ids(), ids[1..4]);
    finish(&db, &rest, &SendOutcome::AlreadyThere);
    // Starej treści odrzuconej i niewysłanej serwis nie ma; nieznaną mógł zapisać.
    let marked: Vec<bool> = ids[1..4]
        .iter()
        .map(|id| changed(&db, *id, ClubLog))
        .collect();
    assert_eq!(marked, [false, false, true]);
}

/// Odrzucona była stara treść, więc poprawione QSO próbuje jeszcze raz, także jako ponowne.
#[test]
fn v160_4b1_a_rejected_old_text_goes_back_to_the_queue() {
    for target in UploadTarget::ALL {
        for again in [false, true] {
            for during in [true, false] {
                let label = format!("{target:?} again={again} during={during}");
                let (db, ids) = log(&["SP6AAA"]);
                if again {
                    db.write_upload_status(target, &ids, "Y", Some(NOW))
                        .unwrap();
                    correct(&db, ids[0], "589");
                    db.enqueue_upload(ids[0], target, Enqueue::Again).unwrap();
                } else {
                    db.enqueue_unsent(&journal(), target).unwrap();
                }
                let attempt = take(&db, target, 1, NOW).unwrap();
                if during {
                    correct(&db, ids[0], "559");
                }
                let result = finish(&db, &attempt, &SendOutcome::Rejected("RST".into()));
                assert_eq!(
                    (result.rejected, result.waiting),
                    (1 - usize::from(during), usize::from(during))
                );
                if !during {
                    correct(&db, ids[0], "559");
                }
                assert_eq!(queue(&db, target).waiting, 1, "{label}");
                let next = take(&db, target, 1, NOW).expect(&label);
                assert_eq!(
                    (next.qsos[0].rst_sent.as_str(), next.again),
                    ("559", again),
                    "{label}"
                );
                finish(&db, &next, &SendOutcome::Accepted);
                assert!(!changed(&db, ids[0], target), "{label}");
            }
        }
    }
}

/// Zmiana zbiorcza, cofnięcie i powrót usuniętego QSO też są zmianą treści w trakcie wysyłania.
#[test]
fn v160_4b1_bulk_edits_and_undo_during_sending_are_marked() {
    use crate::core::database::history::{ChangeOrigin, ChangeOutcome, RecordChange};
    use crate::core::qso_change::{OnConflict, diff};
    let undo = |db: &LogDatabase| {
        let top = *db.history_stack("DEFAULT").unwrap().undo.last().unwrap();
        let done = db
            .reverse_action("DEFAULT", top, true, OnConflict::Ask)
            .unwrap();
        assert!(matches!(done, ChangeOutcome::Done(_)), "{done:?}");
    };
    let bulk = |db: &LogDatabase, ids: &[i64]| {
        let changes: Vec<RecordChange> = ids
            .iter()
            .map(|id| {
                let base = get(db, *id);
                let mut edited = base.clone();
                edited.band = "40m".into();
                RecordChange {
                    id: *id,
                    changes: diff(&base, &edited),
                }
            })
            .collect();
        db.with_origin(ChangeOrigin::BulkEdit, |db| {
            db.change_records("DEFAULT", &changes, OnConflict::Ask, &|_, _| Ok(()))
                .unwrap()
        });
    };
    for target in UploadTarget::ALL {
        let start = |edited_before: bool| {
            let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
            if edited_before {
                bulk(&db, &ids);
            }
            db.enqueue_unsent(&journal(), target).unwrap();
            let attempt = take(&db, target, 2, NOW).unwrap();
            (db, ids, attempt)
        };
        let check = |db: &LogDatabase, ids: &[i64], attempt: &UploadAttempt, label: &str| {
            finish(db, attempt, &SendOutcome::Accepted);
            for id in ids {
                assert!(changed(db, *id, target), "{target:?}: {label}");
            }
            assert_eq!(queue(db, target).total(), 0, "{target:?}: {label}");
        };
        let (db, ids, attempt) = start(false);
        bulk(&db, &ids);
        check(&db, &ids, &attempt, "bulk edit");
        let (db, ids, attempt) = start(true);
        undo(&db);
        check(&db, &ids, &attempt, "undo");
        // Usunięcie kasuje pozycję kolejki, więc po powrocie nie wiadomo, co się zmieniło.
        let (db, ids, attempt) = start(false);
        db.with_origin(ChangeOrigin::Delete, |db| db.delete_qso(ids[0]).unwrap());
        undo(&db);
        correct(&db, ids[0], "559");
        check(&db, &ids[..1], &attempt, "deleted and restored");
        assert!(!changed(&db, ids[1], target), "{target:?}");
    }
}

/// Cały dziennik wysłany plikiem w trakcie próby: wynik próby nie robi z QSO zmienionego ani
/// odrzuconego.
#[test]
fn v160_4b1_the_whole_log_file_and_an_attempt_in_flight() {
    for (outcome, correction) in [
        (SendOutcome::Accepted, false),
        (SendOutcome::Accepted, true),
        (SendOutcome::Rejected("band".into()), false),
        (SendOutcome::NotSent("offline".into()), false),
    ] {
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), ClubLog).unwrap();
        let attempt = take(&db, ClubLog, 1, NOW).unwrap();
        let file = db.whole_log(&journal(), ClubLog).unwrap();
        let marked = db
            .mark_whole_log(&journal(), ClubLog, &file.ids, file.seq, NOW)
            .unwrap();
        assert_eq!(marked, ids);
        if correction {
            correct(&db, ids[0], "559");
        }
        finish(&db, &attempt, &outcome);
        assert_eq!(changed(&db, ids[0], ClubLog), correction, "{outcome:?}");
        assert_eq!(queue(&db, ClubLog).total(), 0, "{outcome:?}");
    }
}

/// „Nie wysyłać” ustawione dla QSO, które już czeka, zdejmuje je z kolejki bez wysyłania.
#[test]
fn v160_4b1_a_qso_forbidden_while_waiting_is_not_sent() {
    for target in UploadTarget::ALL {
        let forbidden = if matches!(target, Lotw | Eqsl) {
            "I"
        } else {
            "N"
        };
        for how in [Enqueue::Now, Enqueue::Again, Enqueue::CollectUntil(NOW)] {
            for by_edit in [true, false] {
                let label = format!("{target:?} {how:?} by_edit={by_edit}");
                let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
                for id in &ids {
                    assert!(db.enqueue_upload(*id, target, how).unwrap());
                }
                if by_edit {
                    forbid_by_edit(&db, ids[0], target);
                    assert_eq!(queue(&db, target).total(), 1, "{label}: gone at once");
                } else {
                    db.write_upload_status(target, &ids[..1], forbidden, None)
                        .unwrap();
                }
                let attempt = take(&db, target, 9, NOW).expect(&label);
                assert_eq!(attempt.ids(), ids[1..], "{label}");
                finish(&db, &attempt, &SendOutcome::Accepted);
                assert_eq!(queue(&db, target).total(), 0, "{label}");
                assert_eq!(status(&db, ids[0], target).as_deref(), Some(forbidden));
                assert!(!changed(&db, ids[0], target), "{label}");
            }
        }
    }
}

/// Zakaz ustawiony w trakcie próby: żadna następna już nie wyjdzie.
#[test]
fn v160_4b1_a_qso_forbidden_during_sending_is_not_sent_again() {
    for target in UploadTarget::ALL {
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), target).unwrap();
        let attempt = take(&db, target, 1, NOW).unwrap();
        forbid_by_edit(&db, ids[0], target);
        assert_eq!(queue(&db, target).sending, 1, "{target:?}: still in flight");
        finish(&db, &attempt, &SendOutcome::NotSent("offline".into()));
        assert!(take(&db, target, 1, NOW + 1_000_000).is_none());
        assert_eq!(queue(&db, target).total(), 0, "{target:?}");
        // Nieznany wynik zostaje do decyzji, a „wyślij ponownie” nie łamie zakazu.
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), target).unwrap();
        take(&db, target, 1, NOW).unwrap();
        db.recover_upload_queue(NOW).unwrap();
        forbid_by_edit(&db, ids[0], target);
        db.decide_queue_items(target, Some(ids[0]), QueueAction::SendAgain)
            .unwrap();
        assert!(take(&db, target, 1, NOW + 1_000_000).is_none());
        assert_eq!(queue(&db, target).total(), 0, "{target:?}");
    }
}

/// Jedna zasada w każdym miejscu: wybór, zapis na żywo, ponowienie, porównanie, cały dziennik i
/// pobranie próby. `N` w LoTW i eQSL to wartość domyślna, nie zakaz.
#[test]
fn v160_4b1_the_ban_is_one_rule_for_every_path() {
    for target in UploadTarget::ALL {
        let own = matches!(target, Lotw | Eqsl);
        for value in ["N", "I", "R", "Q"] {
            let banned = value == if own { "I" } else { "N" };
            let label = format!("{target:?} {value}");
            let fresh = || {
                let (db, ids) = log(&["SP6AAA"]);
                db.write_upload_status(target, &ids, value, None).unwrap();
                (db, ids)
            };
            let expected = usize::from(!banned);
            let (db, ids) = fresh();
            assert_eq!(must_not_send(&get(&db, ids[0]), target), banned, "{label}");
            let selected = db
                .select_upload_candidates_for_journal(&journal(), target)
                .unwrap();
            assert_eq!(selected.len(), expected, "{label}: selection");
            let file = db.whole_log(&journal(), target).unwrap();
            assert_eq!(file.ids.len(), expected, "{label}: whole log");
            let missing = db.enqueue_missing(&journal(), target, &ids).unwrap();
            assert_eq!(missing, expected, "{label}: missing");
            for how in [Enqueue::Now, Enqueue::CollectUntil(NOW), Enqueue::Again] {
                let (db, ids) = fresh();
                let added = db.enqueue_upload(ids[0], target, how).unwrap();
                assert_eq!(added, !banned, "{label} {how:?}");
                let next = take(&db, target, 1, NOW);
                assert_eq!(next.is_some(), !banned, "{label} {how:?}: attempt");
            }
        }
    }
}

/// Kopia bazy z pozycją, której wynik był nieznany, nadal pamięta poprawkę po przywróceniu.
#[test]
fn v160_4b1_a_restored_backup_keeps_the_trace_of_a_correction() {
    for target in [HamQth, HrdLog, Cloudlog] {
        for corrected in [true, false] {
            let (db, ids) = log(&["SP6AAA"]);
            db.enqueue_unsent(&journal(), target).unwrap();
            take(&db, target, 1, NOW).unwrap();
            db.recover_upload_queue(NOW).unwrap();
            if corrected {
                correct(&db, ids[0], "559");
            }
            assert_eq!(db.distrust_restored_queue().unwrap(), 1);
            db.decide_queue_items(target, None, QueueAction::TreatAsSent)
                .unwrap();
            assert_eq!(changed(&db, ids[0], target), corrected, "{target:?}");
        }
    }
}

/// Dziennik `PORT` z dwoma QSO w kolejce serwisu, z których próba jest w drodze.
fn journal_in_flight(target: UploadTarget) -> (LogDatabase, Vec<i64>, UploadAttempt) {
    let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
    db.create_journal(&crate::core::database::Journal {
        id: "PORT".into(),
        is_default: false,
        ..crate::core::database::Journal::default()
    })
    .unwrap();
    db.conn
        .execute("UPDATE qso_records SET journal_id = 'PORT'", [])
        .unwrap();
    let port = JournalId::new("PORT").unwrap();
    assert_eq!(db.enqueue_unsent(&port, target).unwrap(), 2);
    let attempt = take(&db, target, 2, NOW).unwrap();
    assert_eq!(attempt.ids(), ids);
    (db, ids, attempt)
}

/// Niezmiennik 2, ustalenie F: dziennik usunięty w trakcie wysyłania. Wynik trafia do QSO w
/// dzienniku, do którego przeszły, i żadne nie wychodzi drugi raz.
#[test]
fn v160_5b_a_journal_deleted_while_sending_does_not_send_twice() {
    for target in UploadTarget::ALL {
        let (db, ids, attempt) = journal_in_flight(target);
        db.delete_journal("PORT").unwrap();
        let result = finish(&db, &attempt, &SendOutcome::Accepted);
        assert_eq!(result.sent, ids, "{target:?}");
        for id in &ids {
            assert_eq!(status(&db, *id, target).as_deref(), Some("Y"), "{target:?}");
        }
        assert_eq!(db.enqueue_unsent(&journal(), target).unwrap(), 0);
        assert!(take(&db, target, 2, NOW).is_none(), "{target:?}");
    }
}

/// To samo, gdy program zamknięto w trakcie: usunięcie dziennika niczego nie zmienia w wyniku, a
/// serwis, który nie rozpoznaje duplikatów, czeka na operatora. Częściowy wynik też trafia do
/// właściwych QSO.
#[test]
fn v160_5b_a_deleted_journal_and_a_closed_program_do_not_send_twice() {
    for target in UploadTarget::ALL {
        let (kept, _, _) = journal_in_flight(target);
        let (db, _, _) = journal_in_flight(target);
        db.delete_journal("PORT").unwrap();
        let results = db.recover_upload_queue(NOW + 60).unwrap();
        assert_eq!(results.len(), 1, "{target:?}");
        let expected = kept.recover_upload_queue(NOW + 60).unwrap();
        assert_eq!(results, expected, "{target:?}");
        assert_eq!(db.enqueue_unsent(&journal(), target).unwrap(), 0);
        if !detects_duplicates(target) {
            assert_eq!(results[0].unknown, 2, "{target:?}");
            assert!(take(&db, target, 2, NOW + 60).is_none(), "{target:?}");
        }

        let (db, ids, attempt) = journal_in_flight(target);
        db.delete_journal("PORT").unwrap();
        let outcomes = [
            (ids[0], SendOutcome::Accepted),
            (ids[1], SendOutcome::Rejected("no".into())),
        ];
        db.finish_upload_attempt(&attempt.plan_id, &outcomes, NOW + 5)
            .unwrap();
        assert_eq!(status(&db, ids[0], target).as_deref(), Some("Y"));
        assert_ne!(status(&db, ids[1], target).as_deref(), Some("Y"));
        assert_eq!(queue(&db, target).rejected, 1, "{target:?}");
    }
}

/// Poprawka zrobiona w trakcie wysyłania nie ginie także wtedy, gdy zniknął dziennik.
#[test]
fn v160_5b_an_edit_during_sending_survives_a_deleted_journal() {
    for target in UploadTarget::ALL {
        let (db, ids, attempt) = journal_in_flight(target);
        db.delete_journal("PORT").unwrap();
        let mut edited = db.get_qso_by_id(ids[0]).unwrap().unwrap();
        edited.rst_sent = "559".into();
        db.update_qso(ids[0], &edited).unwrap();
        finish(&db, &attempt, &SendOutcome::Accepted);
        let after = db.get_qso_by_id(ids[0]).unwrap().unwrap();
        assert!(changed_after_upload(&after, target), "{target:?}");
    }
}

/// Plik o niepewnym wyniku: jego QSO czekają na decyzję, a ślad wcześniejszej próby zostaje.
#[test]
fn v160_7b_qsos_of_an_unclear_file_wait_for_the_operator() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB", "SP6CCC"]);
    db.enqueue_unsent(&journal(), ClubLog).unwrap();
    // Trzecie nie było w pliku.
    assert_eq!(
        db.hold_whole_log(&journal(), ClubLog, &ids[..2]).unwrap(),
        2
    );
    let left = queue(&db, ClubLog);
    assert_eq!((left.unknown, left.waiting), (2, 1));
    let next = take(&db, ClubLog, 10, NOW).unwrap();
    assert_eq!(next.ids(), ids[2..], "only the QSO outside the file goes");
    // Pozycja w trakcie wysyłania zachowuje swój wynik.
    assert_eq!(db.hold_whole_log(&journal(), ClubLog, &ids).unwrap(), 0);
    finish(&db, &next, &SendOutcome::Accepted);
    assert_eq!(status(&db, ids[2], ClubLog).as_deref(), Some("Y"));
}

/// Data pierwszego wysłania nie znika, gdy QSO idzie drugi raz.
#[test]
fn v160_7b_the_first_sent_date_stays() {
    use crate::core::upload_state::sent_field;
    for target in UploadTarget::ALL {
        let (db, ids) = log(&["SP6AAA"]);
        let date = || {
            let qso = db.get_qso_by_id(ids[0]).unwrap().unwrap();
            let extra = |name: &str| {
                let found = qso.extra_fields.iter().find(|(field, _)| field == name);
                found.map(|(_, value)| value.clone())
            };
            match target {
                Lotw => qso.lotw_qslsdate.clone(),
                Eqsl => qso.eqsl_qslsdate.clone(),
                _ => extra(sent_field(target).date_extra),
            }
        };
        db.write_upload_status(target, &ids, "Y", Some(NOW))
            .unwrap();
        let first = date().unwrap();
        let later = NOW + 30 * 86_400;
        db.write_upload_status(target, &ids, "Y", Some(later))
            .unwrap();
        assert_eq!(date().as_deref(), Some(first.as_str()), "{target:?}");
    }
}

/// „Wyślij zmienione”, a serwis odpowiada „już mam”: nie wiadomo, czy wziął nową treść.
#[test]
fn v160_7b_a_resent_change_the_service_already_has_stays_changed() {
    for (outcome, still) in [
        (SendOutcome::AlreadyThere, true),
        (SendOutcome::Accepted, false),
    ] {
        let (db, ids) = log(&["SP6AAA"]);
        db.enqueue_unsent(&journal(), ClubLog).unwrap();
        let first = take(&db, ClubLog, 1, NOW).unwrap();
        finish(&db, &first, &SendOutcome::Accepted);
        correct(&db, ids[0], "559");
        assert!(changed(&db, ids[0], ClubLog));
        db.enqueue_changed(&journal(), ClubLog).unwrap();
        let again = take(&db, ClubLog, 1, NOW).unwrap();
        assert!(again.again);
        finish(&db, &again, &outcome);
        assert_eq!(changed(&db, ids[0], ClubLog), still, "{outcome:?}");
        assert_eq!(queue(&db, ClubLog).total(), 0);
    }
}

/// Dziennik o zbyt długim kodzie nie zatrzymuje wysyłania QSO z innych dzienników.
#[test]
fn v160_7b_a_journal_with_a_wrong_code_does_not_stop_the_queue() {
    let (db, ids) = log(&["SP6AAA", "SP6BBB"]);
    let long = "Ż".repeat(33);
    db.create_journal(&crate::core::database::Journal {
        id: long.clone(),
        name: "long".into(),
        station_callsign: String::new(),
        operator: String::new(),
        my_gridsquare: String::new(),
        my_pga: String::new(),
        description: String::new(),
        is_default: false,
    })
    .unwrap();
    db.conn
        .execute(
            "UPDATE qso_records SET journal_id = ?1 WHERE id = ?2",
            params![long, ids[0]],
        )
        .unwrap();
    for id in &ids {
        db.enqueue_upload(*id, Qrz, Enqueue::Now).unwrap();
    }
    let next = take(&db, Qrz, 10, NOW).unwrap();
    assert_eq!(next.ids(), ids[1..]);
    let left = queue(&db, Qrz);
    assert_eq!((left.rejected, left.sending), (1, 1));
    let items = db.upload_queue_items(Qrz, 10).unwrap();
    let wrong = items.iter().find(|item| item.qso_id == ids[0]).unwrap();
    assert_eq!(wrong.note.why.as_deref(), Some(REASON_JOURNAL));
}
