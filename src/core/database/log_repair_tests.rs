// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::database::upload_queue::Enqueue;
use crate::core::log_check::Fault;
use crate::core::qso::QsoRecord;
use crate::core::upload_outcome::SendOutcome;
use crate::core::upload_plan::UploadTarget;
use crate::core::upload_state::{changed_after_upload, upload_status};

const LOG: &str = "DEFAULT";

fn qso(n: usize) -> QsoRecord {
    QsoRecord {
        qso_date: "20261225".into(),
        time_on: format!("{:02}{:02}{:02}", n / 3600, n / 60 % 60, n % 60),
        freq: Some(14.025),
        station_callsign: Some("SP6INA".into()),
        ..QsoRecord::new(format!("SP{}AAA", n % 10), "40m", "CW")
    }
}

fn log(count: usize) -> (LogDatabase, Vec<i64>) {
    let db = LogDatabase::open_in_memory().unwrap();
    let ids = (0..count).map(|n| db.insert_qso(&qso(n)).unwrap());
    let ids = ids.collect();
    (db, ids)
}

fn check(db: &LogDatabase) -> LogCheck {
    let journal = db.get_journal(LOG).unwrap().unwrap();
    db.check_journal(
        &journal,
        &crate::core::prefix::PrefixMatcher::empty(),
        &Progress::default(),
    )
    .unwrap()
    .unwrap()
}

fn fixes(check: &LogCheck, fault: Fault) -> Vec<Fix> {
    let mut repairs = Repairs::default();
    repairs.add(fault, false);
    let rows = check
        .group(fault)
        .iter()
        .map(|f| &check.rows[f.row as usize]);
    rows.map(|row| Fix {
        id: row.id,
        seen: row.seen,
        repairs,
    })
    .collect()
}

fn repair(db: &LogDatabase, run: Option<i64>, fixes: &[Fix]) -> ChunkDone {
    db.repair_qsos(LOG, run, fixes, &OwnValues::default())
        .unwrap()
}

fn undo(db: &LogDatabase, run: &RepairRun) -> Vec<ChunkDone> {
    let actions = run.actions.iter().enumerate().rev();
    actions
        .map(|(n, action)| db.undo_repair(LOG, run.run, *action, n == 0).unwrap())
        .collect()
}

fn get(db: &LogDatabase, id: i64) -> QsoRecord {
    db.get_qso_by_id(id).unwrap().unwrap()
}

fn all(db: &LogDatabase, ids: &[i64]) -> Vec<QsoRecord> {
    ids.iter().map(|id| get(db, *id)).collect()
}

/// Niezmiennik 3: naprawa zmienia tylko to, co operator widział i zaznaczył.
#[test]
fn v160_5b_a_repair_changes_only_what_was_seen_and_ticked() {
    let (db, ids) = log(5);
    let before = all(&db, &ids);
    let fixes = fixes(&check(&db), Fault::InventedOtherBand);
    assert_eq!(fixes.len(), 5);
    let ticked: Vec<Fix> = fixes.into_iter().filter(|fix| fix.id != ids[0]).collect();
    // Po podglądzie: jedno poprawione, jedno usunięte.
    let mut edited = before[1].clone();
    edited.rst_sent = "559".into();
    db.update_qso(ids[1], &edited).unwrap();
    db.delete_qso(ids[2]).unwrap();
    let done = repair(&db, None, &ticked);
    assert_eq!(done.changed, 2);
    let mut skipped: Vec<_> = done.skipped.iter().map(|s| (s.id, s.reason)).collect();
    skipped.sort_by_key(|(id, _)| *id);
    let expected = [(ids[1], SkipReason::Changed), (ids[2], SkipReason::Missing)];
    assert_eq!(skipped, expected);
    assert_eq!(get(&db, ids[0]), before[0], "not ticked");
    assert_eq!(get(&db, ids[1]).freq, Some(14.025));
    for n in [3, 4] {
        let after = get(&db, ids[n]);
        assert_eq!(after.freq, None);
        let same = QsoRecord {
            freq: before[n].freq,
            ..after
        };
        assert_eq!(same, before[n], "only the frequency");
    }
}

/// Częstotliwość należy do tożsamości: zderzenie z innym QSO nie przerywa naprawy.
#[test]
fn v160_5b_a_clash_with_another_qso_does_not_stop_a_repair() {
    let (db, ids) = log(3);
    let mut twin = qso(1);
    twin.freq = None;
    let twin_id = db.insert_qso(&twin).unwrap();
    let done = repair(&db, None, &fixes(&check(&db), Fault::InventedOtherBand));
    assert_eq!((done.changed, done.skipped.len()), (2, 1));
    assert_eq!(done.skipped[0].reason, SkipReason::SameQso);
    assert!(done.skipped[0].text.contains("SP1AAA"));
    assert_eq!(get(&db, ids[1]).freq, Some(14.025));
    assert_eq!(get(&db, twin_id).freq, None);
    let run = &db.repair_runs(LOG).unwrap()[0];
    assert_eq!(run.count, 2);
}

/// Niezmiennik 3: cała naprawa wraca także po ponownym uruchomieniu, a pole poprawione później
/// ręcznie zostaje.
#[test]
fn v160_5b_a_whole_repair_is_undone_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let (ids, before) = {
        let db = LogDatabase::open(&path).unwrap();
        let ids: Vec<i64> = (0..7).map(|n| db.insert_qso(&qso(n)).unwrap()).collect();
        let before = all(&db, &ids);
        let fixes = fixes(&check(&db), Fault::InventedOtherBand);
        let mut run = None;
        for chunk in fixes.chunks(3) {
            run = run.or(repair(&db, run, chunk).run);
            // Między porcjami zapisuje się nowe QSO.
            let mut new = qso(100 + chunk.len());
            new.time_on = format!("2359{:02}", db.history_seq().unwrap() % 60);
            db.insert_qso(&new).unwrap();
        }
        (ids, before)
    };
    let db = LogDatabase::open(&path).unwrap();
    let runs = db.repair_runs(LOG).unwrap();
    assert_eq!((runs.len(), runs[0].count, runs[0].whole), (1, 7, true));
    assert_eq!(runs[0].actions.len(), 3);
    let mut edited = get(&db, ids[0]);
    edited.freq = Some(7.012);
    edited.comment = Some("po naprawie".into());
    db.update_qso(ids[0], &edited).unwrap();
    let mut commented = get(&db, ids[1]);
    commented.comment = Some("po naprawie".into());
    db.update_qso(ids[1], &commented).unwrap();

    let done = undo(&db, &runs[0]);
    assert_eq!(done.iter().map(|d| d.changed).sum::<usize>(), 6);
    let skipped: Vec<i64> = done.iter().flat_map(|d| &d.skipped).map(|s| s.id).collect();
    assert_eq!(skipped, [ids[0]]);
    assert_eq!(get(&db, ids[0]), edited);
    let expected = QsoRecord {
        comment: Some("po naprawie".into()),
        ..before[1].clone()
    };
    assert_eq!(get(&db, ids[1]), expected);
    assert_eq!(all(&db, &ids[2..]), before[2..]);
    assert_eq!(db.repair_runs(LOG).unwrap(), []);
}

/// Przerwane cofanie można dokończyć; ponowne przejście tych samych porcji niczego nie psuje.
#[test]
fn v160_5b_an_interrupted_undo_can_be_finished() {
    let (db, ids) = log(4);
    let before = all(&db, &ids);
    let fixes = fixes(&check(&db), Fault::InventedOtherBand);
    let run = repair(&db, None, &fixes[..2]).run;
    repair(&db, run, &fixes[2..]);
    let first = db.repair_runs(LOG).unwrap().remove(0);
    db.undo_repair(LOG, first.run, first.actions[1], false)
        .unwrap();
    let half = db.repair_runs(LOG).unwrap().remove(0);
    assert!(half.half_undone && half.whole);
    let done = undo(&db, &half);
    assert_eq!(done.iter().map(|d| d.changed).sum::<usize>(), 2);
    assert_eq!(all(&db, &ids), before);
    assert_eq!(db.repair_runs(LOG).unwrap(), []);

    // Cofnięcie, które nie ma już czego zmienić, też jest zapisane w historii.
    let fixes = self::fixes(&check(&db), Fault::InventedOtherBand);
    repair(&db, None, &fixes);
    for (id, before) in ids.iter().zip(&before) {
        db.update_qso(*id, before).unwrap();
    }
    let run = db.repair_runs(LOG).unwrap().remove(0);
    assert_eq!(undo(&db, &run)[0].changed, 0);
    assert_eq!(db.repair_runs(LOG).unwrap(), []);
}

/// Gdy historia straciła początek naprawy, nie da się jej cofnąć tylko w części.
#[test]
fn v160_5b_a_repair_without_its_beginning_is_not_whole() {
    let (db, _) = log(4);
    let fixes = fixes(&check(&db), Fault::InventedOtherBand);
    let run = repair(&db, None, &fixes[..2]).run;
    repair(&db, run, &fixes[2..]);
    db.prune_history(2, i64::MAX / 4, std::time::Duration::from_secs(5))
        .unwrap();
    let runs = db.repair_runs(LOG).unwrap();
    assert_eq!((runs.len(), runs[0].whole), (1, false));
}

/// Naprawa niczego nie wysyła: wysłane QSO jest „zmienione po wysłaniu”, a odrzucone dalej czeka
/// na operatora.
#[test]
fn v160_5b_a_repair_sends_nothing() {
    const NOW: u64 = 1_798_200_000;
    for target in UploadTarget::ALL {
        let (db, ids) = log(2);
        for id in &ids {
            db.enqueue_upload(*id, target, Enqueue::Now).unwrap();
        }
        let attempt = db
            .take_upload_attempt(target, 2, NOW, &|qsos| qsos.len().to_string())
            .unwrap()
            .unwrap();
        let outcomes = [
            (ids[0], SendOutcome::Accepted),
            (ids[1], SendOutcome::Rejected("bad".into())),
        ];
        db.finish_upload_attempt(&attempt.plan_id, &outcomes, NOW)
            .unwrap();
        let waiting = |db: &LogDatabase| {
            db.take_upload_attempt(target, 9, NOW + 90_000, &|q| q.len().to_string())
                .unwrap()
        };
        let done = repair(&db, None, &fixes(&check(&db), Fault::InventedOtherBand));
        assert_eq!(done.changed, 2, "{target:?}");
        assert!(
            changed_after_upload(&get(&db, ids[0]), target),
            "{target:?}"
        );
        assert!(waiting(&db).is_none(), "{target:?}");
        let summary = db.upload_queue_summary().unwrap();
        assert_eq!(summary[target.as_str()].rejected, 1, "{target:?}");
        let run = db.repair_runs(LOG).unwrap().remove(0);
        undo(&db, &run);
        assert!(waiting(&db).is_none(), "{target:?}");
        assert_ne!(upload_status(&get(&db, ids[1]), target), Some("Y"));
    }
}

/// Stos `Ctrl+Z` wie, że ostatnim działaniem była naprawa.
#[test]
fn v160_5b_the_undo_stack_knows_the_last_repair() {
    let (db, ids) = log(3);
    let mut edited = get(&db, ids[0]);
    edited.comment = Some("x".into());
    db.with_origin(ChangeOrigin::Edit, |db| db.update_qso(ids[0], &edited))
        .unwrap();
    assert!(!db.history_stack(LOG).unwrap().repair_is_last());
    repair(&db, None, &fixes(&check(&db), Fault::InventedOtherBand));
    let stack = db.history_stack(LOG).unwrap();
    assert!(stack.repair_is_last());
    assert_eq!(stack.undo.len(), 1);
    let run = db.repair_runs(LOG).unwrap().remove(0);
    undo(&db, &run);
    assert!(!db.history_stack(LOG).unwrap().repair_is_last());
}

/// Oznaczenia wysyłki trzech serwisów są tylko w polach dodatkowych, a ostrzeżenie „już wysłane”
/// ma je widzieć tak samo jak kolumny.
#[test]
fn v160_7b_the_check_counts_qsos_sent_to_every_service() {
    for target in [
        UploadTarget::Cloudlog,
        UploadTarget::HamQth,
        UploadTarget::HrdLog,
        UploadTarget::Lotw,
    ] {
        let (db, ids) = log(2);
        db.write_upload_status(target, &ids[..1], "Y", None)
            .unwrap();
        let check = check(&db);
        let sent = |id: i64| check.rows.iter().find(|row| row.id == id).unwrap().sent;
        assert_eq!(
            ids.iter().map(|id| sent(*id)).collect::<Vec<_>>(),
            [true, false],
            "{target:?}"
        );
    }
}
