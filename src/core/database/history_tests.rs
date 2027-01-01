// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Trwałe cofanie i historia zmian (`v1.6.0` #2, `2B`).

use super::*;
use crate::core::database::Journal;
use std::collections::BTreeMap;
use std::time::Duration;

const LOG: &str = "DEFAULT";

fn qso(call: &str, minute: usize) -> QsoRecord {
    QsoRecord {
        callsign: call.to_string(),
        band: "20m".to_string(),
        mode: "CW".to_string(),
        freq: Some(14.025),
        qso_date: "20261224".to_string(),
        time_on: format!("{:02}{:02}00", minute / 60 % 24, minute % 60),
        rst_sent: "599".to_string(),
        rst_rcvd: "579".to_string(),
        journal_id: Some(LOG.to_string()),
        extra_fields: vec![("NOTES".to_string(), format!("uwaga {call}"))],
        ..QsoRecord::default()
    }
}

/// Dziennik w pamięci z QSO od podanych stacji i ich `id`.
fn log(calls: &[&str]) -> (LogDatabase, Vec<i64>) {
    let db = LogDatabase::open_in_memory().unwrap();
    let ids = add(&db, calls);
    (db, ids)
}

fn add(db: &LogDatabase, calls: &[&str]) -> Vec<i64> {
    db.with_origin(ChangeOrigin::Form, |db| {
        let numbered = calls.iter().enumerate();
        numbered
            .map(|(n, call)| db.insert_qso(&qso(call, n)).unwrap())
            .collect()
    })
}

fn get(db: &LogDatabase, id: i64) -> QsoRecord {
    db.get_qso_by_id(id).unwrap().unwrap()
}

/// Zmiana zrobiona na rekordzie z chwili otwarcia edycji.
fn change(base: &QsoRecord, edit: impl FnOnce(&mut QsoRecord)) -> RecordChange {
    let mut edited = base.clone();
    edit(&mut edited);
    RecordChange {
        id: base.id.unwrap(),
        changes: diff(base, &edited),
    }
}

fn checked(_: &QsoRecord, qso: &mut QsoRecord) -> std::result::Result<(), QsoIssue> {
    qso.validate()
}

fn edit(db: &LogDatabase, changes: &[RecordChange], on: OnConflict) -> ChangeOutcome {
    db.with_origin(ChangeOrigin::Edit, |db| {
        db.change_records(LOG, changes, on, &checked).unwrap()
    })
}

fn done(outcome: ChangeOutcome) -> ActionDone {
    match outcome {
        ChangeOutcome::Done(done) => done,
        other => panic!("not done: {other:?}"),
    }
}

/// Ostatni wpis stosu wyliczonego z samej historii.
fn top(db: &LogDatabase, undo: bool) -> StackEntry {
    let stack = db.history_stack(LOG).unwrap();
    let entries = if undo { stack.undo } else { stack.redo };
    *entries.last().expect("an action to reverse")
}

fn reverse(db: &LogDatabase, undo: bool) -> ChangeOutcome {
    db.reverse_action(LOG, top(db, undo), undo, OnConflict::Ask)
        .unwrap()
}

fn confirm(db: &LogDatabase, id: i64) {
    db.with_origin(ChangeOrigin::Confirmation, |db| {
        let mut qso = get(db, id);
        qso.lotw_qsl_rcvd = "Y".to_string();
        db.update_qso(id, &qso).unwrap();
    });
}

fn add_journal(db: &LogDatabase, id: &str) {
    db.create_journal(&Journal {
        id: id.to_string(),
        name: id.to_string(),
        is_default: false,
        ..Journal::default()
    })
    .unwrap();
}

#[test]
fn v160_2b_every_origin_is_read_back_as_written() {
    let numbered = [
        ChangeOrigin::Version(7),
        ChangeOrigin::Undo(8),
        ChangeOrigin::Redo(9),
    ];
    for origin in ChangeOrigin::PLAIN.into_iter().chain(numbered) {
        assert_eq!(ChangeOrigin::parse(&origin.to_string()), origin);
    }
    for unknown in ["app", "", "undo", "undo:", "undo:x", "future", "future:1"] {
        assert_eq!(ChangeOrigin::parse(unknown), ChangeOrigin::Unknown);
    }
}

/// Potwierdzenie, które przyszło w trakcie edycji, zostaje; puste pola dodatkowe je usuwają.
#[test]
fn v160_2b_an_edit_writes_only_the_changed_fields() {
    let (db, ids) = log(&["SP6ABC"]);
    let base = get(&db, ids[0]);
    confirm(&db, ids[0]);
    let changes = change(&base, |qso| {
        qso.band = "40m".to_string();
        qso.freq = Some(7.01);
        qso.extra_fields.clear();
    });
    let outcome = done(edit(&db, &[changes], OnConflict::Ask));
    let stored = get(&db, ids[0]);
    assert_eq!((stored.band.as_str(), stored.freq), ("40m", Some(7.01)));
    assert_eq!(stored.lotw_qsl_rcvd, "Y");
    assert_eq!(stored.extra_fields, []);
    assert_eq!(outcome.changes[0].after(), Some(&stored));
    let rows = db.history_rows(0).unwrap();
    assert_eq!(rows.last().unwrap().6, "edit");
}

#[test]
fn v160_2b_the_same_field_changed_twice_needs_a_decision() {
    let (db, ids) = log(&["SP6ABC"]);
    let base = get(&db, ids[0]);
    let set = |name: &str, comment: &str| {
        change(&base, |qso| {
            qso.name = Some(name.to_string());
            qso.comment = Some(comment.to_string());
        })
    };
    done(edit(
        &db,
        &[change(&base, |q| q.name = Some("Jan".into()))],
        OnConflict::Ask,
    ));
    let before = (get(&db, ids[0]), db.history_len().unwrap());
    let ChangeOutcome::Conflicts(conflicts) = edit(&db, &[set("Ola", "5W")], OnConflict::Ask)
    else {
        panic!("a conflict");
    };
    assert_eq!(conflicts[0].callsign, "SP6ABC");
    assert_eq!(conflicts[0].fields.len(), 1);
    let field = &conflicts[0].fields[0];
    assert_eq!(field.field, "name");
    assert_eq!(field.wanted, "Ola");
    assert_eq!(field.current, "Jan");
    assert_eq!((get(&db, ids[0]), db.history_len().unwrap()), before);

    done(edit(&db, &[set("Ola", "5W")], OnConflict::Keep));
    let kept = get(&db, ids[0]);
    assert_eq!(
        (kept.name.as_deref(), kept.comment.as_deref()),
        (Some("Jan"), Some("5W"))
    );
    done(edit(&db, &[set("Ola", "10W")], OnConflict::Overwrite));
    let mine = get(&db, ids[0]);
    assert_eq!(
        (mine.name.as_deref(), mine.comment.as_deref()),
        (Some("Ola"), Some("10W"))
    );
}

/// Jeden zły rekord albo duplikat wycofuje całe działanie.
#[test]
fn v160_2b_many_records_change_together_or_not_at_all() {
    let (db, ids) = log(&["SP1AA", "SP2BB", "SP3CC"]);
    let all: Vec<QsoRecord> = ids.iter().map(|id| get(&db, *id)).collect();
    let rows = db.history_len().unwrap();
    let mut changes: Vec<RecordChange> = all
        .iter()
        .map(|qso| change(qso, |qso| qso.comment = Some("SOTA".to_string())))
        .collect();
    changes[2] = change(&all[2], |qso| qso.qso_date = "nie data".to_string());
    assert!(matches!(
        edit(&db, &changes, OnConflict::Ask),
        ChangeOutcome::Refused(Refusal::Invalid { .. })
    ));
    changes[2] = change(&all[2], |qso| {
        qso.callsign.clone_from(&all[0].callsign);
        qso.time_on.clone_from(&all[0].time_on);
    });
    assert_eq!(
        edit(&db, &changes, OnConflict::Ask),
        ChangeOutcome::Refused(Refusal::AlreadyInLog {
            callsign: "SP1AA".to_string()
        })
    );
    changes[2] = RecordChange {
        id: 999,
        changes: Vec::new(),
    };
    assert_eq!(
        edit(&db, &changes, OnConflict::Ask),
        ChangeOutcome::Refused(Refusal::Missing)
    );
    let now: Vec<QsoRecord> = ids.iter().map(|id| get(&db, *id)).collect();
    assert_eq!(now, all);
    assert_eq!(db.history_len().unwrap(), rows);
    let limit = BATCH_DELTA_LIMIT;
    changes.resize(limit + 1, changes[0].clone());
    assert_eq!(
        edit(&db, &changes, OnConflict::Ask),
        ChangeOutcome::Refused(Refusal::TooMany { limit })
    );
}

/// Cofnięcie i ponowienie po zamknięciu i otwarciu pliku; potwierdzenie z międzyczasu zostaje.
#[test]
fn v160_2b_undo_and_redo_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let (id, original) = {
        let db = LogDatabase::open(&path).unwrap();
        let id = add(&db, &["SP6ABC", "SP7XYZ"])[0];
        let original = get(&db, id);
        done(edit(
            &db,
            &[change(&original, |qso| qso.band = "40m".to_string())],
            OnConflict::Ask,
        ));
        confirm(&db, id);
        (id, original)
    };
    let mut expected = original;
    expected.lotw_qsl_rcvd = "Y".to_string();
    {
        let db = LogDatabase::open(&path).unwrap();
        let entry = top(&db, true);
        let summary = db.describe_action(entry, true).unwrap().unwrap();
        assert_eq!((summary.kind, summary.count), (ActionKind::Edit, 1));
        assert_eq!(summary.callsign, "SP6ABC");
        assert_eq!(summary.changes[0].after, "40m");
        let undone = done(reverse(&db, true));
        assert_eq!(undone.origin, ChangeOrigin::Undo(entry.target));
        assert_eq!(get(&db, id), expected);
        assert_eq!(db.history_stack(LOG).unwrap().undo, []);
    }
    let db = LogDatabase::open(&path).unwrap();
    let summary = db.describe_action(top(&db, false), false).unwrap().unwrap();
    assert_eq!(
        summary.changes[0].after, "40m",
        "redo shows the same change"
    );
    done(reverse(&db, false));
    expected.band = "40m".to_string();
    assert_eq!(get(&db, id), expected);
    // Nowe działanie kasuje możliwość ponowienia.
    done(reverse(&db, true));
    assert_eq!(db.history_stack(LOG).unwrap().redo.len(), 1);
    db.delete_records(LOG, &[id]).unwrap().unwrap();
    assert_eq!(db.history_stack(LOG).unwrap().redo, []);
}

#[test]
fn v160_2b_a_deleted_qso_returns_with_its_id_and_extra_fields() {
    let (db, ids) = log(&["SP1AA", "SP2BB", "SP3CC"]);
    let all: Vec<QsoRecord> = ids.iter().map(|id| get(&db, *id)).collect();
    let deleted = db.delete_records(LOG, &ids).unwrap().unwrap();
    assert_eq!(deleted.changes.len(), 3);
    let summary = db.describe_action(top(&db, true), true).unwrap().unwrap();
    assert_eq!((summary.kind, summary.count), (ActionKind::Delete, 3));
    done(reverse(&db, true));
    let back: Vec<QsoRecord> = ids.iter().map(|id| get(&db, *id)).collect();
    assert_eq!(back, all);
    done(reverse(&db, false));
    assert_eq!(db.count_all().unwrap(), 0);
}

/// Takie samo QSO wróciło już z importu albo nie ma dziennika: odmowa i żadnego zapisu.
#[test]
fn v160_2b_an_undo_never_creates_a_duplicate() {
    let (db, ids) = log(&["SP1AA", "SP2BB"]);
    let first = get(&db, ids[0]);
    db.delete_records(LOG, &ids).unwrap();
    db.with_origin(ChangeOrigin::Import, |db| {
        db.batch_insert_new_qsos(std::slice::from_ref(&first))
            .unwrap()
    });
    let rows = db.history_len().unwrap();
    assert_eq!(
        reverse(&db, true),
        ChangeOutcome::Refused(Refusal::AlreadyInLog {
            callsign: "SP1AA".to_string()
        })
    );
    assert_eq!(
        db.count_all().unwrap(),
        1,
        "SP2BB waits for the whole action"
    );
    assert_eq!(db.history_len().unwrap(), rows);
}

#[test]
fn v160_2b_an_undo_needs_the_log_of_the_qso() {
    let (db, _) = log(&[]);
    add_journal(&db, "DX");
    let mut foreign = qso("SP1AA", 1);
    foreign.journal_id = Some("DX".to_string());
    let id = db.insert_qso(&foreign).unwrap();
    db.delete_records("DX", &[id]).unwrap().unwrap();
    let entry = *db.history_stack("DX").unwrap().undo.last().unwrap();
    assert_eq!(db.history_stack(LOG).unwrap(), HistoryStack::default());
    db.delete_journal("DX").unwrap();
    assert_eq!(
        db.reverse_action("DX", entry, true, OnConflict::Ask)
            .unwrap(),
        ChangeOutcome::Refused(Refusal::NoJournal)
    );
    assert_eq!(db.count_all().unwrap(), 0);
}

/// Pole zmienione po edycji przez kogoś innego wymaga decyzji, zanim cofnięcie je nadpisze.
#[test]
fn v160_2b_an_undo_asks_before_overwriting_a_later_change() {
    let (db, ids) = log(&["SP6ABC"]);
    let base = get(&db, ids[0]);
    let mine = change(&base, |qso| {
        qso.name = Some("Jan".to_string());
        qso.comment = Some("5W".to_string());
    });
    done(edit(&db, &[mine], OnConflict::Ask));
    db.with_origin(ChangeOrigin::Lan, |db| {
        let mut qso = get(db, ids[0]);
        qso.name = Some("Ola".to_string());
        db.update_qso(ids[0], &qso).unwrap();
    });
    let entry = top(&db, true);
    let before = get(&db, ids[0]);
    let ChangeOutcome::Conflicts(conflicts) = reverse(&db, true) else {
        panic!("a conflict");
    };
    assert_eq!(conflicts[0].fields.len(), 1);
    assert_eq!(conflicts[0].fields[0].current, "Ola");
    assert_eq!(get(&db, ids[0]), before);
    let kept = db
        .reverse_action(LOG, entry, true, OnConflict::Keep)
        .unwrap();
    done(kept);
    let after = get(&db, ids[0]);
    assert_eq!((after.name.as_deref(), after.comment), (Some("Ola"), None));
    assert_eq!(db.history_stack(LOG).unwrap().undo, []);
}

/// Działania, których operator nie zrobił w oknach programu, nie trafiają na stos.
#[test]
fn v160_2b_only_actions_of_the_operator_can_be_undone() {
    let (db, ids) = log(&["SP1AA"]);
    for origin in ChangeOrigin::PLAIN
        .into_iter()
        .chain([ChangeOrigin::Unknown])
    {
        let before = db.history_stack(LOG).unwrap().undo.len();
        db.with_origin(origin, |db| {
            let mut qso = get(db, ids[0]);
            qso.comment = Some(format!("{origin}"));
            db.update_qso(ids[0], &qso).unwrap();
        });
        let added = db.history_stack(LOG).unwrap().undo.len() - before;
        let own = [
            ChangeOrigin::Edit,
            ChangeOrigin::BulkEdit,
            ChangeOrigin::Delete,
        ];
        assert_eq!(added == 1, own.contains(&origin), "{origin}");
    }
}

/// Przycinanie historii usuwa działania w całości, a niepełnego nie da się cofnąć w części.
#[test]
fn v160_2b_a_partly_pruned_action_is_never_undone() {
    let (db, ids) = log(&["SP1AA", "SP2BB", "SP3CC", "SP4DD"]);
    db.delete_records(LOG, &ids).unwrap().unwrap();
    let entry = top(&db, true);
    let (day, long) = (86_400, Duration::from_secs(5));
    // Granica wypada w środku usunięcia: zostaje ono całe.
    assert_eq!(db.prune_history(2, day, long).unwrap(), 4);
    assert_eq!(db.history_rows(0).unwrap().len(), 4);
    assert_eq!(db.prune_history(2, day, long).unwrap(), 0);
    // Historia przycięta w środku działania przez starszą wersję programu.
    db.raw_conn()
        .execute(
            "DELETE FROM qso_history WHERE seq = ?1",
            [entry.last.first_seq],
        )
        .unwrap();
    assert_eq!(db.history_stack(LOG).unwrap(), HistoryStack::default());
    assert_eq!(
        db.reverse_action(LOG, entry, true, OnConflict::Ask)
            .unwrap(),
        ChangeOutcome::Refused(Refusal::NoVersions)
    );
    assert_eq!(db.count_all().unwrap(), 0);
}

/// Usunięcie ponad limit nie ma wersji QSO: po ponownym uruchomieniu nie udaje, że da się cofnąć.
#[test]
fn v160_2b_a_large_delete_needs_the_copy_of_the_program() {
    let (db, _) = log(&[]);
    let many: Vec<QsoRecord> = (0..=BATCH_DELTA_LIMIT)
        .map(|n| QsoRecord {
            qso_date: format!("202612{:02}", 1 + n / 1440),
            ..qso("SP1AA", n)
        })
        .collect();
    db.batch_insert_qsos(&many).unwrap();
    let all = db.get_all_qsos_for_journal_with_extras(LOG).unwrap();
    let ids: Vec<i64> = all.iter().filter_map(|qso| qso.id).collect();
    let deleted = db.delete_records(LOG, &ids).unwrap().unwrap();
    assert!(!deleted.detailed);
    let entry = top(&db, true);
    assert_eq!(
        reverse(&db, true),
        ChangeOutcome::Refused(Refusal::NoVersions)
    );
    let back = db.undo_large_delete(LOG, entry.target, all.clone(), false);
    let (outcome, back) = back.unwrap();
    done(outcome);
    assert_eq!(back, ids);
    assert_eq!(db.get_all_qsos_for_journal_with_extras(LOG).unwrap(), all);
    let (outcome, gone) = db.repeat_large_delete(LOG, entry.target, &ids).unwrap();
    done(outcome);
    assert_eq!(gone, all);
    assert_eq!(db.count_all().unwrap(), 0);
}

/// Usunięte QSO da się znaleźć i przywrócić, a przywrócenie jest działaniem do cofnięcia.
#[test]
fn v160_2b_a_version_from_the_history_can_be_restored() {
    let (db, ids) = log(&["SP6ABC", "SP7XYZ"]);
    let base = get(&db, ids[0]);
    done(edit(
        &db,
        &[change(&base, |qso| qso.name = Some("Jan".to_string()))],
        OnConflict::Ask,
    ));
    confirm(&db, ids[0]);
    let edited = db.history_rows(0).unwrap()[2].0;
    done(db.restore_version(LOG, edited, false).unwrap());
    let mut expected = base.clone();
    expected.lotw_qsl_rcvd = "Y".to_string();
    assert_eq!(get(&db, ids[0]), expected, "confirmations stay");
    done(reverse(&db, true));
    assert_eq!(get(&db, ids[0]).name.as_deref(), Some("Jan"));

    db.delete_records(LOG, &[ids[0]]).unwrap();
    let filter = HistoryFilter {
        journal_id: LOG.to_string(),
        qso_id: None,
        call: "sp6abc".to_string(),
    };
    let page = db.history_page(&filter, i64::MAX, 1).unwrap();
    let row = &page.actions[0].rows[0];
    assert_eq!((row.op, row.qso_id), (HistoryOp::Deleted, ids[0]));
    done(db.restore_version(LOG, row.seq, false).unwrap());
    assert_eq!(get(&db, ids[0]).name.as_deref(), Some("Jan"));
    done(reverse(&db, true));
    assert!(db.get_qso_by_id(ids[0]).unwrap().is_none());
}

#[test]
fn v160_2b_the_history_is_read_in_pages() {
    let (db, ids) = log(&["SP1AA", "SP2BB", "SP3CC"]);
    let base = get(&db, ids[1]);
    done(edit(
        &db,
        &[change(&base, |qso| qso.band = "40m".to_string())],
        OnConflict::Ask,
    ));
    db.delete_records(LOG, &ids).unwrap();
    let mut filter = HistoryFilter {
        journal_id: LOG.to_string(),
        ..HistoryFilter::default()
    };
    let first = db.history_page(&filter, i64::MAX, 2).unwrap();
    let origins: Vec<_> = first.actions.iter().map(|action| action.origin).collect();
    assert_eq!(origins, [ChangeOrigin::Delete, ChangeOrigin::Edit]);
    assert_eq!(first.actions[0].total, 3);
    assert_eq!(first.actions[1].rows[0].changes()[0].after, "40m");
    let older = db
        .history_page(&filter, first.older_from.unwrap(), 9)
        .unwrap();
    assert_eq!(older.actions.len(), 3);
    assert_eq!(older.older_from, None);
    filter.qso_id = Some(ids[1]);
    let one = db.history_page(&filter, i64::MAX, 9).unwrap();
    assert_eq!(one.actions.len(), 3, "added, edited, deleted");
}

/// Stały generator: te same działania przy każdym uruchomieniu.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }
}

type State = BTreeMap<i64, QsoRecord>;

/// Zmiana z zewnątrz (potwierdzenie, wysyłka, LAN, import) zapisana też we wszystkich stanach
/// wzorca, bo cofanie i ponawianie nie może jej ruszyć.
fn change_from_outside(db: &LogDatabase, random: &mut Random, step: usize, states: &mut [State]) {
    let present = db.get_all_qsos_for_journal_with_extras(LOG).unwrap();
    if random.below(4) == 0 {
        let new = db.with_origin(ChangeOrigin::Import, |db| {
            db.insert_qso(&qso(&format!("DL{}IM", step % 10), 100 + step))
                .unwrap()
        });
        let stored = get(db, new);
        for state in states {
            state.insert(new, stored.clone());
        }
        return;
    }
    let Some(target) = present.get(random.below(present.len().max(1))) else {
        return;
    };
    let id = target.id.unwrap();
    let kind = random.below(3);
    let apply = |qso: &mut QsoRecord| match kind {
        0 => qso.lotw_qsl_rcvd = "Y".to_string(),
        1 => qso.eqsl_qsl_sent = "Y".to_string(),
        _ => qso.qth = Some(format!("QTH {step}")),
    };
    let origin = [
        ChangeOrigin::Confirmation,
        ChangeOrigin::Api,
        ChangeOrigin::Lan,
    ][kind];
    db.with_origin(origin, |db| {
        let mut qso = target.clone();
        apply(&mut qso);
        db.update_qso(id, &qso).unwrap();
    });
    for state in states {
        if let Some(qso) = state.get_mut(&id) {
            apply(qso);
        }
    }
}

/// Losowe edycje, zmiany zbiorcze i usunięcia przeplatane zmianami z zewnątrz: cofnięcie
/// wszystkich daje stan początkowy ze zmianami z zewnątrz, a ponowienie końcowy, też gdy stos
/// co krok jest liczony od nowa z historii. Znacznik „zmienione po wysłaniu” (`4B`) nie jest
/// zmianą operatora ani częścią historii: cofnięcie po wysłaniu też zmienia wysłane QSO.
#[test]
fn v160_2b_undoing_everything_returns_to_the_start() {
    let mut asked = 0;
    for seed in 1..=12 {
        let mut random = Random(seed);
        let calls: Vec<String> = (0..12).map(|n| format!("SP{}AB{n}", n % 10)).collect();
        let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
        let (db, ids) = log(&calls);
        let content = || -> State {
            let all = db.get_all_qsos_for_journal_with_extras(LOG).unwrap();
            all.into_iter()
                .map(|mut qso| {
                    qso.extra_fields
                        .retain(|(name, _)| name != "APP_SPLOGBOOK_EQSL_CHANGED");
                    (qso.id.unwrap(), qso)
                })
                .collect()
        };
        let mut states = vec![content()];
        let mut noted = HistoryStack::default();
        for step in 0..25_usize {
            if random.below(2) == 0 {
                change_from_outside(&db, &mut random, step, &mut states);
            }
            let first = random.below(ids.len());
            let count = 1 + random.below(3);
            let some: Vec<i64> = ids
                .iter()
                .cycle()
                .skip(first)
                .take(count)
                .copied()
                .collect();
            let present: Vec<QsoRecord> = some
                .iter()
                .filter_map(|id| db.get_qso_by_id(*id).unwrap())
                .collect();
            let outcome = if random.below(5) == 0 {
                db.delete_records(LOG, &some).unwrap()
            } else {
                let kind = random.below(4);
                let changes: Vec<RecordChange> = present
                    .iter()
                    .map(|qso| {
                        change(qso, |qso| match kind {
                            0 => qso.comment = Some(format!("krok {step}")),
                            1 => qso.freq = Some(14.0 + step as f64 / 1000.0),
                            2 => qso.extra_fields.clear(),
                            _ => qso.extra_fields.push(("RIG".into(), step.to_string())),
                        })
                    })
                    .collect();
                match edit(&db, &changes, OnConflict::Ask) {
                    ChangeOutcome::Done(done) => Some(done),
                    ChangeOutcome::Unchanged => None,
                    other => panic!("seed {seed}, step {step}: {other:?}"),
                }
            };
            if let Some(done) = outcome {
                noted.note(done.origin, done.span, done.detailed);
                states.push(content());
            }
            assert_eq!(content(), *states.last().unwrap(), "seed {seed}");
            assert_eq!(db.history_stack(LOG).unwrap(), noted, "seed {seed}");
        }
        for at in (0..states.len() - 1).rev() {
            done(reverse(&db, true));
            assert_eq!(content(), states[at], "undo, seed {seed}");
            change_from_outside(&db, &mut random, 40 + at, &mut states);
        }
        assert_eq!(db.history_stack(LOG).unwrap().undo, []);
        for at in 1..states.len() {
            // Ponowne usunięcie QSO zmienionego z zewnątrz najpierw pyta i niczego nie rusza.
            if let ChangeOutcome::Conflicts(conflicts) = reverse(&db, false) {
                assert_eq!(content(), states[at - 1], "asked, seed {seed}");
                for conflict in &conflicts {
                    let fields: Vec<&str> =
                        conflict.fields.iter().map(|f| f.field.as_str()).collect();
                    assert_eq!(fields, ["qth"], "seed {seed}");
                    assert!(!states[at].contains_key(&conflict.id), "seed {seed}");
                }
                asked += conflicts.len();
                let last = top(&db, false);
                done(
                    db.reverse_action(LOG, last, false, OnConflict::Overwrite)
                        .unwrap(),
                );
            }
            assert_eq!(content(), states[at], "redo, seed {seed}");
            change_from_outside(&db, &mut random, 80 + at, &mut states);
        }
    }
    assert!(asked > 0, "the seeds cover a deletion of a changed QSO");
}

/// Każde działanie ma własny numer, także gdy dziennik mają otwarty dwa połączenia: inaczej
/// jedno cofnięcie objęłoby działania obu.
#[test]
fn v160_7b_two_connections_never_share_an_action_number() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let first = LogDatabase::open(&path).unwrap();
    let ids = add(&first, &["SP1AA", "SP2BB"]);
    let second = LogDatabase::open(&path).unwrap();
    for (db, id, name) in [
        (&second, ids[0], "Jan"),
        (&first, ids[1], "Ewa"),
        (&second, ids[0], "Jan 2"),
    ] {
        let base = get(db, id);
        done(edit(
            db,
            &[change(&base, |qso| qso.name = Some(name.to_string()))],
            OnConflict::Ask,
        ));
    }
    let stack = first.history_stack(LOG).unwrap();
    assert_eq!(stack.undo.len(), 3, "{:?}", stack.undo);
    done(reverse(&first, true));
    assert_eq!(get(&first, ids[0]).name.as_deref(), Some("Jan"));
    assert_eq!(get(&first, ids[1]).name.as_deref(), Some("Ewa"));
}

const ACTION_LOG: &str = "SPLOGBOOK_TEST_ACTION_LOG";
const ACTIONS: usize = 60;

/// Drugi proces testu poniżej; uruchomiony samodzielnie nie robi nic.
#[test]
fn v160_7b_writer_process() {
    let Some(path) = std::env::var_os(ACTION_LOG) else {
        return;
    };
    let db = LogDatabase::open(std::path::PathBuf::from(path)).unwrap();
    let process = std::process::id();
    db.insert_qso(&qso(&format!("SP1P{process}"), 0)).unwrap();
    // Dalej dopiero, gdy pisze też drugi proces.
    let begun = std::time::Instant::now();
    while db.count_all().unwrap() < 2 {
        assert!(begun.elapsed() < std::time::Duration::from_secs(30));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    for n in 1..ACTIONS {
        db.insert_qso(&qso(&format!("SP1P{process}"), n)).unwrap();
    }
}

#[test]
fn v160_7b_two_processes_never_share_an_action_number() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    drop(LogDatabase::open(&path).unwrap());
    let start = || {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "core::database::history::tests::v160_7b_writer_process",
            ])
            .env(ACTION_LOG, &path)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let children = [start(), start()];
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let db = LogDatabase::open(&path).unwrap();
    let (rows, actions): (usize, usize) = db
        .conn
        .query_row(
            "SELECT COUNT(*), COUNT(DISTINCT action_id) FROM qso_history",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)? as usize,
                    row.get::<_, i64>(1)? as usize,
                ))
            },
        )
        .unwrap();
    assert_eq!((rows, actions), (2 * ACTIONS, 2 * ACTIONS));
}

/// Nowy dziennik o kodzie usuniętego nie dziedziczy jego działań: cofnięcie nie wpisze do niego
/// QSO, którego nigdy w nim nie było.
#[test]
fn v160_7b_a_new_journal_has_no_history_of_the_former_one() {
    let (db, _) = log(&[]);
    add_journal(&db, "DX");
    let mut gone = qso("SP1AA", 1);
    gone.journal_id = Some("DX".to_string());
    let mut kept = qso("SP2BB", 2);
    kept.journal_id = Some("DX".to_string());
    let ids = [&gone, &kept].map(|qso| db.insert_qso(qso).unwrap());
    db.delete_records("DX", &ids[..1]).unwrap().unwrap();
    db.delete_journal("DX").unwrap();
    add_journal(&db, "DX");
    assert_eq!(db.history_stack("DX").unwrap(), HistoryStack::default());
    let page = |qso_id| {
        let filter = HistoryFilter {
            journal_id: "DX".to_string(),
            qso_id,
            ..HistoryFilter::default()
        };
        db.history_page(&filter, i64::MAX, 50).unwrap().actions
    };
    assert_eq!(page(None).len(), 0);
    assert_eq!(
        page(Some(ids[1])).len(),
        2,
        "the moved QSO keeps its history: the entry and the move"
    );
}

/// `RD-2-LOW-10`: potwierdzenie z DCL zostaje, gdy operator przywraca starszą wersję QSO.
#[test]
fn v160_7c_an_older_version_keeps_the_dcl_confirmation() {
    let (db, ids) = log(&["DL1ABC"]);
    let base = get(&db, ids[0]);
    done(edit(
        &db,
        &[change(&base, |qso| qso.name = Some("Jan".to_string()))],
        OnConflict::Ask,
    ));
    db.with_origin(ChangeOrigin::Confirmation, |db| {
        let mut qso = get(db, ids[0]);
        for (field, value) in [("DCL_QSL_RCVD", "Y"), ("DCL_QSLRDATE", "20261225")] {
            qso.extra_fields
                .push((field.to_string(), value.to_string()));
        }
        db.update_qso(ids[0], &qso).unwrap();
    });
    let edited = db.history_rows(0).unwrap()[1].0;
    done(db.restore_version(LOG, edited, false).unwrap());
    let restored = get(&db, ids[0]);
    assert_eq!(restored.name, base.name);
    for (field, value) in [("DCL_QSL_RCVD", "Y"), ("DCL_QSLRDATE", "20261225")] {
        let kept = restored.extra_fields.iter().find(|(name, _)| name == field);
        assert_eq!(kept.map(|(_, v)| v.as_str()), Some(value), "{field}");
    }
}

/// `RD-6-LOW-01`: cofnięte usunięcie przywraca też miejsce w kolejce wysyłki, także po dwóch
/// kolejnych usunięciach. Próba przerwana usunięciem czeka na decyzję operatora.
#[test]
fn v160_7c_an_undone_removal_is_queued_again() {
    use crate::core::database::upload_queue::Enqueue;
    use crate::core::upload_plan::UploadTarget;
    let (db, ids) = log(&["SP1AA", "SP2BB"]);
    let queue = |db: &LogDatabase| -> Vec<(i64, String, Option<String>)> {
        db.conn
            .prepare(
                "SELECT qso_id, service, last_error FROM upload_queue ORDER BY qso_id, service",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    for id in &ids {
        for target in [UploadTarget::HamQth, UploadTarget::ClubLog] {
            assert!(db.enqueue_upload(*id, target, Enqueue::Now).unwrap());
        }
    }
    let before = queue(&db);
    assert_eq!(before.len(), 4);
    for _ in 0..2 {
        db.delete_records(LOG, &ids).unwrap();
        assert_eq!(queue(&db).len(), 0);
        done(reverse(&db, true));
        assert_eq!(queue(&db), before);
    }
    db.conn
        .execute(
            "UPDATE upload_queue SET last_error = '{\"state\":\"sending\"}' WHERE qso_id = ?1",
            [ids[0]],
        )
        .unwrap();
    db.delete_records(LOG, &ids[..1]).unwrap();
    done(reverse(&db, true));
    let after = queue(&db);
    assert_eq!(after.len(), 4);
    for (id, service, note) in after.iter().filter(|(id, ..)| *id == ids[0]) {
        let note = note.as_deref().unwrap_or_default();
        assert!(note.contains("unknown"), "{id} {service}: {note}");
    }
}
