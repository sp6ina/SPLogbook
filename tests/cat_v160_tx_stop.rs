// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5A: droga pierwszeństwa dla `PTT OFF` (`3.1`).
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radio to atrapa w pamięci
//! (produkcyjny trait `RigBackend`), a zegar Tokio jest sterowany, więc testy nie zależą od
//! szybkości maszyny. Produkcyjna ścieżka `CatRuntime` → `RigHub` → `RigService` jest używana
//! bez zmian.

use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use splogbook::cat::cw_keyer::{CwCommand, CwKeyerKind, spawn_cat_keyer};
use splogbook::cat::hub::{RigHub, RigHubError};
use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use splogbook::cat::routing::{RigCommandId, RigId, RigTarget};
use splogbook::cat::runtime::{CatRuntime, CatRuntimeError};
use splogbook::cat::service::{
    MAX_RIG_COMMAND_QUEUE, RigService, RigServiceError, RigServiceHandle, RigServiceState,
};
use splogbook::cat::tx_arbiter::TxArbiterState;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;

const LIMIT: Duration = Duration::from_millis(1500);
/// Częstotliwość, na której atrapa zatrzymuje się aż do otwarcia bramki.
const GATED_HZ: u64 = 7_000_000;

/// Co widać z zewnątrz: polecenia, które dotarły do radia, i stan nadajnika.
#[derive(Debug, Default)]
struct Radio {
    log: Vec<(Instant, String)>,
    transmitting: bool,
    on_count: usize,
}

type Shared = Arc<Mutex<Radio>>;

fn radio(shared: &Shared) -> std::sync::MutexGuard<'_, Radio> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn commands(shared: &Shared) -> Vec<String> {
    radio(shared).log.iter().map(|(_, c)| c.clone()).collect()
}

fn count(shared: &Shared, entry: &str) -> usize {
    commands(shared).iter().filter(|c| *c == entry).count()
}

/// Zachowanie atrapy.
#[derive(Clone)]
struct Behaviour {
    gate: Arc<Semaphore>,
    /// Radio włącza nadajnik, ale nie odpowiada na `SetPtt(true)`.
    silent_on: bool,
    /// Czas przyjmowania ON.
    on_delay: Duration,
    /// Czas przyjmowania tekstu CW.
    cw_delay: Duration,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(0)),
            silent_on: false,
            on_delay: Duration::ZERO,
            cw_delay: Duration::ZERO,
        }
    }
}

struct FakeRig {
    shared: Shared,
    behaviour: Behaviour,
}

impl RigBackend for FakeRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        let state = RigState {
            frequency_hz: 14_074_000,
            ptt: radio(&self.shared).transmitting,
            connected: true,
            ..Default::default()
        };
        Box::pin(std::future::ready(Ok(state)))
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            {
                let mut rig = radio(&self.shared);
                rig.log.push((Instant::now(), format!("{command:?}")));
                if let RigCommand::SetPtt(on) = command {
                    rig.transmitting = *on;
                    rig.on_count += usize::from(*on);
                }
            }
            match command {
                RigCommand::SetPtt(true) if self.behaviour.silent_on => {
                    std::future::pending::<()>().await;
                }
                RigCommand::SetFrequency(GATED_HZ) => {
                    let _permit = self.behaviour.gate.acquire().await;
                }
                RigCommand::SetPtt(true) => tokio::time::sleep(self.behaviour.on_delay).await,
                RigCommand::SendCw(_) => tokio::time::sleep(self.behaviour.cw_delay).await,
                _ => {}
            }
            Ok(())
        })
    }
}

fn spawn_rig(id: &str, behaviour: &Behaviour) -> (RigId, RigServiceHandle, Shared) {
    let rig_id = RigId::new(id).expect("valid rig id");
    let shared = Shared::default();
    let (service, mut handle) = RigService::spawn(
        rig_id.clone(),
        Box::new(FakeRig {
            shared: Arc::clone(&shared),
            behaviour: behaviour.clone(),
        }),
        Duration::from_millis(200),
    );
    handle.attach_join_handle(tokio::spawn(service.run()));
    (rig_id, handle, shared)
}

async fn ready(handle: &RigServiceHandle) {
    while handle.snapshot().lifecycle != RigServiceState::Ready {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

async fn station(behaviour: &Behaviour) -> (CatRuntime, RigId, Shared) {
    let (rig_id, handle, shared) = spawn_rig("rig-a", behaviour);
    ready(&handle).await;
    let mut hub = RigHub::new();
    hub.register_rig(rig_id.clone(), handle).expect("register");
    hub.set_active_rx_target(RigTarget::rig_only(rig_id.clone()))
        .expect("active rx");
    (CatRuntime::with_hub(hub), rig_id, shared)
}

async fn wait_for(shared: &Shared, entry: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while count(shared, entry) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{entry} did not reach the radio: {:?}", commands(shared)));
}

async fn arbiter_state(runtime: &CatRuntime) -> TxArbiterState {
    runtime.hub().lock().await.tx_arbiter().state().clone()
}

// ---------------------------------------------------------------------------------------------
// Ustalenie A: OFF nie czeka na hub ani na polecenia, które już stoją w kolejce
// ---------------------------------------------------------------------------------------------

/// REST, proxy, klucz głosowy i wtyczki zwalniają przez `release_tx_confirmed`: to OFF ma iść
/// przed poleceniami, które czekają na hub.
#[tokio::test(start_paused = true)]
async fn v160_confirmed_release_goes_before_commands_waiting_for_the_hub() {
    let behaviour = Behaviour::default();
    let (runtime, rig, shared) = station(&behaviour).await;
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .expect("TX on the fake radio");

    runtime.set_frequency(GATED_HZ);
    wait_for(&shared, "SetFrequency(7000000)").await;
    for hz in [7_001_000, 7_002_000, 7_003_000] {
        runtime.set_frequency(hz);
    }
    tokio::time::sleep(Duration::from_millis(5)).await;
    let release = tokio::spawn({
        let (runtime, rig) = (runtime.clone(), rig.clone());
        async move { runtime.release_tx_confirmed(rig, LIMIT).await }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    behaviour.gate.add_permits(1);
    release.await.unwrap().expect("confirmed RX");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let log = commands(&shared);
    let off = log.iter().position(|c| c == "SetPtt(false)");
    let waiting = log.iter().position(|c| c == "SetFrequency(7001000)");
    assert!(off.is_some() && off < waiting, "{log:?}");
    assert_eq!(count(&shared, "SetPtt(false)"), 1, "{log:?}");
    assert_eq!(arbiter_state(&runtime).await, TxArbiterState::Idle);
}

/// Porzucenie zadania, które zażądało OFF (np. klient REST zerwał połączenie), nie cofa OFF.
#[tokio::test(start_paused = true)]
async fn v160_release_survives_an_abandoned_caller() {
    let behaviour = Behaviour::default();
    let (runtime, rig, shared) = station(&behaviour).await;
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .expect("TX on the fake radio");
    runtime.set_frequency(GATED_HZ);
    wait_for(&shared, "SetFrequency(7000000)").await;

    let release = tokio::spawn({
        let (runtime, rig) = (runtime.clone(), rig.clone());
        async move { runtime.release_tx_confirmed(rig, LIMIT).await }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    release.abort();
    let _ = release.await;
    behaviour.gate.add_permits(1);

    wait_for(&shared, "SetPtt(false)").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(arbiter_state(&runtime).await, TxArbiterState::Idle);
}

// ---------------------------------------------------------------------------------------------
// Ustalenie C: miniony termin i pełna kolejka nie gubią OFF
// ---------------------------------------------------------------------------------------------

/// Termin wywołującego ogranicza jego czekanie, a nie wysłanie OFF.
#[tokio::test(start_paused = true)]
async fn v160_expired_deadline_does_not_drop_ptt_off() {
    let behaviour = Behaviour::default();
    let (rig, handle, shared) = spawn_rig("rig-a", &behaviour);
    ready(&handle).await;
    let target = RigTarget::rig_only(rig);
    let far = Instant::now() + Duration::from_secs(60);
    let (_, off) = tokio::join!(
        handle.execute(
            RigCommandId::new(1),
            target.clone(),
            RigCommand::SetFrequency(GATED_HZ),
            far,
        ),
        async {
            wait_for(&shared, "SetFrequency(7000000)").await;
            let off = handle
                .execute(
                    RigCommandId::new(2),
                    target.clone(),
                    RigCommand::SetPtt(false),
                    Instant::now() + Duration::from_nanos(1),
                )
                .await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            behaviour.gate.add_permits(1);
            off
        }
    );
    assert_eq!(off, Err(RigServiceError::DeadlineExceeded));
    wait_for(&shared, "SetPtt(false)").await;
}

/// Pełna kolejka poleceń nie zatrzymuje OFF i nie opóźnia go o ani jedno polecenie.
#[tokio::test(start_paused = true)]
async fn v160_full_command_queue_does_not_block_ptt_off() {
    let behaviour = Behaviour::default();
    let (rig, handle, shared) = spawn_rig("rig-a", &behaviour);
    ready(&handle).await;
    let handle = Arc::new(handle);
    let target = RigTarget::rig_only(rig);
    let far = Instant::now() + Duration::from_secs(60);
    let send = |id: u64, command: RigCommand| {
        let (handle, target) = (Arc::clone(&handle), target.clone());
        tokio::spawn(async move {
            handle
                .execute(RigCommandId::new(id), target, command, far)
                .await
        })
    };
    send(1, RigCommand::SetFrequency(GATED_HZ));
    wait_for(&shared, "SetFrequency(7000000)").await;
    for i in 0..MAX_RIG_COMMAND_QUEUE as u64 {
        send(10 + i, RigCommand::SetFrequency(7_001_000 + i));
    }
    tokio::time::sleep(Duration::from_millis(1)).await;
    let overflow = send(99, RigCommand::SetFrequency(1)).await.unwrap();
    assert_eq!(
        overflow,
        Err(RigServiceError::QueueFull),
        "the queue is full"
    );

    let off = send(100, RigCommand::SetPtt(false));
    tokio::time::sleep(Duration::from_millis(1)).await;
    behaviour.gate.add_permits(1);
    assert_eq!(off.await.unwrap(), Ok(()));
    let log = commands(&shared);
    assert_eq!(
        log.get(1).map(String::as_str),
        Some("SetPtt(false)"),
        "{log:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// Niezmienniki 2, 3 i 5: unieważnianie ON, brak ponowień, tylko właściwe radio
// ---------------------------------------------------------------------------------------------

/// ON, które czeka na hub, traci ważność z chwilą OFF: nie trafia do radia, wywołujący wie
/// dlaczego, a arbiter zostaje w `Idle`, bo nic nie wysłano.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_cancels_an_on_that_waits_for_the_hub() {
    let behaviour = Behaviour::default();
    let (runtime, rig, shared) = station(&behaviour).await;
    runtime.set_frequency(GATED_HZ);
    wait_for(&shared, "SetFrequency(7000000)").await;

    let on = tokio::spawn(runtime.request_tx_confirmed(rig.clone(), LIMIT));
    tokio::time::sleep(Duration::from_millis(5)).await;
    let off = tokio::spawn(runtime.release_tx_confirmed(rig.clone(), LIMIT));
    tokio::time::sleep(Duration::from_millis(5)).await;
    behaviour.gate.add_permits(1);

    assert_eq!(
        on.await.unwrap(),
        Err(CatRuntimeError::Hub(RigHubError::CancelledByPttOff))
    );
    assert_eq!(off.await.unwrap(), Ok(()));
    assert_eq!(count(&shared, "SetPtt(true)"), 0, "{:?}", commands(&shared));
    assert_eq!(arbiter_state(&runtime).await, TxArbiterState::Idle);

    // Nowa akcja operatora działa normalnie.
    runtime
        .request_tx_confirmed(rig, LIMIT)
        .await
        .expect("a new ON after OFF");
    assert_eq!(count(&shared, "SetPtt(true)"), 1);
}

/// OFF wychodzi od razu, gdy radio nie potwierdza ON; wynik ON nie daje już `Owned`.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_does_not_wait_for_an_unanswered_on() {
    let behaviour = Behaviour {
        silent_on: true,
        ..Default::default()
    };
    let (runtime, rig, shared) = station(&behaviour).await;
    let on = tokio::spawn(runtime.request_tx_confirmed(rig.clone(), LIMIT));
    wait_for(&shared, "SetPtt(true)").await;

    let pressed = Instant::now();
    runtime
        .release_tx_confirmed(rig, LIMIT)
        .await
        .expect("confirmed RX");
    let sent = radio(&shared)
        .log
        .iter()
        .find(|(_, c)| c == "SetPtt(false)")
        .map(|(at, _)| *at)
        .expect("OFF on the wire");
    assert!(
        sent - pressed < Duration::from_millis(5),
        "{:?}",
        sent - pressed
    );
    assert_eq!(
        on.await.unwrap(),
        Err(CatRuntimeError::Hub(RigHubError::CancelledByPttOff))
    );
    assert_eq!(arbiter_state(&runtime).await, TxArbiterState::Idle);
    assert_eq!(count(&shared, "SetPtt(true)"), 1);
}

/// OFF dla radia, które nie nadaje, nie dociera ani do niego, ani do radia, które nadaje.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_for_one_rig_leaves_the_other_alone() {
    let behaviour = Behaviour::default();
    let (runtime, rigs) = two_rigs(&behaviour).await;
    let [(rig_a, log_a), (rig_b, log_b)] = &rigs;
    runtime
        .request_tx_confirmed(rig_a.clone(), LIMIT)
        .await
        .expect("TX on rig A");
    assert!(
        runtime
            .release_tx_confirmed(rig_b.clone(), LIMIT)
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(radio(log_a).transmitting, "rig A keeps transmitting");
    assert_eq!(count(log_a, "SetPtt(false)"), 0);
    assert_eq!(count(log_b, "SetPtt(false)"), 0);
}

/// Zamykanie stacji wysyła OFF od razu, choć hub jest zajęty.
#[tokio::test(start_paused = true)]
async fn v160_shutdown_sends_ptt_off_while_the_hub_is_busy() {
    let behaviour = Behaviour::default();
    let (mut runtime, rig, shared) = station(&behaviour).await;
    runtime
        .request_tx_confirmed(rig, LIMIT)
        .await
        .expect("TX on the fake radio");
    let hub = Arc::clone(runtime.hub());
    let busy = hub.lock().await;
    let shutdown = tokio::spawn(async move { runtime.shutdown(Duration::from_millis(2000)).await });
    wait_for(&shared, "SetPtt(false)").await;
    drop(busy);
    shutdown.await.unwrap().expect("clean shutdown");
    assert_eq!(
        count(&shared, "SetPtt(false)"),
        1,
        "{:?}",
        commands(&shared)
    );
}

/// `Abort` klucza CW nie czeka, aż radio przyjmie poprzedni tekst.
#[tokio::test(start_paused = true)]
async fn v160_cw_abort_does_not_wait_for_the_text_in_progress() {
    let behaviour = Behaviour {
        cw_delay: Duration::from_millis(1400),
        ..Default::default()
    };
    let (runtime, rig, shared) = station(&behaviour).await;
    let keyer = spawn_cat_keyer(runtime, rig, CwKeyerKind::Tci, 25);
    assert!(keyer.send(CwCommand::Send("CQ".to_owned())));
    wait_for(&shared, "SendCw(\"CQ\")").await;

    let pressed = Instant::now();
    assert!(keyer.send(CwCommand::Abort));
    wait_for(&shared, "StopCw").await;
    assert!(
        pressed.elapsed() < Duration::from_millis(20),
        "{:?}",
        pressed.elapsed()
    );
    assert_eq!(count(&shared, "StopCw"), 1);
}

/// `StopCw` kończy tylko tekst CW: ON w toku nie jest przez nie przerywane.
#[tokio::test(start_paused = true)]
async fn v160_stop_cw_does_not_cancel_a_pending_on() {
    let behaviour = Behaviour {
        on_delay: Duration::from_millis(200),
        ..Default::default()
    };
    let (runtime, rig, shared) = station(&behaviour).await;
    let on = tokio::spawn(runtime.request_tx_confirmed(rig.clone(), LIMIT));
    wait_for(&shared, "SetPtt(true)").await;
    runtime
        .stop_cw_confirmed(rig, LIMIT)
        .await
        .expect("StopCw sent");
    on.await.unwrap().expect("confirmed TX");
    assert!(radio(&shared).transmitting);
}

async fn two_rigs(behaviour: &Behaviour) -> (CatRuntime, [(RigId, Shared); 2]) {
    let mut hub = RigHub::new();
    let mut rigs = Vec::new();
    for id in ["rig-a", "rig-b"] {
        let (rig_id, handle, shared) = spawn_rig(id, behaviour);
        ready(&handle).await;
        hub.register_rig(rig_id.clone(), handle).expect("register");
        rigs.push((rig_id, shared));
    }
    hub.set_active_rx_target(RigTarget::rig_only(rigs[0].0.clone()))
        .expect("active rx");
    let rigs = rigs.try_into().expect("two rigs");
    (CatRuntime::with_hub(hub), rigs)
}

// ---------------------------------------------------------------------------------------------
// Losowe przeploty: 10 tys. przebiegów, zegar sterowany, stałe ziarna
// ---------------------------------------------------------------------------------------------

/// `SplitMix64`: powtarzalne losowanie bez nowej zależności.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % sides
    }
}

/// Radio o losowych opóźnieniach, które czasem milczy po ON i czasem traci łącze.
struct RandomRig {
    shared: Shared,
    dice: Dice,
    link_lost: Arc<AtomicBool>,
}

impl RandomRig {
    async fn delay(&mut self) {
        let ms = self.dice.roll(40);
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    fn link(&self) -> Result<(), RigError> {
        if self.link_lost.load(Ordering::SeqCst) {
            return Err(RigError::NotConnected);
        }
        Ok(())
    }
}

impl RigBackend for RandomRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            self.delay().await;
            self.link_lost.store(false, Ordering::SeqCst);
            Ok(())
        })
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            self.link()?;
            self.delay().await;
            self.link()?;
            Ok(RigState {
                frequency_hz: 14_074_000,
                ptt: radio(&self.shared).transmitting,
                connected: true,
                ..Default::default()
            })
        })
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            self.link()?;
            {
                let mut rig = radio(&self.shared);
                rig.log.push((Instant::now(), format!("{command:?}")));
                if let RigCommand::SetPtt(on) = command {
                    rig.transmitting = *on;
                    rig.on_count += usize::from(*on);
                }
            }
            if *command == RigCommand::SetPtt(true) && self.dice.roll(5) == 0 {
                std::future::pending::<()>().await;
            }
            self.delay().await;
            self.link()
        })
    }
}

/// Jeden przebieg: losowe ON, OFF, polecenia, porzucenia i utraty łącza na dwóch radiach,
/// potem ostatnie OFF dla każdego z nich.
async fn random_run(seed: u64) {
    let mut dice = Dice(seed);
    let mut hub = RigHub::new();
    let mut rigs = Vec::new();
    for id in ["rig-a", "rig-b"] {
        let rig_id = RigId::new(id).unwrap();
        let shared = Shared::default();
        let link_lost = Arc::new(AtomicBool::new(false));
        let backend = RandomRig {
            shared: Arc::clone(&shared),
            dice: Dice(dice.roll(u64::MAX)),
            link_lost: Arc::clone(&link_lost),
        };
        let (service, mut handle) =
            RigService::spawn(rig_id.clone(), Box::new(backend), Duration::from_millis(50));
        handle.attach_join_handle(tokio::spawn(service.run()));
        hub.register_rig(rig_id.clone(), handle).unwrap();
        rigs.push((rig_id, shared, link_lost));
    }
    hub.set_active_rx_target(RigTarget::rig_only(rigs[0].0.clone()))
        .unwrap();
    let mut runtime = CatRuntime::with_hub(hub);
    let mut requested = [0_usize; 2];

    for _ in 0..4 + dice.roll(12) {
        tokio::time::sleep(Duration::from_millis(dice.roll(60))).await;
        let index = usize::from(dice.roll(2) == 1);
        let (rig, _, link_lost) = &rigs[index];
        let limit = Duration::from_millis(20 + dice.roll(400));
        match dice.roll(8) {
            0..=2 => {
                requested[index] += 1;
                let on = tokio::spawn(runtime.request_tx_confirmed(rig.clone(), limit));
                if dice.roll(4) == 0 {
                    let after = Duration::from_millis(dice.roll(80));
                    tokio::spawn(async move {
                        tokio::time::sleep(after).await;
                        on.abort();
                    });
                }
            }
            3 | 4 => runtime.release_tx(rig.clone(), limit),
            5 => drop(runtime.release_tx_confirmed(rig.clone(), limit)),
            6 => runtime.set_frequency(7_000_000 + dice.roll(1000)),
            _ => link_lost.store(true, Ordering::SeqCst),
        }
    }

    // Ostatnie OFF: łącze działa, a wszystkie wcześniejsze ON mogą jeszcze czekać.
    for (rig, ..) in &rigs {
        loop {
            let ready = runtime
                .snapshot()
                .rigs
                .get(rig)
                .is_some_and(|snapshot| snapshot.lifecycle == RigServiceState::Ready);
            if ready && rigs.iter().all(|(.., lost)| !lost.load(Ordering::SeqCst)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let limit = Duration::from_secs(20);
    let last: Vec<_> = rigs
        .iter()
        .map(|(rig, ..)| runtime.release_tx_confirmed(rig.clone(), limit))
        .collect();
    let on_before: Vec<_> = rigs.iter().map(|(_, rig, _)| radio(rig).on_count).collect();
    for release in last {
        // Radio, które nie nadawało, odmawia zwolnienia; liczy się stan nadajnika.
        let _ = release.await;
    }
    tokio::time::sleep(Duration::from_secs(5)).await;

    for (index, (rig, shared, _)) in rigs.iter().enumerate() {
        let rig_state = radio(shared);
        let log: Vec<_> = rig_state.log.iter().map(|(_, c)| c.as_str()).collect();
        assert!(!rig_state.transmitting, "seed {seed}, {rig}: {log:?}");
        assert_eq!(rig_state.on_count, on_before[index], "seed {seed}: late ON");
        assert!(
            rig_state.on_count <= requested[index],
            "seed {seed}: {log:?}"
        );
    }
    assert_eq!(
        arbiter_state(&runtime).await,
        TxArbiterState::Idle,
        "seed {seed}"
    );
    runtime.shutdown(Duration::from_secs(1)).await.unwrap();
}

/// Po ostatnim OFF radio zawsze odbiera, żadne starsze ON nie dochodzi później, a ON w radiu
/// nigdy nie jest więcej niż żądań (brak ponowień).
#[test]
fn v160_random_interleavings_always_end_in_receive() {
    const RUNS: u64 = 10_000;
    const THREADS: u64 = 4;
    std::thread::scope(|scope| {
        for thread in 0..THREADS {
            scope.spawn(move || {
                for seed in (thread..RUNS).step_by(THREADS as usize) {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .start_paused(true)
                        .build()
                        .unwrap()
                        .block_on(random_run(seed));
                }
            });
        }
    });
}
