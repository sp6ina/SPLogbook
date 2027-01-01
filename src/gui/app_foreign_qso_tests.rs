// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO z innego komputera i własny spot operatora (`v1.6.0` #7B).

use super::*;
use crate::cluster::telnet::ClusterEvent;
use crate::core::i18n::Language;
use crate::digital::js8call::Js8CallState;
use crate::digital::wsjtx::WsjtxMessage;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::state::ToastSeverity;

const SETTLE: std::time::Duration = std::time::Duration::from_secs(20);
/// Adres z dokumentacji sieci; nie ma go żaden komputer.
const OTHER: &str = "192.0.2.7";

fn logged(call: &str) -> WsjtxMessage {
    WsjtxMessage::QsoLogged {
        id: "WSJT-X".to_string(),
        qso: Box::new(QsoRecord::new(call, "20m", "FT8")),
        from: Some(OTHER.parse().unwrap()),
    }
}

/// `B22`: pierwsze QSO z nowego adresu pyta; zgoda zapisuje czekające i dopisuje adres.
#[test]
fn v160_7b_a_qso_from_another_computer_waits_for_the_answer() {
    for accept in [true, false] {
        let (_dir, mut app) = s7_app();
        for call in ["K1ABC", "K2ABC"] {
            app.digital.wsjtx_tx.send(logged(call)).unwrap();
        }
        app.poll_wsjtx();
        assert!(app.settle_log(SETTLE));
        assert_eq!(app.journal_len(), 0);
        app.answer_foreign_source(OTHER.parse().unwrap(), accept);
        app.poll_wsjtx();
        app.digital.wsjtx_tx.send(logged("K3ABC")).unwrap();
        app.poll_wsjtx();
        app.poll_wsjtx();
        assert!(app.settle_log(SETTLE));
        let (count, list) = if accept { (3, OTHER) } else { (0, "") };
        assert_eq!(app.journal_len(), count, "{accept}");
        assert_eq!(app.config.wsjtx.sources, list);
        assert!(app.digital.foreign.sources.is_empty());
    }
}

/// `D-09-MED-06`: to samo dla JS8Call na innym komputerze.
#[test]
fn v160_7b_a_remote_js8call_asks_too() {
    for (remote, saved) in [(None, 1), (Some(OTHER.parse().unwrap()), 0)] {
        let (_dir, mut app) = s7_app();
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        app.digital.js8call_qso_rx = Some(rx);
        app.digital.js8call_state = Js8CallState {
            remote,
            ..Js8CallState::default()
        };
        tx.send(QsoRecord::new("K1ABC", "20m", "JS8")).unwrap();
        app.poll_js8call();
        assert!(app.settle_log(SETTLE));
        assert_eq!(app.journal_len(), saved);
        assert_eq!(app.digital.foreign.sources.len(), 1 - saved);
    }
}

/// Pytanie i lista w ustawieniach są nazwane w każdym języku.
#[test]
fn v160_7b_the_question_is_named_in_every_language() {
    let (_dir, mut app) = s7_app();
    app.digital.wsjtx_tx.send(logged("K1ABC")).unwrap();
    app.poll_wsjtx();
    for lang in Language::ALL {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut tree = None;
        for _ in 0..3 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::gui::foreign_qso_window::show(ui.ctx(), &app.digital.foreign, lang);
            });
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = A11yTree::from_update(&tree.unwrap());
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        let labels = tree.label_texts().join(" ");
        assert!(
            labels.contains(OTHER) && labels.contains("K1ABC"),
            "{labels}"
        );
    }
}

/// `D-09-MED-05`: „wysłano” dopiero po zapisie do gniazda, a bez połączenia nic nie czeka.
#[test]
fn v160_7b_a_spot_is_reported_as_sent_only_when_it_was_sent() {
    let (_dir, mut app) = s7_app();
    let (tx, mut spots) = tokio::sync::mpsc::unbounded_channel();
    let (events, event_rx) = std::sync::mpsc::channel();
    app.cluster.session.spot_tx = Some(tx);
    app.cluster.event_rx = Some(event_rx);
    let spot = crate::cluster::telnet::parse_dx_spot("DX de SP0TST: 14025.0 K1ABC CW 1415Z");
    let spot = spot.unwrap();
    let last = |app: &SpLogApp| app.gui.chrome.toasts.iter().last().map(|t| t.severity);

    app.send_own_spot(spot.clone());
    assert_eq!(last(&app), Some(ToastSeverity::Error));
    assert!(spots.try_recv().is_err());

    app.cluster.connected = true;
    let before = app.gui.chrome.toasts.iter().count();
    app.send_own_spot(spot);
    assert_eq!(app.gui.chrome.toasts.iter().count(), before, "not yet sent");
    let spot = Box::new(spots.try_recv().unwrap());
    events
        .send(ClusterEvent::OwnSpot { spot, sent: true })
        .unwrap();
    app.poll_cluster_events();
    assert_eq!(last(&app), Some(ToastSeverity::Success));
    assert_eq!(app.cluster.spots[0].dx_call, "K1ABC");
}
