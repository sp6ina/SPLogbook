// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO z innego komputera i własny spot operatora (`v1.6.0` #7B).

use super::*;
use crate::cluster::telnet::ClusterEvent;
use crate::core::i18n::Language;
use crate::digital::js8call::{Js8CallState, Js8Qso};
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
        tx.send(js8_qso(remote, "K1ABC")).unwrap();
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

/// `RG-3-MED-01`: JS8Call rozłączył się, zanim program odebrał QSO; zgoda jest potrzebna dalej.
#[test]
fn v160_7c_a_remote_js8call_asks_also_after_it_disconnects() {
    let (_dir, mut app) = s7_app();
    let (state_tx, state_rx) = std::sync::mpsc::sync_channel(4);
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    app.digital.js8call_state_rx = Some(state_rx);
    app.digital.js8call_qso_rx = Some(rx);
    let remote = Some(OTHER.parse().unwrap());
    app.digital.js8call_state = Js8CallState {
        remote,
        ..Js8CallState::default()
    };
    tx.send(js8_qso(remote, "K1ABC")).unwrap();
    state_tx.send(Js8CallState::default()).unwrap();
    app.poll_js8call();
    assert!(app.settle_log(SETTLE));
    assert_eq!(app.journal_len(), 0);
    assert_eq!(app.digital.foreign.sources.len(), 1);
}

/// `RG-3-MED-02`: osiem adresów bez QSO nie zabiera miejsca temu, który je przysłał, a o QSO,
/// którego program nie dopisze, operator dostaje komunikat.
#[test]
fn v160_7c_addresses_without_contacts_take_no_room() {
    let (_dir, mut app) = s7_app();
    let address = |n: usize| format!("192.0.2.{}", 100 + n).parse().unwrap();
    for n in 0..8 {
        let id = format!("program {n}");
        let address = address(n);
        app.digital
            .wsjtx_tx
            .send(WsjtxMessage::Stranger { id, address })
            .unwrap();
    }
    app.poll_wsjtx();
    app.digital.wsjtx_tx.send(logged("K1ABC")).unwrap();
    app.poll_wsjtx();
    let waiting = |app: &SpLogApp| {
        let sources = app.digital.foreign.sources.iter();
        sources.map(|source| source.waiting.len()).sum::<usize>()
    };
    assert_eq!(waiting(&app), 1);

    app.answer_foreign_source(OTHER.parse().unwrap(), false);
    let before = app.gui.chrome.toasts.iter().count();
    for call in ["K2ABC", "K3ABC", "K4ABC"] {
        app.digital.wsjtx_tx.send(logged(call)).unwrap();
    }
    app.poll_wsjtx();
    assert_eq!(waiting(&app), 0);
    let toasts: Vec<_> = app.gui.chrome.toasts.iter().skip(before).collect();
    assert!(!toasts.is_empty() && toasts.iter().all(|t| t.severity == ToastSeverity::Warning));
}

/// Jedna klatka okien programu. Zwraca polecenia dla głównego okna.
fn closing_frame(app: &mut SpLogApp, closing: bool) -> Vec<egui::ViewportCommand> {
    let ctx = egui::Context::default();
    let mut raw = egui::RawInput::default();
    if closing {
        let root = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
    }
    let mut out = ctx.run_ui(raw, |ui| app.render_advanced_module_windows(ui.ctx()));
    out.textures_delta.clear();
    out.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .clone()
}

/// `RD-3-LOW-02`: program z QSO, które czeka na zgodę, nie zamyka się bez odpowiedzi, a po niej
/// zamyka się sam.
#[test]
fn v160_7c_the_program_does_not_close_while_a_contact_waits_for_the_answer() {
    let (_dir, mut app) = s7_app();
    app.digital.wsjtx_tx.send(logged("K1ABC")).unwrap();
    app.poll_wsjtx();
    let commands = closing_frame(&mut app, true);
    assert!(
        commands.contains(&egui::ViewportCommand::CancelClose),
        "{commands:?}"
    );
    let commands = closing_frame(&mut app, false);
    assert!(
        !commands.contains(&egui::ViewportCommand::Close),
        "{commands:?}"
    );
    app.answer_foreign_source(OTHER.parse().unwrap(), true);
    let commands = closing_frame(&mut app, false);
    assert!(
        commands.contains(&egui::ViewportCommand::Close),
        "{commands:?}"
    );
    let commands = closing_frame(&mut app, true);
    assert!(
        !commands.contains(&egui::ViewportCommand::CancelClose),
        "{commands:?}"
    );
}

/// `RD-3-LOW-02`: QSO przyjęte, ale jeszcze niezapisane, i te z ostatniej chwili trafiają do
/// dziennika przed końcem programu.
#[test]
fn v160_7c_accepted_contacts_are_saved_before_the_program_ends() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = super::change_history::start(dir.path());
    let path = app.paths.active_db_path.clone();
    for n in 0..20 {
        app.digital
            .wsjtx_tx
            .send(logged(&format!("K1A{}", char::from(b'A' + n))))
            .unwrap();
    }
    app.poll_wsjtx();
    app.answer_foreign_source(OTHER.parse().unwrap(), true);
    let mut own = logged("K2ABC");
    if let WsjtxMessage::QsoLogged { from, .. } = &mut own {
        *from = None;
    }
    app.digital.wsjtx_tx.send(own).unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    app.digital.js8call_qso_rx = Some(rx);
    tx.send(js8_qso(None, "K3ABC")).unwrap();
    eframe::App::on_exit(&mut app, None);
    drop(app);
    let db = crate::core::database::LogDatabase::open(&path).unwrap();
    assert_eq!(db.count_all().unwrap(), 22);
}

fn js8_qso(from: Option<std::net::IpAddr>, call: &str) -> Js8Qso {
    let qso = QsoRecord::new(call, "20m", "JS8");
    Js8Qso { from, qso }
}
