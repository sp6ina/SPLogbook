// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Cyfry skrócone w odebranej wymianie i raporcie (`v1.6.0`, Bramka `#2`).

use super::entry_commands::{Desk, Place};
use super::*;
use egui::{Key, Modifiers};

const CQ_WW: &str = "CQ World Wide DX Contest (CW)";

async fn contest(mode: &str) -> Desk {
    let mut desk = Desk::new(Place::Contest).await;
    desk.app.contest.name = CQ_WW.to_string();
    desk.app.start_contest_session();
    desk.app.entry.mode = mode.to_string();
    desk.app.cat.rig_state.mode = mode.to_string();
    desk.focus_callsign();
    desk
}

fn shows(desk: &mut Desk, text: &str) -> bool {
    let labels = desk.frame(Vec::new()).label_texts();
    labels.iter().any(|label| label.contains(text))
}

/// Podgląd pokazuje odczyt przed zapisem, a do dziennika trafiają cyfry.
#[tokio::test]
async fn v160_2a_cut_numbers_are_previewed_and_saved_as_digits() {
    for (typed, call) in [
        ("5NN A5", "SP6ABC"),
        ("5NN15", "SP6ABD"),
        ("599 15", "SP6ABE"),
    ] {
        let mut desk = contest("CW").await;
        desk.app.entry.callsign = call.to_string();
        desk.app.entry.exchange = typed.to_string();
        assert!(shows(&mut desk, "✓ RST 599 · Strefa 15"), "{typed}");
        assert_eq!(desk.app.entry.exchange, typed, "the entry is not rewritten");
        desk.key(Key::Enter, Modifiers::NONE);
        let saved = desk.saved();
        assert_eq!(saved.len(), 1, "{typed}");
        assert_eq!(saved[0].rst_rcvd, "599", "{typed}");
        assert_eq!(saved[0].cqz, Some(15), "{typed}");
        assert_eq!(saved[0].srx_string.as_deref(), Some("15"), "{typed}");
    }
}

/// Drugie znaczenie pola dwuznacznego jest widoczne, ale do dziennika idzie dosłowne.
#[tokio::test]
async fn v160_2a_the_other_meaning_is_only_shown() {
    let mut desk = contest("CW").await;
    desk.app.contest.name = "ARRL International DX (CW)".to_string();
    desk.app.gui.appearance.language = crate::core::i18n::Language::En;
    desk.app.start_contest_session();
    desk.app.entry.callsign = "K1ABC".to_string();
    desk.app.entry.exchange = "5NN NE".to_string();
    let labels = desk.frame(Vec::new()).label_texts();
    let preview = labels.iter().find(|l| l.starts_with('✓'));
    assert_eq!(
        preview.map(String::as_str),
        Some("✓ RST 599 · State NE · possible too — power: 95"),
        "{labels:?}"
    );
    desk.key(Key::Enter, Modifiers::NONE);
    let saved = desk.saved();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].srx_string.as_deref(), Some("NE"));
}

/// Poza CW litery w polu liczbowym są błędem.
#[tokio::test]
async fn v160_2a_cut_numbers_are_refused_outside_cw() {
    let mut desk = contest("USB").await;
    desk.app.entry.callsign = "SP6ABC".to_string();
    desk.app.entry.exchange = "59 A5".to_string();
    assert!(!shows(&mut desk, "Strefa 15"));
    desk.key(Key::Enter, Modifiers::NONE);
    assert_eq!(desk.saved().len(), 0);
}

/// `5NN` w polu „Raport odebrany” to na CW `599`; raport nadany zostaje, jak wpisano.
#[tokio::test]
async fn v160_2a_a_cut_report_is_saved_as_digits_on_cw() {
    for place in [Place::Form, Place::Hud, Place::HudBar] {
        for (mode, typed, expected) in [
            ("CW", "5NN", "599"),
            ("CW", "579", "579"),
            ("CW", "TNX", "TNX"),
            ("USB", "5N", "5N"),
        ] {
            let mut desk = Desk::new(place).await;
            desk.app.cat.rig_state.mode = mode.to_string();
            desk.app.entry.mode = mode.to_string();
            desk.app.entry.callsign = "SP6ABC".to_string();
            desk.app.entry.rst_sent = "5NN".to_string();
            desk.app.entry.rst_rcvd = typed.to_string();
            desk.key(Key::Enter, Modifiers::NONE);
            let saved = desk.saved();
            assert_eq!(saved.len(), 1, "{place:?} {mode} {typed}");
            assert_eq!(saved[0].rst_rcvd, expected, "{place:?} {mode} {typed}");
            assert_eq!(saved[0].rst_sent, "5NN", "{place:?} {mode} {typed}");
        }
    }
}
