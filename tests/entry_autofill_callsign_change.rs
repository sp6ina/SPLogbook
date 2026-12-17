// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dane uzupełnione dla jednej stacji nie mogą trafić do QSO z inną.

use splogbook::core::database::LogDatabase;
use splogbook::core::ingest::QsoOrigin;
use splogbook::core::prefix::PrefixMatcher;
use splogbook::core::qso::QsoRecord;
use splogbook::core::scp::ScpEngine;
use splogbook::core::station::AppConfig;
use splogbook::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
use std::sync::{Arc, Mutex};

/// Aplikacja z jednym QSO w dzienniku: DL1AB, Hans, Berlin, JO62.
fn app_with_dl1ab() -> SpLogApp {
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: std::path::PathBuf::from("config.json"),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        prefix_matcher: Arc::new(PrefixMatcher::empty()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut qso = QsoRecord::new("DL1AB", "20m", "CW");
    qso.journal_id = Some(app.active_journal.id.clone());
    qso.name = Some("Hans".to_string());
    qso.qth = Some("Berlin".to_string());
    qso.gridsquare = Some("JO62".to_string());
    let stored = app.services.ingestor.ingest(qso, QsoOrigin::Form).unwrap();
    app.apply_stored_qso(&stored.qso);
    // Poprzednie łączności czyta `LogIndex`, budowany w tle jak przy starcie programu.
    app.rebuild_awards_full();
    assert!(app.settle_log(std::time::Duration::from_secs(30)));
    app
}

fn set_call(app: &mut SpLogApp, call: &str) {
    app.entry.callsign = call.to_string();
    app.on_callsign_changed();
}

#[test]
fn typing_past_a_known_call_drops_its_data() {
    let mut app = app_with_dl1ab();
    set_call(&mut app, "DL1AB");
    assert_eq!(app.entry.name, "Hans");
    assert_eq!(app.entry.grid, "JO62");

    set_call(&mut app, "DL1ABC");
    let qso = app.draft_qso_from_entry();
    assert_eq!((qso.name, qso.qth, qso.gridsquare), (None, None, None));

    set_call(&mut app, "DL1AB");
    assert_eq!(app.entry.name, "Hans", "dane wracają dla właściwego znaku");
}

#[test]
fn clearing_the_call_drops_autofilled_data() {
    let mut app = app_with_dl1ab();
    set_call(&mut app, "DL1AB");
    set_call(&mut app, "");
    assert_eq!((app.entry.name.as_str(), app.entry.grid.as_str()), ("", ""));
}

#[test]
fn moving_to_another_spot_drops_the_previous_station() {
    let mut app = app_with_dl1ab();
    set_call(&mut app, "DL1AB");
    set_call(&mut app, "JA1XYZ");
    assert_eq!(app.draft_qso_from_entry().name, None);
}

#[test]
fn operator_input_survives_a_callsign_change() {
    let mut app = app_with_dl1ab();
    app.entry.qth = "Potsdam".to_string();
    set_call(&mut app, "DL1AB");
    app.entry.name = "Johann".to_string();

    set_call(&mut app, "DL1ABC");
    assert_eq!(app.entry.name, "Johann");
    assert_eq!(app.entry.qth, "Potsdam");
    assert_eq!(app.entry.grid, "", "lokator pochodził z dziennika");
}

#[test]
fn repeated_event_for_the_same_call_keeps_the_data() {
    let mut app = app_with_dl1ab();
    set_call(&mut app, "DL1AB");
    set_call(&mut app, "dl1ab ");
    assert_eq!(app.entry.name, "Hans");
    assert_eq!(app.entry.grid, "JO62");
}
