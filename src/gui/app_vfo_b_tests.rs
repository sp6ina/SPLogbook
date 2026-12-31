// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: VFO B, split i przycisk „⇄ A/B” w oknie i w QSO.

use super::*;
use crate::cat::hamlib::RigState;
use crate::core::i18n::Language;
use std::sync::atomic::Ordering;
use std::time::Duration;

const SWAP_BUTTON: &str = "Exchange the frequencies of VFO A and VFO B. This radio cannot switch reception to the other VFO by a command.";
const SELECT_BUTTON: &str = "Receive on the other VFO (A or B)";
const NO_BUTTON: &str =
    "Unavailable: no radio is connected, or this radio has no command for changing the VFO.";

fn desk() -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app
}

fn on_b(split: bool) -> RigState {
    let mut state = RigState {
        frequency_hz: 14_027_000,
        mode: "CW".to_string(),
        connected: true,
        ..RigState::default()
    };
    state.note_vfo(true);
    state.note_split(split);
    if split {
        state.tx_frequency_hz = Some(14_025_000);
    }
    state
}

fn panel(app: &mut SpLogApp) -> crate::gui::a11y::audit::A11yTree {
    v150_settle(
        &egui::Context::default(),
        app,
        crate::gui::vfo_panel::render_vfo_body,
    )
}

/// Panel podpisuje VFO, na którym radio odbiera, a QSO dostaje jego częstotliwość i emisję.
#[test]
fn v160_7a_the_panel_and_the_contact_follow_the_receiving_vfo() {
    let mut app = desk();
    app.update_cat_state_from_telemetry(on_b(true), false);
    let tree = panel(&mut app);
    for text in ["VFO B (RX):", "14.027 MHz", "VFO A (TX):", "14.025 MHz"] {
        assert!(tree.has_label(text), "{text}: {:?}", tree.label_texts());
    }
    assert_eq!(app.entry.band, "20m");
    assert_eq!(app.entry.mode, "CW");
    assert_eq!(app.cat.rig_state.frequency_hz, 14_027_000);

    // Split bez podanej częstotliwości nadawania: kreska, a nie wyliczona wartość.
    let mut unknown = on_b(true);
    unknown.tx_frequency_hz = None;
    app.update_cat_state_from_telemetry(unknown, false);
    let tree = panel(&mut app);
    assert!(tree.has_label("—"), "{:?}", tree.label_texts());

    // Radio, które nie podaje litery VFO.
    let nameless = RigState {
        frequency_hz: 14_027_000,
        connected: true,
        ..RigState::default()
    };
    app.update_cat_state_from_telemetry(nameless, false);
    assert!(panel(&mut app).has_label("VFO (RX):"));
}

async fn show_after(app: &mut SpLogApp, wait: u64) {
    tokio::time::sleep(Duration::from_millis(wait)).await;
    let snapshot = app.cat.runtime.snapshot();
    app.apply_active_rx_telemetry(&snapshot);
}

/// Napis i komunikat zmieniają się po odpowiedzi radia, a odmowa nie zmienia niczego.
#[tokio::test]
async fn v160_7a_the_vfo_button_reports_what_the_radio_did() {
    let (runtime, rigs) = crate::cat::test_support::scripted_station(&["rig-1"]).await;
    let mut app = desk();
    app.cat.runtime = runtime;
    show_after(&mut app, 250).await;
    assert_eq!(app.cat.rig_state.vfo, "VFOA");
    assert!(panel(&mut app).has_label("VFO A (RX):"));
    app.gui.chrome.status_message = None;

    app.swap_vfo_ab();
    assert_eq!(app.cat.rig_state.vfo, "VFOA", "the radio has not answered");
    assert_eq!(app.gui.chrome.status_message, None);
    show_after(&mut app, 500).await;
    assert_eq!(app.cat.rig_state.vfo, "VFOB");
    let message = app.gui.chrome.status_message.take();
    assert_eq!(message.as_deref(), Some("Active VFO switched to: VFOB"));

    rigs[0].1.refuses_settings.store(true, Ordering::SeqCst);
    app.swap_vfo_ab();
    show_after(&mut app, 500).await;
    assert_eq!(app.cat.rig_state.vfo, "VFOB");
    assert_eq!(app.gui.chrome.status_message, None, "nothing was switched");
    let toasts = app.gui.chrome.toasts.iter();
    let refused = |text: &str| text.starts_with("The radio did not carry out the command");
    assert_eq!(toasts.filter(|toast| refused(&toast.message)).count(), 1);
}

/// Radio, które umie tylko zamianę, ma na przycisku dokładny opis, a bez radia przycisk jest
/// nieaktywny i mówi dlaczego.
#[tokio::test]
async fn v160_7a_the_vfo_button_is_described_exactly() {
    let mut app = desk();
    let tree = panel(&mut app);
    assert!(tree.is_disabled(NO_BUTTON));

    for (id, about, command) in [
        ("rig-1", SELECT_BUTTON, "SetVfo(\"VFOB\")"),
        ("swap-1", SWAP_BUTTON, "SwapVfo"),
    ] {
        let (runtime, rigs) = crate::cat::test_support::scripted_station(&[id]).await;
        let mut app = desk();
        app.cat.runtime = runtime;
        show_after(&mut app, 250).await;
        let tree = panel(&mut app);
        assert!(!tree.is_disabled(about), "{id}");
        app.swap_vfo_ab();
        assert!(
            crate::cat::test_support::wait_for_entry(&rigs[0].1.log, command).await,
            "{id}"
        );
    }
}
