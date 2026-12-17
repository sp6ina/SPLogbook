// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO bez znanej częstotliwości nie może dostać zmyślonej wartości 14.025 MHz.

use splogbook::core::adif::{export_adif, parse_adif};
use splogbook::core::bandplan::freq_mhz_in_band;
use splogbook::core::cabrillo::cabrillo_frequency;
use splogbook::core::database::LogDatabase;
use splogbook::core::prefix::PrefixMatcher;
use splogbook::core::qso::QsoRecord;
use splogbook::core::scp::ScpEngine;
use splogbook::core::station::AppConfig;
use splogbook::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
use std::sync::{Arc, Mutex};

fn test_app() -> SpLogApp {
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
    SpLogApp::for_tests(init, deps)
}

fn adif_record(freq: &str) -> String {
    format!("<EOH><CALL:5>SP9XX<BAND:3>40m{freq}<MODE:2>CW<QSO_DATE:8>20261201<TIME_ON:4>1200<EOR>")
}

#[test]
fn adif_import_without_usable_freq_keeps_it_unknown() {
    for freq in ["", "<FREQ:5>7,030"] {
        let qsos = parse_adif(&adif_record(freq));
        assert_eq!(qsos.len(), 1, "{freq}");
        assert_eq!(
            (qsos[0].band.as_str(), qsos[0].freq),
            ("40m", None),
            "{freq}"
        );
        assert!(!export_adif(&qsos, "SPLogbook", "SP6INA").contains("<FREQ:"));
        assert_ne!(cabrillo_frequency(&qsos[0]).unwrap(), "14025");
    }
    let known = parse_adif(&adif_record("<FREQ:5>7.030"));
    assert_eq!(known[0].freq, Some(7.030));
}

#[test]
fn rest_payload_without_freq_keeps_it_unknown() {
    let qso: QsoRecord =
        serde_json::from_str(r#"{"callsign":"SP9XX","band":"40m","mode":"CW"}"#).unwrap();
    assert_eq!(qso.freq, None);
}

#[tokio::test]
async fn form_uses_the_rig_frequency_only_inside_the_selected_band() {
    let mut app = test_app();
    app.entry.callsign = "SP9XX".to_string();

    app.entry.band = "40m".to_string();
    assert_eq!(app.draft_qso_from_entry().freq, None);

    app.set_vfo_frequency(7_030_000);
    assert_eq!(app.draft_qso_from_entry().freq, Some(7.030));

    app.entry.band = "20m".to_string();
    assert_eq!(app.draft_qso_from_entry().freq, None);
}

/// Wyświetlacz VFO startuje od 14.025 MHz; bez CAT to nie jest częstotliwość łączności.
#[tokio::test]
async fn qso_on_20m_without_cat_has_no_frequency() {
    let mut app = test_app();
    app.entry.callsign = "SP9XX".to_string();
    app.entry.band = "20m".to_string();
    assert_eq!(app.cat.rig_state.frequency_hz, 14_025_000);
    for mode in ["CW", "SSB", "FT8"] {
        app.entry.mode = mode.to_string();
        assert_eq!(app.draft_qso_from_entry().freq, None, "{mode}");
    }

    // Samo przełączanie pasma niczego nie ustala.
    for band in ["40m", "20m"] {
        app.entry.band = band.to_string();
        assert_eq!(app.draft_qso_from_entry().freq, None, "{band}");
    }

    // Także dokładnie 14.025 MHz, gdy operator ustawił ją sam.
    app.set_vfo_frequency(14_025_000);
    assert_eq!(app.draft_qso_from_entry().freq, Some(14.025));
}

#[test]
fn frequency_is_matched_to_its_band() {
    assert_eq!(freq_mhz_in_band(7_030_000, "40M"), Some(7.030));
    assert_eq!(freq_mhz_in_band(14_025_000, "40m"), None);
    assert_eq!(freq_mhz_in_band(0, "40m"), None);
}

/// QSO bez częstotliwości przechodzi całą drogę z importu: baza, indeks dziennika i eksport
/// trzymają pasmo, a pole częstotliwości pozostaje puste.
#[test]
fn imported_qso_without_freq_keeps_its_band_in_the_log() {
    let mut app = test_app();
    let mut qso = parse_adif(&adif_record("")).remove(0);
    qso.journal_id = Some(app.active_journal.id.clone());
    let id = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso))
        .unwrap();
    app.rebuild_awards_full();
    assert!(app.settle_log(std::time::Duration::from_secs(30)));
    let index = app.log_index().expect("index");
    assert_eq!(index.entries().filter(|e| e.id == id).count(), 1);

    let stored = app
        .services
        .db
        .read_blocking(move |db| db.get_qso_by_id(id))
        .unwrap()
        .expect("stored");
    assert_eq!((stored.band.as_str(), stored.freq), ("40m", None));
    let adif = export_adif(std::slice::from_ref(&stored), "SPLogbook", "SP6INA");
    assert!(
        adif.contains("<BAND:3>40m") && !adif.contains("<FREQ:"),
        "{adif}"
    );
    // Cabrillo wymaga liczby: dla nieznanej częstotliwości podaje początek pasma, nie 20 m.
    assert_eq!(cabrillo_frequency(&stored).unwrap(), "7000");
}
