// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Przełączanie dzienników nie może kasować ani mieszać danych stacji.

use splogbook::core::database::{Journal, LogDatabase};
use splogbook::core::prefix::PrefixMatcher;
use splogbook::core::scp::ScpEngine;
use splogbook::core::station::AppConfig;
use splogbook::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
use std::sync::{Arc, Mutex};

/// Przełączenie dziennika zapisuje ustawienia, więc plik jest w katalogu tymczasowym.
fn test_app() -> (SpLogApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.station.operator = "Mariusz".to_string();
    config.station.gridsquare = "JO80".to_string();
    config.station.pga_gmina = Some("WR01".to_string());
    let init = AppInit {
        config,
        config_file_path: dir.path().join("config.json"),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        prefix_matcher: Arc::new(PrefixMatcher::empty()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    };
    (SpLogApp::for_tests(init, deps), dir)
}

fn create(app: &SpLogApp, id: &str, call: &str, grid: &str) -> Journal {
    let journal = Journal {
        id: id.to_string(),
        name: id.to_string(),
        station_callsign: call.to_string(),
        my_gridsquare: grid.to_string(),
        is_default: false,
        ..Journal::default()
    };
    let stored = journal.clone();
    app.services
        .db
        .write_blocking(move |db| db.create_journal(&stored))
        .unwrap();
    journal
}

/// Aktywacja tak jak w oknie dzienników: najpierw znacznik w bazie, potem przełączenie
/// z kopią dziennika z listy.
fn activate(app: &mut SpLogApp, journal: &Journal) {
    let id = journal.id.clone();
    app.services
        .db
        .write_blocking(move |db| Ok(db.set_active_journal(&id)))
        .unwrap()
        .unwrap();
    app.switch_active_journal(journal.clone());
}

fn station(app: &SpLogApp) -> (&str, &str, &str, Option<&str>) {
    let s = &app.config.station;
    (
        &s.callsign,
        &s.operator,
        &s.gridsquare,
        s.pga_gmina.as_deref(),
    )
}

const HOME: (&str, &str, &str, Option<&str>) = ("SP6INA", "Mariusz", "JO80", Some("WR01"));

#[test]
fn returning_to_default_restores_the_station() {
    let (mut app, _dir) = test_app();
    let default = app.active_journal.clone();
    assert_eq!(default.station_callsign, "", "DEFAULT powstaje pusty");
    let club = create(&app, "KLUB", "SP6KLB", "JO81");

    activate(&mut app, &club);
    assert_eq!(station(&app), ("SP6KLB", "", "JO81", None));

    // Kopia `default` pochodzi sprzed zapisu danych stacji.
    activate(&mut app, &default);
    assert_eq!(station(&app), HOME);
}

#[test]
fn journal_without_station_data_keeps_the_current_station() {
    let (mut app, _dir) = test_app();
    let contest = create(&app, "CQWW", "", "");
    activate(&mut app, &contest);
    assert_eq!(station(&app), HOME);
}

#[test]
fn partial_journal_of_the_same_call_fills_only_its_own_fields() {
    let (mut app, _dir) = test_app();
    let portable = create(&app, "PORTABLE", "SP6INA", "JO90");
    activate(&mut app, &portable);
    assert_eq!(station(&app), ("SP6INA", "Mariusz", "JO90", Some("WR01")));
}

#[test]
fn switching_leaves_exactly_one_active_journal() {
    let (mut app, _dir) = test_app();
    let default = app.active_journal.clone();
    let club = create(&app, "KLUB", "SP6KLB", "JO81");
    activate(&mut app, &club);
    activate(&mut app, &default);
    activate(&mut app, &club);

    let journals = app
        .services
        .db
        .read_blocking(LogDatabase::get_all_journals)
        .unwrap();
    let active: Vec<_> = journals.iter().filter(|j| j.is_default).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, "KLUB");
    assert_eq!(active[0].station_callsign, "SP6KLB");
}

#[test]
fn unconfigured_station_does_not_erase_the_journal() {
    let (mut app, _dir) = test_app();
    let club = create(&app, "KLUB", "SP6KLB", "JO81");
    let other = create(&app, "INNY", "SP6XYZ", "JO70");
    activate(&mut app, &club);
    app.config.station.callsign.clear();
    activate(&mut app, &other);
    activate(&mut app, &club);
    assert_eq!(app.config.station.callsign, "SP6KLB");
    assert_eq!(app.config.station.gridsquare, "JO81");
}

/// Zmiana danych stacji w trakcie pracy z dziennikiem zapisuje się w nim przy opuszczaniu,
/// a nazwa i opis dziennika zostają bez zmian.
#[test]
fn station_changes_are_stored_in_the_journal_being_left() {
    let (mut app, _dir) = test_app();
    let default = app.active_journal.clone();
    let club = create(&app, "KLUB", "SP6KLB", "JO81");
    activate(&mut app, &club);
    app.config.station.operator = "Anna".to_string();
    app.config.station.gridsquare = "JO91".to_string();

    activate(&mut app, &default);
    assert_eq!(station(&app), HOME);
    let stored = app
        .services
        .db
        .read_blocking(|db| db.get_journal("KLUB"))
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored.operator.as_str(), stored.my_gridsquare.as_str()),
        ("Anna", "JO91")
    );
    assert_eq!((stored.name.as_str(), stored.is_default), ("KLUB", false));

    // Lista w oknie pochodzi sprzed zapisu.
    activate(&mut app, &club);
    assert_eq!(station(&app), ("SP6KLB", "Anna", "JO91", None));
}
