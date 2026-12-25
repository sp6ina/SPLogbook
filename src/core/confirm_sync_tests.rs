// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn key() -> MarkerKey {
    MarkerKey {
        service: ConfirmService::Lotw,
        journal: "DEFAULT".into(),
        login: "SP6INA".into(),
        own_call: "SP6INA".into(),
        query: String::new(),
    }
}

fn state(marker: Option<&str>) -> FetchState {
    FetchState {
        key: key(),
        marker: marker.map(str::to_string),
        witness: Witness {
            history_seq: 7,
            history_at: 100,
            confirmed: 3,
        },
        fetched_at: 1_000,
        last_new: 3,
        pending: Vec::new(),
        overflow: false,
        other_calls: BTreeMap::new(),
    }
}

const GOOD: DatabaseCheck = DatabaseCheck {
    history_holds: true,
    confirmed: 3,
    other_call_used: false,
};

fn waiting(call: &str, band: &str, reason: PendingReason) -> Pending {
    Pending {
        confirmation: RemoteConfirmation {
            callsign: call.into(),
            band: band.into(),
            mode: "CW".into(),
            qso_date: "20261225".into(),
            time_on: Some("1200".into()),
            ..RemoteConfirmation::default()
        },
        reason,
        near: None,
    }
}

/// Znacznik działa tylko dla tego samego pytania do tej samej bazy; reszta to pełny pobór.
#[test]
fn v160_4b_a_marker_is_used_only_for_the_same_question_and_database() {
    let marker = "2026-12-24 10:11:12";
    let known = [state(Some(marker))];
    let since = |key: &MarkerKey, check, asked| choose_since(&known, key, check, asked);
    let full = Since::Everything;
    assert_eq!(
        since(&key(), Some(GOOD), false),
        Since::Marker(marker.into())
    );
    assert_eq!(since(&key(), Some(GOOD), true), full(FullReason::Asked));
    assert_eq!(
        choose_since(&[], &key(), None, false),
        full(FullReason::First)
    );
    for change in [
        |key: &mut MarkerKey| key.login = "SP9XX".into(),
        |key: &mut MarkerKey| key.own_call = "SN6A".into(),
    ] {
        let mut other = key();
        change(&mut other);
        assert_eq!(since(&other, None, false), full(FullReason::OtherLogin));
    }
    let mut detail = key();
    detail.query = "detail".into();
    assert_eq!(since(&detail, None, false), full(FullReason::OtherQuery));
    let mut journal = key();
    journal.journal = "OTHER".into();
    assert_eq!(since(&journal, None, false), full(FullReason::First));

    // Baza starsza niż znacznik albo z mniejszą liczbą potwierdzonych.
    for check in [
        None,
        Some(DatabaseCheck {
            history_holds: false,
            ..GOOD
        }),
        Some(DatabaseCheck {
            confirmed: 2,
            ..GOOD
        }),
    ] {
        assert_eq!(
            since(&key(), check, false),
            full(FullReason::OtherDatabase),
            "{check:?}"
        );
    }
    let new_call = DatabaseCheck {
        other_call_used: true,
        ..GOOD
    };
    assert_eq!(
        since(&key(), Some(new_call), false),
        full(FullReason::NewOwnCall)
    );
    let mut overflowed = state(Some(marker));
    overflowed.overflow = true;
    assert_eq!(
        choose_since(&[overflowed], &key(), Some(GOOD), false),
        full(FullReason::Overflow)
    );
    assert_eq!(
        choose_since(&[state(None)], &key(), Some(GOOD), false),
        full(FullReason::NoMarker)
    );
}

#[test]
fn v160_4b_the_marker_file_survives_a_restart_and_damage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("confirmations.json");
    let store = ConfirmStore::load(&path);
    assert_eq!(store.of_journal("DEFAULT").len(), 0);
    let mut saved = state(Some("2026-12-24"));
    saved.pending = vec![waiting("K1AA", "20m", PendingReason::NoQso)];
    store.put(saved.clone()).unwrap();
    saved.marker = Some("2026-12-25".into());
    store.put(saved.clone()).unwrap();
    let read = ConfirmStore::load(&path);
    assert_eq!(read.of_journal("DEFAULT"), [saved.clone()]);
    assert_eq!(read.of_journal("OTHER").len(), 0);

    // Stare dopasowanie nie nadpisuje listy z nowszego poboru.
    read.update_pending(&key(), 999, Vec::new()).unwrap();
    assert_eq!(read.get(&key()).unwrap().pending.len(), 1);
    read.update_pending(&key(), 1_000, Vec::new()).unwrap();
    assert_eq!(read.get(&key()).unwrap().pending.len(), 0);

    std::fs::write(&path, b"{\"fetches\": [").unwrap();
    let damaged = ConfirmStore::load(&path);
    assert_eq!(damaged.of_journal("DEFAULT").len(), 0);
    assert_eq!(
        std::fs::read(path.with_extension("json.damaged")).unwrap(),
        b"{\"fetches\": [",
        "the damaged file is kept"
    );
    damaged.put(saved.clone()).unwrap();
    assert_eq!(ConfirmStore::load(&path).of_journal("DEFAULT"), [saved]);
}

/// Nieudany zapis pliku zostawia poprzedni znacznik także w pamięci.
#[test]
fn v160_4b_a_failed_write_keeps_the_previous_marker() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("data");
    std::fs::create_dir(&folder).unwrap();
    let store = ConfirmStore::load(&folder.join("confirmations.json"));
    store.put(state(Some("2026-12-24"))).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, b"a file in place of the folder").unwrap();
    assert!(store.put(state(Some("2026-12-25"))).is_err());
    let kept = store.get(&key()).unwrap();
    assert_eq!(kept.marker.as_deref(), Some("2026-12-24"));
}

#[test]
fn v160_4b_the_daily_download_runs_once_a_day() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("confirmations.json");
    let store = ConfirmStore::load(&path);
    let claim = |store: &ConfirmStore, journal, now| {
        store
            .claim_daily(ConfirmService::Lotw, journal, now)
            .unwrap()
    };
    let now = 1_798_200_000;
    assert!(claim(&store, "DEFAULT", now));
    assert!(!claim(&store, "DEFAULT", now + 1));
    assert!(claim(&store, "OTHER", now + 1));
    let restarted = ConfirmStore::load(&path);
    assert!(!claim(&restarted, "DEFAULT", now + DAY_SECS - 1));
    assert!(
        restarted
            .claim_daily(ConfirmService::Eqsl, "DEFAULT", now)
            .unwrap()
    );
    assert!(claim(&restarted, "DEFAULT", now + DAY_SECS));
    // Zegar cofnięty o rok.
    assert!(claim(&restarted, "DEFAULT", now - 365 * DAY_SECS));
}

#[test]
fn v160_4b_the_waiting_list_has_a_limit_and_no_duplicates() {
    let mut list = vec![waiting("K1AA", "20m", PendingReason::NoQso)];
    let again = waiting("k1aa ", "20M", PendingReason::OtherTime);
    assert!(!merge_pending(&mut list, vec![again.clone()]));
    assert_eq!(list, [again], "the newer report wins");
    let many = (0..MAX_PENDING)
        .map(|n| waiting(&format!("K{n}"), "20m", PendingReason::NoQso))
        .collect();
    assert!(merge_pending(&mut list, many));
    assert_eq!(list.len(), MAX_PENDING);

    let mut calls = BTreeMap::new();
    let new = (0..300).map(|n| (format!("SP{n:03}"), 2)).collect();
    merge_other_calls(&mut calls, new);
    assert_eq!(calls.values().sum::<usize>(), 600, "nothing is lost");
    assert!(calls.len() <= MAX_OTHER_CALLS + 1);
}
