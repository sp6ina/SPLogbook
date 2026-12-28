// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: nadawanie telegrafii podlega tym samym zasadom co PTT (niezmiennik 9).
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radio to atrapa w pamięci, a zegar Tokio
//! jest sterowany.

use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use splogbook::cat::hub::{RigHub, RigHubError};
use splogbook::cat::morse::estimated_duration;
use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use splogbook::cat::routing::RigId;
use splogbook::cat::runtime::{CatRuntime, CatRuntimeError};
use splogbook::cat::service::{RigService, RigServiceState};
use splogbook::cat::tx_arbiter::{TxArbiterError, TxArbiterState};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::time::Instant;

const LIMIT: Duration = Duration::from_millis(200);
/// Od błędu do zatrzymania w radiu.
const STOP_LIMIT: Duration = Duration::from_millis(300);
const WPM: u8 = 20;
const TEXT: &str = "CQ CQ CQ DE SP6INA SP6INA TEST K";

/// Co robi radio po `SendCw`. W każdym przypadku zaczyna nadawać.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CwAnswer {
    #[default]
    Works,
    Silent,
    Fails,
}

#[derive(Debug, Default)]
struct Radio {
    log: Vec<(Instant, String)>,
    /// Do kiedy radio nadaje tekst z bufora.
    keying_until: Option<Instant>,
    /// Nadawanie z mikrofonu albo z PTT.
    ptt: bool,
    cw: CwAnswer,
    no_reading: bool,
    link_down: bool,
}

impl Radio {
    fn transmits(&self) -> bool {
        self.ptt
            || self
                .keying_until
                .is_some_and(|until| until > Instant::now())
    }
}

type Shared = Arc<Mutex<Radio>>;

fn radio(shared: &Shared) -> std::sync::MutexGuard<'_, Radio> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn count(shared: &Shared, prefix: &str) -> usize {
    let rig = radio(shared);
    rig.log
        .iter()
        .filter(|(_, c)| c.starts_with(prefix))
        .count()
}

fn first(shared: &Shared, prefix: &str) -> Option<Instant> {
    let rig = radio(shared);
    let mut log = rig.log.iter();
    log.find(|(_, c)| c.starts_with(prefix)).map(|(at, _)| *at)
}

struct FakeRig(Shared);

impl RigBackend for FakeRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Tci
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        let down = radio(&self.0).link_down;
        Box::pin(std::future::ready(if down {
            Err(RigError::NotConnected)
        } else {
            Ok(())
        }))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        let rig = radio(&self.0);
        Box::pin(std::future::ready(if rig.link_down {
            Err(RigError::NotConnected)
        } else {
            Ok(RigState {
                frequency_hz: 14_025_000,
                ptt: rig.transmits(),
                connected: true,
                ..Default::default()
            })
        }))
    }
    fn ptt_reading_fresh(&self) -> bool {
        !radio(&self.0).no_reading
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        let silent = {
            let mut rig = radio(&self.0);
            if rig.link_down {
                return Box::pin(std::future::ready(Err(RigError::NotConnected)));
            }
            let now = Instant::now();
            rig.log.push((now, format!("{command:?}")));
            match command {
                RigCommand::SetPtt(on) => rig.ptt = *on,
                RigCommand::StopCw => rig.keying_until = None,
                RigCommand::SendCw(text) => {
                    let from = rig.keying_until.map_or(now, |until| until.max(now));
                    rig.keying_until = Some(from + estimated_duration(text, WPM));
                    if rig.cw == CwAnswer::Fails {
                        return Box::pin(std::future::ready(Err(RigError::NotConnected)));
                    }
                }
                _ => {}
            }
            matches!(command, RigCommand::SendCw(_)) && rig.cw == CwAnswer::Silent
        };
        Box::pin(async move {
            if silent {
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }
}

struct Station {
    runtime: CatRuntime,
    rigs: Vec<(RigId, Shared)>,
}

/// Radia z limitem nadawania `limit`, które przyjęły prędkość [`WPM`].
async fn station(ids: &[&str], limit: Duration) -> Station {
    let mut hub = RigHub::new();
    let mut rigs = Vec::new();
    for id in ids {
        let rig_id = RigId::new(*id).expect("valid rig id");
        let shared = Shared::default();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(FakeRig(Arc::clone(&shared))),
            Duration::from_millis(50),
        );
        handle.attach_join_handle(tokio::spawn(service.with_tx_watchdog(limit).run()));
        while handle.snapshot().lifecycle != RigServiceState::Ready {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        hub.register_rig(rig_id.clone(), handle).expect("register");
        rigs.push((rig_id, shared));
    }
    let runtime = CatRuntime::with_hub(hub);
    for (rig_id, shared) in &rigs {
        runtime
            .execute_cmd_for_rig(rig_id.clone(), RigCommand::SetCwSpeed(WPM), LIMIT)
            .await
            .expect("speed accepted");
        radio(shared).log.clear();
    }
    Station { runtime, rigs }
}

const LONG: Duration = Duration::from_secs(600);

async fn send(station: &Station, rig: usize, text: &str) -> Result<(), CatRuntimeError> {
    let rig_id = station.rigs[rig].0.clone();
    station
        .runtime
        .execute_cmd_for_rig(rig_id, RigCommand::SendCw(text.to_string()), LIMIT)
        .await
}

async fn key(station: &Station, rig: usize) -> Result<(), CatRuntimeError> {
    let rig_id = station.rigs[rig].0.clone();
    station.runtime.request_tx_confirmed(rig_id, LIMIT).await
}

async fn eventually(mut done: impl AsyncFnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if done().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    false
}

/// Tekst, który mógł dojść do radia: `StopCw` od razu, a drugie radio czeka, aż pierwsze
/// odpowie, że odbiera.
#[tokio::test(start_paused = true)]
async fn v160_a_failed_cw_text_is_stopped_and_keeps_the_other_rig_out() {
    for answer in [CwAnswer::Silent, CwAnswer::Fails] {
        let station = station(&["rig-a", "rig-b"], LONG).await;
        let a = &station.rigs[0].1;
        {
            let mut rig = radio(a);
            rig.cw = answer;
            rig.no_reading = true;
        }
        assert!(send(&station, 0, TEXT).await.is_err(), "{answer:?}");
        let failed_at = Instant::now();
        assert!(key(&station, 1).await.is_err(), "{answer:?}: rig-a may key");
        tokio::time::sleep(STOP_LIMIT).await;
        let stopped = first(a, "StopCw").expect("StopCw reached the radio");
        assert!(stopped - failed_at <= STOP_LIMIT, "{answer:?}");
        assert!(!radio(a).transmits(), "{answer:?}");
        assert_eq!(count(a, "SendCw"), 1, "{answer:?}: no second text");
        assert!(key(&station, 1).await.is_err(), "{answer:?}: no reading");
        assert_eq!(radio(&station.rigs[1].1).log, [], "{answer:?}");

        radio(a).no_reading = false;
        assert!(eventually(async || key(&station, 1).await.is_ok()).await);
    }
}

/// `SendCw` ma te same warunki wejścia co ON.
#[tokio::test(start_paused = true)]
async fn v160_cw_is_refused_without_a_link_and_during_a_foreign_transmission() {
    let station = station(&["rig-a"], LONG).await;
    let (rig, shared) = &station.rigs[0];
    radio(shared).ptt = true;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        send(&station, 0, TEXT).await,
        Err(CatRuntimeError::Hub(RigHubError::TxArbiter(
            TxArbiterError::ExternalTransmitActive {
                rig_id: rig.clone()
            }
        )))
    );
    {
        let mut rig = radio(shared);
        rig.ptt = false;
        rig.link_down = true;
    }
    let lifecycle = || station.runtime.snapshot().rigs[rig].lifecycle;
    assert!(eventually(async || lifecycle() == RigServiceState::Degraded).await);
    assert!(send(&station, 0, TEXT).await.is_err());
    radio(shared).link_down = false;
    assert!(eventually(async || lifecycle() == RigServiceState::Ready).await);
    assert_eq!(radio(shared).log, [], "nothing reached the radio");
    send(&station, 0, TEXT).await.expect("the radio receives");
    // Własne nadawanie nie jest „nadawaniem z zewnątrz”: następny tekst dochodzi.
    tokio::time::sleep(Duration::from_millis(500)).await;
    send(&station, 0, "TU").await.expect("the second text");
}

/// Blokada obejmuje wszystkie teksty z bufora radia, także gdy następny został odrzucony.
#[tokio::test(start_paused = true)]
async fn v160_the_block_covers_every_queued_text() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let a = &station.rigs[0].1;
    for _ in 0..3 {
        send(&station, 0, TEXT).await.expect("accepted");
        tokio::time::sleep(LIMIT).await;
    }
    // Tekst dłuższy niż dozwolony: odrzucony z powodem, a blokada poprzednich zostaje.
    let too_long = "PARIS ".repeat(400);
    let refused = send(&station, 0, &too_long).await;
    assert!(
        matches!(
            refused,
            Err(CatRuntimeError::Hub(RigHubError::TxArbiter(
                TxArbiterError::CwTooLong { .. }
            )))
        ),
        "{refused:?}"
    );
    assert_eq!(count(a, "SendCw"), 3);
    while radio(a).transmits() {
        assert!(key(&station, 1).await.is_err(), "rig-a is still keying");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(eventually(async || key(&station, 1).await.is_ok()).await);
}

/// Limit czasu nadawania liczy kolejne teksty łącznie i zatrzymuje je w radiu.
#[tokio::test(start_paused = true)]
async fn v160_the_time_limit_covers_cw() {
    let limit = Duration::from_secs(30);
    let station = station(&["rig-a", "rig-b"], limit).await;
    let a = &station.rigs[0].1;
    let one = estimated_duration(TEXT, WPM);
    assert!(one < limit && one * 2 > limit, "each text alone fits");
    let started = Instant::now();
    send(&station, 0, TEXT).await.expect("accepted");
    tokio::time::sleep(one - Duration::from_secs(1)).await;
    send(&station, 0, TEXT).await.expect("accepted");
    tokio::time::sleep_until(started + Duration::from_secs(29)).await;
    assert_eq!(count(a, "StopCw"), 0);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let stopped = first(a, "StopCw").expect("the limit stops the text");
    let after = stopped - started;
    assert!(after >= limit && after <= limit + LIMIT, "{after:?}");
    assert!(!radio(a).transmits());
    assert!(eventually(async || key(&station, 1).await.is_ok()).await);
}

/// Teksty z przerwami dłuższymi niż nadawanie nie sumują się: radio odbierało.
#[tokio::test(start_paused = true)]
async fn v160_the_time_limit_starts_again_after_a_pause() {
    let station = station(&["rig-a"], Duration::from_secs(30)).await;
    let a = &station.rigs[0].1;
    for _ in 0..10 {
        send(&station, 0, TEXT).await.expect("accepted");
        tokio::time::sleep(estimated_duration(TEXT, WPM) + Duration::from_secs(5)).await;
    }
    assert_eq!(count(a, "StopCw"), 0);
    assert_eq!(count(a, "SetPtt"), 0);
}

/// Radio, które po limicie dalej nadaje: stan nieznany, drugie radio czeka.
#[tokio::test(start_paused = true)]
async fn v160_cw_that_does_not_stop_at_the_limit_leaves_the_state_unknown() {
    let station = station(&["rig-a", "rig-b"], Duration::from_secs(30)).await;
    let a = &station.rigs[0].1;
    radio(a).no_reading = true;
    send(&station, 0, &TEXT.repeat(4)).await.expect("accepted");
    tokio::time::sleep(Duration::from_secs(40)).await;
    assert!(count(a, "StopCw") >= 1);
    assert!(matches!(
        station.runtime.snapshot().tx_state,
        TxArbiterState::Unknown { .. }
    ));
    assert!(key(&station, 1).await.is_err());
}

/// `StopCw`, które nie doszło, nie odblokowuje drugiego radia i wychodzi po powrocie łącza.
#[tokio::test(start_paused = true)]
async fn v160_a_lost_stop_keeps_the_block_and_is_repeated() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, a) = &station.rigs[0];
    send(&station, 0, &TEXT.repeat(5)).await.expect("accepted");
    radio(a).link_down = true;
    let stopped = station.runtime.stop_cw_confirmed(rig.clone(), LIMIT).await;
    assert!(stopped.is_err());
    assert!(radio(a).transmits());
    assert!(key(&station, 1).await.is_err(), "rig-a is still keying");
    radio(a).link_down = false;
    assert!(eventually(async || count(a, "StopCw") == 1).await);
    assert!(!radio(a).transmits());
    // Zaległe zatrzymanie wychodzi raz i przed następnym tekstem, więc go nie przerywa.
    radio(a).link_down = true;
    let stopped = station.runtime.stop_cw_confirmed(rig.clone(), LIMIT).await;
    assert!(stopped.is_err());
    radio(a).link_down = false;
    send(&station, 0, TEXT).await.expect("accepted");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(count(a, "StopCw"), 2);
    assert!(radio(a).transmits());
}
