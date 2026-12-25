// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Programy cyfrowe w aplikacji (`v1.6.0` #4, `4A`): formularz, lista wywołujących, polecenia.

use super::*;
use crate::digital::js8call::Js8CallState;

fn js8_state(dial_freq_hz: u64) -> Js8CallState {
    Js8CallState {
        connected: true,
        dial_freq_hz,
        ..Js8CallState::default()
    }
}

fn form(app: &SpLogApp) -> (&str, &str, u64) {
    (
        &app.entry.band,
        &app.entry.mode,
        app.cat.rig_state.frequency_hz,
    )
}

/// `4A` commit 1 pkt 4: stan JS8Call powtarza się co chwilę i nie przestawia wpisu.
#[test]
fn v160_4a_js8call_changes_the_form_only_when_it_retunes() {
    let (_dir, mut app) = s7_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.digital.js8call_state_rx = Some(rx);
    let feed = |app: &mut SpLogApp, dial| {
        tx.send(js8_state(dial)).unwrap();
        app.poll_js8call();
    };
    feed(&mut app, 14_078_000);
    assert_eq!(form(&app), ("20m", "JS8", 14_078_000));

    app.entry.mode = "SSB".to_string();
    app.entry.band = "40m".to_string();
    feed(&mut app, 14_078_000);
    assert_eq!(
        (form(&app).0, form(&app).1),
        ("40m", "SSB"),
        "a repeated state"
    );

    app.entry.callsign = "K1ABC".to_string();
    feed(&mut app, 21_078_000);
    assert_eq!((form(&app).0, form(&app).1), ("40m", "SSB"), "while typing");
    app.entry.callsign.clear();
    app.poll_js8call();
    assert_eq!(form(&app), ("15m", "JS8", 21_078_000), "after the entry");
}

/// Prawdziwy odczyt z radia ma pierwszeństwo przed częstotliwością z programu (`3.12`/`3.13`).
#[test]
fn v160_4a_a_real_radio_reading_beats_the_program() {
    let (_dir, mut app) = s7_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app.digital.js8call_state_rx = Some(rx);
    app.update_cat_state_from_telemetry(
        crate::cat::hamlib::RigState {
            frequency_hz: 14_080_000,
            mode: "USB".to_string(),
            connected: true,
            ..app.cat.rig_state.clone()
        },
        false,
    );
    tx.send(js8_state(14_078_000)).unwrap();
    app.poll_js8call();
    assert_eq!(form(&app), ("20m", "JS8", 14_080_000), "only the mode");
    app.entry.mode = "USB".to_string();
    tx.send(js8_state(7_078_000)).unwrap();
    app.poll_js8call();
    assert_eq!(form(&app), ("20m", "USB", 14_080_000), "another radio");
}
