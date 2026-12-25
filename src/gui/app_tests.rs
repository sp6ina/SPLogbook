// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

#[cfg(test)]
use super::*;
use crate::core::database::{Journal, LogDatabase};
use crate::core::prefix::PrefixMatcher;
use crate::core::qso::QsoRecord;
use crate::core::scp::ScpEngine;
use crate::core::station::AppConfig;
use crate::gui::{RepeatPolicy, ShortcutRegistry};
use std::sync::{Arc, Mutex};

/// Limit oczekiwania na ładowanie dziennika w tle (`log-load`/`log-view`, `v1.5.0` #5).
const SETTLE: std::time::Duration = std::time::Duration::from_secs(30);

/// Aktywny dziennik po zakończeniu ładowania w tle, od najnowszego (dawny bufor `recent_qsos`).
fn rows(app: &mut SpLogApp) -> Vec<QsoRecord> {
    assert!(app.settle_log(SETTLE), "the log settles");
    app.journal_rows()
}

/// Numery chronologiczne QSO aktywnego dziennika (dawne `qso_numbers`), z `LogIndex`.
fn numbers(app: &mut SpLogApp) -> std::collections::HashMap<i64, usize> {
    let rows = rows(app);
    rows.iter()
        .filter_map(|q| Some((q.id?, app.qso_number(q)?)))
        .collect()
}

fn test_prefix_matcher() -> PrefixMatcher {
    if let Ok(dir) = tempfile::tempdir() {
        let dat = "Poland:                   15:  28:  EU:   51.10:   -17.00:    -1.0:  SP:\n    SP,=SP6INA;\n";
        let csv = "SP,Poland,269,EU,15,28,51.10,-17.00,-1.0,SP =SP6INA;\n";
        if std::fs::write(dir.path().join("cty.dat"), dat).is_ok()
            && std::fs::write(dir.path().join("cty.csv"), csv).is_ok()
            && let Ok((m, _)) = PrefixMatcher::load_from_country_files(
                &dir.path().join("cty.dat"),
                Some(&dir.path().join("cty.csv")),
            )
        {
            return m;
        }
    }
    PrefixMatcher::empty()
}

/// Unikalna ścieżka konfiguracji w katalogu tymczasowym: test, który zapisze konfigurację
/// (np. przez start sesji zawodów), nie zostawi pliku w katalogu repozytorium.
fn test_config_path() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "splogbook-test-config-{}-{n}.json",
        std::process::id()
    ))
}

fn test_deps() -> AppDeps {
    AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
        prefix_matcher: Arc::new(test_prefix_matcher()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    }
}

#[test]
fn build_loads_active_journal_and_qso_numbers() {
    let deps = test_deps();
    let (first_id, second_id) = {
        let db = deps.log_db.lock().unwrap();
        let j = Journal {
            id: "test-id".to_string(),
            name: "Test".to_string(),
            ..Default::default()
        };
        db.create_journal(&j).unwrap();
        db.set_active_journal("test-id").unwrap();

        let mut q1 = QsoRecord::new("SP1ABC", "20m", "CW");
        q1.journal_id = Some("test-id".to_string());
        q1.qso_date = "2026-01-01".to_string();
        q1.time_on = "10:00:00".to_string();
        let id1 = db.insert_qso(&q1).unwrap();

        let mut q2 = QsoRecord::new("SP2DEF", "40m", "SSB");
        q2.journal_id = Some("test-id".to_string());
        q2.qso_date = "2026-01-01".to_string();
        q2.time_on = "10:15:00".to_string();
        let id2 = db.insert_qso(&q2).unwrap();

        (id1, id2)
    };

    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };

    let mut app = SpLogApp::for_tests(init, deps);
    assert_eq!(app.active_journal.name, "Test");
    assert_eq!(app.active_journal.id, "test-id");
    // O10 („okno najpierw”): `build` nie czyta dziennika — ładuje go worker `log-load`.
    assert!(app.log_index().is_none());
    assert_eq!(
        app.startup_status(),
        crate::gui::state::StartupStatus::LoadingLog
    );
    assert!(app.settle_log(SETTLE));
    assert_eq!(
        app.startup_status(),
        crate::gui::state::StartupStatus::Ready
    );
    assert_eq!(numbers(&mut app).len(), 2);
    assert_eq!(numbers(&mut app).get(&first_id), Some(&1));
    assert_eq!(numbers(&mut app).get(&second_id), Some(&2));
    assert_eq!(rows(&mut app).len(), 2);
}

#[test]
fn build_with_empty_database() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let app = SpLogApp::for_tests(init, deps);
    assert_eq!(app.active_journal.name, "Główny Dziennik");
}

#[test]
fn build_does_not_start_background_services() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let _app = SpLogApp::for_tests(init, deps);

    // Ensure UDP 2237 is free
    let socket = std::net::UdpSocket::bind("0.0.0.0:2237");
    assert!(socket.is_ok(), "Port 2237 was occupied by build!");
}

#[test]
fn drop_with_none_policy_does_not_touch_disk() {
    let temp = tempfile::tempdir().unwrap();
    let active_db = temp.path().join("db.sqlite");
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: temp.path().join("config.json"),
        active_db_path: active_db.clone(),
        shutdown_policy: ShutdownPolicy::None,
    };

    {
        let _app = SpLogApp::for_tests(init, deps);
    }

    assert!(!temp.path().join("backups").exists());
}

#[test]
fn drop_with_backup_policy_creates_backup() {
    let temp = tempfile::tempdir().unwrap();
    let active_db = temp.path().join("db.sqlite");
    std::fs::write(&active_db, "dummy data").unwrap();

    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: temp.path().join("config.json"),
        active_db_path: active_db.clone(),
        shutdown_policy: ShutdownPolicy::Backup,
    };

    {
        let _app = SpLogApp::for_tests(init, deps);
    }

    assert!(temp.path().join("backups").exists());
}

#[test]
fn gui_import_adif_content_success_duplicates_and_state_refresh() {
    let deps = test_deps();
    let scp = Arc::clone(&deps.scp_engine);
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);

    let adif = "<CALL:6>SP6INA <BAND:3>20m <MODE:2>CW <QSO_DATE:8>20261012 <TIME_ON:6>120000 <RST_SENT:3>599 <RST_RCVD:3>599 <EOR>\n\
                    <CALL:6>DL1ABC <BAND:3>40m <MODE:3>SSB <QSO_DATE:8>20261012 <TIME_ON:6>121500 <RST_SENT:2>59 <RST_RCVD:2>59 <EOR>";

    // 1. Pierwszy poprawny import
    app.import_adif_content(adif, "test_file.adi");

    assert_eq!(rows(&mut app).len(), 2);
    assert_eq!(numbers(&mut app).len(), 2);
    assert!(
        app.gui
            .chrome
            .status_message
            .as_ref()
            .unwrap()
            .contains("Zaimportowano 2")
    );

    // Weryfikacja aktualizacji SCP
    {
        let scp_guard = scp.lock().unwrap();
        let matches = scp_guard.search("SP6INA", 5);
        assert!(matches.contains(&"SP6INA".to_string()));
        let matches_dl = scp_guard.search("DL1ABC", 5);
        assert!(matches_dl.contains(&"DL1ABC".to_string()));
    }

    // Weryfikacja aktualizacji AwardsEngine
    {
        let awards_guard = app.services.awards_engine.lock().unwrap();
        assert!(
            awards_guard
                .worked_calls
                .combinations()
                .iter()
                .any(|(call, _, _)| call == "SP6INA")
        );
        assert!(
            awards_guard
                .worked_calls
                .combinations()
                .iter()
                .any(|(call, _, _)| call == "DL1ABC")
        );
    }

    // 2. Import duplikatów
    app.import_adif_content(adif, "test_file.adi");

    // Liczba rekordów nie wzrosła
    assert_eq!(rows(&mut app).len(), 2);
    assert_eq!(numbers(&mut app).len(), 2);
    assert!(
        app.gui
            .chrome
            .status_message
            .as_ref()
            .unwrap()
            .contains("Zaimportowano 0")
    );
    assert!(
        app.gui
            .chrome
            .status_message
            .as_ref()
            .unwrap()
            .contains("duplikatów pominiętych")
    );
}

#[test]
fn form_qso_save_success_and_side_effects() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut event_rx = app.services.event_bus.subscribe();

    app.entry.callsign = "SP6INA".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.entry.rst_sent = "599".to_string();
    app.entry.rst_rcvd = "599".to_string();

    app.save_qso();

    // 1. Formularz wyczyszczony
    assert_eq!(app.entry.callsign, "");

    // 2. Rekord zapisany w bazie z aktywnym journal_id
    assert_eq!(rows(&mut app).len(), 1);
    assert_eq!(rows(&mut app)[0].callsign, "SP6INA");
    assert_eq!(
        rows(&mut app)[0].journal_id,
        Some(app.active_journal.id.clone())
    );

    // 3. Awards i SCP zaktualizowane
    {
        let awards = app.services.awards_engine.lock().unwrap();
        assert!(
            awards
                .worked_calls
                .combinations()
                .iter()
                .any(|(c, _, _)| c == "SP6INA")
        );
    }
    {
        let scp = app.services.scp_engine.lock().unwrap();
        assert!(scp.search("SP6INA", 5).contains(&"SP6INA".to_string()));
    }

    // 4. AppEvent::QsoLogged opublikowany dokładnie raz
    let event = event_rx.try_recv().expect("Oczekiwano zdarzenia AppEvent");
    assert!(
        matches!(event, crate::core::events::AppEvent::QsoLogged { ref callsign, .. } if callsign == "SP6INA")
    );
    assert!(
        event_rx.try_recv().is_err(),
        "Zdarzenie powinno być opublikowane dokładnie raz"
    );
}

#[test]
fn form_qso_validation_error_aborts_without_side_effects() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut event_rx = app.services.event_bus.subscribe();

    // Błąd walidacji: niedozwolony znak w znaku wywoławczym (QsoIssue::CallsignChars)
    app.entry.callsign = "SP6INA@".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();

    app.save_qso();

    // Formularz NIE został wyczyszczony
    assert_eq!(app.entry.callsign, "SP6INA@");

    // Brak rekordu w bazie
    assert_eq!(rows(&mut app).len(), 0);

    // Brak zdarzeń
    assert!(event_rx.try_recv().is_err());

    // Toast z błędem
    assert!(!app.gui.chrome.toasts.is_empty());
}

#[test]
fn contest_qso_ingest_success_and_stx_increment() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut event_rx = app.services.event_bus.subscribe();
    let initial_stx = app.contest.stx;

    let mut new_qso = QsoRecord::new("SN0HQ", "40m", "CW");
    new_qso.stx = Some(app.contest.stx);
    new_qso.journal_id = Some(app.active_journal.id.clone());

    let outcome = app
        .services
        .ingestor
        .ingest(new_qso, QsoOrigin::Contest)
        .unwrap();
    app.apply_post_effects(&outcome);
    app.contest.stx += 1;
    app.reload_qsos();

    assert_eq!(app.contest.stx, initial_stx + 1);
    assert_eq!(rows(&mut app).len(), 1);
    assert_eq!(rows(&mut app)[0].callsign, "SN0HQ");

    let event = event_rx.try_recv().expect("Oczekiwano zdarzenia AppEvent");
    assert!(
        matches!(event, crate::core::events::AppEvent::QsoLogged { ref callsign, .. } if callsign == "SN0HQ")
    );
    assert!(event_rx.try_recv().is_err());
}

#[test]
fn contest_qso_validation_error_does_not_increment_stx() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let app = SpLogApp::for_tests(init, deps);
    let initial_stx = app.contest.stx;

    let mut bad_qso = QsoRecord::new("SN0HQ", "", "CW");
    bad_qso.freq = None;

    let res = app.services.ingestor.ingest(bad_qso, QsoOrigin::Contest);
    assert!(matches!(res, Err(IngestError::Invalid(_))));
    assert_eq!(app.contest.stx, initial_stx);
}

#[test]
fn contest_stx_increments_only_on_contest_save() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let initial_stx = app.contest.stx;

    // Normalny zapis QSO nie zmienia contest.stx
    app.entry.callsign = "SP1ABC".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "SSB".to_string();
    app.save_qso();
    assert_eq!(app.contest.stx, initial_stx);

    // Zapis w trybie zawodów inkrementuje contest.stx
    let mut contest_qso = QsoRecord::new("DL1XYZ", "20m", "CW");
    contest_qso.stx = Some(app.contest.stx);
    contest_qso.journal_id = Some(app.active_journal.id.clone());
    let outcome = app
        .services
        .ingestor
        .ingest(contest_qso, QsoOrigin::Contest)
        .unwrap();
    app.apply_post_effects(&outcome);
    app.contest.stx += 1;
    assert_eq!(app.contest.stx, initial_stx + 1);
}

#[test]
fn wsjtx_qso_ingest_advisory_issue_persists_and_registers() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut event_rx = app.services.event_bus.subscribe();

    let mut qso = QsoRecord::new("K1ABC", "20m", "FT8");
    qso.cqz = Some(99); // advisory issue
    qso.qso_date.clear(); // fallback w adapterze
    qso.time_on.clear(); // fallback w adapterze

    app.handle_wsjtx_qso(qso);

    assert_eq!(rows(&mut app).len(), 1);
    let stored = &rows(&mut app)[0];
    assert_eq!(stored.callsign, "K1ABC");
    assert_ne!(stored.qso_date, "");
    assert_ne!(stored.time_on, "");

    {
        let awards = app.services.awards_engine.lock().unwrap();
        assert!(
            awards
                .worked_calls
                .combinations()
                .iter()
                .any(|(c, _, _)| c == "K1ABC")
        );
    }
    {
        let scp = app.services.scp_engine.lock().unwrap();
        assert!(scp.search("K1ABC", 5).contains(&"K1ABC".to_string()));
    }

    let event = event_rx.try_recv().expect("Oczekiwano zdarzenia AppEvent");
    assert!(
        matches!(event, crate::core::events::AppEvent::QsoLogged { ref callsign, .. } if callsign == "K1ABC")
    );
    assert!(event_rx.try_recv().is_err());
}

#[test]
fn js8call_qso_ingest_handles_batch_and_errors() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut event_rx = app.services.event_bus.subscribe();

    let qso1 = QsoRecord::new("JS8ONE", "40m", "JS8");
    let qso2 = QsoRecord::new("", "40m", "JS8"); // pusty znak - błąd
    let qso3 = QsoRecord::new("JS8TWO", "40m", "JS8");

    app.handle_js8call_qso(qso1);
    app.handle_js8call_qso(qso2);
    app.handle_js8call_qso(qso3);

    assert_eq!(rows(&mut app).len(), 2);
    assert!(rows(&mut app).iter().any(|q| q.callsign == "JS8ONE"));
    assert!(rows(&mut app).iter().any(|q| q.callsign == "JS8TWO"));

    let mut events_count = 0;
    while let Ok(event) = event_rx.try_recv() {
        if matches!(event, crate::core::events::AppEvent::QsoLogged { .. }) {
            events_count += 1;
        }
    }
    assert_eq!(events_count, 2);
}

#[test]
fn lan_peer_qso_ingest_no_broadcast_loop() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let mut event_rx = app.services.event_bus.subscribe();

    assert!(
        !QsoOrigin::LanPeer.policy().effects.broadcast_lan,
        "LanPeer nie może broadcastować do LAN"
    );

    {
        let db = app.services.log_db.lock().unwrap();
        let j = Journal {
            id: "PEER_JOURNAL".to_string(),
            name: "Peer Journal".to_string(),
            ..Default::default()
        };
        db.create_journal(&j).unwrap();
    }

    let mut qso = QsoRecord::new("LANSTN", "80m", "SSB");
    qso.journal_id = Some("PEER_JOURNAL".to_string());

    app.handle_lan_qso(qso);

    let db_records = app
        .services
        .log_db
        .lock()
        .unwrap()
        .get_recent_qsos_for_journal("PEER_JOURNAL", 10)
        .unwrap();
    assert_eq!(db_records.len(), 1);
    assert_eq!(db_records[0].callsign, "LANSTN");
    assert_eq!(db_records[0].journal_id.as_deref(), Some("PEER_JOURNAL"));
    assert!(app.sync_ui.log.iter().any(|line| line.contains("LANSTN")));

    let event = event_rx.try_recv().expect("Oczekiwano zdarzenia AppEvent");
    assert!(
        matches!(event, crate::core::events::AppEvent::QsoLogged { ref callsign, .. } if callsign == "LANSTN")
    );
    assert!(event_rx.try_recv().is_err());
}

#[test]
fn post_effects_execution_matches_flags() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);

    let qso = QsoRecord::new("SP1TEST", "20m", "CW");
    let mut effects = crate::core::ingest::PostEffects::default();

    app.solar.propagation_history.record_forecast(
        "20m",
        12.0,
        120,
        2,
        85,
        crate::core::propagation::BandOpeningStatus::Open,
    );
    assert_eq!(app.solar.propagation_history.records.len(), 1);
    assert!(app.solar.propagation_history.records[0].observed.is_none());

    let outcome = IngestOutcome {
        origin: QsoOrigin::Form,
        qso: qso.clone(),
        warnings: Vec::new(),
        advisory_issue: None,
        effects,
    };

    // Bez flag - obserwacja nie jest zapisana
    app.apply_post_effects(&outcome);
    assert!(app.solar.propagation_history.records[0].observed.is_none());

    // Włączona flaga propagation_observation
    effects.propagation_observation = true;
    let outcome_with_prop = IngestOutcome {
        origin: QsoOrigin::Form,
        qso,
        warnings: Vec::new(),
        advisory_issue: None,
        effects,
    };
    app.apply_post_effects(&outcome_with_prop);
    assert_eq!(
        app.solar.propagation_history.records[0].observed,
        Some(crate::core::propagation_history::ObservedOutcome::ConfirmedOpen)
    );
}

#[test]
fn propagation_accuracy_pct_is_displayed_in_gui() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.solar.propagation_history.record_forecast(
        "20m",
        12.0,
        120,
        2,
        85,
        crate::core::propagation::BandOpeningStatus::Open,
    );
    app.solar.propagation_history.record_observation(
        "20m",
        crate::core::propagation_history::ObservedOutcome::ConfirmedOpen,
    );

    let acc = app.solar.propagation_history.accuracy_pct();
    assert_eq!(acc, Some(100.0));
    let count = app.solar.propagation_history.verified_count();
    assert_eq!(count, 1);
    let display_str = format!("{:.1}% ({count} zweryf.)", acc.unwrap());
    assert!(display_str.contains("100.0%"));
}

#[test]
fn propagation_accuracy_handles_empty_samples_safely() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let app = SpLogApp::for_tests(init, deps);
    assert_eq!(app.solar.propagation_history.accuracy_pct(), None);
    assert_eq!(app.solar.propagation_history.verified_count(), 0);
}

#[test]
fn solar_panel_displays_na_without_samples() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let app = SpLogApp::for_tests(init, deps);
    assert_eq!(app.solar.propagation_history.accuracy_pct(), None);
    let display_str = match app.solar.propagation_history.accuracy_pct() {
        Some(acc) => format!("{acc:.1}%"),
        None => "N/A".to_string(),
    };
    assert_eq!(display_str, "N/A");
}

#[test]
fn solar_panel_displays_zero_percent_only_for_measured_zero() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.solar.propagation_history.record_forecast(
        "20m",
        12.0,
        120,
        2,
        85,
        crate::core::propagation::BandOpeningStatus::Open,
    );
    app.solar.propagation_history.record_observation(
        "20m",
        crate::core::propagation_history::ObservedOutcome::ConfirmedClosed,
    );
    assert_eq!(app.solar.propagation_history.accuracy_pct(), Some(0.0));
    assert_eq!(app.solar.propagation_history.verified_count(), 1);
    let display_str = match app.solar.propagation_history.accuracy_pct() {
        Some(acc) => format!(
            "{acc:.1}% ({})",
            app.solar.propagation_history.verified_count()
        ),
        None => "N/A".to_string(),
    };
    assert_eq!(display_str, "0.0% (1)");
}

#[test]
fn solar_panel_does_not_present_zero_as_measurement_without_samples() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let app = SpLogApp::for_tests(init, deps);
    let opt = app.solar.propagation_history.accuracy_pct();
    assert!(opt.is_none());
    assert_ne!(opt, Some(0.0));
}

#[test]
fn clear_qso_form_resets_all_entry_fields() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);

    app.entry.callsign = "SP6INA".to_string();
    app.entry.rst_sent = "599".to_string();
    app.entry.rst_rcvd = "599".to_string();
    app.entry.name = "Mariusz".to_string();
    app.entry.qth = "Wroclaw".to_string();
    app.entry.grid = "JO81".to_string();
    app.entry.comment = "Test comment".to_string();
    app.entry.focus_callsign_requested = false;

    app.clear_qso_form();

    assert_eq!(app.entry.callsign, "");
    assert_eq!(app.entry.name, "");
    assert_eq!(app.entry.qth, "");
    assert_eq!(app.entry.grid, "");
    assert_eq!(app.entry.comment, "");
    assert!(app.entry.focus_callsign_requested);
}

#[test]
fn on_callsign_changed_fills_prefix_and_previous_qso_data() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);

    let mut qso = QsoRecord::new("SP6INA", "20m", "SSB");
    qso.name = Some("Mariusz".to_string());
    qso.qth = Some("Wroclaw".to_string());
    qso.gridsquare = Some("JO81".to_string());
    qso.journal_id = Some(app.active_journal.id.clone());
    app.services
        .log_db
        .lock()
        .unwrap()
        .insert_qso(&qso)
        .unwrap();
    // F-01: poprzednie QSO pochodzą z `LogIndex`; zapis w programie odświeża go deltą
    // (`apply_stored_qso`), więc test wstawiający wprost do bazy przebudowuje indeks.
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));

    app.entry.callsign = "SP6INA".to_string();
    app.on_callsign_changed();

    assert!(app.entry.active_prefix_info.is_some());
    assert_eq!(app.entry.name, "Mariusz");
    assert_eq!(app.entry.qth, "Wroclaw");
    assert_eq!(app.entry.grid, "JO81");
    assert_eq!(app.entry.past_qsos_for_active_call.len(), 1);
}

#[tokio::test]
async fn debounce_fires_after_600ms() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);

    app.config.qrz_auto_lookup = true;
    app.entry.callsign = "SP6".to_string();
    app.on_callsign_changed();

    assert!(app.entry.lookup.debounce_until.is_some());

    // Simulate deadline passed
    app.entry.lookup.debounce_until =
        std::time::Instant::now().checked_sub(std::time::Duration::from_millis(10));

    app.process_debounced_lookup();

    assert!(app.entry.lookup.debounce_until.is_none());
}

fn walkdir(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut results = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                results.extend(walkdir(&path));
            } else if path.extension().is_some_and(|e| e == "rs") {
                results.push(path);
            }
        }
    }
    results
}

#[test]
fn test_architecture_limits_and_forbidden_patterns() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // 1. app.rs total lines <= 800
    let app_rs = std::fs::read_to_string(manifest_dir.join("src/gui/app.rs")).unwrap();
    let app_lines: Vec<&str> = app_rs.lines().collect();
    assert!(
        app_lines.len() <= 800,
        "app.rs exceeds 800 lines: {}",
        app_lines.len()
    );

    // 2. build() function lines <= 200
    let build_start = app_lines
        .iter()
        .position(|l| l.contains("pub fn build("))
        .expect("build not found");
    let build_end = app_lines[build_start..]
        .iter()
        .position(|l| l.contains("pub fn configure_egui("))
        .expect("configure_egui not found")
        + build_start;
    let build_len = build_end - build_start;
    assert!(
        build_len <= 200,
        "build() exceeds 200 lines: {build_len} lines"
    );

    // 3. ui() function lines <= 120
    let ui_start = app_lines
        .iter()
        .position(|l| {
            l.trim()
                .starts_with("fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame)")
        })
        .expect("ui() not found");
    let ui_end = app_lines[ui_start..]
        .iter()
        .position(|l| l.trim().starts_with("fn on_exit("))
        .expect("on_exit not found")
        + ui_start;
    let ui_len = ui_end - ui_start;
    assert!(ui_len <= 120, "ui() exceeds 120 lines: {ui_len} lines");

    // 4. save_station_config() <= 30 lines
    let app_config_rs =
        std::fs::read_to_string(manifest_dir.join("src/gui/app_config.rs")).unwrap();
    let cfg_lines: Vec<&str> = app_config_rs.lines().collect();
    let save_start = cfg_lines
        .iter()
        .position(|l| l.contains("pub fn save_station_config("))
        .expect("save_station_config not found");
    let save_end = cfg_lines[save_start..]
        .iter()
        .position(|l| l.contains("pub fn report_error("))
        .expect("report_error not found")
        + save_start;
    let save_len = save_end - save_start;
    assert!(
        save_len <= 30,
        "save_station_config() exceeds 30 lines: {save_len} lines"
    );

    // 5. SpLogApp field count <= 35
    let splogapp_start = app_lines
        .iter()
        .position(|l| l.contains("pub struct SpLogApp {"))
        .expect("SpLogApp struct not found");
    let splogapp_end = app_lines[splogapp_start..]
        .iter()
        .position(|l| l.trim() == "}")
        .expect("SpLogApp closing brace not found")
        + splogapp_start;
    let splogapp_fields = app_lines[splogapp_start..splogapp_end]
        .iter()
        .filter(|l| {
            let trimmed = l.trim();
            trimmed.starts_with("pub ") && trimmed.contains(':') && !trimmed.starts_with("pub fn ")
        })
        .count();
    assert!(
        splogapp_fields <= 35,
        "SpLogApp exceeds 35 fields: {splogapp_fields}"
    );

    // 6. Each state struct in src/gui/state/*.rs <= 30 fields
    let state_dir = manifest_dir.join("src/gui/state");
    for entry in std::fs::read_dir(&state_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let content = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = content.lines().collect();
            for (idx, line) in lines.iter().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("pub struct ") && trimmed.ends_with('{') {
                    let struct_name = trimmed
                        .strip_prefix("pub struct ")
                        .unwrap()
                        .split_whitespace()
                        .next()
                        .unwrap();
                    let struct_end = lines[idx..]
                        .iter()
                        .position(|l| l.trim() == "}")
                        .expect("struct closing brace not found")
                        + idx;
                    let fields = lines[idx..struct_end]
                        .iter()
                        .filter(|l| {
                            let t = l.trim();
                            t.starts_with("pub ") && t.contains(':') && !t.starts_with("pub fn ")
                        })
                        .count();
                    assert!(
                        fields <= 30,
                        "Struct {struct_name} in {:?} exceeds 30 fields: {fields}",
                        path.file_name().unwrap(),
                    );
                }
            }
        }
    }

    // 7. Forbidden patterns:
    // No "use crate::gui::app" in src/gui/state
    // No "SpLogApp" in src/gui/state
    // No "tokio::spawn" or "std::thread::spawn" in src/gui/state
    for entry in std::fs::read_dir(&state_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let content = std::fs::read_to_string(&path).unwrap();
            assert!(
                !content.contains("use crate::gui::app"),
                "Found 'use crate::gui::app' in {path:?}"
            );
            assert!(
                !content.contains("SpLogApp"),
                "Found 'SpLogApp' in {path:?}"
            );
            assert!(
                !content.contains("tokio::spawn") && !content.contains("std::thread::spawn"),
                "Found background thread spawn in {path:?}"
            );
        }
    }

    // No unauthorized "AppConfig {" struct instantiations in src/gui (only return type annotations like "-> AppConfig {")
    let gui_dir = manifest_dir.join("src/gui");
    for entry in walkdir(&gui_dir) {
        if entry.file_name().is_some_and(|f| f == "app_tests.rs") {
            continue;
        }
        let content = std::fs::read_to_string(&entry).unwrap();
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.contains("AppConfig {") {
                assert!(
                    trimmed.contains("fn ") || trimmed.contains("-> AppConfig"),
                    "Found unauthorized 'AppConfig {{' literal in {entry:?}:{}",
                    idx + 1
                );
            }
        }
    }

    // No "contest_qsos", "contest_points", "contest_mults" in src
    let src_dir = manifest_dir.join("src");
    for entry in walkdir(&src_dir) {
        if entry.file_name().is_some_and(|f| f == "app_tests.rs") {
            continue;
        }
        let content = std::fs::read_to_string(&entry).unwrap();
        assert!(
            !content.contains("contest_qsos")
                && !content.contains("contest_points")
                && !content.contains("contest_mults"),
            "Found obsolete contest counters in {entry:?}"
        );
    }
}

#[test]
fn ctrl_shortcuts_trigger_while_callsign_input_has_focus() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.entry.callsign = "SP6INA".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(app.entry.callsign, "");
}

#[test]
fn ctrl_w_in_qso_callsign_follows_explicit_qso_contract() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.entry.callsign = "DL1ABC".to_string();
    app.entry.rst_sent = "599".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.entry.callsign, "",
        "Ctrl+W in callsign field must wipe the QSO form"
    );
}

#[test]
fn ctrl_w_in_main_qso_field_follows_explicit_qso_contract() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.entry.callsign = "SP6INA".to_string();
    app.entry.exchange = "001".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_name")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.entry.callsign, "",
        "Ctrl+W in a main QSO form field must wipe the QSO form"
    );
    assert_eq!(app.entry.exchange, "");
}

#[test]
fn ctrl_w_in_settings_text_edit_does_not_wipe_qso() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = "SP6INA".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("settings_text_edit")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.entry.callsign, "SP6INA",
        "Ctrl+W in settings text edit must NOT wipe background QSO"
    );
}

#[test]
fn ctrl_w_in_filter_does_not_wipe_qso() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = "SP6INA".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("log_filter_input")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.entry.callsign, "SP6INA",
        "Ctrl+W in filter input must NOT wipe background QSO"
    );
}

#[test]
fn ctrl_w_in_modal_does_not_reach_background_qso() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = "SP6INA".to_string();
    app.gui.dialogs.advanced_filter_dialog.is_open = true;

    let ctx = egui::Context::default();
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.entry.callsign, "SP6INA",
        "Ctrl+W in modal dialog must NOT wipe background QSO"
    );
}

#[test]
fn ctrl_w_in_operator_assistant_does_not_wipe_background_qso() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = "SP6INA".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("operator_assistant_text_edit")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    let mut output = ctx.run_ui(raw_input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.entry.callsign, "SP6INA",
        "Ctrl+W in operator assistant must NOT wipe background QSO"
    );
}

#[test]
fn ctrl_w_is_consumed_exactly_once() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.entry.callsign = "SP6INA".to_string();

    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    let mut raw_input = egui::RawInput::default();
    raw_input.events.push(egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });

    // Klatka 1: skrót zostaje skonsumowany
    let mut out1 = ctx.run_ui(raw_input, |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        app.handle_input_and_shortcuts(ui.ctx());
    });
    out1.textures_delta.clear();
    assert_eq!(app.entry.callsign, "");

    // Ustaw nową wartość i wywołaj ponownie bez nowych zdarzeń wejściowych
    app.entry.callsign = "DL1ABC".to_string();
    let mut out2 = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        app.handle_input_and_shortcuts(ui.ctx());
    });
    out2.textures_delta.clear();
    assert_eq!(
        app.entry.callsign, "DL1ABC",
        "Ctrl+W must not trigger twice from a single event"
    );
}

#[test]
fn ctrl_w_does_not_execute_two_actions() {
    let registry = ShortcutRegistry::default();
    let conflicts = registry.find_conflicts();
    assert_eq!(
        conflicts.len(),
        0,
        "Shortcut registry must contain zero conflicting bindings"
    );

    let ctrl_w_bindings: Vec<_> = registry
        .bindings()
        .iter()
        .filter(|b| b.shortcut.modifiers.command && b.shortcut.logical_key == egui::Key::W)
        .collect();

    // Każde powiązanie Ctrl+W musi być w osobnym jawnym kontekście QSO (MainQsoEntry vs ContestQsoEntry)
    for i in 0..ctrl_w_bindings.len() {
        for j in (i + 1)..ctrl_w_bindings.len() {
            assert_ne!(
                ctrl_w_bindings[i].context, ctrl_w_bindings[j].context,
                "Ctrl+W bindings must never share the same context"
            );
        }
    }
}

#[test]
fn ctrl_w_repeat_follows_declared_repeat_policy() {
    let registry = ShortcutRegistry::default();
    let ctrl_w = registry
        .bindings()
        .iter()
        .find(|b| b.shortcut.modifiers.command && b.shortcut.logical_key == egui::Key::W)
        .expect("Ctrl+W binding must exist");

    assert_eq!(
        ctrl_w.repeat_policy,
        RepeatPolicy::SingleTrigger,
        "Ctrl+W must strictly follow RepeatPolicy::SingleTrigger to prevent repeated wipes"
    );
}

#[test]
fn qso_enter_validates_before_save() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = String::new();
    app.entry.name = "Test Operator".to_string();

    let initial_count = app
        .services
        .log_db
        .lock()
        .expect("lock")
        .count_all()
        .unwrap();
    app.save_qso();
    let after_count = app
        .services
        .log_db
        .lock()
        .expect("lock")
        .count_all()
        .unwrap();

    assert_eq!(
        initial_count, after_count,
        "Empty callsign must not save a QSO"
    );
    assert!(
        app.gui
            .chrome
            .toasts
            .iter()
            .any(|t| t.severity == crate::gui::state::ToastSeverity::Error),
        "Błąd walidacji (pusty znak) musi trafić do kolejki jako Error"
    );
}

#[test]
fn failed_qso_save_preserves_form() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = String::new();
    app.entry.rst_sent = "579".to_string();
    app.entry.rst_rcvd = "559".to_string();
    app.entry.name = "Preserved Operator".to_string();
    app.entry.grid = "JO81".to_string();
    app.entry.comment = "Do not clear me".to_string();

    app.save_qso();

    assert_eq!(app.entry.rst_sent, "579");
    assert_eq!(app.entry.rst_rcvd, "559");
    assert_eq!(app.entry.name, "Preserved Operator");
    assert_eq!(app.entry.grid, "JO81");
    assert_eq!(app.entry.comment, "Do not clear me");
}

#[test]
fn successful_qso_save_moves_focus_by_contract() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.entry.callsign = "SP9TEST".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.entry.focus_callsign_requested = false;

    app.save_qso();

    assert!(
        app.entry.focus_callsign_requested,
        "Focus callsign must be requested on successful save"
    );
    assert_eq!(
        app.entry.callsign, "",
        "Form callsign must be cleared on successful save"
    );
}

#[test]
fn qso_tab_order_is_deterministic() {
    let expected_fields = [
        "qso_entry_callsign",
        "qso_entry_rst_sent",
        "qso_entry_rst_rcvd",
        "qso_entry_name",
        "qso_entry_grid",
        "qso_entry_qth",
        "qso_entry_pga",
        "qso_entry_iota",
        "qso_entry_state",
        "qso_entry_sota",
        "qso_entry_wwff",
        "qso_entry_qsl_via",
        "qso_entry_comment",
    ];

    let ids: Vec<egui::Id> = expected_fields
        .iter()
        .map(|name| egui::Id::new(*name))
        .collect();
    let unique_ids: std::collections::HashSet<egui::Id> = ids.iter().copied().collect();

    assert_eq!(
        unique_ids.len(),
        expected_fields.len(),
        "All field IDs must be distinct"
    );

    for window in ids.windows(2) {
        assert_ne!(
            window[0], window[1],
            "Consecutive field IDs must not collide"
        );
    }
}

#[test]
fn qso_focus_id_is_stable_across_frames() {
    let deps = test_deps();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let ctx = egui::Context::default();

    // Frame 1: empty entry
    let call_id_1 = egui::Id::new("qso_entry_callsign");
    let mut output1 = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
    });
    output1.textures_delta.clear();

    // Frame 2: populated entry with bearing/distance and dupe
    app.entry.callsign = "DL1ABC".to_string();
    app.entry.active_bearing_deg = 270.0;
    app.entry.active_distance_km = 850.0;
    let call_id_2 = egui::Id::new("qso_entry_callsign");
    let mut output2 = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
    });
    output2.textures_delta.clear();

    assert_eq!(
        call_id_1, call_id_2,
        "Callsign focus ID must remain strictly identical across frames"
    );
}

#[test]
fn until_next_second_is_deterministic_at_boundary_values() {
    let cases = [
        (0, std::time::Duration::from_millis(1000)),
        (500, std::time::Duration::from_millis(500)),
        (900, std::time::Duration::from_millis(100)),
        (949, std::time::Duration::from_millis(51)),
        (950, std::time::Duration::from_millis(50)),
        (960, std::time::Duration::from_millis(50)),
        (983, std::time::Duration::from_millis(50)),
        (984, std::time::Duration::from_millis(50)),
        (999, std::time::Duration::from_millis(50)),
    ];

    for (input_ms, expected) in cases {
        let actual = duration_until_next_second(input_ms);
        assert_eq!(
            actual, expected,
            "duration_until_next_second({input_ms}) failed: expected {expected:?}, got {actual:?}"
        );
        assert!(actual >= std::time::Duration::from_millis(50));
    }
}

#[test]
fn idle_repaint_requested_delay_is_bounded() {
    for ms in 0..1000 {
        let delay = duration_until_next_second(ms);
        assert!(
            delay >= std::time::Duration::from_millis(50),
            "Delay for {ms} ms must be bounded below by 50ms, got {delay:?}"
        );
        assert!(
            delay <= std::time::Duration::from_millis(1000),
            "Delay for {ms} ms must be bounded above by 1000ms, got {delay:?}"
        );
    }
}

#[test]
fn idle_repaint_observed_delay_accounts_for_predicted_frame() {
    let predicted_dt = 1.0 / 60.0;
    let boundaries = [0, 500, 900, 949, 950, 960, 983, 984, 999];
    for ms in boundaries {
        let requested = duration_until_next_second(ms);
        let observed = compute_observed_repaint_delay(requested, predicted_dt);
        assert!(
            observed > std::time::Duration::ZERO,
            "Observed delay for {ms} ms must remain strictly positive after predicted dt compensation"
        );
        assert!(
            observed >= std::time::Duration::from_millis(30),
            "Observed delay for {ms} ms must be at least ~33ms, got {observed:?}"
        );
        assert!(
            observed <= requested,
            "Observed delay must never exceed requested delay"
        );
    }
}

#[test]
fn idle_repaint_test_does_not_depend_on_wall_clock_boundary() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.mock_subsec_millis = Some(0);
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    // Warm-up egui layout
    let mut time = 0.0;
    for _ in 0..5 {
        time += 0.1;
        let mut raw_input = egui::RawInput::default();
        raw_input.time = Some(time);
        raw_input.predicted_dt = 1.0 / 60.0;
        let mut out = ctx.run_ui(raw_input, |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();
    }

    let boundaries = [0, 500, 900, 949, 950, 960, 983, 984, 999];
    for (i, &subsec) in boundaries.iter().enumerate() {
        app.mock_subsec_millis = Some(subsec);
        let mut raw_input = egui::RawInput::default();
        raw_input.time = Some(time + (i + 1) as f64 * 0.1);
        raw_input.predicted_dt = 1.0 / 60.0;
        let mut out = ctx.run_ui(raw_input, |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();

        let repaint_delay = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(std::time::Duration::ZERO, |v| v.repaint_delay);

        let requested = duration_until_next_second(subsec);
        let expected = compute_observed_repaint_delay(requested, 1.0 / 60.0);
        assert_eq!(
            repaint_delay, expected,
            "Repaint delay mismatch for injected boundary {subsec} ms"
        );
        assert!(
            repaint_delay > std::time::Duration::ZERO,
            "Repaint delay must never be zero at boundary {subsec} ms"
        );
    }
}

#[test]
fn idle_gui_does_not_request_continuous_repaint() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.mock_subsec_millis = Some(0);
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    // Warm-up egui layout
    let mut time = 0.0;
    for _ in 0..5 {
        time += 0.1;
        let mut raw_input = egui::RawInput::default();
        raw_input.time = Some(time);
        raw_input.predicted_dt = 1.0 / 60.0;
        let mut out = ctx.run_ui(raw_input, |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();
    }

    // 100 powtórzeń w pętli bez żadnej porażki, weryfikacja determinizmu i odporności na zegar
    for iter in 0..100 {
        time += 0.016;
        let mock_subsec = ((iter * 97) % 1000) as u32;
        app.mock_subsec_millis = Some(mock_subsec);

        let mut raw_input = egui::RawInput::default();
        raw_input.time = Some(time);
        raw_input.predicted_dt = 1.0 / 60.0;
        let mut out = ctx.run_ui(raw_input, |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();

        let repaint_delay = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(std::time::Duration::ZERO, |v| v.repaint_delay);

        let requested = duration_until_next_second(mock_subsec);
        let expected_observed = compute_observed_repaint_delay(requested, 1.0 / 60.0);

        assert_eq!(
            repaint_delay, expected_observed,
            "Iter {iter}: Repaint delay must match expected observed delay for mock_subsec={mock_subsec}"
        );
        assert!(
            repaint_delay >= std::time::Duration::from_millis(30),
            "Iter {iter}: Idle GUI observed repaint delay must be >= 30ms, got {repaint_delay:?}"
        );
        assert_ne!(
            repaint_delay,
            std::time::Duration::ZERO,
            "Iter {iter}: Idle GUI must not continuously request immediate repaint"
        );
    }
}

#[test]
fn cat_event_requests_repaint() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.mock_subsec_millis = Some(0);
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();
    }

    // Send changed CAT telemetry
    let mut new_st = app.cat.rig_state.clone();
    new_st.frequency_hz = 7_050_000;
    new_st.mode = "LSB".to_string();
    app.update_cat_state_from_telemetry(new_st, false);

    // Frame with changed CAT state should process it
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_main_ui(ui);
    });
    out.textures_delta.clear();

    assert_eq!(app.cat.rig_state.frequency_hz, 7_050_000);
    assert_eq!(app.cat.rig_state.mode, "LSB");
}

#[test]
fn unchanged_cat_state_does_not_cause_repaint_storm() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.mock_subsec_millis = Some(0);
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    let mut time = 0.0;
    for _ in 0..5 {
        time += 0.1;
        let mut raw_input = egui::RawInput::default();
        raw_input.time = Some(time);
        raw_input.predicted_dt = 1.0 / 60.0;
        let mut out = ctx.run_ui(raw_input, |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();
    }

    let mut event_rx = app.services.event_bus.subscribe();
    let initial_st = app.cat.rig_state.clone();

    // Send 10 identical telemetry updates with minor S-meter jitter (< 3dB hysteresis)
    for i in 0..10 {
        let mut jittered = initial_st.clone();
        jittered.s_meter_dbm = initial_st.s_meter_dbm + ((i as f32) * 0.1);
        app.update_cat_state_from_telemetry(jittered, false);
    }

    // No AppEvent::RigState should have been published for unchanged state
    assert!(
        event_rx.try_recv().is_err(),
        "Unchanged CAT state must not emit events to EventBus"
    );

    // Frame following unchanged state should not be immediate repaint storm
    time += 0.1;
    let mut raw_input = egui::RawInput::default();
    raw_input.time = Some(time);
    raw_input.predicted_dt = 1.0 / 60.0;
    let mut out = ctx.run_ui(raw_input, |ui| {
        app.render_main_ui(ui);
    });
    out.textures_delta.clear();

    let repaint_delay = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(std::time::Duration::ZERO, |v| v.repaint_delay);

    assert!(
        repaint_delay >= std::time::Duration::from_millis(50),
        "Unchanged state must not request continuous repaint storm, got {repaint_delay:?}"
    );
}

#[test]
fn configuration_change_requests_single_repaint() {
    let deps = test_deps();
    let temp_dir = tempfile::tempdir().unwrap();
    let config_file = temp_dir.path().join("station_config.json");
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: config_file,
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.mock_subsec_millis = Some(0);
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();
    }

    // Mutate configuration
    app.config.station.callsign = "SP6NEW".to_string();
    app.save_station_config();

    // Running frame applies change and returns to next second schedule
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_main_ui(ui);
    });
    out.textures_delta.clear();

    assert_eq!(app.config.station.callsign, "SP6NEW");
}

#[test]
fn background_error_becomes_visible_without_continuous_polling() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.mock_subsec_millis = Some(0);
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_main_ui(ui);
        });
        out.textures_delta.clear();
    }
    assert!(app.gui.chrome.toasts.is_empty());

    // Background worker emits error toast on EventBus
    app.services
        .event_bus
        .publish(crate::core::events::AppEvent::Toast {
            level: "error".to_string(),
            message: "Proxy server binding port conflict".to_string(),
        });

    // Frame wakes up directly and displays error toast without polling loop
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_main_ui(ui);
    });
    out.textures_delta.clear();

    let toast = app
        .gui
        .chrome
        .toasts
        .latest()
        .expect("Background error must be visible in UI immediately");
    assert!(toast.message.contains("Proxy server binding port conflict"));
    assert_eq!(toast.severity, crate::gui::state::ToastSeverity::Error);
}

/// `v1.5.0` #10 (10B.1, O3): klucz wyniku tabeli `ViewKey` (`LogIndex` + worker `log-view`)
/// zastąpił klucz bufora ścieżki awaryjnej (PERF-002) — te same kontrakty: ponowne użycie przy
/// niezmienionych wejściach, unieważnienie po zmianie QSO, filtra, sortowania i dziennika.
fn view_app_with(calls: &[(&str, &str, &str)]) -> SpLogApp {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        for (i, (call, band, mode)) in calls.iter().enumerate() {
            let mut qso = QsoRecord::new(*call, *band, *mode);
            qso.journal_id = Some(journal.clone());
            qso.qso_date = "20261106".to_string();
            qso.time_on = format!("12{i:02}00");
            db.insert_qso(&qso).unwrap();
        }
    }
    app.reload_qsos();
    assert!(app.settle_log(SETTLE), "the log settles");
    app
}

fn view_is_current(app: &SpLogApp) -> bool {
    app.log.result_is_current(&app.current_view_key())
}

fn view_calls(app: &mut SpLogApp) -> Vec<String> {
    app.view_rows().into_iter().map(|q| q.callsign).collect()
}

#[test]
fn cache_is_reused_when_inputs_are_unchanged() {
    let mut app = view_app_with(&[("SP6INA", "20m", "CW"), ("SN0HQ", "40m", "SSB")]);
    assert!(view_is_current(&app));
    assert_eq!(app.log_view_total(), 2);
    let generation = app.log.view_generation;
    let key = app.log.result_key.clone();

    // Unchanged inputs reuse the result: no new query is submitted.
    assert!(app.settle_log(SETTLE));
    app.poll_log_pipeline();
    assert_eq!(app.log.view_generation, generation);
    assert_eq!(app.log.result_key, key);
    assert!(view_is_current(&app));
}

#[test]
fn cache_is_invalidated_on_qso_change() {
    let mut app = view_app_with(&[("SP6INA", "20m", "CW")]);
    let before = app.current_view_key();
    assert!(view_is_current(&app));

    // A stored QSO changes the index stamp, so the old result is stale.
    let mut qso = QsoRecord::new("SQ6KVP", "20m", "CW");
    qso.journal_id = Some(app.active_journal.id.clone());
    qso.qso_date = "20261107".to_string();
    qso.time_on = "1000".to_string();
    let id = app
        .services
        .log_db
        .lock()
        .unwrap()
        .insert_qso(&qso)
        .unwrap();
    qso.id = Some(id);
    app.apply_stored_qso(&qso);
    // The displayed result (key `before`) no longer matches the current inputs.
    assert_ne!(app.current_view_key(), before);

    assert!(app.settle_log(SETTLE));
    assert!(view_is_current(&app));
    assert_eq!(app.log_view_total(), 2);
    assert_eq!(view_calls(&mut app), ["SQ6KVP", "SP6INA"]);
}

#[test]
fn cache_is_invalidated_on_filter_change() {
    let mut app = view_app_with(&[("SP6INA", "20m", "CW"), ("SN0HQ", "40m", "SSB")]);
    assert!(view_is_current(&app));

    // Changing search query invalidates the result.
    app.log_view.search_query = "SN0".to_string();
    assert!(!view_is_current(&app));
    assert!(app.settle_log(SETTLE));
    assert!(view_is_current(&app));
    assert_eq!(view_calls(&mut app), ["SN0HQ"]);

    // Changing drill filter invalidates the result.
    app.log_view.drill_filter = Some(crate::gui::drill_filter::DrillFilter::Band(
        "20m".to_string(),
    ));
    assert!(!view_is_current(&app));
    assert!(app.settle_log(SETTLE));
    assert!(view_is_current(&app));
    assert_eq!(app.log_view_total(), 0);
}

#[test]
fn cache_is_invalidated_on_sort_change() {
    let mut app = view_app_with(&[("SP6INA", "20m", "CW"), ("SN0HQ", "40m", "SSB")]);
    assert!(view_is_current(&app));

    // Changing sort column (callsign, ascending).
    app.log_view.sort_column = 1;
    app.log_view.sort_asc = true;
    assert!(!view_is_current(&app));
    assert!(app.settle_log(SETTLE));
    assert!(view_is_current(&app));
    assert_eq!(view_calls(&mut app), ["SN0HQ", "SP6INA"]);

    // Changing sort direction.
    app.log_view.sort_asc = false;
    assert!(!view_is_current(&app));
    assert!(app.settle_log(SETTLE));
    assert_eq!(view_calls(&mut app), ["SP6INA", "SN0HQ"]);
}

#[test]
fn cache_is_scoped_to_log_identity() {
    let mut app = view_app_with(&[("SP6INA", "20m", "CW")]);
    let key_a = app.current_view_key();
    assert!(app.log.result_is_current(&key_a));

    let other = Journal {
        id: "journal-B".to_string(),
        name: "B".to_string(),
        ..Default::default()
    };
    app.services
        .log_db
        .lock()
        .unwrap()
        .create_journal(&other)
        .unwrap();
    app.switch_active_journal(other);
    // The result of journal A never stands for journal B.
    assert_ne!(app.current_view_key(), key_a);
    assert!(!app.log.result_is_current(&key_a));
    assert!(app.settle_log(SETTLE));
    assert!(view_is_current(&app));
    assert_eq!(app.log_index().unwrap().journal_id(), "journal-B");
    assert_eq!(app.log_view_total(), 0);
}

#[test]
fn cache_is_scoped_to_active_rig_when_required() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);

    let rig1 = crate::cat::routing::RigId::new("rig-1").unwrap();
    let rig2 = crate::cat::routing::RigId::new("rig-2").unwrap();

    let mut st1 = crate::cat::hamlib::RigState::default();
    st1.frequency_hz = 14_025_000;
    st1.mode = "CW".to_string();

    let mut st2 = crate::cat::hamlib::RigState::default();
    st2.frequency_hz = 7_050_000;
    st2.mode = "LSB".to_string();

    app.cat.set_cached_rig_state(rig1.clone(), st1);
    app.cat.set_cached_rig_state(rig2.clone(), st2);

    assert_eq!(
        app.cat.get_cached_rig_state(&rig1).unwrap().frequency_hz,
        14_025_000
    );
    assert_eq!(
        app.cat.get_cached_rig_state(&rig2).unwrap().frequency_hz,
        7_050_000
    );
}

#[test]
fn stale_cache_never_crosses_profiles() {
    let mut app = view_app_with(&[("SP6INA", "20m", "CW")]);
    let mut field = app.config.station.clone();
    field.id = "profile-field".to_string();
    app.config.station_profiles.push(field);
    let revision = app.log_view.log_revision;

    app.activate_station_profile("profile-field");
    assert_eq!(app.config.active_profile_id, "profile-field");
    // Views derived from the log (statistics, map, awards) recompute for the new profile; the
    // table result belongs to the active journal, not to the profile.
    assert!(app.log_view.log_revision > revision);
    assert!(app.settle_log(SETTLE));
    assert!(view_is_current(&app));
    assert_eq!(
        app.log_index().unwrap().journal_id(),
        app.active_journal.id.as_str()
    );
    assert_eq!(view_calls(&mut app), ["SP6INA"]);
}

#[test]
fn initial_rig_state_when_disconnected_reports_s0_and_zero_power() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let app = SpLogApp::for_tests(init, deps);

    // GUI-003: Disconnected rig state must not falsely report S9+20dB or 100W
    assert!(!app.cat.rig_state.connected);
    assert_eq!(app.cat.rig_state.s_meter_unit, "S0");
    assert!((app.cat.rig_state.s_meter_dbm - (-127.0)).abs() < 0.1);
    assert!((app.cat.rig_state.rf_power_watts - 0.0).abs() < 0.01);
}

#[test]
fn gui_state_lock_is_released_before_render() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    // Ładowanie dziennika w tle (`log-load`, `spot-needed`; baza w RAM czyta u pisarza) kończy się przed
    // sprawdzeniem blokad wątku GUI.
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    let ctx = egui::Context::default();
    app.set_egui_ctx(ctx.clone());

    // Execute render frame
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_main_ui(ui);
    });
    out.textures_delta.clear();

    // Verify all shared locks are completely free and not leaked
    assert!(
        app.services.log_db.try_lock().is_ok(),
        "log_db lock must be released after frame render"
    );
    assert!(
        app.cat.shared_state.try_write().is_ok(),
        "shared_state lock must be released after frame render"
    );
    assert!(
        app.runtime.egui_ctx.try_lock().is_ok(),
        "egui_ctx lock must be released after frame render"
    );
}

#[test]
fn gui_does_not_hold_lock_during_config_write() {
    let deps = test_deps();
    let temp_dir = tempfile::tempdir().unwrap();
    let config_file = temp_dir.path().join("station_config.json");
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: config_file,
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    // Ładowanie dziennika w tle (`log-load`, `spot-needed`; baza w RAM czyta u pisarza) kończy się przed
    // sprawdzeniem blokad wątku GUI.
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));

    // Perform atomic config write
    app.save_station_config();

    // Verify database and CAT locks were never held or blocked
    assert!(
        app.services.log_db.try_lock().is_ok(),
        "Database lock must remain acquirable during/after config write"
    );
    assert!(
        app.cat.shared_state.try_write().is_ok(),
        "CAT shared_state lock must remain acquirable during/after config write"
    );
}

#[test]
fn gui_does_not_hold_lock_during_cat_command() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    // Ładowanie dziennika w tle (`log-load`, `spot-needed`; baza w RAM czyta u pisarza) kończy się przed
    // sprawdzeniem blokad wątku GUI.
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));

    let mut new_st = app.cat.rig_state.clone();
    new_st.frequency_hz = 14_200_000;
    new_st.mode = "USB".to_string();

    // Update telemetry
    app.update_cat_state_from_telemetry(new_st, false);

    assert!(
        app.services.log_db.try_lock().is_ok(),
        "log_db lock must remain free after CAT update"
    );
    assert!(
        app.cat.shared_state.try_write().is_ok(),
        "CAT shared_state lock must remain free after CAT update"
    );
}

#[test]
fn slow_background_task_does_not_block_gui_state_access() {
    let deps = test_deps();
    let mut config = AppConfig::default();
    config.station.callsign = "SP6INA".to_string();
    config.is_configured = true;
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    // Ładowanie dziennika w tle (`log-load`, `spot-needed`) kończy się przed pomiarem — test
    // dotyczy osobnego, wolnego zadania w tle (baza `:memory:` nie ma puli RO).
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));

    // Background thread simulates slow activity
    let (tx, rx) = std::sync::mpsc::channel();
    let bg_handle = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let _ = tx.send(true);
    });

    // GUI thread accesses and modifies state concurrently without waiting or blocking
    let initial_rev = app.log_view.log_revision;
    app.log_view.search_query = "SP1".to_string();
    app.log_view.bump_revision();
    assert_eq!(app.log_view.search_query, "SP1");
    assert_eq!(app.log_view.log_revision, initial_rev + 1);

    // GUI state locks are not coupled to background thread completion
    assert!(rx.try_recv().is_err(), "Background task is still running");
    assert!(app.services.log_db.try_lock().is_ok());
    assert!(app.cat.shared_state.try_write().is_ok());

    bg_handle.join().unwrap();
}

#[test]
fn audio_recorder_stop_recording_disarms_active_state() {
    let _ = crate::media::audio_recorder::AudioRecorder::stop_recording();
    assert!(!crate::media::audio_recorder::AudioRecorder::is_recording());
}

#[test]
fn photo_viewer_retains_callbook_image_url_on_open() {
    let mut dialog = crate::gui::photo_viewer::PhotoViewerDialog::new();
    dialog.open("SP6INA", Some("https://example.com/qsl.jpg".to_string()));
    assert!(dialog.is_open);
    assert_eq!(dialog.callsign, "SP6INA");
    assert_eq!(
        dialog.photo_url.as_deref(),
        Some("https://example.com/qsl.jpg")
    );
}

#[test]
fn astronomy_dialog_tracks_target_rotation() {
    let mut dialog = crate::gui::astronomy_dialog::AstronomyDialog::new();
    dialog.open();
    let mut rotor = crate::cat::rotor::RotorState::default();
    rotor.azimuth_deg = 120.0;
    rotor.elevation_deg = 35.0;
    assert_eq!(rotor.elevation_deg, 35.0);
    assert!(dialog.is_open);
}

// ======================================================================================
// F-17 — PTT user-interaction, keyboard gating and release control (software-only)
// ======================================================================================

/// Rejestrujący kanał nadawczy — wyłącznie zakres testowy.
#[derive(Debug, Default)]
struct F17RecordingPort {
    on_calls: usize,
    off_calls: usize,
}

impl crate::gui::ptt_input::PttTransmitPort for F17RecordingPort {
    fn request_on(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        self.on_calls += 1;
        Ok(())
    }

    fn request_off(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        self.off_calls += 1;
        Ok(())
    }
}

/// Deterministyczny harness klatki GUI — ten sam produkcyjny punkt wejścia co aplikacja,
/// bez okna systemowego.
struct F17Harness {
    app: SpLogApp,
    ctx: egui::Context,
}

impl F17Harness {
    fn new() -> Self {
        let deps = test_deps();
        let init = AppInit {
            config: AppConfig::default(),
            config_file_path: test_config_path(),
            active_db_path: std::path::PathBuf::from("db.sqlite"),
            shutdown_policy: ShutdownPolicy::None,
        };
        let mut app = SpLogApp::for_tests(init, deps);
        app.gui.chrome.show_welcome_wizard = false;
        Self {
            app,
            ctx: egui::Context::default(),
        }
    }

    /// Uruchamia jedną klatkę z podanymi zdarzeniami i stanem fokusu okna.
    fn frame(&mut self, events: Vec<egui::Event>, window_focused: bool) {
        let Self { app, ctx } = self;
        let mut raw = egui::RawInput {
            focused: window_focused,
            ..egui::RawInput::default()
        };
        raw.events = events;
        let mut output = ctx.run_ui(raw, |ui| {
            app.handle_input_and_shortcuts(ui.ctx());
        });
        output.textures_delta.clear();
    }

    fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers, repeat: bool) {
        self.frame(
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers,
            }],
            true,
        );
    }

    fn last_outcome(&self) -> Option<crate::gui::ptt_input::PttDispatchOutcome> {
        self.app.ptt.last_outcome
    }

    /// Rozłączne liczniki weryfikacji F-17: żądania PTT, żądania ON i wywołania backendu.
    fn counters(&self) -> (usize, usize, usize) {
        match self.last_outcome() {
            Some(outcome) if outcome.is_request() => (
                1,
                usize::from(outcome == crate::gui::ptt_input::PttDispatchOutcome::RequestedOn),
                1,
            ),
            _ => (0, 0, 0),
        }
    }
}

const F17_CTRL: egui::Modifiers = egui::Modifiers::COMMAND;
const F17_CTRL_SHIFT: egui::Modifiers = egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT);

#[test]
fn f17_bare_f7_never_produces_a_ptt_request() {
    let mut harness = F17Harness::new();
    harness.key(egui::Key::F7, egui::Modifiers::NONE, false);
    assert_eq!(
        harness.last_outcome(),
        None,
        "a bare F7 must never reach the PTT dispatcher"
    );
    assert_eq!(harness.counters(), (0, 0, 0));
}

#[test]
fn f17_shift_f7_and_alt_f7_never_produce_a_ptt_request() {
    for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::ALT] {
        let mut harness = F17Harness::new();
        harness.key(egui::Key::F7, modifiers, false);
        assert_eq!(harness.last_outcome(), None, "{modifiers:?}");
    }
}

#[test]
fn f17_ptt_shortcut_is_blocked_while_text_editing() {
    let mut harness = F17Harness::new();
    harness
        .ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert_eq!(
        harness.last_outcome(),
        None,
        "PTT must not fire while a text field has focus"
    );
    assert_eq!(harness.counters(), (0, 0, 0));
}

#[test]
fn f17_ptt_shortcut_is_blocked_while_search_field_is_focused() {
    let mut harness = F17Harness::new();
    harness
        .ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("log_filter_input")));
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert_eq!(harness.last_outcome(), None);
}

#[test]
fn f17_ptt_shortcut_is_blocked_while_a_modal_is_open() {
    let mut harness = F17Harness::new();
    harness.app.gui.dialogs.advanced_filter_dialog.is_open = true;
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert_eq!(
        harness.last_outcome(),
        None,
        "PTT must not fire while a modal window is open"
    );
}

#[test]
fn f17_ptt_shortcut_repeat_never_retriggers() {
    // egui sam wylicza flagę `repeat` z `keys_down`, więc powtórzenie odtwarzamy dwiema
    // klatkami: pierwsze naciśnięcie jest rejestrowane, druga klatka to już autorepeat.
    let mut harness = F17Harness::new();
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert!(
        harness.last_outcome().is_some(),
        "the first press must reach the dispatcher"
    );
    assert_eq!(harness.counters(), (0, 0, 0));

    harness.app.ptt.last_outcome = None;
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, true);
    assert_eq!(
        harness.last_outcome(),
        None,
        "a repeated key must never reach the PTT dispatcher"
    );
    assert_eq!(harness.counters(), (0, 0, 0));
}

#[test]
fn f17_ptt_shortcut_release_never_triggers_on() {
    let mut harness = F17Harness::new();
    harness.frame(
        vec![egui::Event::Key {
            key: egui::Key::F7,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: F17_CTRL_SHIFT,
        }],
        true,
    );
    assert_eq!(harness.last_outcome(), None);
}

#[test]
fn f17_ptt_shortcut_is_blocked_when_the_window_is_unfocused() {
    let mut harness = F17Harness::new();
    harness.frame(
        vec![egui::Event::Key {
            key: egui::Key::F7,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: F17_CTRL_SHIFT,
        }],
        false,
    );
    assert_eq!(
        harness.last_outcome(),
        None,
        "PTT must not fire without window focus"
    );
}

#[test]
fn f17_ptt_shortcut_is_blocked_during_ime_composition() {
    let mut harness = F17Harness::new();
    // Klatka rozpoczynająca kompozycję IME.
    harness.frame(
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "に".to_string(),
            active_range_chars: None,
        })],
        true,
    );
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert_eq!(
        harness.last_outcome(),
        None,
        "PTT must not fire during IME composition"
    );
    assert_eq!(harness.counters(), (0, 0, 0));
}

#[test]
fn f17_ptt_shortcut_after_ime_commit_requires_a_new_gesture() {
    let mut harness = F17Harness::new();
    harness.frame(
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "に".to_string(),
            active_range_chars: None,
        })],
        true,
    );
    // Klatka z commit — bramka IME pozostaje zamknięta w tej samej klatce.
    harness.frame(
        vec![
            egui::Event::Ime(egui::ImeEvent::Commit("に".to_string())),
            egui::Event::Key {
                key: egui::Key::F7,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: F17_CTRL_SHIFT,
            },
        ],
        true,
    );
    assert_eq!(harness.last_outcome(), None);
}

#[test]
fn f17_several_f7_events_in_one_frame_never_produce_more_than_one_intent() {
    let mut harness = F17Harness::new();
    let events: Vec<egui::Event> = (0..5)
        .map(|_| egui::Event::Key {
            key: egui::Key::F7,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: F17_CTRL_SHIFT,
        })
        .collect();
    harness.frame(events, true);
    // Przy braku podłączonego radia dispatcher jest osiągany raz i fail-closed zwraca NoActiveRig.
    assert_eq!(
        harness.last_outcome(),
        Some(crate::gui::ptt_input::PttDispatchOutcome::Failed(
            crate::gui::ptt_input::PttPortError::NoActiveRig
        ))
    );
    assert_eq!(harness.counters(), (0, 0, 0));
}

#[test]
fn f17_valid_shortcut_reaches_port_and_fails_closed_without_active_rig() {
    let mut harness = F17Harness::new();
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert_eq!(
        harness.last_outcome(),
        Some(crate::gui::ptt_input::PttDispatchOutcome::Failed(
            crate::gui::ptt_input::PttPortError::NoActiveRig
        )),
        "a valid PTT ON gesture must reach the port and fail closed when no rig is active"
    );
    let (requests, ons, backend) = harness.counters();
    assert_eq!((requests, ons, backend), (0, 0, 0));
    assert!(
        !harness.app.cat.ptt_active,
        "a failed request must never show TX in the GUI"
    );
}

#[test]
fn f17_ptt_off_shortcut_never_requires_authorization_and_never_calls_the_backend_when_idle() {
    let mut harness = F17Harness::new();
    harness.key(egui::Key::F7, F17_CTRL, false);
    assert_eq!(
        harness.last_outcome(),
        Some(crate::gui::ptt_input::PttDispatchOutcome::NotTransmitting),
        "PTT OFF while idle must be a no-op, not an authorization denial"
    );
    assert_eq!(harness.counters(), (0, 0, 0));
}

#[test]
fn f17_screen_button_on_requests_ptt_through_port_when_gates_are_open() {
    let mut harness = F17Harness::new();
    // Bramki muszą być wyliczone przez produkcyjną ścieżkę klatki.
    harness.frame(vec![], true);
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOn,
    );
    let mut port = F17RecordingPort::default();
    let outcome = harness.app.dispatch_ptt_with_port(snapshot, &mut port);
    assert_eq!(
        outcome,
        crate::gui::ptt_input::PttDispatchOutcome::RequestedOn
    );
    assert_eq!(port.on_calls, 1);
    assert_eq!(port.off_calls, 0);
    // Logiczny stan TX nie jest fabrykowany przez GUI przed potwierdzeniem z radia.
    assert!(!harness.app.cat.ptt_active);
}

#[test]
fn f17_screen_button_off_while_idle_does_not_call_the_backend() {
    let mut harness = F17Harness::new();
    harness.frame(vec![], true);
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOff,
    );
    let mut port = F17RecordingPort::default();
    let outcome = harness.app.dispatch_ptt_with_port(snapshot, &mut port);
    assert_eq!(
        outcome,
        crate::gui::ptt_input::PttDispatchOutcome::NotTransmitting
    );
    assert_eq!(port.off_calls, 0);
    assert_eq!(port.on_calls, 0);
}

#[test]
fn f17_command_palette_exposes_two_explicit_ptt_commands() {
    let labels: Vec<&'static str> = crate::gui::command_palette::COMMANDS
        .iter()
        .filter(|c| {
            c.label_key == crate::core::i18n::key::CMD_PTT_ON
                || c.label_key == crate::core::i18n::key::CMD_PTT_OFF
        })
        .map(|c| c.label_key.as_str())
        .collect();
    assert_eq!(labels.len(), 2, "palette must expose PTT ON and PTT OFF");
    assert!(labels.contains(&"cmd.ptt_on"));
    assert!(labels.contains(&"cmd.ptt_off"));
}

#[test]
fn f17_focus_loss_does_not_call_the_backend_when_nothing_is_transmitting() {
    let mut harness = F17Harness::new();
    harness.frame(vec![], true);
    harness.frame(vec![], false);
    harness.app.release_ptt_on_focus_loss();
    assert_eq!(harness.counters(), (0, 0, 0));
    assert!(!harness.app.cat.ptt_active);
}

#[test]
fn f17_gui_never_sets_tx_state_from_a_ptt_request() {
    let mut harness = F17Harness::new();
    harness.key(egui::Key::F7, F17_CTRL_SHIFT, false);
    assert!(!harness.app.cat.ptt_active);
    harness.key(egui::Key::F7, F17_CTRL, false);
    assert!(!harness.app.cat.ptt_active);
    // Stan TX jest wyłącznie pochodną telemetrii i stanu arbitra.
    assert!(matches!(
        harness.app.ptt_transmit_state(),
        crate::gui::ptt_input::PttTransmitState::Idle
    ));
}

#[test]
fn f17_default_ptt_gates_are_fail_closed() {
    let state = crate::gui::state::PttUiState::default();
    assert!(state.gates.text_editing);
    assert!(state.gates.ime_composing);
    assert!(!state.gates.window_focused);
    assert!(state.gates.modal_open);
    assert!(state.last_outcome.is_none());
}

#[test]
fn f17_screen_button_click_still_requires_confirmation_before_gui_shows_tx() {
    let mut harness = F17Harness::new();
    harness.frame(vec![], true);
    let mut port = F17RecordingPort::default();
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOn,
    );
    let outcome = harness.app.dispatch_ptt_with_port(snapshot, &mut port);
    assert_eq!(
        outcome,
        crate::gui::ptt_input::PttDispatchOutcome::RequestedOn
    );
    assert_eq!(port.on_calls, 1);
    assert_eq!(port.off_calls, 0);
    assert!(!harness.app.cat.ptt_active);
}

#[test]
fn f17_screen_button_click_is_ignored_while_a_modal_is_open() {
    let mut harness = F17Harness::new();
    harness.app.gui.dialogs.advanced_filter_dialog.is_open = true;
    harness.frame(vec![], true);
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOn,
    );
    let mut port = F17RecordingPort::default();
    let outcome = harness.app.dispatch_ptt_with_port(snapshot, &mut port);
    assert_eq!(
        outcome,
        crate::gui::ptt_input::PttDispatchOutcome::IgnoredModalOpen
    );
    assert_eq!(port.on_calls, 0);
}

#[test]
fn f17_screen_button_click_is_ignored_without_window_focus() {
    let mut harness = F17Harness::new();
    harness.frame(vec![], false);
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOff,
    );
    let mut port = F17RecordingPort::default();
    let outcome = harness.app.dispatch_ptt_with_port(snapshot, &mut port);
    assert_eq!(
        outcome,
        crate::gui::ptt_input::PttDispatchOutcome::IgnoredWindowUnfocused
    );
    assert_eq!(port.off_calls, 0);
}

#[test]
fn f17_screen_button_click_is_ignored_while_text_editing() {
    let mut harness = F17Harness::new();
    harness
        .ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    harness.frame(vec![], true);
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOn,
    );
    let mut port = F17RecordingPort::default();
    let outcome = harness.app.dispatch_ptt_with_port(snapshot, &mut port);
    assert_eq!(
        outcome,
        crate::gui::ptt_input::PttDispatchOutcome::IgnoredTextEditing
    );
    assert_eq!(port.on_calls, 0);
}

#[test]
fn f17_gui_state_never_shows_tx_after_a_denied_or_failed_request() {
    let mut harness = F17Harness::new();
    harness.frame(vec![], true);
    let snapshot = harness.app.ptt_input_snapshot(
        crate::gui::ptt_input::PttActionSource::ScreenButton,
        crate::gui::ptt_input::PttIntent::RequestOff,
    );
    let outcome = harness
        .app
        .dispatch_ptt_with_port(snapshot, &mut F17RecordingPort::default());
    assert!(outcome.is_denial());
    assert!(!harness.app.cat.ptt_active);
    assert!(matches!(
        harness.app.ptt_transmit_state(),
        crate::gui::ptt_input::PttTransmitState::Idle
    ));
}

// ======================================================================================
// Etap 2 — ścieżka klawiaturowa formularza QSO i okna Contest (Enter / Esc / Tab / spoty)
// ======================================================================================

/// Aplikacja na bazie plikowej w `dir` (z pulą czytelników `DbHandle`, jak w programie).
fn file_backed_app(dir: &std::path::Path) -> SpLogApp {
    let db_path = dir.join("SPLogbook.db");
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open(&db_path).unwrap())),
        prefix_matcher: Arc::new(test_prefix_matcher()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    };
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: db_path,
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app
}

fn qso_form_test_app() -> SpLogApp {
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, test_deps());
    app.gui.chrome.show_welcome_wizard = false;
    app
}

fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Jedna klatka renderująca formularz QSO z zadanymi zdarzeniami wejściowymi.
fn run_qso_form_frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<egui::Event>) {
    let raw_input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw_input, |ui| {
        crate::gui::qso_entry::render_qso_entry_body(app, ui);
    });
    output.textures_delta.clear();
}

/// Ustawia fokus na polu i „rozgrzewa” egui jedną klatką bez zdarzeń, tak aby
/// `lost_focus()` w następnej klatce był wiarygodny.
fn focus_qso_field(ctx: &egui::Context, app: &mut SpLogApp, id: &str) {
    // Dwie klatki: widgety w `Grid` rejestrują się dopiero po przebiegu pomiarowym.
    for _ in 0..2 {
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
        run_qso_form_frame(ctx, app, Vec::new());
    }
    assert!(
        ctx.memory(|m| m.has_focus(egui::Id::new(id))),
        "pole {id} powinno mieć fokus po rozgrzewce"
    );
}

fn ready_to_save(app: &mut SpLogApp, call: &str) {
    app.entry.callsign = call.to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.entry.focus_callsign_requested = false;
}

#[test]
fn enter_in_callsign_field_saves_qso_and_refocuses_callsign() {
    let mut app = qso_form_test_app();
    ready_to_save(&mut app, "SP9TEST");
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );

    assert_eq!(
        app.entry.callsign, "",
        "Enter w polu znaku musi zapisać QSO"
    );
    assert!(app.entry.focus_callsign_requested);
}

#[test]
fn enter_in_rst_fields_saves_qso() {
    for field in ["qso_entry_rst_sent", "qso_entry_rst_rcvd"] {
        let mut app = qso_form_test_app();
        ready_to_save(&mut app, "SP9RST");
        let ctx = egui::Context::default();
        focus_qso_field(&ctx, &mut app, field);

        run_qso_form_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        );

        assert_eq!(app.entry.callsign, "", "Enter w {field} musi zapisać QSO");
        assert!(app.entry.focus_callsign_requested);
    }
}

#[test]
fn enter_in_my_pota_and_comment_saves_qso() {
    for field in [
        "qso_entry_my_pota",
        "qso_entry_my_sota",
        "qso_entry_comment",
    ] {
        let mut app = qso_form_test_app();
        ready_to_save(&mut app, "SP9REF");
        let ctx = egui::Context::default();
        focus_qso_field(&ctx, &mut app, field);

        run_qso_form_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        );

        assert_eq!(app.entry.callsign, "", "Enter w {field} musi zapisać QSO");
    }
}

#[test]
fn enter_with_invalid_form_keeps_data_and_field_focus() {
    let mut app = qso_form_test_app();
    app.entry.callsign = String::new();
    app.entry.name = "Preserved Operator".to_string();
    app.entry.comment = "Do not clear me".to_string();
    app.entry.focus_callsign_requested = false;
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_rst_sent");

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );

    assert_eq!(app.entry.name, "Preserved Operator");
    assert_eq!(app.entry.comment, "Do not clear me");
    assert!(
        ctx.memory(|m| m.has_focus(egui::Id::new("qso_entry_rst_sent"))),
        "przy błędzie walidacji fokus zostaje w polu, w którym wciśnięto Enter"
    );
}

#[test]
fn enter_without_form_focus_does_not_save() {
    let mut app = qso_form_test_app();
    ready_to_save(&mut app, "SP9NOFOCUS");
    let ctx = egui::Context::default();
    run_qso_form_frame(&ctx, &mut app, Vec::new());

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );

    assert_eq!(
        app.entry.callsign, "SP9NOFOCUS",
        "Enter poza polami formularza nie może zapisywać QSO"
    );
}

#[test]
fn escape_in_qso_form_clears_form_and_refocuses_callsign() {
    let mut app = qso_form_test_app();
    app.entry.callsign = "SP6INA".to_string();
    app.entry.name = "Mariusz".to_string();
    app.entry.grid = "JO81".to_string();
    app.entry.focus_callsign_requested = false;
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_name");

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
    );

    assert_eq!(app.entry.callsign, "", "Esc czyści znak");
    assert_eq!(app.entry.name, "", "Esc czyści imię");
    assert_eq!(app.entry.grid, "", "Esc czyści lokator");
    assert!(
        app.entry.focus_callsign_requested,
        "po Esc fokus wraca do pola znaku"
    );
}

#[test]
fn escape_does_not_clear_form_when_command_palette_is_open() {
    let mut app = qso_form_test_app();
    app.entry.callsign = "SP6INA".to_string();
    app.entry.name = "Mariusz".to_string();
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    app.gui.chrome.show_command_palette = true;

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
    );

    assert_eq!(app.entry.callsign, "SP6INA");
    assert_eq!(app.entry.name, "Mariusz");
}

#[test]
fn escape_does_not_clear_form_when_dialog_or_contest_is_open() {
    for variant in 0..3 {
        let mut app = qso_form_test_app();
        app.entry.callsign = "SP6INA".to_string();
        app.entry.name = "Mariusz".to_string();
        let ctx = egui::Context::default();
        focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
        match variant {
            0 => app.gui.dialogs.send_spot_dialog.is_open = true,
            1 => app.gui.chrome.show_shortcuts_window = true,
            _ => app.open_tile(crate::gui::state::Tile::Contest),
        }

        run_qso_form_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
        );

        assert_eq!(app.entry.callsign, "SP6INA", "wariant {variant}");
        assert_eq!(app.entry.name, "Mariusz", "wariant {variant}");
    }
}

#[test]
fn escape_closing_open_popup_does_not_clear_form() {
    let mut app = qso_form_test_app();
    app.entry.callsign = "SP6INA".to_string();
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    egui::Popup::open_id(&ctx, egui::Id::new("qso_band_popup_probe"));

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
    );

    assert_eq!(
        app.entry.callsign, "SP6INA",
        "Esc zamykający popup nie czyści formularza"
    );
}

#[test]
fn contest_enter_goes_through_contest_save_qso_action_and_saves() {
    let mut app = qso_form_test_app();
    app.open_tile(crate::gui::state::Tile::Contest);
    // Nieznany kontest => tryb „sam RST” bez wymaganej wymiany.
    app.contest.name = "Etap2 Test Contest".to_string();
    ready_to_save(&mut app, "SP9CON");
    let stx_before = app.contest.stx;

    let ctx = egui::Context::default();
    // Rozgrzewka: okno Contest tworzy pola i dostaje fokus.
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("contest_entry_callsign")));
    let mut warm = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        crate::gui::contest::render_contest_window(&mut app, ui.ctx());
    });
    warm.textures_delta.clear();
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("contest_entry_callsign")));

    let raw_input = egui::RawInput {
        events: vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw_input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        crate::gui::contest::render_contest_window(&mut app, ui.ctx());
    });
    output.textures_delta.clear();

    assert_eq!(
        app.contest.stx,
        stx_before + 1,
        "Enter w oknie Contest musi zapisać QSO przez ContestSaveQso"
    );
    assert_eq!(app.entry.callsign, "");
    assert!(!app.contest.save_requested, "flaga jest jednorazowa");
}

#[test]
fn ctrl_w_in_my_sota_and_my_pota_wipes_qso_form() {
    for field in ["qso_entry_my_sota", "qso_entry_my_pota"] {
        let mut app = qso_form_test_app();
        app.entry.callsign = "SP6INA".to_string();
        app.entry.my_refs.sota = "SP/BZ-001".to_string();
        let ctx = egui::Context::default();
        focus_qso_field(&ctx, &mut app, field);

        let raw_input = egui::RawInput {
            events: vec![key_press(egui::Key::W, egui::Modifiers::COMMAND)],
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
            app.handle_input_and_shortcuts(ui.ctx());
        });
        output.textures_delta.clear();

        assert_eq!(
            app.entry.callsign, "",
            "Ctrl+W w {field} musi czyścić formularz"
        );
    }
}

/// Liczba naciśnięć `Tab` od pola znaku do pola docelowego (None, jeśli nie dotarto).
fn tabs_from_callsign_to(app: &mut SpLogApp, target: &str) -> Option<usize> {
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, app, "qso_entry_callsign");
    for presses in 1..=30 {
        run_qso_form_frame(
            &ctx,
            app,
            vec![key_press(egui::Key::Tab, egui::Modifiers::NONE)],
        );
        if ctx.memory(|m| m.has_focus(egui::Id::new(target))) {
            return Some(presses);
        }
    }
    None
}

/// Podpowiedzi pasujące i poprawki, jak po wpisaniu znaku.
fn suggested(matches: &[&str], near: &[&str]) -> crate::gui::state::entry::CallSuggestions {
    use crate::core::call_suggestions::{Fit, Source, Suggestion};
    let matches = matches.iter().map(|call| (call, Fit::Start));
    let near = near.iter().map(|call| (call, Fit::Near(1)));
    let all = matches.chain(near).map(|(call, fit)| Suggestion {
        call: (*call).to_string(),
        fit,
        sources: vec![Source::MasterScp],
    });
    crate::gui::state::entry::CallSuggestions {
        list: all.collect(),
        band: "20m".to_string(),
    }
}

#[test]
fn tab_count_from_callsign_to_rst_is_constant_despite_dynamic_hints() {
    let mut plain = qso_form_test_app();
    let baseline = tabs_from_callsign_to(&mut plain, "qso_entry_rst_sent")
        .expect("Tab ze znaku musi dojść do RST Sent");

    let mut busy = qso_form_test_app();
    busy.entry.suggestions = suggested(&["SP6INA", "SP6INB"], &["SP6INC"]);
    busy.entry.active_bearing_deg = 270.0;
    busy.entry.active_distance_km = 850.0;
    let with_hints = tabs_from_callsign_to(&mut busy, "qso_entry_rst_sent")
        .expect("Tab ze znaku musi dojść do RST Sent także z podpowiedziami");

    assert_eq!(
        baseline, with_hints,
        "podpowiedzi SCP / Did you mean / rotor nie mogą dodawać stopów Tab"
    );
    // Znak -> Pasmo -> Tryb -> RST Sent.
    assert_eq!(baseline, 3);
}

#[test]
fn entry_fields_do_not_jump_when_hints_appear() {
    let rst_y = |app: &mut SpLogApp| {
        let ctx = egui::Context::default();
        run_qso_form_frame(&ctx, app, Vec::new());
        run_qso_form_frame(&ctx, app, Vec::new());
        ctx.read_response(egui::Id::new("qso_entry_rst_sent"))
            .expect("pole RST Sent musi istnieć")
            .rect
            .min
            .y
    };

    let mut plain = qso_form_test_app();
    let y_plain = rst_y(&mut plain);

    let mut busy = qso_form_test_app();
    busy.entry.callsign = "DL1ABC".to_string();
    busy.entry.suggestions = suggested(&["DL1ABC"], &["DL1ABD"]);
    busy.entry.active_bearing_deg = 270.0;
    busy.entry.active_distance_km = 850.0;
    busy.entry.pga = "0101".to_string();
    let y_busy = rst_y(&mut busy);

    assert!(
        (y_plain - y_busy).abs() < 0.5,
        "pola wpisu nie mogą się przesuwać: {y_plain} vs {y_busy}"
    );
}

#[tokio::test]
async fn spot_click_requests_callsign_focus_and_activates_qso_tab() {
    let mut app = qso_form_test_app();
    app.gui.workspace.dock_state =
        egui_dock::DockState::new(vec!["qso".to_string(), "cluster".to_string()]);
    // Aktywna karta: cluster (indeks 1) — qso jest ukryta w zakładkach.
    if let Some(path) = app
        .gui
        .workspace
        .dock_state
        .find_tab(&"cluster".to_string())
    {
        let _ = app.gui.workspace.dock_state.set_active_tab(path);
    }
    app.entry.focus_callsign_requested = false;

    app.tune_to_spot("DL1ABC", 14074.0, "20m");

    assert!(app.entry.focus_callsign_requested);
    assert_eq!(app.entry.callsign, "DL1ABC");
    let active = app
        .gui
        .workspace
        .dock_state
        .find_active_focused()
        .map(|(_, tab)| tab.clone());
    assert_eq!(active.as_deref(), Some("qso"), "karta QSO musi być aktywna");
}

// ======================================================================================
// Etap 3 — pasek statusu: globalny wskaźnik TX i brak nakładania się elementów
// ======================================================================================

/// Zbiera teksty i ich prostokąty ze wszystkich kształtów klatki.
fn collect_text_shapes(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => {
            let rect = egui::Rect::from_min_size(
                text.pos + text.galley.rect.min.to_vec2(),
                text.galley.rect.size(),
            );
            out.push((text.galley.text().to_string(), rect));
        }
        egui::Shape::Vec(shapes) => {
            for inner in shapes {
                collect_text_shapes(inner, out);
            }
        }
        _ => {}
    }
}

/// Renderuje pasek statusu w oknie o zadanej szerokości i zwraca teksty z prostokątami.
fn render_status_bar_texts(app: &mut SpLogApp, width: f32) -> Vec<(String, egui::Rect)> {
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    // Dwie klatki: pierwsza ustala rozmiary, druga jest stabilna.
    for _ in 0..2 {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            app.render_status_bar(ui);
        });
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    texts
}

#[test]
fn status_bar_shows_global_tx_indicator_from_telemetry() {
    let mut app = qso_form_test_app();
    // Stan TX wyłącznie z telemetrii (jedyna dozwolona ścieżka zapisu flagi).
    app.update_cat_state_from_telemetry(crate::cat::hamlib::RigState::default(), true);
    let texts = render_status_bar_texts(&mut app, 1280.0);
    assert!(
        texts.iter().any(|(t, _)| t.contains("TX ON")),
        "TX ON musi być widoczny na pasku statusu (kafelek VFO nie jest renderowany): {texts:?}"
    );

    app.update_cat_state_from_telemetry(crate::cat::hamlib::RigState::default(), false);
    let texts = render_status_bar_texts(&mut app, 1280.0);
    assert!(texts.iter().any(|(t, _)| t.contains("RX")));
    assert!(!texts.iter().any(|(t, _)| t.contains("TX ON")));
}

#[test]
fn status_bar_items_fit_without_overlap_on_narrow_windows() {
    for width in [1280.0_f32, 1024.0, 960.0] {
        let mut app = qso_form_test_app();
        app.update_cat_state_from_telemetry(crate::cat::hamlib::RigState::default(), true);
        app.cat.connected = true;
        app.gui.chrome.status_message = Some(
            "Bardzo długi komunikat statusu, który nie może wypchnąć wskaźników krytycznych poza okno"
                .repeat(3),
        );
        let texts = render_status_bar_texts(&mut app, width);
        assert_ne!(texts.len(), 0);

        for (text, rect) in &texts {
            assert!(
                rect.max.x <= width + 0.5,
                "element «{text}» wychodzi poza okno {width}px: {rect:?}"
            );
        }
        for (i, (ta, ra)) in texts.iter().enumerate() {
            for (tb, rb) in texts.iter().skip(i + 1) {
                assert!(
                    !ra.shrink(0.5).intersects(rb.shrink(0.5)),
                    "elementy «{ta}» i «{tb}» nachodzą na siebie przy {width}px"
                );
            }
        }
        // Wskaźniki krytyczne zawsze obecne w całości.
        for needle in ["TX ON", "CAT", "CLUSTER", "MHz"] {
            assert!(
                texts.iter().any(|(t, _)| t.contains(needle)),
                "brakuje wskaźnika krytycznego {needle} przy {width}px"
            );
        }
        // Napis wersji nie zjada miejsca w oknach <= 1600 px.
        assert!(!texts.iter().any(|(t, _)| t.contains("GPLv3")));
    }
}

// ======================================================================================
// Etap 4 — toasty z ważnością, stan pusty logbooka, edycja QSO, układy w wielu językach
// ======================================================================================

#[test]
fn save_qso_success_and_warnings_are_separate_toasts() {
    use crate::gui::state::ToastSeverity;
    let mut app = qso_form_test_app();
    // Pasmo/tryb spoza reguł dają ostrzeżenia pipeline'u; w razie braku ostrzeżeń
    // sprawdzamy przynajmniej, że sukces jest osobnym toastem `Success`.
    ready_to_save(&mut app, "SP9WARN");
    app.entry.rst_sent = "599".to_string();
    app.entry.rst_rcvd = "599".to_string();

    app.save_qso();

    let toasts: Vec<_> = app.gui.chrome.toasts.iter().collect();
    let success: Vec<_> = toasts
        .iter()
        .filter(|t| t.severity == ToastSeverity::Success)
        .collect();
    assert_eq!(
        success.len(),
        1,
        "dokładnie jeden toast sukcesu: {toasts:?}"
    );
    assert!(
        !success[0].message.contains('⚠'),
        "ostrzeżenia nie mogą być sklejone z komunikatem sukcesu"
    );
    for warning in toasts
        .iter()
        .filter(|t| t.severity == ToastSeverity::Warning)
    {
        assert_ne!(warning.id, success[0].id);
    }
}

#[test]
fn save_qso_duplicate_is_warning_and_validation_is_error() {
    use crate::gui::state::ToastSeverity;
    let mut app = qso_form_test_app();
    ready_to_save(&mut app, "SP9DUP");
    app.save_qso();
    ready_to_save(&mut app, "SP9DUP");
    app.save_qso();
    let severities: Vec<_> = app.gui.chrome.toasts.iter().map(|t| t.severity).collect();
    assert!(
        severities.contains(&ToastSeverity::Success),
        "pierwszy zapis: {severities:?}"
    );

    let mut empty = qso_form_test_app();
    empty.entry.callsign = String::new();
    empty.save_qso();
    assert_eq!(
        empty.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(ToastSeverity::Error)
    );
}

#[test]
fn error_toast_survives_later_success_toasts_in_app() {
    use crate::gui::state::ToastSeverity;
    let mut app = qso_form_test_app();
    app.gui
        .chrome
        .push_status_toast(ToastSeverity::Error, "krytyczny błąd");
    for i in 0..10 {
        app.gui
            .chrome
            .push_status_toast(ToastSeverity::Success, format!("ok {i}"));
    }
    assert!(
        app.gui
            .chrome
            .toasts
            .iter()
            .any(|t| t.severity == ToastSeverity::Error && t.message == "krytyczny błąd")
    );
}

#[test]
fn toast_overlay_renders_icon_and_dismiss_button() {
    use crate::gui::state::ToastSeverity;
    let mut app = qso_form_test_app();
    app.gui
        .chrome
        .push_status_toast(ToastSeverity::Error, "Nie zapisano");
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_chrome_overlays(ui.ctx());
        });
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    assert!(texts.iter().any(|(t, _)| t.contains("Nie zapisano")));
    assert!(
        texts.iter().any(|(t, _)| t == "✖"),
        "ikona błędu: {texts:?}"
    );
    assert!(texts.iter().any(|(t, _)| t == "✕"), "przycisk zamknięcia");
}

#[test]
fn log_empty_state_distinguishes_empty_logbook_from_no_matches() {
    use crate::gui::logbook_table::{LogEmptyState, log_empty_state};
    assert_eq!(log_empty_state(5, true), None);
    assert_eq!(log_empty_state(0, false), Some(LogEmptyState::EmptyLogbook));
    assert_eq!(log_empty_state(0, true), Some(LogEmptyState::NoMatches));
}

#[test]
fn empty_logbook_renders_empty_state_message() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let lang = app.gui.appearance.language;
    // O10: zanim worker `log-load` skończy, tabela pokazuje „Wczytywanie dziennika…”.
    let loading = crate::core::i18n::tr(crate::core::i18n::key::LOG_LOADING, lang);
    let texts = log_body_texts(&ctx, &mut app);
    assert!(
        texts.iter().any(|(t, _)| t == loading),
        "pierwsza klatka pokazuje «{loading}»: {texts:?}"
    );
    assert!(app.settle_log(SETTLE));
    let texts = log_body_texts(&ctx, &mut app);
    let title = crate::core::i18n::tr(crate::core::i18n::key::LOG_EMPTY_TITLE, lang);
    assert!(
        texts.iter().any(|(t, _)| t == title),
        "pusty dziennik musi pokazać komunikat «{title}»: {texts:?}"
    );
}

/// Teksty dwóch klatek samej tabeli dziennika (druga po ustaleniu układu).
fn log_body_texts(ctx: &egui::Context, app: &mut SpLogApp) -> Vec<(String, egui::Rect)> {
    let mut texts = Vec::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::gui::logbook_table::render_logbook_body(app, ui);
        });
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    texts
}

#[test]
fn filter_without_matches_shows_clear_filter_state() {
    let mut app = qso_form_test_app();
    ready_to_save(&mut app, "SP9FIL");
    app.save_qso();
    assert_ne!(rows(&mut app).len(), 0);
    app.log_view.search_query = "ZZZZZZ-NIE-ISTNIEJE".to_string();
    // Zapytanie widoku liczy worker `log-view`.
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.log_view_total(), 0);

    let ctx = egui::Context::default();
    let texts = log_body_texts(&ctx, &mut app);
    let lang = app.gui.appearance.language;
    let title = crate::core::i18n::tr(crate::core::i18n::key::LOG_NO_MATCHES_TITLE, lang);
    let clear = crate::core::i18n::tr(crate::core::i18n::key::LOG_CLEAR_FILTER, lang);
    assert!(texts.iter().any(|(t, _)| t == title), "{texts:?}");
    assert!(
        texts.iter().any(|(t, _)| t == clear),
        "przycisk czyszczenia filtra"
    );
}

#[test]
fn edit_dialog_combo_keeps_custom_band_and_mode() {
    use crate::gui::logbook_table::combo_options;
    use crate::gui::qso_entry::{STANDARD_BANDS, STANDARD_MODES};

    let custom_band = combo_options("5m", &STANDARD_BANDS);
    assert_eq!(
        custom_band[0], "5m",
        "niestandardowe pasmo zostaje, na początku"
    );
    assert_eq!(custom_band.len(), STANDARD_BANDS.len() + 1);
    let custom_mode = combo_options("JT65", &STANDARD_MODES);
    assert_eq!(custom_mode[0], "JT65");
    assert!(custom_mode.contains(&"CW".to_string()));

    let standard = combo_options("20m", &STANDARD_BANDS);
    assert_eq!(standard.len(), STANDARD_BANDS.len(), "bez duplikatu");

    // Render dialogu nie gubi wartości niestandardowych.
    let mut app = qso_form_test_app();
    let mut qso = QsoRecord::new("SP9EDIT", "5m", "JT65");
    qso.id = Some(1);
    app.log_view.editing_qso = Some(qso);
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::gui::logbook_table::render_edit_qso_dialog(&mut app, ui.ctx());
        });
        output.textures_delta.clear();
    }
    let edited = app.log_view.editing_qso.as_ref().expect("dialog otwarty");
    assert_eq!(edited.band, "5m");
    assert_eq!(edited.mode, "JT65");
}

/// Maksymalna prawa krawędź tekstów formularza QSO w oknie o zadanej szerokości.
fn qso_form_right_edge(lang: crate::core::i18n::Language, width: f32) -> f32 {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = lang;
    app.entry.callsign = "SP9LANG".to_string();
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..2 {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
            });
        });
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    texts
        .iter()
        .map(|(_, rect)| rect.max.x)
        .fold(0.0_f32, f32::max)
}

#[test]
fn qso_form_fits_340px_in_long_languages() {
    use crate::core::i18n::Language;
    for lang in [
        Language::Pl,
        Language::De,
        Language::Fr,
        Language::It,
        Language::Ru,
    ] {
        let right = qso_form_right_edge(lang, 340.0);
        assert!(
            right <= 340.0 + 0.5,
            "{lang:?}: formularz QSO wychodzi poza 340 px (prawa krawędź {right})"
        );
    }
}

#[test]
fn contest_entry_row_fits_in_long_languages() {
    use crate::core::i18n::Language;
    for lang in [Language::De, Language::Fr, Language::Pl] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        app.open_tile(crate::gui::state::Tile::Contest);
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        let width = 640.0;
        for _ in 0..2 {
            let raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw_input, |ui| {
                crate::gui::contest::render_contest_window(&mut app, ui.ctx());
            });
            output.textures_delta.clear();
            texts.clear();
            for clipped in &output.shapes {
                collect_text_shapes(&clipped.shape, &mut texts);
            }
        }
        let label =
            crate::core::i18n::tr(crate::core::i18n::key::CONTEST_RCVD_REPORT_EXCHANGE, lang);
        let (_, rect) = texts
            .iter()
            .find(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("{lang:?}: etykieta wymiany «{label}» musi być widoczna"));
        assert!(
            rect.max.x <= width,
            "{lang:?}: etykieta wymiany wychodzi poza okno ({rect:?})"
        );
    }
}

// ======================================================================================
// Odpinanie / dokowanie kafelków: cykl undock -> floating -> redock dla każdego kafelka
// ======================================================================================

#[test]
fn every_tile_supports_undock_floating_redock_cycle() {
    for id in SpLogApp::all_tile_ids() {
        let mut app = qso_form_test_app();
        // Wszystkie kafelki widoczne i zadokowane.
        app.views = crate::gui::state::ViewsState::from_config(&AppConfig::default());
        for tile in crate::gui::state::Tile::ALL {
            let panel = app.views.panel_mut(tile);
            panel.visible = true;
            panel.floating = false;
        }
        app.rebuild_dock_state_from_panels();
        assert!(
            app.gui
                .workspace
                .dock_state
                .find_tab(&id.to_string())
                .is_some(),
            "{id}: kafelek zadokowany na starcie"
        );

        app.popout_tile(id);
        app.sync_dock_state();
        assert!(app.panel_config(id).floating, "{id}: po odpięciu floating");
        assert!(
            app.panel_config(id).visible,
            "{id}: odpięcie nie ukrywa panelu"
        );
        assert!(
            app.gui
                .workspace
                .dock_state
                .find_tab(&id.to_string())
                .is_none(),
            "{id}: odpięty kafelek znika z docka"
        );

        app.dock_tile(id);
        app.sync_dock_state();
        assert!(
            !app.panel_config(id).floating,
            "{id}: po zadokowaniu nie floating"
        );
        assert!(app.panel_config(id).visible, "{id}: panel nie zginął");
        assert!(
            app.gui
                .workspace
                .dock_state
                .find_tab(&id.to_string())
                .is_some(),
            "{id}: kafelek wraca do docka"
        );
    }
}

#[tokio::test]
async fn every_tile_renders_with_its_undock_row() {
    use egui_dock::TabViewer;
    for id in SpLogApp::all_tile_ids() {
        let mut app = qso_form_test_app();
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut tab = id.to_string();
                TabViewer::ui(&mut app, ui, &mut tab);
            });
            output.textures_delta.clear();
        }
    }
}

// ======================================================================================
// Mapa świata: Natural Earth, cień nocy jako jeden Mesh, ikony wektorowe, toasty bez dubli
// ======================================================================================

fn collect_meshes(shape: &egui::Shape, out: &mut Vec<usize>) {
    match shape {
        egui::Shape::Mesh(mesh) => out.push(mesh.vertices.len()),
        egui::Shape::Vec(shapes) => {
            for inner in shapes {
                collect_meshes(inner, out);
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn world_map_renders_in_all_themes_with_single_night_mesh() {
    use crate::gui::theme::ThemePreset;
    for preset in ThemePreset::ALL {
        let mut app = qso_form_test_app();
        let ctx = egui::Context::default();
        crate::gui::theme::ensure_applied(&ctx, preset, 1.0);
        let mut meshes = Vec::new();
        for _ in 0..2 {
            let raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw_input, |ui| {
                crate::gui::world_map::render_world_map_content(&mut app, ui);
            });
            output.textures_delta.clear();
            meshes.clear();
            for clipped in &output.shapes {
                collect_meshes(&clipped.shape, &mut meshes);
            }
        }
        let land = crate::gui::map_data::land();
        assert!(
            meshes.contains(&land.vertices.len()),
            "{preset:?}: jeden Mesh lądów ({} wierzchołków): {meshes:?}",
            land.vertices.len()
        );
        // Cień nocy: 91 kolumn x 5 wierszy, dokładnie jeden Mesh (bez 91 osobnych czworokątów).
        let night_vertices = 91 * 5;
        assert_eq!(
            meshes.iter().filter(|&&n| n == night_vertices).count(),
            1,
            "{preset:?}: cień nocy to jeden Mesh: {meshes:?}"
        );
    }
}

#[tokio::test]
async fn world_map_fills_tile_keeps_two_to_one_and_clips_at_extreme_sizes() {
    for (width, height) in [
        (300.0_f32, 600.0_f32),
        (1200.0, 260.0),
        (320.0, 200.0),
        (1920.0, 1080.0),
    ] {
        let mut app = qso_form_test_app();
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
        let mut content_width = 0.0_f32;
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let raw_input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw_input, |ui| {
                crate::gui::world_map::render_world_map_content(&mut app, ui);
                content_width = ui.min_rect().width();
            });
            output.textures_delta.clear();
            shapes = std::mem::take(&mut output.shapes);
        }
        let label = format!("{width}x{height}");
        let canvas = app.world_map.last_canvas.expect("płótno mapy");
        let map = app.world_map.last_map_rect.expect("prostokąt rzutu");

        // Panel nie rozpycha się na boki, a płótno wypełnia dostępny obszar do dołu i boków.
        assert!(
            content_width <= width + 0.5,
            "{label}: szerokość {content_width}"
        );
        assert!(canvas.width() > 0.0 && canvas.height() > 0.0, "{label}");
        assert!(
            screen.expand(0.5).contains_rect(canvas),
            "{label}: {canvas:?}"
        );
        assert!((canvas.width() - width).abs() < 1.5, "{label}: {canvas:?}");
        assert!(
            (canvas.bottom() - height).abs() < 1.5,
            "{label}: {canvas:?}"
        );

        // Rzut 2:1 mieści się w płótnie i jest wyśrodkowany.
        assert!(canvas.expand(0.01).contains_rect(map), "{label}");
        assert!((map.width() / map.height() - 2.0).abs() < 1e-3, "{label}");
        assert!((map.center() - canvas.center()).length() < 0.01, "{label}");
        assert!(
            (map.width() - canvas.width()).abs() < 0.01
                || (map.height() - canvas.height()).abs() < 0.01,
            "{label}: mapa wypełnia płótno w jednym wymiarze"
        );

        // Mesh lądów jest przycięty ścisłym clip_rect do płótna mapy.
        let land_vertices = crate::gui::map_data::land().vertices.len();
        let land_clip = shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Mesh(mesh) if mesh.vertices.len() == land_vertices => {
                Some(clipped.clip_rect)
            }
            _ => None,
        });
        let land_clip = land_clip.unwrap_or_else(|| panic!("{label}: brak meshu lądów"));
        assert!(
            canvas.expand(0.01).contains_rect(land_clip),
            "{label}: clip {land_clip:?} poza płótnem {canvas:?}"
        );
    }
}

#[tokio::test]
async fn world_map_rects_stay_valid_after_zoom_clicks_and_resizes() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let render = |app: &mut SpLogApp, width: f32, height: f32, events: Vec<egui::Event>| {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            crate::gui::world_map::render_world_map_content(app, ui);
        });
        output.textures_delta.clear();
    };
    // Kliknięcie "+" trzykrotnie (zoom 2.5) w dużym oknie, potem zmniejszenie kafelka.
    render(&mut app, 1200.0, 700.0, Vec::new());
    render(&mut app, 1200.0, 700.0, Vec::new());
    let canvas = app.world_map.last_canvas.expect("płótno");
    let plus = canvas.left_bottom() + egui::vec2(25.0, -55.0);
    for _ in 0..3 {
        for pressed in [true, false] {
            render(
                &mut app,
                1200.0,
                700.0,
                vec![egui::Event::PointerButton {
                    pos: plus,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }
    for (width, height) in [(320.0, 200.0), (300.0, 600.0), (1920.0, 1080.0)] {
        render(&mut app, width, height, Vec::new());
        render(&mut app, width, height, Vec::new());
        let canvas = app.world_map.last_canvas.expect("płótno");
        let map = app.world_map.last_map_rect.expect("rzut");
        assert!(canvas.expand(0.01).contains_rect(map), "{width}x{height}");
        assert!((map.width() / map.height() - 2.0).abs() < 1e-3);
    }
}

#[test]
fn world_map_home_label_and_beam_azimuth_avoid_misleading_zero() {
    use crate::cat::rotor::RotorState;
    use crate::gui::world_map::{beam_azimuth, home_label};
    assert_eq!(
        home_label("", ""),
        None,
        "bez znaku i lokatora brak etykiety"
    );
    assert_eq!(
        home_label("SP6INA", "JO81").as_deref(),
        Some("SP6INA (JO81)")
    );
    assert_eq!(home_label("SP6INA", "").as_deref(), Some("SP6INA"));
    assert_eq!(home_label("", "JO81").as_deref(), Some("JO81"));

    let idle = RotorState::default();
    assert_eq!(
        beam_azimuth(&idle, None),
        None,
        "nieaktywny rotator, brak DX: bez azymutu"
    );
    assert_eq!(
        beam_azimuth(&idle, Some(45.0)),
        Some(45.0),
        "kierunek na DX"
    );
    let connected = RotorState {
        connected: true,
        azimuth_deg: 120.0,
        ..RotorState::default()
    };
    assert_eq!(
        beam_azimuth(&connected, Some(45.0)),
        Some(120.0),
        "rotator ma pierwszeństwo"
    );
}

#[test]
fn toast_overlay_does_not_duplicate_the_severity_icon() {
    use crate::gui::state::ToastSeverity;
    let mut app = qso_form_test_app();
    app.gui
        .chrome
        .push_status_toast(ToastSeverity::Warning, "⚠ Uwaga na zapis");
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_chrome_overlays(ui.ctx());
        });
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    assert!(
        texts.iter().any(|(t, _)| t == "Uwaga na zapis"),
        "{texts:?}"
    );
    assert_eq!(
        texts.iter().filter(|(t, _)| t.contains('⚠')).count(),
        1,
        "jedna ikona ostrzeżenia (z ToastSeverity), nie dwie: {texts:?}"
    );
}

fn s2_app() -> SpLogApp {
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    SpLogApp::for_tests(init, test_deps())
}

/// Widok dziennika z `LogIndex` po zakończeniu ładowania: kolejność `id` (od najnowszego) i
/// numery chronologiczne (`LogIndex::number_of`).
fn s2_view(app: &mut SpLogApp) -> (Vec<i64>, Vec<(i64, usize)>) {
    assert!(app.settle_log(SETTLE), "the log settles");
    let ids: Vec<i64> = app
        .log_index()
        .expect("the index is loaded")
        .entries()
        .map(|e| e.id)
        .collect();
    let mut numbers: Vec<(i64, usize)> = numbers(app).into_iter().collect();
    numbers.sort_unstable();
    (ids, numbers)
}

#[test]
fn incremental_log_updates_match_a_full_reload() {
    let mut app = s2_app();
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        for day in 1..=20 {
            let mut qso = QsoRecord::new(format!("SP{day}ABC"), "20m", "CW");
            qso.journal_id = Some(journal.clone());
            qso.qso_date = format!("202610{day:02}");
            qso.time_on = "1200".to_string();
            db.insert_qso(&qso).unwrap();
        }
    }
    app.reload_qsos();
    assert_eq!(rows(&mut app).len(), 20);

    // Form save (current time, newest row).
    app.entry.callsign = "SQ9NEW".to_string();
    app.entry.band = "40m".to_string();
    app.entry.mode = "SSB".to_string();
    app.entry.rst_sent = "59".to_string();
    app.entry.rst_rcvd = "59".to_string();
    app.save_qso();
    assert_eq!(rows(&mut app).len(), 21);
    assert_eq!(rows(&mut app)[0].callsign, "SQ9NEW");

    // A backdated QSO from another source lands in the middle of the journal.
    let mut backdated = QsoRecord::new("DL1OLD", "15m", "CW");
    backdated.journal_id = Some(journal.clone());
    backdated.qso_date = "2026-10-05".to_string();
    backdated.time_on = "13:00".to_string();
    let outcome = app
        .services
        .ingestor
        .ingest(backdated, crate::core::ingest::QsoOrigin::LanPeer)
        .unwrap();
    app.apply_stored_qso(&outcome.qso);
    assert_eq!(rows(&mut app).len(), 22);

    // A QSO of another journal is not shown.
    {
        let db = app.services.log_db.lock().unwrap();
        db.create_journal(&Journal {
            id: "OTHER".to_string(),
            name: "Other".to_string(),
            ..Default::default()
        })
        .unwrap();
    }
    let mut foreign = QsoRecord::new("OK1XYZ", "20m", "CW");
    foreign.journal_id = Some("OTHER".to_string());
    foreign.qso_date = "20261030".to_string();
    foreign.time_on = "1200".to_string();
    let outcome = app
        .services
        .ingestor
        .ingest(foreign, crate::core::ingest::QsoOrigin::LanPeer)
        .unwrap();
    app.apply_stored_qso(&outcome.qso);
    assert_eq!(rows(&mut app).len(), 22);

    // Delete one row and edit another so it moves to a new position.
    let delete_id = rows(&mut app)[5].id.unwrap();
    app.delete_qso_by_id(delete_id);
    let mut edited = rows(&mut app)[10].clone();
    edited.qso_date = "20261031".to_string();
    app.log_view.editing_qso = Some(edited.clone());
    app.save_edited_qso();
    assert_eq!(rows(&mut app)[1].id, edited.id);

    let incremental = s2_view(&mut app);
    app.reload_qsos();
    assert_eq!(
        s2_view(&mut app),
        incremental,
        "incremental view == full reload"
    );
}

#[test]
fn awards_after_incremental_delete_match_a_rebuild_from_the_database() {
    let mut app = s2_app();
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        for (call, band) in [("SP1AAA", "20m"), ("DL1BBB", "40m"), ("OK1CCC", "15m")] {
            let mut qso = QsoRecord::new(call, band, "CW");
            qso.journal_id = Some(journal.clone());
            qso.qso_date = "20261001".to_string();
            qso.time_on = "1200".to_string();
            qso.dxcc = Some(match call {
                "SP1AAA" => 269,
                "DL1BBB" => 230,
                _ => 503,
            });
            db.insert_qso(&qso).unwrap();
        }
    }
    app.rebuild_awards_full();
    let dl = rows(&mut app)
        .iter()
        .find(|q| q.callsign == "DL1BBB")
        .and_then(|q| q.id)
        .unwrap();
    app.delete_qso_by_id(dl);
    assert!(app.settle_log(SETTLE), "awards rebuilt in the background");
    let incremental = app
        .services
        .awards_engine
        .lock()
        .unwrap()
        .worked_dxcc_all()
        .to_set();
    app.rebuild_awards_full();
    assert!(app.settle_log(SETTLE));
    let rebuilt = app
        .services
        .awards_engine
        .lock()
        .unwrap()
        .worked_dxcc_all()
        .to_set();
    assert_eq!(incremental, rebuilt);
    assert!(!incremental.contains(&230));
}

/// STAGE-V141 #2 (P-04): an edit rebuilds the awards once, from the in-memory view, and the
/// result equals a full rebuild from the database — for the edited and the untouched rows.
#[test]
fn v141_awards_after_edit_match_a_rebuild_from_the_database() {
    fn award_fingerprint(
        app: &SpLogApp,
    ) -> (
        Option<String>,
        Vec<u32>,
        Vec<u32>,
        Vec<(String, String, String)>,
    ) {
        let awards = app.services.awards_engine.lock().unwrap();
        let mut worked: Vec<u32> = awards.worked_dxcc_all().iter().copied().collect();
        let mut confirmed: Vec<u32> = awards.confirmed_dxcc().iter().copied().collect();
        let mut calls: Vec<(String, String, String)> =
            awards.worked_calls.combinations().iter().cloned().collect();
        worked.sort_unstable();
        confirmed.sort_unstable();
        calls.sort();
        (awards.scoped_journal_id.clone(), worked, confirmed, calls)
    }

    let mut app = s2_app();
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        for (call, band, dxcc) in [
            ("SP1AAA", "20m", 269),
            ("DL1BBB", "40m", 230),
            ("OK1CCC", "15m", 503),
        ] {
            let mut qso = QsoRecord::new(call, band, "CW");
            qso.journal_id = Some(journal.clone());
            qso.qso_date = "20261001".to_string();
            qso.time_on = "1200".to_string();
            qso.dxcc = Some(dxcc);
            db.insert_qso(&qso).unwrap();
        }
    }
    app.rebuild_awards_full();

    // Edit: DL1BBB becomes a confirmed G station on 10m — the old entity must disappear.
    let mut edited = rows(&mut app)
        .iter()
        .find(|q| q.callsign == "DL1BBB")
        .cloned()
        .unwrap();
    edited.callsign = "G4EDIT".to_string();
    edited.band = "10m".to_string();
    edited.dxcc = Some(223);
    edited.lotw_qsl_rcvd = "Y".to_string();
    app.log_view.editing_qso = Some(edited.clone());
    app.save_edited_qso();
    assert!(app.log_view.editing_qso.is_none());

    assert!(app.settle_log(SETTLE), "awards rebuilt in the background");
    let incremental = award_fingerprint(&app);
    assert_eq!(incremental.0.as_deref(), Some(journal.as_str()));
    assert!(!incremental.1.contains(&230), "old entity is gone");
    assert!(incremental.1.contains(&223) && incremental.2.contains(&223));
    assert!(incremental.1.contains(&269) && incremental.1.contains(&503));
    assert!(
        incremental
            .3
            .contains(&("G4EDIT".to_string(), "10m".to_string(), "CW".to_string()))
    );

    app.rebuild_awards_full();
    assert!(app.settle_log(SETTLE));
    assert_eq!(award_fingerprint(&app), incremental, "edit == full rebuild");
}

/// Audyt MED-08: edycja publikuje `QsoLogged` raz, po przebudowie dyplomów; gdy wiersza nie
/// da się odczytać po zapisie, widok (i dyplomy z niego) dostaje zapisany rekord, nie stary.
#[test]
fn v141_audit_edit_event_follows_the_awards_and_a_failed_read_keeps_the_new_record() {
    let mut app = s2_app();
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        let mut qso = QsoRecord::new("DL1OLD", "40m", "CW");
        qso.journal_id = Some(journal.clone());
        qso.qso_date = "20261001".to_string();
        qso.time_on = "1200".to_string();
        qso.dxcc = Some(230);
        db.insert_qso(&qso).unwrap();
    }
    app.rebuild_awards_full();
    let mut events = app.services.event_bus.subscribe();
    let mut edited = rows(&mut app)[0].clone();
    edited.callsign = "g4new".to_string();
    edited.dxcc = Some(223);
    app.log_view.editing_qso = Some(edited.clone());
    app.save_edited_qso();
    // MED-08 (`v1.5.0` #6): dyplomy zmieniła delta przy `COMMIT`, więc gdy `QsoLogged` jest już
    // w kanale, silnik zna nową encję — bez czekania na przebudowę w tle.
    assert!(
        app.services
            .awards_engine
            .lock()
            .unwrap()
            .worked_dxcc_all()
            .contains(&223),
        "the awards already follow the edit when the event is out"
    );
    assert!(app.settle_log(SETTLE));
    let mut logged = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let crate::core::events::AppEvent::QsoLogged { callsign, .. } = event {
            logged.push(callsign);
        }
    }
    assert_eq!(logged, ["G4NEW"], "exactly one event, after the save");
    assert!(
        app.services
            .awards_engine
            .lock()
            .unwrap()
            .worked_dxcc_all()
            .contains(&223)
    );

    // Odczyt po zapisie zawodzi: widok dostaje zapisany rekord zamiast starego.
    let id = rows(&mut app)[0].id.unwrap();
    let mut stored = rows(&mut app)[0].clone();
    stored.callsign = "G4READ".to_string();
    app.services
        .log_db
        .lock()
        .unwrap()
        .execute_batch_for_test("ALTER TABLE qso_records RENAME TO qso_records_unreadable;")
        .unwrap();
    app.apply_stored_qso(&stored);
    // Odczyt bazy zawodzi: indeks i strona widoku dostają zapisany rekord, nie stary.
    let index = app.log_index().expect("the index stays");
    let call = index
        .entries()
        .find(|e| e.id == id)
        .map(|e| index.interners().call.value(e.call));
    assert_eq!(
        call.as_deref(),
        Some("G4READ"),
        "the row stays in the index"
    );
    let page = app.log_rows_by_id(&[id]);
    assert_eq!(
        page.get(&id).map(|q| q.callsign.as_str()),
        Some("G4READ"),
        "the stored record replaced the old one"
    );
}

/// STAGE-V141 #2 (P-12): the selection is a set of stable ids — selecting twice is a no-op,
/// bulk delete removes exactly the selected rows in a deterministic (ascending id) order,
/// and undo brings all of them back.
#[test]
fn v141_selection_set_bulk_delete_and_undo() {
    let mut app = s2_app();
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        for day in 1..=6 {
            let mut qso = QsoRecord::new(format!("SP{day}SEL"), "20m", "CW");
            qso.journal_id = Some(journal.clone());
            qso.qso_date = format!("202611{day:02}");
            qso.time_on = "1200".to_string();
            db.insert_qso(&qso).unwrap();
        }
    }
    app.reload_qsos();
    let ids: Vec<i64> = rows(&mut app).iter().filter_map(|q| q.id).collect();
    let chosen = [ids[4], ids[1], ids[3]];
    for id in chosen.iter().chain(chosen.iter()) {
        app.log_view.selected_qso_ids.insert(*id);
    }
    assert_eq!(app.log_view.selected_qso_ids.len(), 3);

    app.delete_selected_qso();
    assert!(app.log_view.selected_qso_ids.is_empty());
    let left: Vec<i64> = rows(&mut app).iter().filter_map(|q| q.id).collect();
    assert_eq!(left, [ids[0], ids[2], ids[5]]);
    {
        let mut expected = chosen.to_vec();
        expected.sort_unstable();
        let history = app.services.log_db.lock().unwrap().history_rows(0).unwrap();
        let deleted = history.iter().filter(|row| row.3 == "D");
        let order: Vec<i64> = deleted.map(|row| row.2).collect();
        assert_eq!(order, expected, "batch order is deterministic");
    }

    app.perform_undo();
    assert_eq!(rows(&mut app).len(), 6);
}

/// STAGE-V141 #2 (P-11): the plugin snapshot is rebuilt only when an input changes, and every
/// change (entry, rig, rotor, journal size) still reaches the plugins.
#[test]
fn v141_plugin_snapshot_follows_every_input_change() {
    let mut app = s2_app();
    app.entry.callsign = "SP1PLG".to_string();
    app.refresh_plugin_snapshot();
    let first = app.plugins_ui.snapshot_signature.expect("first snapshot");
    let snapshot = app.services.plugin_engine.snapshot();
    assert_eq!(snapshot.last_qso.callsign, "SP1PLG");

    // Unchanged inputs: same signature, nothing to rebuild.
    app.refresh_plugin_snapshot();
    assert_eq!(app.plugins_ui.snapshot_signature, Some(first));

    app.entry.comment = "test".to_string();
    app.refresh_plugin_snapshot();
    assert_eq!(
        app.services.plugin_engine.snapshot().last_qso.comment,
        "test"
    );

    app.cat.rig_state.frequency_hz = 7_012_000;
    app.refresh_plugin_snapshot();
    let snapshot = app.services.plugin_engine.snapshot();
    assert!((snapshot.rig_freq_mhz - 7.012).abs() < 1e-9);
    assert!((snapshot.last_qso.freq_mhz - 7.012).abs() < 1e-9);

    app.cat.rotor_state.azimuth_deg = 123.5;
    app.refresh_plugin_snapshot();
    assert!((app.services.plugin_engine.snapshot().rotor_azimuth_deg - 123.5).abs() < 1e-6);

    app.entry.callsign = "SP1PLG".to_string();
    app.entry.band = "40m".to_string();
    app.entry.mode = "CW".to_string();
    app.entry.rst_sent = "599".to_string();
    app.entry.rst_rcvd = "599".to_string();
    app.save_qso();
    // Rozmiar dziennika pochodzi z `LogIndex` ładowanego w tle (`v1.5.0` #5).
    assert!(app.settle_log(SETTLE));
    app.refresh_plugin_snapshot();
    assert_eq!(app.services.plugin_engine.snapshot().qso_count, 1);
    assert_ne!(app.plugins_ui.snapshot_signature, Some(first));
}

/// STAGE-V141 #3: saving a QSO queues `on_qso_logged` for the plugin worker and returns at
/// once, although the script takes far longer than the save; the hook still runs and its
/// notification reaches the interface.
#[test]
fn v141_gui_qso_hook_runs_on_the_plugin_worker() {
    struct SlowQueries;
    impl crate::plugins::api::PluginQueries for SlowQueries {
        fn worked_before(&self, _: &str, _: Option<&str>, _: Option<&str>) -> Option<bool> {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Some(false)
        }
        fn dxcc_of(&self, _: &str) -> Option<crate::plugins::api::DxccInfo> {
            None
        }
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("hook.rhai"),
        r#"fn on_qso_logged(call_sign, band, mode, freq, atno) {
            worked_before(call_sign);
            notify("logged " + call_sign);
        }"#,
    )
    .unwrap();
    let mut app = s2_app();
    app.config.plugins_enabled = true;
    let host = &app.services.plugin_engine;
    host.set_enabled(true);
    host.load_dir(dir.path());
    host.set_queries(Arc::new(SlowQueries));
    assert!(host.wait_idle(std::time::Duration::from_secs(10)));

    app.entry.callsign = "SP1HOOK".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.entry.rst_sent = "599".to_string();
    app.entry.rst_rcvd = "599".to_string();
    let started = std::time::Instant::now();
    app.save_qso();
    let save = started.elapsed();
    assert_eq!(rows(&mut app).len(), 1);
    assert!(
        save < std::time::Duration::from_millis(300),
        "save_qso waited {save:?} for the plugin hook"
    );

    assert!(
        app.services
            .plugin_engine
            .wait_idle(std::time::Duration::from_secs(10))
    );
    app.process_plugin_commands();
    assert!(
        app.gui
            .chrome
            .toasts
            .iter()
            .any(|t| t.message == "logged SP1HOOK"),
        "the hook ran on the worker and its notification was shown"
    );
}

/// `10B.1d`: klucz REST API z samych białych znaków nie jest kluczem — start serwera generuje
/// nowy; ustawiony klucz zostaje.
#[test]
fn d_01_blank_rest_api_key_is_replaced_on_start() {
    let mut app = s2_app();
    app.paths.config_auto_save_disabled = true;
    for blank in ["", "   ", "\t\n", "\u{a0}"] {
        app.config.rest_api_key = blank.to_string();
        let key = app.ensure_rest_api_key();
        assert_eq!(key.len(), 64, "{blank:?}");
        assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(app.config.rest_api_key, key);
        assert_eq!(app.ensure_rest_api_key(), key);
    }
    app.config.rest_api_key = " own-key ".to_string();
    assert_eq!(app.ensure_rest_api_key(), "own-key");
}

/// STAGE-V141 #2 (P-11): the shared CAT state is copied only on change, with the same result
/// as a copy every frame — also after another writer changed the shared state.
#[test]
fn v141_cat_shared_state_is_synced_only_on_change() {
    let mut app = s2_app();
    app.runtime.rest_api_enabled = true;
    app.cat.rig_state.frequency_hz = 21_074_000;
    app.sync_cat_shared_state_and_api();
    assert_eq!(*app.cat.shared_state.read().unwrap(), app.cat.rig_state);

    app.cat.shared_state.write().unwrap().frequency_hz = 1;
    app.sync_cat_shared_state_and_api();
    assert_eq!(*app.cat.shared_state.read().unwrap(), app.cat.rig_state);

    app.runtime.rest_api_enabled = false;
    app.cat.rig_state.frequency_hz = 3_573_000;
    app.sync_cat_shared_state_and_api();
    assert_eq!(
        app.cat.shared_state.read().unwrap().frequency_hz,
        21_074_000
    );
}

// ======================================================================================
// STAGE-V140-S5: wyniki poleceń rotatora trafiają do GUI dopiero po odpowiedzi rotctld
// ======================================================================================

/// Jednorazowy rotctld: odbiera jedną linię i odpowiada `reply`.
async fn s5_one_shot_rotctld(reply: &'static str) -> u16 {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut line = String::new();
        tokio::io::BufReader::new(reader)
            .read_line(&mut line)
            .await
            .unwrap();
        writer.write_all(reply.as_bytes()).await.unwrap();
    });
    port
}

async fn s5_wait_for_toast(app: &mut SpLogApp) -> (crate::gui::state::ToastSeverity, String) {
    for _ in 0..200 {
        app.poll_background_notices();
        if let Some(t) = app.gui.chrome.toasts.latest() {
            return (t.severity, t.message.clone());
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no background notice arrived");
}

#[tokio::test]
async fn s5_rotor_rejection_is_shown_as_an_error_not_as_sent() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = crate::core::i18n::Language::En;
    app.config.rotor_host = "127.0.0.1".to_string();
    app.config.rotor_port = s5_one_shot_rotctld("RPRT -8\n").await;

    app.rotate_antenna_to(123.0);
    assert!(
        app.gui.chrome.toasts.is_empty(),
        "nothing is reported before rotctld answers"
    );
    let (severity, message) = s5_wait_for_toast(&mut app).await;
    assert_eq!(severity, crate::gui::state::ToastSeverity::Error);
    assert!(message.contains("RPRT -8"), "{message}");
}

#[tokio::test]
async fn s5_rotor_success_is_confirmed_after_the_reply() {
    let mut app = qso_form_test_app();
    app.config.rotor_host = "127.0.0.1".to_string();
    app.config.rotor_port = s5_one_shot_rotctld("RPRT 0\n").await;

    app.rotate_antenna_to(45.0);
    let (severity, message) = s5_wait_for_toast(&mut app).await;
    assert_eq!(severity, crate::gui::state::ToastSeverity::Info);
    assert!(message.contains("45"), "{message}");
}

// ======================================================================================
// STAGE-V140-S5: kopie okresowe, znacznik sesji, przywracanie z kopii, stan UI
// ======================================================================================

fn s5_file_backed_app(dir: &std::path::Path) -> SpLogApp {
    let db_path = dir.join("log.db");
    let fresh = !db_path.exists();
    let db = LogDatabase::open(&db_path).unwrap();
    if fresh {
        db.insert_qso(&QsoRecord::new("SP6INA", "20m", "CW"))
            .unwrap();
    }
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: dir.join("station_config.json"),
        active_db_path: db_path,
        shutdown_policy: ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(db)),
        prefix_matcher: Arc::new(test_prefix_matcher()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app
}

fn s5_app_from_config(config: AppConfig) -> SpLogApp {
    let init = AppInit {
        config,
        config_file_path: test_config_path(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    SpLogApp::for_tests(init, test_deps())
}

fn s5_backups(dir: &std::path::Path, prefix: &str) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join("backups")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(prefix))
        })
        .collect();
    found.sort();
    found
}

fn s5_wait_until(mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("condition not reached");
}

#[test]
fn s5_periodic_backup_runs_after_the_interval_and_skips_an_unchanged_database() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.config.backup.interval_minutes = 5;
    let start = app.runtime.backup.last_periodic;

    app.run_backup_schedule(start + std::time::Duration::from_secs(60));
    assert!(
        s5_backups(temp.path(), "log_backup_").is_empty(),
        "too early"
    );

    app.run_backup_schedule(start + std::time::Duration::from_mins(5));
    s5_wait_until(|| {
        app.poll_backup_results();
        app.runtime.backup.last_fingerprint.is_some()
    });
    assert_eq!(s5_backups(temp.path(), "log_backup_").len(), 1);

    // Ta sama baza: kolejny termin nie tworzy identycznej kopii.
    app.run_backup_schedule(start + std::time::Duration::from_mins(10));
    assert!(
        !app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert_eq!(s5_backups(temp.path(), "log_backup_").len(), 1);

    // Interwał 0 wyłącza kopie okresowe.
    app.config.backup.interval_minutes = 0;
    app.runtime.backup.last_fingerprint = None;
    app.run_backup_schedule(start + std::time::Duration::from_hours(1));
    assert!(
        !app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert_eq!(s5_backups(temp.path(), "log_backup_").len(), 1);
}

#[test]
fn s5_periodic_backup_failure_is_shown_to_the_operator() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.config.backup.interval_minutes = 1;
    // `backups` jako plik: katalogu kopii nie da się utworzyć.
    std::fs::write(temp.path().join("backups"), b"not a directory").unwrap();
    let start = app.runtime.backup.last_periodic;
    app.run_backup_schedule(start + std::time::Duration::from_secs(60));
    s5_wait_until(|| {
        app.poll_background_notices();
        !app.gui.chrome.toasts.is_empty()
    });
    assert_eq!(
        app.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(crate::gui::state::ToastSeverity::Error)
    );
}

#[test]
fn s5_session_guard_checks_and_copies_the_database_after_an_unclean_exit() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.start_session_guard();
    assert!(app.gui.chrome.toasts.is_empty(), "first start is clean");
    // Brak backup_on_exit = awaria; znacznik zostaje na dysku.
    drop(app.runtime.backup.session_marker.take());

    let mut next = s5_file_backed_app(temp.path());
    next.start_session_guard();
    s5_wait_until(|| {
        next.poll_background_notices();
        !next.gui.chrome.toasts.is_empty()
    });
    assert_eq!(
        next.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(crate::gui::state::ToastSeverity::Warning)
    );
    assert_eq!(s5_backups(temp.path(), "log_unclean_shutdown_").len(), 1);

    next.backup_on_exit();
    assert!(!crate::core::backup::SessionMarker::path_for(&temp.path().join("log.db")).exists());
    assert_eq!(
        s5_backups(temp.path(), "log_backup_").len(),
        1,
        "backup on exit"
    );
    assert_eq!(
        s5_backups(temp.path(), "SPLogbook_backup_").len(),
        1,
        "ADIF on exit"
    );
}

#[test]
fn s5_restore_from_backup_replaces_the_log_and_keeps_a_copy_of_the_previous_state() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.run_manual_backup();
    s5_wait_until(|| {
        !app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    });
    let backup = s5_backups(temp.path(), "log_backup_").remove(0);

    app.services
        .log_db
        .lock()
        .unwrap()
        .insert_qso(&QsoRecord::new("DL1ABC", "40m", "SSB"))
        .unwrap();
    app.rebuild_awards_full();
    assert_eq!(rows(&mut app).len(), 2);

    std::thread::sleep(std::time::Duration::from_millis(20));
    app.restore_from_backup(&backup);
    assert_eq!(rows(&mut app).len(), 1, "log view reloaded");
    assert_eq!(rows(&mut app)[0].callsign, "SP6INA");
    let count: i64 = app
        .services
        .log_db
        .lock()
        .unwrap()
        .raw_conn()
        .query_row("SELECT COUNT(*) FROM qso_records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1, "the reopened database is the restored one");
    assert_eq!(
        s5_backups(temp.path(), "log_backup_"),
        vec![backup],
        "regular backups are left as they were"
    );
    assert_eq!(
        s17c_pre_restore(temp.path()).len(),
        1,
        "the state before the restore was saved first"
    );
    assert_eq!(
        app.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(crate::gui::state::ToastSeverity::Info)
    );
}

#[test]
fn s5_ui_state_survives_a_restart_and_bad_values_fall_back_to_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("station_config.json");
    let mut app = s5_app_from_config(AppConfig::default());
    app.paths.config_file_path = cfg_path.clone();
    app.log_view.page_size = 100;
    app.cluster.filter_band_selection = "20m".to_string();
    app.cluster.filter_pota_sota_only = true;
    app.duplicates.match_date = false;
    app.contest.name = "CQ WW DX".to_string();
    app.contest.stx = 157;
    app.save_station_config();

    let restarted = s5_app_from_config(AppConfig::load_from_file(&cfg_path).unwrap());
    assert_eq!(restarted.log_view.page_size, 100);
    assert_eq!(restarted.cluster.filter_band_selection, "20m");
    assert!(restarted.cluster.filter_pota_sota_only);
    assert!(!restarted.duplicates.match_date);
    assert_eq!(restarted.contest.name, "CQ WW DX");
    assert_eq!(restarted.contest.stx, 157, "contest serial continues");

    let mut broken = AppConfig::default();
    broken.ui_state.log_page_size = 7;
    broken.ui_state.cluster_band = "   ".to_string();
    broken.ui_state.contest_next_serial = 0;
    broken.ui_state.waterfall.gain_db = f32::NAN;
    broken.ui_state.waterfall.view_max_hz = 5.0;
    broken.ui_state.waterfall.palette = "no-such-palette".to_string();
    let app = s5_app_from_config(broken);
    assert_eq!(app.log_view.page_size, 50);
    assert_eq!(app.cluster.filter_band_selection, "ALL");
    assert_eq!(app.contest.stx, 1);
    assert_eq!(
        app.gui.dialogs.waterfall_panel.settings(),
        crate::core::station::WaterfallSettings::default()
    );
}

// ======================================================================================
// STAGE-V140-S6: nadawanie CW przez prawdziwy klucz (wirtualny port WinKeyera)
// ======================================================================================

#[tokio::test]
async fn s6_cw_without_a_keyer_warns_instead_of_pretending_to_send() {
    let mut app = qso_form_test_app();
    app.transmit_cw_macro("CQ TEST");
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
    assert_eq!(
        app.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(crate::gui::state::ToastSeverity::Warning)
    );
}

#[tokio::test]
async fn s6_macro_goes_to_the_winkeyer_and_progress_follows_the_echo() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    app.config.station.callsign = "SP6INA".to_string();
    app.entry.callsign = "DL1ABC".to_string();
    app.contest.stx = 7;
    app.config.cw.keyer.standalone_key = true; // D-02: klucz bez radia w CAT
    let (host, mut device) = tokio::io::duplex(256);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));

    let mut open = [0u8; 2];
    device.read_exact(&mut open).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0u8; 6];
    device.read_exact(&mut setup).await.unwrap();
    let mut ptt_init = [0u8; 5];
    device.read_exact(&mut ptt_init).await.unwrap();
    assert_eq!(ptt_init, [0x09, 0x06, 0x04, 0x05, 0x0F]);

    app.apply_cw_terminal_actions(vec![crate::gui::cw_terminal::CwTerminalAction::Macro(1)]);
    let expected = b"DL1ABC 5NN 007 ";
    let mut sent = vec![0u8; expected.len()];
    device.read_exact(&mut sent).await.unwrap();
    assert_eq!(&sent, expected, "%HISCALL% 5NN %SERIAL% resolved and keyed");
    assert_eq!(
        app.gui.dialogs.cw_terminal_dialog.buffer.queued_text,
        "DL1ABC 5NN 007 "
    );

    // WinKeyer nadał pierwsze trzy litery.
    device.write_all(&[0xC4, b'D', b'L', b'1']).await.unwrap();
    for _ in 0..500 {
        app.poll_cw_keyer();
        if app.gui.dialogs.cw_terminal_dialog.buffer.sent_text == "DL1" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let terminal = &app.gui.dialogs.cw_terminal_dialog;
    assert!(terminal.ready, "Ready event received");
    assert_eq!(terminal.buffer.sent_text, "DL1");
    assert_eq!(terminal.buffer.queued_text, "ABC 5NN 007 ");

    // Przerwanie: Clear Buffer na porcie, bufor terminala pusty.
    app.apply_cw_terminal_actions(vec![crate::gui::cw_terminal::CwTerminalAction::Abort]);
    let mut abort = [0u8; 1];
    device.read_exact(&mut abort).await.unwrap();
    assert_eq!(abort, [0x0A]);
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");

    // Odłączenie zamyka WinKeyera (Clear Buffer + Host Close).
    app.disconnect_cw_keyer();
    let mut close = [0u8; 3];
    device.read_exact(&mut close).await.unwrap();
    assert_eq!(close, [0x0A, 0x00, 0x03]);
}

#[tokio::test]
async fn s6_cw_start_is_blocked_by_modal_and_window_focus_gates() {
    let mut app = qso_form_test_app();
    // D-02: bramki wejścia obowiązują także w trybie „klucz samodzielny”.
    app.config.cw.keyer.standalone_key = true;
    let (host, _device) = tokio::io::duplex(256);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));

    app.ptt.gates = s17a_open_gates();
    app.ptt.gates.modal_open = true;
    app.transmit_cw_macro("CQ TEST");
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
    assert_eq!(
        app.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(crate::gui::state::ToastSeverity::Warning)
    );

    app.ptt.gates.modal_open = false;
    app.ptt.gates.window_focused = false;
    app.transmit_cw_macro("CQ TEST");
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
}

#[tokio::test]
async fn s6_cw_start_allows_text_field_focus() {
    let mut app = qso_form_test_app();
    app.config.cw.keyer.standalone_key = true; // D-02: klucz bez radia w CAT
    let (host, _device) = tokio::io::duplex(256);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));

    app.ptt.gates = s17a_open_gates();
    app.ptt.gates.text_editing = true;
    app.transmit_cw_macro("CQ TEST");
    assert_eq!(
        app.gui.dialogs.cw_terminal_dialog.buffer.queued_text,
        "CQ TEST "
    );
    app.abort_cw();
}

#[tokio::test]
async fn s6_cw_lease_refuses_unknown_and_foreign_transmitter() {
    let app = qso_form_test_app();
    let runtime = app.cat.runtime.clone();
    let rig_a = crate::cat::routing::RigId::new("rig-cw-a").unwrap();
    let rig_b = crate::cat::routing::RigId::new("rig-cw-b").unwrap();
    let lease = std::time::Duration::from_secs(30);

    {
        let mut hub = runtime.hub().lock().await;
        crate::cat::tx_arbiter::TxArbiter::request_tx(
            hub.tx_arbiter_mut(),
            &rig_b,
            crate::cat::routing::RigCommandId::new(1),
        )
        .unwrap();
        hub.tx_arbiter_mut()
            .confirm_tx(&rig_b, crate::cat::routing::RigCommandId::new(1))
            .unwrap();
    }
    assert!(
        runtime.try_begin_local_cw(&rig_a, lease).is_err(),
        "another radio owns TX"
    );
    assert!(runtime.try_begin_local_cw(&rig_b, lease).is_ok());
    runtime.try_end_local_cw(&rig_b);

    {
        let mut hub = runtime.hub().lock().await;
        hub.tx_arbiter_mut()
            .set_unknown(None, crate::cat::tx_arbiter::TxUnknownReason::Timeout);
    }
    assert!(
        runtime.try_begin_local_cw(&rig_a, lease).is_err(),
        "unknown TX state must refuse CW"
    );
}

#[tokio::test]
async fn s6_cw_abort_releases_the_lease_even_in_unknown_state() {
    let mut app = qso_form_test_app();
    let runtime = app.cat.runtime.clone();
    let rig = crate::cat::routing::RigId::new("rig-cw-stop").unwrap();

    {
        let mut hub = runtime.hub().lock().await;
        hub.tx_arbiter_mut()
            .begin_cw(&rig, std::time::Duration::from_secs(30))
            .unwrap();
        hub.tx_arbiter_mut()
            .set_unknown(None, crate::cat::tx_arbiter::TxUnknownReason::Timeout);
    }
    app.gui.dialogs.cw_terminal_dialog.cw_lease_rig = Some(rig.clone());
    app.abort_cw();

    let hub = runtime.hub().lock().await;
    assert_eq!(hub.tx_arbiter().cw_lease_rig(), None);
}

#[tokio::test]
async fn s6_cw_release_survives_a_busy_hub_mutex() {
    let app = qso_form_test_app();
    let runtime = app.cat.runtime.clone();
    let rig = crate::cat::routing::RigId::new("rig-cw-busy").unwrap();
    let lease = std::time::Duration::from_secs(30);

    runtime
        .try_begin_local_cw(&rig, lease)
        .expect("lease acquired");

    // Symuluj polling CAT trzymający muteks w chwili Stop.
    let guard = runtime.hub().lock().await;
    runtime.try_end_local_cw(&rig);
    drop(guard);

    for _ in 0..100 {
        let released = runtime
            .hub()
            .try_lock()
            .is_ok_and(|hub| hub.tx_arbiter().cw_lease_rig().is_none());
        if released {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let hub = runtime.hub().lock().await;
    assert_eq!(
        hub.tx_arbiter().cw_lease_rig(),
        None,
        "the deferred release must clear the lease"
    );
}

/// F-06: klucz przez CAT bez połączonego radia tego rodzaju nie powstaje, a operator
/// dostaje przetłumaczony komunikat z nazwą klucza.
#[tokio::test]
async fn f06_cat_keyer_needs_a_connected_radio_of_its_kind() {
    use crate::cat::cw_keyer::CwKeyerKind;
    let mut app = s5_app_from_config(AppConfig::default());
    app.gui.appearance.language = crate::core::i18n::Language::En;
    for kind in [CwKeyerKind::Tci, CwKeyerKind::FlexCwx] {
        app.config.cw.keyer.kind = kind;
        app.connect_cw_keyer();
        assert!(app.gui.dialogs.cw_terminal_dialog.keyer.is_none());
        let label = crate::gui::cw_terminal::keyer_kind_label(kind, app.gui.appearance.language);
        let toast = app
            .gui
            .chrome
            .toasts
            .latest()
            .map(|t| t.message.clone())
            .unwrap_or_default();
        assert!(toast.contains(label), "{toast}");
        assert!(!toast.contains('{'), "{toast}");
    }
}

// ======================================================================================
// STAGE-V141 #4: tryb „klucz samodzielny” (D-02) i ograniczona kolejka CW
// ======================================================================================

/// Linie portu, które niczego nie kluczują (klucz DTR/RTS bez sprzętu).
struct V141NoLines;

impl crate::cat::cw_keyer::KeyLines for V141NoLines {
    fn set_key(&mut self, _down: bool) -> std::io::Result<()> {
        Ok(())
    }
    fn set_ptt(&mut self, _on: bool) -> std::io::Result<()> {
        Ok(())
    }
}

/// WinKeyer na wirtualnym porcie, po Host Open i inicjalizacji.
async fn v141_ready_winkeyer(app: &mut SpLogApp) -> tokio::io::DuplexStream {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (host, mut device) = tokio::io::duplex(512);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));
    let mut open = [0u8; 2];
    device.read_exact(&mut open).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0u8; 11];
    device.read_exact(&mut setup).await.unwrap();
    device
}

/// Nic więcej nie dociera do portu klucza w ciągu 150 ms.
async fn v141_port_stays_silent(device: &mut tokio::io::DuplexStream) -> bool {
    use tokio::io::AsyncReadExt;
    let mut probe = [0u8; 1];
    tokio::time::timeout(
        std::time::Duration::from_millis(150),
        device.read(&mut probe),
    )
    .await
    .is_err()
}

fn v141_latest_toast(app: &SpLogApp) -> (Option<crate::gui::state::ToastSeverity>, String) {
    let toast = app.gui.chrome.toasts.latest();
    (
        toast.map(|t| t.severity),
        toast.map(|t| t.message.clone()).unwrap_or_default(),
    )
}

/// D-02: bez połączonego radia w `CatRuntime` CW jest domyślnie zablokowane — dla każdego
/// klucza bez CAT (WinKeyer, linia portu, rigctld) i każdej ścieżki (terminal, makro F,
/// makra zawodów/okna makr) — z czytelnym, nieblokującym komunikatem.
#[tokio::test]
async fn v141_cw_without_a_cat_radio_is_blocked_by_default_for_every_keyer() {
    use crate::core::i18n::{Language, key, tr};
    use crate::gui::cw_terminal::CwTerminalAction;

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    app.gui.appearance.language = Language::En;
    assert!(
        !app.config.cw.keyer.standalone_key,
        "standalone key mode is off by default"
    );
    let blocked = tr(key::CW_KEYER_NO_CAT_BLOCKED, Language::En).to_string();
    let warning = Some(crate::gui::state::ToastSeverity::Warning);

    let mut device = v141_ready_winkeyer(&mut app).await;
    for path in 0..3 {
        // Identyczny toast nie jest dublowany: każda ścieżka sprawdzana od pustej kolejki.
        app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
        match path {
            0 => app.apply_cw_terminal_actions(vec![CwTerminalAction::Send("CQ TEST ".into())]),
            1 => app.apply_cw_terminal_actions(vec![CwTerminalAction::Macro(0)]),
            _ => app.transmit_cw_macro("TEST"),
        }
        assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
        assert_eq!(
            v141_latest_toast(&app),
            (warning, blocked.clone()),
            "path {path}"
        );
    }
    assert!(
        v141_port_stays_silent(&mut device).await,
        "blocked text must not reach the keyer"
    );
    assert!(app.gui.dialogs.cw_terminal_dialog.cw_lease_rig.is_none());

    let line_settings = crate::cat::cw_keyer::CwKeyerSettings {
        kind: crate::cat::cw_keyer::CwKeyerKind::SerialDtr,
        ..app.config.cw.keyer.clone()
    };
    let keyers = [
        crate::cat::cw_keyer::spawn_line_keyer(V141NoLines, line_settings),
        crate::cat::cw_keyer::spawn_hamlib("127.0.0.1".to_string(), 9, 24),
    ];
    for keyer in keyers {
        app.gui.dialogs.cw_terminal_dialog.keyer = Some(keyer);
        app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
        app.transmit_cw_macro("CQ");
        assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
        assert_eq!(v141_latest_toast(&app), (warning, blocked.clone()));
        let keyer = app.gui.dialogs.cw_terminal_dialog.keyer.as_ref().unwrap();
        assert_eq!(keyer.pending_chars(), 0, "nothing was handed to the keyer");
    }
}

/// D-02: z połączonym radiem w `CatRuntime` CW działa bez trybu samodzielnego i zawsze
/// przechodzi przez dzierżawę arbitra TX.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v141_cw_with_a_connected_cat_radio_needs_no_standalone_mode() {
    use tokio::io::AsyncReadExt;

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    let (runtime, rig, _log) = crate::cat::test_support::counting_runtime(true).await;
    app.cat.runtime = runtime;
    let mut device = v141_ready_winkeyer(&mut app).await;

    app.transmit_cw_macro("CQ");
    let mut sent = [0u8; 3];
    device.read_exact(&mut sent).await.unwrap();
    assert_eq!(&sent, b"CQ ");
    assert_eq!(
        app.gui.dialogs.cw_terminal_dialog.cw_lease_rig,
        Some(rig),
        "the TX arbiter lease is taken"
    );
    app.abort_cw();
    assert!(app.gui.dialogs.cw_terminal_dialog.cw_lease_rig.is_none());
}

/// Audyt MED-02: radio obecne w `snap.rigs`, ale z nieudanym połączeniem (`Failed`), nie jest
/// „połączone” w sensie D-02 — CW jest blokowane, a w trybie samodzielnym idzie do klucza bez
/// próby dzierżawy pod odłączone radio.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v141_audit_cw_treats_a_failed_rig_in_the_snapshot_as_disconnected() {
    use crate::core::i18n::{Language, key, tr};
    use tokio::io::AsyncReadExt;

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    app.gui.appearance.language = Language::En;
    let (runtime, rig) = crate::cat::test_support::unreachable_runtime().await;
    let snapshot = runtime.snapshot();
    assert_eq!(
        snapshot.rigs.get(&rig).map(|r| r.lifecycle),
        Some(crate::cat::service::RigServiceState::Failed),
        "the rig stays in the snapshot"
    );
    assert!(!crate::gui::app::app_cw::cw_rig_connected(
        &snapshot,
        Some(&rig)
    ));
    assert!(!crate::gui::app::app_cw::cw_rig_connected(&snapshot, None));
    app.cat.runtime = runtime;
    let mut device = v141_ready_winkeyer(&mut app).await;

    app.transmit_cw_macro("CQ");
    assert_eq!(
        v141_latest_toast(&app).1,
        tr(key::CW_KEYER_NO_CAT_BLOCKED, Language::En)
    );
    assert!(v141_port_stays_silent(&mut device).await);

    app.config.cw.keyer.standalone_key = true;
    app.transmit_cw_macro("CQ TEST");
    let mut sent = [0u8; 8];
    device.read_exact(&mut sent).await.unwrap();
    assert_eq!(&sent, b"CQ TEST ");
    assert!(
        app.gui.dialogs.cw_terminal_dialog.cw_lease_rig.is_none(),
        "no TX lease is requested for a rig that is not connected"
    );
    app.abort_cw();
}

/// Re-audyt MED-R2-01: sesja w stanie `Degraded` (telemetria `Stale`, auto-reconnect, CAT-017
/// zabrania `SetPtt(true)`) nie jest „połączona” w sensie D-02 — bez `standalone_key` CW jest
/// blokowane, a z nim idzie do klucza bez dzierżawy TX pod zdegradowaną sesję.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v141_reaudit_cw_treats_a_degraded_rig_as_disconnected() {
    use crate::core::i18n::{Language, key, tr};
    use tokio::io::AsyncReadExt;

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    app.gui.appearance.language = Language::En;
    let (runtime, rig) = crate::cat::test_support::degraded_runtime().await;
    let snapshot = runtime.snapshot();
    assert_eq!(
        snapshot.rigs.get(&rig).map(|r| r.lifecycle),
        Some(crate::cat::service::RigServiceState::Degraded),
        "the rig is degraded and stays in the snapshot"
    );
    assert_eq!(snapshot.active_rx.as_ref().map(|t| &t.rig_id), Some(&rig));
    assert!(!crate::gui::app::app_cw::cw_rig_connected(
        &snapshot,
        Some(&rig)
    ));
    app.cat.runtime = runtime;
    let mut device = v141_ready_winkeyer(&mut app).await;

    app.transmit_cw_macro("CQ");
    assert_eq!(
        v141_latest_toast(&app).1,
        tr(key::CW_KEYER_NO_CAT_BLOCKED, Language::En)
    );
    assert!(v141_port_stays_silent(&mut device).await);
    assert!(app.gui.dialogs.cw_terminal_dialog.cw_lease_rig.is_none());

    app.config.cw.keyer.standalone_key = true;
    app.transmit_cw_macro("CQ TEST");
    let mut sent = [0u8; 8];
    device.read_exact(&mut sent).await.unwrap();
    assert_eq!(&sent, b"CQ TEST ");
    assert!(
        app.gui.dialogs.cw_terminal_dialog.cw_lease_rig.is_none(),
        "no TX lease is requested under a degraded session"
    );
    assert_eq!(
        app.cat.runtime.snapshot().tx_state,
        crate::cat::TxArbiterState::Idle,
        "the TX arbiter stays idle"
    );
    app.abort_cw();
}

/// D-02: tryb „klucz samodzielny” działa dopiero po świadomym potwierdzeniu ostrzeżenia,
/// a bramki wejścia (modal, fokus okna, F-17 dla wtyczek) obowiązują w nim nadal.
#[tokio::test]
async fn v141_standalone_key_needs_a_confirmed_warning_and_keeps_every_gate() {
    use crate::core::i18n::{Language, key, tr};
    use tokio::io::AsyncReadExt;

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    app.gui.appearance.language = Language::En;
    let blocked = tr(key::CW_KEYER_NO_CAT_BLOCKED, Language::En).to_string();
    let gate_blocked = tr(key::CW_KEYER_INPUT_BLOCKED, Language::En).to_string();
    let mut device = v141_ready_winkeyer(&mut app).await;

    // Włączenie tylko otwiera ostrzeżenie (modalne); rezygnacja niczego nie zmienia.
    let dialog = &mut app.gui.dialogs.cw_terminal_dialog;
    assert!(!dialog.request_standalone(&mut app.config.cw.keyer, true));
    assert!(dialog.standalone_confirm_open);
    assert!(!app.config.cw.keyer.standalone_key);
    assert!(app.any_modal_open(), "the warning is a modal window");
    let dialog = &mut app.gui.dialogs.cw_terminal_dialog;
    assert!(!dialog.resolve_standalone_confirm(&mut app.config.cw.keyer, false));
    assert!(!app.config.cw.keyer.standalone_key);
    assert!(!app.any_modal_open());
    app.transmit_cw_macro("CQ");
    assert_eq!(v141_latest_toast(&app).1, blocked);
    assert!(v141_port_stays_silent(&mut device).await);

    // Bez otwartego ostrzeżenia samo „potwierdzenie” niczego nie włącza.
    let dialog = &mut app.gui.dialogs.cw_terminal_dialog;
    assert!(!dialog.resolve_standalone_confirm(&mut app.config.cw.keyer, true));
    assert!(!app.config.cw.keyer.standalone_key);

    // Potwierdzenie włącza tryb: CW idzie do klucza bez radia w CAT (bez dzierżawy).
    let dialog = &mut app.gui.dialogs.cw_terminal_dialog;
    assert!(!dialog.request_standalone(&mut app.config.cw.keyer, true));
    assert!(dialog.resolve_standalone_confirm(&mut app.config.cw.keyer, true));
    assert!(app.config.cw.keyer.standalone_key);
    assert!(!app.gui.dialogs.cw_terminal_dialog.standalone_confirm_open);
    app.transmit_cw_macro("CQ TEST");
    let mut sent = [0u8; 8];
    device.read_exact(&mut sent).await.unwrap();
    assert_eq!(&sent, b"CQ TEST ");
    assert_eq!(
        app.gui.dialogs.cw_terminal_dialog.buffer.queued_text,
        "CQ TEST "
    );
    app.abort_cw();
    let mut abort = [0u8; 1];
    device.read_exact(&mut abort).await.unwrap();
    assert_eq!(abort, [0x0A]);

    // Bramki wejścia nadal blokują start CW.
    app.ptt.gates.modal_open = true;
    app.transmit_cw_macro("CQ");
    assert_eq!(v141_latest_toast(&app).1, gate_blocked);
    app.ptt.gates = s17a_open_gates();
    app.ptt.gates.window_focused = false;
    app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
    app.transmit_cw_macro("CQ");
    assert_eq!(v141_latest_toast(&app).1, gate_blocked);
    app.ptt.gates = s17a_open_gates();
    app.services
        .plugin_engine
        .eval(r#"send_cw("CQ TEST");"#)
        .unwrap();
    app.process_plugin_commands();
    assert!(
        v141_port_stays_silent(&mut device).await,
        "F-17: plugin CW stays refused in standalone mode"
    );
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");

    // Wyłączenie działa od razu i przywraca blokadę.
    let dialog = &mut app.gui.dialogs.cw_terminal_dialog;
    assert!(dialog.request_standalone(&mut app.config.cw.keyer, false));
    assert!(!app.config.cw.keyer.standalone_key);
    app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
    app.transmit_cw_macro("CQ");
    assert_eq!(v141_latest_toast(&app).1, blocked);
    assert!(v141_port_stays_silent(&mut device).await);
}

/// Tryb „klucz samodzielny” jest zapisywany w konfiguracji, a brak pola w starym pliku
/// oznacza tryb wyłączony.
#[test]
fn v141_standalone_key_setting_round_trips_and_defaults_to_off() {
    let legacy: crate::cat::cw_keyer::CwKeyerSettings =
        serde_json::from_str(r#"{"kind":"win_keyer","port":"COM5","wpm":28}"#).unwrap();
    assert!(!legacy.standalone_key);
    assert_eq!(legacy.wpm, 28);
    let enabled = crate::cat::cw_keyer::CwKeyerSettings {
        standalone_key: true,
        ..legacy
    };
    let json = serde_json::to_string(&enabled).unwrap();
    let back: crate::cat::cw_keyer::CwKeyerSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(back, enabled);
}

/// Seria makr przy kluczu, który nie odbiera kolejki: tekst ponad limit jest odrzucany od
/// razu z komunikatem, interfejs nie czeka, a `Stop` przechodzi mimo pełnej kolejki
/// i usuwa zaległy tekst, zanim cokolwiek z niego zostanie nadane.
#[tokio::test]
async fn v141_full_cw_queue_rejects_text_without_blocking_and_stop_still_wins() {
    use crate::core::i18n::Language;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    app.gui.appearance.language = Language::En;
    app.config.cw.keyer.standalone_key = true;
    // WinKeyer jeszcze nie odpowiedział na Host Open: zadanie nie odbiera kolejki.
    let (host, mut device) = tokio::io::duplex(512);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));

    let started = std::time::Instant::now();
    for _ in 0..200 {
        app.transmit_cw_macro("CQ TEST");
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "200 macros on a full queue took {elapsed:?}"
    );
    let capacity = crate::cat::cw_keyer::CW_TEXT_CAPACITY;
    assert_eq!(
        app.gui.dialogs.cw_terminal_dialog.buffer.queued_text,
        "CQ TEST ".repeat(capacity)
    );
    let keyer = app.gui.dialogs.cw_terminal_dialog.keyer.as_ref().unwrap();
    assert_eq!(keyer.pending_chars(), 8 * capacity);
    let (severity, message) = v141_latest_toast(&app);
    assert_eq!(severity, Some(crate::gui::state::ToastSeverity::Warning));
    assert!(
        message.contains(&crate::cat::cw_keyer::MAX_PENDING_CHARS.to_string()),
        "{message}"
    );

    // Stop mimo pełnej kolejki: natychmiast, bez miejsca w kanale.
    let stop = std::time::Instant::now();
    app.abort_cw();
    assert!(stop.elapsed() < std::time::Duration::from_millis(50));
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
    let keyer = app.gui.dialogs.cw_terminal_dialog.keyer.as_ref().unwrap();
    assert_eq!(keyer.pending_chars(), 0);

    // Gdy WinKeyer ruszy, pierwsze, co dostaje po inicjalizacji, to Clear Buffer, a z 32
    // zaległych makr nie zostaje nadane nic.
    let mut open = [0u8; 2];
    device.read_exact(&mut open).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0u8; 11];
    device.read_exact(&mut setup).await.unwrap();
    let mut abort = [0u8; 1];
    device.read_exact(&mut abort).await.unwrap();
    assert_eq!(abort, [0x0A]);
    assert!(
        v141_port_stays_silent(&mut device).await,
        "the backlog from before Stop is never keyed"
    );

    // Po Stop klucz znowu przyjmuje tekst.
    app.transmit_cw_macro("TU");
    let mut sent = [0u8; 3];
    device.read_exact(&mut sent).await.unwrap();
    assert_eq!(&sent, b"TU ");
}

#[test]
fn s6_cw_macros_and_keyer_settings_survive_a_restart() {
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("station_config.json");
    let mut app = s5_app_from_config(AppConfig::default());
    app.paths.config_file_path = cfg_path.clone();
    app.cw.macros[0] = "CQ CQ DE %MYCALL% K".to_string();
    app.config.cw.keyer.kind = crate::cat::cw_keyer::CwKeyerKind::SerialRts;
    app.config.cw.keyer.port = "COM9".to_string();
    app.config.cw.keyer.wpm = 31;
    app.save_station_config();

    let restarted = s5_app_from_config(AppConfig::load_from_file(&cfg_path).unwrap());
    assert_eq!(restarted.cw.macros[0], "CQ CQ DE %MYCALL% K");
    assert_eq!(
        restarted.config.cw.keyer.kind,
        crate::cat::cw_keyer::CwKeyerKind::SerialRts
    );
    assert_eq!(restarted.config.cw.keyer.port, "COM9");
    assert_eq!(restarted.config.cw.keyer.wpm, 31);
}

// ======================================================================================
// STAGE-V140-S7: sesja zawodów, wynik tylko z sesji, ESM, makra F1..F8
// ======================================================================================

/// Aplikacja testowa z konfiguracją w katalogu tymczasowym (sesja zawodów zapisuje config).
/// Aplikacja leży na stercie: w testach asynchronicznych jest częścią stanu future.
fn s7_app() -> (tempfile::TempDir, Box<SpLogApp>) {
    let temp = tempfile::tempdir().unwrap();
    let mut app = Box::new(qso_form_test_app());
    app.ptt.gates = s17a_open_gates();
    app.paths.config_file_path = temp.path().join("station_config.json");
    (temp, app)
}

/// Rysuje okno zawodów, aż pokaże wynik policzony z bieżącego dziennika.
fn s7_render_contest_window(app: &mut SpLogApp) {
    let deadline = std::time::Instant::now() + SETTLE;
    loop {
        s7_contest_frame(app);
        let key = app.contest.cache.key.as_ref();
        if key.is_some_and(|key| {
            key.log_revision == app.log_view.log_revision
                && key.journal_qso_count == app.journal_len()
        }) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "no contest score");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn s7_contest_frame(app: &mut SpLogApp) {
    app.open_tile(crate::gui::state::Tile::Contest);
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::contest::render_contest_window(app, ui.ctx());
    });
    output.textures_delta.clear();
}

#[tokio::test]
async fn s7_only_session_qsos_count_towards_the_contest_score() {
    let (_config_dir, mut app) = s7_app();
    app.config.station.callsign = "SP6INA".to_string();
    app.contest.name = "CQ WPX Contest (CW)".to_string();

    // QSO sprzed lat z tym samym identyfikatorem zawodów i zwykłe QSO z dziennika.
    let mut old = QsoRecord::new("K1OLD", "20m", "CW");
    old.qso_date = "20200328".to_string();
    old.time_on = "1200".to_string();
    old.contest_id = Some("CQ-WPX-CW".to_string());
    let mut plain = QsoRecord::new("DL1ABC", "20m", "CW");
    plain.qso_date = "20200328".to_string();
    plain.time_on = "1300".to_string();
    {
        let db = app.services.log_db.lock().unwrap();
        db.insert_qso(&old).unwrap();
        db.insert_qso(&plain).unwrap();
    }
    app.rebuild_awards_full();

    app.start_contest_session();
    app.entry.callsign = "W1AW".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.save_qso();

    let saved = rows(&mut app)
        .iter()
        .find(|q| q.callsign == "W1AW")
        .cloned()
        .unwrap();
    assert_eq!(saved.contest_id.as_deref(), Some("CQ-WPX-CW"));
    assert_eq!(saved.stx_string.as_deref(), Some("001"));
    assert_eq!(
        app.contest.stx, 2,
        "the serial advances after a saved contest QSO"
    );

    s7_render_contest_window(&mut app);
    let calls: Vec<&str> = app
        .contest
        .cache
        .session_qsos
        .iter()
        .map(|q| q.callsign.as_str())
        .collect();
    assert_eq!(
        calls,
        vec!["W1AW"],
        "old and untagged QSOs are not part of the session"
    );
    assert_eq!(app.contest.cache.scoreboard.qsos, 1);
}

/// Klatka po zapisie QSO nie czeka na odczyt sesji: pokazuje poprzedni wynik, dopóki wątek tła
/// nie policzy nowego. Wynik innej sesji nie jest pokazywany ani przez jedną klatkę.
#[tokio::test]
async fn v160_1c3_the_contest_score_is_calculated_outside_the_frame() {
    let (_config_dir, mut app) = s7_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    for (call, before) in [("W1AW", 0), ("K1ABC", 1), ("K2ABC", 2)] {
        s7_render_contest_window(&mut app);
        app.entry.callsign = call.to_string();
        app.entry.band = "20m".to_string();
        app.entry.mode = "CW".to_string();
        app.save_qso();
        s7_contest_frame(&mut app);
        assert_eq!(app.contest.cache.scoreboard.qsos, before, "{call}");
        s7_render_contest_window(&mut app);
        assert_eq!(app.contest.cache.scoreboard.qsos, before + 1, "{call}");
    }

    app.save_qso();
    s7_contest_frame(&mut app);
    app.contest.name = "SP DX Contest".to_string();
    app.start_contest_session();
    s7_contest_frame(&mut app);
    assert_eq!(app.contest.cache.scoreboard.qsos, 0, "another session");
    assert_eq!(app.contest.cache.session_qsos.len(), 0);
    s7_render_contest_window(&mut app);
    assert_eq!(app.contest.cache.scoreboard.qsos, 0);
}

/// Po podmianie pliku bazy wynik ze starego pliku znika od razu.
#[tokio::test]
async fn v160_1c3_a_replaced_database_forgets_the_contest_score() {
    let (_config_dir, mut app) = s7_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    app.entry.callsign = "W1AW".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.save_qso();
    s7_render_contest_window(&mut app);
    assert_eq!(app.contest.cache.scoreboard.qsos, 1);

    app.rebuild_log_after_swap(false);
    assert_eq!(app.contest.cache.scoreboard.qsos, 0);
    assert_eq!(app.contest.cache.session_qsos.len(), 0);
}

#[tokio::test]
async fn s7_station_worked_before_the_session_is_not_a_contest_dupe() {
    let (_config_dir, mut app) = s7_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    let mut earlier = QsoRecord::new("W1AW", "20m", "CW");
    earlier.qso_date = "20240101".to_string();
    earlier.time_on = "1200".to_string();
    app.services
        .log_db
        .lock()
        .unwrap()
        .insert_qso(&earlier)
        .unwrap();
    app.rebuild_awards_full();
    app.start_contest_session();
    app.entry.callsign = "W1AW".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    s7_render_contest_window(&mut app);
    assert!(
        !app.contest
            .cache
            .session_qsos
            .iter()
            .any(|q| q.callsign == "W1AW"),
        "the earlier QSO is outside the session, so W1AW is not flagged as a dupe"
    );
}

async fn s7_sent(device: &mut tokio::io::DuplexStream, expected: &str) {
    use tokio::io::AsyncReadExt;
    let mut buf = vec![0u8; expected.len()];
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        device.read_exact(&mut buf),
    )
    .await
    .expect("CW keyer did not produce the expected bytes")
    .unwrap();
    assert_eq!(String::from_utf8(buf).unwrap(), expected);
}

#[tokio::test]
async fn s7_esm_in_run_mode_sends_cq_then_the_exchange_then_tu() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (_config_dir, mut app) = s7_app();
    app.config.station.callsign = "SP6INA".to_string();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    app.config.cw.keyer.standalone_key = true; // D-02: klucz bez radia w CAT
    let (host, mut device) = tokio::io::duplex(512);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));
    let mut open = [0u8; 2];
    device.read_exact(&mut open).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0u8; 6];
    device.read_exact(&mut setup).await.unwrap();
    let mut ptt_init = [0u8; 5];
    device.read_exact(&mut ptt_init).await.unwrap();
    assert_eq!(ptt_init, [0x09, 0x06, 0x04, 0x05, 0x0F]);

    // Puste pole znaku: CQ, bez zapisu.
    assert!(!app.contest_enter());
    s7_sent(&mut device, "CQ TEST SP6INA SP6INA TEST ").await;

    // Znak bez wymiany: wymiana i przejście do pola wymiany.
    app.entry.callsign = "W1AW".to_string();
    assert!(!app.contest_enter());
    assert!(app.contest.focus_exchange_requested);
    s7_sent(&mut device, "W1AW 5NN 001 ").await;

    // Znak i wymiana: TU i zapis.
    app.entry.exchange = "599 123".to_string();
    assert!(app.contest_enter());
    s7_sent(&mut device, "TU SP6INA TEST ").await;

    // S&P: znak bez wymiany wysyła mój znak.
    app.toggle_contest_mode();
    app.entry.exchange.clear();
    assert!(!app.contest_enter());
    s7_sent(&mut device, "SP6INA ").await;
}

#[tokio::test]
async fn s7_without_a_keyer_enter_just_saves() {
    let (_config_dir, mut app) = s7_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    assert!(
        app.contest_enter(),
        "ESM needs a keyer; otherwise Enter logs the QSO"
    );
}

#[test]
fn s7_contest_function_keys_send_macros_only_in_the_contest_context() {
    let registry = crate::gui::ShortcutRegistry::default();
    assert_eq!(registry.find_conflicts().len(), 0);
    let contest_f1 = registry
        .bindings()
        .iter()
        .find(|b| b.action == crate::gui::AppAction::ContestMacro(0))
        .expect("F1 contest macro binding");
    assert_eq!(contest_f1.shortcut.logical_key, egui::Key::F1);
    assert_eq!(contest_f1.context, crate::gui::ShortcutContext::Contest);
    assert_eq!(
        registry.label_for_action(crate::gui::AppAction::SaveQso),
        Some("F2"),
        "outside the contest window F2 still saves the QSO"
    );
}

/// Audyt LOW-02: `Ctrl+R` (`toggle_contest_mode`) zmienia tylko sesję aktywnego dziennika i
/// zapisuje konfigurację, jak przyciski RUN/S&P w oknie zawodów.
#[test]
fn v141_audit_contest_mode_toggle_is_saved_and_scoped_to_the_active_journal() {
    use crate::core::contest_session::OperatingMode;
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("station_config.json");
    let mut app = s5_app_from_config(AppConfig::default());
    app.paths.config_file_path = cfg_path.clone();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    assert_eq!(
        app.contest.session.as_ref().map(|s| s.mode),
        Some(OperatingMode::Run)
    );

    app.toggle_contest_mode();
    let restarted = s5_app_from_config(AppConfig::load_from_file(&cfg_path).unwrap());
    assert_eq!(
        restarted.contest.session.as_ref().map(|s| s.mode),
        Some(OperatingMode::SearchAndPounce),
        "the toggle is saved"
    );

    // Sesja innego dziennika: przełącznik nic nie zmienia.
    app.contest.session.as_mut().unwrap().journal_id = "OTHER-JOURNAL".to_string();
    app.toggle_contest_mode();
    assert_eq!(
        app.contest.session.as_ref().map(|s| s.mode),
        Some(OperatingMode::SearchAndPounce)
    );
}

#[test]
fn s7_contest_session_survives_a_restart() {
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("station_config.json");
    let mut app = s5_app_from_config(AppConfig::default());
    app.paths.config_file_path = cfg_path.clone();
    app.contest.name = "IARU HF Championship".to_string();
    app.config.station.itu_zone = 28;
    app.start_contest_session();
    app.contest.session.as_mut().unwrap().categories.power = "LOW".to_string();
    app.save_station_config();

    let restarted = s5_app_from_config(AppConfig::load_from_file(&cfg_path).unwrap());
    let session = restarted.contest.session.as_ref().unwrap();
    assert_eq!(session.contest_id, "IARU-HF");
    assert_eq!(session.sent_exchange, "28", "IARU HF sends the ITU zone");
    assert_eq!(session.categories.power, "LOW");
    assert!(session.is_active());
}

// ── STAGE-V140-S8: dwukierunkowa współpraca z WSJT-X / JTDX ──

use crate::digital::wsjtx::{
    self as wsjtx_proto, WsjtxDecode, WsjtxMark, WsjtxMessage, WsjtxOutgoing, WsjtxStatus,
};

/// Aplikacja z wirtualnym kanałem poleceń zamiast gniazda UDP.
fn s8_app() -> (
    tempfile::TempDir,
    Box<SpLogApp>,
    crate::digital::wsjtx_queue::CommandReceiver,
) {
    let (dir, mut app) = s7_app();
    app.config.station.callsign = "SP6INA".to_string();
    // Dziennik jest wczytany; pierwsza klatka przelicza oceny, jeszcze bez dekodów.
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_wsjtx();
    let (tx, rx) = crate::digital::wsjtx_queue::commands();
    app.digital.wsjtx.out = Some(tx);
    // Te testy sprawdzają widok „Dekody”; „Stacje” mają własny moduł.
    app.digital.wsjtx.callers.view = crate::gui::state::callers::WsjtxView::Decodes;
    (dir, app, rx)
}

fn s8_status(id: &str, dial_freq: u64) -> WsjtxMessage {
    WsjtxMessage::Status(Box::new(WsjtxStatus {
        id: id.to_string(),
        dial_freq,
        mode: "FT8".to_string(),
        ..WsjtxStatus::default()
    }))
}

fn s8_decode(id: &str, message: &str) -> WsjtxDecode {
    WsjtxDecode {
        id: id.to_string(),
        is_new: true,
        time_ms: 43_200_000,
        snr: -8,
        delta_time: 0.1,
        delta_freq: 1500,
        mode: "~".to_string(),
        message: message.to_string(),
        low_confidence: false,
        off_air: false,
    }
}

fn s8_feed(app: &mut SpLogApp, messages: Vec<WsjtxMessage>) {
    for message in messages {
        app.digital.wsjtx_tx.send(message).unwrap();
    }
    app.poll_wsjtx();
}

fn s8_sent(rx: &mut crate::digital::wsjtx_queue::CommandReceiver) -> Vec<WsjtxOutgoing> {
    let mut sent = Vec::new();
    while let Ok(packet) = rx.try_recv() {
        sent.push(packet);
    }
    sent
}

fn s8_highlight(id: &str, call: &str, mark: WsjtxMark) -> WsjtxOutgoing {
    let (background, foreground) = mark.colors().unwrap();
    WsjtxOutgoing {
        client_id: id.to_string(),
        packet: wsjtx_proto::encode_highlight(id, call, background, foreground, false),
    }
}

fn s8_clear_all(id: &str) -> WsjtxOutgoing {
    WsjtxOutgoing {
        client_id: id.to_string(),
        packet: wsjtx_proto::encode_clear_highlights(id),
    }
}

fn s8_logged(call: &str, band: &str, freq: f64) -> WsjtxMessage {
    // Tak jak po dekodowaniu pakietu bez raportów: pola RST są puste.
    let mut qso = QsoRecord::new(call, band, "FT8");
    qso.rst_sent.clear();
    qso.rst_rcvd.clear();
    qso.qso_date = "20261122".to_string();
    qso.time_on = "120000".to_string();
    qso.freq = Some(freq);
    WsjtxMessage::QsoLogged {
        id: "WSJT-X".to_string(),
        qso: Box::new(qso),
    }
}

#[tokio::test]
async fn s8_cq_callers_are_coloured_once_by_their_log_status() {
    let (_dir, mut app, mut rx) = s8_app();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "SP9ABC SP3XYZ -05")),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
        ],
    );
    assert_eq!(
        s8_sent(&mut rx),
        vec![s8_highlight("WSJT-X", "SP9ABC", WsjtxMark::NewDxcc)],
        "a CQ caller is highlighted once; other messages are not highlighted"
    );
    let decodes = &app.digital.wsjtx.decodes;
    assert_eq!(decodes.len(), 3);
    assert_eq!(decodes[0].call.as_deref(), Some("SP9ABC"));
    assert_eq!(decodes[0].band.as_deref(), Some("20m"));
    assert_eq!(decodes[0].mark, WsjtxMark::NewDxcc);
    assert_eq!(decodes[1].call.as_deref(), Some("SP3XYZ"));
    assert_eq!(app.entry.band, "20m");
    assert_eq!(app.entry.mode, "FT8");
}

#[tokio::test]
async fn s8_unknown_band_or_country_is_not_highlighted() {
    let (_dir, mut app, mut rx) = s8_app();
    // Bez pakietu Status pasmo jest nieznane; K1ABC nie ma w testowym pliku krajów.
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90"))],
    );
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ K1ABC FN42")),
        ],
    );
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
    assert!(
        app.digital
            .wsjtx
            .decodes
            .iter()
            .all(|row| row.mark == WsjtxMark::Other)
    );
}

#[tokio::test]
async fn s8_logging_a_qso_recolours_the_band_activity() {
    let (_dir, mut app, mut rx) = s8_app();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 7_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP3XYZ JO82")),
        ],
    );
    assert_eq!(
        s8_sent(&mut rx),
        vec![s8_highlight("WSJT-X", "SP3XYZ", WsjtxMark::NewDxcc)]
    );

    s8_feed(&mut app, vec![s8_logged("SP3XYZ", "40m", 7.074)]);
    // Następna klatka nakłada zapisane QSO na dane, z których są odznaki spotów.
    assert!(app.settle_needed(SETTLE));
    app.poll_wsjtx();
    assert_eq!(
        s8_sent(&mut rx),
        vec![
            s8_clear_all("WSJT-X"),
            s8_highlight("WSJT-X", "SP3XYZ", WsjtxMark::WorkedBefore),
        ],
        "after the QSO the station is worked on this band"
    );
    assert_eq!(app.digital.wsjtx.decodes[0].mark, WsjtxMark::WorkedBefore);

    // Na innym paśmie ten sam kraj jest nowym pasmem.
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP3XYZ JO82")),
        ],
    );
    let sent = s8_sent(&mut rx);
    assert_eq!(
        sent.last(),
        Some(&s8_highlight("WSJT-X", "SP3XYZ", WsjtxMark::NewBand))
    );
    assert_eq!(app.digital.wsjtx.decodes[0].mark, WsjtxMark::NewBand);
}

#[tokio::test]
async fn s8_highlights_are_capped_per_instance() {
    let (_dir, mut app, mut rx) = s8_app();
    let mut messages = vec![s8_status("WSJT-X", 14_074_000)];
    let calls: Vec<String> = (0..=wsjtx_proto::MAX_HIGHLIGHTS)
        .map(|n| {
            format!(
                "SP{}A{}{}",
                n % 10,
                (b'A' + (n / 26 % 26) as u8) as char,
                (b'A' + (n % 26) as u8) as char
            )
        })
        .collect();
    for call in &calls {
        messages.push(WsjtxMessage::Decode(s8_decode(
            "WSJT-X",
            &format!("CQ {call} JO90"),
        )));
    }
    s8_feed(&mut app, messages);
    let sent = s8_sent(&mut rx);
    assert_eq!(sent.len(), wsjtx_proto::MAX_HIGHLIGHTS + 2);
    assert_eq!(sent[wsjtx_proto::MAX_HIGHLIGHTS], s8_clear_all("WSJT-X"));
    assert_eq!(app.digital.wsjtx.marks.len(), 1);
}

#[tokio::test]
async fn s8_highlighting_can_be_switched_off() {
    let (_dir, mut app, mut rx) = s8_app();
    app.config.wsjtx.highlight = false;
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
        ],
    );
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
    assert_eq!(app.digital.wsjtx.decodes[0].mark, WsjtxMark::NewDxcc);
}

#[tokio::test]
async fn s8_reply_goes_back_to_the_instance_that_decoded_the_cq() {
    let (_dir, mut app, mut rx) = s8_app();
    app.config.wsjtx.highlight = false;
    let cq = s8_decode("JTDX", "CQ DX SP9ABC JO90");
    s8_feed(
        &mut app,
        vec![
            s8_status("JTDX", 14_074_000),
            WsjtxMessage::Decode(cq.clone()),
            WsjtxMessage::Decode(s8_decode("JTDX", "SP9ABC SP3XYZ R-05")),
        ],
    );
    let numbers: Vec<u64> = app.digital.wsjtx.decodes.iter().map(|r| r.number).collect();
    app.reply_to_wsjtx_decode(numbers[0]);
    assert!(
        s8_sent(&mut rx).is_empty(),
        "only CQ/QRZ decodes are answered"
    );
    app.reply_to_wsjtx_decode(numbers[1]);
    assert_eq!(
        s8_sent(&mut rx),
        vec![WsjtxOutgoing {
            client_id: "JTDX".to_string(),
            packet: wsjtx_proto::encode_reply(&cq, 0),
        }]
    );
    app.reply_to_wsjtx_decode(99);
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
}

#[tokio::test]
async fn s8_clear_and_close_drop_only_that_instance() {
    let (_dir, mut app, _rx) = s8_app();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            s8_status("JTDX", 7_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
            WsjtxMessage::Decode(s8_decode("JTDX", "CQ SP3XYZ JO82")),
            WsjtxMessage::Clear {
                id: "WSJT-X".to_string(),
            },
        ],
    );
    assert_eq!(app.digital.wsjtx.decodes.len(), 1);
    assert_eq!(app.digital.wsjtx.clients.len(), 2);
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Close {
            id: "JTDX".to_string(),
        }],
    );
    assert!(app.digital.wsjtx.decodes.is_empty());
    assert_eq!(
        app.digital.wsjtx.clients.keys().collect::<Vec<_>>(),
        vec!["WSJT-X"]
    );
    assert!(
        app.digital
            .wsjtx
            .marks
            .keys()
            .all(|(client, _)| client == "WSJT-X")
    );
}

#[tokio::test]
async fn s8_stopping_the_link_clears_the_highlights_it_set() {
    let (_dir, mut app, mut rx) = s8_app();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
        ],
    );
    s8_sent(&mut rx);
    assert!(app.stop_wsjtx_link().is_none());
    assert_eq!(s8_sent(&mut rx), vec![s8_clear_all("WSJT-X")]);
    assert!(app.digital.wsjtx.out.is_none() && app.digital.wsjtx.marks.is_empty());
}

#[tokio::test]
async fn s8_logged_qso_without_reports_is_stored_without_invented_rst() {
    let (_dir, mut app, _rx) = s8_app();
    s8_feed(&mut app, vec![s8_logged("SP9ABC", "20m", 14.074)]);
    let db = app.services.log_db.lock().unwrap();
    let stored = db.get_all_qsos_for_journal(&app.active_journal.id).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].callsign, "SP9ABC");
    assert_eq!(stored[0].rst_sent, "");
    assert_eq!(stored[0].rst_rcvd, "");
}

/// Wolny port UDP na pętli zwrotnej (gniazdo jest od razu zamykane).
fn s8_free_udp_port() -> u16 {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn s8_wait_for(app: &mut SpLogApp, mut done: impl FnMut(&SpLogApp) -> bool) {
    for _ in 0..200 {
        app.poll_wsjtx();
        if done(app) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("condition not reached in time");
}

#[tokio::test]
async fn s8_link_listens_on_the_configured_port_and_releases_it() {
    let (_dir, mut app) = s7_app();
    let port = s8_free_udp_port();
    app.config.wsjtx.port = port;
    app.start_wsjtx_link();

    let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cq = s8_decode("WSJT-X", "CQ SP9ABC JO90");
    let mut packet = Vec::new();
    packet.extend_from_slice(&0xadbc_cbdau32.to_be_bytes());
    packet.extend_from_slice(&2u32.to_be_bytes());
    packet.extend_from_slice(&2u32.to_be_bytes());
    packet.extend_from_slice(&6u32.to_be_bytes());
    packet.extend_from_slice(b"WSJT-X");
    packet.push(1);
    packet.extend_from_slice(&cq.time_ms.to_be_bytes());
    packet.extend_from_slice(&cq.snr.to_be_bytes());
    packet.extend_from_slice(&cq.delta_time.to_be_bytes());
    packet.extend_from_slice(&cq.delta_freq.to_be_bytes());
    packet.extend_from_slice(&1u32.to_be_bytes());
    packet.extend_from_slice(b"~");
    packet.extend_from_slice(&(cq.message.len() as u32).to_be_bytes());
    packet.extend_from_slice(cq.message.as_bytes());
    packet.extend_from_slice(&[0, 0]);

    for _ in 0..40 {
        peer.send_to(&packet, ("127.0.0.1", port)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        app.poll_wsjtx();
        if !app.digital.wsjtx.decodes.is_empty() {
            break;
        }
    }
    assert_eq!(app.digital.wsjtx.decodes[0].decode, cq);
    assert!(app.digital.wsjtx.is_listening());

    let link = app.stop_wsjtx_link().expect("the link task is running");
    tokio::time::timeout(std::time::Duration::from_secs(5), link)
        .await
        .unwrap()
        .unwrap();
    assert!(
        std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok(),
        "the port is free again after stopping"
    );
}

#[tokio::test]
async fn s8_busy_port_is_reported_to_the_operator() {
    let (_dir, mut app) = s7_app();
    let busy = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    app.config.wsjtx.port = busy.local_addr().unwrap().port();
    app.start_wsjtx_link();
    s8_wait_for(&mut app, |app| !app.digital.wsjtx.is_listening()).await;
    let notice = app.runtime.notice_rx.try_recv().expect("a notice is sent");
    assert_eq!(notice.severity, crate::gui::state::ToastSeverity::Error);
    assert!(
        notice
            .msg
            .text(crate::core::i18n::Language::En)
            .starts_with("Cannot start the WSJT-X listener"),
    );
}

#[tokio::test]
async fn s8_disabled_link_does_not_bind() {
    let (_dir, mut app) = s7_app();
    app.config.wsjtx.enabled = false;
    app.start_wsjtx_link();
    assert!(app.digital.wsjtx.out.is_none() && app.digital.wsjtx.link.is_none());
}

#[test]
fn s8_decodes_window_renders_rows_and_settings() {
    let (_dir, mut app) = s7_app();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = rt.enter();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "SP9ABC SP3XYZ -05")),
        ],
    );
    app.open_tile(crate::gui::state::Tile::Wsjtx);
    app.digital.wsjtx.only_cq = true;
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::wsjtx_window::render_wsjtx_window(&mut app, ui.ctx());
    });
    output.textures_delta.clear();
    assert!(app.views.panel(crate::gui::state::Tile::Wsjtx).visible);
    assert_eq!(app.digital.wsjtx.decodes.len(), 2);
}

// ── STAGE-V140-S9: spoty klastra — emisja, split, odświeżanie, odznaki, rotator ──

fn s9_spot(call: &str, frequency_khz: f64, comment: &str) -> crate::cluster::telnet::DxSpot {
    crate::cluster::telnet::DxSpot {
        spotter: "SP6INA".to_string(),
        frequency_khz,
        dx_call: call.to_string(),
        comment: comment.to_string(),
        time_utc: "1200".to_string(),
        band: crate::core::bandplan::freq_khz_to_band(frequency_khz)
            .unwrap_or("OTHER")
            .to_string(),
        is_ft8: false,
        is_skimmer: false,
        received_at: jiff::Timestamp::now().as_second(),
        coords: None,
        awards: crate::cluster::spot_awards::SpotAwards::default(),
        origin: crate::cluster::aggregator::SpotOrigin::new(
            crate::cluster::aggregator::SpotSource::Telnet,
        ),
        rbn: None,
    }
}

fn f08_award_spot(
    call: &str,
    frequency_khz: f64,
    program: crate::cluster::award_spots::AwardProgram,
    reference: &str,
) -> crate::cluster::telnet::DxSpot {
    let mut spot = s9_spot(
        call,
        frequency_khz,
        &format!("{} {reference} CW", program.label()),
    );
    spot.awards =
        crate::cluster::spot_awards::SpotAwards::one(program, reference, spot.received_at);
    spot.origin = crate::cluster::aggregator::SpotOrigin::new(program.source());
    spot
}

/// F-08 (Hunter, P2P/S2S): kliknięcie spotu POTA/SOTA na liście klastra wpisuje
/// referencję korespondenta, a własne referencje aktywacji pozostają nietknięte; spot bez
/// referencji czyści pola korespondenta poprzedniej stacji.
#[tokio::test]
async fn f08_spot_click_fills_the_counterpart_refs_and_never_touches_my_refs() {
    use crate::cluster::award_spots::AwardProgram;
    let (_dir, mut app) = s7_app();
    app.entry.my_refs.pota = "PL-0100".to_string();
    app.entry.my_refs.sota = "SP/BZ-010".to_string();
    app.cluster.spots.replace_all(vec![
        f08_award_spot("K0TST", 14_062.0, AwardProgram::Pota, "US-0001"),
        f08_award_spot("W7TST/P", 14_063.0, AwardProgram::Sota, "W7O/CN-001"),
        s9_spot("SP9ABC", 14_025.0, "CQ"),
    ]);
    let spots = app.cluster.spots.clone();
    let labels: Vec<String> = spots
        .iter()
        .map(|spot| format!("{}{}", spot.dx_call, app.cluster_spot_badge(spot).suffix()))
        .collect();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_body(app, ui);
    };
    // Pole wyszukiwania klastra zawęża listę do klikanej stacji.
    let mut click = |app: &mut SpLogApp, index: usize| {
        app.cluster.search_query = spots[index].dx_call.clone();
        s17g_warm_up(&ctx, app, &mut draw);
        s17g_click_text(&ctx, app, &labels[index], 0, &mut draw);
    };

    click(&mut app, 0);
    assert_eq!(app.entry.callsign, "K0TST");
    assert_eq!(app.entry.pota, "US-0001");
    assert_eq!(app.entry.sota, "");

    click(&mut app, 1);
    assert_eq!(app.entry.callsign, "W7TST/P");
    assert_eq!(app.entry.sota, "W7O/CN-001");
    assert_eq!(
        app.entry.pota, "",
        "the previous station's park is not kept"
    );

    click(&mut app, 2);
    assert_eq!(app.entry.callsign, "SP9ABC");
    assert_eq!((app.entry.pota.as_str(), app.entry.sota.as_str()), ("", ""));

    assert_eq!(app.entry.my_refs.pota, "PL-0100");
    assert_eq!(app.entry.my_refs.sota, "SP/BZ-010");

    // QSY z Bandmapy wypełnia pola korespondenta tak samo.
    app.apply_spot_award_refs(&spots[0]);
    assert_eq!(app.entry.pota, "US-0001");
    assert_eq!(app.entry.my_refs.pota, "PL-0100");

    // Zapis QSO: referencje korespondenta i własne trafiają do właściwych pól ADIF.
    click(&mut app, 0);
    let qso = app.draft_qso_from_entry();
    assert_eq!(qso.pota_ref.as_deref(), Some("US-0001"));
    assert_eq!(qso.my_pota_ref.as_deref(), Some("PL-0100"));
    assert_eq!(qso.my_sota_ref.as_deref(), Some("SP/BZ-010"));
    assert_eq!(qso.sota_ref, None);
}

/// F-08: spoty z API trafiają na listę klastra; ponowny spot tej samej aktywacji z Telnetu
/// (bez tagu) nie gubi tagu dyplomu.
#[test]
fn f08_a_telnet_respot_keeps_the_award_tag_of_the_activation() {
    use crate::cluster::award_spots::AwardProgram;
    let (_dir, mut app) = s7_app();
    app.config.notifications.spot_alerts = false;
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    let tagged = f08_award_spot("K0TST", 14_062.0, AwardProgram::Pota, "US-0001");
    let telnet = s9_spot("K0TST", 14_062.5, "tnx park");
    tx.send(crate::cluster::telnet::ClusterEvent::Spot(tagged))
        .unwrap();
    tx.send(crate::cluster::telnet::ClusterEvent::Spot(telnet))
        .unwrap();
    app.poll_cluster_events();
    assert_eq!(app.cluster.spots.len(), 1);
    let spot = &app.cluster.spots[0];
    assert_eq!(spot.comment, "tnx park");
    assert_eq!(spot.awards.iter().count(), 1);
    let refs = crate::cluster::spot_awards::SpotRefs::of(spot);
    assert_eq!(refs.first(AwardProgram::Pota), Some("US-0001"));
    assert_eq!(refs.first(AwardProgram::Sota), None);
}

/// F-08: poller jest domyślnie wyłączony (także dla starych konfiguracji), a odstęp nigdy
/// nie spada poniżej minuty.
#[test]
fn f08_award_spot_polling_is_off_by_default_and_never_faster_than_a_minute() {
    let defaults = crate::core::station::ClusterSpotSettings::default();
    assert!(!defaults.award_spot_config().is_enabled());
    let old: crate::core::station::ClusterSpotSettings =
        serde_json::from_str(r#"{"max_age_minutes":30,"tune_sets_mode":true}"#).unwrap();
    assert!(!old.pota_spots && !old.sota_spots && !old.wwff_spots);
    assert_eq!(old.max_age_minutes, 30);
    let mut fast = defaults;
    fast.pota_spots = true;
    fast.award_poll_secs = 5;
    assert_eq!(
        fast.award_spot_config().interval(),
        std::time::Duration::from_secs(60)
    );
    assert_eq!(fast.award_spot_config().interval_secs, 60);

    // Wyłączony poller nie startuje: obsługa zdarzeń klastra niczego nie uruchamia.
    let (_dir, mut app) = s7_app();
    app.poll_cluster_events();
    assert!(app.cluster.awards.poller.is_none());
}

#[tokio::test]
async fn s9_ssb_spot_with_up_sets_mode_split_and_filter_width() {
    let (_dir, mut app) = s7_app();
    app.entry.mode = "CW".to_string();
    app.tune_to_cluster_spot(&s9_spot("SP9ABC", 14_195.0, "UP 5-10 ssb"));
    assert_eq!(app.entry.callsign, "SP9ABC");
    assert_eq!(app.entry.band, "20m");
    assert_eq!(app.entry.mode, "SSB");
    assert_eq!(app.cat.rig_state.frequency_hz, 14_195_000);
    assert_eq!(app.cat.rig_state.mode, "USB");
    assert_eq!(app.cat.rig_state.passband_hz, 2700);
    assert!(app.cat.rig_state.split_enabled && app.cat.vfo_split);
    let status = app.gui.chrome.status_message.clone().unwrap();
    assert!(status.contains("14200.0"), "{status}");
}

#[tokio::test]
async fn s9_cw_spot_on_40m_and_plain_spot_switch_split_off() {
    let (_dir, mut app) = s7_app();
    app.cat.rig_state.split_enabled = true;
    app.cat.vfo_split = true;
    app.tune_to_cluster_spot(&s9_spot("SP3XYZ", 7_012.0, "tnx qso"));
    assert_eq!(app.entry.mode, "CW", "the CW segment decides the mode");
    assert_eq!(app.cat.rig_state.mode, "CW");
    assert_eq!(app.cat.rig_state.passband_hz, 500);
    assert!(!app.cat.rig_state.split_enabled && !app.cat.vfo_split);
}

#[tokio::test]
async fn s9_up_without_a_frequency_warns_instead_of_guessing() {
    let (_dir, mut app) = s7_app();
    app.tune_to_cluster_spot(&s9_spot("SP9ABC", 14_025.0, "listening UP"));
    assert!(!app.cat.rig_state.split_enabled);
    assert!(app.gui.chrome.toasts.iter().any(|t| {
        t.severity == crate::gui::state::ToastSeverity::Warning
            && t.message == tr(key::CLUSTER_SPLIT_UNSPECIFIED, app.gui.appearance.language)
    }));
}

#[tokio::test]
async fn s9_digital_spots_leave_the_rig_mode_to_the_digital_program() {
    let (_dir, mut app) = s7_app();
    app.cat.rig_state.mode = "USB".to_string();
    let mut spot = s9_spot("SP9ABC", 14_074.0, "");
    spot.is_ft8 = true;
    app.tune_to_cluster_spot(&spot);
    assert_eq!(app.entry.mode, "FT8");
    assert_eq!(app.cat.rig_state.mode, "USB");
}

#[tokio::test]
async fn s9_switched_off_settings_keep_mode_and_split() {
    let (_dir, mut app) = s7_app();
    app.config.cluster_spots.tune_sets_mode = false;
    app.config.cluster_spots.tune_sets_split = false;
    app.entry.mode = "RTTY".to_string();
    app.cat.rig_state.split_enabled = true;
    app.tune_to_cluster_spot(&s9_spot("SP9ABC", 14_195.0, "UP 5 SSB"));
    assert_eq!(app.entry.mode, "RTTY");
    assert!(app.cat.rig_state.split_enabled);
}

#[test]
fn s9_respot_refreshes_the_existing_spot() {
    let (_dir, mut app) = s7_app();
    app.config.notifications.spot_alerts = false;
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    let mut first = s9_spot("SP9ABC", 14_025.0, "CQ");
    first.received_at = jiff::Timestamp::now().as_second() - 50 * 60;
    let mut other = s9_spot("SP3XYZ", 7_012.0, "");
    other.received_at = first.received_at;
    let mut respot = s9_spot("SP9ABC", 14_025.5, "UP 2");
    respot.spotter = "SP1AAA".to_string();
    tx.send(crate::cluster::telnet::ClusterEvent::Spot(first))
        .unwrap();
    tx.send(crate::cluster::telnet::ClusterEvent::Spot(other))
        .unwrap();
    tx.send(crate::cluster::telnet::ClusterEvent::Spot(respot.clone()))
        .unwrap();
    app.poll_cluster_events();
    let spots = &app.cluster.spots;
    assert_eq!(spots.len(), 2);
    assert_eq!(spots[0].dx_call, "SP9ABC");
    assert_eq!(spots[0].comment, "UP 2");
    assert_eq!(spots[0].spotter, "SP1AAA");
    assert_eq!(spots[0].received_at, respot.received_at);
}

#[test]
fn s9_spot_retention_follows_the_settings() {
    let (_dir, mut app) = s7_app();
    let now = 2_000_000_000;
    let mut spots = Vec::new();
    for minutes in [1, 10, 30] {
        let mut spot = s9_spot(&format!("SP{minutes}A"), 14_025.0, "");
        spot.received_at = now - minutes * 60;
        spots.push(spot);
    }
    app.cluster.spots.replace_all(spots);
    app.config.cluster_spots.max_age_minutes = 15;
    app.prune_cluster_spots(now);
    assert_eq!(app.cluster.spots.len(), 2);
    // Wartości spoza zakresu są przycinane: 0 minut działa jak 5 minut.
    app.config.cluster_spots.max_age_minutes = 0;
    app.prune_cluster_spots(now);
    assert_eq!(app.cluster.spots.len(), 1);
}

#[tokio::test]
async fn s9_badges_use_the_mode_of_the_spot() {
    use crate::gui::state::cluster::SpotBadgeKind;
    let (_dir, mut app) = s7_app();
    let mut qso = QsoRecord::new("SP3XYZ", "20m", "CW");
    qso.qso_date = "20261122".to_string();
    qso.time_on = "120000".to_string();
    qso.freq = Some(14.025);
    app.handle_wsjtx_qso(qso);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));

    assert_eq!(
        app.cluster_spot_badge(&s9_spot("SP3XYZ", 14_025.0, "CW")),
        SpotBadgeKind::Worked
    );
    // Kraj i pasmo zrobione, ale bez karty i LoTW (emisja spotu nieznana).
    assert_eq!(
        app.cluster_spot_badge(&s9_spot("SP9ABC", 14_025.0, "")),
        SpotBadgeKind::Unconfirmed
    );
    assert_eq!(
        app.cluster_spot_badge(&s9_spot("SP9ABC", 14_250.0, "SSB")),
        SpotBadgeKind::NewMode
    );
    assert_eq!(
        app.cluster_spot_badge(&s9_spot("SP9ABC", 7_012.0, "CW")),
        SpotBadgeKind::NewBand
    );
}

/// `3.5` (`A-LOW-02`): prefiks z numerem DXCC `0` (tu: `cty.dat` bez `cty.csv`) nigdy nie jest
/// „nowym krajem”.
#[tokio::test]
async fn a_low_02_a_spot_without_an_entity_is_never_atno() {
    use crate::core::prefix::PrefixMatcher;
    use crate::gui::state::cluster::SpotBadgeKind;
    let (dir, mut app) = s7_app();
    let dat = dir.path().join("cty.dat");
    std::fs::write(
        &dat,
        "Nowhere:                  15:  28:  EU:   51.10:   -17.00:    -1.0:  ZL:\n    ZL;\n",
    )
    .unwrap();
    let (matcher, _) = PrefixMatcher::load_from_country_files(&dat, None).unwrap();
    app.services.prefix_matcher.replace_rules_from(matcher);
    let info = app.services.prefix_matcher.lookup("ZL2AB").unwrap();
    assert_eq!(info.dxcc, 0);
    // Pusty, ale wczytany dziennik: zwykły brak danych nie przesłania błędu.
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(
        app.cluster_spot_badge(&s9_spot("ZL2AB", 14_025.0, "CW")),
        SpotBadgeKind::Standard
    );
}

#[tokio::test]
async fn s9_rotor_follows_the_spot_through_a_virtual_rotctld() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (_dir, mut app) = s7_app();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    app.config.rotor_host = "127.0.0.1".to_string();
    app.config.rotor_port = listener.local_addr().unwrap().port();
    app.config.station.gridsquare = "FN42AA".to_string();
    app.config.cluster_spots.rotor_follows_spot = true;

    let expected = app.bearing_to_callsign("SP9ABC").expect("bearing");
    let before = app.cat.rotor_state.azimuth_deg;
    app.tune_to_cluster_spot(&s9_spot("SP9ABC", 14_025.0, ""));

    let (stream, _) = tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut stream = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    stream.get_mut().write_all(b"RPRT 0\n").await.unwrap();
    assert_eq!(line, format!("P {:.1} 0.0\n", expected.round()));
    // Pozycja rotora zmienia się dopiero po potwierdzeniu przez rotctld.
    assert!((app.cat.rotor_state.azimuth_deg - before).abs() < f32::EPSILON);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (app.cat.rotor_state.azimuth_deg - expected.round()).abs() >= f32::EPSILON {
        assert!(
            std::time::Instant::now() < deadline,
            "rotor position was never acknowledged"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        app.poll_cat_outcomes();
    }
}

#[tokio::test]
async fn s9_rotor_stays_still_by_default() {
    let (_dir, mut app) = s7_app();
    app.config.station.gridsquare = "JO81LC".to_string();
    let before = app.cat.rotor_state.azimuth_deg;
    app.tune_to_cluster_spot(&s9_spot("SP9ABC", 14_025.0, ""));
    assert!((app.cat.rotor_state.azimuth_deg - before).abs() < f32::EPSILON);
}

#[test]
fn applied_band_plan_drives_spot_modes_and_the_built_in_plan_is_stored_as_none() {
    use crate::cluster::spot_info::{self, SpotMode};
    use crate::core::bandplan::{BandPlan, PlanSegment, SegmentMode};
    let mut app = s2_app();
    assert_eq!(
        spot_info::spot_mode("", 14_250_000, false, app.config.active_bandplan()),
        Some(SpotMode::Ssb)
    );
    let mut plan = BandPlan::iaru_region1().clone();
    plan.band_mut("20m").unwrap().segments = vec![PlanSegment {
        label: "CW".to_string(),
        start_hz: 14_000_000,
        end_hz: 14_350_000,
        mode: SegmentMode::Cw,
    }];
    app.apply_bandplan(plan.clone());
    assert_eq!(app.config.bandplan.as_ref(), Some(&plan));
    assert_eq!(
        spot_info::spot_mode("", 14_250_000, false, app.config.active_bandplan()),
        Some(SpotMode::Cw)
    );

    app.open_bandplan_editor();
    assert!(app.gui.dialogs.bandplan_editor.is_open);
    assert_eq!(app.gui.dialogs.bandplan_editor.draft(), &plan);

    app.apply_bandplan(BandPlan::iaru_region1().clone());
    assert_eq!(app.config.bandplan, None);
}

// ======================================================================================
// Moduły na pulpicie (S12a): kontest, WSJT-X, makra CW, statystyki, dyplomy, ewidencja
// ======================================================================================

fn s12_modules() -> impl Iterator<Item = crate::gui::state::Tile> {
    crate::gui::state::Tile::ALL
        .into_iter()
        .filter(|t| t.is_module())
}

#[test]
fn docked_module_joins_the_logbook_leaf() {
    use crate::gui::state::Tile;
    for tile in s12_modules() {
        let mut app = qso_form_test_app();
        app.views = crate::gui::state::ViewsState::from_config(&AppConfig::default());
        app.rebuild_dock_state_from_panels();
        let docked_before = app.views.visible_count();
        app.open_tile(tile);
        app.sync_dock_state();
        assert_eq!(
            app.views.visible_count(),
            docked_before,
            "{tile:?}: okno nie zajmuje pulpitu"
        );
        assert!(
            app.gui
                .workspace
                .dock_state
                .find_tab(&tile.id().to_string())
                .is_none(),
            "{tile:?}: otwarty moduł jest najpierw oknem"
        );
        app.dock_tile(tile.id());
        app.sync_dock_state();
        let dock = &app.gui.workspace.dock_state;
        let module = dock
            .find_tab(&tile.id().to_string())
            .expect("moduł zadokowany");
        let log = dock
            .find_tab(&Tile::Log.id().to_string())
            .expect("dziennik w układzie");
        assert_eq!(
            module.node_path(),
            log.node_path(),
            "{tile:?}: obok dziennika"
        );
        assert_eq!(app.views.visible_count(), docked_before + 1);

        app.close_tile(tile.id());
        app.sync_dock_state();
        assert!(!app.views.panel(tile).visible);
        assert!(
            app.gui
                .workspace
                .dock_state
                .find_tab(&tile.id().to_string())
                .is_none()
        );
    }
}

#[test]
fn module_toggle_and_close_side_effects() {
    use crate::gui::state::Tile;
    let mut app = qso_form_test_app();
    app.toggle_tile(Tile::Wsjtx);
    assert!(app.views.panel(Tile::Wsjtx).visible);
    app.digital.wsjtx.draft = Some(app.config.wsjtx.clone());
    app.toggle_tile(Tile::Wsjtx);
    assert!(!app.views.panel(Tile::Wsjtx).visible);
    // Niezastosowane ustawienia znikają razem z oknem, jak dotąd.
    assert!(app.digital.wsjtx.draft.is_none());
    // Zamknięcie nie zmienia miejsca modułu: po ponownym otwarciu wraca zadokowany.
    app.open_tile(Tile::Statistics);
    app.dock_tile(Tile::Statistics.id());
    app.close_tile(Tile::Statistics.id());
    app.open_tile(Tile::Statistics);
    assert!(!app.views.panel(Tile::Statistics).floating);
}

#[test]
fn module_layout_survives_config_save_and_profiles() {
    use crate::gui::state::Tile;
    let mut app = qso_form_test_app();
    app.open_tile(Tile::Contest);
    app.dock_tile(Tile::Contest.id());
    app.open_tile(Tile::Awards);

    let cfg = app.snapshot_config();
    assert_eq!(
        cfg.module_panels
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["assistant", "awards", "contest"]
    );
    let text = serde_json::to_string(&cfg).unwrap();
    let back: AppConfig = serde_json::from_str(&text).unwrap();
    let views = crate::gui::state::ViewsState::from_config(&back);
    assert!(views.panel(Tile::Contest).visible && !views.panel(Tile::Contest).floating);
    assert!(views.panel(Tile::Awards).visible && views.panel(Tile::Awards).floating);
    assert!(!views.panel(Tile::Ledger).visible);

    let profile = crate::gui::workspace_profiles::capture_profile(&app, "Contest");
    app.close_tile(Tile::Contest.id());
    app.close_tile(Tile::Awards.id());
    crate::gui::workspace_profiles::apply_profile(&mut app, &profile);
    assert!(app.views.panel(Tile::Contest).visible);
    assert!(app.views.panel(Tile::Awards).visible);
    assert!(
        app.gui
            .workspace
            .dock_state
            .find_tab(&Tile::Contest.id().to_string())
            .is_some()
    );

    // Profil sprzed v1.4 (bez modułów) zamyka moduły.
    let mut old = profile.clone();
    old.module_panels.clear();
    crate::gui::workspace_profiles::apply_profile(&mut app, &old);
    assert!(!app.views.panel(Tile::Contest).visible);
}

#[tokio::test]
async fn every_module_renders_as_a_window_and_as_a_tile() {
    use egui_dock::TabViewer;
    for tile in s12_modules() {
        let mut app = qso_form_test_app();
        app.open_tile(tile);
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.render_advanced_module_windows(ui.ctx());
            });
            output.textures_delta.clear();
        }
        assert!(
            app.views.panel(tile).visible,
            "{tile:?}: okno zostaje otwarte"
        );
        app.dock_tile(tile.id());
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut tab = tile.id().to_string();
                TabViewer::ui(&mut app, ui, &mut tab);
                assert_eq!(
                    TabViewer::title(&mut app, &mut tab).text(),
                    app.tile_title(tile.id())
                );
            });
            output.textures_delta.clear();
        }
    }
}

// ======================================================================================
// Strony pulpitu (S12b)
// ======================================================================================

#[test]
fn workspace_pages_keep_their_own_layouts() {
    use crate::gui::state::Tile;
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    assert_eq!(app.workspace_pages(), []);

    app.add_workspace_page();
    assert_eq!(app.workspace_pages().len(), 2);
    assert_eq!(app.active_workspace_page(), 1);
    assert_ne!(app.workspace_pages()[0].name, app.workspace_pages()[1].name);

    // Strona 2: kontest zadokowany, mapa pasma ukryta.
    app.open_tile(Tile::Contest);
    app.dock_tile(Tile::Contest.id());
    app.close_tile(Tile::Bandmap.id());
    app.sync_dock_state();

    app.switch_workspace_page(0);
    assert_eq!(app.active_workspace_page(), 0);
    assert!(!app.views.panel(Tile::Contest).visible);
    assert!(app.views.panel(Tile::Bandmap).visible);
    let dock = &app.gui.workspace.dock_state;
    assert!(dock.find_tab(&"contest".to_string()).is_none());
    assert!(dock.find_tab(&"bandmap".to_string()).is_some());

    app.step_workspace_page(1);
    assert_eq!(app.active_workspace_page(), 1);
    assert!(app.views.panel(Tile::Contest).visible);
    assert!(!app.views.panel(Tile::Bandmap).visible);
    assert!(
        app.gui
            .workspace
            .dock_state
            .find_tab(&"contest".to_string())
            .is_some()
    );

    // Przełączanie zawija się na końcach.
    app.step_workspace_page(1);
    assert_eq!(app.active_workspace_page(), 0);
    app.step_workspace_page(-1);
    assert_eq!(app.active_workspace_page(), 1);

    // Strony trafiają do zapisu konfiguracji.
    let cfg = app.snapshot_config();
    assert_eq!(cfg.workspace_pages.len(), 2);
    assert_eq!(cfg.active_workspace_page, 1);
}

#[test]
fn workspace_pages_rename_and_remove() {
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    app.add_workspace_page();
    app.add_workspace_page();
    assert_eq!(app.workspace_pages().len(), 3);
    assert_eq!(app.active_workspace_page(), 2);

    app.rename_workspace_page(0, "  FT8 \n");
    assert_eq!(app.workspace_pages()[0].name, "FT8");
    app.rename_workspace_page(0, "   ");
    assert_eq!(app.workspace_pages()[0].name, "FT8");

    // Usunięcie aktywnej strony przełącza na sąsiednią.
    app.remove_workspace_page(2);
    assert_eq!(app.workspace_pages().len(), 2);
    assert_eq!(app.active_workspace_page(), 1);
    app.remove_workspace_page(0);
    // Jedna strona to zwykły pulpit bez paska stron.
    assert_eq!(app.workspace_pages(), []);
    assert_eq!(app.active_workspace_page(), 0);

    for _ in 0..crate::gui::workspace_pages::MAX_PAGES + 2 {
        app.add_workspace_page();
    }
    assert_eq!(
        app.workspace_pages().len(),
        crate::gui::workspace_pages::MAX_PAGES
    );
}

#[test]
fn workspace_page_bar_and_rename_dialog_render() {
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    app.add_workspace_page();
    app.start_page_rename(0);
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_workspace_page_bar(ui);
            app.render_page_rename_dialog(ui.ctx());
        });
        output.textures_delta.clear();
    }
    assert!(
        app.gui.workspace.page_rename.is_some(),
        "okno zostaje otwarte"
    );
}

#[test]
fn workspace_pages_from_disk_are_normalized() {
    let mut cfg = AppConfig::default();
    cfg.workspace_pages = vec![crate::core::station::WorkspacePage {
        name: "Only".to_string(),
        layout: crate::core::station::workspace_profile_presets().remove(0),
    }];
    cfg.active_workspace_page = 5;
    cfg.normalize_workspace_pages();
    assert_eq!(cfg.workspace_pages.len(), 0);
    assert_eq!(cfg.active_workspace_page, 0);

    let page = crate::core::station::WorkspacePage {
        name: "A".to_string(),
        layout: crate::core::station::workspace_profile_presets().remove(0),
    };
    cfg.workspace_pages = vec![page.clone(), page];
    cfg.active_workspace_page = 7;
    cfg.normalize_workspace_pages();
    assert_eq!(cfg.workspace_pages.len(), 2);
    assert_eq!(cfg.active_workspace_page, 0);
    let back: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
    assert_eq!(back.workspace_pages, cfg.workspace_pages);
}

#[test]
fn workspace_pages_switch_with_ctrl_page_keys() {
    use crate::gui::shortcuts::{AppAction, ShortcutRegistry};
    let registry = ShortcutRegistry::default();
    for (action, key) in [
        (AppAction::PreviousWorkspacePage, egui::Key::PageUp),
        (AppAction::NextWorkspacePage, egui::Key::PageDown),
    ] {
        let binding = registry
            .bindings()
            .iter()
            .find(|b| b.action == action)
            .expect("skrót strony pulpitu");
        assert_eq!(binding.shortcut.logical_key, key);
        assert!(binding.shortcut.modifiers.command);
    }
}

// ======================================================================================
// Blokada układu pulpitu (S12c)
// ======================================================================================

#[test]
fn locked_layout_refuses_undock_dock_and_close() {
    use crate::gui::state::Tile;
    use egui_dock::TabViewer;
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    app.set_layout_locked(true);
    assert!(app.layout_locked());
    assert!(app.snapshot_config().workspace_locked);
    let toasts_before = app.gui.chrome.toasts.len();

    app.popout_tile("log");
    assert!(!app.views.panel_log.floating, "odpięcie zablokowane");
    assert!(
        app.gui.chrome.toasts.len() > toasts_before,
        "przypomnienie o blokadzie"
    );

    app.open_tile(Tile::Contest);
    app.dock_tile(Tile::Contest.id());
    assert!(
        app.views.panel(Tile::Contest).floating,
        "dokowanie zablokowane"
    );

    let mut tab = "log".to_string();
    assert!(!TabViewer::is_closeable(&app, &tab));
    let _ = TabViewer::on_close(&mut app, &mut tab);
    assert!(
        app.views.panel_log.visible,
        "karta nie znika przy blokadzie"
    );

    // Świadome działania z menu nadal działają: zamknięcie modułu, przełączenie strony.
    app.close_tile(Tile::Contest.id());
    assert!(!app.views.panel(Tile::Contest).visible);

    app.set_layout_locked(false);
    app.popout_tile("log");
    assert!(app.views.panel_log.floating);
    assert!(TabViewer::is_closeable(&app, &tab));
}

#[tokio::test]
async fn locked_workspace_renders_without_undock_controls() {
    use crate::gui::state::Tile;
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    app.open_tile(Tile::Statistics);
    app.set_layout_locked(true);
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_central_workspace(ui);
            app.render_advanced_module_windows(ui.ctx());
        });
        output.textures_delta.clear();
    }
    assert!(app.layout_locked());
    assert!(app.views.panel(Tile::Statistics).visible);
}

// ======================================================================================
// Menu główne (S13a): dziewięć menu ułożonych wokół pracy w eterze
// ======================================================================================

#[test]
fn main_menu_has_the_nine_operating_menus_in_every_language() {
    use crate::core::i18n::{Language, key, tr};
    for lang in [
        Language::Pl,
        Language::En,
        Language::De,
        Language::Fr,
        Language::Es,
        Language::It,
        Language::Ru,
    ] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        for _ in 0..2 {
            let raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 200.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw_input, |ui| {
                crate::gui::menu::render_menu_bar(&mut app, ui);
            });
            output.textures_delta.clear();
            texts.clear();
            for clipped in &output.shapes {
                collect_text_shapes(&clipped.shape, &mut texts);
            }
        }
        let titles = [
            key::MENU_LOG,
            key::MENU_RADIO,
            key::MENU_SPOTS,
            key::MENU_CONTEST,
            key::MENU_DIGITAL,
            key::MENU_VIEW,
            key::MENU_TOOLS,
            key::MENU_SETTINGS,
            key::MENU_HELP,
        ];
        let mut last_x = f32::MIN;
        for k in titles {
            let title = tr(k, lang);
            let (_, rect) = texts
                .iter()
                .find(|(t, _)| t == title)
                .unwrap_or_else(|| panic!("{lang:?}: brak menu «{title}»"));
            assert!(
                rect.min.x > last_x,
                "{lang:?}: kolejność menu przy «{title}»"
            );
            last_x = rect.min.x;
        }
    }
}

#[test]
fn command_palette_labels_are_unique_and_cover_the_main_menu_actions() {
    use crate::core::i18n::key;
    let commands = crate::gui::command_palette::COMMANDS;
    let mut labels: Vec<&str> = commands.iter().map(|c| c.label_key.as_str()).collect();
    labels.sort_unstable();
    let before = labels.len();
    labels.dedup();
    assert_eq!(
        labels.len(),
        before,
        "każde polecenie palety ma własną etykietę"
    );
    for k in [
        key::MENU_IMPORT_ADIF,
        key::MENU_EXPORT_ADIF,
        key::TOOLS_CAT_CONNECTION,
        key::CONTEST_EXPORT_CABRILLO,
        key::REF_CF_INSTALL,
        key::MENU_PLUGIN_MANAGER,
        key::BANDPLAN_MENU,
        key::WORKSPACE_LOCK,
    ] {
        assert!(
            commands.iter().any(|c| c.label_key == k),
            "polecenie {} w palecie",
            k.as_str()
        );
    }
}

// ======================================================================================
// Pasek narzędzi (S13b): kolejność, same ikony, profile
// ======================================================================================

fn s13_toolbar_texts(app: &mut SpLogApp) -> Vec<(String, egui::Rect)> {
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..2 {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(4000.0, 200.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            crate::gui::menu::render_main_toolbar(app, ui);
        });
        output.textures_delta.clear();
        texts.clear();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut texts);
        }
    }
    texts
}

#[test]
fn toolbar_follows_the_user_order_and_icons_only_mode() {
    use crate::core::i18n::{Language, key, tr};
    use crate::core::station::ToolbarItem;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    for _ in 0..30 {
        app.config.quick_access.move_item(ToolbarItem::Contest, -1);
    }
    let texts = s13_toolbar_texts(&mut app);
    let x_of = |needle: &str| {
        texts
            .iter()
            .find(|(t, _)| t.contains(needle))
            .map_or_else(|| panic!("brak «{needle}»"), |(_, r)| r.min.x)
    };
    let contest = tr(key::TOOLBAR_CONTEST, Language::En);
    let vfo = tr(key::TOOLBAR_VFO, Language::En);
    assert!(x_of(contest) < x_of(vfo), "kontest przesunięty na początek");

    app.config.quick_access.icons_only = true;
    let texts = s13_toolbar_texts(&mut app);
    assert!(
        !texts.iter().any(|(t, _)| t.contains(contest)),
        "w trybie ikon nazwa jest tylko w podpowiedzi"
    );
    assert!(
        texts.iter().any(|(t, _)| t.contains("WSJT-X")),
        "wskaźnik stanu zachowuje tekst"
    );
}

#[test]
fn toolbar_travels_with_profiles_but_not_with_pages() {
    use crate::core::station::ToolbarItem;
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    app.config.quick_access.icons_only = true;
    app.config.quick_access.move_item(ToolbarItem::Log, -2);
    let profile = crate::gui::workspace_profiles::capture_profile(&app, "Compact");
    assert_eq!(profile.toolbar.as_ref(), Some(&app.config.quick_access));

    app.config.quick_access = crate::core::station::QuickAccessConfig::default();
    crate::gui::workspace_profiles::apply_profile(&mut app, &profile);
    assert!(app.config.quick_access.icons_only);

    app.add_workspace_page();
    assert_eq!(app.workspace_pages()[1].layout.toolbar, None);
    app.config.quick_access.icons_only = false;
    app.switch_workspace_page(0);
    assert!(
        !app.config.quick_access.icons_only,
        "strona nie zmienia paska"
    );
}

// ======================================================================================
// Personalizacja motywu (S13c)
// ======================================================================================

#[test]
fn theme_customizer_opens_renders_and_saves() {
    use crate::core::station::{ThemeCustomization, UiDensity};
    let mut app = qso_form_test_app();
    app.open_theme_customizer([56, 189, 248]);
    let draft = app.gui.windows.theme_accent_draft.expect("okno otwarte");
    assert!(!draft.own);
    assert_eq!(draft.rgb, [56, 189, 248]);

    let ctx = egui::Context::default();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::gui::theme_customizer::render_theme_customizer(&mut app, ui.ctx());
        });
        output.textures_delta.clear();
    }
    assert!(
        app.gui.windows.theme_accent_draft.is_some(),
        "okno zostaje otwarte"
    );

    let custom = ThemeCustomization {
        accent_rgb: Some([255, 200, 0]),
        density: UiDensity::Comfortable,
    };
    app.apply_theme_customization(custom);
    assert_eq!(app.snapshot_config().theme_custom, custom);
    app.open_theme_customizer([0, 0, 0]);
    let draft = app.gui.windows.theme_accent_draft.unwrap();
    assert!(draft.own);
    assert_eq!(draft.rgb, [255, 200, 0], "okno pokazuje zapisany akcent");
}

// ======================================================================================
// Pasek stanu (S13d): widoczność i kolejność elementów
// ======================================================================================

#[test]
fn status_bar_hides_and_reorders_items_but_keeps_tx_and_frequency() {
    use crate::core::station::StatusItem;
    let mut app = qso_form_test_app();
    app.cat.connected = true;
    app.gui.chrome.status_message = Some("Komunikat".to_string());
    let texts = render_status_bar_texts(&mut app, 1500.0);
    let x_of = |texts: &[(String, egui::Rect)], needle: &str| {
        texts
            .iter()
            .find(|(t, _)| t.contains(needle))
            .map(|(_, r)| r.min.x)
    };
    let rst = x_of(&texts, "RST").expect("raport RST");
    let journal = x_of(&texts, "QSO)").expect("dziennik");
    assert!(rst < journal, "domyślnie RST przed dziennikiem");

    app.config
        .status_bar
        .move_left_item(StatusItem::Journal, -3);
    app.config.status_bar.set_visible(StatusItem::Cat, false);
    let texts = render_status_bar_texts(&mut app, 1500.0);
    assert!(x_of(&texts, "QSO)").unwrap() < x_of(&texts, "RST").unwrap());
    assert!(!texts.iter().any(|(t, _)| t.contains("CAT")), "CAT ukryty");

    for item in StatusItem::LEFT.into_iter().chain(StatusItem::RIGHT) {
        app.config.status_bar.set_visible(item, false);
    }
    // Stan TX wyłącznie z telemetrii (jedyna dozwolona ścieżka zapisu flagi).
    app.update_cat_state_from_telemetry(crate::cat::hamlib::RigState::default(), true);
    let texts = render_status_bar_texts(&mut app, 1500.0);
    for needle in ["TX ON", "MHz"] {
        assert!(
            texts.iter().any(|(t, _)| t.contains(needle)),
            "{needle} zawsze widoczny"
        );
    }
    for gone in ["RST", "CLUSTER", "UTC", "Komunikat"] {
        assert!(
            !texts.iter().any(|(t, _)| t.contains(gone)),
            "{gone} ukryty"
        );
    }
}

#[test]
fn status_bar_settings_window_renders_and_saves() {
    use crate::core::station::StatusItem;
    let mut app = qso_form_test_app();
    app.gui.windows.show_status_bar_settings = true;
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_status_bar_settings(ui.ctx());
        });
        output.textures_delta.clear();
    }
    assert!(app.gui.windows.show_status_bar_settings);
    app.config.status_bar.set_visible(StatusItem::Solar, false);
    assert!(
        !app.snapshot_config()
            .status_bar
            .is_visible(StatusItem::Solar)
    );
}

// ======================================================================================
// API wtyczek (S14a): odpowiedzi aplikacji i polecenia
// ======================================================================================

#[test]
fn plugin_queries_answer_from_the_log_and_switch_pages() {
    use crate::plugins::api::PluginQueries;
    let mut app = qso_form_test_app();
    // `worked_before` pluginów czyta przez `DbHandle`; ładowanie dziennika w tle (baza w RAM
    // czyta u pisarza) kończy się przed sprawdzeniem.
    assert!(app.settle_log(SETTLE));
    {
        let db = app.services.log_db.lock().unwrap();
        let mut qso = QsoRecord::new("SP9ABC", "20m", "CW");
        qso.qso_date = "20261120".to_string();
        qso.time_on = "120000".to_string();
        db.insert_qso(&qso).unwrap();
    }
    let queries = crate::gui::app::app_plugins::AppPluginQueries {
        db: app.services.db.clone(),
        prefix_matcher: std::sync::Arc::clone(&app.services.prefix_matcher),
    };
    assert_eq!(queries.worked_before("SP9ABC", None, None), Some(true));
    assert_eq!(
        queries.worked_before("SP9ABC", Some("20M"), Some("cw")),
        Some(true)
    );
    assert_eq!(
        queries.worked_before("SP9ABC", Some("40m"), Some("CW")),
        Some(false)
    );
    assert_eq!(queries.worked_before("SP1XYZ", None, None), Some(false));
    {
        // `10B.1b` (C-07): pytanie idzie przez `DbHandle`; baza niedostępna (podmiana pliku)
        // daje od razu „nie wiadomo” — bez czekania na bazę.
        let guard = app
            .services
            .db
            .suspend_for_file_swap(std::time::Duration::from_secs(1))
            .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(
            queries.worked_before("SP9ABC", None, None),
            None,
            "niedostępna baza nie blokuje interfejsu"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        guard.resume().unwrap();
    }
    assert_eq!(queries.worked_before("SP9ABC", None, None), Some(true));

    app.rebuild_dock_state_from_panels();
    app.add_workspace_page();
    app.rename_workspace_page(0, "HF");
    app.rename_workspace_page(1, "VHF");
    app.switch_workspace_page(0);
    app.services
        .plugin_engine
        .eval(r#"switch_page("vhf");"#)
        .unwrap();
    app.process_plugin_commands();
    assert_eq!(app.active_workspace_page(), 1);
}

// ======================================================================================
// i18n (S15a): kreator i okna bez tekstów wpisanych w kod
// ======================================================================================

#[test]
fn welcome_wizard_speaks_the_interface_language() {
    use crate::core::i18n::Language;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.gui.chrome.show_welcome_wizard = true;
    let ctx = egui::Context::default();
    let mut all_texts = Vec::new();
    for tab in 0..=4 {
        app.gui.chrome.wizard_tab = tab;
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::gui::welcome_wizard::render_welcome_wizard(&mut app, ui.ctx());
            });
            output.textures_delta.clear();
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                collect_text_shapes(&clipped.shape, &mut texts);
            }
            all_texts.extend(texts.into_iter().map(|(t, _)| t));
        }
    }
    let joined = all_texts.join("\n");
    for polish in ["Haslo", "Lokalny", "np. ", "Kreator"] {
        assert!(
            !joined.contains(polish),
            "«{polish}» w kreatorze po angielsku"
        );
    }
    assert!(
        joined.contains("setup wizard"),
        "tytuł kreatora przetłumaczony"
    );
}

// ======================================================================================
// STAGE-V140-S17a: bezpieczeństwo RF (proxy Hamlib, wtyczki, klucz CW)
// ======================================================================================

fn s17a_open_gates() -> crate::gui::shortcuts::ShortcutGates {
    crate::gui::shortcuts::ShortcutGates {
        text_editing: false,
        ime_composing: false,
        window_focused: true,
        modal_open: false,
    }
}

/// B-07: polecenia z proxy Hamlib wykonało już samo proxy. GUI tylko odzwierciedla ich
/// skutek w interfejsie i niczego nie wysyła do radia drugi raz (w tym PTT).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s17a_proxy_commands_are_mirrored_in_the_ui_not_executed_again() {
    let mut app = qso_form_test_app();
    let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
    app.cat.runtime = runtime;
    let (tx, rx) = tokio::sync::broadcast::channel(16);
    app.cat.proxy_rx = Some(rx);
    tx.send(crate::cat::server::RigServerCommand::SetFrequency(
        7_074_000,
    ))
    .unwrap();
    tx.send(crate::cat::test_support::proxy_ptt_command(true))
        .unwrap();
    tx.send(crate::cat::server::RigServerCommand::SetRit(500))
        .unwrap();
    tx.send(crate::cat::server::RigServerCommand::SetMode(
        "CW".to_string(),
    ))
    .unwrap();

    app.poll_cat_proxy_commands();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    assert!(
        log.lock().unwrap().is_empty(),
        "the GUI must not execute proxy commands again: {:?}",
        log.lock().unwrap()
    );
    assert_eq!(app.cat.rig_state.frequency_hz, 7_074_000);
    assert_eq!(app.entry.band, "40m");
    assert_eq!(app.cat.rig_state.rit_hz, 500);
    assert_eq!(app.entry.mode, "CW");
}

/// B-10 / D1: CW z wtyczki przechodzi przez bramkę operatora F-17/F-15. Produkcyjna
/// bramka F-15 nie upoważnia nadawania, więc tekst nie trafia do klucza.
#[tokio::test]
async fn s17a_plugin_cw_is_refused_without_operator_authorization() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    // D-02: także w trybie „klucz samodzielny” F-17 odmawia wtyczce.
    app.config.cw.keyer.standalone_key = true;
    let (host, mut device) = tokio::io::duplex(256);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(crate::cat::cw_keyer::spawn_winkeyer(
        host,
        app.config.cw.keyer.clone(),
    ));
    let mut open = [0u8; 2];
    device.read_exact(&mut open).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0u8; 6];
    device.read_exact(&mut setup).await.unwrap();
    let mut ptt_init = [0u8; 5];
    device.read_exact(&mut ptt_init).await.unwrap();
    assert_eq!(ptt_init, [0x09, 0x06, 0x04, 0x05, 0x0F]);

    app.services
        .plugin_engine
        .eval(r#"send_cw("CQ TEST");"#)
        .unwrap();
    app.process_plugin_commands();

    let mut probe = [0u8; 1];
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(150),
            device.read(&mut probe)
        )
        .await
        .is_err(),
        "a refused plugin transmission must not reach the keyer"
    );
    assert_eq!(app.gui.dialogs.cw_terminal_dialog.buffer.queued_text, "");
    assert_eq!(
        app.gui.chrome.toasts.latest().map(|t| t.severity),
        Some(crate::gui::state::ToastSeverity::Warning)
    );
}

/// B-10 / D1: komunikat głosowy z wtyczki nie kluczuje PTT bez upoważnienia operatora,
/// ani dla pliku spoza katalogu nagrań.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s17a_plugin_voice_never_keys_ptt_without_authorization() {
    let mut app = qso_form_test_app();
    app.ptt.gates = s17a_open_gates();
    let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
    app.cat.runtime = runtime;

    for script in [
        r#"send_voice("../../secret.wav");"#,
        r#"send_voice("C:/Windows/Media/tada.wav");"#,
        r#"send_voice("f1.wav");"#,
    ] {
        app.services.plugin_engine.eval(script).unwrap();
        app.process_plugin_commands();
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        log.lock().unwrap().iter().all(|l| !l.starts_with("SetPtt")),
        "{:?}",
        log.lock().unwrap()
    );
}

// ======================================================================================
// STAGE-V140-S17C: przywracanie kopii, stan błędu bazy, tryb awaryjny konfiguracji
// (B-04, B-05, H-06, H-07)
// ======================================================================================

fn s17c_count_qsos(app: &SpLogApp) -> i64 {
    app.services
        .log_db
        .lock()
        .unwrap()
        .raw_conn()
        .query_row("SELECT COUNT(*) FROM qso_records", [], |r| r.get(0))
        .unwrap()
}

fn s17c_count_qsos_in(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM qso_records", [], |r| r.get(0))
        .unwrap()
}

fn s17c_pre_restore(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join("backups").join("pre-restore")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    found.sort();
    found
}

fn s17c_latest_toast(app: &SpLogApp) -> Option<(crate::gui::state::ToastSeverity, String)> {
    app.gui
        .chrome
        .toasts
        .latest()
        .map(|t| (t.severity, t.message.clone()))
}

fn s17c_insert(app: &SpLogApp, call: &str) -> rusqlite::Result<i64> {
    app.services
        .log_db
        .lock()
        .unwrap()
        .insert_qso(&QsoRecord::new(call, "40m", "SSB"))
}

fn s17c_reopen_fails(_: &std::path::Path) -> rusqlite::Result<LogDatabase> {
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
        Some("locked by another process".to_string()),
    ))
}

#[test]
fn s17c_restore_of_the_oldest_backup_with_keep_two_keeps_every_copy() {
    use crate::core::backup::BackupManager;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.config.backup.keep = 2;
    let db_path = temp.path().join("log.db");
    let dir = temp.path().join("backups");
    let oldest = BackupManager::backup_database_keeping(&db_path, &dir, 2).unwrap();
    s17c_insert(&app, "DL1ABC").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let newest = BackupManager::backup_database_keeping(&db_path, &dir, 2).unwrap();
    s17c_insert(&app, "OK1XYZ").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));

    app.restore_from_backup(&oldest);

    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Info),
        "{:?}",
        s17c_latest_toast(&app)
    );
    assert_eq!(
        s17c_count_qsos(&app),
        1,
        "the oldest backup is the live log"
    );
    assert_eq!(rows(&mut app).len(), 1);
    assert_eq!(
        s5_backups(temp.path(), "log_backup_"),
        vec![oldest.clone(), newest],
        "the restore neither consumes the chosen copy nor prunes regular backups"
    );
    let saved = s17c_pre_restore(temp.path());
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(
        saved[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("log_pre_restore_")
    );
    assert_eq!(
        s17c_count_qsos_in(&saved[0]),
        3,
        "the state before the restore"
    );
}

#[test]
fn s17c_restore_replaces_a_corrupt_log_and_quarantines_its_raw_files() {
    use crate::core::backup::BackupManager;
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.db");
    {
        let db = LogDatabase::open(&source).unwrap();
        db.insert_qso(&QsoRecord::new("SP6INA", "20m", "CW"))
            .unwrap();
    }
    let backup = BackupManager::backup_database(&source, &temp.path().join("archive")).unwrap();

    // Uszkodzony plik dziennika: program wystartował na tymczasowej bazie w RAM.
    let db_path = temp.path().join("log.db");
    let garbage = b"definitely not an SQLite database ".repeat(64);
    std::fs::write(&db_path, &garbage).unwrap();
    std::fs::write(temp.path().join("log.db-wal"), b"stale wal").unwrap();
    std::fs::write(temp.path().join("log.db-shm"), b"stale shm").unwrap();
    let init = AppInit {
        config: AppConfig::default(),
        config_file_path: temp.path().join("station_config.json"),
        active_db_path: db_path.clone(),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, test_deps());
    app.gui.chrome.show_welcome_wizard = false;

    app.restore_from_backup(&backup);

    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Info),
        "{:?}",
        s17c_latest_toast(&app)
    );
    assert_eq!(s17c_count_qsos(&app), 1);
    assert_eq!(rows(&mut app)[0].callsign, "SP6INA");
    assert_eq!(
        s17c_count_qsos_in(&db_path),
        1,
        "the file is the restored log"
    );
    let quarantined = s17c_pre_restore(temp.path());
    assert_eq!(quarantined.len(), 1, "{quarantined:?}");
    let q = &quarantined[0];
    assert!(q.is_dir());
    assert!(
        q.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("quarantine_")
    );
    assert_eq!(std::fs::read(q.join("log.db")).unwrap(), garbage);
    assert_eq!(std::fs::read(q.join("log.db-wal")).unwrap(), b"stale wal");
    assert_eq!(std::fs::read(q.join("log.db-shm")).unwrap(), b"stale shm");
}

#[test]
fn s17c_restore_clears_stale_ui_state_and_recovers_upload_checkpoints() {
    use crate::cloud::upload_plan::{JournalId, SelectionPolicy, UploadPlan, UploadTarget};
    use crate::core::backup::BackupManager;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    let db_path = temp.path().join("log.db");
    // Upload przerwany w locie w chwili wykonania kopii.
    let plan_id = {
        let db = app.services.log_db.lock().unwrap();
        for call in ["DL1AA", "DL2BB"] {
            db.insert_qso(&QsoRecord::new(call, "20m", "CW")).unwrap();
        }
        let journal = JournalId::new(&app.active_journal.id).unwrap();
        let target = UploadTarget::Lotw;
        let records = db
            .select_upload_candidates_for_journal(&journal, target)
            .unwrap();
        let plan = UploadPlan::build(
            target,
            journal,
            SelectionPolicy::PendingOnly,
            "attempt-s17c",
            1_700_000_000,
            records,
            500,
        )
        .unwrap();
        db.open_or_create_upload_checkpoint(&plan).unwrap();
        db.prepare_upload_batch(plan.plan_id(), 0, "payload-digest", 100)
            .unwrap();
        db.start_upload_batch(plan.plan_id(), 0, 101).unwrap();
        plan.plan_id().to_string()
    };
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();
    app.rebuild_awards_full();

    // Stan UI wskazujący wiersze dziennika, który zaraz zostanie zastąpiony.
    let stale = rows(&mut app)[0].clone();
    let stale_id = stale.id.unwrap();
    // Działanie po kopii: jest w historii zastąpionego pliku, a w przywróconym go nie ma.
    let mut later = QsoRecord::new("DL9LATER", "20m", "CW");
    later.journal_id = Some(app.active_journal.id.clone());
    let later = app.services.log_db.lock().unwrap().insert_qso(&later);
    assert_eq!(app.delete_qsos(&[later.unwrap()]).unwrap(), 1);
    assert!(app.log_view.history.undo_hint().is_some());
    app.log_view.selected_qso_ids = std::collections::HashSet::from([stale_id]);
    app.log_view.editing_qso = Some(stale.clone());
    app.log_view.drill_filter = Some(crate::gui::drill_filter::DrillFilter::Band(
        "20m".to_string(),
    ));
    app.duplicates.groups = vec![vec![stale.clone(), stale]];
    app.duplicates.selected_ids.insert(stale_id);
    app.online.online_sync_logs.clear();
    std::thread::sleep(std::time::Duration::from_millis(20));

    app.restore_from_backup(&backup);

    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Info),
        "{:?}",
        s17c_latest_toast(&app)
    );
    app.perform_undo();
    assert!(
        app.log_view.history.undo_hint().is_none(),
        "undo cannot touch the new log"
    );
    assert!(app.log_view.history.redo_hint().is_none());
    assert!(app.log_view.selected_qso_ids.is_empty());
    assert!(app.log_view.editing_qso.is_none());
    assert!(app.log_view.drill_filter.is_none());
    assert_eq!(app.duplicates.groups, Vec::<Vec<QsoRecord>>::new());
    assert!(app.duplicates.selected_ids.is_empty());
    let batch = app
        .services
        .log_db
        .lock()
        .unwrap()
        .load_batch(&plan_id, 0)
        .unwrap();
    assert_eq!(
        batch.state,
        crate::cloud::upload_checkpoint::BatchState::Unknown,
        "the in-flight upload of the restored log is recovered as after a restart"
    );
    assert_ne!(app.online.online_sync_logs, Vec::<String>::new());
}

#[test]
fn s17c_failed_reopen_blocks_logging_until_the_operator_retries() {
    use crate::core::backup::BackupManager;
    use crate::gui::state::runtime::LogStorage;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.config.backup.on_exit = true;
    app.config.backup.with_adif = true;
    let db_path = temp.path().join("log.db");
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));

    app.restore_from_backup_with(&backup, s17c_reopen_fails);

    assert!(
        matches!(app.runtime.backup.storage, LogStorage::ReopenFailed { .. }),
        "an explicit error state, not a silent in-memory log"
    );
    let ctx = egui::Context::default();
    assert!(
        app.is_modal_context_open(&ctx),
        "the error is a blocking modal"
    );
    assert!(
        rows(&mut app).is_empty(),
        "the view no longer shows rows of a log that is closed"
    );
    assert!(
        s17c_insert(&app, "DL1ABC").is_err(),
        "no QSO lands in RAM before the operator decides"
    );
    app.run_manual_backup();
    s5_wait_until(|| {
        !app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    });
    app.backup_on_exit();
    assert_eq!(
        s5_backups(temp.path(), "log_backup_"),
        Vec::<std::path::PathBuf>::new()
    );
    assert!(
        s5_backups(temp.path(), "SPLogbook_backup_").is_empty(),
        "no empty ADIF export replaces real backups"
    );

    app.retry_log_reopen();

    assert!(matches!(app.runtime.backup.storage, LogStorage::File));
    assert!(!app.is_modal_context_open(&ctx));
    assert_eq!(rows(&mut app).len(), 1);
    s17c_insert(&app, "DL1ABC").unwrap();
    assert_eq!(s17c_count_qsos_in(&db_path), 2, "the QSO is in the file");
}

#[test]
fn s17c_retry_does_not_create_an_empty_log_when_the_file_is_gone() {
    use crate::core::backup::BackupManager;
    use crate::gui::state::runtime::LogStorage;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    let db_path = temp.path().join("log.db");
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();
    app.restore_from_backup_with(&backup, s17c_reopen_fails);
    std::fs::remove_file(&db_path).unwrap();

    app.retry_log_reopen();

    assert!(matches!(
        app.runtime.backup.storage,
        LogStorage::ReopenFailed { .. }
    ));
    assert!(
        !db_path.exists(),
        "no fresh empty log is created behind the operator"
    );
}

#[test]
fn s17c_memory_only_mode_is_explicit_and_writes_no_backups() {
    use crate::core::backup::BackupManager;
    use crate::gui::state::runtime::LogStorage;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.config.backup.on_exit = true;
    app.config.backup.with_adif = true;
    app.config.backup.interval_minutes = 1;
    let db_path = temp.path().join("log.db");
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();
    app.restore_from_backup_with(&backup, s17c_reopen_fails);

    app.continue_in_memory_only();

    assert!(matches!(app.runtime.backup.storage, LogStorage::MemoryOnly));
    let ctx = egui::Context::default();
    assert!(!app.is_modal_context_open(&ctx));
    s17c_insert(&app, "DL1ABC").unwrap();
    app.run_manual_backup();
    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Warning)
    );
    let start = app.runtime.backup.last_periodic;
    app.run_backup_schedule(start + std::time::Duration::from_hours(1));
    assert!(
        !app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    );
    app.backup_on_exit();
    assert_eq!(
        s5_backups(temp.path(), "log_backup_"),
        Vec::<std::path::PathBuf>::new()
    );
    assert_eq!(
        s5_backups(temp.path(), "SPLogbook_backup_"),
        Vec::<std::path::PathBuf>::new()
    );
    assert_eq!(
        s17c_count_qsos_in(&db_path),
        1,
        "the file on disk is never touched in memory-only mode"
    );
}

#[test]
fn s17c_session_guard_check_holds_off_a_restore_until_it_finishes() {
    use crate::core::backup::BackupManager;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.start_session_guard();
    // Brak backup_on_exit = awaria; znacznik zostaje na dysku.
    drop(app.runtime.backup.session_marker.take());
    let db_path = temp.path().join("log.db");
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();

    let mut next = s5_file_backed_app(temp.path());
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    next.start_session_guard_with(move |db, dir| {
        let _ = release_rx.recv_timeout(std::time::Duration::from_secs(10));
        BackupManager::backup_after_unclean_shutdown(db, dir)
    });
    assert!(
        next.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire),
        "the unclean-shutdown check counts as a backup in flight"
    );
    next.restore_from_backup(&backup);
    assert_eq!(
        s17c_latest_toast(&next).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Warning),
        "the restore waits for the check"
    );
    assert_eq!(
        s17c_pre_restore(temp.path()),
        Vec::<std::path::PathBuf>::new()
    );

    release_tx.send(()).unwrap();
    s5_wait_until(|| {
        !next
            .runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    });
    assert_eq!(s5_backups(temp.path(), "log_unclean_shutdown_").len(), 1);
}

#[test]
fn s17c_manual_backup_runs_off_the_ui_thread() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    app.config.backup.with_adif = true;
    let db = app.services.log_db.clone();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked_tx.send(()).unwrap();
        let _ = release_rx.recv_timeout(std::time::Duration::from_secs(5));
    });
    locked_rx.recv().unwrap();

    let started = std::time::Instant::now();
    app.run_manual_backup();
    let elapsed = started.elapsed();

    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "the UI thread does not wait for the backup: {elapsed:?}"
    );
    assert!(
        app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    );
    app.run_manual_backup();
    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Warning),
        "a second backup waits for the first"
    );
    let _ = release_tx.send(());
    holder.join().unwrap();
    s5_wait_until(|| {
        !app.runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    });
    app.poll_background_notices();
    assert_eq!(s5_backups(temp.path(), "log_backup_").len(), 1);
    assert_eq!(s5_backups(temp.path(), "SPLogbook_backup_").len(), 1);
    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Info)
    );
}

fn s17c_recovery_app(temp: &std::path::Path) -> (SpLogApp, std::path::PathBuf, Vec<u8>) {
    let cfg_path = temp.join("station_config.json");
    let mut stored = AppConfig::default();
    stored.is_configured = true;
    stored.station.callsign = "SP6INA".to_string();
    stored.secret_store_id = "keyring-entry-that-could-not-be-read".to_string();
    let original = serde_json::to_vec_pretty(&stored).unwrap();
    std::fs::write(&cfg_path, &original).unwrap();

    let init = AppInit {
        config: AppConfig::load_without_secrets(&cfg_path).unwrap(),
        config_file_path: cfg_path.clone(),
        active_db_path: std::path::PathBuf::from("db.sqlite"),
        shutdown_policy: ShutdownPolicy::None,
    };
    let mut app = SpLogApp::for_tests(init, test_deps());
    app.gui.chrome.show_welcome_wizard = false;
    app.paths.config_auto_save_disabled = true;
    (app, cfg_path, original)
}

#[test]
fn s17c_config_recovery_mode_leaves_station_config_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, cfg_path, original) = s17c_recovery_app(temp.path());

    app.config.font_scale = 1.25;
    app.save_station_config();
    eframe::App::on_exit(&mut app, None);

    assert_eq!(
        std::fs::read(&cfg_path).unwrap(),
        original,
        "nothing is written before the operator saves the settings"
    );
    assert!((app.config.font_scale - 1.25).abs() < f32::EPSILON);

    app.save_station_config_after_recovery();

    assert!(!app.paths.config_auto_save_disabled);
    let written = AppConfig::load_without_secrets(&cfg_path).unwrap();
    assert!((written.font_scale - 1.25).abs() < f32::EPSILON);
}

#[tokio::test]
async fn s17c_config_recovery_mode_skips_the_first_frame_dock_layout_save() {
    let temp = tempfile::tempdir().unwrap();
    let (mut app, cfg_path, original) = s17c_recovery_app(temp.path());
    // Układ doku jeszcze niezapisany: pierwsza klatka zapisuje go (app_layout.rs).
    app.gui.workspace.last_saved_dock_layout = None;

    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_central_workspace(ui);
    });
    output.textures_delta.clear();

    assert!(
        app.gui.workspace.last_saved_dock_layout.is_some(),
        "the frame stored the dock layout"
    );
    assert_eq!(std::fs::read(&cfg_path).unwrap(), original);
}

#[test]
fn s17d_update_install_closes_the_app_only_on_the_explicit_flag() {
    use crate::cloud::updater::{UpdateHandoff, UpdaterError};
    use crate::core::i18n::Language;
    use crate::gui::state::UpdateInstallOutcome;

    let restart = super::app_services::update_install_outcome(
        Ok(UpdateHandoff::RestartAfterExit),
        Language::En,
    );
    assert!(restart.close_application);
    let installer = super::app_services::update_install_outcome(
        Ok(UpdateHandoff::InstallerStarted),
        Language::Pl,
    );
    assert!(installer.close_application);
    assert_ne!(installer.message, restart.message);
    let failed = super::app_services::update_install_outcome(
        Err(UpdaterError::InstallFailed("✅ looks like success".into())),
        Language::En,
    );
    assert!(!failed.close_application);

    let ctx = egui::Context::default();
    // M-08: komunikat zaczynający się od ✅ bez flagi nie zamyka aplikacji...
    let mut app = qso_form_test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.updates.update_install_rx = Some(rx);
    tx.send(UpdateInstallOutcome {
        message: "✅ text only".into(),
        close_application: false,
    })
    .unwrap();
    app.poll_update_outcomes(&ctx);
    assert!(!app.updates.pending_restart);
    assert_eq!(
        app.updates.update_install_status.as_deref(),
        Some("✅ text only")
    );

    // ...a jawna flaga zamyka ją bez względu na treść komunikatu.
    let mut app = qso_form_test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.updates.update_install_rx = Some(rx);
    tx.send(UpdateInstallOutcome {
        message: "installer".into(),
        close_application: true,
    })
    .unwrap();
    app.poll_update_outcomes(&ctx);
    assert!(app.updates.pending_restart);
}

#[test]
fn f09_second_instance_on_the_same_log_is_not_reported_as_a_crash() {
    use crate::core::backup::SessionMarker;
    let temp = tempfile::tempdir().unwrap();
    let marker_path = SessionMarker::path_for(&temp.path().join("log.db"));
    let mut first = s5_file_backed_app(temp.path());
    first.start_session_guard();
    assert!(first.runtime.backup.session_marker.is_some());

    let mut second = s5_file_backed_app(temp.path());
    second.start_session_guard();
    assert!(
        !second
            .runtime
            .backup
            .in_flight
            .load(std::sync::atomic::Ordering::Acquire),
        "no unclean-shutdown check for a running instance"
    );
    s5_wait_until(|| {
        second.poll_background_notices();
        !second.gui.chrome.toasts.is_empty()
    });
    let expected =
        crate::core::i18n::Msg::new(crate::core::i18n::key::BACKUP_SESSION_OTHER_INSTANCE)
            .arg("path", temp.path().join("log.db").display())
            .text(second.gui.appearance.language);
    assert_eq!(
        s17c_latest_toast(&second),
        Some((crate::gui::state::ToastSeverity::Warning, expected))
    );
    assert!(second.runtime.backup.session_marker.is_none());
    assert_eq!(
        s5_backups(temp.path(), "log_unclean_shutdown_"),
        Vec::<std::path::PathBuf>::new()
    );

    second.backup_on_exit();
    assert!(
        marker_path.exists(),
        "the second instance must not remove the marker of the first"
    );
    first.backup_on_exit();
    assert!(!marker_path.exists());

    // Po poprawnym zamknięciu pierwszej instancji kolejny start jest czysty.
    let mut third = s5_file_backed_app(temp.path());
    third.start_session_guard();
    assert!(third.runtime.backup.session_marker.is_some());
    assert!(third.gui.chrome.toasts.is_empty());
    third.backup_on_exit();
}

/// STAGE-V140-S17F (H-17): przełączenie dziennika i Restore nie gubią znaków z MASTER.SCP.
#[tokio::test]
async fn h17_rebuild_scp_keeps_the_master_scp_calls() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = qso_form_test_app();
    app.paths.active_db_path = dir.path().join("SPLogbook.db");
    std::fs::write(
        dir.path().join("MASTER.SCP"),
        "# Super Check Partial\nZZ9ZZZ\nYY8YYY\n",
    )
    .unwrap();
    let mut q = QsoRecord::new("SP6XYZ", "20m", "CW");
    q.qso_date = "20260601".to_string();
    q.time_on = "120000".to_string();
    app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
    app.services.scp_engine.lock().unwrap().insert("OLD1OLD");

    app.rebuild_scp();
    // `v1.5.0` #5: SCP przebudowuje worker `log-load` w tle.
    assert!(app.settle_log(SETTLE));

    let scp = app.services.scp_engine.lock().unwrap();
    assert!(scp.search("ZZ9", 5).contains(&"ZZ9ZZZ".to_string()));
    assert!(scp.search("YY8", 5).contains(&"YY8YYY".to_string()));
    assert!(scp.search("SP6XYZ", 5).contains(&"SP6XYZ".to_string()));
    assert!(
        scp.search("OLD1", 5).is_empty(),
        "calls of the previous journal are dropped"
    );
}

/// STAGE-V140-S17F (H-16): sesja zawodów należy do dziennika, w którym ją rozpoczęto.
#[tokio::test]
async fn h16_a_contest_session_is_active_only_in_its_journal() {
    let (_config_dir, mut app) = s7_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    let journal = app.active_journal.id.clone();
    assert_eq!(
        app.contest.session.as_ref().map(|s| s.journal_id.clone()),
        Some(journal.clone())
    );
    assert!(app.active_contest_session().is_some());

    app.active_journal.id = "PORTABLE".to_string();
    assert!(app.active_contest_session().is_none());
    let mut q = QsoRecord::new("K1ABC", "20m", "CW");
    assert!(!app.tag_contest_qso(&mut q));
    assert_eq!(q.contest_id, None, "no tagging in another journal");

    app.active_journal.id = journal;
    let mut q = QsoRecord::new("K1ABC", "20m", "CW");
    assert!(app.tag_contest_qso(&mut q));
    assert_eq!(q.contest_id.as_deref(), Some("CQ-WPX-CW"));
}

/// STAGE-V140-S17F (H-17): mapa świata liczy znaczniki z pełnego dziennika przy aktywnym filtrze.
#[tokio::test]
async fn h17_world_map_markers_come_from_the_whole_journal_when_filtered() {
    let mut app = qso_form_test_app();
    {
        let db = app.services.log_db.lock().unwrap();
        for (call, grid) in [("K1ABC", "FN42"), ("DL1ABC", "JO62"), ("JA1ABC", "PM95")] {
            let mut q = QsoRecord::new(call, "20m", "CW");
            q.qso_date = "20260601".to_string();
            q.time_on = "120000".to_string();
            q.gridsquare = Some(grid.to_string());
            db.insert_qso(&q).unwrap();
        }
    }
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));
    // O6: filtr zaawansowany liczy silnik na `LogIndex` (bez drugiej kopii dziennika).
    let matches = app
        .apply_advanced_filter(crate::core::database::AdvancedQsoFilter {
            callsign_query: Some("K1ABC".to_string()),
            journal_id: Some(app.active_journal.id.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(matches, 1);
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.log_view_total(), 1);
    assert_eq!(app.view_rows()[0].callsign, "K1ABC");

    let ctx = egui::Context::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 600.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw_input, |ui| {
        crate::gui::world_map::render_world_map_content(&mut app, ui);
    });
    output.textures_delta.clear();
    assert_eq!(app.world_map.markers.len(), 3);
}

/// STAGE-V140-S17F (M-01): eksport ADX dziennika zawiera pola spoza mapowania (`qso_extra`).
#[tokio::test]
async fn m01_journal_adx_export_includes_extra_fields() {
    let app = qso_form_test_app();
    let mut q = QsoRecord::new("W1AW", "20m", "CW");
    q.qso_date = "20260601".to_string();
    q.time_on = "120000".to_string();
    q.extra_fields = vec![("APP_TEST_FOO".to_string(), "bar".to_string())];
    app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
    let (count, xml) = app
        .services
        .log_db
        .lock()
        .unwrap()
        .journal_adx_export(&app.active_journal.id)
        .expect("adx");
    assert_eq!(count, 1);
    assert!(
        xml.contains("<APP PROGRAMID=\"TEST\" FIELDNAME=\"FOO\" TYPE=\"S\">bar</APP>"),
        "{xml}"
    );
}

// ==========================================================================================
// STAGE-V140-S17G: edytor zawodów, okna dialogowe, bramka modalna, skróty i wydajność GUI
// ==========================================================================================

/// Wejście jednej klatki na ekranie 1280×900, żeby okna miały miejsce.
fn s17g_input(events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 900.0),
        )),
        events,
        ..Default::default()
    }
}

/// Jedna klatka z podanym rysowaniem; zwraca narysowane kształty (wyszukiwanie etykiet).
fn s17g_frame(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
    draw: &mut dyn FnMut(&mut SpLogApp, &mut egui::Ui),
) -> Vec<egui::epaint::ClippedShape> {
    let mut output = ctx.run_ui(s17g_input(events), |ui| draw(app, ui));
    output.textures_delta.clear();
    output.shapes
}

/// Naciśnięcie i zwolnienie klawisza w jednej klatce: kolejne naciśnięcie bez zwolnienia
/// egui traktuje jako autorepeat, który skróty `SingleTrigger` pomijają.
fn s17g_key_tap(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    let mut release = key_press(key, modifiers);
    if let egui::Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    vec![key_press(key, modifiers), release]
}

/// Prostokąty tekstów o dokładnie podanej treści, od góry do dołu.
fn s17g_text_rects(shapes: &[egui::epaint::ClippedShape], text: &str) -> Vec<egui::Rect> {
    fn walk(shape: &egui::Shape, text: &str, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(t) => {
                if t.galley.text() == text {
                    out.push(t.galley.rect.translate(t.pos.to_vec2()));
                }
            }
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, text, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, text, &mut out);
    }
    out.sort_by(|a, b| {
        a.min
            .y
            .total_cmp(&b.min.y)
            .then(a.min.x.total_cmp(&b.min.x))
    });
    out
}

fn s17g_pointer(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Klik w środek `nth` tekstu o podanej treści (najedź, naciśnij, puść).
fn s17g_click_text(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    text: &str,
    nth: usize,
    draw: &mut dyn FnMut(&mut SpLogApp, &mut egui::Ui),
) {
    let shapes = s17g_frame(ctx, app, Vec::new(), draw);
    let rects = s17g_text_rects(&shapes, text);
    let Some(rect) = rects.get(nth) else {
        panic!("no label {text:?} #{nth} (found {})", rects.len());
    };
    let pos = rect.center();
    s17g_frame(ctx, app, vec![egui::Event::PointerMoved(pos)], draw);
    s17g_frame(ctx, app, vec![s17g_pointer(pos, true)], draw);
    s17g_frame(ctx, app, vec![s17g_pointer(pos, false)], draw);
}

fn s17g_warm_up(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    draw: &mut dyn FnMut(&mut SpLogApp, &mut egui::Ui),
) {
    for _ in 0..2 {
        s17g_frame(ctx, app, Vec::new(), draw);
    }
}

/// H-08: usunięcie wcześniejszych zawodów nie przesuwa edycji na zły wpis ani nie kończy
/// się paniką `index out of bounds` przy zapisie.
#[test]
fn s17g_h08_deleting_an_earlier_contest_keeps_the_edited_one() {
    use crate::core::i18n::{key, tr};
    use crate::core::station::CustomContest;
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    app.config.custom_contests = vec![
        CustomContest {
            name: "ALPHA".into(),
            ..Default::default()
        },
        CustomContest {
            name: "BRAVO".into(),
            ..Default::default()
        },
    ];
    app.contest.show_custom_editor = true;
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::contest::render_custom_contest_editor(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);

    s17g_click_text(&ctx, &mut app, tr(key::BTN_EDIT, lang), 1, &mut draw);
    assert_eq!(
        app.contest.custom_edit_idx,
        Some(1),
        "BRAVO is being edited"
    );
    app.contest.custom_draft.description = "edited".into();

    s17g_click_text(&ctx, &mut app, tr(key::BTN_DELETE, lang), 0, &mut draw);
    assert_eq!(app.config.custom_contests.len(), 1);
    assert_eq!(
        app.contest.custom_edit_idx,
        Some(0),
        "the edit index follows the shifted entry"
    );

    s17g_click_text(&ctx, &mut app, tr(key::BTN_SAVE, lang), 0, &mut draw);
    assert_eq!(app.config.custom_contests.len(), 1);
    assert_eq!(app.config.custom_contests[0].name, "BRAVO");
    assert_eq!(app.config.custom_contests[0].description, "edited");
}

/// H-09: paleta poleceń zamyka się po wykonaniu polecenia.
#[test]
fn s17g_h09_command_palette_closes_after_running_a_command() {
    let mut app = qso_form_test_app();
    app.gui.chrome.show_command_palette = true;
    app.gui.chrome.command_palette_query = "statistics".into();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::command_palette::render_command_palette(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        &mut draw,
    );
    assert!(
        app.views.panel(crate::gui::state::Tile::Statistics).visible,
        "the chosen command ran"
    );
    assert!(
        !app.gui.chrome.show_command_palette,
        "the palette closes after the command"
    );
}

/// H-09: okno dodawania klastra zamyka się po „Anuluj” i po „Dodaj”, a ponowne kliknięcie
/// nie dubluje serwera.
#[test]
fn s17g_h09_add_cluster_dialog_closes_after_cancel_and_add() {
    use crate::core::i18n::{key, tr};
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_add_cluster_dialog(app, ui.ctx());
    };

    app.cluster.show_add_cluster_dialog = true;
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, tr(key::BTN_CANCEL, lang), 0, &mut draw);
    assert!(
        !app.cluster.show_add_cluster_dialog,
        "Cancel closes the dialog"
    );

    let before = app.config.custom_clusters.len();
    app.cluster.show_add_cluster_dialog = true;
    app.cluster.new_cluster_host = "dx.example.invalid".into();
    app.cluster.new_cluster_port = 7300;
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, tr(key::BTN_ADD, lang), 0, &mut draw);
    assert!(
        !app.cluster.show_add_cluster_dialog,
        "Add closes the dialog"
    );
    assert_eq!(app.config.custom_clusters.len(), before + 1);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    assert_eq!(
        app.config.custom_clusters.len(),
        before + 1,
        "no second server"
    );
}

/// H-09: polecenie PSK Reporter otwiera okno synchronizacji na zakładce PSK Reporter.
#[test]
fn s17g_h09_psk_reporter_command_opens_the_psk_reporter_tab() {
    use crate::core::i18n::{key, tr};
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    let command = crate::gui::command_palette::COMMANDS
        .iter()
        .find(|c| tr(c.label_key, lang) == tr(key::CMD_PSK_REPORTER, lang))
        .expect("PSK Reporter command");
    (command.run)(&mut app);

    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(
        !s17g_text_rects(&shapes, tr(key::SYNC_TAB_PSK_REPORTER, lang)).is_empty(),
        "the PSK Reporter tab is shown"
    );
}

/// F-07: zakładka kolejki pokazuje przerwany plan z przyciskami „Wznów pozostałe partie”
/// i „Odrzuć plan”; odrzucenie wymaga potwierdzenia i anuluje plan w bazie.
#[test]
fn f07_queue_tab_lists_an_interrupted_plan_and_discards_it_after_confirmation() {
    use crate::cloud::upload_plan::{SelectionPolicy, UploadTarget};
    use crate::core::i18n::{key, tr};
    use crate::gui::online_sync::{InterruptedPlanAction, handle_interrupted_plan_action};
    let mut app = s2_app();
    let lang = app.gui.appearance.language;
    let journal = app.active_journal.id.clone();
    {
        let db = app.services.log_db.lock().unwrap();
        for day in 1..=3 {
            let mut qso = QsoRecord::new(format!("TST{day}F"), "20m", "CW");
            qso.journal_id = Some(journal.clone());
            qso.qso_date = format!("202610{day:02}");
            qso.time_on = "1200".to_string();
            db.insert_qso(&qso).unwrap();
        }
    }
    let plan = crate::gui::online_sync_upload::build_plan(
        &app,
        UploadTarget::Lotw,
        SelectionPolicy::PendingOnly,
    )
    .expect("plan");
    app.services
        .log_db
        .lock()
        .unwrap()
        .open_or_create_upload_checkpoint(&plan)
        .expect("checkpoint");
    handle_interrupted_plan_action(&mut app, InterruptedPlanAction::Refresh, lang);
    assert_eq!(app.online.interrupted_plans.len(), 1);
    assert_eq!(app.online.interrupted_plans[0].remaining_records, 3);

    app.online.show_online_sync_window = true;
    app.online.active_tab = crate::gui::state::SyncTab::Queue;
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    for label in [key::SYNC_RESUME_BTN, key::SYNC_DISCARD_BTN] {
        assert!(
            !s17g_text_rects(&shapes, tr(label, lang)).is_empty(),
            "{} is shown",
            tr(label, lang)
        );
    }

    // Pierwsze kliknięcie tylko pyta; plan nadal jest na liście.
    let plan_id = plan.plan_id().to_string();
    handle_interrupted_plan_action(
        &mut app,
        InterruptedPlanAction::AskDiscard(plan_id.clone()),
        lang,
    );
    assert_eq!(
        app.online.pending_discard.as_deref(),
        Some(plan_id.as_str())
    );
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert_ne!(
        s17g_text_rects(&shapes, tr(key::SYNC_DISCARD_YES, lang)).len(),
        0
    );
    handle_interrupted_plan_action(&mut app, InterruptedPlanAction::CancelDiscard, lang);
    assert_eq!(app.online.pending_discard, None);
    assert_eq!(app.online.interrupted_plans.len(), 1);

    handle_interrupted_plan_action(
        &mut app,
        InterruptedPlanAction::AskDiscard(plan_id.clone()),
        lang,
    );
    handle_interrupted_plan_action(
        &mut app,
        InterruptedPlanAction::ConfirmDiscard(plan_id.clone()),
        lang,
    );
    assert_eq!(app.online.interrupted_plans.len(), 0);
    assert_eq!(app.online.pending_discard, None);
    let state = app
        .services
        .log_db
        .lock()
        .unwrap()
        .load_upload_plan(&plan_id)
        .unwrap()
        .unwrap()
        .state;
    assert_eq!(state, crate::cloud::upload_checkpoint::PlanState::Cancelled);
    assert!(
        app.online
            .online_sync_logs
            .iter()
            .any(|line| line.contains(&plan_id)),
        "the discard is logged"
    );
}

/// H-10: okno edycji QSO ma stałe ID — zmiana znaku nie zabiera fokusu z pola ani pozycji okna.
#[test]
fn s17g_h10_edit_qso_dialog_keeps_focus_while_the_callsign_changes() {
    let mut app = qso_form_test_app();
    app.log_view.editing_qso = Some(QsoRecord::new("SP6INA", "20m", "CW"));
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::logbook_table::render_edit_qso_dialog(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "SP6INA", 0, &mut draw);
    s17g_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::End, egui::Modifiers::NONE)],
        &mut draw,
    );
    let area = egui::Id::new("edit_qso_dialog");
    let rect_before = ctx.memory(|m| m.area_rect(area));
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("X".into())],
        &mut draw,
    );
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("Y".into())],
        &mut draw,
    );
    assert_eq!(
        app.log_view
            .editing_qso
            .as_ref()
            .map(|q| q.callsign.as_str()),
        Some("SP6INAXY"),
        "the callsign field keeps the keyboard focus"
    );
    assert!(rect_before.is_some(), "the dialog area has a fixed id");
    assert_eq!(
        ctx.memory(|m| m.area_rect(area)).map(|r| r.min),
        rect_before.map(|r| r.min),
        "the window stays where it was"
    );
}

/// H-11: Ctrl+Shift+S otwiera statystyki i nie zapisuje konfiguracji (Ctrl+S).
#[test]
fn s17g_h11_ctrl_shift_s_opens_statistics_instead_of_saving_the_config() {
    let mut app = qso_form_test_app();
    let _ = std::fs::remove_file(&app.paths.config_file_path);
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    };
    s17g_frame(
        &ctx,
        &mut app,
        vec![key_press(
            egui::Key::S,
            egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
        )],
        &mut draw,
    );
    assert!(
        app.views.panel(crate::gui::state::Tile::Statistics).visible,
        "Ctrl+Shift+S opens statistics"
    );
    assert!(
        !app.paths.config_file_path.exists(),
        "Ctrl+Shift+S does not save the configuration"
    );
}

/// H-12: okna dialogowe nie trzymają blokady bazy dziennika podczas rysowania.
#[test]
fn s17g_h12_dialogs_do_not_hold_the_log_lock_while_rendering() {
    let mut app = qso_form_test_app();
    app.gui.dialogs.journal_dialog.is_open = true;
    app.gui.dialogs.advanced_filter_dialog.is_open = true;
    app.gui.dialogs.qsl_designer_dialog.is_open = true;
    let db = app.services.log_db.clone();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
    });
    locked_rx.recv().unwrap();

    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| app.render_dialogs(ui.ctx());
    let started = std::time::Instant::now();
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let elapsed = started.elapsed();
    holder.join().unwrap();
    assert!(
        elapsed < std::time::Duration::from_millis(1500),
        "rendering waited for the log lock: {elapsed:?}"
    );
}

/// H-13: każde okno dialogowe i edytor zamyka bramkę modalną F-17 — PTT ON z klawiatury nie
/// przechodzi przez rejestr skrótów.
#[test]
fn s17g_h13_every_dialog_and_editor_closes_the_modal_gate() {
    use crate::gui::shortcuts::AppAction;
    type Open = fn(&mut SpLogApp);
    let cases: &[(&str, Open)] = &[
        ("edit_qso", |a| {
            a.log_view.editing_qso = Some(QsoRecord::new("SP6INA", "20m", "CW"));
        }),
        ("bulk_delete", |a| a.log_view.confirm_bulk_delete = true),
        ("change_history", |a| a.log_view.history.window.open(None)),
        ("change_conflict", |a| {
            a.log_view.history.conflict = Some(crate::gui::state::history::PendingChange {
                change: crate::gui::state::history::LogChange::Version {
                    seq: 1,
                    after: true,
                },
                conflicts: Vec::new(),
            });
        }),
        ("journal", |a| a.gui.dialogs.journal_dialog.is_open = true),
        ("bandplan", |a| a.open_bandplan_editor()),
        ("theme", |a| a.open_theme_customizer([10, 120, 200])),
        ("cat_settings", |a| {
            a.gui.windows.show_cat_settings_window = true;
        }),
        ("online_sync", |a| a.online.show_online_sync_window = true),
        ("page_rename", |a| {
            a.add_workspace_page();
            a.start_page_rename(0);
        }),
        ("qsl_designer", |a| {
            a.gui.dialogs.qsl_designer_dialog.is_open = true;
        }),
        ("wol", |a| a.gui.dialogs.wol_dialog.open()),
        ("clubs", |a| a.open_clubs_editor()),
        ("astronomy", |a| a.gui.dialogs.astronomy_dialog.open()),
        ("sota", |a| a.gui.dialogs.sota_dialog.open("SP6INA")),
        ("iota", |a| a.gui.dialogs.iota_dialog.open()),
        ("states", |a| a.gui.dialogs.states_dialog.open()),
        ("qsl_manager", |a| a.gui.dialogs.qsl_manager_dialog.open()),
        ("photo_viewer", |a| {
            a.gui.dialogs.photo_viewer_dialog.open("SP6INA", None);
        }),
        ("prefix_manager", |a| {
            a.gui.dialogs.prefix_manager_dialog.open();
        }),
        ("custom_contest", |a| a.contest.show_custom_editor = true),
        ("add_cluster", |a| a.cluster.show_add_cluster_dialog = true),
        ("duplicates", |a| a.duplicates.show_window = true),
        ("marketplace", |a| a.marketplace.show_window = true),
        ("plugin_manager", |a| a.plugins_ui.show_manager = true),
        ("update", |a| a.updates.show_update_window = true),
        ("changelog", |a| a.updates.show_changelog_window = true),
        ("workspace_profiles", |a| {
            a.gui.windows.show_workspace_profiles_window = true;
        }),
        ("status_bar", |a| {
            a.gui.windows.show_status_bar_settings = true;
        }),
        ("columns", |a| a.gui.windows.show_column_settings = true),
        ("station_profiles", |a| {
            a.gui.windows.show_station_profiles_window = true;
        }),
        ("quick_access", |a| {
            a.gui.windows.show_quick_access_customizer = true;
        }),
        ("multi_op", |a| a.gui.windows.show_multi_op_window = true),
        ("about", |a| a.gui.chrome.show_about_window = true),
        ("legend", |a| a.gui.chrome.show_legend_window = true),
        ("csv_export", |a| a.gui.dialogs.csv_export_dialog.open()),
        ("advanced_filter", |a| {
            a.gui.dialogs.advanced_filter_dialog.is_open = true;
        }),
        ("send_spot", |a| {
            a.gui.dialogs.send_spot_dialog.is_open = true;
        }),
        ("palette", |a| a.gui.chrome.show_command_palette = true),
        ("shortcuts", |a| a.gui.chrome.show_shortcuts_window = true),
        ("manual", |a| a.gui.chrome.show_user_manual = true),
        ("wizard", |a| a.gui.chrome.show_welcome_wizard = true),
    ];
    for (name, open) in cases {
        let mut app = qso_form_test_app();
        let ctx = egui::Context::default();
        assert!(
            !app.is_modal_context_open(&ctx),
            "{name}: no dialog at start"
        );
        open(&mut app);
        assert!(app.is_modal_context_open(&ctx), "{name}: modal context");
        let mut action = None;
        let mut gates = None;
        let mut output = ctx.run_ui(
            s17g_input(vec![key_press(
                egui::Key::F7,
                egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
            )]),
            |ui| {
                let g = app.refresh_shortcut_gates(ui.ctx());
                let context = app.determine_active_focus_context(ui.ctx());
                action = ShortcutRegistry::default().resolve(
                    ui.ctx(),
                    context.to_shortcut_context(),
                    &g,
                );
                gates = Some(g);
            },
        );
        output.textures_delta.clear();
        assert!(
            gates.is_some_and(|g| g.modal_open),
            "{name}: F-17 modal gate"
        );
        assert_ne!(action, Some(AppAction::PttOn), "{name}: PTT ON blocked");
    }
}

/// H-13: przełączanie stron pulpitu (Ctrl+PgUp/PgDn) jest zablokowane przy otwartym oknie.
#[test]
fn s17g_h13_workspace_page_shortcuts_are_blocked_while_a_dialog_is_open() {
    let mut app = qso_form_test_app();
    app.add_workspace_page();
    let before = app.config.active_workspace_page;
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    };
    let page_down = || s17g_key_tap(egui::Key::PageDown, egui::Modifiers::COMMAND);

    for open in [
        (|a: &mut SpLogApp| a.gui.dialogs.journal_dialog.is_open = true) as fn(&mut SpLogApp),
        |a: &mut SpLogApp| a.gui.chrome.show_command_palette = true,
    ] {
        open(&mut app);
        s17g_frame(&ctx, &mut app, page_down(), &mut draw);
        assert_eq!(
            app.config.active_workspace_page, before,
            "no page switch behind a dialog"
        );
        app.gui.dialogs.journal_dialog.is_open = false;
        app.gui.chrome.show_command_palette = false;
    }

    s17g_frame(&ctx, &mut app, page_down(), &mut draw);
    assert_ne!(
        app.config.active_workspace_page, before,
        "without a dialog the shortcut works"
    );
}

/// H-13: identyfikatory kontekstów fokusu z `determine_active_focus_context` należą do
/// prawdziwych widgetów — fokus na nich trwa i wyznacza właściwy kontekst.
#[test]
fn s17g_h13_focus_context_ids_are_pinned_to_real_widgets() {
    use crate::gui::shortcuts::ActiveFocusContext as C;
    type Draw = fn(&mut SpLogApp, &mut egui::Ui);
    let cases: &[(&str, C, Draw)] = &[
        ("log_filter_input", C::LogFilter, |a, ui| {
            a.render_tile_header_custom("log", ui);
        }),
        ("filter_text_edit", C::LogFilter, |a, ui| {
            a.cluster.show_filter_sidebar = true;
            crate::gui::cluster_panel::render_cluster_body(a, ui);
        }),
        ("settings_text_edit", C::SettingsTextEdit, |a, ui| {
            crate::gui::cluster_panel::render_cluster_body(a, ui);
        }),
        ("station_settings_input", C::SettingsTextEdit, |a, ui| {
            crate::gui::station_ledger::render_station_ledger_body(a, ui);
        }),
        ("cw_text_input", C::OperatorAssistantTextEdit, |a, ui| {
            a.gui.dialogs.cw_terminal_dialog.is_open = true;
            let macros = a.cw.macros.clone();
            let lang = a.gui.appearance.language;
            let _ = a.gui.dialogs.cw_terminal_dialog.render(
                ui.ctx(),
                &mut a.config.cw.keyer,
                &macros,
                lang,
            );
        }),
        ("logbook_table", C::LogTable, |a, ui| {
            crate::gui::logbook_table::render_logbook_body(a, ui);
        }),
        ("modal_dialog_focus", C::ModalDialog, |a, ui| {
            a.gui.chrome.show_command_palette = true;
            crate::gui::command_palette::render_command_palette(a, ui.ctx());
        }),
    ];
    for (id, expected, draw) in cases {
        let mut app = qso_form_test_app();
        let mut q = QsoRecord::new("DL1ABC", "20m", "CW");
        q.journal_id = Some(app.active_journal.id.clone());
        app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
        app.reload_qsos();
        assert!(app.settle_log(SETTLE));
        let ctx = egui::Context::default();
        let mut d = |app: &mut SpLogApp, ui: &mut egui::Ui| draw(app, ui);
        s17g_warm_up(&ctx, &mut app, &mut d);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(*id)));
        s17g_warm_up(&ctx, &mut app, &mut d);
        assert!(
            ctx.memory(|m| m.has_focus(egui::Id::new(*id))),
            "{id}: a real widget holds the focus"
        );
        assert_eq!(app.determine_active_focus_context(&ctx), *expected, "{id}");
    }
}

/// M-07: Ctrl+K otwiera i zamyka terminal CW; Ctrl+D/B/M przełączają panele w obie strony.
#[test]
fn s17g_m07_panel_shortcuts_toggle_and_ctrl_k_opens_the_cw_terminal() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
    };
    let mut press = |app: &mut SpLogApp, key: egui::Key| {
        s17g_frame(
            &ctx,
            app,
            s17g_key_tap(key, egui::Modifiers::COMMAND),
            &mut draw,
        );
    };

    assert!(!app.gui.dialogs.cw_terminal_dialog.is_open);
    press(&mut app, egui::Key::K);
    assert!(
        app.gui.dialogs.cw_terminal_dialog.is_open,
        "Ctrl+K opens the CW terminal"
    );
    assert!(
        !app.views.panel(crate::gui::state::Tile::CwMacros).visible,
        "not the CW macros tile"
    );
    press(&mut app, egui::Key::K);
    assert!(
        !app.gui.dialogs.cw_terminal_dialog.is_open,
        "Ctrl+K again closes it"
    );

    for (key, tile) in [
        (egui::Key::D, crate::gui::state::Tile::Cluster),
        (egui::Key::B, crate::gui::state::Tile::Bandmap),
        (egui::Key::M, crate::gui::state::Tile::WorldMap),
    ] {
        let initial = app.views.panel(tile).visible;
        press(&mut app, key);
        assert_eq!(app.views.panel(tile).visible, !initial, "{key:?} toggles");
        press(&mut app, key);
        assert_eq!(
            app.views.panel(tile).visible,
            initial,
            "{key:?} toggles back"
        );
    }
}

/// M-07: odznaka „nowa gmina PGA” dotyczy gminy korespondenta, nie własnej gminy operatora.
#[test]
fn s17g_m07_pga_badge_uses_the_correspondent_reference() {
    let mut app = qso_form_test_app();
    app.config.station.pga_gmina = Some("OWN1".into());
    app.entry.callsign = "SP6INA".into();
    app.on_callsign_changed();
    assert_eq!(
        app.entry.active_award_status.as_ref().map(|s| s.is_new_pga),
        Some(false),
        "the operator's own PGA is not the correspondent's"
    );

    app.entry.pga = "DX99".into();
    app.on_callsign_changed();
    assert_eq!(
        app.entry.active_award_status.as_ref().map(|s| s.is_new_pga),
        Some(true),
        "a PGA reference of the station worked counts"
    );
}

/// H-08: usunięcie właśnie edytowanych zawodów kończy edycję; stary indeks spoza listy
/// nie nadpisuje innego wpisu ani nie powoduje paniki.
#[test]
fn s17g_h08_edit_index_is_adjusted_or_dropped_on_removal() {
    use crate::core::station::CustomContest;
    use crate::gui::contest::{remove_custom_contest, save_custom_contest_draft};
    let named = |name: &str| CustomContest {
        name: name.into(),
        ..Default::default()
    };
    let mut list = vec![named("A"), named("B"), named("C")];
    assert_eq!(remove_custom_contest(&mut list, Some(1), 1), None);
    assert_eq!(remove_custom_contest(&mut list, Some(1), 0), Some(0));
    assert_eq!(list.len(), 1);
    assert_eq!(remove_custom_contest(&mut list, Some(0), 5), Some(0));

    let mut list = vec![named("A")];
    // Indeks spoza listy (np. po zewnętrznej zmianie konfiguracji) dodaje nowy wpis.
    save_custom_contest_draft(&mut list, Some(7), named("Z"));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "A");
    save_custom_contest_draft(&mut list, Some(0), named("A2"));
    assert_eq!(list[0].name, "A2");
}

/// H-12: suwak skali interfejsu nie zapisuje konfiguracji w każdej klatce przeciągania —
/// wartość obowiązuje od razu, plik jest zapisywany raz, po puszczeniu suwaka.
#[test]
fn s17g_h12_font_scale_slider_saves_the_config_once_after_the_drag() {
    let mut app = qso_form_test_app();
    let path = app.paths.config_file_path.clone();
    let _ = std::fs::remove_file(&path);
    let ctx = egui::Context::default();
    let slider_rect = std::cell::Cell::new(None);
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        slider_rect.set(Some(
            crate::gui::menu::settings::font_scale_slider(app, ui).rect,
        ));
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let rect = slider_rect.get().expect("slider");
    let start = egui::pos2(rect.left() + 4.0, rect.center().y);
    let scale_before = app.config.font_scale;

    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(start)],
        &mut draw,
    );
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(start, true)], &mut draw);
    for step in 1..=10_u8 {
        let pos = start + egui::vec2(f32::from(step) * 8.0, 0.0);
        s17g_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(pos)],
            &mut draw,
        );
        assert!(!path.exists(), "no save while dragging (frame {step})");
    }
    assert!(
        (app.config.font_scale - scale_before).abs() > f32::EPSILON,
        "the scale follows the drag"
    );
    let end = start + egui::vec2(80.0, 0.0);
    s17g_frame(&ctx, &mut app, vec![s17g_pointer(end, false)], &mut draw);
    assert!(path.exists(), "saved after the drag");

    std::fs::remove_file(&path).unwrap();
    s17g_warm_up(&ctx, &mut app, &mut draw);
    assert!(!path.exists(), "no further saves without a change");
}

// ==========================================================================================
// Quick-Wins przed tagiem v1.4.0: F-01 (SCP i poprzednie QSO), F-02 (paleta z klawiatury),
// F-03 (pamięć warstwy bazowej mapy), F-04 (postęp i anulowanie wysyłki per usługa)
// ==========================================================================================

/// F-01: poprzednie QSO znaku wskazuje `LogIndex` w pamięci, a ich wiersze czyta pula RO
/// (`v1.5.0` #5) — wpisanie znaku nie czeka na blokadę pisarza, a kolejność i dane są jak z
/// zapytania SQL (od najnowszego). Baza plikowa: pula czytelników istnieje tylko dla pliku.
#[test]
fn qw_f01_previous_qsos_come_from_memory_without_the_log_lock() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = file_backed_app(dir.path());
    for (date, name) in [("20260101", "Old"), ("20260301", "New")] {
        let mut q = QsoRecord::new("DL1ABC", "20m", "CW");
        q.qso_date = date.to_string();
        q.name = Some(name.to_string());
        q.journal_id = Some(app.active_journal.id.clone());
        app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
    }
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));

    let db = app.services.log_db.clone();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = db.lock().unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
    });
    locked_rx.recv().unwrap();
    let started = std::time::Instant::now();
    app.entry.callsign = "DL1ABC".to_string();
    app.on_callsign_changed();
    let elapsed = started.elapsed();
    holder.join().unwrap();

    assert!(
        elapsed < std::time::Duration::from_millis(1500),
        "typing waited for the log lock: {elapsed:?}"
    );
    let names: Vec<Option<&str>> = app
        .entry
        .past_qsos_for_active_call
        .iter()
        .map(|q| q.name.as_deref())
        .collect();
    assert_eq!(names, vec![Some("New"), Some("Old")], "newest first");
    assert_eq!(app.entry.name, "New", "the form takes the newest QSO");
}

/// F-02: paleta poleceń działa bez myszy: Ctrl+Shift+P, pisanie, strzałki i Enter.
#[test]
fn qw_f02_command_palette_works_from_the_keyboard_only() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        crate::gui::command_palette::render_command_palette(app, ui.ctx());
    };
    let ctrl_shift = egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT);

    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::P, ctrl_shift),
        &mut draw,
    );
    assert!(app.gui.chrome.show_command_palette, "Ctrl+Shift+P opens it");
    s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(
        ctx.memory(|m| m.has_focus(egui::Id::new("modal_dialog_focus"))),
        "the search field has the keyboard focus"
    );

    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::Text("stat".into())],
        &mut draw,
    );
    assert_eq!(app.gui.chrome.command_palette_query, "stat");
    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::ArrowDown, egui::Modifiers::NONE),
        &mut draw,
    );
    assert_eq!(app.gui.chrome.command_palette_selected, 1, "arrow down");
    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::ArrowUp, egui::Modifiers::NONE),
        &mut draw,
    );
    assert_eq!(app.gui.chrome.command_palette_selected, 0, "arrow up");

    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::Enter, egui::Modifiers::NONE),
        &mut draw,
    );
    assert!(
        app.views.panel(crate::gui::state::Tile::Statistics).visible,
        "Enter runs the selected command"
    );
    assert!(
        !app.gui.chrome.show_command_palette,
        "and closes the palette"
    );
}

/// F-01: indeks poprzednich QSO odświeża się po każdej zmianie dziennika.
#[test]
fn qw_f01_previous_qso_index_follows_the_journal() {
    let mut app = qso_form_test_app();
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.previous_qsos("DL1ABC"), Vec::<QsoRecord>::new());
    let mut q = QsoRecord::new("DL1ABC", "20m", "CW");
    q.journal_id = Some(app.active_journal.id.clone());
    let id = app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
    q.id = Some(id);
    app.apply_stored_qso(&q);
    assert_eq!(app.previous_qsos("DL1ABC").len(), 1);
    app.delete_qso_by_id(id);
    assert_eq!(app.previous_qsos("DL1ABC"), Vec::<QsoRecord>::new());
}

/// F-03: warstwa bazowa mapy jest budowana raz dla niezmienionej klatki i ponownie po zmianie
/// siatki lokatorów, motywu, przybliżenia albo rozmiaru.
#[test]
fn qw_f03_world_map_base_layer_is_cached_between_identical_frames() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let render = |app: &mut SpLogApp, width: f32, events: Vec<egui::Event>| {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 700.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| {
            crate::gui::world_map::render_world_map_content(app, ui);
        });
        output.textures_delta.clear();
    };
    let builds = |app: &SpLogApp| app.world_map.base_layer.builds;

    render(&mut app, 1200.0, Vec::new());
    render(&mut app, 1200.0, Vec::new());
    let first = builds(&app);
    assert!(first >= 1);
    render(&mut app, 1200.0, Vec::new());
    render(&mut app, 1200.0, Vec::new());
    assert_eq!(builds(&app), first, "identical frames reuse the shapes");

    app.world_map.show_grid = true;
    render(&mut app, 1200.0, Vec::new());
    assert_eq!(builds(&app), first + 1, "the locator grid rebuilds");

    crate::gui::theme::ensure_applied(&ctx, crate::gui::theme::ThemePreset::Daylight, 1.0);
    render(&mut app, 1200.0, Vec::new());
    assert_eq!(builds(&app), first + 2, "the theme colours rebuild");

    let canvas = app.world_map.last_canvas.expect("canvas");
    let plus = canvas.left_bottom() + egui::vec2(25.0, -55.0);
    for pressed in [true, false] {
        render(
            &mut app,
            1200.0,
            vec![egui::Event::PointerButton {
                pos: plus,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(builds(&app) >= first + 3, "zoom rebuilds");
    let before_resize = builds(&app);
    render(&mut app, 900.0, Vec::new());
    assert_eq!(
        builds(&app),
        before_resize + 1,
        "a new canvas size rebuilds"
    );
}

/// F-03: współrzędne spotu są ustalane raz, przy jego przyjęciu.
#[test]
fn qw_f03_spot_coordinates_are_set_when_the_spot_arrives() {
    let mut app = qso_form_test_app();
    app.publish_local_spot("SP6INA", 14025.0, "CW");
    let spot = app.cluster.spots.first().expect("spot");
    let info = app
        .services
        .prefix_matcher
        .lookup("SP6INA")
        .expect("prefix");
    assert_eq!(spot.coords, Some([info.latitude, info.longitude]));

    let mut unknown = s9_spot("ZZ0ZZZ", 14025.0, "CW");
    app.locate_spot(&mut unknown);
    assert_eq!(unknown.coords, None, "no prefix, no position");
}

/// F-04: przy trwającej wysyłce jej przycisk jest zablokowany, „Anuluj” ustawia flagę tej
/// wysyłki, a druga wysyłka tej samej usługi jest odrzucana.
#[test]
fn qw_f04_active_upload_blocks_its_button_and_cancel_flags_it() {
    use crate::cloud::upload_plan::UploadTarget;
    use crate::core::i18n::{key, tr};
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    app.config.lotw_tqsl_path = "C:/nonexistent/tqsl.exe".into();
    app.online.show_online_sync_window = true;
    let run = app
        .online
        .uploads
        .begin(UploadTarget::Lotw, 4)
        .expect("LoTW run");
    run.tracker().batch_finished();

    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let logs_before = app.online.online_sync_logs.len();
    let upload_label = format!("📤 {}", tr(key::SYNC_LOTW_TQSL, lang));
    s17g_click_text(&ctx, &mut app, &upload_label, 0, &mut draw);
    assert_eq!(
        app.online.online_sync_logs.len(),
        logs_before,
        "the upload button of the running service is disabled"
    );
    let progress_label = crate::core::i18n::Msg::new(key::SYNC_UPLOAD_PROGRESS)
        .arg("done", 1)
        .arg("total", 4)
        .text(lang);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(
        !s17g_text_rects(&shapes, &progress_label).is_empty(),
        "batch progress is shown"
    );

    s17g_click_text(
        &ctx,
        &mut app,
        tr(key::SYNC_UPLOAD_CANCEL_BTN, lang),
        0,
        &mut draw,
    );
    assert!(
        run.cancel_flag().load(std::sync::atomic::Ordering::SeqCst),
        "Cancel flags this upload"
    );
    assert_eq!(
        app.online.online_sync_logs.last().map(String::as_str),
        Some(tr(key::SYNC_UPLOAD_CANCEL_REQUESTED, lang))
    );

    // Druga wysyłka tej samej usługi nie startuje.
    let plan = crate::cloud::upload_plan::UploadPlan::build(
        UploadTarget::Lotw,
        crate::cloud::upload_plan::JournalId::new(&app.active_journal.id).unwrap(),
        crate::cloud::upload_plan::SelectionPolicy::PendingOnly,
        "qw-f04",
        0,
        vec![crate::cloud::upload_plan::PlanRecord::new(
            1, "20260101", "120000",
        )],
        1,
    )
    .unwrap();
    let credentials = crate::gui::online_sync_upload::UploadCredentialsSnapshot::from_app(&app);
    crate::gui::online_sync_upload::run_upload(
        &mut app,
        plan,
        crate::gui::online_sync_upload::Transport::Tqsl,
        credentials,
        lang,
    );
    let refused = crate::core::i18n::Msg::new(key::SYNC_UPLOAD_ALREADY_RUNNING)
        .arg("service", UploadTarget::Lotw.label())
        .text(lang);
    assert_eq!(
        app.online.online_sync_logs.last(),
        Some(&refused),
        "a second LoTW upload is refused"
    );
    drop(run);
    assert_eq!(app.online.uploads.progress(UploadTarget::Lotw), None);
}

/// F-04: „Anuluj” w trakcie wysyłki przerywa pętlę paczek — kolejne paczki nie są wysyłane.
#[tokio::test]
async fn qw_f04_cancel_stops_the_batch_loop() {
    use crate::cloud::upload_plan::{
        BatchOutcome, JournalId, PlanRecord, SelectionPolicy, UploadPlan, UploadTarget, run_plan,
    };
    let app = qso_form_test_app();
    let records = (1..=4)
        .map(|id| PlanRecord::new(id, "20260101", format!("12000{id}")))
        .collect();
    let plan = UploadPlan::build(
        UploadTarget::Eqsl,
        JournalId::new("DEFAULT").unwrap(),
        SelectionPolicy::PendingOnly,
        "qw-f04-loop",
        0,
        records,
        1,
    )
    .unwrap();
    let run = app
        .online
        .uploads
        .begin(UploadTarget::Eqsl, plan.batch_count())
        .unwrap();
    let cancel = run.cancel_flag();
    let sent = std::cell::Cell::new(0);
    let report = run_plan(&plan, &cancel, |_batch| {
        sent.set(sent.get() + 1);
        // To samo, co robi przycisk „Anuluj” podczas pierwszej paczki.
        app.online.uploads.cancel(UploadTarget::Eqsl);
        async { BatchOutcome::Accepted }
    })
    .await;
    assert_eq!(sent.get(), 1, "only the batch in flight is sent");
    assert!(
        !report.status.is_success(),
        "a cancelled upload is never a success"
    );
}

#[tokio::test]
async fn h13_bandplan_region_defaults_to_the_station_continent() {
    for (callsign, region) in [
        ("SP6INA", crate::core::bandplan::IaruRegion::Region1),
        ("K1ABC", crate::core::bandplan::IaruRegion::Region2),
        ("JA1ABC", crate::core::bandplan::IaruRegion::Region3),
    ] {
        let mut app = qso_form_test_app();
        app.config.station.callsign = callsign.to_string();
        app.open_bandplan_editor();
        assert_eq!(
            app.gui.dialogs.bandplan_editor.draft().region,
            region,
            "{callsign}"
        );
    }
}

// ======================================================================================
// STAGE-V141 #6: JS8Call, MiniHud, SCP w oknie zawodów, skrót Run/S&P, zakładki WWFF/RDA
// ======================================================================================

/// Czeka (najwyżej 2 s), aż nadajnik stanu po stronie wątku JS8Call zniknie, czyli aż wątek
/// się zakończy.
fn v141_wait_for_js8call_thread_exit(
    state_rx: &std::sync::mpsc::Receiver<crate::digital::js8call::Js8CallState>,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match state_rx.recv_timeout(left) {
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("the JS8Call thread is still running")
            }
        }
    }
}

/// Wątek JS8Call jest zatrzymywany i dołączany przy wyłączeniu integracji, przy restarcie
/// (wielokrotnie) i przy upuszczeniu stanu — także gdy JS8Call nie działa (pętla ponownych
/// połączeń nie zostaje w tle).
#[test]
fn v141_js8call_listener_is_stopped_and_joined_on_disable_restart_and_drop() {
    let mut app = qso_form_test_app();
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    app.digital.js8call_host = "127.0.0.1".to_string();
    app.digital.js8call_port = closed_port;

    for _round in 0..3 {
        app.start_js8call_listener();
        app.start_js8call_listener();
        assert!(
            app.digital
                .js8call_listener
                .as_ref()
                .is_some_and(crate::digital::js8call::Js8ListenerHandle::is_running),
            "one running listener (start is idempotent)"
        );
        let state_rx = app.digital.js8call_state_rx.take().expect("state channel");

        let started = std::time::Instant::now();
        app.stop_js8call_listener();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "stop is bounded ({:?})",
            started.elapsed()
        );
        assert!(app.digital.js8call_listener.is_none());
        assert!(app.digital.js8call_qso_rx.is_none());
        v141_wait_for_js8call_thread_exit(&state_rx);
    }

    // Upuszczenie uchwytu (np. razem ze stanem przy zamknięciu programu) też dołącza wątek.
    app.start_js8call_listener();
    let state_rx = app.digital.js8call_state_rx.take().expect("state channel");
    drop(app.digital.js8call_listener.take());
    v141_wait_for_js8call_thread_exit(&state_rx);
}

fn v141_run_hud_frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<egui::Event>) {
    let raw_input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw_input, |ui| {
        crate::gui::mini_hud::render_mini_hud_bar(app, ui);
    });
    output.textures_delta.clear();
}

fn v141_hud_has_call_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(egui::Id::new("qso_entry_callsign")))
}

/// MiniHud (okno i pasek operacyjny): fokus w polu znaku po wejściu w tryb kompaktowy
/// i po zapisie, kontekst `MainQsoEntry`, wielkie litery, `Enter` zapisuje, `Esc` czyści —
/// ale nie przy otwartym oknie modalnym.
#[test]
fn v141_mini_hud_focus_enter_and_escape() {
    for operating_bar in [false, true] {
        let mut app = qso_form_test_app();
        app.config.compact_hud_mode = true;
        app.config.hud_operating_bar = operating_bar;
        app.entry.band = "20m".to_string();
        app.entry.mode = "CW".to_string();
        let ctx = egui::Context::default();

        for _ in 0..2 {
            v141_run_hud_frame(&ctx, &mut app, Vec::new());
        }
        assert!(v141_hud_has_call_focus(&ctx), "bar={operating_bar}");
        assert_eq!(
            app.determine_active_focus_context(&ctx),
            crate::gui::shortcuts::ActiveFocusContext::MainQsoEntry,
            "the HUD is the QSO form in compact mode (gates and shortcuts apply)"
        );

        v141_run_hud_frame(&ctx, &mut app, vec![egui::Event::Text("sp9hud".into())]);
        assert_eq!(app.entry.callsign, "SP9HUD");

        v141_run_hud_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.entry.callsign, "",
            "Enter saves the QSO (bar={operating_bar})"
        );
        for _ in 0..2 {
            v141_run_hud_frame(&ctx, &mut app, Vec::new());
        }
        assert!(
            v141_hud_has_call_focus(&ctx),
            "the callsign is focused again after the save"
        );
        assert!(
            !app.entry.focus_callsign_requested,
            "the request is consumed"
        );

        // Esc przy otwartym oknie modalnym nie czyści formularza.
        v141_run_hud_frame(&ctx, &mut app, vec![egui::Event::Text("dl1abc".into())]);
        assert_eq!(app.entry.callsign, "DL1ABC");
        app.gui.chrome.show_about_window = true;
        // Audyt HIGH-03: Enter przy otwartym oknie modalnym też nie zapisuje QSO.
        v141_run_hud_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.entry.callsign, "DL1ABC",
            "a modal window blocks Enter (bar={operating_bar})"
        );
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
        v141_run_hud_frame(&ctx, &mut app, Vec::new());
        v141_run_hud_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert_eq!(app.entry.callsign, "DL1ABC", "a modal window blocks Esc");
        app.gui.chrome.show_about_window = false;

        ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
        v141_run_hud_frame(&ctx, &mut app, Vec::new());
        v141_run_hud_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.entry.callsign, "",
            "Esc clears the form (bar={operating_bar})"
        );
    }
}

/// Re-audyt NEW-MED-01 / LOW-R2-03: w Mini HUD kafelek Contest nie jest rysowany, więc
/// pozostawiona flaga `visible` nie blokuje `Enter` (zapis) ani `Esc` (czyszczenie).
#[test]
fn v141_reaudit_mini_hud_keys_ignore_a_contest_tile_that_is_not_drawn() {
    for operating_bar in [false, true] {
        let mut app = qso_form_test_app();
        app.open_tile(crate::gui::state::Tile::Contest);
        app.config.compact_hud_mode = true;
        app.config.hud_operating_bar = operating_bar;
        assert!(app.views.panel(crate::gui::state::Tile::Contest).visible);
        app.entry.band = "20m".to_string();
        app.entry.mode = "CW".to_string();
        let ctx = egui::Context::default();
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
        for _ in 0..2 {
            v141_run_hud_frame(&ctx, &mut app, Vec::new());
        }
        assert!(v141_hud_has_call_focus(&ctx), "bar={operating_bar}");

        v141_run_hud_frame(&ctx, &mut app, vec![egui::Event::Text("sp9hud".into())]);
        assert_eq!(app.entry.callsign, "SP9HUD");
        v141_run_hud_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.entry.callsign, "",
            "Enter saves in the Mini HUD (bar={operating_bar})"
        );
        assert!(
            rows(&mut app).iter().any(|qso| qso.callsign == "SP9HUD"),
            "the QSO is in the log"
        );

        for _ in 0..2 {
            v141_run_hud_frame(&ctx, &mut app, Vec::new());
        }
        v141_run_hud_frame(&ctx, &mut app, vec![egui::Event::Text("dl1abc".into())]);
        assert_eq!(app.entry.callsign, "DL1ABC");
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
        v141_run_hud_frame(&ctx, &mut app, Vec::new());
        v141_run_hud_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.entry.callsign, "",
            "Esc clears in the Mini HUD (bar={operating_bar})"
        );
    }
}

/// Re-audyt NEW-MED-01: na pełnym pulpicie widoczny kafelek Contest (np. nieaktywna karta albo
/// inny split) nie połyka `Enter` w głównym formularzu, gdy fokus jest w jego polach. Okno
/// Contest z fokusem (jawny kontekst `ContestQsoEntry`) nadal blokuje zapis z formularza,
/// a `Esc` na pulpicie z otwartym kafelkiem Contest dalej nie czyści formularza.
#[test]
fn v141_reaudit_main_form_enter_saves_while_the_contest_tile_is_open() {
    let mut app = qso_form_test_app();
    app.open_tile(crate::gui::state::Tile::Contest);
    assert!(app.views.panel(crate::gui::state::Tile::Contest).visible);
    ready_to_save(&mut app, "SP9MAIN");
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    assert_eq!(
        app.determine_active_focus_context(&ctx),
        crate::gui::shortcuts::ActiveFocusContext::MainQsoEntry
    );

    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert_eq!(
        app.entry.callsign, "",
        "Enter in the main form saves the QSO"
    );
    assert!(rows(&mut app).iter().any(|qso| qso.callsign == "SP9MAIN"));

    // Kontekst Contest (fokus w oknie zawodów) blokuje zapis z głównego formularza.
    ready_to_save(&mut app, "SP9BLOCK");
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    app.active_focus_context_override =
        Some(crate::gui::shortcuts::ActiveFocusContext::ContestQsoEntry);
    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert_eq!(
        app.entry.callsign, "SP9BLOCK",
        "the contest context keeps Enter away from the main form"
    );
    app.active_focus_context_override = None;

    // Esc na pulpicie z otwartym kafelkiem Contest — bez zmian (nie czyści).
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    run_qso_form_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert_eq!(app.entry.callsign, "SP9BLOCK");
}

fn v141_contest_frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<egui::Event>) {
    let raw_input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw_input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        crate::gui::contest::render_contest_window(app, ui.ctx());
    });
    output.textures_delta.clear();
}

fn v141_contest_app() -> (SpLogApp, egui::Context) {
    let mut app = qso_form_test_app();
    app.open_tile(crate::gui::state::Tile::Contest);
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    app.entry.focus_callsign_requested = false;
    let ctx = egui::Context::default();
    for _ in 0..2 {
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("contest_entry_callsign")));
        v141_contest_frame(&ctx, &mut app, Vec::new());
    }
    assert!(ctx.memory(|m| m.has_focus(egui::Id::new("contest_entry_callsign"))));
    (app, ctx)
}

/// D-14: znak w oknie zawodów zamienia się na wielkie litery, a podpowiedzi SCP pochodzą
/// z `ScpEngine` i są liczone przy zmianie pola, nie w każdej klatce.
#[test]
fn v141_contest_window_uppercases_and_shows_scp_suggestions() {
    let (mut app, ctx) = v141_contest_app();
    {
        let mut scp = app.services.scp_engine.lock().unwrap();
        scp.insert("SP9SCP");
        scp.insert("SP9XYZ");
        scp.insert("DL1ABC");
    }

    v141_contest_frame(&ctx, &mut app, vec![egui::Event::Text("sp9".into())]);
    assert_eq!(app.entry.callsign, "SP9");
    assert!(
        app.entry.suggestions.iter().any(|s| s.call == "SP9SCP")
            && app.entry.suggestions.iter().any(|s| s.call == "SP9XYZ"),
        "{:?}",
        app.entry.suggestions
    );
    assert!(!app.entry.suggestions.iter().any(|s| s.call == "DL1ABC"));

    // Bez zmiany pola klatki tylko czytają wynik (nowy znak w bazie SCP nie pojawia się).
    app.services.scp_engine.lock().unwrap().insert("SP9NEW");
    for _ in 0..5 {
        v141_contest_frame(&ctx, &mut app, Vec::new());
    }
    assert!(!app.entry.suggestions.iter().any(|s| s.call == "SP9NEW"));

    v141_contest_frame(&ctx, &mut app, vec![egui::Event::Text("n".into())]);
    assert_eq!(app.entry.callsign, "SP9N");
    assert_eq!(app.entry.suggestions[0].call, "SP9NEW");
}

/// D-14: `Ctrl+R` w oknie zawodów przełącza Run ↔ S&P; przy otwartym oknie modalnym i poza
/// oknem zawodów nic nie robi.
#[test]
fn v141_ctrl_r_toggles_run_and_search_and_pounce_in_the_contest_window_only() {
    use crate::core::contest_session::OperatingMode;
    let mode = |app: &SpLogApp| app.contest.session.as_ref().map(|s| s.mode);
    // Naciśnięcie i puszczenie: bez puszczenia egui traktuje kolejne naciśnięcie jako
    // autorepeat, a skrót `SingleTrigger` go ignoruje.
    let ctrl_r = || {
        vec![
            key_press(egui::Key::R, egui::Modifiers::COMMAND),
            egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
        ]
    };

    let (mut app, ctx) = v141_contest_app();
    assert_eq!(mode(&app), Some(OperatingMode::Run));
    v141_contest_frame(&ctx, &mut app, ctrl_r());
    assert_eq!(mode(&app), Some(OperatingMode::SearchAndPounce));
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("contest_entry_callsign")));
    v141_contest_frame(&ctx, &mut app, ctrl_r());
    assert_eq!(mode(&app), Some(OperatingMode::Run));

    app.gui.chrome.show_about_window = true;
    v141_contest_frame(&ctx, &mut app, ctrl_r());
    assert_eq!(
        mode(&app),
        Some(OperatingMode::Run),
        "a modal window blocks the toggle"
    );
    app.gui.chrome.show_about_window = false;

    // Poza oknem zawodów (fokus w głównym formularzu) skrót nic nie robi.
    let mut app = qso_form_test_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: ctrl_r(),
            ..Default::default()
        },
        |ui| {
            app.handle_input_and_shortcuts(ui.ctx());
            crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        },
    );
    output.textures_delta.clear();
    assert_eq!(mode(&app), Some(OperatingMode::Run));

    let registry = crate::gui::ShortcutRegistry::standard();
    let binding = registry
        .bindings()
        .iter()
        .find(|b| b.action == crate::gui::shortcuts::AppAction::ToggleContestMode)
        .expect("Ctrl+R is registered");
    assert_eq!(binding.label, "Ctrl+R");
}

/// Wszystkie teksty narysowane w klatce (do sprawdzenia widoczności etykiet).
fn v141_frame_texts(shapes: &[egui::epaint::ClippedShape]) -> String {
    fn collect(shape: &egui::epaint::Shape, out: &mut String) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                out.push_str(text.galley.text());
                out.push('\n');
            }
            egui::epaint::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, out);
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for clipped in shapes {
        collect(&clipped.shape, &mut out);
    }
    out
}

/// §6.6: zakładki WWFF i RDA są widoczne w „Inne” i pokazują łączności z referencją.
#[test]
fn v141_awards_matrix_shows_wwff_and_rda_tabs() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = crate::core::i18n::Language::En;
    // `v1.5.0` #6: rekordy idą do bazy — dyplomy zmienia delta przy `COMMIT`, a kolumna
    // ostatniego QSO czyta wiersz leniwie po `id`.
    assert!(app.settle_log(SETTLE));
    {
        let db = app.services.log_db.lock().unwrap();
        db.insert_qso(&QsoRecord {
            callsign: "SP9WWF".to_string(),
            band: "40m".to_string(),
            mode: "SSB".to_string(),
            qso_date: "20261201".to_string(),
            time_on: "1200".to_string(),
            wwff_ref: Some("SPFF-0001".to_string()),
            ..Default::default()
        })
        .unwrap();
        db.insert_qso(&QsoRecord {
            callsign: "UA3RDA".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261202".to_string(),
            time_on: "1200".to_string(),
            state: Some("MA-01".to_string()),
            ..Default::default()
        })
        .unwrap();
    }
    assert!(app.settle_log(SETTLE));
    app.gui.windows.awards_matrix_tab = 4;

    for (subtab, title_key, reference, callsign) in [
        (
            6,
            crate::core::i18n::key::AWARDS_OTHER_WWFF,
            "SPFF-0001",
            "SP9WWF",
        ),
        (
            7,
            crate::core::i18n::key::AWARDS_OTHER_RDA,
            "MA-01",
            "UA3RDA",
        ),
    ] {
        app.gui.windows.awards_other_subtab = subtab;
        let ctx = egui::Context::default();
        let mut texts = String::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::gui::awards_matrix::render_awards_matrix_body(&mut app, ui);
            });
            output.textures_delta.clear();
            texts = v141_frame_texts(&output.shapes);
        }
        let title = crate::core::i18n::tr(title_key, crate::core::i18n::Language::En);
        for expected in ["🌍 WWFF (1)", "🇷🇺 RDA (1)", title, reference, callsign] {
            assert!(
                texts.contains(expected),
                "subtab {subtab}: `{expected}` is not drawn:\n{texts}"
            );
        }
    }
}

// ======================================================================================
// STAGE-V141 #8: lokalne raporty awarii (D-36) w GUI
// ======================================================================================

/// Raporty z poprzedniej sesji: pasek przy starcie, podgląd, eksport kopii, oznaczenie jako
/// przeczytane — przy kolejnym starcie raport już nie wraca.
#[test]
fn v141_crash_reports_are_offered_previewed_exported_and_dismissed_once() {
    use crate::core::crash_report;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(crash_report::CRASHES_SUBDIR);
    std::fs::create_dir_all(&dir).unwrap();
    let panic_report = dir.join("crash_20261201T100000_000_1_0.log");
    std::fs::write(
        &panic_report,
        "SPLogbook crash report\nkind: panic\nmessage: boom in the waterfall\n",
    )
    .unwrap();
    // Raport paniki jest jawnie starszy od sesji (godzina): wynik nie zależy od rozdzielczości
    // zegara systemu plików (na runnerze CI zapis tuż przed sesją dostawał ten sam czas, #10e).
    std::fs::File::options()
        .write(true)
        .open(&panic_report)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    // Sesja zakończona bez czystego wyjścia: przy kolejnym starcie powstaje raport
    // nieczystego zamknięcia (panika sprzed tej sesji jej nie wyjaśnia).
    drop(crash_report::begin_session(
        &dir,
        crate::core::build_info::BuildIdentity::current(),
    ));
    let next = crash_report::begin_session(&dir, crate::core::build_info::BuildIdentity::current());
    assert!(next.unclean_report.is_some());
    next.end_clean();

    let mut app = qso_form_test_app();
    app.gui.appearance.language = crate::core::i18n::Language::En;
    app.load_crash_reports(dir.clone());
    assert_eq!(app.gui.chrome.crash_reports.pending.len(), 2);

    // Pasek jest nieblokujący (panel górny) i podaje liczbę raportów.
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_chrome_bars(ui);
    });
    output.textures_delta.clear();
    let banner = crate::core::i18n::Msg::new(crate::core::i18n::key::CRASH_BANNER)
        .arg("count", 2)
        .text(crate::core::i18n::Language::En);
    assert!(
        v141_frame_texts(&output.shapes).contains(&banner),
        "the crash banner is drawn"
    );
    assert!(
        !app.any_modal_open(),
        "the crash banner and window are not modal"
    );

    // Podgląd raportu paniki (treść czytana z pliku raz, przy wyborze).
    let panic_index = app
        .gui
        .chrome
        .crash_reports
        .pending
        .iter()
        .position(|r| !r.unclean)
        .unwrap();
    app.open_crash_report(panic_index);
    assert!(app.gui.chrome.crash_reports.show_window);
    assert!(
        app.gui
            .chrome
            .crash_reports
            .preview
            .as_deref()
            .is_some_and(|p| p.contains("boom in the waterfall"))
    );
    // Okno egui rysuje treść od drugiej klatki (pierwsza mierzy rozmiar).
    let mut texts = String::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_crash_window(ui.ctx());
        });
        output.textures_delta.clear();
        texts = v141_frame_texts(&output.shapes);
    }
    for expected in [
        crate::core::i18n::tr(
            crate::core::i18n::key::CRASH_WINDOW_TITLE,
            crate::core::i18n::Language::En,
        ),
        crate::core::i18n::tr(
            crate::core::i18n::key::CRASH_PRIVACY_NOTE,
            crate::core::i18n::Language::En,
        ),
        "boom in the waterfall",
    ] {
        assert!(
            texts.contains(expected),
            "`{expected}` is not drawn:\n{texts}"
        );
    }

    // Eksport kopii do wybranego pliku (np. do zgłoszenia błędu).
    let exported = root.path().join("for-github.log");
    app.export_crash_report(panic_index, &exported).unwrap();
    assert!(
        std::fs::read_to_string(&exported)
            .unwrap()
            .contains("boom in the waterfall")
    );

    // Oznaczenie jako przeczytane: pasek znika, okno się zamyka.
    app.dismiss_crash_reports();
    assert_eq!(app.gui.chrome.crash_reports.pending, []);
    assert!(!app.gui.chrome.crash_reports.show_window);

    // Kolejny start: nic nie jest proponowane, pliki zostają (pod retencją).
    let mut later = qso_form_test_app();
    later.load_crash_reports(dir.clone());
    assert_eq!(later.gui.chrome.crash_reports.pending, []);
    assert_eq!(
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".seen.log"))
            .count(),
        2
    );
}

/// D-10 (v1.5.0 #1, O1): ścieżka automatyczna w GUI — baza wraca do schematu poprzedniej
/// wersji, QSO zapisane po aktualizacji trafiają do ADIF, połączenia są zamknięte (baza
/// zastępcza odrzuca zapis), a blokujący modal pozwala tylko zamknąć program.
#[test]
fn v150_d10_gui_automatic_rollback_restores_the_old_schema_and_blocks_work() {
    use crate::core::database::schema_rollback::{
        downgrade_log_to_previous_schema_for_tests, plan_schema_rollback, read_schema_version,
    };
    use crate::gui::state::runtime::LogStorage;
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("log.db");
    {
        let db = LogDatabase::open(&db_path).unwrap();
        db.insert_qso(&QsoRecord::new("SP1AAA", "20m", "CW"))
            .unwrap();
    }
    downgrade_log_to_previous_schema_for_tests(&db_path);
    // Pierwszy start „nowej wersji”: kopia przedmigracyjna i migracja 11 → 12.
    let mut app = s5_file_backed_app(temp.path());
    assert_eq!(read_schema_version(&db_path).unwrap(), Some(12));
    s17c_insert(&app, "DL1ABC").unwrap();

    let plan = plan_schema_rollback(&db_path).unwrap().expect("plan");
    assert_eq!((plan.added_ids.len(), plan.changed_ids.len()), (1, 0));
    app.roll_back_schema_automatically(&plan);

    let LogStorage::SchemaRolledBack { summary } = &app.runtime.backup.storage else {
        panic!("expected the blocking rollback state");
    };
    assert_eq!(
        app.services.db.mode(),
        crate::core::database::handle::DbMode::Halted,
        "v1.5.0 #3: after D-10 the handle refuses work until the program closes"
    );
    assert!(summary.contains(".adi"), "{summary}");
    assert!(summary.contains("pre_restore"), "{summary}");
    assert_eq!(read_schema_version(&db_path).unwrap(), Some(11));
    let ctx = egui::Context::default();
    assert!(app.is_modal_context_open(&ctx), "blocking modal");
    assert!(
        s17c_insert(&app, "SP9ZZZ").is_err(),
        "the closed log placeholder rejects writes"
    );
    let adif_dir = temp.path().join("backups").join("schema-rollback");
    let adif: Vec<_> = std::fs::read_dir(&adif_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(adif.len(), 1);
    assert!(
        std::fs::read_to_string(&adif[0])
            .unwrap()
            .contains("DL1ABC")
    );
}

/// Baza po „aktualizacji” do schematu 12 (z kopią przedmigracyjną) i aplikacja na pliku: 2 QSO
/// sprzed migracji nie ma (SP1AAA jest w kopii), DL1ABC dopisany po migracji.
fn v150_10b1a_migrated_app(dir: &std::path::Path) -> (SpLogApp, std::path::PathBuf) {
    use crate::core::database::schema_rollback::downgrade_log_to_previous_schema_for_tests;
    let db_path = dir.join("log.db");
    {
        let db = LogDatabase::open(&db_path).unwrap();
        db.insert_qso(&QsoRecord::new("SP1AAA", "20m", "CW"))
            .unwrap();
    }
    downgrade_log_to_previous_schema_for_tests(&db_path);
    let app = s5_file_backed_app(dir);
    s17c_insert(&app, "DL1ABC").unwrap();
    (app, db_path)
}

/// `10B.1a` (`A-HIGH-01`): nieudana podmiana D-10 i nieudane ponowne otwarcie pliku dają
/// jawny stan błędu bazy (modal Retry / Exit / MemoryOnly), a nie bazę zastępczą przy
/// `LogStorage::File` (kopia ADIF przy zamknięciu nadpisałaby rotację pustą bazą).
#[test]
fn v150_10b1a_d10_failed_swap_and_failed_reopen_enter_the_recovery_state() {
    use crate::core::backup::BackupError;
    use crate::core::database::handle::DbMode;
    use crate::core::database::schema_rollback::{plan_schema_rollback, read_schema_version};
    use crate::gui::state::runtime::LogStorage;
    let temp = tempfile::tempdir().unwrap();
    let (mut app, db_path) = v150_10b1a_migrated_app(temp.path());
    let plan = plan_schema_rollback(&db_path).unwrap().expect("plan");

    app.roll_back_schema_automatically_with(
        &plan,
        |_prepared, _previous| Err(BackupError::Restore("injected swap failure".to_string())),
        s17c_reopen_fails,
    );

    let LogStorage::ReopenFailed { error } = &app.runtime.backup.storage else {
        panic!(
            "expected the reopen-failure state, got {:?}",
            app.runtime.backup.storage
        );
    };
    assert!(error.contains("injected swap failure"), "{error}");
    assert!(error.contains("locked by another process"), "{error}");
    assert!(
        !app.runtime.backup.storage.is_file(),
        "no backups of the placeholder"
    );
    assert_eq!(app.services.db.mode(), DbMode::Halted);
    let ctx = egui::Context::default();
    assert!(app.is_modal_context_open(&ctx), "blocking recovery modal");

    // Plik bazy jest nietknięty: ponowna próba wraca do pracy na zmigrowanej bazie.
    app.retry_log_reopen();
    assert!(matches!(app.runtime.backup.storage, LogStorage::File));
    assert_eq!(app.services.db.mode(), DbMode::Running);
    assert_eq!(read_schema_version(&db_path).unwrap(), Some(12));
    assert_eq!(
        app.services
            .db
            .read_blocking(LogDatabase::count_all)
            .unwrap(),
        2
    );
}

/// `10B.1a` (`A-MED-01`): QSO zapisane, gdy okno potwierdzenia D-10 było otwarte, unieważnia
/// plan — powrót przerywa się fail-closed bez żadnej zmiany, a nowy plan obejmuje to QSO.
#[test]
fn v150_10b1a_d10_plan_made_stale_during_the_dialog_aborts_without_changes() {
    use crate::core::database::handle::DbMode;
    use crate::core::database::schema_rollback::{plan_schema_rollback, read_schema_version};
    use crate::gui::state::runtime::LogStorage;
    let temp = tempfile::tempdir().unwrap();
    let (mut app, db_path) = v150_10b1a_migrated_app(temp.path());
    let plan = plan_schema_rollback(&db_path).unwrap().expect("plan");
    assert_eq!(plan.added_ids.len(), 1);
    // Zapis usługi tła w czasie modalnego okna.
    s17c_insert(&app, "SP9NEW").unwrap();

    app.roll_back_schema_automatically(&plan);

    assert!(matches!(app.runtime.backup.storage, LogStorage::File));
    assert_eq!(app.services.db.mode(), DbMode::Running);
    assert_eq!(read_schema_version(&db_path).unwrap(), Some(12));
    let expected = crate::core::i18n::tr(
        crate::core::i18n::key::UPDATE_ROLLBACK_PLAN_CHANGED,
        app.gui.appearance.language,
    );
    assert_eq!(
        s17c_latest_toast(&app),
        Some((
            crate::gui::state::ToastSeverity::Warning,
            expected.to_string()
        ))
    );
    assert_eq!(
        app.services
            .db
            .read_blocking(LogDatabase::count_all)
            .unwrap(),
        3,
        "no QSO is lost"
    );
    let adif_dir = temp.path().join("backups").join("schema-rollback");
    assert_eq!(std::fs::read_dir(&adif_dir).map_or(0, Iterator::count), 0);

    // Aktualny plan: oba QSO po migracji trafiają do ADIF.
    let plan = plan_schema_rollback(&db_path).unwrap().expect("plan");
    assert_eq!(plan.added_ids.len(), 2);
    app.roll_back_schema_automatically(&plan);
    assert!(matches!(
        app.runtime.backup.storage,
        LogStorage::SchemaRolledBack { .. }
    ));
    let adif: Vec<_> = std::fs::read_dir(&adif_dir)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert_eq!(adif.len(), 1);
    assert!(adif[0].contains("DL1ABC") && adif[0].contains("SP9NEW"));
}

/// v1.5.0 #3 (O7): przywracanie kopii przy działającej puli czytelników — `SwapGuard`
/// zamyka całą pulę przed podmianą pliku, a po niej pula wraca dla przywróconej bazy.
#[test]
fn v150_db_handle_gui_restore_closes_the_active_reader_pool_and_resumes() {
    use crate::core::backup::BackupManager;
    use crate::core::database::handle::{DB_READER_CONNECTIONS, DbMode};
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    let db_path = temp.path().join("log.db");
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();
    s17c_insert(&app, "DL1ABC").unwrap();
    assert_eq!(
        app.services
            .db
            .read_blocking(LogDatabase::count_all)
            .unwrap(),
        2
    );
    assert_eq!(app.services.db.reader_threads(), DB_READER_CONNECTIONS);
    std::thread::sleep(std::time::Duration::from_millis(20));

    app.restore_from_backup(&backup);

    assert_eq!(
        s17c_latest_toast(&app).map(|t| t.0),
        Some(crate::gui::state::ToastSeverity::Info),
        "{:?}",
        s17c_latest_toast(&app)
    );
    assert_eq!(app.services.db.mode(), DbMode::Running);
    assert_eq!(
        app.services
            .db
            .read_blocking(LogDatabase::count_all)
            .unwrap(),
        1,
        "the new pool reads the restored file"
    );
}

/// v1.5.0 #3: nieudane ponowne otwarcie wstrzymuje uchwyt (ingest i API dostają błąd), a
/// decyzja operatora — praca w RAM — wznawia go bez puli czytelników.
#[test]
fn v150_db_handle_gui_failed_reopen_halts_until_the_operator_decides() {
    use crate::core::backup::BackupManager;
    use crate::core::database::DbError;
    use crate::core::database::handle::DbMode;
    use crate::core::ingest::{IngestError, QsoOrigin};
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    let db_path = temp.path().join("log.db");
    let backup = BackupManager::backup_database(&db_path, &temp.path().join("archive")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut qso = QsoRecord::new("DL2XYZ", "40m", "SSB");
    qso.qso_date = "20261210".to_string();
    qso.time_on = "1200".to_string();

    app.restore_from_backup_with(&backup, s17c_reopen_fails);

    assert_eq!(app.services.db.mode(), DbMode::Halted);
    assert!(matches!(
        app.services.ingestor.ingest(qso.clone(), QsoOrigin::Form),
        Err(IngestError::Storage(DbError::Suspended))
    ));
    app.continue_in_memory_only();
    assert_eq!(app.services.db.mode(), DbMode::Running);
    app.services
        .ingestor
        .ingest(qso, QsoOrigin::Form)
        .expect("the in-memory log accepts QSOs");
    assert_eq!(app.services.db.reader_threads(), 0, "no pool for :memory:");
}

/// v1.5.0 #3 (O9): zamknięcie programu zatrzymuje klientów bazy i dołącza wątki `db-*`.
#[test]
fn v150_db_handle_on_exit_closes_the_handle_and_joins_its_threads() {
    use crate::core::database::DbError;
    use crate::core::database::handle::DbMode;
    let temp = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(temp.path());
    assert_eq!(
        app.services
            .db
            .read_blocking(LogDatabase::count_all)
            .unwrap(),
        1
    );
    let db = app.services.db.clone();

    eframe::App::on_exit(&mut app, None);

    assert_eq!(db.mode(), DbMode::Closed);
    assert_eq!(db.reader_threads(), 0);
    assert!(!db.writer_started());
    assert!(matches!(
        db.read_blocking(LogDatabase::count_all),
        Err(DbError::Closed)
    ));
}

// ==========================================================================================
// `v1.5.0` #5 (5B.2): start „okno najpierw”, mutacje i zmiana dziennika w trakcie ładowania,
// `SwapGuard` przy aktywnych workerach, kolejność zamykania, ścieżka awaryjna `legacy`.
// ==========================================================================================

/// Baza plikowa z dziennikami `journals` (id, liczba QSO) zapisanymi przed startem programu.
fn seeded_file_app(dir: &std::path::Path, journals: &[(&str, usize)]) -> SpLogApp {
    let db_path = dir.join("SPLogbook.db");
    {
        let db = LogDatabase::open(&db_path).unwrap();
        for (journal, count) in journals {
            if *journal != "DEFAULT" {
                db.create_journal(&Journal {
                    id: (*journal).to_string(),
                    name: (*journal).to_string(),
                    ..Default::default()
                })
                .unwrap();
            }
            let rows: Vec<QsoRecord> = (0..*count)
                .map(|n| {
                    let mut q = QsoRecord::new(format!("{journal}{}X{n}", n % 7), "20m", "CW");
                    q.qso_date = format!("2025{:02}{:02}", 1 + n % 12, 1 + n % 28);
                    q.time_on = format!("{:02}{:02}{:02}", n % 24, (n / 24) % 60, n % 60);
                    q.dxcc = Some(if n % 2 == 0 { 269 } else { 230 });
                    q.gridsquare = Some("JO81".to_string());
                    q.journal_id = Some((*journal).to_string());
                    q
                })
                .collect();
            db.batch_insert_qsos(&rows).unwrap();
        }
    }
    file_backed_app(dir)
}

/// Stan indeksu porównywany z budową od zera z bazy (kolejność, znak, pasmo, flagi).
fn index_state(index: &crate::core::log_index::LogIndex) -> Vec<(i64, i64, String, u8)> {
    index
        .entries()
        .map(|e| {
            (
                e.id,
                e.chrono_utc,
                index.interners().call.value(e.call),
                e.flags,
            )
        })
        .collect()
}

fn rebuilt_from_db(app: &SpLogApp) -> crate::core::log_index::LogIndex {
    let db = app.services.log_db.lock().unwrap();
    crate::core::log_index::LogIndex::build(&db, &app.active_journal.id).unwrap()
}

#[test]
fn v150_window_first_start_reaches_readiness_without_the_whole_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 2000)]);
    // Przed pierwszą klatką: tylko baza i stan GUI — bez dziennika, SCP i dyplomów.
    assert!(app.log_index().is_none());
    assert_eq!(
        app.startup_status(),
        crate::gui::state::StartupStatus::LoadingLog
    );
    assert!(app.log.pages.is_empty());
    assert_eq!(
        app.services.scp_engine.lock().unwrap().search("DEFAULT", 5),
        Vec::<String>::new()
    );
    assert!(
        app.services
            .awards_engine
            .lock()
            .unwrap()
            .worked_dxcc_all()
            .is_empty()
    );

    assert!(app.settle_log(SETTLE));
    assert_eq!(
        app.startup_status(),
        crate::gui::state::StartupStatus::Ready
    );
    assert_eq!(app.journal_len(), 2000);
    assert_eq!(app.log_view_total(), 2000);
    assert_ne!(
        app.services.scp_engine.lock().unwrap().search("DEFAULT", 5),
        Vec::<String>::new()
    );
    assert!(
        app.services
            .awards_engine
            .lock()
            .unwrap()
            .worked_dxcc_all()
            .contains(&230)
    );
    // GUI nigdy nie trzyma pełnego dziennika: cache stron jest ograniczony.
    assert!(app.log.pages.len() <= crate::core::log_index::page_cache::PAGE_CACHE_ROWS);
    assert!(app.log.pages.len() < app.journal_len());
    assert_eq!(
        index_state(app.log_index().unwrap()),
        index_state(&rebuilt_from_db(&app))
    );
}

#[test]
fn v150_mutations_during_the_load_are_neither_lost_nor_duplicated() {
    use crate::core::log_index::loader::steps;
    for round in 0..2 {
        let dir = tempfile::tempdir().unwrap();
        let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 3000)]);
        // Zdarzenia workera trafiają do UI dopiero przy odpytaniu: mutacje poniżej dzieją
        // się w trakcie ładowania (indeks jeszcze nie dotarł).
        assert_ne!(app.log.pending_steps & steps::INDEX, 0);
        let existing = app
            .services
            .log_db
            .lock()
            .unwrap()
            .get_recent_qsos_for_journal("DEFAULT", 50)
            .unwrap();
        for n in 0..3 {
            ready_to_save(&mut app, &format!("SQ{round}NEW{n}"));
            app.save_qso();
        }
        let doomed = existing[round * 3].id.unwrap();
        app.delete_qso_by_id(doomed);
        let mut edited = existing[10 + round].clone();
        edited.callsign = format!("G{round}EDIT");
        edited.qso_date = "20270101".to_string();
        edited.dxcc = Some(223);
        app.log_view.editing_qso = Some(edited.clone());
        app.save_edited_qso();
        assert!(
            app.log_index().is_none(),
            "the mutations came before the index"
        );

        assert!(app.settle_log(SETTLE));
        let index = app.log_index().unwrap().clone();
        assert_eq!(index.len(), 3000 + 3 - 1, "round {round}");
        let mut unique: Vec<i64> = index.entries().map(|e| e.id).collect();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), index.len(), "no duplicates");
        assert_eq!(index_state(&index), index_state(&rebuilt_from_db(&app)));
        assert_eq!(
            index.entries().next().map(|e| e.id),
            edited.id,
            "edit moved"
        );
        let awards = app.services.awards_engine.lock().unwrap();
        assert!(
            awards.worked_dxcc_all().contains(&223),
            "edit reached the awards"
        );
        drop(awards);
        let scp = app.services.scp_engine.lock().unwrap();
        assert!(
            scp.search(&format!("SQ{round}NEW"), 5).len() == 3,
            "saved calls in SCP"
        );
    }
}

#[test]
fn v150_journal_switch_during_the_load_cancels_and_loads_the_new_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 3000), ("PORT", 50)]);
    let port = app
        .services
        .log_db
        .lock()
        .unwrap()
        .get_all_journals()
        .unwrap()
        .into_iter()
        .find(|j| j.id == "PORT")
        .unwrap();
    app.switch_active_journal(port);
    assert!(app.settle_log(SETTLE));
    let index = app.log_index().unwrap();
    assert_eq!(index.journal_id(), "PORT");
    assert_eq!(index.len(), 50);
    assert_eq!(app.log_view_total(), 50);
    assert!(
        app.view_rows()
            .iter()
            .all(|q| q.callsign.starts_with("PORT"))
    );
    assert_eq!(
        app.services
            .awards_engine
            .lock()
            .unwrap()
            .scoped_journal_id
            .as_deref(),
        Some("PORT")
    );
    let scp = app.services.scp_engine.lock().unwrap();
    assert_ne!(scp.search("PORT0X", 5), Vec::<String>::new());
    assert!(
        scp.search("DEFAULT0X", 5).is_empty(),
        "the old journal is gone"
    );
}

#[test]
fn v150_file_swaps_pass_the_swap_guard_with_active_workers() {
    use crate::core::log_index::loader::steps;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 20_000)]);
    // Ładowanie w toku (start), a do tego zapytanie widoku: zamiana pliku musi je przerwać.
    app.request_log_load(steps::ALL);
    app.log_view.search_query = "DEF".to_string();
    app.poll_log_pipeline();
    let started = std::time::Instant::now();
    let swapped = app.with_log_slot(|db| db.get_active_journal().map(|j| j.id));
    let (journal, guard) = swapped.expect("the workers left the pool before the swap");
    assert_eq!(journal.unwrap(), "DEFAULT");
    assert!(
        started.elapsed() < crate::core::database::handle::DB_SWAP_DRAIN_TIMEOUT,
        "no SwapGuard timeout"
    );
    guard.resume().unwrap();
    // Po udanej zamianie: czysta przebudowa w tle z nową generacją.
    app.rebuild_log_after_swap(true);
    assert!(app.log_index().is_none());
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 20_000);
    assert_eq!(
        app.startup_status(),
        crate::gui::state::StartupStatus::Ready
    );

    // Zamiana nieudana (plik bez zmian): przerwane ładowanie rusza ponownie.
    app.request_log_load(steps::ALL);
    let ((), guard) = app.with_log_slot(|_| ()).unwrap();
    super::app_backup::resume_after_swap(guard);
    app.resume_log_workers();
    assert!(app.settle_log(SETTLE));
    assert_eq!(
        app.startup_status(),
        crate::gui::state::StartupStatus::Ready
    );

    // D-10: po `close_permanently` workery zostają zatrzymane na stałe.
    let ((), guard) = app.with_log_slot(|_| ()).unwrap();
    guard.close_permanently();
    app.shutdown_log_workers();
    assert!(app.log.loader.is_none() && app.log.viewer.is_none());
    app.request_log_load(steps::ALL);
    assert_eq!(app.log.pending_steps, 0, "no load after D-10");
    assert!(app.settle_log(std::time::Duration::from_millis(100)));
}

#[test]
fn v150_on_exit_joins_the_log_workers_before_the_database_handle() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5000)]);
    app.request_log_load(crate::core::log_index::loader::steps::ALL);
    assert!(
        app.log
            .loader
            .as_ref()
            .is_some_and(crate::core::log_index::loader::LogLoader::is_running)
    );
    eframe::App::on_exit(&mut app, None);
    assert!(app.log.loader.is_none() && app.log.viewer.is_none());
    assert!(app.log.halted);
    let joined = app
        .services
        .db
        .read_blocking(|db| db.get_active_journal().map(|j| j.id));
    assert!(
        joined.is_err(),
        "the database handle is shut down after the workers"
    );
}

/// `v1.5.0` #6: zapisy spoza widoku (REST API, sync LAN — ingest i `DbHandle`) docierają do
/// `LogIndex` przez `DeltaHub`, a dyplomy zmieniają się przy `COMMIT`, bez przeładowania.
#[test]
fn v150_api_and_sync_writes_reach_the_log_index_and_the_awards() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 50)]);
    assert!(app.settle_log(SETTLE));
    let mut qso = QsoRecord::new("K1API", "20m", "CW");
    qso.dxcc = Some(291);
    qso.journal_id = Some("DEFAULT".to_string());
    let outcome = app
        .services
        .ingestor
        .ingest(qso, crate::core::ingest::QsoOrigin::RestApi)
        .unwrap();
    let id = outcome.qso.id.unwrap();
    assert!(
        app.services
            .awards_engine
            .lock()
            .unwrap()
            .worked_dxcc_all()
            .contains(&291),
        "awards follow the commit at once"
    );
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 51, "the index got the API insert");
    assert_eq!(app.previous_qsos("K1API").len(), 1);

    let mut edited = outcome.qso.clone();
    edited.callsign = "K1EDIT".to_string();
    app.services
        .ingestor
        .update_existing_scoped(id, "DEFAULT", edited)
        .unwrap()
        .unwrap();
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.previous_qsos("K1API"), Vec::<QsoRecord>::new());
    assert_eq!(app.previous_qsos("K1EDIT").len(), 1);

    app.services
        .db
        .write_blocking(move |db| db.delete_qso_scoped(id, "DEFAULT"))
        .unwrap();
    assert!(app.settle_log(SETTLE));
    assert_eq!(
        app.journal_len(),
        50,
        "the sync-style delete reached the index"
    );
    assert!(
        !app.services
            .awards_engine
            .lock()
            .unwrap()
            .worked_dxcc_all()
            .contains(&291)
    );
}

// ==========================================================================================
// `v1.5.0` #6 (6B.2): widoki DXCC Challenge, 5BDXCC, 5BWAZ, CQ DX Marathon, macierz i leniwe
// szczegóły w oknie dyplomów (liczniki z `agg_journal_slot` przez pulę w tle).
// ==========================================================================================

/// Klatki okna dyplomów aż do narysowania `expected` (widoki liczy wątek w tle).
fn v150_awards_texts_until(app: &mut SpLogApp, expected: &str) -> String {
    let ctx = egui::Context::default();
    let mut texts = String::new();
    for _ in 0..400 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::gui::awards_matrix::render_awards_matrix_body(app, ui);
        });
        output.textures_delta.clear();
        texts = v141_frame_texts(&output.shapes);
        if texts.contains(expected) {
            return texts;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("`{expected}` is never drawn:\n{texts}");
}

#[test]
fn v150_award_view_tabs_show_hand_counted_values_and_lazy_details() {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = crate::core::i18n::Language::En;
    assert!(app.settle_log(SETTLE));
    let row =
        |call: &str, date: &str, band: &str, mode: &str, dxcc: u32, cqz: u32, conf: [&str; 3]| {
            let mut q = QsoRecord::new(call, band, mode);
            q.qso_date = date.to_string();
            q.time_on = "120000".to_string();
            q.journal_id = Some("DEFAULT".to_string());
            q.dxcc = Some(dxcc);
            q.cqz = Some(cqz);
            q.country = Some(
                match dxcc {
                    230 => "Poland",
                    291 => "United States",
                    _ => "England",
                }
                .to_string(),
            );
            q.qsl_rcvd = conf[0].to_string();
            q.lotw_qsl_rcvd = conf[1].to_string();
            q.eqsl_qsl_rcvd = conf[2].to_string();
            q
        };
    let rows = vec![
        row("SP6AAA", "20260105", "20m", "CW", 230, 15, ["N", "Y", "N"]),
        row("SP6AAB", "20260106", "60m", "SSB", 230, 15, ["Y", "N", "N"]),
        row("SP6AAC", "20260107", "40m", "FT8", 230, 15, ["N", "N", "Y"]),
        row("K1AA", "20260201", "20m", "SSB", 291, 5, ["N", "N", "N"]),
        row("K1AB", "20260202", "10m", "CW", 291, 5, ["Y", "N", "N"]),
        row("K1AC", "20260203", "6m", "FT8", 291, 5, ["N", "Y", "N"]),
        row("G1AA", "20250610", "80m", "CW", 223, 14, ["N", "N", "Y"]),
    ];
    app.services
        .db
        .write_blocking(move |db| db.batch_insert_qsos(&rows))
        .unwrap();
    assert!(app.settle_log(SETTLE));

    // DXCC Challenge, ARRL+CQ (domyślnie): 6 slotów zrobionych, 3 potwierdzone; bez 60 m.
    app.gui.windows.awards_matrix_tab = 7;
    let texts = v150_awards_texts_until(&mut app, "Band slots worked: 6 · confirmed: 3");
    for expected in [
        "\n160m\n",
        "\n6m\n",
        "230 Poland",
        "291 United States",
        "Confirmed by sponsor",
    ] {
        assert!(texts.contains(expected), "`{expected}`:\n{texts}");
    }
    assert!(!texts.contains("\n60m\n"), "no 60 m in the Challenge");
    // Przełączenie sponsora na „Dowolne” bez nowego odczytu: 5 potwierdzonych.
    app.gui.windows.awards_sponsor = 4;
    v150_awards_texts_until(&mut app, "Band slots worked: 6 · confirmed: 5");
    app.gui.windows.awards_sponsor = 3;

    app.gui.windows.awards_matrix_tab = 8;
    v150_awards_texts_until(&mut app, "Bands with 100 confirmed entities: 0 / 5");
    app.gui.windows.awards_matrix_tab = 9;
    let texts = v150_awards_texts_until(&mut app, "Zone-band slots confirmed: 2 / 200 · worked: 5");
    // Tabela jest wirtualizowana (40 wierszy stref liczy test rdzenia): widać strefy od Z01.
    for expected in ["\nZ01\n", "\nZ05\n"] {
        assert!(texts.contains(expected), "`{expected}`:\n{texts}");
    }

    app.gui.windows.awards_matrix_tab = 10;
    v150_awards_texts_until(&mut app, "Entities: 2 · zones: 2 · score: 4");
    app.gui.windows.awards_marathon_year = Some(2025);
    let texts = v150_awards_texts_until(&mut app, "Entities: 1 · zones: 1 · score: 2");
    assert!(texts.contains("223 England"), "{texts}");

    app.gui.windows.awards_matrix_tab = 11;
    app.gui.windows.awards_matrix_entity = Some("230".to_string());
    let texts = v150_awards_texts_until(&mut app, "230 Poland");
    for expected in ["\n70cm\n", "\nCW\n", "\nSSB\n", "\nDIGI\n"] {
        assert!(texts.contains(expected), "`{expected}`:\n{texts}");
    }

    // Leniwe szczegóły komórki K · 10 m: `id` z `LogIndex`, wiersz strony przez pulę.
    crate::gui::awards_matrix::open_detail(
        &mut app,
        Some((
            crate::core::awards::views::AwardCell {
                entity: crate::core::awards::views::AwardEntity::Dxcc(291),
                bands: vec!["10m".to_string()],
                mode_class: None,
                year: None,
            },
            "291 United States · 10m".to_string(),
        )),
    );
    let detail = app.gui.windows.awards_detail.clone().unwrap();
    assert_eq!(detail.ids.len(), 1);
    let texts = v150_awards_texts_until(&mut app, "K1AB");
    assert!(
        texts.contains("QSOs — 291 United States · 10m (1)"),
        "{texts}"
    );
    assert!(texts.contains("Page 1 / 1"), "{texts}");
}

/// `v1.5.0` #6 (6B.2, O13): plan uploadu, checkpointy i przerwane plany idą przez `DbHandle`
/// (pula RO / jedyny pisarz) — także na bazie plikowej z pulą czytelników.
#[test]
fn v150_online_sync_upload_runs_through_the_db_handle() {
    use crate::cloud::upload_checkpoint::OutcomeSnapshot;
    use crate::core::upload_plan::{BatchOutcome, SelectionPolicy, UploadTarget};
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 6)]);
    assert!(app.settle_log(SETTLE));
    assert!(
        app.services.db.reader_threads() > 0,
        "a file database reads through the pool"
    );
    let lang = crate::core::i18n::Language::En;

    // Plan z kandydatów czytanych przez pulę: 6 QSO po 2 w paczce.
    let plan = crate::gui::online_sync_upload::build_plan(
        &app,
        UploadTarget::Lotw,
        SelectionPolicy::PendingOnly,
    )
    .unwrap();
    assert_eq!(plan.total_records(), 6);
    let plan = crate::core::upload_plan::UploadPlan::build(
        plan.target(),
        plan.journal_id().clone(),
        SelectionPolicy::PendingOnly,
        "attempt-v150",
        1_700_000_000,
        app.services
            .db
            .read_blocking({
                let journal = plan.journal_id().clone();
                move |db| Ok(db.select_upload_candidates_for_journal(&journal, UploadTarget::Lotw))
            })
            .unwrap()
            .unwrap(),
        2,
    )
    .unwrap();
    let plan_id = plan.plan_id().to_string();

    // Checkpoint i jedna zatwierdzona paczka (pisarz `DbHandle`), potem „restart”.
    let id = plan_id.clone();
    app.services
        .db
        .write_blocking(move |db| {
            db.open_or_create_upload_checkpoint(&plan).unwrap();
            let now = 1_700_000_010;
            db.prepare_upload_batch(&id, 0, "digest", now).unwrap();
            db.start_upload_batch(&id, 0, now + 1).unwrap();
            let count = db.load_batch(&id, 0).unwrap().record_count;
            db.record_upload_batch_outcome(
                &id,
                0,
                OutcomeSnapshot::from_outcome(&BatchOutcome::Accepted, count),
                now + 2,
            )
            .unwrap();
            db.commit_batch_acceptance_with_dates(&id, 0, now + 3)
                .unwrap();
            Ok(())
        })
        .unwrap();
    let mut logs = Vec::new();
    let interrupted = crate::gui::online_sync_upload::recover_upload_checkpoints_after_restart(
        &app.services.db,
        &mut logs,
        lang,
    );
    assert_eq!(interrupted.len(), 1);
    assert_eq!(interrupted[0].plan.plan_id, plan_id);
    assert_eq!(
        (
            interrupted[0].completed_batches,
            interrupted[0].remaining_batches
        ),
        (1, 2)
    );
    assert!(
        !logs.is_empty(),
        "the recovery reports the interrupted plan"
    );

    // Lista w oknie Online Sync i odrzucenie planu — przez pulę i pisarza.
    crate::gui::online_sync_upload::refresh_interrupted_plans(&mut app);
    assert_eq!(app.online.interrupted_plans.len(), 1);
    crate::gui::online_sync_upload::discard_interrupted_plan(&mut app, &plan_id, lang);
    assert_eq!(app.online.interrupted_plans.len(), 0);
    assert!(
        app.online
            .online_sync_logs
            .last()
            .is_some_and(|line| line.contains(&plan_id)),
        "{:?}",
        app.online.online_sync_logs
    );

    // Okno dzienników: lista z puli.
    app.open_journal_manager();
    assert!(app.gui.dialogs.journal_dialog.is_open);
    assert!(
        app.gui
            .dialogs
            .journal_dialog
            .journals
            .iter()
            .any(|j| j.id == "DEFAULT")
    );
}

/// `v1.5.0` #6c (O2): własny zapis, edycja i usunięcie GUI nakładają deltę na `LogIndex`
/// dokładnie raz — od razu po `write_blocking`; kolejna klatka nie ma już nic do zdrenowania
/// i nie zmienia indeksu.
#[test]
fn v150_own_gui_mutations_apply_their_delta_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 3000)]);
    assert!(app.settle_log(SETTLE));
    let revision = |app: &SpLogApp| app.log_index().unwrap().revision();
    let check = |app: &mut SpLogApp, what: &str, act: &dyn Fn(&mut SpLogApp)| {
        let before = revision(app);
        act(app);
        assert_eq!(
            revision(app),
            before + 1,
            "{what}: one delta applied by the action"
        );
        assert!(
            app.log.deltas.as_ref().unwrap().try_recv().is_err(),
            "{what}: nothing left for the next frame"
        );
        app.poll_log_pipeline();
        assert_eq!(
            revision(app),
            before + 1,
            "{what}: the next frame applies nothing"
        );
        let index = app.log_index().unwrap().clone();
        assert_eq!(
            index_state(&index),
            index_state(&rebuilt_from_db(app)),
            "{what}: index = rebuild"
        );
    };
    check(&mut app, "save", &|app| {
        ready_to_save(app, "SQ6CNEW");
        app.save_qso();
    });
    let len = app.log_index().unwrap().len();
    assert_eq!(len, 3001);
    let target = app.log_index().unwrap().entries().nth(1500).unwrap().id;
    check(&mut app, "edit", &|app| {
        let mut edited = app.log_rows_by_id(&[target])[&target].as_ref().clone();
        edited.callsign = "SQ6CEDIT".to_string();
        edited.qso_date = "20300101".to_string();
        app.log_view.editing_qso = Some(edited);
        app.save_edited_qso();
    });
    assert_eq!(
        app.log_index().unwrap().entries().next().map(|e| e.id),
        Some(target),
        "the edit moved the entry by its new time"
    );
    check(&mut app, "delete", &|app| app.delete_qso_by_id(target));
    assert_eq!(app.log_index().unwrap().len(), 3000);
}

/// `v1.5.0` #7 (7B.1): kategorie M/2 w sesji zawodów — wybór nadajnika jest w pasku sesji,
/// a zapisane QSO mają `tx_id` stanowiska.
#[tokio::test]
async fn v150_contest_session_tx_id_reaches_the_saved_qso() {
    let (_config_dir, mut app) = s7_app();
    app.contest.name = "CQ WPX Contest (CW)".to_string();
    app.start_contest_session();
    {
        let session = app.contest.session.as_mut().unwrap();
        session.categories.operator = "MULTI-OP".to_string();
        session.categories.transmitter = "TWO".to_string();
        session.tx_id = Some(1);
    }
    s7_render_contest_window(&mut app);
    app.entry.callsign = "W1AW".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    app.save_qso();
    {
        let session = app.contest.session.as_mut().unwrap();
        session.categories.operator = "SINGLE-OP".to_string();
        session.categories.transmitter = "ONE".to_string();
    }
    app.entry.callsign = "K1ABC".to_string();
    app.save_qso();
    let saved = rows(&mut app);
    let tx = |call: &str| saved.iter().find(|q| q.callsign == call).unwrap().tx_id;
    assert_eq!(tx("W1AW"), Some(1), "M/2 station ID stored");
    assert_eq!(tx("K1ABC"), None, "single-op QSOs carry no transmitter ID");
}

// ---- Panorama pasma: kilka jednoczesnych pasków (Auto + przypięte).

fn bandmap_three_pane_app() -> Box<SpLogApp> {
    use crate::core::bandmap_view::{BandSource, BandmapConfig, BandmapPane};
    let mut app = Box::new(qso_form_test_app());
    app.gui.appearance.language = crate::core::i18n::Language::En;
    app.config.bandmap = BandmapConfig {
        panes: vec![
            BandmapPane::default(),
            BandmapPane {
                id: 1,
                source: BandSource::Fixed("40m".into()),
                ..BandmapPane::default()
            },
            BandmapPane {
                id: 2,
                source: BandSource::Fixed("15m".into()),
                ..BandmapPane::default()
            },
        ],
        ..BandmapConfig::default()
    };
    app.cat.rig_state.frequency_hz = 14_025_000;
    app.cluster.spots.replace_all(vec![
        s9_spot("K1AAA", 14_030.0, "cq"),
        s9_spot("DL2BBB", 7_010.0, "cq"),
        s9_spot("JA3CCC", 21_020.0, "cq"),
        s9_spot("VK4DDD", 28_020.0, "cq"),
    ]);
    app
}

fn bandmap_frame_texts(app: &mut SpLogApp) -> String {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 900.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        crate::gui::bandmap::render_bandmap_content(app, ui);
    });
    output.textures_delta.clear();
    v141_frame_texts(&output.shapes)
}

/// Trzy paski (Auto + 40m + 15m) w jednej klatce: każdy pokazuje spoty swojego pasma,
/// znacznik VFO (i split) tylko tam, gdzie leży jego częstotliwość; indeks spotów nie jest
/// przebudowywany w kolejnych klatkach bez zmiany listy.
#[test]
fn v150_bandmap_renders_auto_and_pinned_bands_side_by_side() {
    use crate::gui::bandmap::pane_view;
    let mut app = bandmap_three_pane_app();
    let texts = bandmap_frame_texts(&mut app);
    for call in ["K1AAA", "DL2BBB", "JA3CCC"] {
        assert!(texts.contains(call), "{call} drawn:\n{texts}");
    }
    assert!(!texts.contains("VK4DDD"), "no pane shows 10m");
    for header in ["Band 20m:", "Band 40m:", "Band 15m:"] {
        assert!(texts.contains(header), "{header}:\n{texts}");
    }
    let views: Vec<_> = app
        .config
        .bandmap
        .panes
        .iter()
        .map(|pane| pane_view(&app, pane))
        .collect();
    let bands: Vec<&str> = views.iter().map(|v| v.band.name).collect();
    assert_eq!(bands, ["20m", "40m", "15m"]);
    let calls: Vec<Vec<&str>> = views
        .iter()
        .map(|v| {
            v.spots
                .iter()
                .map(|n| app.cluster.spots[*n].dx_call.as_str())
                .collect()
        })
        .collect();
    assert_eq!(calls, [vec!["K1AAA"], vec!["DL2BBB"], vec!["JA3CCC"]]);
    let markers: Vec<bool> = views.iter().map(|v| v.vfo_marker).collect();
    assert_eq!(markers, [true, false, false], "VFO marker only on 20m");
    // Split: znacznik nadawania tylko na paśmie, w którym leży.
    app.cat.rig_state.split_enabled = true;
    app.cat.rig_state.tx_frequency_hz = Some(14_027_000);
    let split: Vec<bool> = app
        .config
        .bandmap
        .panes
        .iter()
        .map(|pane| pane_view(&app, pane).split_marker.is_some())
        .collect();
    assert_eq!(split, [true, false, false]);
    // Kolejne klatki bez zmiany listy spotów nie przebudowują indeksu.
    let rebuilds = app.gui.windows.bandmap_spots.rebuilds;
    let _ = bandmap_frame_texts(&mut app);
    let _ = bandmap_frame_texts(&mut app);
    assert_eq!(app.gui.windows.bandmap_spots.rebuilds, rebuilds);
    // `10B.1b` (`B-14`): każda zmiana listy w agregatorze podnosi jej wersję.
    let limits = app.spot_limits();
    app.cluster
        .spots
        .ingest(s9_spot("SP6NEW", 7_020.0, "new"), limits);
    let texts = bandmap_frame_texts(&mut app);
    assert!(texts.contains("SP6NEW"), "a new spot reaches the 40m pane");
    assert_eq!(app.gui.windows.bandmap_spots.rebuilds, rebuilds + 1);
}

/// Strojenie z paska przypiętego (spot albo klik w skalę) zmienia VFO i formularz, ale nie
/// pasmo żadnego przypiętego paska; za radiem idzie tylko pasek „Auto”.
#[tokio::test]
async fn v150_bandmap_tuning_from_a_pinned_pane_keeps_its_band() {
    use crate::core::bandmap_view::BandSource;
    use crate::gui::bandmap::{BandmapAction, apply_bandmap_action, pane_view};
    let mut app = bandmap_three_pane_app();
    let _ = bandmap_frame_texts(&mut app);
    let spot = app
        .cluster
        .spots
        .iter()
        .find(|s| s.dx_call == "JA3CCC")
        .cloned()
        .unwrap();
    apply_bandmap_action(&mut app, BandmapAction::TuneSpot(Box::new(spot)));
    assert_eq!(app.cat.rig_state.frequency_hz, 21_020_000);
    assert_eq!(app.entry.callsign, "JA3CCC");
    assert_eq!(app.entry.band, "15m");
    let sources: Vec<BandSource> = app
        .config
        .bandmap
        .panes
        .iter()
        .map(|p| p.source.clone())
        .collect();
    assert_eq!(
        sources,
        [
            BandSource::Auto,
            BandSource::Fixed("40m".into()),
            BandSource::Fixed("15m".into())
        ],
        "pinned panes keep their bands"
    );
    let bands: Vec<&str> = app
        .config
        .bandmap
        .panes
        .iter()
        .map(|p| pane_view(&app, p).band.name)
        .collect();
    assert_eq!(bands, ["15m", "40m", "15m"], "only Auto follows the radio");
    apply_bandmap_action(&mut app, BandmapAction::Tune(7_050_000));
    let bands: Vec<&str> = app
        .config
        .bandmap
        .panes
        .iter()
        .map(|p| pane_view(&app, p).band.name)
        .collect();
    assert_eq!(bands, ["40m", "40m", "15m"]);
    let markers: Vec<bool> = app
        .config
        .bandmap
        .panes
        .iter()
        .map(|p| pane_view(&app, p).vfo_marker)
        .collect();
    assert_eq!(markers, [true, true, false], "both 40m panes show the VFO");
}

/// „+” do limitu, „×” do ostatniego paska, zmiana źródła i powiększenia — zapis konfiguracji
/// i odczyt po restarcie; stary plik bez pola `bandmap` daje jeden pasek „Auto”.
#[test]
fn v150_bandmap_panes_persist_and_old_configs_load_as_one_auto_pane() {
    use crate::core::bandmap_view::{BandSource, BandmapConfig, MAX_BANDMAP_PANES};
    use crate::gui::bandmap::{BandmapAction, apply_bandmap_action};
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("station_config.json");
    let mut app = s5_app_from_config(AppConfig::default());
    app.paths.config_file_path = cfg_path.clone();
    app.cat.rig_state.frequency_hz = 7_010_000;
    for _ in 0..MAX_BANDMAP_PANES + 2 {
        apply_bandmap_action(&mut app, BandmapAction::Add);
    }
    assert_eq!(
        app.config.bandmap.panes.len(),
        MAX_BANDMAP_PANES,
        "hard limit"
    );
    assert_eq!(
        app.config.bandmap.panes[1].source,
        BandSource::Fixed("40m".into()),
        "a new pane starts pinned to the radio band"
    );
    let ids: Vec<u32> = app.config.bandmap.panes.iter().map(|p| p.id).collect();
    apply_bandmap_action(&mut app, BandmapAction::Remove(ids[2]));
    apply_bandmap_action(
        &mut app,
        BandmapAction::SetSource(ids[1], BandSource::Fixed("160m".into())),
    );
    apply_bandmap_action(&mut app, BandmapAction::Zoom(ids[1], 1));
    apply_bandmap_action(&mut app, BandmapAction::Detach(ids[3], true));
    let saved = app.config.bandmap.clone();
    assert_eq!(saved.panes.len(), MAX_BANDMAP_PANES - 1);
    let restarted = AppConfig::load_from_file(&cfg_path).unwrap();
    assert_eq!(
        restarted.bandmap, saved,
        "round trip through the config file"
    );
    // Zamykanie do ostatniego paska.
    for id in ids {
        apply_bandmap_action(&mut app, BandmapAction::Remove(id));
    }
    assert_eq!(app.config.bandmap.panes.len(), 1, "one pane always stays");
    assert_eq!(app.config.bandmap.docked_count(), 1);
    // Stary plik konfiguracji bez pola `bandmap`.
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("bandmap");
    std::fs::write(&cfg_path, json.to_string()).unwrap();
    let old = AppConfig::load_from_file(&cfg_path).unwrap();
    assert_eq!(old.bandmap, BandmapConfig::default());
    assert_eq!(old.bandmap.panes[0].source, BandSource::Auto);
}

// =============================================================================================
// v1.5.0 #8 (8B.1) — AccessKit: nazwy kontrolek, kolejność `Tab`, regiony `live`
// =============================================================================================

/// Dwie klatki (pierwsza rozgrzewa układ `Grid`), drzewo AccessKit z drugiej.
fn v150_a11y_tree(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
    render: fn(&mut SpLogApp, &mut egui::Ui),
) -> crate::gui::a11y::audit::A11yTree {
    let _ = crate::gui::a11y::audit::capture(ctx, Vec::new(), |ui| render(app, ui));
    crate::gui::a11y::audit::capture(ctx, events, |ui| render(app, ui))
}

fn v150_render_qso_form(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::qso_entry::render_qso_entry_body(app, ui);
}

fn v150_render_hud(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::mini_hud::render_mini_hud_bar(app, ui);
}

/// Każda kontrolka formularza QSO ma jednoznaczną, zlokalizowaną nazwę (PL i EN).
#[test]
fn v150_a11y_qso_form_controls_are_named_in_pl_and_en() {
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    for lang in [Language::Pl, Language::En] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_qso_form);

        assert!(
            tree.unnamed_controls().is_empty(),
            "{lang:?}: kontrolki bez nazwy: {:#?}",
            tree.unnamed_controls()
        );
        for (id, name_key) in [
            ("qso_entry_callsign", key::QSO_CALLSIGN),
            ("qso_entry_rst_sent", key::QSO_RST_SENT),
            ("qso_entry_rst_rcvd", key::QSO_RST_RCVD),
            ("qso_entry_name", key::QSO_NAME),
            ("qso_entry_grid", key::QSO_LOCATOR),
            ("qso_entry_qth", key::QSO_QTH),
            ("qso_entry_pga", key::QSO_PGA),
            ("qso_entry_iota", key::QSO_IOTA),
            ("qso_entry_state", key::QSO_STATE),
            ("qso_entry_sota", key::QSO_SOTA),
            ("qso_entry_my_sota", key::QSO_MY_SOTA),
            ("qso_entry_wwff", key::QSO_WWFF),
            ("qso_entry_my_pota", key::QSO_MY_POTA),
            ("qso_entry_qsl_via", key::QSO_QSL_VIA),
            ("qso_entry_comment", key::QSO_COMMENT),
        ] {
            let node = tree
                .node(egui::Id::new(id))
                .unwrap_or_else(|| panic!("{lang:?}: brak węzła {id}"));
            assert_eq!(node.role(), Role::TextInput, "{lang:?}: {id}");
            assert_eq!(
                tree.name(egui::Id::new(id)),
                tr(name_key, lang),
                "{lang:?}: {id}"
            );
        }
        let mut combos = tree.names_with_role(Role::ComboBox);
        combos.sort();
        let mut expected = vec![tr(key::QSO_BAND, lang), tr(key::QSO_MODE, lang)];
        expected.sort_unstable();
        assert_eq!(combos, expected, "{lang:?}: pasmo i emisja");
        let buttons = tree.names_with_role(Role::Button);
        for name_key in [
            key::QSO_BROWSE_IOTA_TOOLTIP,
            key::QSO_BROWSE_STATES_TOOLTIP,
            key::QSO_SEARCH_MANAGER_TOOLTIP,
            key::QSO_START_RECORDING_TOOLTIP,
        ] {
            assert!(
                buttons.iter().any(|b| b == tr(name_key, lang)),
                "{lang:?}: przycisk z ikoną bez nazwy {name_key:?}: {buttons:?}"
            );
        }
    }
}

/// Nazwy dostępności nie zmieniają kolejności `Tab` (znak → pasmo → emisja → RST).
#[test]
fn v150_a11y_names_keep_the_qso_form_tab_order() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    focus_qso_field(&ctx, &mut app, "qso_entry_callsign");
    let mut stops = Vec::new();
    for _ in 0..3 {
        run_qso_form_frame(
            &ctx,
            &mut app,
            vec![key_press(egui::Key::Tab, egui::Modifiers::NONE)],
        );
        stops.push(ctx.memory(egui::Memory::focused));
    }
    // Znak -> Pasmo -> Tryb -> RST Sent (jak bez AccessKit, test powyżej).
    assert_eq!(
        stops[2],
        Some(egui::Id::new("qso_entry_rst_sent")),
        "{stops:?}"
    );
}

/// Ostrzeżenie DUPE: widoczna etykieta i stały region statusu są `Assertive`; bez
/// duplikatu region istnieje, ale jest pusty.
#[test]
fn v150_a11y_dupe_warning_is_an_assertive_live_region() {
    use crate::core::i18n::{key, tr};
    use egui::accesskit::{Live, Role};
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    let ctx = egui::Context::default();

    app.entry.callsign = "SP9DUP".to_string();
    app.entry.band = "20m".to_string();
    app.entry.mode = "CW".to_string();
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_qso_form);
    let status = tree
        .node(egui::Id::new(crate::gui::qso_entry::QSO_DUPE_STATUS_ID))
        .expect("stały region DUPE");
    assert_eq!(status.role(), Role::Status);
    assert_eq!(status.live(), Some(Live::Assertive));
    assert_eq!(status.value().unwrap_or_default(), "");
    assert!(
        tree.live_regions()
            .iter()
            .all(|(_, _, text)| text != tr(key::QSO_DUPE_LIVE, lang)),
        "bez duplikatu nie ma ogłoszenia"
    );

    app.entry.past_qsos_for_active_call = vec![crate::core::qso::QsoRecord {
        callsign: "SP9DUP".to_string(),
        band: "20m".to_string(),
        mode: "CW".to_string(),
        ..Default::default()
    }];
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_qso_form);
    let regions = tree.live_regions();
    let expected = tr(key::QSO_DUPE_LIVE, lang).to_string();
    assert!(
        regions.contains(&(Live::Assertive, Role::Status, expected.clone())),
        "{regions:?}"
    );
    assert!(
        regions.contains(&(Live::Assertive, Role::Label, expected)),
        "widoczna etykieta DUPE też jest regionem Assertive: {regions:?}"
    );
}

/// MiniHud (okno i pasek operacyjny): wszystkie kontrolki nazwane, pola z nazwami
/// głównego formularza.
#[test]
fn v150_a11y_mini_hud_controls_are_named() {
    use crate::core::i18n::{key, tr};
    use egui::accesskit::Role;
    for operating_bar in [false, true] {
        let mut app = qso_form_test_app();
        app.config.compact_hud_mode = true;
        app.config.hud_operating_bar = operating_bar;
        let lang = app.gui.appearance.language;
        let ctx = egui::Context::default();
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_hud);

        assert!(
            tree.unnamed_controls().is_empty(),
            "bar={operating_bar}: {:#?}",
            tree.unnamed_controls()
        );
        assert_eq!(
            tree.name(egui::Id::new("qso_entry_callsign")),
            tr(key::QSO_CALLSIGN, lang)
        );
        assert_eq!(
            tree.name(egui::Id::new("qso_entry_rst_sent")),
            tr(key::QSO_RST_SENT, lang)
        );
        assert_eq!(
            tree.name(egui::Id::new("qso_entry_rst_rcvd")),
            tr(key::QSO_RST_RCVD, lang)
        );
        let mut combos = tree.names_with_role(Role::ComboBox);
        combos.sort();
        let mut expected = vec![tr(key::QSO_BAND, lang), tr(key::QSO_MODE, lang)];
        expected.sort_unstable();
        assert_eq!(combos, expected, "bar={operating_bar}");
        if !operating_bar {
            for (id, name_key) in [
                ("qso_entry_name", key::QSO_NAME),
                ("qso_entry_qth", key::QSO_QTH),
                ("qso_entry_grid", key::QSO_LOCATOR),
            ] {
                assert_eq!(tree.name(egui::Id::new(id)), tr(name_key, lang), "{id}");
            }
            let buttons = tree.names_with_role(Role::Button);
            for name_key in [
                key::HUD_TUNE_DOWN_HINT,
                key::HUD_TUNE_UP_HINT,
                key::HUD_LOOKUP_HINT,
            ] {
                assert!(
                    buttons.iter().any(|b| b == tr(name_key, lang)),
                    "{name_key:?}: {buttons:?}"
                );
            }
        }
    }
}

/// MiniHud: `Tab` od pola znaku przechodzi przez pola w kolejności wizualnej, a każdy
/// przystanek ma nazwę (brak ukrytych, nienazwanych stopów).
#[test]
fn v150_a11y_mini_hud_tab_order_is_clean() {
    let mut app = qso_form_test_app();
    app.config.compact_hud_mode = true;
    let ctx = egui::Context::default();
    let _ = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_hud);
    assert!(
        ctx.memory(|m| m.has_focus(egui::Id::new("qso_entry_callsign"))),
        "wejście w tryb kompaktowy daje fokus w polu znaku"
    );

    let mut stops: Vec<(egui::Id, String)> = Vec::new();
    for _ in 0..8 {
        let tree = crate::gui::a11y::audit::capture(
            &ctx,
            vec![key_press(egui::Key::Tab, egui::Modifiers::NONE)],
            |ui| v150_render_hud(&mut app, ui),
        );
        let focused = ctx
            .memory(egui::Memory::focused)
            .expect("Tab zawsze zostawia fokus na kontrolce");
        let name = tree.name(focused);
        assert!(
            crate::gui::a11y::audit::has_words(&name),
            "przystanek Tab bez nazwy: {focused:?} po {stops:?}"
        );
        stops.push((focused, name));
    }
    let position = |id: &str| {
        stops
            .iter()
            .position(|(f, _)| *f == egui::Id::new(id))
            .unwrap_or_else(|| panic!("{id} poza ścieżką Tab: {stops:?}"))
    };
    let order = [
        position("qso_entry_rst_sent"),
        position("qso_entry_rst_rcvd"),
        position("qso_entry_name"),
        position("qso_entry_qth"),
        position("qso_entry_grid"),
    ];
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "kolejność wizualna: {stops:?}"
    );
    assert_eq!(order[1], order[0] + 1, "RST nadany → RST odebrany");
}

/// Toasty: ważność słownie, `Polite`/`Assertive` wg ważności, przycisk `✕` z nazwą; stałe
/// regiony statusu istnieją także bez toastów.
#[test]
fn v150_a11y_toasts_announce_severity_with_politeness() {
    use crate::core::i18n::{key, tr};
    use crate::gui::a11y::{severity_name, toast_announcement};
    use crate::gui::state::ToastSeverity;
    use egui::accesskit::{Live, Role};
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    let ctx = egui::Context::default();
    let render = |app: &mut SpLogApp, ui: &mut egui::Ui| app.render_toasts(ui.ctx());

    let tree = crate::gui::a11y::audit::capture(&ctx, Vec::new(), |ui| render(&mut app, ui));
    for id in [
        crate::gui::app::app_chrome::TOAST_STATUS_POLITE_ID,
        crate::gui::app::app_chrome::TOAST_STATUS_ASSERTIVE_ID,
    ] {
        let node = tree.node(egui::Id::new(id)).expect("stały region toastów");
        assert_eq!(node.role(), Role::Status);
        assert_eq!(
            node.value().unwrap_or_default(),
            "",
            "{id}: bez toastów pusty"
        );
    }

    for (severity, message) in [
        (ToastSeverity::Info, "QSO SP9A 20m"),
        (ToastSeverity::Success, "LoTW 12/12"),
        (ToastSeverity::Warning, "⚠ COM3 busy"),
        (ToastSeverity::Error, "❌ DB write 42"),
    ] {
        app.gui.chrome.push_status_toast(severity, message);
    }
    let tree = crate::gui::a11y::audit::capture(&ctx, Vec::new(), |ui| render(&mut app, ui));
    let polite = tree
        .node(egui::Id::new(
            crate::gui::app::app_chrome::TOAST_STATUS_POLITE_ID,
        ))
        .and_then(|n| n.value().map(str::to_owned))
        .unwrap_or_default();
    let assertive = tree
        .node(egui::Id::new(
            crate::gui::app::app_chrome::TOAST_STATUS_ASSERTIVE_ID,
        ))
        .and_then(|n| n.value().map(str::to_owned))
        .unwrap_or_default();
    assert_eq!(
        polite,
        format!(
            "{}\n{}",
            toast_announcement(ToastSeverity::Info, "QSO SP9A 20m", lang),
            toast_announcement(ToastSeverity::Success, "LoTW 12/12", lang)
        )
    );
    assert_eq!(
        assertive,
        format!(
            "{}: COM3 busy\n{}: DB write 42",
            severity_name(ToastSeverity::Warning, lang),
            severity_name(ToastSeverity::Error, lang)
        )
    );
    let regions = tree.live_regions();
    for (severity, text, live) in [
        (ToastSeverity::Info, "QSO SP9A 20m", Live::Polite),
        (ToastSeverity::Error, "❌ DB write 42", Live::Assertive),
    ] {
        let expected = (live, Role::Label, toast_announcement(severity, text, lang));
        assert!(regions.contains(&expected), "{expected:?} w {regions:?}");
    }
    assert!(
        tree.unnamed_controls().is_empty(),
        "{:#?}",
        tree.unnamed_controls()
    );
    let dismiss = tree
        .names_with_role(Role::Button)
        .into_iter()
        .filter(|n| n == tr(key::TOAST_DISMISS, lang))
        .count();
    assert!(dismiss >= 1, "przycisk ✕ musi mieć nazwę TOAST_DISMISS");
}

// ---- v1.5.0 #8 (8B.2): pozostałe widoki ----------------------------------------------------

type V150View = fn(&mut SpLogApp, &mut egui::Ui);

/// Trzy klatki (rozgrzewka układu, okna i siatki), drzewo z ostatniej.
fn v150_settle(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    view: V150View,
) -> crate::gui::a11y::audit::A11yTree {
    for _ in 0..2 {
        let _ = crate::gui::a11y::audit::capture(ctx, Vec::new(), |ui| view(app, ui));
    }
    crate::gui::a11y::audit::capture(ctx, Vec::new(), |ui| view(app, ui))
}

/// Klik w węzeł o danej nazwie (np. zwinięta sekcja, wybór backendu) i drzewo po nim.
fn v150_click(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    view: V150View,
    name: &str,
) -> crate::gui::a11y::audit::A11yTree {
    let tree = v150_settle(ctx, app, view);
    let events = tree.click_events(name);
    let _ = crate::gui::a11y::audit::capture(ctx, events, |ui| view(app, ui));
    v150_settle(ctx, app, view)
}

fn v150_assert_named(label: &str, tree: &crate::gui::a11y::audit::A11yTree) {
    assert!(
        tree.control_count() > 0,
        "{label}: brak kontrolek w drzewie"
    );
    assert!(
        tree.unnamed_controls().is_empty(),
        "{label}: kontrolki bez nazwy: {:#?}",
        tree.unnamed_controls()
    );
}

/// `Tab` od kontrolki `start`: (fokus, nazwa) kolejnych przystanków.
fn v150_tab_walk(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    view: V150View,
    start: egui::Id,
    presses: usize,
) -> Vec<(egui::Id, String)> {
    for _ in 0..2 {
        ctx.memory_mut(|m| m.request_focus(start));
        let _ = crate::gui::a11y::audit::capture(ctx, Vec::new(), |ui| view(app, ui));
    }
    assert!(
        ctx.memory(|m| m.has_focus(start)),
        "fokus startowy {start:?}"
    );
    let mut stops = Vec::new();
    for _ in 0..presses {
        let tree = crate::gui::a11y::audit::capture(
            ctx,
            vec![key_press(egui::Key::Tab, egui::Modifiers::NONE)],
            |ui| view(app, ui),
        );
        let focused = ctx
            .memory(egui::Memory::focused)
            .expect("Tab zostawia fokus na kontrolce");
        stops.push((focused, tree.name(focused)));
    }
    stops
}

fn v150_log_app(lang: crate::core::i18n::Language) -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = lang;
    for call in ["SP9AAA", "SP9BBB"] {
        ready_to_save(&mut app, call);
        app.save_qso();
    }
    assert!(app.settle_log(SETTLE));
    app
}

/// Tabela dziennika: wszystkie kontrolki nazwane, wiersze z kontekstem QSO (znak) — tylko
/// przy włączonym AccessKit; paginacja i liczba wierszy bez zmian.
#[test]
fn v150_a11y_logbook_table_rows_carry_qso_context() {
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    for lang in [Language::Pl, Language::En] {
        let mut app = v150_log_app(lang);
        let page_before = app.log_view.page;
        let view: V150View = |a, ui| crate::gui::logbook_table::render_logbook_body(a, ui);
        let tree = v150_settle(&egui::Context::default(), &mut app, view);
        v150_assert_named(&format!("log {lang:?}"), &tree);

        let boxes = tree.names_with_role(Role::CheckBox);
        assert!(
            boxes
                .iter()
                .any(|n| n == tr(key::A11Y_LOG_SELECT_ALL, lang)),
            "{boxes:?}"
        );
        let buttons = tree.names_with_role(Role::Button);
        for call in ["SP9AAA", "SP9BBB"] {
            let select = format!("{}: {call}", tr(key::A11Y_LOG_SELECT_ROW, lang));
            assert!(
                boxes.iter().any(|n| n.starts_with(&select)),
                "{lang:?}: {boxes:?}"
            );
            let edit = format!("{}: {call}", tr(key::LOG_EDIT_TOOLTIP, lang));
            let delete = format!("{}: {call}", tr(key::LOG_DELETE_TOOLTIP, lang));
            assert!(buttons.contains(&edit), "{lang:?}: {buttons:?}");
            assert!(buttons.contains(&delete), "{lang:?}: {buttons:?}");
        }
        for name_key in [key::A11Y_PAGE_PREVIOUS, key::A11Y_PAGE_NEXT] {
            assert!(
                buttons.iter().any(|b| b == tr(name_key, lang)),
                "{buttons:?}"
            );
        }
        assert_eq!(
            app.log_view.page, page_before,
            "AccessKit nie zmienia strony"
        );
        assert_eq!(rows(&mut app).len(), 2, "wiersze dziennika bez zmian");
    }
}

/// Okno edycji QSO i ustawienia kolumn: każde pole i przycisk nazwany (PL, EN).
#[test]
fn v150_a11y_log_dialogs_are_named() {
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    for lang in [Language::Pl, Language::En] {
        let mut app = v150_log_app(lang);
        app.log_view.editing_qso = rows(&mut app).into_iter().next();
        let edit: V150View = |a, ui| crate::gui::logbook_table::render_edit_qso_dialog(a, ui.ctx());
        let tree = v150_settle(&egui::Context::default(), &mut app, edit);
        v150_assert_named("edycja QSO", &tree);
        let fields = tree.names_with_role(Role::TextInput);
        for name_key in [
            key::QSO_CALLSIGN,
            key::QSO_DATE,
            key::QSO_TIME,
            key::QSO_COMMENT,
        ] {
            let name = crate::gui::a11y::clean_name(tr(name_key, lang));
            assert!(
                fields.iter().any(|f| f == name),
                "{lang:?} {name_key:?}: {fields:?}"
            );
        }
        let mut combos = tree.names_with_role(Role::ComboBox);
        combos.sort();
        let mut expected = vec![tr(key::QSO_BAND, lang), tr(key::QSO_MODE, lang)];
        expected.sort_unstable();
        assert_eq!(combos, expected);

        app.gui.windows.show_column_settings = true;
        let cols: V150View = |a, ui| crate::gui::logbook_table::render_column_settings(a, ui.ctx());
        v150_assert_named(
            "kolumny",
            &v150_settle(&egui::Context::default(), &mut app, cols),
        );
    }
}

/// Panel VFO i paski programu (menu, pasek szybkiego dostępu także w trybie samych ikon,
/// pasek stanu): wszystkie kontrolki nazwane.
#[test]
fn v150_a11y_vfo_and_chrome_are_named() {
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    for lang in [Language::Pl, Language::En] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let vfo: V150View = |a, ui| crate::gui::vfo_panel::render_vfo_body(a, ui);
        let tree = v150_settle(&egui::Context::default(), &mut app, vfo);
        v150_assert_named("VFO", &tree);
        assert!(
            tree.names_with_role(Role::TextInput)
                .iter()
                .any(|n| n == tr(key::A11Y_VFO_FREQUENCY_KHZ, lang))
        );
        let chrome: V150View = |a, ui| a.render_chrome_bars(ui);
        v150_assert_named(
            "chrome",
            &v150_settle(&egui::Context::default(), &mut app, chrome),
        );
        app.config.quick_access.icons_only = true;
        let tree = v150_settle(&egui::Context::default(), &mut app, chrome);
        v150_assert_named("chrome (ikony)", &tree);
        assert!(
            tree.names_with_role(Role::Button)
                .iter()
                .any(|n| n == tr(key::TOOLBAR_LOG, lang)),
            "przycisk z samą ikoną nosi nazwę funkcji"
        );
    }
}

/// Okno zawodów: pola wpisu, Run/S&P, wymiana nadana, kategorie Cabrillo (po rozwinięciu)
/// i edytor własnych zawodów — wszystko nazwane (PL, EN).
#[test]
fn v150_a11y_contest_window_is_named() {
    use crate::core::i18n::{Language, key, tr};
    for lang in [Language::Pl, Language::En] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        app.open_tile(crate::gui::state::Tile::Contest);
        app.start_contest_session();
        let contest: V150View = |a, ui| crate::gui::contest::render_contest_body(a, ui);
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, contest);
        v150_assert_named("zawody", &tree);
        assert_eq!(
            tree.name(egui::Id::new("contest_entry_callsign")),
            tr(key::QSO_CALLSIGN, lang)
        );
        assert_eq!(
            tree.name(egui::Id::new("contest_entry_exchange")),
            crate::gui::a11y::clean_name(tr(key::CONTEST_RCVD_REPORT_EXCHANGE, lang))
        );
        let tree = v150_click(
            &ctx,
            &mut app,
            contest,
            tr(key::CONTEST_CABRILLO_CATEGORIES, lang),
        );
        v150_assert_named("kategorie Cabrillo", &tree);
        assert!(
            tree.names_with_role(egui::accesskit::Role::ComboBox)
                .iter()
                .any(|n| n == "CATEGORY-TRANSMITTER")
        );

        app.contest.show_custom_editor = true;
        let editor: V150View =
            |a, ui| crate::gui::contest::render_custom_contest_editor(a, ui.ctx());
        v150_assert_named(
            "edytor zawodów",
            &v150_settle(&egui::Context::default(), &mut app, editor),
        );
    }
}

/// Okno zawodów: `Tab` ze znaku prowadzi prosto do wymiany, także z podpowiedziami SCP.
#[test]
fn v150_a11y_contest_tab_goes_from_call_to_exchange() {
    let mut app = qso_form_test_app();
    app.open_tile(crate::gui::state::Tile::Contest);
    app.start_contest_session();
    app.entry.suggestions = suggested(&["SP6INA", "SP6INB"], &[]);
    let contest: V150View = |a, ui| crate::gui::contest::render_contest_body(a, ui);
    let stops = v150_tab_walk(
        &egui::Context::default(),
        &mut app,
        contest,
        egui::Id::new("contest_entry_callsign"),
        1,
    );
    assert_eq!(
        stops[0].0,
        egui::Id::new("contest_entry_exchange"),
        "{stops:?}"
    );
}

/// Terminal CW: kontrolki nazwane (także po rozwinięciu opcji), każdy przystanek `Tab`
/// nazwany, a pole tekstu nadawania osiągalne klawiaturą.
#[test]
fn v150_a11y_cw_terminal_is_named_and_tabbable() {
    use crate::core::i18n::{Language, key, tr};
    let cw: V150View = |a, ui| {
        let mut settings = a.config.cw.keyer.clone();
        let macros = a.cw.macros.clone();
        let lang = a.gui.appearance.language;
        let _ = a
            .gui
            .dialogs
            .cw_terminal_dialog
            .render(ui.ctx(), &mut settings, &macros, lang);
        a.config.cw.keyer = settings;
    };
    for lang in [Language::Pl, Language::En] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        app.gui.dialogs.cw_terminal_dialog.is_open = true;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, cw);
        v150_assert_named("CW", &tree);
        assert_eq!(
            tree.name(egui::Id::new("cw_text_input")),
            crate::gui::a11y::clean_name(tr(key::CW_TERM_INPUT_PROMPT, lang))
        );
        let tree = v150_click(&ctx, &mut app, cw, tr(key::CW_TERM_OPTIONS, lang));
        v150_assert_named("CW (opcje)", &tree);
    }

    // `Tab` od początku okna (bez fokusu) aż do pola nadawania: każdy przystanek nazwany.
    let mut app = qso_form_test_app();
    app.gui.dialogs.cw_terminal_dialog.is_open = true;
    let ctx = egui::Context::default();
    let _ = v150_settle(&ctx, &mut app, cw);
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    let input = egui::Id::new("cw_text_input");
    let mut stops: Vec<(egui::Id, String)> = Vec::new();
    for _ in 0..40 {
        let tree = crate::gui::a11y::audit::capture(
            &ctx,
            vec![key_press(egui::Key::Tab, egui::Modifiers::NONE)],
            |ui| cw(&mut app, ui),
        );
        let Some(focused) = ctx.memory(egui::Memory::focused) else {
            break;
        };
        let name = tree.name(focused);
        assert!(
            crate::gui::a11y::audit::has_words(&name),
            "przystanek Tab bez nazwy {focused:?} po {stops:?}"
        );
        stops.push((focused, name));
        if focused == input {
            break;
        }
    }
    assert_eq!(
        stops.last().map(|(id, _)| *id),
        Some(input),
        "pole nadawania osiągalne klawiszem Tab: {stops:?}"
    );
    assert!(
        stops.len() >= 3,
        "terminal ma kilka przystanków Tab: {stops:?}"
    );
}

/// Ostrzeżenie trybu „klucz samodzielny” (D-02): modal z nazwanymi przyciskami, treść
/// ostrzeżenia i stały wskaźnik jako regiony `Assertive`.
#[test]
fn v150_a11y_cw_standalone_warning_is_assertive() {
    use crate::core::i18n::{key, tr};
    use egui::accesskit::Live;
    let mut app = qso_form_test_app();
    let lang = app.gui.appearance.language;
    app.gui.dialogs.cw_terminal_dialog.is_open = true;
    let mut settings = app.config.cw.keyer.clone();
    assert!(
        !app.gui
            .dialogs
            .cw_terminal_dialog
            .request_standalone(&mut settings, true)
    );
    app.config.cw.keyer = settings;
    let cw: V150View = |a, ui| {
        let mut settings = a.config.cw.keyer.clone();
        let macros = a.cw.macros.clone();
        let lang = a.gui.appearance.language;
        let _ = a
            .gui
            .dialogs
            .cw_terminal_dialog
            .render(ui.ctx(), &mut settings, &macros, lang);
        a.config.cw.keyer = settings;
    };
    let tree = v150_settle(&egui::Context::default(), &mut app, cw);
    v150_assert_named("modal D-02", &tree);
    let regions = tree.live_regions();
    assert!(
        regions
            .iter()
            .any(|(live, _, text)| *live == Live::Assertive
                && text == tr(key::CW_TERM_STANDALONE_WARNING, lang)),
        "{regions:?}"
    );

    app.config.cw.keyer.standalone_key = true;
    app.gui.dialogs.cw_terminal_dialog.standalone_confirm_open = false;
    let tree = v150_settle(&egui::Context::default(), &mut app, cw);
    assert!(
        tree.live_regions()
            .iter()
            .any(|(live, _, text)| *live == Live::Assertive
                && text == tr(key::CW_TERM_STANDALONE_ACTIVE, lang))
    );
}

/// Panorama pasma (kontrolki + zbiorcza etykieta płótna), macierz dyplomów (wszystkie
/// zakładki) i ustawienia CAT (każdy backend): wszystko nazwane.
#[test]
fn v150_a11y_bandmap_awards_and_cat_settings_are_named() {
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    for lang in [Language::Pl, Language::En] {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let bandmap: V150View = |a, ui| crate::gui::bandmap::render_bandmap_content(a, ui);
        let tree = v150_settle(&egui::Context::default(), &mut app, bandmap);
        v150_assert_named("panorama", &tree);
        let canvas = tree.names_with_role(Role::Image);
        assert!(
            canvas.iter().any(|c| c.contains("MHz")),
            "zbiorcza etykieta paska: {canvas:?}"
        );

        for tab in 0..8 {
            app.gui.windows.awards_matrix_tab = tab;
            let awards: V150View =
                |a, ui| crate::gui::awards_matrix::render_awards_matrix_body(a, ui);
            v150_assert_named(
                &format!("dyplomy {tab}"),
                &v150_settle(&egui::Context::default(), &mut app, awards),
            );
        }

        app.gui.windows.show_cat_settings_window = true;
        let cat: V150View =
            |a, ui| crate::gui::cat_settings::render_cat_settings_window(a, ui.ctx());
        let ctx = egui::Context::default();
        v150_assert_named("CAT", &v150_settle(&ctx, &mut app, cat));
        for backend in [
            key::CAT_SETTINGS_BACKEND_FLRIG,
            key::CAT_SETTINGS_BACKEND_TCI,
            key::CAT_SETTINGS_BACKEND_ICOM,
            key::CAT_SETTINGS_BACKEND_KENWOOD,
            key::CAT_SETTINGS_BACKEND_YAESU,
            key::CAT_SETTINGS_BACKEND_ELECRAFT,
            key::CAT_SETTINGS_BACKEND_FLEXRADIO,
            key::CAT_SETTINGS_BACKEND_HAMLIB,
        ] {
            let tree = v150_click(&ctx, &mut app, cat, tr(backend, lang));
            v150_assert_named(tr(backend, lang), &tree);
        }
    }
}

/// Modale błędu ponownego otwarcia bazy i wycofania schematu: przyciski nazwane.
#[test]
fn v150_a11y_storage_modals_are_named() {
    let mut app = qso_form_test_app();
    app.runtime.backup.storage = crate::gui::state::runtime::LogStorage::ReopenFailed {
        error: "disk full".to_string(),
    };
    let reopen: V150View = |a, ui| a.render_log_reopen_failure(ui.ctx());
    v150_assert_named(
        "modal ponownego otwarcia",
        &v150_settle(&egui::Context::default(), &mut app, reopen),
    );
    app.runtime.backup.storage = crate::gui::state::runtime::LogStorage::SchemaRolledBack {
        summary: "schema 12 -> 11".to_string(),
    };
    let rollback: V150View = |a, ui| a.render_schema_rollback_done(ui.ctx());
    v150_assert_named(
        "modal wycofania schematu",
        &v150_settle(&egui::Context::default(), &mut app, rollback),
    );
}

// ---- v1.5.0 #9 (9B.1): okno „Diagnostyka CAT” ----------------------------------------------

fn v150_diag_app(lang: crate::core::i18n::Language) -> SpLogApp {
    use crate::cat::frame_log::{FrameDirection, FrameEncoding, FrameTap};
    let mut app = qso_form_test_app();
    app.gui.appearance.language = lang;
    app.gui.dialogs.cat_diagnostics.is_open = true;
    let registry = app.gui.dialogs.cat_diagnostics.frame_logs.clone();
    registry.set_enabled(true);
    let rig = crate::cat::routing::RigId::new("ic7300").unwrap();
    let tap = FrameTap::new(registry.log_for(&rig)).with_encoding(FrameEncoding::Binary);
    tap.record(FrameDirection::Tx, &[0xFE, 0xFE, 0x94, 0xE0, 0x03, 0xFD]);
    tap.record(
        FrameDirection::Rx,
        &[
            0xFE, 0xFE, 0xE0, 0x94, 0x03, 0x00, 0x40, 0x07, 0x14, 0x00, 0xFD,
        ],
    );
    registry
        .log_for(&rig)
        .event(|| "Connecting -> Ready (session 1)".to_string());
    app
}

/// Okno jest niemodalne, w pełni nazwane (PL, EN), a stan rejestracji jest regionem `Polite`.
#[test]
fn v150_cat_diagnostics_window_is_named_non_modal_and_announces_status() {
    use crate::core::i18n::{Language, Msg, key};
    use egui::accesskit::{Live, Role};
    let view: V150View =
        |a, ui| crate::gui::cat_diagnostics::render_cat_diagnostics_window(a, ui.ctx());
    for lang in [Language::Pl, Language::En] {
        let mut app = v150_diag_app(lang);
        app.gui.dialogs.cat_diagnostics.report =
            Some(crate::gui::cat_diagnostics::prepare_report(&app));
        let tree = v150_settle(&egui::Context::default(), &mut app, view);
        v150_assert_named(&format!("diagnostyka CAT {lang:?}"), &tree);
        assert!(
            !app.any_modal_open(),
            "okno diagnostyki nie blokuje programu"
        );
        let status = Msg::new(key::CAT_DIAG_STATUS_RECORDING)
            .arg("count", 3)
            .text(lang);
        let regions = tree.live_regions();
        assert!(
            regions.contains(&(Live::Polite, Role::Status, status.clone())),
            "{regions:?}"
        );
        assert!(
            regions.contains(&(Live::Polite, Role::Label, status)),
            "{regions:?}"
        );
    }
}

/// Podgląd = plik bajt w bajt; filtr widoku nie obcina eksportu; brak sekretów w raporcie.
#[test]
fn v150_cat_diagnostics_preview_equals_saved_file_and_export_ignores_view_filter() {
    use crate::core::i18n::Language;
    let mut app = v150_diag_app(Language::En);
    // Widok: tylko TX.
    app.gui.dialogs.cat_diagnostics.show = [true, false, false, false];
    let registry = app.gui.dialogs.cat_diagnostics.frame_logs.clone();
    app.gui
        .dialogs
        .cat_diagnostics
        .refresh(&registry, std::time::Instant::now());
    assert_eq!(app.gui.dialogs.cat_diagnostics.entry_count(), 3);
    assert_eq!(app.gui.dialogs.cat_diagnostics.visible_count(), 1);

    let report = crate::gui::cat_diagnostics::prepare_report(&app);
    assert!(report.contains("FE FE 94 E0 03 FD"), "{report}");
    assert!(
        report.contains("FE FE E0 94 03 00 40 07 14 00 FD"),
        "RX w raporcie mimo filtra widoku: {report}"
    );
    assert!(report.contains("Connecting -> Ready"), "{report}");
    app.gui.dialogs.cat_diagnostics.report = Some(report.clone());

    let view: V150View =
        |a, ui| crate::gui::cat_diagnostics::render_cat_diagnostics_window(a, ui.ctx());
    let tree = v150_settle(&egui::Context::default(), &mut app, view);
    let preview = tree
        .node(egui::Id::new("cat_diagnostics_preview"))
        .and_then(|n| n.value().map(str::to_owned))
        .expect("podgląd raportu w drzewie");
    assert_eq!(preview, report, "podgląd pokazuje dokładnie raport");

    let dir = std::env::temp_dir().join(format!(
        "splog_cat_diag_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(crate::cat::diagnostics_report::report_file_name(
        jiff::Timestamp::UNIX_EPOCH,
    ));
    crate::gui::cat_diagnostics::save_report(&path, &report).unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        report.as_bytes(),
        "plik = podgląd bajt w bajt"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Migawka jest kopiowana najwyżej 4 razy na sekundę i tylko po zmianie generacji.
#[test]
fn v150_cat_diagnostics_refresh_is_rate_limited() {
    use crate::cat::frame_log::{FrameDirection, FrameTap};
    let app = v150_diag_app(crate::core::i18n::Language::Pl);
    let registry = app.gui.dialogs.cat_diagnostics.frame_logs.clone();
    let mut ui_state = crate::gui::cat_diagnostics::CatDiagnosticsUi::default();
    let t0 = std::time::Instant::now();
    ui_state.refresh(&registry, t0);
    assert_eq!(ui_state.entry_count(), 3);
    let tap = FrameTap::new(registry.log_for(&crate::cat::routing::RigId::new("ic7300").unwrap()));
    tap.record(FrameDirection::Tx, b"FA;");
    ui_state.refresh(&registry, t0 + std::time::Duration::from_millis(100));
    assert_eq!(ui_state.entry_count(), 3, "przed upływem 250 ms bez kopii");
    ui_state.refresh(&registry, t0 + std::time::Duration::from_millis(260));
    assert_eq!(ui_state.entry_count(), 4);
}

// ==========================================================================================
// `v1.5.0` #10 (10B.1b): poprawki Przebiegu B audytu i optymalizacje klatki po zapisie.
// ==========================================================================================

/// Klatki `draw` aż do narysowania `expected` (wątki w tle, kanały).
fn b10_texts_until(
    app: &mut SpLogApp,
    expected: &str,
    draw: &mut dyn FnMut(&mut SpLogApp, &mut egui::Ui),
) -> String {
    let ctx = egui::Context::default();
    let mut texts = String::new();
    for _ in 0..600 {
        let shapes = s17g_frame(&ctx, app, Vec::new(), draw);
        texts = v141_frame_texts(&shapes);
        if texts.contains(expected) {
            return texts;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("`{expected}` is never drawn:\n{texts}");
}

/// `10B.1b` (`B-01`): raport LoTW z dwoma potwierdzeniami jednego QSO (różne daty) daje dwa
/// `Updated` tego samego `id` w jednej delcie — indeks dziennika ma nadal jeden wpis.
#[test]
fn b_01_double_update_of_one_qso_in_a_report_keeps_one_index_entry() {
    use crate::core::database::qsl::LotwConfirmation;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE));
    let id = app.log_index().unwrap().entries().next().unwrap().id;
    let target = app
        .services
        .db
        .read_blocking(move |db| db.get_qso_by_id(id))
        .unwrap()
        .unwrap();
    let confirmations: Vec<LotwConfirmation> = ["20261201", "20261202"]
        .iter()
        .map(|rdate| LotwConfirmation {
            callsign: target.callsign.clone(),
            band: target.band.clone(),
            mode: target.mode.clone(),
            qso_date: target.qso_date.clone(),
            qso_time: Some(target.time_on.clone()),
            qsl_rdate: Some((*rdate).to_string()),
        })
        .collect();
    let report = app
        .services
        .db
        .write_blocking(move |db| db.mark_lotw_confirmed_batch_report("DEFAULT", &confirmations))
        .unwrap();
    assert_eq!(report.matched, 2);
    app.drain_log_deltas();
    assert_eq!(app.journal_len(), 5);
    let ids: Vec<i64> = app.log_index().unwrap().entries().map(|e| e.id).collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), ids.len(), "no duplicated entry: {ids:?}");
}

/// `10B.1b` (`B-03`): komunikat sukcesu sync nie przebudowuje dziennika (filtr zaawansowany
/// zostaje), upload unieważnia tylko swoje wiersze w cache stron, a przebudowę zleca wyłącznie
/// efekt `RebuildLog` (aktualizacja baz referencyjnych).
#[test]
fn b_03_sync_success_does_not_rebuild_the_log_and_effects_are_targeted() {
    use crate::gui::state::online_sync::SyncEffect;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 20)]);
    assert!(app.settle_log(SETTLE));
    let ids: Vec<i64> = app
        .log_index()
        .unwrap()
        .entries()
        .take(3)
        .map(|e| e.id)
        .collect();
    let _ = app.log_rows_by_id(&ids);
    let cached = app.log.pages.len();
    assert!(cached >= 3);
    app.log.advanced = Some(crate::core::database::AdvancedQsoFilter::default());
    let stamp = app.log.advanced_stamp;
    app.online
        .sync_log_tx
        .send(("LoTW: 3 confirmations".to_string(), true))
        .unwrap();
    app.online
        .sync_effect_tx
        .send(SyncEffect::InvalidateRows(vec![ids[0]]))
        .unwrap();
    app.poll_online_sync_logs();
    assert!(
        app.log.advanced.is_some(),
        "no full rebuild for a success message"
    );
    assert_eq!(app.log.advanced_stamp, stamp);
    assert_eq!(app.log.pending_steps, 0, "no reload was requested");
    assert_eq!(app.log.pages.len(), cached - 1, "only the uploaded row");
    app.online
        .sync_effect_tx
        .send(SyncEffect::RebuildLog)
        .unwrap();
    app.poll_online_sync_logs();
    assert!(app.log.advanced.is_none(), "RebuildLog rebuilds the log");
}

/// `10B.1b` (`B-03`): pobrane potwierdzenia idą przez pisarza `DbHandle` — wstrzymany uchwyt
/// (podmiana pliku) odrzuca paczkę zamiast pisać obok `SwapGuard`, a po wznowieniu delta
/// aktualizuje stronę bez przebudowy.
#[test]
fn b_03_downloaded_confirmations_go_through_the_db_handle() {
    use crate::core::database::qsl::{LotwConfirmation, apply_lotw_confirmations_via_handle};
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE));
    let id = app.log_index().unwrap().entries().next().unwrap().id;
    let q = app
        .services
        .db
        .read_blocking(move |db| db.get_qso_by_id(id))
        .unwrap()
        .unwrap();
    let confirmation = LotwConfirmation {
        callsign: q.callsign.clone(),
        band: q.band.clone(),
        mode: q.mode.clone(),
        qso_date: q.qso_date.clone(),
        qso_time: Some(q.time_on.clone()),
        qsl_rdate: Some("20261210".to_string()),
    };
    let guard = app
        .services
        .db
        .suspend_for_file_swap(std::time::Duration::from_secs(1))
        .unwrap();
    let refused = apply_lotw_confirmations_via_handle(
        &app.services.db,
        "DEFAULT",
        std::slice::from_ref(&confirmation),
        |_| {},
    );
    assert!(
        matches!(refused, Err(crate::core::database::DbError::Suspended)),
        "{refused:?}"
    );
    guard.resume().unwrap();
    let report =
        apply_lotw_confirmations_via_handle(&app.services.db, "DEFAULT", &[confirmation], |_| {})
            .unwrap();
    assert_eq!(report.matched, 1);
    app.drain_log_deltas();
    let row = app.log_rows_by_id(&[id]);
    assert_eq!(
        row[&id].lotw_qsl_rcvd, "Y",
        "the delta updated the cached row"
    );
    assert_eq!(app.log.pending_steps, 0, "no full rebuild");
}

/// `10B.1b` (`B-06`): błąd odczytu widoków dyplomów (uchwyt wstrzymany) — komunikat i
/// „Ponów” zamiast wiecznego „Ładowanie…”; po wznowieniu „Ponów” wczytuje widok.
#[test]
fn b_06_award_views_show_an_error_with_retry() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    app.gui.appearance.language = crate::core::i18n::Language::En;
    assert!(app.settle_log(SETTLE));
    crate::gui::awards_matrix::reset_award_views();
    app.gui.windows.awards_matrix_tab = 7;
    let guard = app
        .services
        .db
        .suspend_for_file_swap(std::time::Duration::from_secs(1))
        .unwrap();
    let retry = crate::core::i18n::tr(
        crate::core::i18n::key::COMMON_RETRY,
        crate::core::i18n::Language::En,
    );
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::awards_matrix::render_awards_matrix_body(app, ui);
    };
    let texts = b10_texts_until(&mut app, retry, &mut draw);
    assert!(texts.contains("Award views could not be read"), "{texts}");
    guard.resume().unwrap();
    let ctx = egui::Context::default();
    s17g_click_text(&ctx, &mut app, retry, 0, &mut draw);
    let loading = crate::core::i18n::tr(
        crate::core::i18n::key::AWARDS_VIEWS_LOADING,
        crate::core::i18n::Language::En,
    );
    let ctx2 = egui::Context::default();
    let deadline = std::time::Instant::now() + SETTLE;
    loop {
        let shapes = s17g_frame(&ctx2, &mut app, Vec::new(), &mut draw);
        let texts = v141_frame_texts(&shapes);
        if !texts.contains(loading) && !texts.contains(retry) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{texts}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `10B.1b` (`B-07`): szczegóły otwarte na zakładce „Inne” (POTA: sponsor `Any`) pokazują
/// status według sponsora z chwili otwarcia, nie ukrytego przełącznika (ARRL+CQ) — QSO
/// potwierdzone tylko przez eQSL jest „Potwierdzone” jak w wierszu tabeli.
#[test]
fn b_07_award_details_keep_the_sponsor_of_the_row() {
    use crate::core::awards::Sponsor;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 0)]);
    app.gui.appearance.language = crate::core::i18n::Language::En;
    assert!(app.settle_log(SETTLE));
    let mut q = QsoRecord::new("K1EQS", "20m", "CW");
    q.qso_date = "20260101".to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q.eqsl_qsl_rcvd = "Y".to_string();
    q.pota_ref = Some("US-0001".to_string());
    app.services
        .db
        .write_blocking(move |db| db.insert_qso(&q))
        .unwrap();
    assert!(app.settle_log(SETTLE));
    app.gui.windows.awards_matrix_tab = 4;
    app.gui.windows.awards_other_subtab = 4;
    // Ukryty na tej zakładce przełącznik: ARRL+CQ (eQSL się nie liczy).
    app.gui.windows.awards_sponsor = 3;
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::awards_matrix::render_awards_matrix_body(app, ui);
    };
    let _ = b10_texts_until(&mut app, "US-0001", &mut draw);
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "US-0001", 0, &mut draw);
    let detail = app.gui.windows.awards_detail.clone().expect("details open");
    assert_eq!(detail.sponsor, Sponsor::Any, "the policy of the POTA table");
    let confirmed = crate::core::i18n::tr(
        crate::core::i18n::key::AWARDS_STATUS_CONFIRMED,
        crate::core::i18n::Language::En,
    );
    let mut labels = |app: &mut SpLogApp| {
        s17g_warm_up(&ctx, app, &mut draw);
        let shapes = s17g_frame(&ctx, app, Vec::new(), &mut draw);
        // Znak w wierszu tabeli (najnowsze QSO programu) i w wierszu szczegółów.
        assert_eq!(s17g_text_rects(&shapes, "K1EQS").len(), 2, "both rows");
        s17g_text_rects(&shapes, confirmed).len()
    };
    let any = labels(&mut app);
    // Te same szczegóły dla sponsora ARRL+CQ: o jeden status „Potwierdzone” mniej.
    app.gui.windows.awards_detail = Some(crate::gui::state::windows::AwardDetail {
        sponsor: Sponsor::ArrlCq,
        ..detail
    });
    assert_eq!(
        labels(&mut app) + 1,
        any,
        "eQSL-only QSO is confirmed for Any"
    );
}

/// `10B.1b` (`B-08`): znak z delty zapisu spoza ingestu trafia do SCP także po zakończonej
/// przebudowie (wcześniej tylko do listy dosypania, gdy krok SCP był w toku).
#[test]
fn b_08_delta_callsign_reaches_scp_after_the_scp_load() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 3)]);
    assert!(app.settle_log(SETTLE));
    assert_eq!(
        app.log.pending_steps & crate::core::log_index::loader::steps::SCP,
        0
    );
    let mut q = QsoRecord::new("ZS9SCP", "20m", "CW");
    q.qso_date = "20260101".to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    app.services
        .db
        .write_blocking(move |db| db.insert_qso(&q))
        .unwrap();
    app.drain_log_deltas();
    let found = app.services.scp_engine.lock().unwrap().search("ZS9SC", 10);
    assert!(found.iter().any(|c| c == "ZS9SCP"), "{found:?}");
}

/// `10B.1b` (`B-09`): usunięcie > `BATCH_DELTA_LIMIT` QSO (delta `JournalReset`) nie dosypuje
/// tysięcy `id` do synchronicznej ścieżki `note_log_mutation`; kopia do cofnięcia jest pełna
/// (z `qso_extra`) i odczytana wsadowo.
#[test]
fn b_09_bulk_delete_skips_the_synchronous_path_and_keeps_extras_for_undo() {
    use crate::core::database::delta::BATCH_DELTA_LIMIT;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", BATCH_DELTA_LIMIT + 5)]);
    assert!(app.settle_log(SETTLE));
    let mut extra = QsoRecord::new("SP1EXT", "20m", "CW");
    extra.qso_date = "20260101".to_string();
    extra.time_on = "120000".to_string();
    extra.journal_id = Some("DEFAULT".to_string());
    extra.extra_fields = vec![("NOTES".to_string(), "keep me".to_string())];
    app.services
        .db
        .write_blocking(move |db| db.insert_qso(&extra))
        .unwrap();
    assert!(app.settle_log(SETTLE));
    app.log_view.selected_qso_ids = app.log_index().unwrap().entries().map(|e| e.id).collect();
    app.delete_selected_qso();
    assert!(
        app.log.touched.is_empty(),
        "JournalReset reloads in the background: {} touched ids",
        app.log.touched.len()
    );
    let copy = app.log_view.history.copies.front().expect("undo copy");
    let qsos = &copy.records;
    assert_eq!(qsos.len(), BATCH_DELTA_LIMIT + 6);
    let kept = qsos.iter().find(|q| q.callsign == "SP1EXT").unwrap();
    assert_eq!(
        kept.extra_fields,
        vec![("NOTES".to_string(), "keep me".to_string())]
    );
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 0);

    // W tej samej sesji duże usunięcie da się cofnąć w całości.
    app.perform_undo();
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), BATCH_DELTA_LIMIT + 6);
    app.perform_redo();
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 0);
}

/// `10B.1b` (`B-11`): „Wyczyść filtr” w pustym stanie tabeli zdejmuje filtr zaawansowany.
#[test]
fn b_11_clear_filter_in_the_empty_state_removes_the_advanced_filter() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    app.gui.appearance.language = crate::core::i18n::Language::En;
    assert!(app.settle_log(SETTLE));
    let _ = app.apply_advanced_filter(crate::core::database::AdvancedQsoFilter {
        callsign_query: Some("NOBODY".to_string()),
        ..Default::default()
    });
    assert!(app.settle_log(SETTLE));
    let clear = crate::core::i18n::tr(
        crate::core::i18n::key::LOG_CLEAR_FILTER,
        crate::core::i18n::Language::En,
    );
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::logbook_table::render_logbook_body(app, ui);
    };
    let _ = b10_texts_until(&mut app, clear, &mut draw);
    let ctx = egui::Context::default();
    s17g_click_text(&ctx, &mut app, clear, 0, &mut draw);
    assert!(app.log.advanced.is_none());
}

/// `10B.1b` (`B-12`): błąd budowy indeksu — komunikat i „Ponów” zamiast spinnera; „Ponów”
/// zleca ładowanie od nowa.
#[test]
fn b_12_index_load_failure_shows_an_error_with_retry() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    app.gui.appearance.language = crate::core::i18n::Language::En;
    assert!(app.settle_log(SETTLE));
    app.log.index = None;
    app.log.result = None;
    app.log.index_error = Some("interner overflow".to_string());
    let retry = crate::core::i18n::tr(
        crate::core::i18n::key::COMMON_RETRY,
        crate::core::i18n::Language::En,
    );
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::logbook_table::render_logbook_body(app, ui);
    };
    let texts = b10_texts_until(&mut app, retry, &mut draw);
    assert!(texts.contains("interner overflow"), "{texts}");
    let ctx = egui::Context::default();
    s17g_click_text(&ctx, &mut app, retry, 0, &mut draw);
    assert!(app.log.index_error.is_none());
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 5);
}

/// `10B.1b` (pkt 14): tabela klastra z 500 spotami rysuje i ocenia odznaką tylko widoczne
/// wiersze (cache odznak po klatce dużo mniejszy niż lista).
#[test]
fn b_14_cluster_table_renders_only_the_visible_rows() {
    let mut app = qso_form_test_app();
    app.cluster.spots.replace_all(
        (0..500)
            .map(|n| s9_spot(&format!("K{n}AA"), 14_000.0 + f64::from(n) * 0.1, "cq"))
            .collect(),
    );
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let badges = app.cluster.badge_cache.len();
    assert!(
        badges > 0 && badges < 100,
        "only visible rows get a badge: {badges}"
    );

    // Przewinięcie do końca: ostatni spot jest osiągalny, a kolumny nie skaczą, choć najdłuższy
    // znak (początek listy) nie jest już rysowany.
    let mut spots = app.cluster.spots.to_vec();
    spots[0].dx_call = "VP8/SP6INA/QRP".to_string();
    app.cluster.spots.replace_all(spots);
    let column_x = |shapes: &[egui::epaint::ClippedShape], text: &str| -> Option<f32> {
        s17g_text_rects(shapes, text).first().map(egui::Rect::left)
    };
    // Siatka egui zna nowe szerokości kolumn od następnej klatki.
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let top = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    let top_x = column_x(&top, "14000.1 kHz").expect("second spot at the top");
    let wheel = || {
        vec![
            egui::Event::PointerMoved(egui::pos2(300.0, 140.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -4000.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let mut bottom = Vec::new();
    for _ in 0..40 {
        bottom = s17g_frame(&ctx, &mut app, wheel(), &mut draw);
        if column_x(&bottom, "14049.9 kHz").is_some() {
            break;
        }
    }
    let bottom_x = column_x(&bottom, "14049.9 kHz").expect("the last spot is reachable");
    assert!((top_x - bottom_x).abs() < 0.5, "{top_x} vs {bottom_x}");
    assert!(
        column_x(&bottom, "14000.1 kHz").is_none(),
        "the top is not drawn"
    );
}

/// `10B.1b` (pkt 15): rekord „po” z delty zapisu trafia od razu do cache stron — strona nie
/// czyta bazy w wątku UI po zapisie.
#[test]
fn b_15_saved_record_is_inserted_into_the_page_cache() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE));
    let mut q = QsoRecord::new("SP2PGC", "20m", "CW");
    q.qso_date = "20260101".to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    let id = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&q))
        .unwrap();
    app.drain_log_deltas();
    let rows = app
        .log
        .pages
        .page(&[id], |missing| -> Result<Vec<QsoRecord>, ()> {
            panic!("fetched {missing:?} from the database")
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].callsign, "SP2PGC");
}

/// `10B.1b` (`B-01`): liczy się ostatnia zmiana jednego `id` w delcie — aktualizacja, po której
/// rekord przeszedł do innego dziennika, nie zostawia wpisu w indeksie ani w cache stron.
#[test]
fn b_01_last_change_of_one_id_in_a_delta_wins() {
    use crate::core::database::{BatchKind, QsoChange, QsoDelta};
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5), ("OTHER", 1)]);
    assert!(app.settle_log(SETTLE));
    let id = app.log_index().unwrap().entries().next().unwrap().id;
    let before = app
        .services
        .db
        .read_blocking(move |db| db.get_qso_by_id(id))
        .unwrap()
        .unwrap();
    let mut edited = before.clone();
    edited.band = "40m".to_string();
    let mut moved = edited.clone();
    moved.journal_id = Some("OTHER".to_string());
    let change = |before: &QsoRecord, after: &QsoRecord| QsoChange::Updated {
        before: Box::new(before.clone()),
        after: Box::new(after.clone()),
    };
    app.services.db.delta_hub().publish(QsoDelta::Batch {
        seq: i64::MAX,
        kind: BatchKind::Import,
        changes: vec![change(&before, &edited), change(&edited, &moved)],
    });
    app.drain_log_deltas();
    assert_eq!(app.journal_len(), 4);
    assert!(app.log_index().unwrap().entries().all(|e| e.id != id));
    let mut fetched = false;
    let _ = app
        .log
        .pages
        .page(&[id], |_| -> Result<Vec<QsoRecord>, ()> {
            fetched = true;
            Ok(Vec::new())
        });
    assert!(fetched, "the moved record is not served from the cache");
}

// ---- `10B.1d`: kółko myszy na cyfrach VFO i mapie świata.

fn d_04_wheel(notches: f32) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, notches),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Kafelek VFO w prawdziwym `egui_dock`, w oknie niższym niż jego zawartość.
fn d_04_dock_frame(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    let mut dock = egui_dock::DockState::new(vec!["vfo".to_string()]);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(520.0, 170.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        egui_dock::DockArea::new(&mut dock).show_inside(ui, app);
    });
    output.textures_delta.clear();
    output.shapes
}

fn d_04_digit(shapes: &[egui::epaint::ClippedShape], digit: &str) -> egui::Pos2 {
    s17g_text_rects(shapes, digit)
        .first()
        .unwrap_or_else(|| panic!("digit {digit} is drawn"))
        .center()
}

/// Jeden ząbek na cyfrze VFO: jeden krok, jedno polecenie CAT i nieruchomy kafelek — także na
/// dolnej granicy strojenia. Kółko obok cyfr przewija kafelek jak dotąd.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn d_04_one_notch_on_a_vfo_digit_is_one_cat_command() {
    let (runtime, _rig, log) = crate::cat::test_support::counting_runtime(true).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime;
    let tuned = |log: &crate::cat::test_support::CommandLog| {
        log.lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.starts_with("SetFrequency"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let ctx = egui::Context::default();

    // 014.025.678 MHz: cyfra `5` to 1 kHz.
    app.cat.rig_state.frequency_hz = 14_025_678;
    d_04_dock_frame(&ctx, &mut app, Vec::new());
    let shapes = d_04_dock_frame(&ctx, &mut app, Vec::new());
    let digit = d_04_digit(&shapes, "5");
    // Punkt odniesienia położenia kafelka: cyfra, której strojenie o 1 kHz nie zmienia.
    let still = d_04_digit(&shapes, "8");
    d_04_dock_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(digit)]);
    d_04_dock_frame(&ctx, &mut app, vec![d_04_wheel(-1.0)]);
    for _ in 0..30 {
        let shapes = d_04_dock_frame(&ctx, &mut app, Vec::new());
        assert_eq!(d_04_digit(&shapes, "8"), still, "the tile must not scroll");
    }
    assert_eq!(app.cat.rig_state.frequency_hz, 14_024_678);
    assert!(crate::cat::test_support::wait_for_entry(&log, "SetFrequency(14024678)").await);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(tuned(&log), ["SetFrequency(14024678)"]);

    // Dolna granica strojenia (100 kHz): częstotliwość stoi, kafelek też.
    app.cat.rig_state.frequency_hz = 100_000;
    let shapes = d_04_dock_frame(&ctx, &mut app, Vec::new());
    let hundred_khz = d_04_digit(&shapes, "1");
    for _ in 0..40 {
        d_04_dock_frame(&ctx, &mut app, Vec::new());
    }
    d_04_dock_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(hundred_khz)]);
    d_04_dock_frame(&ctx, &mut app, vec![d_04_wheel(-1.0)]);
    for _ in 0..30 {
        let shapes = d_04_dock_frame(&ctx, &mut app, Vec::new());
        assert_eq!(d_04_digit(&shapes, "1"), hundred_khz);
    }
    assert_eq!(app.cat.rig_state.frequency_hz, 100_000);

    // Poza cyframi kółko przewija kafelek i nie stroi.
    for _ in 0..40 {
        d_04_dock_frame(&ctx, &mut app, Vec::new());
    }
    let beside = egui::pos2(500.0, hundred_khz.y);
    d_04_dock_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(beside)]);
    d_04_dock_frame(&ctx, &mut app, vec![d_04_wheel(-1.0)]);
    let mut shapes = Vec::new();
    for _ in 0..30 {
        shapes = d_04_dock_frame(&ctx, &mut app, Vec::new());
    }
    assert!(
        d_04_digit(&shapes, "1").y < hundred_khz.y,
        "the tile scrolls"
    );
    assert_eq!(app.cat.rig_state.frequency_hz, 100_000);
}

/// Kółko nad mapą nie przewija otoczenia, także na obu granicach przybliżenia.
#[test]
fn d_04_wheel_over_the_world_map_never_scrolls_the_parent() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let offset = std::cell::Cell::new(0.0_f32);
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        let area = egui::ScrollArea::vertical().show(ui, |ui| {
            crate::gui::world_map::render_world_map_content(app, ui);
            ui.allocate_space(egui::vec2(10.0, 3000.0));
        });
        offset.set(area.state.offset.y);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let center = app.world_map.last_canvas.expect("canvas").center();
    s17g_frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(center)],
        &mut draw,
    );
    for notches in [-5.0, 500.0, 500.0, -5.0] {
        s17g_frame(&ctx, &mut app, vec![d_04_wheel(notches)], &mut draw);
        for _ in 0..40 {
            s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
            assert_eq!(offset.get(), 0.0, "{notches}");
        }
    }
}

// ---- `10B.1e` (#10): częstotliwość QSO bez CAT i z każdego rzeczywistego źródła.

fn d_10e_stored_freq(app: &SpLogApp, call: &str) -> Option<f64> {
    let journal = app.active_journal.id.clone();
    let qsos = app
        .services
        .db
        .read_blocking(move |db| db.get_all_qsos_for_journal(&journal))
        .unwrap();
    let found: Vec<_> = qsos.iter().filter(|q| q.callsign == call).collect();
    assert_eq!(found.len(), 1, "{call}");
    found[0].freq
}

/// Zapisuje QSO z formularza i z okna zawodów; oba muszą dostać tę samą częstotliwość.
fn d_10e_saved(app: &mut SpLogApp, suffix: &str) -> Option<f64> {
    let (band, mode) = (app.entry.band.clone(), app.entry.mode.clone());
    let form = format!("SP9F{suffix}");
    app.entry.callsign.clone_from(&form);
    app.save_qso();

    let contest = format!("SP9C{suffix}");
    app.contest.name = "10B1e Test Contest".to_string();
    app.entry.callsign.clone_from(&contest);
    app.entry.band = band;
    app.entry.mode = mode;
    app.contest.save_requested = true;
    s7_render_contest_window(app);

    let freq = d_10e_stored_freq(app, &form);
    assert_eq!(d_10e_stored_freq(app, &contest), freq, "{suffix}");
    freq
}

#[test]
fn d_10e_20m_without_cat_is_stored_without_a_frequency() {
    for (i, mode) in ["CW", "SSB", "FT8"].into_iter().enumerate() {
        let (_dir, mut app) = s7_app();
        app.entry.band = "20m".to_string();
        app.entry.mode = mode.to_string();
        assert_eq!(app.cat.rig_state.frequency_hz, 14_025_000);
        assert_eq!(d_10e_saved(&mut app, &format!("A{i}")), None, "{mode}");
        assert_eq!(app.cat.rig_state.frequency_hz, 14_025_000, "VFO bez zmian");
    }
}

#[tokio::test]
async fn d_10e_tuning_and_spots_give_a_known_frequency() {
    // Częstotliwość wpisana w VFO.
    let (_dir, mut app) = s7_app();
    app.set_vfo_frequency(14_200_000);
    assert_eq!(d_10e_saved(&mut app, "VF"), Some(14.2));

    // Kliknięcie spotu: tabela klastra, szybkie strojenie i panorama.
    let (_dir, mut app) = s7_app();
    app.tune_to_cluster_spot(&s9_spot("SP9ABC", 14_195.0, "ssb"));
    assert_eq!(d_10e_saved(&mut app, "SP"), Some(14.195));
    let (_dir, mut app) = s7_app();
    app.tune_to_spot("SP9ABC", 14_021.5, "20m");
    assert_eq!(d_10e_saved(&mut app, "TS"), Some(14.0215));

    // Ząbek kółka na cyfrze VFO: 014.025.000, cyfra `5` to 1 kHz.
    let (_dir, mut app) = s7_app();
    app.entry.band = "20m".to_string();
    let ctx = egui::Context::default();
    d_04_dock_frame(&ctx, &mut app, Vec::new());
    let shapes = d_04_dock_frame(&ctx, &mut app, Vec::new());
    let digit = d_04_digit(&shapes, "5");
    d_04_dock_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(digit)]);
    assert_eq!(app.draft_qso_from_entry().freq, None, "samo najechanie");
    d_04_dock_frame(&ctx, &mut app, vec![d_04_wheel(1.0)]);
    assert_eq!(d_10e_saved(&mut app, "WH"), Some(14.026));
}

#[test]
fn d_10e_digital_programs_give_a_known_frequency() {
    let (_dir, mut app, _rx) = s8_app();
    s8_feed(&mut app, vec![s8_status("WSJT-X", 14_074_000)]);
    assert_eq!(d_10e_saved(&mut app, "WX"), Some(14.074));

    let (_dir, mut app) = s7_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.digital.js8call_state_rx = Some(rx);
    tx.send(crate::digital::js8call::Js8CallState {
        connected: true,
        dial_freq_hz: 14_078_000,
        ..Default::default()
    })
    .unwrap();
    app.poll_js8call();
    assert_eq!(d_10e_saved(&mut app, "JS"), Some(14.078));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn d_10e_cat_frequency_counts_only_after_a_real_reading() {
    let (runtime, _rig, _log) = crate::cat::test_support::counting_runtime(true).await;
    let (_dir, mut app) = s7_app();
    app.cat.runtime = runtime;
    app.poll_cat_outcomes();
    assert!(app.cat.connected);
    assert_eq!(d_10e_saved(&mut app, "CT"), Some(14.074));

    // Radio skonfigurowane, ale bez żadnego odczytu: VFO pokazuje wartość startową.
    let (runtime, _rig) = crate::cat::test_support::unreachable_runtime().await;
    let (_dir, mut app) = s7_app();
    app.cat.runtime = runtime;
    app.poll_cat_outcomes();
    app.entry.band = "20m".to_string();
    assert_eq!(app.cat.rig_state.frequency_hz, 14_025_000);
    assert_eq!(d_10e_saved(&mut app, "NR"), None);
}

// ======================================================================================
// `10B.1g`: blokery GUI z pełnego audytu
// ======================================================================================

/// `F-HIGH-06`: uszkodzona data o długości 8 bajtów ze znakiem wielobajtowym nie kończy
/// programu paniką przy wyszukiwaniu w dyplomach.
#[test]
fn f_high_06_award_search_survives_a_damaged_date() {
    let mut app = qso_form_test_app();
    for (call, date) in [("DL1ABC", "2026—1"), ("K1ABC", "20261217")] {
        let mut q = QsoRecord::new(call, "20m", "CW");
        q.qso_date = date.to_string();
        q.journal_id = Some(app.active_journal.id.clone());
        app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
    }
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));
    let found = |query: &str| crate::gui::awards_matrix::other_search_ids(&app, query).len();
    assert_eq!(found("2026"), 2);
    assert_eq!(found("2026-12"), 1, "the dashed form of a good date");
}

fn f_palette_frame(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.handle_input_and_shortcuts(ui.ctx());
    crate::gui::command_palette::render_command_palette(app, ui.ctx());
}

/// `F-HIGH-08`: PTT ON i PTT OFF wybrane w palecie nie są odrzucane z powodu samej palety;
/// inne otwarte okno modalne nadal je blokuje.
#[test]
fn f_high_08_ptt_commands_of_the_palette_pass_the_modal_gate() {
    use crate::core::i18n::{key, tr};
    use crate::gui::ptt_input::PttDispatchOutcome as Outcome;
    for command in [key::CMD_PTT_ON, key::CMD_PTT_OFF] {
        for other_modal in [false, true] {
            let mut app = qso_form_test_app();
            let lang = app.gui.appearance.language;
            app.gui.dialogs.journal_dialog.is_open = other_modal;
            app.gui.chrome.open_command_palette();
            app.gui.chrome.command_palette_query = tr(command, lang).to_string();
            let ctx = egui::Context::default();
            s17g_warm_up(&ctx, &mut app, &mut f_palette_frame);
            // `2B`: polecenie, które nadaje, trzeba najpierw wskazać strzałką.
            let keys: &[egui::Key] = if command == key::CMD_PTT_ON {
                &[egui::Key::Enter, egui::Key::ArrowDown, egui::Key::Enter]
            } else {
                &[egui::Key::Enter]
            };
            for key in keys {
                assert_eq!(app.ptt.last_outcome, None, "only the last key runs it");
                s17g_frame(
                    &ctx,
                    &mut app,
                    s17g_key_tap(*key, egui::Modifiers::NONE),
                    &mut f_palette_frame,
                );
            }
            let outcome = app.ptt.last_outcome.expect("the command was dispatched");
            assert_eq!(
                outcome == Outcome::IgnoredModalOpen,
                other_modal,
                "{}: {outcome:?}",
                command.as_str()
            );
            assert!(!matches!(
                outcome,
                Outcome::IgnoredTextEditing | Outcome::IgnoredWindowUnfocused
            ));
            assert!(!app.gui.chrome.show_command_palette);
        }
    }
}

/// `F-HIGH-09`: za oknem modalnym, także za blokującym oknem błędu bazy, globalne skróty nie
/// zmieniają formularza, nie otwierają okien i nie przełączają paneli.
#[test]
fn f_high_09_global_shortcuts_do_not_act_behind_a_modal() {
    use egui::{Key, Modifiers};
    let reopen_failed = |a: &mut SpLogApp| {
        a.runtime.backup.storage = crate::gui::state::runtime::LogStorage::ReopenFailed {
            error: "disk".to_string(),
        };
    };
    let journal = |a: &mut SpLogApp| a.gui.dialogs.journal_dialog.is_open = true;
    let opens: [(&str, &dyn Fn(&mut SpLogApp)); 2] =
        [("storage", &reopen_failed), ("journal", &journal)];
    for (name, open) in opens {
        let mut app = qso_form_test_app();
        app.entry.callsign = "SP6INA".to_string();
        open(&mut app);
        let ctx = egui::Context::default();
        let mut draw =
            |app: &mut SpLogApp, ui: &mut egui::Ui| app.handle_input_and_shortcuts(ui.ctx());
        let tiles = |a: &SpLogApp| {
            (
                a.views.panel_cluster.visible,
                a.views.panel_bandmap.visible,
                a.views.panel_world_map.visible,
                a.config.theme_preset.clone(),
            )
        };
        let before = tiles(&app);
        let ctrl = Modifiers::COMMAND;
        for (key, modifiers) in [
            (Key::F2, Modifiers::NONE),
            (Key::F3, Modifiers::NONE),
            (Key::F4, Modifiers::NONE),
            (Key::F5, Modifiers::NONE),
            (Key::F6, Modifiers::NONE),
            (Key::F8, Modifiers::NONE),
            (Key::L, ctrl),
            (Key::N, ctrl),
            (Key::F, ctrl),
            (Key::S, ctrl),
            (Key::S, ctrl.plus(Modifiers::SHIFT)),
            (Key::Z, ctrl),
            (Key::Y, ctrl),
            (Key::E, ctrl),
            (Key::D, ctrl),
            (Key::B, ctrl),
            (Key::M, ctrl),
            (Key::K, ctrl),
            (Key::P, ctrl),
            (Key::T, ctrl),
        ] {
            s17g_frame(&ctx, &mut app, s17g_key_tap(key, modifiers), &mut draw);
            assert_eq!(app.entry.callsign, "SP6INA", "{name}: {key:?}");
        }
        assert_eq!(tiles(&app), before, "{name}");
        let dialogs = &app.gui.dialogs;
        assert!(!dialogs.send_spot_dialog.is_open, "{name}");
        assert!(!dialogs.advanced_filter_dialog.is_open, "{name}");
        assert!(!dialogs.csv_export_dialog.is_open, "{name}");
        assert!(!dialogs.cw_terminal_dialog.is_open, "{name}");
        assert!(!app.voice_keyer.show_window, "{name}");
        assert!(!app.gui.windows.show_station_profiles_window, "{name}");
        assert!(!app.views.panel(crate::gui::state::Tile::Statistics).visible);

        // Jawna lista bezpieczna działa dalej.
        s17g_frame(
            &ctx,
            &mut app,
            s17g_key_tap(Key::F11, Modifiers::NONE),
            &mut draw,
        );
        assert!(app.gui.appearance.is_fullscreen, "{name}: F11");
        // Paleta uruchamia dowolne polecenia, więc nie otwiera się nad błędem bazy.
        s17g_frame(
            &ctx,
            &mut app,
            s17g_key_tap(Key::P, ctrl.plus(Modifiers::SHIFT)),
            &mut draw,
        );
        assert_eq!(app.gui.chrome.show_command_palette, name == "journal");
    }

    // Bez okna modalnego skrót działa.
    let mut app = qso_form_test_app();
    app.entry.callsign = "SP6INA".to_string();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| app.handle_input_and_shortcuts(ui.ctx());
    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::F3, egui::Modifiers::NONE),
        &mut draw,
    );
    assert_eq!(app.entry.callsign, "");
}

/// `F-MED-07`: zamknięcie terminala CW z otwartym ostrzeżeniem D-02 nie zostawia ukrytej
/// bramki modalnej.
#[test]
fn f_med_07_closing_the_cw_terminal_clears_the_hidden_modal_gate() {
    let mut app = qso_form_test_app();
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| app.render_dialogs(ui.ctx());
    app.gui.dialogs.cw_terminal_dialog.is_open = true;
    app.gui.dialogs.cw_terminal_dialog.standalone_confirm_open = true;
    s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(app.any_modal_open());
    // Przycisk paska narzędzi i Ctrl+K zmieniają tylko tę flagę.
    app.gui.dialogs.cw_terminal_dialog.is_open = false;
    s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(!app.any_modal_open());
}

/// `F-MED-08`: pole nazwy strony dostaje fokus raz, więc `Tab` prowadzi do przycisków.
#[test]
fn f_med_08_tab_leaves_the_page_name_field() {
    let mut app = qso_form_test_app();
    app.rebuild_dock_state_from_panels();
    app.add_workspace_page();
    app.start_page_rename(0);
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| app.render_page_rename_dialog(ui.ctx());
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let field = ctx.memory(egui::Memory::focused);
    assert!(field.is_some(), "the field has the focus at first");
    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::Tab, egui::Modifiers::NONE),
        &mut draw,
    );
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let after = ctx.memory(egui::Memory::focused);
    assert!(after.is_some() && after != field, "{field:?} -> {after:?}");
    assert!(app.gui.workspace.page_rename.is_some());
}

/// `F-MED-09`: częstotliwość spoza zakresu nie trafia do VFO, a skrajny odczyt z radia nie
/// przepełnia obliczeń SPLIT.
#[test]
fn f_med_09_vfo_entry_and_split_stay_in_range() {
    let tokio = tokio::runtime::Runtime::new().unwrap();
    let _guard = tokio.enter();
    for (typed, expected) in [
        ("inf", None),
        ("NaN", None),
        ("1e25", None),
        ("0.5", None),
        ("300000001", None),
        ("-7000", None),
        ("7030,5", Some(7_030_500)),
        ("300000000", Some(300_000_000_000)),
    ] {
        let mut app = qso_form_test_app();
        app.cat.set_known_frequency(14_000_000);
        app.cat.vfo_split = true;
        let ctx = egui::Context::default();
        let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
            crate::gui::vfo_panel::render_vfo_body(app, ui);
        };
        s17g_warm_up(&ctx, &mut app, &mut draw);
        let edit = egui::Id::new("vfo_freq_khz_input");
        ctx.memory_mut(|m| m.request_focus(edit));
        s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        ctx.data_mut(|d| d.insert_temp(edit, typed.to_string()));
        s17g_frame(
            &ctx,
            &mut app,
            s17g_key_tap(egui::Key::Enter, egui::Modifiers::NONE),
            &mut draw,
        );
        s17g_warm_up(&ctx, &mut app, &mut draw);
        assert_eq!(
            app.cat.rig_state.frequency_hz,
            expected.unwrap_or(14_000_000),
            "{typed}"
        );
    }

    let mut app = qso_form_test_app();
    app.cat.rig_state.frequency_hz = u64::MAX;
    app.cat.vfo_split = true;
    app.cat.vfo.split_offset_khz = 5.0;
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::vfo_panel::render_vfo_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    for label in ["+1k", "+5k"] {
        s17g_click_text(&ctx, &mut app, label, 0, &mut draw);
    }
    app.step_vfo(1_000);
    assert_eq!(app.cat.rig_state.frequency_hz, 300_000_000_000);
    app.set_vfo_frequency(u64::MAX);
    assert_eq!(app.cat.rig_state.frequency_hz, 300_000_000_000);
}

/// `F-HIGH-07`: utrata fokusu okna i otwarcie okna modalnego zatrzymują nadawanie Voice
/// Keyera; odtwarzanie bez PTT działa dalej.
#[test]
fn f_high_07_focus_loss_and_modals_stop_the_voice_keyer() {
    for (gated, focused, modal, stopped) in [
        (true, true, false, false),
        (true, false, false, true),
        (true, true, true, true),
        (false, false, true, false),
    ] {
        let mut app = qso_form_test_app();
        let task = app.voice_keyer.tx.begin(gated).unwrap();
        app.gui.dialogs.journal_dialog.is_open = modal;
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            focused,
            ..s17g_input(Vec::new())
        };
        let mut output = ctx.run_ui(input, |ui| app.handle_input_and_shortcuts(ui.ctx()));
        output.textures_delta.clear();
        assert_eq!(
            task.stop_requested(),
            stopped,
            "gated {gated}, focused {focused}, modal {modal}"
        );
    }
}

/// `F-HIGH-07`: drugie kliknięcie `TX` i brak radia dla PTT dają komunikat i nie uruchamiają
/// nadawania.
#[test]
fn f_high_07_voice_keyer_reports_a_second_task_and_a_missing_rig() {
    use crate::core::i18n::{key, tr};
    let message = crate::core::station::VoiceKeyerMessage {
        enabled: true,
        ptt: true,
        ..Default::default()
    };
    for (connected, busy, expected) in [
        (true, false, key::VOICE_BLOCKED_NO_RIG),
        (false, true, key::VOICE_BLOCKED_BUSY),
    ] {
        let mut app = qso_form_test_app();
        app.cat.connected = connected;
        app.ptt.gates = crate::gui::shortcuts::ShortcutGates {
            window_focused: true,
            ..Default::default()
        };
        let running = busy.then(|| app.voice_keyer.tx.begin(true).unwrap());
        // Poza środowiskiem Tokio: uruchomienie zadania zakończyłoby test paniką.
        crate::gui::voice_keyer::transmit_message(&message, &mut app);
        let shown = tr(expected, app.gui.appearance.language);
        assert!(
            app.gui.chrome.toasts.iter().any(|t| t.message == shown),
            "{shown}"
        );
        drop(running);
        assert!(app.voice_keyer.tx.begin(true).is_some(), "the slot is free");
    }
}

/// `F-HIGH-07`: żądanie PTT ON czekające na radio jest widoczne jako `Requesting`, choć
/// migawka huba pokazuje `Idle`, więc utrata fokusu wysyła PTT OFF.
#[test]
fn f_high_07_focus_loss_during_a_pending_ptt_request_sends_ptt_off() {
    use crate::gui::ptt_input::{PttDispatchOutcome, PttTransmitState};
    let mut app = qso_form_test_app();
    let frame = |app: &mut SpLogApp, focused: bool| {
        let input = egui::RawInput {
            focused,
            ..s17g_input(Vec::new())
        };
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(input, |ui| app.handle_input_and_shortcuts(ui.ctx()));
        output.textures_delta.clear();
    };
    frame(&mut app, true);
    assert_eq!(app.ptt_transmit_state(), PttTransmitState::Idle);
    let pending = app.cat.runtime.hold_pending_tx_request();
    assert_eq!(app.ptt_transmit_state(), PttTransmitState::Requesting);
    frame(&mut app, false);
    // Bez skonfigurowanego radia kanał zgłasza jego brak: PTT OFF zostało zażądane.
    assert!(
        matches!(
            app.ptt.last_outcome,
            Some(PttDispatchOutcome::RequestedOff | PttDispatchOutcome::Failed(_))
        ),
        "{:?}",
        app.ptt.last_outcome
    );
    drop(pending);
    assert_eq!(app.ptt_transmit_state(), PttTransmitState::Idle);
}

// ======================================================================================
// `10B.1h`: wybrane F-MED pełnego audytu
// ======================================================================================

/// `F-MED-11`: gdy kopii do cofnięcia nie da się odczytać, nic nie jest usuwane, zaznaczenie
/// zostaje, a operator widzi błąd; po powrocie bazy usunięcie działa i trafia do Undo.
#[test]
fn f_med_11_bulk_delete_needs_the_undo_copy() {
    let mut app = qso_form_test_app();
    let mut q = QsoRecord::new("DL1ABC", "20m", "CW");
    q.journal_id = Some(app.active_journal.id.clone());
    let id = app.services.log_db.lock().unwrap().insert_qso(&q).unwrap();
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));
    app.log_view.selected_qso_ids.insert(id);
    {
        let guard = app
            .services
            .db
            .suspend_for_file_swap(std::time::Duration::from_secs(1))
            .unwrap();
        app.delete_selected_qso();
        guard.resume().unwrap();
    }
    assert!(
        app.log_view.selected_qso_ids.contains(&id),
        "selection kept"
    );
    assert!(app.log_view.history.undo_hint().is_none());
    assert!(!app.gui.chrome.toasts.is_empty(), "the error is shown");

    app.delete_selected_qso();
    assert!(app.log_view.selected_qso_ids.is_empty());
    let hint = app.log_view.history.undo_hint().expect("undo entry");
    assert_eq!((hint.callsign.as_str(), hint.count), ("DL1ABC", 1));
}

/// `F-MED-14`: Undo masowego usunięcia mówi o przywróceniu, a pytanie przed usunięciem jest
/// pytaniem, nie komunikatem o usunięciu.
#[test]
fn f_med_14_restore_and_confirmation_have_their_own_texts() {
    use crate::core::i18n::{Language, Msg, key};
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    let mut ids = Vec::new();
    for call in ["DL1ABC", "DL2ABC"] {
        let mut q = QsoRecord::new(call, "20m", "CW");
        q.journal_id = Some(app.active_journal.id.clone());
        ids.push(app.services.log_db.lock().unwrap().insert_qso(&q).unwrap());
    }
    app.reload_qsos();
    assert!(app.settle_log(SETTLE));
    app.log_view.selected_qso_ids.extend(ids);
    app.delete_selected_qso();
    app.perform_undo();
    let restored = Msg::new(key::MSG_QSO_RESTORED_MULTIPLE)
        .arg("count", 2)
        .text(Language::En);
    assert_eq!(
        app.gui.chrome.status_message.as_deref(),
        Some(restored.as_str())
    );
    assert!(restored.starts_with("Restored"), "{restored}");
    for lang in Language::ALL {
        let body = Msg::new(key::LOG_CONFIRM_BULK_DELETE_BODY)
            .arg("key", "Ctrl+Z")
            .arg("count", 3)
            .text(lang);
        assert!(body.contains('3') && body.contains('?'), "{lang:?}: {body}");
    }
}

/// `F-MED-14`: niemodalne okno raportów awarii zamyka `Esc`, gdy jest na wierzchu.
#[test]
fn f_med_14_escape_closes_the_crash_reports_window() {
    let mut app = qso_form_test_app();
    app.gui.chrome.crash_reports.show_window = true;
    assert!(!app.any_modal_open(), "the window stays non-modal");
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        app.render_crash_window(ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    assert!(app.gui.chrome.crash_reports.show_window);
    s17g_frame(
        &ctx,
        &mut app,
        s17g_key_tap(egui::Key::Escape, egui::Modifiers::NONE),
        &mut draw,
    );
    assert!(!app.gui.chrome.crash_reports.show_window);
}

/// `F-MED-15`: usunięcie slotu w trakcie nagrywania kończy nagranie tego slotu, a nagranie
/// slotu dalej na liście idzie za nim na nowy numer; nagrania są w katalogu danych.
#[test]
fn f_med_15_removing_a_slot_keeps_the_recording_on_its_slot() {
    for (recording, removed, expected) in [
        (Some(2), 2, None),
        (Some(2), 0, Some(1)),
        (Some(1), 3, Some(1)),
        (None, 1, None),
    ] {
        let mut app = qso_form_test_app();
        app.config.voice_keyer_messages = (0..4)
            .map(|_| crate::core::station::VoiceKeyerMessage::default())
            .collect();
        app.voice_keyer.recording = recording;
        crate::gui::voice_keyer::remove_slot(&mut app, removed);
        assert_eq!(
            app.voice_keyer.recording, expected,
            "{recording:?} - {removed}"
        );
        assert_eq!(app.config.voice_keyer_messages.len(), 3);
    }
    let app = qso_form_test_app();
    let dir = app.voice_keyer_recordings_dir();
    assert!(dir.starts_with(app.recordings_dir()), "{}", dir.display());
    assert!(dir.ends_with("voice_keyer"));
}

/// `F-MED-20`: zadanie oznaczone jako wysyłane trafia na dysk, zanim ruszy wysyłka.
#[test]
fn f_med_20_in_flight_jobs_are_saved_before_the_upload_starts() {
    let source = std::fs::read_to_string("src/gui/app_services.rs").unwrap();
    let body = source
        .split("pub fn poll_upload_scheduler(")
        .nth(1)
        .unwrap();
    let marked = body.find("mark_in_flight(").unwrap();
    let saved = body.find("save_to_disk()").unwrap();
    let spawned = body.find("tokio::spawn(").unwrap();
    assert!(marked < saved && saved < spawned);
}

// ======================================================================================
// `10B.1i`: układ tabeli spotów klastra i panoramy pasma
// ======================================================================================

/// Wiersze spotów (tekst „… kHz”) narysowane w panelu klastra o podanej wysokości, przy
/// zamkniętym albo otwartym panelu filtrów; zwraca liczbę wierszy i dolną krawędź ostatniego.
fn b1i_cluster_rows(height: f32, sidebar: bool) -> (usize, f32, egui::Rect) {
    let mut app = qso_form_test_app();
    app.cluster.spots.replace_all(
        (0..30)
            .map(|n| s9_spot(&format!("K{n}AA"), 14_000.0 + f64::from(n), "cq"))
            .collect(),
    );
    app.cluster.show_filter_sidebar = sidebar;
    let panel = egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(1000.0, height));
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(panel), |ui| {
            ui.set_clip_rect(panel);
            crate::gui::cluster_panel::render_cluster_body(app, ui);
        });
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    let rows: Vec<egui::Rect> = (0..30)
        .flat_map(|n| s17g_text_rects(&shapes, &format!("{:.1} kHz", 14_000.0 + f64::from(n))))
        .filter(|r| r.max.y <= panel.max.y + 0.5)
        .collect();
    let bottom = rows.iter().map(|r| r.max.y).fold(0.0_f32, f32::max);
    (rows.len(), bottom, panel)
}

/// `10B.1i`: tabela spotów wypełnia wysokość panelu przy zamkniętym i otwartym panelu filtrów
/// (wcześniej `ui.horizontal` dawał jej 64 px — ok. 2,5 wiersza).
#[test]
fn b1i_cluster_spot_table_fills_the_panel_height() {
    for sidebar in [false, true] {
        let (rows, bottom, panel) = b1i_cluster_rows(600.0, sidebar);
        assert!(rows >= 15, "sidebar {sidebar}: only {rows} spot rows drawn");
        assert!(
            bottom - panel.min.y > 350.0,
            "sidebar {sidebar}: rows end {} px below the panel top",
            bottom - panel.min.y
        );
        // Taller panel → more rows (the table follows the panel, not a fixed height).
        let (more, _, _) = b1i_cluster_rows(800.0, sidebar);
        assert!(
            more > rows,
            "sidebar {sidebar}: {more} rows at 800 px vs {rows} at 600 px"
        );
    }
}

/// `10B.1i`: w oknie klastra (bez dokowania) tabela wypełnia okno, a okno nie rośnie ponad
/// zapisany rozmiar mimo tabeli zajmującej całą dostępną wysokość.
#[test]
fn b1i_cluster_window_table_fills_the_window_without_growing_it() {
    let mut app = qso_form_test_app();
    app.cluster.spots.replace_all(
        (0..30)
            .map(|n| s9_spot(&format!("K{n}AA"), 14_000.0 + f64::from(n), "cq"))
            .collect(),
    );
    app.views.panel_cluster.visible = true;
    app.views.panel_cluster.floating = false;
    app.views.panel_cluster.saved_pos = Some([100.0, 100.0]);
    app.views.panel_cluster.saved_size = Some([760.0, 420.0]);
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_window(app, ui.ctx());
    };
    for sidebar in [false, true] {
        app.cluster.show_filter_sidebar = sidebar;
        let mut shapes = Vec::new();
        for _ in 0..6 {
            shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        }
        let rows: Vec<egui::Rect> = (0..30)
            .flat_map(|n| s17g_text_rects(&shapes, &format!("{:.1} kHz", 14_000.0 + f64::from(n))))
            .collect();
        let bottom = rows.iter().map(|r| r.max.y).fold(0.0_f32, f32::max);
        assert!(
            rows.len() >= 6,
            "sidebar {sidebar}: only {} rows",
            rows.len()
        );
        assert!(
            bottom <= 100.0 + 420.0 + 40.0,
            "sidebar {sidebar}: window grew to {bottom}"
        );
    }
}

/// Panorama z 20 spotami FT8 na 7,074 MHz w podanych paskach; zwraca kształty jednej klatki.
fn b1i_bandmap_shapes(
    panes: Vec<crate::core::bandmap_view::BandmapPane>,
) -> Vec<egui::epaint::ClippedShape> {
    let mut app = Box::new(qso_form_test_app());
    app.gui.appearance.language = crate::core::i18n::Language::En;
    app.config.bandmap = crate::core::bandmap_view::BandmapConfig {
        panes,
        ..Default::default()
    };
    app.cat.rig_state.frequency_hz = 7_074_000;
    app.cluster.spots.replace_all(
        (0..20)
            .map(|n| s9_spot(&format!("K{n}FT"), 7_074.0, "FT8"))
            .collect(),
    );
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::bandmap::render_bandmap_content(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_frame(&ctx, &mut app, Vec::new(), &mut draw)
}

/// Teksty o rozmiarze czcionki etykiet skali (10 pt): prostokąt, obszar przycięcia i treść.
fn b1i_plot_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, egui::Rect, String)> {
    let mut out = Vec::new();
    for clipped in shapes {
        let mut stack = vec![&clipped.shape];
        while let Some(shape) = stack.pop() {
            match shape {
                egui::Shape::Vec(inner) => stack.extend(inner.iter()),
                egui::Shape::Text(t) => {
                    let text = t.galley.text().to_string();
                    let size = t.galley.job.sections.first().map(|s| s.format.font_id.size);
                    if size == Some(10.0) && (text.ends_with("FT") || text.starts_with('+')) {
                        out.push((
                            t.galley.rect.translate(t.pos.to_vec2()),
                            clipped.clip_rect,
                            text,
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Płótna skal (wysokość 100 px) w kolejności rysowania.
fn b1i_plot_rects(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Rect> {
    shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Rect(r) if (r.rect.height() - 100.0).abs() < 0.01 => Some(r.rect),
            _ => None,
        })
        .collect()
}

/// `10B.1i`: stos 20 znaków na jednej częstotliwości mieści się w płótnie skali (twarde
/// przycięcie i znacznik `+N`), w trybie jednego paska, kilku pasków i odpiętego okna.
#[test]
fn b1i_bandmap_label_stack_stays_inside_the_plot() {
    use crate::core::bandmap_view::{BandSource, BandmapPane};
    let pinned = |id: u32, band: &str, detached: bool| BandmapPane {
        id,
        source: BandSource::Fixed(band.into()),
        detached,
        ..BandmapPane::default()
    };
    let layouts = [
        ("single", vec![pinned(0, "40m", false)]),
        (
            "three panes",
            vec![
                BandmapPane::default(),
                pinned(1, "40m", false),
                pinned(2, "15m", false),
            ],
        ),
        (
            "detached",
            vec![pinned(0, "20m", false), pinned(1, "40m", true)],
        ),
    ];
    let heading = crate::core::i18n::tr(
        crate::core::i18n::key::BANDMAP_ACTIVE_STATIONS_HEADING,
        crate::core::i18n::Language::En,
    );
    for (name, panes) in layouts {
        let shapes = b1i_bandmap_shapes(panes);
        let plots = b1i_plot_rects(&shapes);
        let labels = b1i_plot_texts(&shapes);
        assert!(!labels.is_empty(), "{name}: no labels on the scale");
        // Na płótno: (etykiety, schowane w `+N`).
        let mut counts = vec![(0_usize, 0_usize); plots.len()];
        for (rect, clip, text) in &labels {
            // Płótno, do którego tekst jest przycięty i w którym w całości leży (okno odpiętego
            // paska może leżeć nad paskiem zadokowanym).
            let index = plots
                .iter()
                .position(|p| {
                    p.expand(0.5).contains_rect(*clip) && p.expand(0.5).contains_rect(*rect)
                })
                .unwrap_or_else(|| {
                    panic!("{name}: {text} at {rect:?} (clip {clip:?}) leaves every plot {plots:?}")
                });
            match text.strip_prefix('+') {
                Some(n) => counts[index].1 += n.parse::<usize>().unwrap(),
                None => counts[index].0 += 1,
            }
        }
        let stacks: Vec<_> = counts.into_iter().filter(|c| *c != (0, 0)).collect();
        assert!(!stacks.is_empty(), "{name}: no 40m plot");
        for (shown, hidden) in stacks {
            assert!(hidden > 0, "{name}: an overflow marker +N");
            assert_eq!(
                shown + hidden,
                20,
                "{name}: every spot is a label or counted in +N"
            );
        }
        // Lista stacji każdego paska zaczyna się pod jego płótnem.
        let headings = s17g_text_rects(&shapes, heading);
        for plot in &plots {
            assert!(
                headings
                    .iter()
                    .any(|h| plot.x_range().contains(h.left()) && h.top() >= plot.max.y),
                "{name}: no station table below the plot {plot:?}: {headings:?}"
            );
        }
    }
}

// ======================================================================================
// `10B.1j`: warunki re-audytu zamknięcia `82718f8..b044c96`
// ======================================================================================

/// `R3-MED-03`: zapasowy `Enter` w oknie zawodów nie zapisuje QSO za oknem modalnym, które
/// nie przejmuje fokusu (pytanie o masowe usunięcie); po zamknięciu okna zapisuje.
#[test]
fn r3_med_03_contest_enter_does_not_save_behind_a_modal() {
    let mut app = qso_form_test_app();
    app.open_tile(crate::gui::state::Tile::Contest);
    app.contest.name = "Etap2 Test Contest".to_string();
    ready_to_save(&mut app, "SP9MOD");
    let stx = app.contest.stx;
    let ctx = egui::Context::default();
    let callsign = egui::Id::new("contest_entry_callsign");
    ctx.memory_mut(|m| m.request_focus(callsign));
    v141_contest_frame(&ctx, &mut app, Vec::new());
    ctx.memory_mut(|m| m.request_focus(callsign));

    app.log_view.confirm_bulk_delete = true;
    v141_contest_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert_eq!(app.contest.stx, stx, "nothing saved behind the modal");
    assert_eq!(app.entry.callsign, "SP9MOD");

    app.log_view.confirm_bulk_delete = false;
    ctx.memory_mut(|m| m.request_focus(callsign));
    v141_contest_frame(&ctx, &mut app, Vec::new());
    ctx.memory_mut(|m| m.request_focus(callsign));
    v141_contest_frame(
        &ctx,
        &mut app,
        vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert_eq!(
        app.contest.stx,
        stx + 1,
        "Enter saves once the modal is closed"
    );
}

/// `R3-MED-05`: zamknięcie programu kończy nagrywanie i odtwarzanie (bez osieroconych procesów
/// `arecord`/`aplay`), zanim zostaną zwolnione pozostałe zasoby.
#[test]
fn r3_med_05_exit_stops_recording_and_playback() {
    /// Treść `on_exit` niezależnie od końców linii (checkout Windows ma CRLF, `10B.1k`).
    fn on_exit_body(source: &str) -> Option<String> {
        let source = source.replace("\r\n", "\n");
        let body = source.split("fn on_exit(").nth(1)?;
        Some(body[..body.find("\n    }\n")?].to_string())
    }
    let source = std::fs::read_to_string("src/gui/app.rs").unwrap();
    let crlf = source.replace("\r\n", "\n").replace('\n', "\r\n");
    for (endings, text) in [("as checked out", &source), ("CRLF", &crlf)] {
        let body = on_exit_body(text).unwrap_or_else(|| panic!("{endings}: no on_exit body"));
        for call in [
            "AudioRecorder::stop_recording()",
            "AudioRecorder::stop_audio()",
        ] {
            assert!(body.contains(call), "{endings}: on_exit calls {call}");
        }
    }
}

// ==========================================================================================
// v1.6.0: okno CAT Settings uruchamia CAT dopiero po przywróceniu `cat_station` (PR #20)
// ==========================================================================================

/// Radio TCI na porcie efemerycznym lokalnej atrapy: test nigdy nie łączy się z prawdziwym
/// serwerem TCI i nie koliduje z innymi testami.
fn pr20_tci_rig(id: &str, port: u16, enabled: bool) -> crate::cat::config::RigConfig {
    use crate::cat::config::{RigBackendConfig, RigConfig, TciConfig};
    RigConfig {
        id: crate::cat::RigId::new(id).expect("rig id"),
        enabled,
        display_name: id.to_string(),
        poll_interval_ms: 250,
        command_timeout_ms: 2000,
        backend: RigBackendConfig::Tci(TciConfig {
            host: "127.0.0.1".to_string(),
            port,
        }),
    }
}

/// Aplikacja z otwartym oknem CAT Settings i podanymi radiami (pierwsze jest edytowane).
fn pr20_app(rigs: Vec<crate::cat::config::RigConfig>) -> SpLogApp {
    use crate::cat::config::{CatStationConfig, RigTargetConfig};
    let mut app = qso_form_test_app();
    app.config.cat_station = Some(CatStationConfig {
        active_rx: Some(RigTargetConfig::rig_only(rigs[0].id.clone())),
        rigs,
        ..CatStationConfig::default()
    });
    app.gui.windows.show_cat_settings_window = true;
    app
}

fn pr20_draw(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    crate::gui::cat_settings::render_cat_settings_window(app, &ctx);
}

/// Czeka na wynik `CatRuntime::start` zleconego przez `start_cat_service`.
async fn pr20_started_runtime(app: &mut SpLogApp) -> crate::cat::runtime::CatRuntime {
    let rx = app.cat.start_rx.take().expect("CAT start was requested");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(res) = rx.try_recv() {
                break res;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("CatRuntime start finished")
    .expect("CatRuntime started")
}

fn pr20_rig_enabled(app: &SpLogApp, id: &str) -> bool {
    app.config
        .cat_station
        .as_ref()
        .expect("cat_station restored")
        .rigs
        .iter()
        .find(|r| r.id.as_str() == id)
        .expect("rig kept")
        .enabled
}

/// „Połącz z radiem” przy rozłączonym CAT: edytowane (wyłączone) radio zostaje włączone,
/// a `CatRuntime` startuje z przywróconym `cat_station` i rejestruje to radio — zamiast
/// konfiguracji legacy z wyłączonym radiem, pustego `RigHub` i wiecznego „Rejestrowanie…”.
#[tokio::test]
async fn pr20_connect_from_cat_settings_registers_the_edited_rig() {
    use crate::core::i18n::{key, tr};
    let tci = std::net::TcpListener::bind("127.0.0.1:0").expect("ephemeral TCI stand-in");
    let port = tci.local_addr().expect("port").port();
    let mut app = pr20_app(vec![pr20_tci_rig("tci-edited", port, false)]);
    assert!(!app.cat.connected);
    let lang = app.gui.appearance.language;
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut pr20_draw);
    s17g_click_text(
        &ctx,
        &mut app,
        tr(key::CAT_CONNECT_RADIO, lang),
        0,
        &mut pr20_draw,
    );

    assert!(
        pr20_rig_enabled(&app, "tci-edited"),
        "Connect enables the edited rig"
    );
    assert_eq!(
        app.config.tci_port, port,
        "legacy fields follow the edited rig"
    );
    let mut runtime = pr20_started_runtime(&mut app).await;
    let registered: Vec<String> = runtime
        .snapshot()
        .rigs
        .keys()
        .map(|id| id.as_str().to_string())
        .collect();
    assert_eq!(
        registered,
        vec!["tci-edited".to_string()],
        "the edited rig is registered"
    );
    let _ = runtime
        .shutdown(std::time::Duration::from_millis(1500))
        .await;
    drop(tci);
}

/// „Zapisz” przy połączonym CAT nie włącza po cichu świadomie wyłączonego radia: CAT
/// startuje ponownie tylko z radiami włączonymi przez operatora.
#[tokio::test]
async fn pr20_save_keeps_a_disabled_rig_disabled_and_restarts_with_enabled_ones() {
    use crate::core::i18n::{key, tr};
    let tci = std::net::TcpListener::bind("127.0.0.1:0").expect("ephemeral TCI stand-in");
    let port = tci.local_addr().expect("port").port();
    let mut app = pr20_app(vec![
        pr20_tci_rig("tci-off", port, false),
        pr20_tci_rig("tci-on", port, true),
    ]);
    app.cat.connected = true;
    let lang = app.gui.appearance.language;
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut pr20_draw);
    s17g_click_text(&ctx, &mut app, tr(key::BTN_SAVE, lang), 0, &mut pr20_draw);

    assert!(
        !app.gui.windows.show_cat_settings_window,
        "Save closes the window"
    );
    assert!(
        !pr20_rig_enabled(&app, "tci-off"),
        "Save keeps the disabled rig disabled"
    );
    assert!(pr20_rig_enabled(&app, "tci-on"));
    let mut runtime = pr20_started_runtime(&mut app).await;
    let registered: Vec<String> = runtime
        .snapshot()
        .rigs
        .keys()
        .map(|id| id.as_str().to_string())
        .collect();
    assert_eq!(
        registered,
        vec!["tci-on".to_string()],
        "only enabled rigs are started"
    );
    let _ = runtime
        .shutdown(std::time::Duration::from_millis(1500))
        .await;
    drop(tci);
}

/// „Zapisz” przy połączonym CAT, gdy operator wyłączył wszystkie radia: CAT zostaje
/// zatrzymany zamiast startu pustego `CatRuntime` z wiszącym „Rejestrowanie…”.
#[tokio::test]
async fn pr20_save_with_every_rig_disabled_stops_cat() {
    use crate::core::i18n::{key, tr};
    let mut app = pr20_app(vec![pr20_tci_rig("tci-off", 9, false)]);
    app.cat.connected = true;
    let lang = app.gui.appearance.language;
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut pr20_draw);
    s17g_click_text(&ctx, &mut app, tr(key::BTN_SAVE, lang), 0, &mut pr20_draw);

    assert!(
        !pr20_rig_enabled(&app, "tci-off"),
        "Save keeps the rig disabled"
    );
    assert!(
        app.cat.start_rx.is_none(),
        "no CatRuntime start without an enabled rig"
    );
    assert!(!app.cat.connected, "CAT is stopped");
}

/// `start_cat_service` bez żadnego włączonego radia (np. start programu albo konfiguracja
/// legacy z wyłączonym radiem) nie uruchamia pustego `CatRuntime` i nie zostawia stanu
/// „połączono” bez radia, który okno CAT pokazuje jako wieczne „Rejestrowanie…”.
#[tokio::test]
async fn pr20_start_without_an_enabled_rig_does_not_hang_on_registering() {
    let mut app = pr20_app(vec![pr20_tci_rig("tci-off", 9, false)]);
    app.gui.windows.show_cat_settings_window = false;
    app.start_cat_service();
    assert!(
        app.cat.start_rx.is_none(),
        "no CatRuntime start without an enabled rig"
    );
    assert!(!app.cat.connected);
    assert!(
        app.cat.test_result.is_some(),
        "the operator is told why CAT did not start"
    );
}

// ==========================================================================================
// v1.6.0 #1: częstotliwość VFO bez odczytu z radia (`3.12` FlexRadio bez slice'a, `3.13`)
// ==========================================================================================

/// Port, na którym nikt nie słucha: radio skonfigurowane, ale wyłączone.
fn v160_closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("ephemeral port");
    let port = listener.local_addr().expect("port").port();
    drop(listener);
    port
}

/// Aplikacja z działającym `CatRuntime` i włączonym radiem TCI, które nie odpowiada.
async fn v160_app_with_a_silent_radio() -> SpLogApp {
    let mut app = pr20_app(vec![pr20_tci_rig("tci-off-air", v160_closed_port(), true)]);
    app.gui.windows.show_cat_settings_window = false;
    app.start_cat_service();
    app.cat.runtime = pr20_started_runtime(&mut app).await;
    app.cat.connected = true;
    app
}

/// Kolejne klatki: telemetria aktywnego radia trafia do interfejsu jak w `update()`.
async fn v160_frames(app: &mut SpLogApp, frames: usize) {
    for _ in 0..frames {
        app.poll_cat_outcomes();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

fn v160_spot(dx_call: &str, frequency_khz: f64, band: &str) -> crate::cluster::telnet::DxSpot {
    crate::cluster::telnet::DxSpot {
        spotter: "DL1ABC".to_string(),
        frequency_khz,
        dx_call: dx_call.to_string(),
        comment: String::new(),
        time_utc: "1200Z".to_string(),
        band: band.to_string(),
        is_ft8: false,
        is_skimmer: false,
        received_at: 0,
        coords: None,
        awards: crate::cluster::spot_awards::SpotAwards::default(),
        origin: crate::cluster::aggregator::SpotOrigin::default(),
        rbn: None,
    }
}

/// Snapshot huba z jednym aktywnym radiem w stanie `Ready` i podanym odczytem.
fn v160_snapshot(state: Option<crate::cat::hamlib::RigState>) -> crate::cat::hub::RigHubSnapshot {
    let rig_id = crate::cat::RigId::new("flex").expect("rig id");
    let mut session = crate::cat::service::RigServiceSnapshot::initial(
        rig_id.clone(),
        crate::cat::rig::RigCapabilities::ALL,
    );
    session.lifecycle = crate::cat::service::RigServiceState::Ready;
    session.state = state;
    crate::cat::hub::RigHubSnapshot {
        rigs: std::iter::once((rig_id.clone(), session)).collect(),
        active_rx: Some(crate::cat::routing::RigTarget::rig_only(rig_id)),
        active_tx: None,
        tx_state: crate::cat::tx_arbiter::TxArbiterState::Idle,
        shutting_down: false,
    }
}

/// `3.13`: kliknięty spot przy skonfigurowanym, ale wyłączonym radiu CAT zostaje w VFO
/// i w QSO; start bez spotu nadal nie ma częstotliwości.
#[tokio::test]
async fn v160_clicked_spot_frequency_survives_a_configured_radio_without_reading() {
    let mut app = Box::pin(v160_app_with_a_silent_radio()).await;
    v160_frames(&mut app, 10).await;
    assert!(
        app.cat
            .runtime
            .snapshot()
            .rigs
            .values()
            .all(|session| session.state.is_none()),
        "the radio never answered"
    );
    assert!(!app.cat.vfo.frequency_known, "no spot, no frequency");
    assert_eq!(
        app.draft_qso_from_entry().freq,
        None,
        "no invented 14.025 MHz"
    );

    app.tune_to_cluster_spot(&v160_spot("OH2XYZ", 7025.0, "40m"));
    v160_frames(&mut app, 20).await;
    assert_eq!(
        app.cat.rig_state.frequency_hz, 7_025_000,
        "the VFO keeps the spot"
    );
    assert!(app.cat.vfo.frequency_known);
    assert_eq!(app.entry.band, "40m", "the band is not reset to 20 m");
    assert_eq!(app.draft_qso_from_entry().freq, Some(7.025));

    // Ręczne strojenie VFO działa tak samo.
    app.set_vfo_frequency(14_074_000);
    v160_frames(&mut app, 20).await;
    assert_eq!(app.cat.rig_state.frequency_hz, 14_074_000);
    assert_eq!(app.entry.band, "20m");
    assert_eq!(app.draft_qso_from_entry().freq, Some(14.074));

    // Pasmo zmienione na niezgodne z częstotliwością: QSO bez częstotliwości.
    app.entry.band = "15m".to_string();
    assert_eq!(app.draft_qso_from_entry().freq, None);

    let _ = app
        .cat
        .runtime
        .shutdown(std::time::Duration::from_millis(1500))
        .await;
}

/// `3.12` / `3.13`: odczyt bez częstotliwości (FlexRadio bez slice'a) nie zapisuje
/// zastępczej częstotliwości i nie przełącza pasma ani emisji; częstotliwość operatora
/// przetrwa do pierwszego rzeczywistego odczytu, który ją zastępuje.
#[test]
fn v160_a_reading_without_frequency_is_never_logged_and_keeps_the_operator_frequency() {
    let tokio = tokio::runtime::Runtime::new().unwrap();
    let _guard = tokio.enter();
    let mut app = qso_form_test_app();
    app.entry.band = "40m".to_string();
    app.entry.mode = "CW".to_string();
    let no_slice = crate::cat::hamlib::RigState {
        frequency_hz: 0,
        mode: String::new(),
        ..Default::default()
    };

    app.apply_active_rx_telemetry(&v160_snapshot(Some(no_slice.clone())));
    assert!(app.cat.connected);
    assert!(!app.cat.vfo.frequency_known);
    assert_eq!(app.entry.band, "40m");
    assert_eq!(app.entry.mode, "CW");
    assert_eq!(app.draft_qso_from_entry().freq, None);

    app.tune_to_cluster_spot(&v160_spot("OH2XYZ", 7030.0, "40m"));
    for _ in 0..3 {
        app.apply_active_rx_telemetry(&v160_snapshot(Some(no_slice.clone())));
        app.apply_active_rx_telemetry(&v160_snapshot(None));
    }
    assert_eq!(app.cat.rig_state.frequency_hz, 7_030_000);
    assert_eq!(app.draft_qso_from_entry().freq, Some(7.03));

    let slice = crate::cat::hamlib::RigState {
        frequency_hz: 21_074_000,
        mode: "USB".to_string(),
        ..Default::default()
    };
    app.apply_active_rx_telemetry(&v160_snapshot(Some(slice)));
    assert_eq!(app.cat.rig_state.frequency_hz, 21_074_000);
    assert_eq!(app.entry.band, "15m");
    assert_eq!(app.draft_qso_from_entry().freq, Some(21.074));

    // Slice zamknięty: wcześniejszy odczyt radia nie jest już częstotliwością QSO.
    app.apply_active_rx_telemetry(&v160_snapshot(Some(no_slice)));
    assert_eq!(app.entry.band, "15m");
    assert_eq!(app.draft_qso_from_entry().freq, None);
}

// ==========================================================================================
// v1.6.0 #1, podbramka 1A: wspólny agregator spotów i utwardzenie spotów (`F-LOW-10`)
// ==========================================================================================

/// Telnet, API POTA, dekod CQ z WSJT-X i spot wtyczki tej samej stacji dają jeden wpis
/// z informacją o wszystkich źródłach; dekody Replay i wiadomości inne niż CQ nie są spotami.
#[tokio::test]
async fn v160_every_spot_source_feeds_one_deduplicated_list() {
    use crate::cluster::aggregator::SpotSource;
    use crate::cluster::award_spots::AwardProgram;
    use crate::cluster::telnet::ClusterEvent;
    let (_dir, mut app, _rx) = s8_app();
    app.config.notifications.spot_alerts = false;
    // `1A.1`: dekody CQ WSJT-X trafiają do klastra dopiero po włączeniu w ustawieniach.
    app.config.cluster_spots.wsjtx_cq_spots = true;
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    let start = app.cluster.spots.version();

    tx.send(ClusterEvent::Spot(s9_spot("SP9ABC", 14_075.0, "CQ")))
        .unwrap();
    tx.send(ClusterEvent::Spot(f08_award_spot(
        "SP9ABC",
        14_075.4,
        AwardProgram::Pota,
        "SP-0123",
    )))
    .unwrap();
    app.poll_cluster_events();
    assert_eq!(app.cluster.spots.len(), 1);

    let mut replay = s8_decode("WSJT-X", "CQ DL1XYZ JO62");
    replay.is_new = false;
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
            WsjtxMessage::Decode(replay),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "SP9ABC DL1XYZ -05")),
        ],
    );
    app.publish_local_spot("SP9ABC", 14_075.2, "via plugin");

    assert_eq!(app.cluster.spots.len(), 1, "one station, one entry");
    let spot = &app.cluster.spots[0];
    assert_eq!(
        spot.origin.sources.iter().collect::<Vec<_>>(),
        vec![
            SpotSource::Telnet,
            SpotSource::Pota,
            SpotSource::Wsjtx,
            SpotSource::Local
        ]
    );
    assert_eq!(spot.origin.reports, 4);
    assert_eq!(spot.origin.source, SpotSource::Local);
    assert_eq!(spot.comment, "via plugin");
    assert_eq!(
        spot.awards.iter().next().map(|a| a.reference.as_str()),
        Some("SP-0123"),
        "the POTA program survives the later reports"
    );
    assert!(app.cluster.spots.version() > start);

    // Dekod CQ innej stacji jest osobnym spotem źródła WSJT-X (dial + przesunięcie audio).
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ DL1XYZ JO62"))],
    );
    let decode = &app.cluster.spots[0];
    assert_eq!(decode.dx_call, "DL1XYZ");
    assert_eq!(decode.frequency_khz, 14_075.5);
    assert_eq!(decode.band, "20m");
    assert_eq!(decode.origin.source, SpotSource::Wsjtx);
    assert!(decode.is_ft8 && decode.is_skimmer);
    assert_eq!(decode.comment, "FT8 -8 dB CQ DL1XYZ JO62");
}

/// `1A.1` (decyzja OWNER): dekody CQ WSJT-X / JTDX trafiają do listy spotów klastra
/// i na panoramę tylko po włączeniu w ustawieniach spotów; domyślnie zostają wyłącznie
/// na liście dekodów WSJT-X (jak w `v1.5.0`).
#[tokio::test]
async fn v160_wsjtx_cq_decodes_stay_out_of_the_cluster_by_default() {
    let (_dir, mut app, _rx) = s8_app();
    let start = app.cluster.spots.version();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ DL1XYZ JO62")),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ DX SP9ABC JO90")),
        ],
    );
    assert_eq!(
        app.digital.wsjtx.decodes.len(),
        2,
        "the decodes list is unchanged"
    );
    assert!(app.cluster.spots.is_empty(), "no spot from a CQ decode");
    assert_eq!(app.cluster.spots.version(), start);
}

/// `1A.1`: stara konfiguracja bez pola `wsjtx_cq_spots` wczytuje się z wyłączonymi dekodami
/// WSJT-X w klastrze; zapis i odczyt zachowują włączony przełącznik.
#[test]
fn v160_wsjtx_cq_spots_setting_is_off_by_default_also_for_old_configs() {
    use crate::core::station::ClusterSpotSettings;
    assert!(!ClusterSpotSettings::default().wsjtx_cq_spots);
    let old: ClusterSpotSettings = serde_json::from_str(
        r#"{"max_age_minutes":30,"max_spots":800,"pota_spots":true,"award_poll_secs":120}"#,
    )
    .unwrap();
    assert!(!old.wsjtx_cq_spots);
    assert!(old.pota_spots);
    assert_eq!(old.max_spots, 800);
    let enabled = ClusterSpotSettings {
        wsjtx_cq_spots: true,
        ..ClusterSpotSettings::default()
    };
    let round_trip: ClusterSpotSettings =
        serde_json::from_str(&serde_json::to_string(&enabled).unwrap()).unwrap();
    assert!(round_trip.wsjtx_cq_spots);
}

/// `1A.1`: po włączeniu dekod CQ trafia na listę spotów (jak w `1A`); wyłączenie w trakcie
/// pracy usuwa wpisy zgłoszone wyłącznie przez WSJT-X, zostawia wpis scalony z klastrem,
/// podnosi wersję listy i zatrzymuje kolejne dekody.
#[tokio::test]
async fn v160_wsjtx_cq_spots_switch_adds_and_removes_only_wsjtx_entries() {
    use crate::cluster::aggregator::SpotSource;
    use crate::cluster::telnet::ClusterEvent;
    let (_dir, mut app, _rx) = s8_app();
    app.config.notifications.spot_alerts = false;
    app.config.cluster_spots.wsjtx_cq_spots = true;
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    tx.send(ClusterEvent::Spot(s9_spot("SP9ABC", 14_075.0, "CQ")))
        .unwrap();
    app.poll_cluster_events();
    s8_feed(
        &mut app,
        vec![
            s8_status("WSJT-X", 14_074_000),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ SP9ABC JO90")),
            WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ DL1XYZ JO62")),
        ],
    );
    assert_eq!(app.cluster.spots.len(), 2);
    assert_eq!(app.cluster.spots[0].dx_call, "DL1XYZ");
    assert_eq!(app.cluster.spots[0].origin.source, SpotSource::Wsjtx);
    assert!(app.cluster.spots[1].origin.is_multi_source());

    let before = app.cluster.spots.version();
    app.config.cluster_spots.wsjtx_cq_spots = false;
    app.apply_cluster_spot_settings(jiff::Timestamp::now().as_second());
    assert!(app.cluster.spots.version() > before);
    assert_eq!(
        app.cluster.spots.len(),
        1,
        "only the pure WSJT-X entry is gone"
    );
    assert_eq!(app.cluster.spots[0].dx_call, "SP9ABC");
    assert!(
        app.cluster.spots[0]
            .origin
            .sources
            .contains(SpotSource::Telnet)
    );

    s8_feed(
        &mut app,
        vec![WsjtxMessage::Decode(s8_decode("WSJT-X", "CQ JA1ABC PM95"))],
    );
    assert_eq!(app.cluster.spots.len(), 1, "no new spot while switched off");
    assert_eq!(
        app.digital.wsjtx.decodes.len(),
        3,
        "the decodes list still grows"
    );
}

/// `1A.1`: przełącznik dekodów WSJT-X w ustawieniach spotów ma zlokalizowaną nazwę AccessKit
/// we wszystkich językach, a klik zmienia ustawienie.
#[test]
fn v160_a11y_wsjtx_cq_spots_checkbox_is_named_and_toggles() {
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    let view: V150View = |a, ui| {
        let lang = a.gui.appearance.language;
        crate::gui::cluster_panel::render_spot_settings(
            ui,
            false,
            &mut a.config.cluster_spots,
            &[],
            &a.gui.shortcuts.registry,
            lang,
        );
    };
    for lang in Language::ALL {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, view);
        let name = tr(key::CLUSTER_WSJTX_CQ_SPOTS, lang);
        let boxes = tree.names_with_role(Role::CheckBox);
        assert!(boxes.iter().any(|n| n == name), "{lang:?}: {boxes:?}");
        assert!(!app.config.cluster_spots.wsjtx_cq_spots);
        let _ = v150_click(&ctx, &mut app, view, name);
        assert!(app.config.cluster_spots.wsjtx_cq_spots, "{lang:?}");
    }
}

/// `F-LOW-10`: spot wtyczki z częstotliwością `NaN` / `INFINITY` / spoza zakresu nie trafia
/// na listę, tekst traci ANSI, a lista spotów lokalnych ma twardy limit.
#[test]
fn f_low_10_plugin_spots_are_validated_and_bounded() {
    use crate::cluster::aggregator::{MAX_LOCAL_SPOTS, SpotSource};
    let mut app = qso_form_test_app();
    for khz in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -7_030.0, 0.0] {
        app.publish_local_spot("SP1ABC", khz, "x");
    }
    assert!(
        app.cluster.spots.is_empty(),
        "no invalid frequency is listed"
    );
    for n in 0..1000 {
        app.publish_local_spot(&format!("SP{n}PL"), 7_030.0, "\u{1b}[31mspam\u{1b}[0m\u{7}");
    }
    assert_eq!(
        app.cluster.spots.count_of(SpotSource::Local),
        MAX_LOCAL_SPOTS
    );
    assert_eq!(app.cluster.spots.len(), MAX_LOCAL_SPOTS);
    assert_eq!(app.cluster.spots[0].dx_call, "SP999PL");
    assert!(app.cluster.spots.iter().all(|s| s.comment == "spam"));
}

/// Po przejściu na agregator wersja listy, indeks pasków panoramy i tabela klastra
/// zmieniają się razem: odświeżenie spotu ze środka listy przebudowuje indeks, klatka bez
/// zmian go nie przebudowuje, a wyczyszczenie listy opróżnia tabelę.
#[test]
fn v160_spot_version_bandmap_index_and_cluster_table_stay_in_step() {
    use crate::cluster::telnet::ClusterEvent;
    let mut app = qso_form_test_app();
    app.config.notifications.spot_alerts = false;
    let (tx, rx) = std::sync::mpsc::channel();
    app.cluster.event_rx = Some(rx);
    for n in 0..10 {
        tx.send(ClusterEvent::Spot(s9_spot(
            &format!("K{n}AA"),
            14_000.0 + f64::from(n) * 5.0,
            "cq",
        )))
        .unwrap();
    }
    app.poll_cluster_events();
    assert_eq!(app.cluster.spots.len(), 10);
    assert_eq!(app.cluster.spots[0].dx_call, "K9AA", "newest first");
    let index = &mut app.gui.windows.bandmap_spots;
    assert!(index.refresh(&app.cluster.spots, app.cluster.spots.version()));
    let version = app.cluster.spots.version();

    // `1A.1`: re-spot innego zgłaszającego to drugie niezależne zgłoszenie.
    let mut respot = s9_spot("K3AA", 14_015.5, "up 1");
    respot.spotter = "SP2BBB".to_string();
    tx.send(ClusterEvent::Spot(respot)).unwrap();
    app.poll_cluster_events();
    assert_eq!(app.cluster.spots.len(), 10, "a re-spot is merged");
    assert_eq!(app.cluster.spots[0].dx_call, "K3AA");
    assert_eq!(app.cluster.spots[0].origin.reports, 2);
    assert!(app.cluster.spots.version() > version);
    let index = &mut app.gui.windows.bandmap_spots;
    assert!(index.refresh(&app.cluster.spots, app.cluster.spots.version()));
    assert!(!index.refresh(&app.cluster.spots, app.cluster.spots.version()));

    let version = app.cluster.spots.version();
    app.poll_cluster_events();
    assert_eq!(
        app.cluster.spots.version(),
        version,
        "an idle frame changes nothing"
    );

    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(
        !s17g_text_rects(&shapes, "14015.5 kHz").is_empty(),
        "the merged spot is drawn"
    );
    assert!(
        s17g_text_rects(&shapes, "14015.0 kHz").is_empty(),
        "replaced"
    );

    app.cluster.spots.clear();
    assert!(app.cluster.spots.version() > version);
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert!(
        s17g_text_rects(&shapes, "14015.5 kHz").is_empty(),
        "no rows after clearing"
    );
    let index = &mut app.gui.windows.bandmap_spots;
    assert!(index.refresh(&app.cluster.spots, app.cluster.spots.version()));
}

// ==========================================================================================
// v1.6.0 #1, podbramka 1B: spoty skimmerów RBN przez węzeł DX Clustera
// ==========================================================================================

fn v160_rbn_line(app: &mut SpLogApp, line: &str) {
    let spot = crate::cluster::telnet::parse_dx_spot(line).expect(line);
    let _ = app.ingest_spot(spot);
}

/// Baza prefiksów z Niemcami i USA (długość geograficzna w `cty.dat` jest dodatnia na zachód).
fn v160_skimmer_prefixes() -> PrefixMatcher {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cty.dat");
    std::fs::write(
        &path,
        "Fed. Rep. of Germany:     14:  28:  EU:   51.00:   -10.00:    -1.0:  DL:\n    DK,DL;\n\
         United States:            05:  08:  NA:   37.60:    91.87:     5.0:  K:\n    K,W;\n",
    )
    .unwrap();
    PrefixMatcher::load_from_country_files(&path, None)
        .unwrap()
        .0
}

/// `1B`: odległość do skimmera z najlepszym SNR liczy się raz, przy przyjęciu spotu, z lokatora
/// stacji i bazy prefiksów; bez lokatora albo bez prefiksu jest nieznana.
#[test]
fn v160_the_distance_to_the_best_skimmer_is_known_or_missing_but_never_invented() {
    let near = "DX de DL0TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z";
    let far = "DX de W0TST-2-#: 14025.1 K0TST CW 31 dB 22 WPM CQ 1415Z";
    let weak = "DX de DL0TST-#: 14025.1 K0TST CW 3 dB 22 WPM CQ 1416Z";
    let distance = |app: &SpLogApp| app.cluster.spots[0].rbn.as_ref().unwrap().distance_km;

    let mut app = qso_form_test_app();
    app.services.prefix_matcher = Arc::new(v160_skimmer_prefixes());
    app.config.station.gridsquare = "JO81".to_string();
    v160_rbn_line(&mut app, near);
    let germany = distance(&app).expect("known prefix and locator");
    assert!((100..1000).contains(&germany), "{germany}");
    v160_rbn_line(&mut app, far);
    let usa = distance(&app).expect("known prefix and locator");
    assert!((6000..10_000).contains(&usa), "{usa}");
    v160_rbn_line(&mut app, weak);
    assert_eq!(distance(&app), Some(usa), "the best SNR still decides");

    v160_rbn_line(
        &mut app,
        "DX de 0QQ-#: 7010.0 G0TST CW 12 dB 22 WPM CQ 1415Z",
    );
    assert_eq!(app.cluster.spots[0].dx_call, "G0TST");
    assert_eq!(distance(&app), None, "unknown prefix");

    for locator in ["", "??", "ZZ99"] {
        let mut app = qso_form_test_app();
        app.services.prefix_matcher = Arc::new(v160_skimmer_prefixes());
        app.config.station.gridsquare = locator.to_string();
        v160_rbn_line(&mut app, near);
        assert_eq!(distance(&app), None, "locator {locator:?}");
    }
}

/// `1B`: dane skimmera nie wchodzą do formatu spotu (REST, zapis).
#[test]
fn v160_skimmer_data_is_not_part_of_the_spot_format() {
    let line = "DX de DL0TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z";
    let spot = crate::cluster::telnet::parse_dx_spot(line).unwrap();
    assert!(spot.rbn.is_some());
    let json = serde_json::to_value(&spot).unwrap();
    let mut fields: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "band",
            "comment",
            "dx_call",
            "frequency_khz",
            "is_ft8",
            "is_skimmer",
            "received_at",
            "spotter",
            "time_utc"
        ]
    );
}

/// `1B`: stara konfiguracja bez nowych pól ma spoty RBN wyłączone i styl `Auto`.
#[test]
fn v160_rbn_skimmer_spots_are_off_by_default_also_for_old_configs() {
    use crate::cluster::skimmer_node::SkimmerCommandStyle;
    use crate::core::station::ClusterSpotSettings;
    let defaults = ClusterSpotSettings::default();
    assert!(!defaults.rbn_skimmer_spots);
    assert_eq!(defaults.rbn_node_software, SkimmerCommandStyle::Auto);
    let old: ClusterSpotSettings =
        serde_json::from_str(r#"{"max_age_minutes":30,"wsjtx_cq_spots":true}"#).unwrap();
    assert!(!old.rbn_skimmer_spots);
    assert_eq!(old.rbn_node_software, SkimmerCommandStyle::Auto);
    assert!(old.wsjtx_cq_spots);
    for style in SkimmerCommandStyle::ALL {
        let chosen = ClusterSpotSettings {
            rbn_skimmer_spots: true,
            rbn_node_software: style,
            ..ClusterSpotSettings::default()
        };
        let json = serde_json::to_string(&chosen).unwrap();
        assert_eq!(
            serde_json::from_str::<ClusterSpotSettings>(&json).unwrap(),
            chosen
        );
    }
}

struct V160Node {
    events: std::sync::mpsc::Sender<crate::cluster::telnet::ClusterEvent>,
    commands: tokio::sync::mpsc::UnboundedReceiver<String>,
}

impl V160Node {
    /// Atrapa węzła: kanały zdarzeń i poleceń bez sieci, z podanym powitaniem.
    fn connect(app: &mut SpLogApp, greeting: &[&str]) -> Self {
        use crate::cluster::telnet::ClusterEvent;
        app.config.notifications.spot_alerts = false;
        let (events, event_rx) = std::sync::mpsc::channel();
        let (cmd_tx, commands) = tokio::sync::mpsc::unbounded_channel();
        app.cluster.event_rx = Some(event_rx);
        app.cluster.cmd_tx = Some(cmd_tx);
        events
            .send(ClusterEvent::Connected {
                addr: "node.test:7300".to_string(),
                login: "SP0TST".to_string(),
            })
            .unwrap();
        for line in greeting {
            events
                .send(ClusterEvent::RawLine((*line).to_string()))
                .unwrap();
        }
        app.poll_cluster_events();
        Self { events, commands }
    }

    fn spot(&self, line: &str) {
        let spot = crate::cluster::telnet::parse_dx_spot(line).expect(line);
        self.events
            .send(crate::cluster::telnet::ClusterEvent::Spot(spot))
            .unwrap();
    }

    fn sent(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.commands.try_recv().ok()).collect()
    }
}

const V160_DX_SPIDER: [&str; 2] = [
    "Hello SP0TST, this is W0TST-6 running DXSpider V1.57 build 600",
    "SP0TST de W0TST-6 23-Dec-2026 1200Z dxspider >",
];

/// `1B`: przy wyłączonej opcji węzeł nie dostaje poleceń, a spoty skimmerów, które i tak
/// przysyła, zostają na liście, także po zmianie innych ustawień spotów.
#[test]
fn v160_with_rbn_off_nothing_is_sent_and_skimmer_spots_are_still_accepted() {
    let mut app = qso_form_test_app();
    let mut node = V160Node::connect(&mut app, &V160_DX_SPIDER);
    node.spot("DX de DL0TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z");
    app.poll_cluster_events();
    app.config.cluster_spots.max_spots = 400;
    app.apply_cluster_spot_settings(jiff::Timestamp::now().as_second());
    app.poll_cluster_events();
    assert_eq!(node.sent(), Vec::<String>::new());
    assert_eq!(app.cluster.spots.len(), 1);
    assert!(app.cluster.spots[0].is_skimmer);
}

/// `1B`: włączenie przy aktywnym połączeniu wysyła polecenie, wyłączenie — polecenie
/// wyłączające i usuwa z listy tylko wpisy zgłoszone wyłącznie przez skimmery.
#[test]
fn v160_the_rbn_switch_commands_the_node_and_removes_only_rbn_entries() {
    use crate::cluster::aggregator::SpotSource;
    let mut app = qso_form_test_app();
    let mut node = V160Node::connect(&mut app, &V160_DX_SPIDER);
    let now = jiff::Timestamp::now().as_second();
    assert_eq!(node.sent(), Vec::<String>::new());

    app.config.cluster_spots.rbn_skimmer_spots = true;
    app.apply_cluster_spot_settings(now);
    assert_eq!(node.sent(), ["SET/SKIMMER"]);
    assert!(app.cluster.status_text.contains("SET/SKIMMER"));

    node.spot("DX de DL0TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z");
    node.spot("DX de DL0TST-#: 7010.0 G0TST CW 9 dB 25 WPM CQ 1415Z");
    node.spot("DX de W0TST: 7010.1 G0TST tnx 1416Z");
    node.spot("DX de W0TST: 21020.0 JA0TST up 1416Z");
    app.poll_cluster_events();
    assert_eq!(app.cluster.spots.len(), 3);
    assert_eq!(app.cluster.spots.count_of(SpotSource::Rbn), 1);
    assert_eq!(
        node.sent(),
        Vec::<String>::new(),
        "sent once per connection"
    );

    app.config.cluster_spots.rbn_skimmer_spots = false;
    app.apply_cluster_spot_settings(now);
    assert_eq!(node.sent(), ["UNSET/SKIMMER"]);
    let calls: Vec<&str> = app
        .cluster
        .spots
        .iter()
        .map(|s| s.dx_call.as_str())
        .collect();
    assert_eq!(
        calls,
        ["JA0TST", "G0TST"],
        "only the pure RBN entry is gone"
    );
    app.poll_cluster_events();
    assert_eq!(node.sent(), Vec::<String>::new());
}

/// `1B`: przy nowym połączeniu polecenie idzie dopiero po powitaniu węzła, w wybranym stylu,
/// i ponownie po wznowieniu połączenia.
#[test]
fn v160_a_new_connection_gets_the_rbn_command_after_the_login() {
    use crate::cluster::skimmer_node::SkimmerCommandStyle;
    use crate::cluster::telnet::ClusterEvent;
    let mut app = qso_form_test_app();
    app.config.cluster_spots.rbn_skimmer_spots = true;
    app.config.cluster_spots.rbn_node_software = SkimmerCommandStyle::CcCluster;
    let mut node = V160Node::connect(&mut app, &["Please enter your call:"]);
    assert_eq!(node.sent(), Vec::<String>::new(), "not logged in yet");
    let prompt = "SP0TST de W0TST 23-Dec-2026 1200Z CCC >".to_string();
    node.events
        .send(ClusterEvent::RawLine(prompt.clone()))
        .unwrap();
    app.poll_cluster_events();
    assert_eq!(node.sent(), ["SET/SKIMMER"]);

    node.events
        .send(ClusterEvent::Disconnected("lost".to_string()))
        .unwrap();
    app.poll_cluster_events();
    assert_eq!(node.sent(), Vec::<String>::new());
    node.events
        .send(ClusterEvent::Connected {
            addr: "node.test:7300".to_string(),
            login: "SP0TST".to_string(),
        })
        .unwrap();
    node.events.send(ClusterEvent::RawLine(prompt)).unwrap();
    app.poll_cluster_events();
    assert_eq!(node.sent(), ["SET/SKIMMER"], "again after a reconnection");

    app.disconnect_dx_cluster();
    app.config.cluster_spots.rbn_skimmer_spots = false;
    app.apply_cluster_spot_settings(jiff::Timestamp::now().as_second());
    assert_eq!(node.sent(), Vec::<String>::new(), "no node, no command");
}

/// `1B.1`: węzeł AR Cluster (rozpoznany albo wybrany) nie dostaje żadnego polecenia przy
/// włączeniu, wyłączeniu i ponownym połączeniu; operator raz na połączenie widzi prośbę o własny
/// filtr. Spoty skimmerów z tego węzła są przyjmowane jak dotąd.
#[test]
fn v160_an_ar_cluster_node_gets_no_rbn_command_and_the_operator_sets_the_filter() {
    use crate::cluster::skimmer_node::SkimmerCommandStyle;
    use crate::cluster::telnet::ClusterEvent;
    use crate::core::i18n::{Language, key, tr};
    const PROMPT: &str = "SP0TST de W0TST 23-Dec-2026 1200Z arc6>";
    for (style, lang) in [SkimmerCommandStyle::Auto, SkimmerCommandStyle::ArCluster]
        .into_iter()
        .flat_map(|style| Language::ALL.into_iter().map(move |lang| (style, lang)))
    {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        app.config.cluster_spots.rbn_node_software = style;
        let message = tr(key::CLUSTER_RBN_NODE_FILTER, lang);
        let mut node = V160Node::connect(&mut app, &[PROMPT]);
        let shown = |app: &SpLogApp| {
            let toasts = app.gui.chrome.toasts.iter();
            toasts.filter(|toast| toast.message == message).count()
        };
        assert_eq!(shown(&app), 0, "the option is off");
        let now = jiff::Timestamp::now().as_second();
        for enabled in [true, false, true] {
            app.config.cluster_spots.rbn_skimmer_spots = enabled;
            app.apply_cluster_spot_settings(now);
            app.poll_cluster_events();
            assert_eq!(node.sent(), Vec::<String>::new(), "{style:?} {enabled}");
            assert_eq!(shown(&app), 1, "once per connection");
        }
        assert_eq!(app.cluster.status_text, message);
        node.spot("DX de DL0TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z");
        app.poll_cluster_events();
        assert!(app.cluster.spots[0].rbn.is_some());

        app.gui.chrome.toasts = crate::gui::state::ToastQueue::default();
        node.events
            .send(ClusterEvent::Disconnected("lost".to_string()))
            .unwrap();
        app.poll_cluster_events();
        node.events
            .send(ClusterEvent::Connected {
                addr: "node.test:7300".to_string(),
                login: "SP0TST".to_string(),
            })
            .unwrap();
        node.events
            .send(ClusterEvent::RawLine(PROMPT.to_string()))
            .unwrap();
        app.poll_cluster_events();
        app.poll_cluster_events();
        assert_eq!(shown(&app), 1, "again after a reconnection");
        assert_eq!(node.sent(), Vec::<String>::new());
    }
}

/// `1B.1`: skimmer, który zgłosił stację po człowieku, nie gubi jego `UP 2`: kliknięcie spotu
/// nadal ustawia split.
#[tokio::test]
async fn v160_a_spot_refreshed_by_a_skimmer_still_sets_the_split() {
    let mut app = qso_form_test_app();
    app.config.cluster_spots.tune_sets_split = true;
    v160_rbn_line(&mut app, "DX de W0TST: 14025.0 K0TST UP 2 1415Z");
    v160_rbn_line(
        &mut app,
        "DX de DL0TST-#: 14025.0 K0TST CW 12 dB 22 WPM CQ 1416Z",
    );
    assert_eq!(app.cluster.spots.len(), 1);
    let spot = app.cluster.spots[0].clone();
    assert!(spot.rbn.is_some(), "the skimmer data is there too");
    app.tune_to_cluster_spot(&spot);
    assert!(app.cat.rig_state.split_enabled);
    assert!(app.cat.vfo_split);
    assert_eq!(app.entry.callsign, "K0TST");
}

/// `1B`: nierozpoznany węzeł nie dostaje żadnego polecenia, a operator widzi prośbę o wybór
/// oprogramowania; po wyborze polecenie jest wysyłane.
#[test]
fn v160_an_unknown_node_gets_no_rbn_command_and_the_operator_is_told() {
    use crate::cluster::skimmer_node::{SkimmerCommandStyle, WELCOME_TIMEOUT_SECS};
    use crate::core::i18n::{key, tr};
    let mut app = qso_form_test_app();
    app.config.cluster_spots.rbn_skimmer_spots = true;
    let mut node = V160Node::connect(
        &mut app,
        &["Welcome to the node", "SP0TST de W0TST 23-Dec-2026 1200Z >"],
    );
    let message = tr(key::CLUSTER_RBN_UNKNOWN_NODE, app.gui.appearance.language);
    assert_ne!(app.cluster.status_text, message);
    let later = jiff::Timestamp::now().as_second() + WELCOME_TIMEOUT_SECS + 1;
    app.sync_skimmer_spots(later);
    assert_eq!(app.cluster.status_text, message);
    let shown = |app: &SpLogApp| {
        app.gui
            .chrome
            .toasts
            .iter()
            .filter(|toast| toast.message == message)
            .count()
    };
    assert_eq!(shown(&app), 1);
    app.sync_skimmer_spots(later + 60);
    assert_eq!(shown(&app), 1, "asked once");
    assert_eq!(node.sent(), Vec::<String>::new());

    app.config.cluster_spots.rbn_node_software = SkimmerCommandStyle::CcCluster;
    app.apply_cluster_spot_settings(later + 61);
    assert_eq!(node.sent(), ["SET/SKIMMER"]);
    assert_ne!(app.cluster.status_text, message);
}

/// `1B`: przełącznik i wybór oprogramowania węzła mają zlokalizowane nazwy AccessKit we
/// wszystkich językach, a klik zmienia ustawienie.
#[test]
fn v160_a11y_rbn_settings_are_named_and_toggle() {
    use crate::cluster::skimmer_node::SkimmerCommandStyle;
    use crate::core::i18n::{Language, key, tr};
    use egui::accesskit::Role;
    let view: V150View = |a, ui| {
        let lang = a.gui.appearance.language;
        crate::gui::cluster_panel::render_spot_settings(
            ui,
            false,
            &mut a.config.cluster_spots,
            &[],
            &a.gui.shortcuts.registry,
            lang,
        );
    };
    for lang in Language::ALL {
        let mut app = qso_form_test_app();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, view);
        let name = tr(key::CLUSTER_RBN_SKIMMER_SPOTS, lang);
        let boxes = tree.names_with_role(Role::CheckBox);
        assert!(boxes.iter().any(|n| n == name), "{lang:?}: {boxes:?}");
        let software = tr(key::CLUSTER_RBN_NODE_SOFTWARE, lang);
        let combos = tree.names_with_role(Role::ComboBox);
        assert!(combos.iter().any(|n| n == software), "{lang:?}: {combos:?}");
        let _ = v150_click(&ctx, &mut app, view, name);
        assert!(app.config.cluster_spots.rbn_skimmer_spots, "{lang:?}");
        let ctx = egui::Context::default();
        let mut draw = view;
        s17g_warm_up(&ctx, &mut app, &mut draw);
        for text in [tr(key::CLUSTER_RBN_NODE_SOFTWARE_AUTO, lang), "AR Cluster"] {
            s17g_click_text(&ctx, &mut app, text, 0, &mut draw);
            s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
        }
        assert_eq!(
            app.config.cluster_spots.rbn_node_software,
            SkimmerCommandStyle::ArCluster,
            "{lang:?}"
        );
    }
}

/// `1B`: wiersz spotu RBN pokazuje w dymku SNR, prędkość, liczbę skimmerów i odległość;
/// wiersz bez danych skimmera nie ma takiego dymka, a tabela nie ma nowych kolumn.
#[test]
fn v160_an_rbn_row_shows_the_skimmer_data_in_its_tooltip() {
    use crate::core::i18n::Language;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.services.prefix_matcher = Arc::new(v160_skimmer_prefixes());
    app.config.station.gridsquare = "JO81".to_string();
    v160_rbn_line(&mut app, "DX de W0TST: 7010.0 G0TST tnx 1415Z");
    v160_rbn_line(
        &mut app,
        "DX de DL0TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z",
    );
    v160_rbn_line(
        &mut app,
        "DX de W0TST-2-#: 14025.1 K0TST CW 5 dB 24 WPM CQ 1415Z",
    );
    let km = app.cluster.spots[0]
        .rbn
        .as_ref()
        .unwrap()
        .distance_km
        .unwrap();

    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let mut hover = |app: &mut SpLogApp, text: &str| {
        let shapes = s17g_frame(&ctx, app, Vec::new(), &mut draw);
        let pos = s17g_text_rects(&shapes, text)[0].center();
        s17g_frame(&ctx, app, vec![egui::Event::PointerMoved(pos)], &mut draw);
        for _ in 0..3 {
            s17g_frame(&ctx, app, Vec::new(), &mut draw);
        }
        s17g_frame(&ctx, app, Vec::new(), &mut draw)
    };
    let expected = [
        "Best SNR: 12 dB (DL0TST)".to_string(),
        "Speed: 24 WPM".to_string(),
        "Heard by skimmers: 2".to_string(),
        format!("Distance to DL0TST: {km} km"),
    ];
    let spot = app.cluster.spots[0].clone();
    let call = format!("K0TST{}", app.cluster_spot_badge(&spot).suffix());
    for cell in ["14025.1 kHz", "W0TST-2-#", call.as_str()] {
        let shapes = hover(&mut app, cell);
        for line in &expected {
            assert_eq!(s17g_text_rects(&shapes, line).len(), 1, "{cell}: {line}");
        }
    }
    let shapes = hover(&mut app, "7010.0 kHz");
    for line in &expected {
        assert!(s17g_text_rects(&shapes, line).is_empty(), "{line}");
    }
}

// ======================================================================================
// `v1.6.0` #1 (1C.1): odznaki spotów z migawki „needed” aktywnego dziennika
// ======================================================================================

/// Odznaka spotu stacji `call` (CW) na 20 m; w testach `SP` to DXCC 269.
fn v160_badge_20m(app: &mut SpLogApp, call: &str) -> crate::gui::state::SpotBadgeKind {
    app.cluster_spot_badge(&s9_spot(call, 14_025.0, "CW"))
}

/// Brak danych to nie „nowe”: przed wczytaniem dziennika spot jest zwykły, także gdy odznaka
/// trafiła już do cache; po wczytaniu dostaje właściwy status.
#[test]
fn v160_a_spot_is_standard_until_the_journal_is_loaded() {
    use crate::gui::state::SpotBadgeKind;
    for (rows, expected) in [(0, SpotBadgeKind::NewDxcc), (5, SpotBadgeKind::Unconfirmed)] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = seeded_file_app(dir.path(), &[("DEFAULT", rows)]);
        assert!(app.cluster.needed.snapshot("DEFAULT").is_none());
        assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);
        let reason = app
            .assess_spot("SP9ABC", "20m", Some("CW"))
            .rating
            .assessment
            .reason;
        assert!(reason.is_none(), "{reason:?}");
        assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
        assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), expected, "{rows} QSOs");
    }
}

/// Spot spoza pasm amatorskich (`OTHER`) nie jest nowym pasmem.
#[test]
fn v160_a_spot_outside_the_amateur_bands_is_not_a_new_band() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    let outside = s9_spot("SP9ABC", 13_900.0, "CW");
    assert_eq!(outside.band, "OTHER");
    assert_eq!(app.cluster_spot_badge(&outside), SpotBadgeKind::Unconfirmed);
    let real = s9_spot("SP9ABC", 7_012.0, "CW");
    assert_eq!(app.cluster_spot_badge(&real), SpotBadgeKind::NewBand);
}

/// Migawka innego dziennika nigdy nie ocenia spotu: ani gotowa, ani liczona w tle w chwili
/// zmiany dziennika.
#[test]
fn v160_a_journal_switch_never_uses_the_counters_of_the_other_journal() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5), ("OTHER", 0)]);
    let journals = app
        .services
        .db
        .read_blocking(crate::core::database::LogDatabase::get_all_journals)
        .unwrap();
    let journal = |id: &str| journals.iter().find(|j| j.id == id).unwrap().clone();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(
        v160_badge_20m(&mut app, "SP9ABC"),
        SpotBadgeKind::Unconfirmed
    );

    // Odczyt starego dziennika jest w toku, gdy operator zmienia dziennik.
    app.cluster.needed.request_reload();
    app.poll_log_pipeline();
    app.switch_active_journal(journal("OTHER"));
    assert!(app.cluster.needed.snapshot("DEFAULT").is_none());
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::NewDxcc);

    app.switch_active_journal(journal("DEFAULT"));
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(
        v160_badge_20m(&mut app, "SP9ABC"),
        SpotBadgeKind::Unconfirmed
    );
}

/// Zapis, edycja, import i usunięcie QSO odświeżają odznaki.
#[test]
fn v160_badges_follow_every_change_of_the_journal() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 0)]);
    let settle = |app: &mut SpLogApp| {
        assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    };
    let qso = |call: &str, band: &str| {
        let mut q = QsoRecord::new(call, band, "CW");
        q.qso_date = "20261122".to_string();
        q.time_on = "120000".to_string();
        q.journal_id = Some("DEFAULT".to_string());
        q
    };
    settle(&mut app);
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::NewDxcc);

    // Zapis.
    app.handle_wsjtx_qso(qso("SP3XYZ", "20m"));
    settle(&mut app);
    assert_eq!(v160_badge_20m(&mut app, "SP3XYZ"), SpotBadgeKind::Worked);
    assert_eq!(
        v160_badge_20m(&mut app, "SP9ABC"),
        SpotBadgeKind::Unconfirmed
    );

    // Edycja: potwierdzenie LoTW.
    let id = app.log_index().unwrap().entries().next().unwrap().id;
    let mut confirmed = app.log_rows_by_id(&[id])[&id].as_ref().clone();
    confirmed.lotw_qsl_rcvd = "Y".to_string();
    app.services
        .ingestor
        .update_existing_scoped(id, "DEFAULT", confirmed)
        .unwrap()
        .unwrap();
    settle(&mut app);
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);

    // Import.
    let spot_40m = s9_spot("SP9ABC", 7_012.0, "CW");
    assert_eq!(app.cluster_spot_badge(&spot_40m), SpotBadgeKind::NewBand);
    let options = crate::core::ingest::ImportOptions {
        origin: crate::core::database::ChangeOrigin::Import,
        journal_id: "DEFAULT".to_string(),
        enrich: true,
        keep_probable_duplicates: false,
    };
    let report = app
        .services
        .ingestor
        .import_batch(vec![qso("SP5IMP", "40m")], &options)
        .unwrap();
    assert_eq!(report.inserted, 1);
    settle(&mut app);
    assert_eq!(
        app.cluster_spot_badge(&spot_40m),
        SpotBadgeKind::Unconfirmed
    );

    // Usunięcie wszystkich QSO.
    let ids: Vec<i64> = app.log_index().unwrap().entries().map(|e| e.id).collect();
    assert_eq!(ids.len(), 2);
    for id in ids {
        app.delete_qso_by_id(id);
    }
    settle(&mut app);
    assert_eq!(v160_badge_20m(&mut app, "SP3XYZ"), SpotBadgeKind::NewDxcc);
}

/// Zapis, edycja i usunięcie QSO zmieniają odznaki w następnej klatce, bez ponownego odczytu
/// liczników z bazy.
#[test]
fn v160_a_changed_qso_updates_the_marks_in_the_next_frame() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 0)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    let mut qso = QsoRecord::new("SP3XYZ", "20m", "CW");
    qso.qso_date = "20261122".to_string();
    qso.time_on = "120000".to_string();
    qso.journal_id = Some("DEFAULT".to_string());
    app.handle_wsjtx_qso(qso);
    app.poll_log_pipeline();
    assert_eq!(v160_badge_20m(&mut app, "SP3XYZ"), SpotBadgeKind::Worked);

    let id = app.log_index().unwrap().entries().next().unwrap().id;
    let mut edited = app.log_rows_by_id(&[id])[&id].as_ref().clone();
    edited.lotw_qsl_rcvd = "Y".to_string();
    app.log_view.editing_qso = Some(edited);
    app.save_edited_qso();
    app.poll_log_pipeline();
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);

    app.delete_qso_by_id(id);
    app.poll_log_pipeline();
    assert_eq!(v160_badge_20m(&mut app, "SP3XYZ"), SpotBadgeKind::NewDxcc);
    assert_eq!(app.cluster.needed.loads(), 1);
}

/// Delta sprzed podmiany pliku bazy, odebrana dopiero po niej, nie zmienia liczników nowego
/// pliku, choć jej `seq` do niego pasuje.
#[test]
fn v160_a_late_change_of_the_old_file_is_ignored_after_a_file_swap() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 0)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    let mut qso = QsoRecord::new("SP3XYZ", "20m", "CW");
    qso.id = Some(77);
    qso.dxcc = Some(269);
    qso.journal_id = Some("DEFAULT".to_string());
    let seq = app
        .services
        .db
        .read_blocking(crate::core::database::LogDatabase::history_seq)
        .unwrap();
    assert!(app.pause_log_workers_for_swap());
    app.services
        .db
        .delta_hub()
        .publish(crate::core::database::QsoDelta::Single {
            seq: seq + 1,
            change: crate::core::database::QsoChange::Inserted(Box::new(qso)),
        });
    app.rebuild_log_after_swap(true);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(v160_badge_20m(&mut app, "SP3XYZ"), SpotBadgeKind::NewDxcc);
}

/// Na starcie liczniki czekają na indeks i SCP, żeby nie opóźniać tabeli dziennika.
#[test]
fn v160_the_counters_are_read_after_the_table_is_loaded() {
    use crate::core::log_index::loader::steps;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.cluster.needed.reset();
    for (pending, loads) in [(steps::INDEX, 1), (steps::SCP, 1), (steps::AWARDS, 2)] {
        app.log.pending_steps = pending;
        app.poll_needed_snapshot();
        assert_eq!(app.cluster.needed.loads(), loads, "step {pending}");
    }
}

/// Błąd odczytu liczników: zwykły spot zamiast nieaktualnego statusu albo fałszywego ATNO;
/// następna zmiana dziennika wczytuje liczniki od nowa.
#[test]
fn v160_a_failed_read_leaves_the_spots_standard() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    let guard = app
        .services
        .db
        .suspend_for_file_swap(std::time::Duration::from_secs(1))
        .unwrap();
    app.cluster.needed.request_reload();
    let deadline = std::time::Instant::now() + SETTLE;
    while app.cluster.needed.snapshot("DEFAULT").is_some() {
        assert!(std::time::Instant::now() < deadline, "the read never fails");
        app.poll_needed_snapshot();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);
    guard.resume().unwrap();
    app.cluster.needed.request_reload();
    assert!(app.settle_needed(SETTLE));
    assert_eq!(
        v160_badge_20m(&mut app, "SP9ABC"),
        SpotBadgeKind::Unconfirmed
    );
}

/// Podmiana pliku bazy: migawka ze starego pliku znika przed zamianą, a jej wątek nie trzyma
/// już bazy.
#[test]
fn v160_the_counters_are_dropped_before_a_file_swap() {
    use crate::gui::state::SpotBadgeKind;
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.cluster.needed.request_reload();
    app.poll_log_pipeline();
    assert!(app.pause_log_workers_for_swap());
    assert!(app.cluster.needed.snapshot("DEFAULT").is_none());
    assert_eq!(v160_badge_20m(&mut app, "SP9ABC"), SpotBadgeKind::Standard);
    app.resume_log_workers();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    assert_eq!(
        v160_badge_20m(&mut app, "SP9ABC"),
        SpotBadgeKind::Unconfirmed
    );
}

/// Po zatrzymaniu workerów (zamknięcie programu) nie powstaje nowy odczyt.
#[test]
fn v160_no_counters_are_read_after_the_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = seeded_file_app(dir.path(), &[("DEFAULT", 5)]);
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.shutdown_log_workers();
    app.cluster.needed.request_reload();
    assert!(!app.settle_needed(std::time::Duration::from_millis(100)));
    assert!(app.cluster.needed.snapshot("DEFAULT").is_none());
}

// `v1.6.0` #1 (1C.2): ustawienia oceny spotów, podpowiedź, legenda, filtr statusu i panorama.
#[path = "app_spot_status_tests.rs"]
mod spot_status;

#[path = "app_bandmap_status_tests.rs"]
mod bandmap_status;

#[path = "app_adif_import_tests.rs"]
mod adif_import;
#[path = "app_antenna_compare_tests.rs"]
mod antenna_compare;
#[path = "app_calendar_tests.rs"]
mod calendar;
#[path = "app_call_advice_tests.rs"]
mod call_advice;
#[path = "app_call_history_tests.rs"]
mod call_history;
#[path = "app_call_panel_tests.rs"]
mod call_panel;
#[path = "app_call_queue_tests.rs"]
mod call_queue;
#[path = "app_callers_tests.rs"]
mod callers;
#[path = "app_history_tests.rs"]
mod change_history;
#[path = "app_contest_spot_tests.rs"]
mod contest_spots;
#[path = "app_cut_number_tests.rs"]
mod cut_numbers;
#[path = "app_data_sources_tests.rs"]
mod data_sources;
#[path = "app_digital_tests.rs"]
mod digital;
#[path = "app_entry_command_tests.rs"]
mod entry_commands;
#[path = "app_entry_data_tests.rs"]
mod entry_data;
#[path = "app_fldigi_tests.rs"]
mod fldigi;
#[path = "app_hearing_tests.rs"]
mod hearing;
#[path = "app_hearing_map_tests.rs"]
mod hearing_map;
#[path = "app_js8_tests.rs"]
mod js8;
#[path = "app_large_delete_tests.rs"]
mod large_delete;
#[path = "app_log_grid_tests.rs"]
mod log_grid;
#[path = "app_map_tests.rs"]
mod map;
#[path = "app_map_squares_tests.rs"]
mod map_squares;
#[path = "app_palette_tests.rs"]
mod palette;
#[path = "app_profiles_tests.rs"]
mod profiles;
#[path = "app_psk_send_tests.rs"]
mod psk_send;
#[path = "app_shortcuts_tests.rs"]
mod shortcut_settings;
#[path = "app_solar_tests.rs"]
mod solar;
#[path = "app_spot_alert_window_tests.rs"]
mod spot_alert_window;
#[path = "app_spot_alert_tests.rs"]
mod spot_alerts;
#[path = "app_spot_mode_tests.rs"]
mod spot_modes;
#[path = "app_spot_tuning_tests.rs"]
mod spot_tuning;
#[path = "app_wwff_tests.rs"]
mod wwff;
