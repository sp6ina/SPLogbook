// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Nieudane włączenie nadawania (`v1.6.0` 7A): radio, które nie potwierdziło nadawania, dostaje
//! `PTT OFF` na każdej drodze zaczętej w oknie. REST i proxy mają takie same testy u siebie.

use super::*;
use crate::cat::routing::RigId;
use crate::cat::test_support::{RigScript, scripted_station};
use crate::cat::tx_arbiter::TxArbiterState;
use crate::core::i18n::Language;
use crate::gui::ptt_input::{PttActionSource, PttDispatchOutcome, PttIntent};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Aplikacja z jednym radiem, które nadaje, ale nie ma odczytu PTT.
async fn silent_desk() -> (SpLogApp, RigId, Arc<RigScript>) {
    let (runtime, mut rigs) = scripted_station(&["rig-1"]).await;
    let (rig_id, script) = rigs.remove(0);
    script.no_ptt_reading.store(true, Ordering::SeqCst);
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::Pl;
    app.cat.runtime = runtime;
    app.cat.connected = true;
    app.ptt.gates = s17a_open_gates();
    (app, rig_id, script)
}

/// Czeka na ON, a potem najwyżej 300 ms na jedno OFF.
async fn expect_off(route: &str, script: &RigScript) {
    for _ in 0..200 {
        if script.ptt_commands(true) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(script.ptt_commands(true), 1, "{route}");
    assert_eq!(script.ptt_commands(false), 1, "{route}");
    assert!(!script.transmits.load(Ordering::SeqCst), "{route}");
}

#[tokio::test]
async fn v160_failed_on_from_the_window_ends_with_ptt_off() {
    let (mut app, _rig, script) = silent_desk().await;
    app.gui.appearance.language = crate::core::i18n::Language::En;
    assert_eq!(
        app.dispatch_ptt(PttActionSource::ScreenButton, PttIntent::RequestOn),
        PttDispatchOutcome::RequestedOn
    );
    expect_off("window", &script).await;
    app.poll_background_notices();
    let shown = app.gui.chrome.toasts.iter().next().expect("a notice");
    assert_eq!(
        shown.message,
        "rig-1: the radio did not confirm transmit. The program sent PTT OFF."
    );
}

#[tokio::test]
async fn v160_failed_on_of_the_voice_keyer_ends_with_ptt_off() {
    let (mut app, _rig, script) = silent_desk().await;
    let message = crate::core::station::VoiceKeyerMessage {
        enabled: true,
        ptt: true,
        ..Default::default()
    };
    crate::gui::voice_keyer::transmit_message(&message, &mut app);
    expect_off("voice keyer", &script).await;
    assert!(app.voice_keyer.tx.begin(true).is_some(), "the task ended");
}

#[tokio::test]
async fn v160_failed_on_of_a_plugin_ends_with_ptt_off() {
    let (app, rig_id, script) = silent_desk().await;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("call.wav");
    // 10 ms ciszy: PCM, mono, 8 kHz, 8 bitów.
    let mut wav = b"RIFF\x74\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x50\0\0\0"
        .to_vec();
    wav.extend([0x80_u8; 80]);
    std::fs::write(&path, wav).unwrap();
    let played =
        crate::gui::app::app_plugins::play_plugin_voice(app.cat.runtime.clone(), rig_id, path)
            .await;
    assert!(played.is_err());
    expect_off("plugin", &script).await;
    assert!(matches!(
        app.cat.runtime.snapshot().tx_state,
        TxArbiterState::Unknown { .. }
    ));
}
