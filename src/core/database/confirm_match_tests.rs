// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::database::history::ChangeOutcome;
use std::sync::{Arc, Mutex};

const LOG: &str = "DEFAULT";

fn handle(dir: &std::path::Path) -> DbHandle {
    let db = LogDatabase::open(dir.join("log.db")).unwrap();
    DbHandle::new(Arc::new(Mutex::new(db)))
}

fn qso(call: &str, band: &str, mode: &str, date: &str, time: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, band, mode);
    qso.qso_date = date.into();
    qso.time_on = time.into();
    qso.journal_id = Some(LOG.into());
    qso
}

fn add(db: &DbHandle, qso: QsoRecord) -> i64 {
    db.write_blocking(move |db| db.insert_qso(&qso)).unwrap()
}

fn read(db: &DbHandle, id: i64) -> QsoRecord {
    let found = db.read_blocking(move |db| db.get_qso_by_id(id)).unwrap();
    found.unwrap()
}

/// Potwierdzenie tego QSO w raporcie.
fn confirm(call: &str, band: &str, mode: &str, date: &str, time: &str) -> RemoteConfirmation {
    RemoteConfirmation {
        callsign: call.into(),
        band: band.into(),
        mode: mode.into(),
        qso_date: date.into(),
        time_on: Some(time.into()),
        rdate: Some("20261224".into()),
        ..RemoteConfirmation::default()
    }
}

fn scope(service: ConfirmService) -> ConfirmScope {
    ConfirmScope {
        service,
        journal: LOG.into(),
        journal_call: "SP6INA".into(),
    }
}

fn apply(db: &DbHandle, service: ConfirmService, items: Vec<RemoteConfirmation>) -> Applied {
    apply_confirmations(db, &scope(service), items, &|| false)
        .unwrap()
        .unwrap()
}

/// Zysk: kraj, kraj na nowym paśmie, strefa; drugie potwierdzenie tego samego kraju nic nie daje.
#[test]
fn v160_4b_the_result_says_what_a_confirmation_gives() {
    let dir = tempfile::tempdir().unwrap();
    let db = handle(dir.path());
    let mut spain = qso("EA1AA", "20m", "CW", "20261201", "1200");
    (spain.dxcc, spain.cqz) = (Some(281), Some(14));
    let mut old = spain.clone();
    old.callsign = "EA9OLD".into();
    old.qsl_rcvd = "Y".into();
    let mut spain_40 = spain.clone();
    spain_40.callsign = "EA2BB".into();
    spain_40.band = "40m".into();
    let mut japan = qso("JA1AA", "20m", "FT8", "20261202", "0800");
    (japan.dxcc, japan.cqz) = (Some(339), Some(25));
    let mut japan_2 = japan.clone();
    japan_2.callsign = "JA2BB".into();
    for qso in [spain, old, spain_40, japan, japan_2] {
        add(&db, qso);
    }
    let report = vec![
        confirm("EA1AA", "20m", "CW", "20261201", "1200"),
        confirm("EA2BB", "40m", "CW", "20261201", "1200"),
        confirm("JA1AA", "20m", "FT8", "20261202", "0800"),
        confirm("JA2BB", "20m", "FT8", "20261202", "0800"),
    ];
    let lotw = apply(&db, ConfirmService::Lotw, report.clone());
    let gains: Vec<_> = lotw.new.iter().map(|item| item.gains.clone()).collect();
    assert_eq!(
        gains,
        [
            vec![],
            vec![Gain::CountryOnBand(281, "40m".into())],
            vec![Gain::Country(339), Gain::Zone(25)],
            vec![],
        ],
        "the paper card already confirmed Spain on 20 m and zone 14"
    );
    let again = apply(&db, ConfirmService::Lotw, report.clone());
    assert_eq!((again.new.len(), again.known), (0, 4));
    // eQSL nie liczy się do DXCC i WAZ.
    let eqsl = apply(&db, ConfirmService::Eqsl, report);
    assert_eq!(eqsl.new.len(), 4);
    assert!(eqsl.new.iter().all(|item| item.gains.is_empty()));
}

#[test]
fn v160_4b_a_confirmation_without_a_qso_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let db = handle(dir.path());
    let id = add(&db, qso("K1AA", "20m", "CW", "20261201", "1200"));
    add(&db, qso("K2BB", "20m", "CW", "20261201", "1000"));
    add(&db, qso("K2BB", "20m", "CW", "20261201", "1500"));
    let mut no_time = confirm("K2BB", "20m", "CW", "20261201", "");
    no_time.time_on = None;
    let cases = [
        (
            confirm("K1AA", "20m", "CW", "20261201", "1300"),
            PendingReason::OtherTime,
        ),
        (
            confirm("K1AA", "20m", "CW", "20261202", "1200"),
            PendingReason::OtherTime,
        ),
        (
            confirm("K1AA", "40m", "CW", "20261201", "1205"),
            PendingReason::OtherBand,
        ),
        (
            confirm("K1AA", "20m", "SSB", "20261201", "1205"),
            PendingReason::OtherMode,
        ),
        (
            confirm("K1AA", "40m", "SSB", "20261201", "1205"),
            PendingReason::NoQso,
        ),
        (
            confirm("K1AA", "20m", "CW", "20261205", "1200"),
            PendingReason::NoQso,
        ),
        (
            confirm("K9ZZ", "20m", "CW", "20261201", "1200"),
            PendingReason::NoQso,
        ),
        (no_time, PendingReason::Ambiguous),
    ];
    let report = cases.iter().map(|(item, _)| item.clone()).collect();
    let applied = apply(&db, ConfirmService::Lotw, report);
    assert_eq!(applied.new.len(), 0);
    let reasons: Vec<_> = applied.pending.iter().map(|item| item.reason).collect();
    let expected: Vec<_> = cases.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, expected);
    for item in &applied.pending[..4] {
        assert_eq!(item.near.as_ref().unwrap().qso_id, id);
    }
    // Program sam nie zmienia QSO.
    let kept = read(&db, id);
    assert_eq!(kept.lotw_qsl_rcvd, "N");
    assert_eq!((kept.band.as_str(), kept.mode.as_str()), ("20m", "CW"));
}

/// Jedno konto, kilka znaków: potwierdzenie innego znaku nie trafia do tego dziennika.
#[test]
fn v160_4b_a_confirmation_for_another_own_callsign_stays_out() {
    let dir = tempfile::tempdir().unwrap();
    let db = handle(dir.path());
    let plain = add(&db, qso("K1AA", "20m", "CW", "20261201", "1200"));
    let mut portable = qso("K1AA", "40m", "CW", "20261201", "1200");
    portable.station_callsign = Some("SP6INA/P".into());
    let portable = add(&db, portable);
    let own = |band: &str, call: &str| RemoteConfirmation {
        own_call: Some(call.into()),
        ..confirm("K1AA", band, "CW", "20261201", "1200")
    };
    let applied = apply(
        &db,
        ConfirmService::Lotw,
        vec![
            own("20m", "SN6A"),
            own("20m", "SP6INA/P"),
            own("40m", "SP6INA"),
        ],
    );
    assert!(applied.new.is_empty(), "{applied:?}");
    assert_eq!(applied.other_calls, BTreeMap::from([("SN6A".into(), 1)]));
    assert_eq!(applied.pending.len(), 2, "known own callsigns wait");
    let applied = apply(
        &db,
        ConfirmService::Lotw,
        vec![own("20m", "sp6ina"), own("40m", "SP6INA/P")],
    );
    let ids: Vec<i64> = applied.new.iter().map(|item| item.qso_id).collect();
    assert_eq!(ids, [plain, portable]);
}

/// Serwis nigdy nie nadpisuje pól operatora: puste proponuje, różne pokazuje.
#[test]
fn v160_4b_service_data_fills_only_empty_fields() {
    let dir = tempfile::tempdir().unwrap();
    let db = handle(dir.path());
    let mut stored = qso("W1AA", "20m", "CW", "20261201", "1200");
    stored.gridsquare = Some("FN31PR".into());
    stored.state = Some("CT".into());
    let id = add(&db, stored);
    let mut item = confirm("W1AA", "20m", "CW", "20261201", "1200");
    item.credit = Some("DXCC:CARD".into());
    item.detail = [
        ("dxcc", "291"),
        ("cqz", "5"),
        ("gridsquare", "FN31"),
        ("state", "MA"),
        ("iota", "NA-046"),
    ]
    .map(|(field, value)| (field.to_string(), value.to_string()))
    .to_vec();
    let applied = apply(&db, ConfirmService::Lotw, vec![item]);
    assert_eq!(applied.new[0].credit.as_deref(), Some("DXCC:CARD"));
    let fields: Vec<_> = applied.fills.iter().map(|f| f.field.as_str()).collect();
    assert_eq!(fields, ["dxcc", "cqz", "iota"]);
    let [difference] = applied.differences.as_slice() else {
        panic!("{:?}", applied.differences);
    };
    assert_eq!(
        (difference.ours.as_str(), difference.theirs.as_str()),
        ("CT", "MA")
    );
    let before = read(&db, id);
    assert_eq!((before.dxcc, before.iota.as_deref()), (None, None));

    let changes = fill_changes(&applied.fills);
    let edit = |changes: Vec<RecordChange>| {
        db.write_blocking(move |db| {
            db.change_records(
                LOG,
                &changes,
                crate::core::qso_change::OnConflict::Ask,
                &|_, _| Ok(()),
            )
        })
        .unwrap()
    };
    let outcome = edit(changes.clone());
    assert!(matches!(outcome, ChangeOutcome::Done(_)), "{outcome:?}");
    let after = read(&db, id);
    assert_eq!((after.dxcc, after.cqz), (Some(291), Some(5)));
    assert_eq!(after.iota.as_deref(), Some("NA-046"));
    assert_eq!(after.state.as_deref(), Some("CT"));

    // Pole wypełnione w międzyczasie zatrzymuje zapis.
    db.write_blocking(move |db| {
        let mut other = db.get_qso_by_id(id)?.unwrap();
        other.dxcc = Some(1);
        db.update_qso(id, &other)
    })
    .unwrap();
    let outcome = edit(changes);
    assert!(
        matches!(outcome, ChangeOutcome::Conflicts(_)),
        "{outcome:?}"
    );
    assert_eq!(read(&db, id).dxcc, Some(1));
}

/// Ślad bazy: przywrócona kopia i podmieniona baza nie pasują, dalsza praca pasuje.
#[test]
fn v160_4b_the_witness_recognises_a_restored_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.db");
    let service = ConfirmService::Lotw;
    let db = handle(dir.path());
    let id = add(&db, qso("K1AA", "20m", "CW", "20261201", "1200"));
    let backup = dir.path().join("copy.db");
    let to = backup.clone();
    db.write_blocking(move |db| {
        db.conn
            .execute("VACUUM INTO ?1", [to.to_string_lossy().as_ref()])
    })
    .unwrap();
    apply(
        &db,
        service,
        vec![confirm("K1AA", "20m", "CW", "20261201", "1200")],
    );
    let witness = db
        .read_blocking(move |db| db.confirm_witness(LOG, service))
        .unwrap();
    assert_eq!(witness.confirmed, 1);
    let check = |db: &LogDatabase, calls: &[String]| {
        db.check_witness(LOG, service, &witness, calls).unwrap()
    };
    let good = |check: DatabaseCheck| check.history_holds && check.confirmed >= 1;
    add(&db, qso("K2BB", "20m", "CW", "20261202", "1200"));
    drop(db);
    let same = LogDatabase::open(&path).unwrap();
    assert!(good(check(&same, &[])));
    assert!(!check(&same, &["SN6A".into()]).other_call_used);
    let mut with_call = qso("K3CC", "20m", "CW", "20261203", "1200");
    with_call.station_callsign = Some("sn6a".into());
    same.insert_qso(&with_call).unwrap();
    assert!(check(&same, &["SN6A".into()]).other_call_used);

    let restored = LogDatabase::open(&backup).unwrap();
    assert!(!good(check(&restored, &[])));
    // Kopia, w której dalej pracowano: te same numery historii, inna treść.
    for n in 0..5 {
        let qso = qso(&format!("OK{n}A"), "20m", "CW", "20261204", "1200");
        restored.insert_qso(&qso).unwrap();
    }
    assert!(!good(check(&restored, &[])));
    let empty = LogDatabase::open_in_memory().unwrap();
    assert!(!good(check(&empty, &[])));

    // Usunięte potwierdzone QSO: dopisane ponownie nie dostałoby potwierdzenia z przyrostu.
    same.delete_records(LOG, &[id]).unwrap();
    assert!(!good(check(&same, &[])));
}

/// Przerwanie w środku nie cofa zapisanych potwierdzeń, a powtórka daje to samo co całość.
#[test]
fn v160_4b_a_stopped_import_can_be_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let db = handle(dir.path());
    let calls: Vec<String> = (0..250).map(|n| format!("K{n}AA")).collect();
    let qsos: Vec<QsoRecord> = calls
        .iter()
        .map(|call| qso(call, "20m", "CW", "20261201", "1200"))
        .collect();
    db.write_blocking(move |db| {
        for qso in &qsos {
            db.insert_qso(qso)?;
        }
        Ok(())
    })
    .unwrap();
    let report: Vec<_> = calls
        .iter()
        .map(|call| confirm(call, "20m", "CW", "20261201", "1200"))
        .collect();
    let asked = std::cell::Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 2
    };
    let scope = scope(ConfirmService::Lotw);
    let stopped = apply_confirmations(&db, &scope, report.clone(), &stop).unwrap();
    assert_eq!(stopped, None);
    let again = apply(&db, ConfirmService::Lotw, report);
    assert_eq!((again.known, again.new.len()), (200, 50));
}

/// Zero i pusty tekst to też puste pole, a nie zmiana zrobiona przez kogoś w międzyczasie.
#[test]
fn v160_7b_a_stored_zero_or_blank_is_filled_without_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let db = handle(dir.path());
    let mut stored = qso("W1AA", "20m", "CW", "20261201", "1200");
    stored.dxcc = Some(0);
    let id = add(&db, stored);
    db.write_blocking(move |db| {
        db.raw_conn().execute(
            "UPDATE qso_records SET dxcc = 0, gridsquare = '', state = ' ' WHERE id = ?1",
            [id],
        )
    })
    .unwrap();
    let mut item = confirm("W1AA", "20m", "CW", "20261201", "1200");
    item.detail = [("dxcc", "291"), ("gridsquare", "FN31"), ("state", "CT")]
        .map(|(field, value)| (field.to_string(), value.to_string()))
        .to_vec();
    let applied = apply(&db, ConfirmService::Lotw, vec![item]);
    assert_eq!(applied.fills.len(), 3);
    let changes = fill_changes(&applied.fills);
    let outcome = db
        .write_blocking(move |db| {
            db.change_records(
                LOG,
                &changes,
                crate::core::qso_change::OnConflict::Ask,
                &|_, _| Ok(()),
            )
        })
        .unwrap();
    assert!(matches!(outcome, ChangeOutcome::Done(_)), "{outcome:?}");
    let after = read(&db, id);
    assert_eq!(after.dxcc, Some(291));
    assert_eq!(after.gridsquare.as_deref(), Some("FN31"));
    assert_eq!(after.state.as_deref(), Some("CT"));
}
