// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Potwierdzenie odbioru przez operatora (`3.14`) i „STOP nadawania”: atrapy w pamięci.

use crate::cat::frame_log::FrameDirection;
use crate::cat::hub::RigHubError;
use crate::cat::routing::RigId;
use crate::cat::runtime::{CatRuntime, CatRuntimeError};
use crate::cat::test_support::{RigScript, scripted_station};
use crate::cat::tx_arbiter::{
    OperatorRxConfirmation, TxArbiterError, TxArbiterState, TxUnknownReason,
};
use crate::cat::tx_insight::{TxJournalKind, TxReading, TxUnknownInfo};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(3);

/// Stan `Unknown` w huba, bez czekania na migawkę okna.
async fn unknown(runtime: &CatRuntime) -> TxUnknownInfo {
    let hub = runtime.hub().lock().await;
    hub.snapshot().tx.unknown.expect("the TX state is unknown")
}

async fn tx_state(runtime: &CatRuntime) -> TxArbiterState {
    runtime.hub().lock().await.tx_arbiter().state().clone()
}

async fn confirm(
    runtime: &CatRuntime,
    rigs: &[&RigId],
    generation: u64,
) -> Result<(), CatRuntimeError> {
    let confirmation = OperatorRxConfirmation {
        rigs: rigs.iter().map(|rig| (*rig).clone()).collect(),
        generation,
    };
    runtime
        .confirm_receive_by_operator(confirmation)
        .await
        .unwrap()
}

fn arbiter_error(result: Result<(), CatRuntimeError>) -> TxArbiterError {
    match result {
        Err(CatRuntimeError::Hub(RigHubError::TxArbiter(error))) => error,
        other => panic!("expected a refusal of the arbiter, got {other:?}"),
    }
}

/// Jedno radio, które nie ma odczytu PTT, po PTT ON z programu.
async fn keyed_silent_rig() -> (CatRuntime, RigId, Arc<RigScript>) {
    keyed_rig(false).await
}

/// Jak [`keyed_silent_rig`]; `stuck`: radio nie reaguje na `PTT OFF`, także na to, które
/// program wysyła sam po niepotwierdzonym ON.
async fn keyed_rig(stuck: bool) -> (CatRuntime, RigId, Arc<RigScript>) {
    let (runtime, mut rigs) = scripted_station(&["rig-1"]).await;
    let (rig_id, script) = rigs.remove(0);
    script.stuck.store(stuck, Ordering::SeqCst);
    script.no_ptt_reading.store(true, Ordering::SeqCst);
    assert!(
        runtime
            .request_tx_confirmed(rig_id.clone(), LIMIT)
            .await
            .is_err(),
        "nobody confirmed the transmission"
    );
    (runtime, rig_id, script)
}

/// Radio bez odczytu PTT: potwierdzenie działa dopiero po próbie OFF, jeden raz, nie zmienia
/// stanu radia i zostawia wpis z godziną.
#[tokio::test(start_paused = true)]
async fn v160_operator_confirms_receive_once_and_only_after_an_off() {
    // `Unknown`, w którym radio nie dostało jeszcze OFF: po nieudanym ON program wysyła je sam.
    let (runtime, mut rigs) = scripted_station(&["rig-1"]).await;
    let (rig_id, script) = rigs.remove(0);
    script.no_ptt_reading.store(true, Ordering::SeqCst);
    runtime
        .hub()
        .lock()
        .await
        .tx_arbiter_mut()
        .set_unknown(Some(rig_id.clone()), TxUnknownReason::TransportLoss);
    tokio::time::sleep(Duration::from_millis(300)).await;
    runtime.frame_logs().set_enabled(true);
    let info = unknown(&runtime).await;
    assert!(!info.needs_operator());
    let refused = arbiter_error(confirm(&runtime, &[&rig_id], info.generation).await);
    assert!(matches!(refused, TxArbiterError::ResyncFailed(_)));
    assert_eq!(script.ptt_commands(false), 0);

    assert!(
        runtime
            .release_tx_confirmed(rig_id.clone(), LIMIT)
            .await
            .is_err(),
        "OFF without a reading does not remove the block"
    );
    let info = unknown(&runtime).await;
    assert!(info.needs_operator(), "{info:?}");
    let reported_ptt = runtime.snapshot().rigs[&rig_id].state.clone().unwrap().ptt;
    confirm(&runtime, &[&rig_id], info.generation)
        .await
        .unwrap();
    assert_eq!(tx_state(&runtime).await, TxArbiterState::Idle);
    let snapshot = runtime.hub().lock().await.snapshot();
    assert_eq!(
        snapshot.rigs[&rig_id].state.clone().unwrap().ptt,
        reported_ptt
    );
    assert_eq!(snapshot.tx.unknown, None);
    assert_eq!(snapshot.tx.journal.len(), 1);
    assert_eq!(snapshot.tx.journal[0].rig_id, rig_id);
    assert_eq!(
        snapshot.tx.journal[0].kind,
        TxJournalKind::OperatorConfirmedReceive
    );
    let logged = runtime.frame_logs().snapshot().rigs[0]
        .entries
        .iter()
        .filter(|entry| {
            entry.direction == FrameDirection::Event && entry.text.contains("operator confirmed")
        })
        .count();
    assert_eq!(logged, 1);

    // To samo potwierdzenie nie działa drugi raz: ani w `Idle`, ani po następnym ON.
    assert!(
        confirm(&runtime, &[&rig_id], info.generation)
            .await
            .is_err()
    );
    let _ = runtime.request_tx_confirmed(rig_id.clone(), LIMIT).await;
    let _ = runtime.release_tx_confirmed(rig_id.clone(), LIMIT).await;
    assert!(
        confirm(&runtime, &[&rig_id], info.generation)
            .await
            .is_err()
    );
    assert!(matches!(
        tx_state(&runtime).await,
        TxArbiterState::Unknown { .. }
    ));
}

/// Po potwierdzeniu watchdog nie wraca do nadawania, które operator uznał za zakończone.
#[tokio::test(start_paused = true)]
async fn v160_confirmed_receive_ends_the_watchdog() {
    let (runtime, rig_id, script) = keyed_silent_rig().await;
    let _ = runtime.release_tx_confirmed(rig_id.clone(), LIMIT).await;
    let info = unknown(&runtime).await;
    confirm(&runtime, &[&rig_id], info.generation)
        .await
        .unwrap();
    let sent = script.ptt_commands(false);
    tokio::time::sleep(Duration::from_secs(400)).await;
    assert_eq!(script.ptt_commands(false), sent);
    assert_eq!(tx_state(&runtime).await, TxArbiterState::Idle);
}

/// Świeży RX po OFF zdejmuje blokadę bez operatora i bez wpisu o jego decyzji.
#[tokio::test(start_paused = true)]
async fn v160_a_fresh_reading_needs_no_operator() {
    let (runtime, rig_id, script) = keyed_silent_rig().await;
    script.no_ptt_reading.store(false, Ordering::SeqCst);
    runtime
        .release_tx_confirmed(rig_id, LIMIT)
        .await
        .expect("the radio answered that it receives");
    let snapshot = runtime.hub().lock().await.snapshot();
    assert_eq!(snapshot.tx_state, TxArbiterState::Idle);
    assert_eq!(snapshot.tx.unknown, None);
    assert_eq!(snapshot.tx.journal, []);
}

/// Radio, które po OFF dalej zgłasza nadawanie: operator nie może temu zaprzeczyć.
#[tokio::test(start_paused = true)]
async fn v160_operator_cannot_confirm_against_a_tx_reading() {
    let (runtime, rig_id, script) = keyed_rig(true).await;
    script.no_ptt_reading.store(false, Ordering::SeqCst);
    assert!(
        runtime
            .release_tx_confirmed(rig_id.clone(), LIMIT)
            .await
            .is_err()
    );
    let info = unknown(&runtime).await;
    assert!(matches!(info.suspects[0].reading, TxReading::Transmit(_)));
    assert!(!info.needs_operator());
    let refused = arbiter_error(confirm(&runtime, &[&rig_id], info.generation).await);
    assert_eq!(refused, TxArbiterError::ExternalTransmitActive { rig_id });
}

/// Żądanie w toku, zmieniony stan i inne radio odrzucają potwierdzenie.
#[tokio::test(start_paused = true)]
async fn v160_operator_confirms_only_what_the_window_showed() {
    let (runtime, rig_id, _script) = keyed_silent_rig().await;
    let _ = runtime.release_tx_confirmed(rig_id.clone(), LIMIT).await;
    let info = unknown(&runtime).await;

    let pending = runtime.hold_pending_tx_request();
    let refused = arbiter_error(confirm(&runtime, &[&rig_id], info.generation).await);
    assert!(matches!(refused, TxArbiterError::AlreadyRequesting { .. }));
    drop(pending);

    let other = RigId::new("rig-2").unwrap();
    for rigs in [vec![&other], vec![&rig_id, &other], vec![]] {
        assert!(confirm(&runtime, &rigs, info.generation).await.is_err());
    }
    // Stan zmienił się, choć nadal jest `Unknown` tego samego radia.
    runtime
        .hub()
        .lock()
        .await
        .tx_arbiter_mut()
        .set_unknown(Some(rig_id.clone()), TxUnknownReason::TransportLoss);
    assert!(
        confirm(&runtime, &[&rig_id], info.generation)
            .await
            .is_err()
    );
    let now = unknown(&runtime).await;
    confirm(&runtime, &[&rig_id], now.generation).await.unwrap();
}

/// `Unknown` bez wskazanego radia: potwierdzone musi być każde radio z nadajnikiem, a milczenie
/// jednego radia nie zawęża stanu do niego.
#[tokio::test(start_paused = true)]
async fn v160_unknown_without_a_rig_needs_every_transmitter() {
    let (runtime, rigs) = scripted_station(&["rig-1", "rig-2"]).await;
    for (_, script) in &rigs {
        script.no_ptt_reading.store(true, Ordering::SeqCst);
    }
    runtime
        .hub()
        .lock()
        .await
        .tx_arbiter_mut()
        .set_unknown(None, TxUnknownReason::Timeout);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (a, b) = (&rigs[0].0, &rigs[1].0);
    assert!(
        runtime
            .release_tx_confirmed(a.clone(), LIMIT)
            .await
            .is_err()
    );
    let info = unknown(&runtime).await;
    assert_eq!(info.suspects.len(), 2);
    assert!(!info.needs_operator(), "rig-2 did not get PTT OFF yet");
    assert!(confirm(&runtime, &[a, b], info.generation).await.is_err());

    assert!(
        runtime
            .release_tx_confirmed(b.clone(), LIMIT)
            .await
            .is_err()
    );
    let info = unknown(&runtime).await;
    assert!(info.needs_operator());
    assert!(confirm(&runtime, &[a], info.generation).await.is_err());
    assert!(confirm(&runtime, &[b], info.generation).await.is_err());
    confirm(&runtime, &[a, b], info.generation).await.unwrap();
    assert_eq!(tx_state(&runtime).await, TxArbiterState::Idle);
}

/// Nieudane kolejne OFF nie przesuwa chwili, od której stan jest nieznany.
#[tokio::test(start_paused = true)]
async fn v160_unknown_keeps_its_start_across_failed_offs() {
    let (runtime, rig_id, script) = keyed_rig(true).await;
    let since = unknown(&runtime).await.since;
    script.no_ptt_reading.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = runtime.release_tx_confirmed(rig_id.clone(), LIMIT).await;
        assert_eq!(unknown(&runtime).await.since, since);
    }
}

/// „STOP nadawania”: radio nadające z programu i radio nadające z mikrofonu dostają OFF, a
/// radio, które odbiera, nie dostaje nic. ON czekające na hub traci ważność.
#[tokio::test(start_paused = true)]
async fn v160_stop_transmission_reaches_every_transmitting_rig_and_no_other() {
    let (runtime, rigs) = scripted_station(&["rig-1", "rig-2", "rig-3"]).await;
    runtime
        .request_tx_confirmed(rigs[1].0.clone(), LIMIT)
        .await
        .unwrap();
    rigs[2].1.transmits.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let hub = runtime.hub().lock().await;
    let waiting = tokio::spawn(runtime.request_tx_confirmed(rigs[0].0.clone(), LIMIT));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let stop = runtime.stop_transmission(LIMIT);
    tokio::time::sleep(Duration::from_millis(100)).await;
    // OFF wychodzi także wtedy, gdy hub jest zajęty.
    assert_eq!(rigs[1].1.ptt_commands(false), 1);
    assert_eq!(rigs[2].1.ptt_commands(false), 1);
    drop(hub);
    let failed = stop.await.unwrap();
    assert_eq!(failed.len(), 0, "{failed:?}");
    assert!(waiting.await.unwrap().is_err(), "the waiting ON is void");
    assert_eq!(rigs[0].1.ptt_commands(true), 0);
    assert_eq!(rigs[0].1.ptt_commands(false), 0);
    assert_eq!(tx_state(&runtime).await, TxArbiterState::Idle);
}

/// Radio, którego OFF z programu nie zatrzymuje (mikrofon przy radiu), jest nazwane.
#[tokio::test(start_paused = true)]
async fn v160_stop_transmission_names_a_rig_that_keeps_transmitting() {
    let (runtime, rigs) = scripted_station(&["rig-1", "rig-2"]).await;
    rigs[1].1.transmits.store(true, Ordering::SeqCst);
    rigs[1].1.stuck.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let failed = runtime.stop_transmission(LIMIT).await.unwrap();
    let names: Vec<&RigId> = failed.iter().map(|(rig_id, _)| rig_id).collect();
    assert_eq!(names, [&rigs[1].0]);
}
