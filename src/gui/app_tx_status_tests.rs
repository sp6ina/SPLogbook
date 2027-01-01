// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan nadawania w oknie (`v1.6.0` 5A, `3.14`): wskaźnik, okno stanu TX, OFF i „STOP TX”.

use super::*;
use crate::cat::routing::RigId;
use crate::cat::test_support::{RigScript, key_by_another_client, scripted_station};
use crate::cat::tx_arbiter::{TxArbiterState, TxUnknownReason};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::gui::ptt_input::{PttActionSource, PttDispatchOutcome, PttIntent};
use egui::accesskit::Role;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn text(key: Key) -> &'static str {
    tr(key, Language::Pl)
}

/// Aplikacja ze stacją atrap; pierwsze radio jest aktywną zakładką.
async fn desk(ids: &[&str]) -> (SpLogApp, Vec<(RigId, Arc<RigScript>)>) {
    let (runtime, rigs) = scripted_station(ids).await;
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::Pl;
    app.cat.runtime = runtime;
    app.ptt.gates = s17a_open_gates();
    (app, rigs)
}

fn status_bar(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.render_status_bar(ui);
}

fn tx_window(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::tx_status_window::render_tx_status_window(app, ui.ctx());
}

/// Teksty z komunikatów, które przyszły z zadań w tle.
fn notices(app: &mut SpLogApp) -> String {
    app.poll_background_notices();
    let toasts = app.gui.chrome.toasts.iter();
    toasts
        .map(|t| t.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn set_unknown(app: &SpLogApp, rig: Option<&RigId>) {
    app.cat
        .runtime
        .hub()
        .lock()
        .await
        .tx_arbiter_mut()
        .set_unknown(rig.cloned(), TxUnknownReason::Timeout);
    tokio::time::sleep(Duration::from_millis(250)).await;
}

/// Niezmiennik 7: pasek stanu nazywa każdy z pięciu stanów, a odbiór tylko wtedy, gdy jest
/// znany. „TX nieznany” ma nazwę radia i otwiera okno stanu TX.
#[tokio::test]
async fn v160_status_bar_names_five_transmit_states() {
    use crate::cat::routing::RigCommandId;
    type Step = fn(&mut crate::cat::tx_arbiter::TxArbiter, RigId, RigCommandId);
    let (mut app, rigs) = desk(&["rig-1", "rig-2"]).await;
    let rig = rigs[1].0.clone();
    let ctx = egui::Context::default();
    let receive = format!("{} · RX", text(key::TX_STATE_RECEIVE));
    let labels = |app: &mut SpLogApp| {
        let tree = v150_settle(&ctx, app, status_bar);
        (tree.label_texts(), tree.names_with_role(Role::Button))
    };
    assert!(labels(&mut app).0.contains(&receive));

    let command_id = RigCommandId::new(900);
    let steps: [(Step, Key); 3] = [
        (
            |arbiter, rig, id| arbiter.begin_request(rig, id).unwrap(),
            key::TX_STATE_KEYING,
        ),
        (
            |arbiter, rig, id| arbiter.confirm_tx(&rig, id).unwrap(),
            key::TX_STATE_TRANSMIT,
        ),
        (
            |arbiter, rig, id| arbiter.begin_release(&rig, id).unwrap(),
            key::TX_STATE_RELEASING,
        ),
    ];
    for (step, name) in steps {
        step(
            app.cat.runtime.hub().lock().await.tx_arbiter_mut(),
            rig.clone(),
            command_id,
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
        let (shown, _) = labels(&mut app);
        assert!(
            shown
                .iter()
                .any(|l| l.starts_with(text(name)) && l.ends_with("rig-2")),
            "{shown:?}"
        );
        assert!(!shown.contains(&receive), "{shown:?}");
    }

    set_unknown(&app, Some(&rig)).await;
    let (shown, buttons) = labels(&mut app);
    assert!(!shown.contains(&receive), "{shown:?}");
    let unknown = format!("{}: rig-2", text(key::TX_STATE_UNKNOWN));
    assert!(buttons.contains(&unknown), "{buttons:?}");
    assert!(!app.cat.tx_window.is_open());
    let _ = v150_click(&ctx, &mut app, status_bar, &unknown);
    assert!(app.cat.tx_window.is_open());
}

/// Nadawanie z mikrofonu widać jako nadawanie, a radio, które zamilkło w jego trakcie, jest
/// nieznane. Żądanie czekające na hub to włączanie, nie odbiór.
#[tokio::test]
async fn v160_transmission_seen_only_on_the_radio_is_shown() {
    use crate::gui::tx_status::TxShown;
    let (app, rigs) = desk(&["rig-1", "rig-2"]).await;
    assert_eq!(app.tx_shown(), TxShown::Receive);
    let pending = app.cat.runtime.hold_pending_tx_request();
    assert_eq!(app.tx_shown(), TxShown::Keying(None));
    drop(pending);
    rigs[1].1.transmits.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.tx_shown(), TxShown::Transmit(Some(rigs[1].0.clone())));

    let mut snapshot = app.cat.runtime.snapshot();
    let session = snapshot.rigs.get_mut(&rigs[1].0).unwrap();
    session.lifecycle = crate::cat::service::RigServiceState::Degraded;
    session.freshness = crate::cat::service::StateFreshness::Stale;
    assert_eq!(
        TxShown::of(&snapshot, false, false),
        TxShown::Unknown(Some(rigs[1].0.clone()))
    );
}

/// OFF z okna i ze skrótu idzie do radia, które nadaje, a nie do aktywnej zakładki.
#[tokio::test]
async fn v160_ptt_off_goes_to_the_transmitting_rig_not_the_active_tab() {
    for source in [
        PttActionSource::KeyboardShortcut,
        PttActionSource::ScreenButton,
        PttActionSource::CommandPalette,
    ] {
        let (mut app, rigs) = desk(&["rig-1", "rig-2"]).await;
        // PTT ON z REST na radiu, którego zakładka nie jest aktywna.
        key_by_another_client(&app.cat.runtime, &rigs[1].0).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        let outcome = app.dispatch_ptt(source, PttIntent::RequestOff);
        assert_eq!(outcome, PttDispatchOutcome::RequestedOff);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(rigs[1].1.ptt_commands(false), 1, "{source:?}");
        assert_eq!(rigs[0].1.ptt_commands(false), 0, "{source:?}");
        assert_eq!(app.cat.runtime.snapshot().tx_state, TxArbiterState::Idle);
        assert_eq!(notices(&mut app), "");
    }
}

/// Radio, które nie potwierdza odbioru po OFF, jest nazwane w komunikacie.
#[tokio::test]
async fn v160_unconfirmed_ptt_off_is_visible() {
    let (mut app, rigs) = desk(&["rig-1"]).await;
    key_by_another_client(&app.cat.runtime, &rigs[0].0).await;
    rigs[0].1.stuck.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(250)).await;
    let _ = app.dispatch_ptt(PttActionSource::ScreenButton, PttIntent::RequestOff);
    tokio::time::sleep(Duration::from_millis(3500)).await;
    let shown = notices(&mut app);
    assert!(
        shown.contains("rig-1") && shown.contains("PTT OFF"),
        "{shown}"
    );
}

/// Dwa kroki okna: OFF jest pierwszy, a potwierdzenie działa dopiero po nim i tylko dla radia
/// bez odczytu PTT.
#[tokio::test]
async fn v160_tx_window_unlocks_in_two_steps() {
    let (mut app, rigs) = desk(&["rig-1", "rig-2"]).await;
    let (rig, script) = &rigs[1];
    script.no_ptt_reading.store(true, Ordering::SeqCst);
    set_unknown(&app, Some(rig)).await;
    app.cat.tx_window.open();
    let ctx = egui::Context::default();
    let (send, confirm) = (text(key::TX_STATUS_SEND_OFF), text(key::TX_STATUS_CONFIRM));

    let _ = v150_click(&ctx, &mut app, tx_window, confirm);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        matches!(
            app.cat.runtime.snapshot().tx_state,
            TxArbiterState::Unknown { .. }
        ),
        "the second step is closed before PTT OFF"
    );

    let _ = v150_click(&ctx, &mut app, tx_window, send);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(script.ptt_commands(false), 1);
    assert_eq!(rigs[0].1.ptt_commands(false), 0);
    let tree = v150_settle(&ctx, &mut app, tx_window);
    let advice = text(key::TX_STATUS_OPERATOR_STEP).to_string();
    let regions = tree.live_regions();
    assert!(regions.iter().any(|r| r.2 == advice), "{regions:?}");

    let _ = v150_click(&ctx, &mut app, tx_window, confirm);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(app.cat.runtime.snapshot().tx_state, TxArbiterState::Idle);
    assert_eq!(app.cat.runtime.snapshot().tx.journal.len(), 1);
}

/// Radio z odczytem PTT: pierwszy krok zdejmuje blokadę bez dalszych pytań.
#[tokio::test]
async fn v160_tx_window_first_step_is_enough_for_a_radio_that_answers() {
    let (mut app, rigs) = desk(&["rig-1"]).await;
    set_unknown(&app, Some(&rigs[0].0)).await;
    app.cat.tx_window.open();
    let ctx = egui::Context::default();
    let send = text(key::TX_STATUS_SEND_OFF);
    let _ = v150_click(&ctx, &mut app, tx_window, send);
    tokio::time::sleep(Duration::from_millis(800)).await;
    let snapshot = app.cat.runtime.snapshot();
    assert_eq!(snapshot.tx_state, TxArbiterState::Idle);
    assert_eq!(snapshot.tx.journal, []);
}

/// Okno ma nazwy wszystkich kontrolek w każdym języku i nie zamyka żadnej drogi OFF.
#[tokio::test]
async fn v160_tx_window_is_named_and_not_modal() {
    let (mut app, rigs) = desk(&["rig-1", "rig-2"]).await;
    app.cat.tx_window.open();
    for unknown in [None, Some(Some(&rigs[0].0)), Some(None)] {
        if let Some(rig) = unknown {
            set_unknown(&app, rig).await;
        }
        for lang in Language::ALL {
            app.gui.appearance.language = lang;
            let ctx = egui::Context::default();
            let tree = v150_settle(&ctx, &mut app, tx_window);
            assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        }
    }
    assert!(!app.any_modal_open());
}

/// „STOP TX” działa przy fokusie w polu tekstu, otwartym oknie i zamkniętych bramkach, na
/// każdym radiu, które nadaje, i zatrzymuje też WSJT-X.
#[tokio::test]
async fn v160_stop_tx_has_no_gate_and_stops_everything() {
    let (mut app, rigs) = desk(&["rig-1", "rig-2", "rig-3"]).await;
    key_by_another_client(&app.cat.runtime, &rigs[1].0).await;
    rigs[2].1.transmits.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.ptt.gates = crate::gui::state::PttUiState::default().gates;
    app.gui.windows.show_cat_settings_window = true;
    assert!(app.ptt.gates.modal_open && app.ptt.gates.text_editing);
    let ctx = egui::Context::default();
    let name = text(key::CMD_TX_STOP);
    let _ = v150_click(&ctx, &mut app, status_bar, name);
    assert_eq!(app.ptt.last_outcome, Some(PttDispatchOutcome::RequestedOff));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(rigs[0].1.ptt_commands(false), 0);
    assert_eq!(rigs[1].1.ptt_commands(false), 1);
    assert_eq!(rigs[2].1.ptt_commands(false), 1);
    assert_eq!(notices(&mut app), text(key::TX_STOP_STOPPING));
    app.poll_stop_watch(std::time::Instant::now());
    assert_eq!(notices(&mut app), text(key::TX_STOP_DONE));
}

/// Zamiar „STOP” umie tylko wyłączać, a paleta ma go jako osobne polecenie bez klawisza.
#[tokio::test]
async fn v160_stop_tx_from_the_palette_halts_wsjtx() {
    let (_dir, mut app, mut rx) = s8_app();
    s8_feed(&mut app, vec![s8_status("WSJT-X", 14_074_000)]);
    let command = crate::gui::command_palette::COMMANDS
        .iter()
        .find(|command| command.label_key == key::CMD_TX_STOP)
        .expect("the palette has the stop command");
    assert!(command.action.is_none(), "no key is assigned");
    (command.run)(&mut app);
    let sent = s8_sent(&mut rx);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].is_halt());
}

/// Aktywne radio bez nadajnika nie zamyka przycisku OFF, gdy nadaje inne radio.
#[tokio::test]
async fn v160_tx_off_button_works_while_a_receiver_is_active() {
    let (mut app, rigs) = desk(&["rx-1", "rig-2"]).await;
    let vfo: V150View = |app, ui| crate::gui::vfo_panel::render_vfo_body(app, ui);
    let ctx = egui::Context::default();
    key_by_another_client(&app.cat.runtime, &rigs[1].0).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let _ = v150_click(&ctx, &mut app, vfo, "TX OFF");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(rigs[1].1.ptt_commands(false), 1);
}

/// Przyciski PTT są w całości widoczne w wąskim panelu VFO i nie zmieniają miejsca, w każdym
/// języku i stanie, także przy długiej nazwie radia. Pasek stanu zostawia miejsce na „STOP TX”.
#[tokio::test]
async fn v160_ptt_buttons_are_never_covered() {
    const NARROW: f32 = 420.0;
    let long = "Radio-w-szafie-na-poddaszu-z-dlugim-opisem-stanowiska-numer-2";
    let (mut app, rigs) = desk(&["rig-1", long]).await;
    let arbiter_at = |step: usize, arbiter: &mut crate::cat::tx_arbiter::TxArbiter| {
        let id = crate::cat::routing::RigCommandId::new(900);
        match step {
            0 => {}
            1 => arbiter.begin_request(rigs[1].0.clone(), id).unwrap(),
            2 => arbiter.confirm_owned(&rigs[1].0, id).unwrap(),
            3 => arbiter.begin_release(&rigs[1].0, id).unwrap(),
            _ => arbiter.set_unknown(Some(rigs[1].0.clone()), TxUnknownReason::Timeout),
        }
    };
    let panel: V150View = |app, ui| {
        ui.set_max_width(NARROW);
        crate::gui::vfo_panel::render_vfo_body(app, ui);
    };
    let mut places = std::collections::HashMap::new();
    for step in 0..5 {
        arbiter_at(step, app.cat.runtime.hub().lock().await.tx_arbiter_mut());
        tokio::time::sleep(Duration::from_millis(250)).await;
        for lang in Language::ALL {
            app.gui.appearance.language = lang;
            let ctx = egui::Context::default();
            let tree = v150_settle(&ctx, &mut app, panel);
            let gear = tr(key::CAT_SETTINGS_TOOLTIP, lang);
            let rects = ["TX ON", "TX OFF", gear].map(|name| (name, tree.rect_of(name)));
            for (index, (name, rect)) in rects.iter().enumerate() {
                let place = *places.entry((format!("{lang:?}"), *name)).or_insert(*rect);
                assert_eq!(*rect, place, "{lang:?}, step {step}: {name} moved");
                assert!(
                    rect.min.x >= 0.0 && rect.max.x <= NARROW + 16.0,
                    "{lang:?}, step {step}: {name} is cut: {rect:?}"
                );
                for (other, covering) in &rects[index + 1..] {
                    assert!(
                        !rect.shrink(0.5).intersects(covering.shrink(0.5)),
                        "{lang:?}, step {step}: {other} covers {name}"
                    );
                }
            }
            let tree = v150_settle(&ctx, &mut app, status_bar);
            let states = tree.label_texts().into_iter();
            let states = states.chain(tree.names_with_role(Role::Button));
            let shown: Vec<_> = states.filter(|text| text.contains("Radio-w")).collect();
            assert!(
                shown.iter().all(|text| text.chars().count() <= 60),
                "{shown:?}"
            );
            assert_eq!(shown.is_empty(), step == 0, "{lang:?}, step {step}");
        }
    }
}

/// Okno ustawień CAT podaje przyczynę stanu nieznanego w języku okna.
#[tokio::test]
async fn v160_cat_settings_name_the_reason_in_the_chosen_language() {
    let (app, rigs) = desk(&["rig-1"]).await;
    set_unknown(&app, Some(&rigs[0].0)).await;
    let snapshot = app.cat.runtime.snapshot();
    let TxArbiterState::Unknown { reason, .. } = &snapshot.tx_state else {
        panic!("{:?}", snapshot.tx_state);
    };
    for lang in Language::ALL {
        let shown = crate::gui::cat_settings::tx_unknown_text(reason, lang);
        assert!(
            shown.contains(tr(key::TX_STATUS_REASON_TIMEOUT, lang)),
            "{shown}"
        );
        assert!(!shown.contains(&reason.to_string()), "{shown}");
    }
}

fn stop(app: &mut SpLogApp) {
    app.gui.chrome.toasts = crate::gui::state::toast::ToastQueue::default();
    app.stop_transmission(PttActionSource::ScreenButton);
}

/// Klucz CW, który nie potwierdził końca, nie jest „zatrzymany”: najpierw „zatrzymuję…”, po
/// limicie ostrzeżenie z nazwą radia, a po potwierdzeniu dopiero sukces (`RG-1-MED-03`).
#[tokio::test]
async fn v160_7c_stop_is_done_only_when_the_keyer_confirms_it() {
    let (mut app, rigs) = desk(&["rig-1"]).await;
    for confirms in [false, true] {
        app.gui.dialogs.cw_terminal_dialog.cw_lease_rig = Some(rigs[0].0.clone());
        stop(&mut app);
        // `abort_cw` bez klucza oddaje dzierżawę od razu; ten klucz jeszcze nie odpowiedział.
        app.gui.dialogs.cw_terminal_dialog.cw_lease_rig = Some(rigs[0].0.clone());
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = std::time::Instant::now();
        app.poll_stop_watch(now);
        assert_eq!(notices(&mut app), text(key::TX_STOP_STOPPING));
        if confirms {
            app.gui.dialogs.cw_terminal_dialog.cw_lease_rig = None;
            app.poll_stop_watch(now);
            assert_eq!(notices(&mut app), text(key::TX_STOP_DONE));
        } else {
            app.poll_stop_watch(now + Duration::from_secs(5));
            let warning = Msg::new(key::TX_STOP_UNCONFIRMED).arg("who", "CW (rig-1)");
            assert_eq!(notices(&mut app), warning.text(Language::Pl));
        }
        assert!(app.cat.stop_watch.is_none());
    }
}

/// WSJT-X, które dalej nadaje, nie jest „zatrzymane”, a ostrzeżenie podaje jego nazwę raz.
#[tokio::test]
async fn v160_7c_stop_is_done_only_when_wsjtx_confirms_it() {
    let (_dir, mut app, _rx) = s8_app();
    app.gui.appearance.language = Language::Pl;
    let (runtime, _rigs) = scripted_station(&["rig-1"]).await;
    app.cat.runtime = runtime;
    let status = |transmitting: bool| {
        let WsjtxMessage::Status(mut status) = s8_status("JTDX", 14_074_000) else {
            unreachable!()
        };
        status.tx_enabled = transmitting;
        status.transmitting = transmitting;
        WsjtxMessage::Status(status)
    };
    for stops in [false, true] {
        s8_feed(&mut app, vec![status(true)]);
        stop(&mut app);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = std::time::Instant::now();
        app.follow_wsjtx_commands(now);
        app.poll_stop_watch(now);
        assert_eq!(notices(&mut app), text(key::TX_STOP_STOPPING));
        if stops {
            s8_feed(&mut app, vec![status(false)]);
        }
        let later = now + Duration::from_secs(5);
        app.follow_wsjtx_commands(later);
        app.poll_stop_watch(later);
        let expected = if stops {
            text(key::TX_STOP_DONE).to_string()
        } else {
            let failed = Msg::new(key::WSJTX_HALT_FAILED).arg("id", "JTDX");
            failed.text(Language::Pl)
        };
        assert_eq!(notices(&mut app), expected);
    }
}
