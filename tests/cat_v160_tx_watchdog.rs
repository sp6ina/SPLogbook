// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5A: porzucone żądania nadawania i watchdog TX (`F-LOW-05`, `R3-LOW-04`).
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radio to atrapa w pamięci, a zegar
//! Tokio jest sterowany.

use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use splogbook::cat::config::CatStationConfig;
use splogbook::cat::hub::RigHub;
use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use splogbook::cat::routing::{RigCommandId, RigId};
use splogbook::cat::runtime::CatRuntime;
use splogbook::cat::service::{
    RigService, RigServiceState, TX_WATCHDOG_ATTEMPTS, TX_WATCHDOG_TIMEOUT, TxWatchdogOutcome,
};
use splogbook::cat::tx_arbiter::TxArbiterState;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::Duration;
use tokio::time::Instant;

const LIMIT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    /// Odczyt PTT z radia.
    Real,
    /// Radio nie ma odczytu PTT: stan pochodzi z bufora sterownika.
    Cached,
}

#[derive(Debug)]
struct Radio {
    ptt: Vec<(Instant, bool)>,
    transmitting: bool,
    /// Ile OFF radio jeszcze zignoruje.
    deaf_to_off: usize,
    reads: Reads,
    /// Łącze działa.
    link: bool,
    /// Łączenie wisi.
    connect_hangs: bool,
}

type Shared = Arc<Mutex<Radio>>;

fn radio(shared: &Shared) -> MutexGuard<'_, Radio> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn off_times(shared: &Shared) -> Vec<Instant> {
    let radio = radio(shared);
    let off = radio.ptt.iter().filter(|(_, on)| !on);
    off.map(|(at, _)| *at).collect()
}

fn on_count(shared: &Shared) -> usize {
    radio(shared).ptt.iter().filter(|(_, on)| *on).count()
}

struct FakeRig(Shared);

/// Kilka punktów oczekiwania, w których wywołujący może porzucić zadanie.
async fn wire() {
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(2)).await;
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
        Box::pin(async {
            if radio(&self.0).connect_hangs {
                std::future::pending::<()>().await;
            }
            if radio(&self.0).link {
                Ok(())
            } else {
                Err(RigError::NotConnected)
            }
        })
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async {
            wire().await;
            let radio = radio(&self.0);
            if !radio.link {
                return Err(RigError::NotConnected);
            }
            Ok(RigState {
                frequency_hz: 14_074_000,
                ptt: radio.transmitting,
                connected: true,
                ..Default::default()
            })
        })
    }
    fn ptt_reading_fresh(&self) -> bool {
        let radio = radio(&self.0);
        radio.reads == Reads::Real && radio.link
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            if let RigCommand::SetPtt(on) = command {
                let mut radio = radio(&self.0);
                radio.ptt.push((Instant::now(), *on));
                if !radio.link {
                    return Err(RigError::NotConnected);
                }
                if *on {
                    radio.transmitting = true;
                } else if radio.deaf_to_off > 0 {
                    radio.deaf_to_off -= 1;
                } else {
                    radio.transmitting = false;
                }
            }
            wire().await;
            Ok(())
        })
    }
}

async fn station(reads: Reads, limit: Duration) -> (CatRuntime, RigId, Shared) {
    let shared = Arc::new(Mutex::new(Radio {
        ptt: Vec::new(),
        transmitting: false,
        deaf_to_off: 0,
        reads,
        link: true,
        connect_hangs: false,
    }));
    let rig_id = RigId::new("rig-a").unwrap();
    let (service, mut handle) = RigService::spawn(
        rig_id.clone(),
        Box::new(FakeRig(Arc::clone(&shared))),
        Duration::from_millis(200),
    );
    let service = service.with_tx_watchdog(limit);
    handle.attach_join_handle(tokio::spawn(service.run()));
    let mut hub = RigHub::new();
    hub.register_rig(rig_id.clone(), handle).unwrap();
    let runtime = CatRuntime::with_hub(hub);
    wait_until(&runtime, |rt| {
        rt.snapshot().rigs[&RigId::new("rig-a").unwrap()].lifecycle == RigServiceState::Ready
    })
    .await;
    (runtime, rig_id, shared)
}

async fn wait_until(runtime: &CatRuntime, done: impl Fn(&CatRuntime) -> bool) {
    for _ in 0..2_000 {
        if done(runtime) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("not reached: {:?}", runtime.snapshot());
}

fn tx_state(runtime: &CatRuntime) -> TxArbiterState {
    runtime.snapshot().tx_state
}

/// Odpytuje zadanie `polls` razy (za każdym razem dopiero po obudzeniu), potem je porzuca.
/// `true`, jeżeli skończyło się wcześniej.
async fn abandon_after<F: Future>(polls: usize, work: F) -> bool {
    let mut work = Box::pin(work);
    let mut left = polls;
    std::future::poll_fn(|cx| {
        if work.as_mut().poll(cx).is_ready() {
            return Poll::Ready(true);
        }
        left -= 1;
        if left == 0 {
            Poll::Ready(false)
        } else {
            Poll::Pending
        }
    })
    .await
}

/// Porzucenie ON w każdym punkcie oczekiwania: radio odbiera, a arbiter nigdy nie zostaje
/// w `Requesting`.
#[tokio::test(start_paused = true)]
async fn v160_abandoned_ptt_on_always_ends_in_receive() {
    let mut points = 0;
    for polls in 1.. {
        let (runtime, rig, shared) = station(Reads::Real, TX_WATCHDOG_TIMEOUT).await;
        let request = runtime.request_tx_confirmed(rig.clone(), LIMIT);
        if abandon_after(polls, request).await {
            break;
        }
        points += 1;
        assert!(
            !matches!(tx_state(&runtime), TxArbiterState::Requesting { .. }),
            "point {polls}: {:?}",
            tx_state(&runtime)
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(tx_state(&runtime), TxArbiterState::Idle, "point {polls}");
        assert!(!radio(&shared).transmitting, "point {polls}");
        assert!(on_count(&shared) <= 1);
        assert!(!runtime.tx_request_in_flight());
        // Stacja działa dalej.
        runtime
            .request_tx_confirmed(rig, LIMIT)
            .await
            .unwrap_or_else(|error| panic!("point {polls}: {error}"));
    }
    assert!(points >= 1, "the request must have a point to abandon");
}

/// To samo prosto na hubie: ON i OFF porzucone w dowolnym punkcie kończą się `Unknown`,
/// a `PTT OFF` wychodzi do radia bez udziału wywołującego.
#[tokio::test(start_paused = true)]
async fn v160_abandoned_hub_transition_is_unknown_and_sends_off() {
    for keying in [true, false] {
        let (runtime, rig, shared) = station(Reads::Real, TX_WATCHDOG_TIMEOUT).await;
        if !keying {
            runtime
                .request_tx_confirmed(rig.clone(), LIMIT)
                .await
                .unwrap();
        }
        let before = off_times(&shared).len();
        {
            let mut hub = runtime.hub().lock().await;
            let finished = if keying {
                abandon_after(1, hub.request_tx(&rig, LIMIT)).await
            } else {
                abandon_after(1, hub.release_tx(&rig, LIMIT)).await
            };
            assert!(!finished);
            assert!(
                matches!(hub.tx_arbiter().state(), TxArbiterState::Unknown { .. }),
                "keying {keying}: {:?}",
                hub.tx_arbiter().state()
            );
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!radio(&shared).transmitting, "keying {keying}");
        assert!(off_times(&shared).len() > before, "keying {keying}");
    }
}

/// OFF w stanie `Releasing` sprawdza RX: po odczycie `Idle`, bez niego `Unknown` i błąd.
#[tokio::test(start_paused = true)]
async fn v160_ptt_off_in_releasing_checks_receive() {
    for reads in [Reads::Real, Reads::Cached] {
        let (runtime, rig, shared) = station(reads, TX_WATCHDOG_TIMEOUT).await;
        {
            let mut hub = runtime.hub().lock().await;
            let arbiter = hub.tx_arbiter_mut_for_test();
            let id = RigCommandId::new(7_000);
            arbiter.begin_request(rig.clone(), id).unwrap();
            arbiter.confirm_owned(&rig, id).unwrap();
            arbiter.begin_release(&rig, id).unwrap();
        }
        radio(&shared).transmitting = true;
        let result = runtime.release_tx_confirmed(rig, LIMIT).await;
        assert!(!radio(&shared).transmitting);
        if reads == Reads::Real {
            assert_eq!(result, Ok(()));
            assert_eq!(tx_state(&runtime), TxArbiterState::Idle);
        } else {
            assert!(result.is_err(), "nobody has seen receive");
            assert!(matches!(tx_state(&runtime), TxArbiterState::Unknown { .. }));
        }
    }
}

/// Watchdog powtarza OFF co sekundę aż do świeżego RX i kończy w `Idle`.
#[tokio::test(start_paused = true)]
async fn v160_watchdog_repeats_ptt_off_until_receive_is_read() {
    let limit = Duration::from_secs(30);
    let (runtime, rig, shared) = station(Reads::Real, limit).await;
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .unwrap();
    let started = radio(&shared).ptt[0].0;
    radio(&shared).deaf_to_off = 2;

    tokio::time::sleep(limit - Duration::from_millis(500)).await;
    assert!(off_times(&shared).is_empty(), "not before the limit");
    tokio::time::sleep(Duration::from_secs(5)).await;

    let off = off_times(&shared);
    assert_eq!(off.len(), 3, "{off:?}");
    for (index, at) in off.iter().enumerate() {
        let expected = limit + Duration::from_secs(index as u64);
        let late = at.duration_since(started).saturating_sub(expected);
        assert!(late < Duration::from_millis(100), "{index}: {late:?}");
    }
    assert!(!radio(&shared).transmitting);
    assert_eq!(tx_state(&runtime), TxArbiterState::Idle);
    let stop = runtime.snapshot().rigs[&rig].tx_watchdog_stop.unwrap();
    assert_eq!((stop.limit, stop.attempts), (limit, 3));
    assert!(matches!(
        stop.outcome,
        TxWatchdogOutcome::ReceiveConfirmed(_)
    ));

    // Następne nadawanie ma własny limit i pierwsze OFF wystarcza.
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .unwrap();
    assert_eq!(runtime.snapshot().rigs[&rig].tx_watchdog_stop, None);
    tokio::time::sleep(limit + Duration::from_secs(5)).await;
    assert_eq!(off_times(&shared).len(), 4);
    assert_eq!(tx_state(&runtime), TxArbiterState::Idle);
}

/// Radio, które nie wraca do odbioru: po trzech próbach `Unknown` i koniec prób.
#[tokio::test(start_paused = true)]
async fn v160_watchdog_gives_up_with_unknown_and_an_alarm() {
    for reads in [Reads::Real, Reads::Cached] {
        let (runtime, rig, shared) = station(Reads::Real, TX_WATCHDOG_TIMEOUT).await;
        runtime
            .request_tx_confirmed(rig.clone(), LIMIT)
            .await
            .unwrap();
        {
            let mut radio = radio(&shared);
            radio.reads = reads;
            radio.deaf_to_off = if reads == Reads::Real { usize::MAX } else { 0 };
        }
        tokio::time::sleep(TX_WATCHDOG_TIMEOUT + Duration::from_secs(30)).await;
        assert_eq!(off_times(&shared).len(), TX_WATCHDOG_ATTEMPTS as usize);
        assert!(
            matches!(tx_state(&runtime), TxArbiterState::Unknown { .. }),
            "{reads:?}: {:?}",
            tx_state(&runtime)
        );
        let session = runtime.snapshot().rigs[&rig].clone();
        assert_eq!(
            session.tx_watchdog_stop.unwrap().outcome,
            TxWatchdogOutcome::Exhausted
        );
        assert!(session.tx_watchdog_expired);
        // Nowe ON jest zablokowane.
        assert!(runtime.request_tx_confirmed(rig, LIMIT).await.is_err());
        assert_eq!(on_count(&shared), 1);
    }
}

/// Radio przestało odpowiadać w trakcie nadawania: watchdog działa w `Degraded` i podczas
/// ponownego łączenia, które wisi, a OFF dochodzi po powrocie łącza.
#[tokio::test(start_paused = true)]
async fn v160_watchdog_works_without_a_link() {
    for connect_hangs in [false, true] {
        let limit = Duration::from_secs(30);
        let (runtime, rig, shared) = station(Reads::Real, limit).await;
        runtime
            .request_tx_confirmed(rig.clone(), LIMIT)
            .await
            .unwrap();
        {
            let mut radio = radio(&shared);
            radio.link = false;
            radio.connect_hangs = connect_hangs;
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
        assert_eq!(
            runtime.snapshot().rigs[&rig].lifecycle,
            RigServiceState::Degraded
        );
        assert!(off_times(&shared).is_empty());
        tokio::time::sleep(Duration::from_secs(20)).await;
        assert!(
            off_times(&shared).len() >= TX_WATCHDOG_ATTEMPTS as usize,
            "hangs {connect_hangs}: {:?}",
            off_times(&shared)
        );
        assert!(matches!(tx_state(&runtime), TxArbiterState::Unknown { .. }));
        // Łącze wraca: zaległe OFF wychodzi przed odczytem.
        {
            let mut radio = radio(&shared);
            radio.link = true;
            radio.connect_hangs = false;
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(!radio(&shared).transmitting, "hangs {connect_hangs}");
        assert_eq!(on_count(&shared), 1);
    }
}

/// Nadawania, którego program nie zaczął (mikrofon), watchdog nie dotyczy.
#[tokio::test(start_paused = true)]
async fn v160_watchdog_ignores_a_transmission_the_program_did_not_start() {
    let limit = Duration::from_secs(30);
    let (runtime, rig, shared) = station(Reads::Real, limit).await;
    // Także po wcześniejszym, zakończonym nadawaniu z programu.
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .unwrap();
    runtime
        .release_tx_confirmed(rig.clone(), LIMIT)
        .await
        .unwrap();
    assert_eq!(runtime.snapshot().rigs[&rig].tx_watchdog_at, None);
    radio(&shared).transmitting = true;
    tokio::time::sleep(limit * 5).await;
    assert!(radio(&shared).transmitting);
    assert_eq!(off_times(&shared).len(), 1);
}

/// Prawo do nadawania sprzed zadziałania watchdoga przepada razem z nadawaniem.
#[tokio::test(start_paused = true)]
async fn v160_watchdog_cancels_ptt_on_that_was_waiting() {
    let limit = Duration::from_secs(30);
    let (runtime, rig, shared) = station(Reads::Real, limit).await;
    runtime
        .request_tx_confirmed(rig.clone(), LIMIT)
        .await
        .unwrap();
    let hub = Arc::clone(runtime.hub());
    let busy = hub.lock().await;
    let waiting = tokio::spawn(runtime.request_tx_confirmed(rig, LIMIT));
    tokio::time::sleep(limit + Duration::from_secs(2)).await;
    drop(busy);
    assert!(waiting.await.unwrap().is_err());
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(on_count(&shared), 1);
    assert!(!radio(&shared).transmitting);
}

/// Czas watchdoga: stary plik i błędne wartości dają 3 minuty, reszta konfiguracji zostaje.
#[test]
fn v160_watchdog_time_is_read_leniently_and_has_no_off_switch() {
    let rig = RigId::new("rig-1").unwrap();
    let default = Duration::from_secs(180);
    assert_eq!(default, TX_WATCHDOG_TIMEOUT);
    let old = r#"{"schema_version":1,"rigs":[{"id":"rig-1","enabled":true,"display_name":"A",
        "backend":{"type":"Flrig","host":"127.0.0.1","port":12345}}]WD}"#;
    for (entry, expected) in [
        ("", default),
        (
            r#","tx_watchdog_secs":{"rig-1":30}"#,
            Duration::from_secs(30),
        ),
        (
            r#","tx_watchdog_secs":{"rig-1":600}"#,
            Duration::from_secs(600),
        ),
        (r#","tx_watchdog_secs":{"rig-1":29}"#, default),
        (r#","tx_watchdog_secs":{"rig-1":601}"#, default),
        (r#","tx_watchdog_secs":{"rig-1":0}"#, default),
        (r#","tx_watchdog_secs":{"rig-1":-5}"#, default),
        (r#","tx_watchdog_secs":{"rig-1":1e30}"#, default),
        (r#","tx_watchdog_secs":{"rig-1":"off"}"#, default),
        (r#","tx_watchdog_secs":{"rig-1":null}"#, default),
        (
            r#","tx_watchdog_secs":{"":60,"rig-1":60}"#,
            Duration::from_secs(60),
        ),
        (r#","tx_watchdog_secs":false"#, default),
        (r#","tx_watchdog_secs":null"#, default),
    ] {
        let config: CatStationConfig = serde_json::from_str(&old.replace("WD", entry))
            .unwrap_or_else(|e| panic!("{entry}: {e}"));
        assert_eq!(config.tx_watchdog(&rig), expected, "{entry}");
        assert_eq!(config.rigs.len(), 1);
        config.validate().unwrap();
        let again: CatStationConfig =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(again, config, "{entry}");
    }
    // Domyślna wartość nie dopisuje niczego do pliku.
    let mut config = CatStationConfig::default();
    config.set_tx_watchdog_secs(&rig, 180);
    assert!(!serde_json::to_string(&config).unwrap().contains("watchdog"));
    config.set_tx_watchdog_secs(&rig, 0);
    assert_eq!(config.tx_watchdog(&rig), default, "there is no off switch");
    config.set_tx_watchdog_secs(&rig, 45);
    assert_eq!(config.tx_watchdog(&rig), Duration::from_secs(45));
}
