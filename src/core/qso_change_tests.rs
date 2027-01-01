// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn qso() -> QsoRecord {
    QsoRecord {
        id: Some(7),
        callsign: "SP6ABC".to_string(),
        band: "20m".to_string(),
        mode: "CW".to_string(),
        qso_date: "20261224".to_string(),
        time_on: "120000".to_string(),
        freq: Some(14.025),
        journal_id: Some("DX".to_string()),
        extra_fields: vec![
            ("APP_X".to_string(), "1".to_string()),
            ("NOTES".to_string(), "antena".to_string()),
        ],
        ..QsoRecord::default()
    }
}

fn names(changes: &[FieldChange]) -> Vec<&str> {
    changes.iter().map(|change| change.field.as_str()).collect()
}

#[test]
fn a_difference_lists_only_changed_fields() {
    let before = qso();
    assert_eq!(diff(&before, &before), []);
    let mut after = before.clone();
    after.id = Some(9);
    after.journal_id = None;
    assert_eq!(diff(&before, &after), [], "id and the log are not the QSO");
    after.comment = Some("5W".to_string());
    after.band = "40m".to_string();
    after.extra_fields = vec![
        ("NOTES".to_string(), "drut".to_string()),
        ("RIG_INFO".to_string(), "K3".to_string()),
    ];
    let changes = diff(&before, &after);
    assert_eq!(
        names(&changes),
        ["band", "+APP_X", "+NOTES", "+RIG_INFO", "comment"]
    );
    assert_eq!(changes[1].after, Value::Null, "a removed extra field");
}

/// Zmiana, która przyszła z zewnątrz w innym polu, zostaje.
#[test]
fn a_merge_keeps_fields_changed_by_others() {
    let base = qso();
    let mut mine = base.clone();
    mine.band = "40m".to_string();
    mine.extra_fields.clear();
    let mut current = base.clone();
    current.lotw_qsl_rcvd = "Y".to_string();
    current.lotw_qslrdate = Some("20261225".to_string());
    let merged = merge(&current, &diff(&base, &mine), OnConflict::Ask).unwrap();
    assert_eq!((merged.applied, merged.conflicts.len()), (3, 0));
    let mut expected = current.clone();
    expected.band = "40m".to_string();
    expected.extra_fields.clear();
    assert_eq!(merged.record, expected);
}

#[test]
fn the_same_field_changed_twice_is_a_conflict() {
    let base = qso();
    let mut mine = base.clone();
    mine.name = Some("Jan".to_string());
    mine.band = "40m".to_string();
    let mut current = base.clone();
    current.name = Some("Adam".to_string());
    let changes = diff(&base, &mine);
    let asked = merge(&current, &changes, OnConflict::Ask).unwrap();
    let [conflict] = &asked.conflicts[..] else {
        panic!("{:?}", asked.conflicts)
    };
    let texts = [&conflict.base, &conflict.wanted, &conflict.current].map(value_text);
    assert_eq!(texts, ["", "Jan", "Adam"]);
    let mine_wins = merge(&current, &changes, OnConflict::Overwrite).unwrap();
    assert_eq!(mine_wins.record, mine);
    let theirs = merge(&current, &changes, OnConflict::Keep).unwrap();
    assert_eq!(theirs.record.name.as_deref(), Some("Adam"));
    assert_eq!(theirs.record.band, "40m");

    // Ta sama wartość wpisana dwa razy nie jest sporem.
    current.name = Some("Jan".to_string());
    let agreed = merge(&current, &changes, OnConflict::Ask).unwrap();
    assert_eq!((agreed.applied, agreed.conflicts.len()), (1, 0));
}

#[test]
fn reversed_changes_restore_the_record() {
    let before = qso();
    let mut after = before.clone();
    after.callsign = "SP6XYZ".to_string();
    after.freq = None;
    after.tx_id = Some(1);
    after.extra_fields.push(("Z".to_string(), "z".to_string()));
    let back: Vec<_> = diff(&before, &after)
        .iter()
        .map(FieldChange::reversed)
        .collect();
    let merged = merge(&after, &back, OnConflict::Ask).unwrap();
    assert_eq!((merged.record, merged.conflicts), (before, vec![]));
}

/// Częstotliwości wracają z migawki JSON bit w bit.
#[test]
fn frequencies_survive_the_snapshot_exactly() {
    let mut khz = 135_700_u64;
    while khz < 1_300_000_000 {
        let mut record = qso();
        record.freq = Some(khz as f64 / 1_000_000.0);
        record.freq_rx = Some((khz + 1) as f64 / 1_000_000.0);
        let json = serde_json::to_string(&record).unwrap();
        assert_eq!(from_snapshot(&json).unwrap(), record, "{khz}");
        khz += khz / 97 + 13;
    }
    let mut odd = qso();
    odd.freq = Some(14.074_000_123_456_7);
    let back = from_snapshot(&serde_json::to_string(&odd).unwrap()).unwrap();
    assert!((back.freq.unwrap() - odd.freq.unwrap()).abs() < 1e-12);
    assert_eq!(diff(&odd, &back), []);
}

/// Każda kolumna potwierdzeń istnieje w rekordzie.
#[test]
fn confirmation_fields_are_real_fields() {
    let filled = QsoRecord {
        qsl_sent_date: Some("20260101".to_string()),
        qsl_rcvd_date: Some("20260101".to_string()),
        lotw_qslrdate: Some("20260101".to_string()),
        lotw_qslsdate: Some("20260101".to_string()),
        eqsl_qslrdate: Some("20260101".to_string()),
        eqsl_qslsdate: Some("20260101".to_string()),
        clublog_upload_status: Some("Y".to_string()),
        qrzcom_upload_status: Some("Y".to_string()),
        extra_fields: CONFIRMATION_FIELDS
            .iter()
            .filter(|name| name.starts_with("DCL_"))
            .map(|name| ((*name).to_string(), "Y".to_string()))
            .collect(),
        ..QsoRecord::default()
    };
    let map = fields(&filled);
    for name in CONFIRMATION_FIELDS {
        let extra = format!("{EXTRA_PREFIX}{name}");
        assert!(map.contains_key(name) || map.contains_key(&extra), "{name}");
    }
}
