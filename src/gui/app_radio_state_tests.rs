// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: emisja, split i miernik w oknie, formularzu i ADIF pochodzą z radia.
//! Czego radio nie podało, tego program nie zgaduje.

use super::*;
use crate::cat::hamlib::RigState;
use crate::core::adif::export_adif;
use crate::core::i18n::Language;

/// Odczyt radia pracującego na 20 m.
fn reading(mode: &str) -> RigState {
    RigState {
        frequency_hz: 14_074_000,
        mode: mode.to_string(),
        connected: true,
        ..RigState::default()
    }
}

fn desk() -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app
}

/// Przed pierwszym odczytem program nie podaje emisji radia.
#[test]
fn v160_7a_before_the_first_reading_the_mode_is_unknown() {
    let app = desk();
    assert_eq!(app.cat.rig_state.mode, "");
    assert_eq!(app.cat.rig_state.s_meter_unit, "");
    assert_eq!(RigState::default().mode, "");
}

/// Radio podaje częstotliwość, a emisji nie: formularz zostaje taki, jaki był.
#[test]
fn v160_7a_an_unknown_mode_does_not_change_the_form() {
    let mut app = desk();
    app.entry.mode = "SSB".to_string();
    app.update_cat_state_from_telemetry(reading(""), false);
    assert_eq!(app.entry.mode, "SSB");
    assert_eq!(app.cat.rig_state.mode, "", "no invented mode in the panel");
    let ctx = egui::Context::default();
    let tree = v150_settle(&ctx, &mut app, crate::gui::vfo_panel::render_vfo_body);
    assert!(tree.has_label("The radio has not reported its mode"));
    assert!(tree.has_label("The radio has not reported its signal meter"));
}

/// Nazwy emisji z radia trafiają do formularza jako emisje ADIF, a w panelu radia zostaje nazwa
/// z radia. Same „dane” nie mówią, jaka to emisja cyfrowa.
#[test]
fn v160_7a_radio_mode_names_become_adif_modes() {
    let names = [
        ("CW-U", "CW"),
        ("CW-R", "CW"),
        ("RTTY-L", "RTTY"),
        ("RTTY-R", "RTTY"),
        ("AFSK A", "RTTY"),
        ("FM-N", "FM"),
        ("NFM", "FM"),
        ("AM-N", "AM"),
        ("SAM", "AM"),
        ("USB", "USB"),
        ("LSB", "LSB"),
    ];
    for (radio, adif) in names {
        let mut app = desk();
        app.entry.mode = "SSB".to_string();
        app.update_cat_state_from_telemetry(reading(radio), false);
        assert_eq!(app.entry.mode, adif, "{radio}");
        assert_eq!(app.cat.rig_state.mode, radio);
    }
    for radio in ["DATA-U", "DATA-L", "DIGU", "PKTUSB", "USB-D"] {
        let mut app = desk();
        app.entry.mode = "SSB".to_string();
        app.update_cat_state_from_telemetry(reading(radio), false);
        assert_eq!(app.entry.mode, "", "{radio} does not name a mode");
        app.entry.mode = "FT8".to_string();
        for hz in [14_074_000, 14_075_000] {
            let mut next = reading(radio);
            next.frequency_hz = hz;
            app.update_cat_state_from_telemetry(next, false);
            assert_eq!(app.entry.mode, "FT8", "{radio}: the operator knows it");
        }
        app.update_cat_state_from_telemetry(reading("CW"), false);
        assert_eq!(app.entry.mode, "CW", "{radio}");
    }
}

/// QSO zapisane dawniej z nazwą z radia zostaje w dzienniku bez zmian, a plik ADIF ma emisję
/// ADIF.
#[test]
fn v160_7a_old_contacts_keep_their_mode_and_export_as_adif() {
    for (stored, exported) in [("CW-U", "CW"), ("RTTY-L", "RTTY"), ("FM-N", "FM")] {
        let qso = QsoRecord::new("K1ABC", "20m", stored);
        let adif = export_adif(std::slice::from_ref(&qso));
        let field = format!("<MODE:{}>{exported}", exported.len());
        assert!(
            adif.to_ascii_uppercase().contains(&field),
            "{stored}: {adif}"
        );
        assert_eq!(qso.mode, stored);
    }
}

/// Polecenie, którego radio nie wykonało, widać w oknie.
#[tokio::test]
async fn v160_7a_a_refused_command_is_shown() {
    let (runtime, rigs) = crate::cat::test_support::scripted_station(&["rig-1"]).await;
    let mut app = desk();
    app.cat.runtime = runtime;
    rigs[0]
        .1
        .refuses_settings
        .store(true, std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    app.set_vfo_mode("CW");
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let snapshot = app.cat.runtime.snapshot();
    app.apply_active_rx_telemetry(&snapshot);
    let toasts: Vec<_> = app.gui.chrome.toasts.iter().map(|t| &t.message).collect();
    assert!(
        toasts
            .iter()
            .any(|text| text.starts_with("The radio did not carry out the command")),
        "{toasts:?}"
    );
}
