// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7A: włączenie nadawania, którego radio nie potwierdziło, zawsze kończy się `PTT OFF`.
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radio to atrapa w pamięci, a zegar Tokio
//! jest sterowany. Produkcyjna ścieżka `CatRuntime` → `RigHub` → `RigService` jest używana bez
//! zmian.

use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use splogbook::cat::hub::{RigHub, RigHubError};
use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use splogbook::cat::routing::{RigId, RigTarget};
use splogbook::cat::runtime::{CatRuntime, CatRuntimeError};
use splogbook::cat::service::{RigService, RigServiceError, RigServiceState};
use splogbook::cat::tx_arbiter::TxArbiterState;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;

const LIMIT: Duration = Duration::from_millis(200);
/// Tyle najwyżej mija od błędu ON do `PTT OFF` w radiu.
const OFF_LIMIT: Duration = Duration::from_millis(300);
/// Częstotliwość, na której atrapa zatrzymuje się aż do otwarcia bramki.
const GATED_HZ: u64 = 7_000_000;

/// Co robi radio po `SetPtt(true)`. W każdym przypadku nadajnik się włącza.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum OnAnswer {
    #[default]
    Works,
    /// Polecenie nigdy się nie kończy.
    Silent,
    /// Sterownik zgłasza błąd.
    Fails,
    /// Radio przyjmuje polecenie, a odczyt dalej mówi „odbiór”.
    ReadsReceive,
}

#[derive(Debug, Default)]
struct Radio {
    log: Vec<(Instant, String)>,
    transmitting: bool,
    on: OnAnswer,
    /// Radio nie ma odczytu PTT.
    no_reading: bool,
    /// Radio przyjmuje OFF, ale dalej nadaje.
    stuck: bool,
    /// Łącze nie działa: odczyt, polecenia i łączenie kończą się błędem.
    link_down: bool,
}

type Shared = Arc<Mutex<Radio>>;

fn radio(shared: &Shared) -> std::sync::MutexGuard<'_, Radio> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn count(shared: &Shared, entry: &str) -> usize {
    radio(shared).log.iter().filter(|(_, c)| c == entry).count()
}

struct FakeRig {
    shared: Shared,
    gate: Arc<Semaphore>,
}

impl FakeRig {
    fn link(&self) -> Result<(), RigError> {
        if radio(&self.shared).link_down {
            return Err(RigError::NotConnected);
        }
        Ok(())
    }
}

impl RigBackend for FakeRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(std::future::ready(self.link()))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        let state = self.link().map(|()| {
            let rig = radio(&self.shared);
            RigState {
                frequency_hz: 14_074_000,
                ptt: rig.transmitting && rig.on != OnAnswer::ReadsReceive,
                connected: true,
                ..Default::default()
            }
        });
        Box::pin(std::future::ready(state))
    }
    fn ptt_reading_fresh(&self) -> bool {
        !radio(&self.shared).no_reading
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            self.link()?;
            let on = {
                let mut rig = radio(&self.shared);
                rig.log.push((Instant::now(), format!("{command:?}")));
                if let RigCommand::SetPtt(on) = command {
                    rig.transmitting = *on || rig.stuck;
                }
                rig.on
            };
            match (command, on) {
                (RigCommand::SetPtt(true), OnAnswer::Silent) => std::future::pending().await,
                (RigCommand::SetPtt(true), OnAnswer::Fails) => Err(RigError::NotConnected),
                (RigCommand::SetFrequency(GATED_HZ), _) => {
                    let _permit = self.gate.acquire().await;
                    Ok(())
                }
                _ => Ok(()),
            }
        })
    }
}

struct Station {
    runtime: CatRuntime,
    rigs: Vec<(RigId, Shared)>,
    gate: Arc<Semaphore>,
}

async fn station(ids: &[&str]) -> Station {
    let mut hub = RigHub::new();
    let mut rigs = Vec::new();
    let gate = Arc::new(Semaphore::new(0));
    for id in ids {
        let rig_id = RigId::new(*id).expect("valid rig id");
        let shared = Shared::default();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(FakeRig {
                shared: Arc::clone(&shared),
                gate: Arc::clone(&gate),
            }),
            Duration::from_millis(50),
        );
        handle.attach_join_handle(tokio::spawn(service.run()));
        while handle.snapshot().lifecycle != RigServiceState::Ready {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        hub.register_rig(rig_id.clone(), handle).expect("register");
        rigs.push((rig_id, shared));
    }
    hub.set_active_rx_target(RigTarget::rig_only(rigs[0].0.clone()))
        .expect("active rx");
    Station {
        runtime: CatRuntime::with_hub(hub),
        rigs,
        gate,
    }
}

async fn arbiter_state(runtime: &CatRuntime) -> TxArbiterState {
    runtime.hub().lock().await.tx_arbiter().state().clone()
}

fn is_unknown(state: &TxArbiterState) -> bool {
    matches!(state, TxArbiterState::Unknown { .. })
}

/// Czeka, aż warunek będzie spełniony; `false` po 30 s zegara sterowanego.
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

// ---------------------------------------------------------------------------------------------
// Niezmiennik 8: ON, które mogło dojść do radia, kończy się OFF
// ---------------------------------------------------------------------------------------------

/// Każda gałąź niepotwierdzonego ON: jedno ON, jedno OFF najpóźniej po 300 ms, a stan wraca do
/// `Idle` tylko wtedy, gdy radio po OFF odpowie, że odbiera.
#[tokio::test(start_paused = true)]
async fn v160_an_unconfirmed_on_is_followed_by_ptt_off() {
    for (on, no_reading) in [
        (OnAnswer::Works, true),
        (OnAnswer::Silent, false),
        (OnAnswer::Silent, true),
        (OnAnswer::Fails, false),
        (OnAnswer::ReadsReceive, false),
    ] {
        let case = format!("{on:?}, no PTT reading: {no_reading}");
        let station = station(&["rig-a"]).await;
        let (rig, shared) = &station.rigs[0];
        {
            let mut rig = radio(shared);
            rig.on = on;
            rig.no_reading = no_reading;
        }
        let result = station
            .runtime
            .request_tx_confirmed(rig.clone(), LIMIT)
            .await;
        assert!(result.is_err(), "{case}");
        let failed_at = Instant::now();
        // Dopóki radio może nadawać, stan jest nieznany.
        let state = arbiter_state(&station.runtime).await;
        let transmits = radio(shared).transmitting;
        assert!(is_unknown(&state) || !transmits, "{case}: {state:?}");

        tokio::time::sleep(OFF_LIMIT).await;
        assert_eq!(count(shared, "SetPtt(true)"), 1, "{case}");
        assert_eq!(count(shared, "SetPtt(false)"), 1, "{case}");
        assert!(!radio(shared).transmitting, "{case}");
        let (off_at, last) = radio(shared).log.last().cloned().unwrap();
        assert_eq!(last, "SetPtt(false)", "{case}");
        assert!(off_at - failed_at <= OFF_LIMIT, "{case}");

        tokio::time::sleep(Duration::from_secs(2)).await;
        let state = arbiter_state(&station.runtime).await;
        if no_reading {
            assert!(is_unknown(&state), "{case}: {state:?}");
        } else {
            assert_eq!(state, TxArbiterState::Idle, "{case}");
        }
        assert_eq!(count(shared, "SetPtt(true)"), 1, "{case}: no second ON");
    }
}

/// Dwa radia: OFF po nieudanym ON nie rusza drugiego, a drugie nie zacznie nadawać, dopóki
/// pierwsze nie potwierdzi odbioru.
#[tokio::test(start_paused = true)]
async fn v160_a_failed_on_blocks_the_other_rig_and_leaves_it_alone() {
    let station = station(&["rig-a", "rig-b"]).await;
    let (rig_a, a) = &station.rigs[0];
    let (rig_b, b) = &station.rigs[1];
    radio(a).no_reading = true;
    let runtime = &station.runtime;
    assert!(
        runtime
            .request_tx_confirmed(rig_a.clone(), LIMIT)
            .await
            .is_err()
    );
    tokio::time::sleep(OFF_LIMIT).await;
    assert_eq!(count(a, "SetPtt(false)"), 1);
    assert!(
        runtime
            .request_tx_confirmed(rig_b.clone(), LIMIT)
            .await
            .is_err(),
        "rig-a may still transmit"
    );
    assert_eq!(radio(b).log, []);

    radio(a).no_reading = false;
    assert!(
        eventually(async || arbiter_state(runtime).await == TxArbiterState::Idle).await,
        "the radio answered that it receives"
    );
    runtime
        .request_tx_confirmed(rig_b.clone(), LIMIT)
        .await
        .expect("rig-b transmits");
}

/// Radio, które po OFF dalej zgłasza nadawanie, nie wychodzi z `Unknown`.
#[tokio::test(start_paused = true)]
async fn v160_a_reading_of_transmit_after_the_off_keeps_the_state_unknown() {
    let station = station(&["rig-a"]).await;
    let (rig, shared) = &station.rigs[0];
    {
        let mut rig = radio(shared);
        rig.on = OnAnswer::Fails;
        rig.stuck = true;
    }
    let runtime = &station.runtime;
    let _ = runtime.request_tx_confirmed(rig.clone(), LIMIT).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(count(shared, "SetPtt(false)"), 1);
    assert!(is_unknown(&arbiter_state(runtime).await));
}

// ---------------------------------------------------------------------------------------------
// Na pewno nic nie wysłano: `Idle`, powód dla operatora i żadnego OFF
// ---------------------------------------------------------------------------------------------

/// Sesja bez łącza odmawia ON przed wysłaniem: to nie jest „stan nieznany”.
#[tokio::test(start_paused = true)]
async fn v160_an_on_refused_by_a_degraded_session_leaves_the_station_idle() {
    let station = station(&["rig-a"]).await;
    let (rig, shared) = &station.rigs[0];
    let runtime = &station.runtime;
    radio(shared).link_down = true;
    assert!(
        eventually(async || {
            runtime.snapshot().rigs[rig].lifecycle == RigServiceState::Degraded
        })
        .await
    );
    let refused = runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .unwrap_err();
    assert_eq!(
        refused,
        CatRuntimeError::Hub(RigHubError::Service(RigServiceError::NotReady(
            RigServiceState::Degraded
        )))
    );
    assert_eq!(arbiter_state(runtime).await, TxArbiterState::Idle);
    radio(shared).link_down = false;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(radio(shared).log, [], "nothing to switch off");
}

/// ON, którego termin minął w kolejce radia, nie wyszło: OFF przerwałoby nadawanie z mikrofonu.
#[tokio::test(start_paused = true)]
async fn v160_an_on_that_expired_in_the_queue_sends_nothing() {
    let station = station(&["rig-a"]).await;
    let (rig, shared) = &station.rigs[0];
    let runtime = &station.runtime;
    // Długie polecenie zajmuje aktora radia, a hub jest wolny: porzucone po stronie huba.
    let busy = tokio::spawn({
        let (runtime, rig) = (runtime.clone(), rig.clone());
        async move {
            runtime
                .execute_cmd_for_rig(
                    rig,
                    RigCommand::SetFrequency(GATED_HZ),
                    Duration::from_secs(60),
                )
                .await
        }
    });
    assert!(eventually(async || count(shared, "SetFrequency(7000000)") == 1).await);
    busy.abort();
    let _ = busy.await;

    let expired = runtime.request_tx_confirmed(rig.clone(), LIMIT).await;
    assert_eq!(
        expired,
        Err(CatRuntimeError::Hub(RigHubError::Service(
            RigServiceError::DeadlineExceeded
        )))
    );
    // Operator zaczyna nadawać z mikrofonu.
    radio(shared).transmitting = true;
    station.gate.add_permits(1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(count(shared, "SetPtt(true)"), 0);
    assert_eq!(count(shared, "SetPtt(false)"), 0);
    assert!(radio(shared).transmitting);
    assert_eq!(arbiter_state(runtime).await, TxArbiterState::Idle);
}

// ---------------------------------------------------------------------------------------------
// Łącze pada w trakcie nadawania i wraca
// ---------------------------------------------------------------------------------------------

/// Nadawanie z programu, zerwane łącze i powrót; `after` ustawia radio przed powrotem.
async fn link_lost_while_keyed(after: impl FnOnce(&mut Radio)) -> Station {
    let station = station(&["rig-a"]).await;
    let (rig, shared) = &station.rigs[0];
    let runtime = &station.runtime;
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .expect("TX on the fake radio");
    radio(shared).link_down = true;
    assert!(
        eventually(async || {
            runtime.snapshot().rigs[rig].lifecycle == RigServiceState::Degraded
        })
        .await
    );
    {
        let mut rig = radio(shared);
        after(&mut rig);
        rig.link_down = false;
    }
    assert!(
        eventually(async || runtime.snapshot().rigs[rig].lifecycle == RigServiceState::Ready).await
    );
    station
}

/// Radio po powrocie łącza odbiera: arbiter i migawka okna wychodzą z nadawania bez OFF.
#[tokio::test(start_paused = true)]
async fn v160_a_receiving_radio_after_reconnect_ends_the_transmission() {
    let station = link_lost_while_keyed(|rig| rig.transmitting = false).await;
    tokio::time::sleep(OFF_LIMIT).await;
    assert_eq!(arbiter_state(&station.runtime).await, TxArbiterState::Idle);
    assert_eq!(station.runtime.snapshot().tx_state, TxArbiterState::Idle);
    assert_eq!(count(&station.rigs[0].1, "SetPtt(false)"), 0);
}

/// Radio po powrocie nadal nadaje albo nie mówi nic: `Unknown` i OFF.
#[tokio::test(start_paused = true)]
async fn v160_a_keyed_or_silent_radio_after_reconnect_gets_ptt_off() {
    for silent in [false, true] {
        let station = link_lost_while_keyed(|rig| rig.no_reading = silent).await;
        let shared = &station.rigs[0].1;
        assert!(
            eventually(async || count(shared, "SetPtt(false)") == 1).await,
            "no reading: {silent}"
        );
        assert!(!radio(shared).transmitting);
        tokio::time::sleep(Duration::from_secs(1)).await;
        let state = arbiter_state(&station.runtime).await;
        assert_eq!(is_unknown(&state), silent, "{state:?}");
        assert_eq!(count(shared, "SetPtt(false)"), 1);
    }
}
