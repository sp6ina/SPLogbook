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
use splogbook::cat::server::HamlibProxyServer;
use splogbook::cat::service::{RigService, RigServiceState, TxWatchdogOutcome};
use splogbook::cat::tx_arbiter::{OperatorRxConfirmation, TxArbiterError, TxArbiterState};
use std::collections::BTreeSet;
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
    /// Tempo z ostatniego `SetCwSpeed`; 0: jeszcze żadne.
    wpm: u8,
    /// Nadawanie z mikrofonu albo z PTT.
    ptt: bool,
    cw: CwAnswer,
    no_reading: bool,
    link_down: bool,
    /// Radio nie wykonuje `StopCw`.
    fails_stop: bool,
    /// Radio włącza nadajnik, ale nie odpowiada na `SetPtt(true)`.
    silent_on: bool,
    /// Do kiedy nadajnik kluczuje klucz lokalny (WinKeyer, DTR/RTS), poza poleceniami CAT.
    key_until: Option<Instant>,
    /// Radio nie zgłasza w odczycie nadawania z klucza lokalnego.
    hides_key: bool,
    /// Drugie radio stacji i to, czy oba nadawały naraz.
    neighbour: Option<Shared>,
    overlap: bool,
}

impl Radio {
    fn transmits(&self) -> bool {
        self.reports_transmitting() || self.keyed_locally()
    }

    fn keyed_locally(&self) -> bool {
        self.key_until.is_some_and(|until| until > Instant::now())
    }

    fn reports_transmitting(&self) -> bool {
        self.ptt
            || (self.keyed_locally() && !self.hides_key)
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
                ptt: rig.reports_transmitting(),
                connected: true,
                ..Default::default()
            })
        }))
    }
    fn ptt_reading_fresh(&self) -> bool {
        !radio(&self.0).no_reading
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        let neighbour = radio(&self.0).neighbour.clone();
        let neighbour_transmits = neighbour.is_some_and(|other| radio(&other).transmits());
        let silent = {
            let mut rig = radio(&self.0);
            if rig.link_down {
                return Box::pin(std::future::ready(Err(RigError::NotConnected)));
            }
            let now = Instant::now();
            rig.log.push((now, format!("{command:?}")));
            match command {
                RigCommand::SetPtt(on) => rig.ptt = *on,
                RigCommand::StopCw if rig.fails_stop => {
                    let refused = RigError::Rejected { code: -1 };
                    return Box::pin(std::future::ready(Err(refused)));
                }
                RigCommand::StopCw => rig.keying_until = None,
                // Wolniej: reszta bufora trwa dłużej. Szybciej: bufor idzie dawnym tempem.
                RigCommand::SetCwSpeed(wpm) => {
                    let before = std::mem::replace(&mut rig.wpm, *wpm);
                    if let Some(until) = rig.keying_until.filter(|until| *until > now)
                        && *wpm < before
                    {
                        let left = (until - now) * u32::from(before) / u32::from(*wpm);
                        rig.keying_until = Some(now + left);
                    }
                }
                RigCommand::SendCw(text) => {
                    let from = rig.keying_until.map_or(now, |until| until.max(now));
                    let wpm = if rig.wpm == 0 { WPM } else { rig.wpm };
                    rig.keying_until = Some(from + estimated_duration(text, wpm));
                    if rig.cw == CwAnswer::Fails {
                        return Box::pin(std::future::ready(Err(RigError::NotConnected)));
                    }
                }
                _ => {}
            }
            if matches!(command, RigCommand::SendCw(_) | RigCommand::SetPtt(true)) {
                rig.overlap |= neighbour_transmits;
            }
            (matches!(command, RigCommand::SendCw(_)) && rig.cw == CwAnswer::Silent)
                || (*command == RigCommand::SetPtt(true) && rig.silent_on)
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

/// Zgłaszający porzuca tekst, na który radio jeszcze nie odpowiedziało: radio dostaje `StopCw`
/// od razu, bez czekania na limit czasu polecenia.
#[tokio::test(start_paused = true)]
async fn v160_7a_an_abandoned_cw_text_is_stopped_at_once() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, a) = &station.rigs[0];
    radio(a).cw = CwAnswer::Silent;
    let (runtime, rig) = (station.runtime.clone(), rig.clone());
    let text = RigCommand::SendCw(TEXT.to_string());
    let sending = tokio::spawn(async move { runtime.execute_cmd_for_rig(rig, text, LONG).await });
    assert!(eventually(async || count(a, "SendCw") == 1).await);
    assert!(radio(a).transmits());

    let abandoned_at = Instant::now();
    sending.abort();
    tokio::time::sleep(STOP_LIMIT).await;
    let stopped = first(a, "StopCw").expect("StopCw reached the radio");
    assert!(stopped - abandoned_at <= STOP_LIMIT);
    assert!(!radio(a).transmits());
    assert_eq!(count(a, "SendCw"), 1, "no second text");
    assert!(eventually(async || key(&station, 1).await.is_ok()).await);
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

/// `SplitMix64`: powtarzalne losowanie.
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

/// Klucz lokalny przerywa tekst i oddaje dzierżawę, jak po `Idle`.
fn stop_local_key(station: &Station, index: usize) {
    let (rig, shared) = &station.rigs[index];
    if radio(shared).key_until.take().is_some() {
        station.runtime.try_end_local_cw(rig);
    }
}

/// Klucz lokalny zaczyna tekst, na który radio właśnie dostało dzierżawę.
fn press_local_key(station: &Station, index: usize, lasts: Duration) {
    let neighbour_transmits = radio(&station.rigs[1 - index].1).transmits();
    let mut keyed = radio(&station.rigs[index].1);
    let from = keyed
        .key_until
        .map_or(Instant::now(), |until| until.max(Instant::now()));
    keyed.key_until = Some(from + lasts);
    keyed.overlap |= neighbour_transmits;
}

/// Jeden przebieg: PTT, telegrafia przez CAT i z klucza lokalnego, brak potwierdzenia, zerwane
/// łącze i porzucone żądania na dwóch radiach, a na końcu „STOP nadawania”.
async fn random_run(seed: u64) {
    let mut dice = Dice(seed);
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let (a, b) = (&station.rigs[0].1, &station.rigs[1].1);
    radio(a).neighbour = Some(Arc::clone(b));
    radio(b).neighbour = Some(Arc::clone(a));
    for shared in [a, b] {
        radio(shared).hides_key = dice.roll(2) == 0;
    }
    let mut asked = [0_usize; 2];
    for _ in 0..4 + dice.roll(12) {
        tokio::time::sleep(Duration::from_millis(dice.roll(200))).await;
        let index = usize::from(dice.roll(2) == 1);
        let (rig, shared) = &station.rigs[index];
        let limit = Duration::from_millis(20 + dice.roll(400));
        match dice.roll(22) {
            0..=2 => {
                asked[index] += 1;
                radio(shared).silent_on = dice.roll(4) == 0;
                let on = tokio::spawn(station.runtime.request_tx_confirmed(rig.clone(), limit));
                if dice.roll(4) == 0 {
                    tokio::time::sleep(Duration::from_millis(dice.roll(80))).await;
                    on.abort();
                }
            }
            3..=5 => {
                asked[index] += 1;
                radio(shared).cw = match dice.roll(5) {
                    0 => CwAnswer::Silent,
                    1 => CwAnswer::Fails,
                    _ => CwAnswer::Works,
                };
                let text = if dice.roll(2) == 0 { TEXT } else { "TU" };
                let (runtime, rig) = (station.runtime.clone(), rig.clone());
                let sending = tokio::spawn(async move {
                    let text = RigCommand::SendCw(text.to_string());
                    let _ = runtime.execute_cmd_for_rig(rig, text, limit).await;
                });
                // Prawo do nadawania powstaje przy pierwszym odpytaniu: tekst ma być zlecony
                // przed następnym krokiem, a nie po „STOP nadawania”.
                tokio::task::yield_now().await;
                if dice.roll(4) == 0 {
                    radio(shared).fails_stop = dice.roll(4) == 0;
                    sending.abort();
                }
            }
            6 => drop(station.runtime.release_tx(rig.clone(), limit)),
            7 => drop(station.runtime.stop_cw_confirmed(rig.clone(), limit)),
            8 => {
                (0..2).for_each(|index| stop_local_key(&station, index));
                drop(station.runtime.stop_transmission(limit));
            }
            9 => station.runtime.set_frequency(7_000_000 + dice.roll(1000)),
            10 => radio(shared).link_down = true,
            11 => radio(shared).link_down = false,
            12 | 13 => {
                let text = if dice.roll(2) == 0 { TEXT } else { "TU" };
                let lasts = estimated_duration(text, WPM);
                if station.runtime.try_begin_local_cw(rig, lasts).is_ok() {
                    press_local_key(&station, index, lasts);
                }
            }
            // Zatrzymany tekst i od razu następny: nikt nie czeka na wynik zatrzymania.
            14 | 15 => {
                asked[index] += 1;
                radio(shared).cw = CwAnswer::Works;
                drop(station.runtime.stop_cw_confirmed(rig.clone(), limit));
                let text = RigCommand::SendCw(TEXT.to_string());
                let _ = station
                    .runtime
                    .execute_cmd_for_rig(rig.clone(), text, limit)
                    .await;
            }
            // Oddanie dzierżawy klucza przy zajętym hubie i od razu następny tekst klucza.
            16 | 17 => {
                station.runtime.set_frequency(7_000_000 + dice.roll(1000));
                tokio::task::yield_now().await;
                stop_local_key(&station, index);
                let lasts = estimated_duration(TEXT, WPM);
                if station.runtime.begin_local_cw(rig, lasts).await.is_ok() {
                    press_local_key(&station, index, lasts);
                }
            }
            // Klucz skończył albo przerwał tekst i od razu zaczął następny, a okno dowiaduje się
            // o końcu pierwszego dopiero teraz.
            18..=20 => {
                let ended = station.runtime.last_local_cw();
                radio(shared).key_until = None;
                let lasts = estimated_duration(TEXT, WPM);
                let next = station.runtime.begin_local_cw(rig, lasts).await.is_ok();
                if next {
                    press_local_key(&station, index, lasts);
                }
                if dice.roll(2) == 0 {
                    tokio::time::sleep(Duration::from_millis(dice.roll(50))).await;
                }
                station.runtime.try_end_local_cw_up_to(rig, ended);
            }
            _ => {
                stop_local_key(&station, index);
                // Oddanie dzierżawy, które czeka na zajęty hub, ma stanąć w kolejce przed
                // następnym tekstem.
                tokio::task::yield_now().await;
            }
        }
    }

    for (_, shared) in &station.rigs {
        let mut rig = radio(shared);
        (rig.link_down, rig.silent_on, rig.cw) = (false, false, CwAnswer::Works);
        rig.fails_stop = false;
    }
    (0..2).for_each(|index| stop_local_key(&station, index));
    let starts = |shared: &Shared| count(shared, "SendCw") + count(shared, "SetPtt(true)");
    let stop = station.runtime.stop_transmission(Duration::from_secs(20));
    // Żądania wysłane tuż przed STOP mogły już stać w kolejce radia.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let before: Vec<_> = station.rigs.iter().map(|(_, rig)| starts(rig)).collect();
    let _ = stop.await;
    let ready =
        |rig: &RigId| station.runtime.snapshot().rigs[rig].lifecycle == RigServiceState::Ready;
    let mut waited = 0;
    while !station.rigs.iter().all(|(rig, _)| ready(rig)) {
        assert!(waited < 1500, "seed {seed}: the link never came back");
        waited += 1;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    for (index, (rig, shared)) in station.rigs.iter().enumerate() {
        let state = radio(shared);
        let log: Vec<_> = state.log.iter().map(|(_, c)| c.clone()).collect();
        assert!(!state.transmits(), "seed {seed}, {rig} transmits: {log:?}");
        assert!(!state.overlap, "seed {seed}: two radios at once: {log:?}");
        drop(state);
        assert_eq!(starts(shared), before[index], "seed {seed}: late: {log:?}");
        assert!(starts(shared) <= asked[index], "seed {seed}: {log:?}");
    }
    let hub = station.runtime.hub();
    let state = hub.lock().await.tx_arbiter().state().clone();
    assert!(
        matches!(state, TxArbiterState::Idle | TxArbiterState::Unknown { .. }),
        "seed {seed}: {state:?}"
    );
}

/// Po „STOP nadawania” żadne radio nie nadaje, nic nie wychodzi później ani dwa razy, a przez cały
/// przebieg nigdy nie nadawały dwa radia naraz: także wtedy, gdy jedno kluczuje klucz lokalny.
#[test]
fn v160_7a_random_cw_and_ptt_always_end_in_receive() {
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

async fn poll_hub(station: &Station) {
    station.runtime.hub().lock().await.poll_service_health();
}

async fn tx_state(station: &Station) -> TxArbiterState {
    let hub = station.runtime.hub().lock().await;
    hub.tx_arbiter().state().clone()
}

/// Operator zgłasza OFF pierwszego radia, a potem potwierdza w oknie stanu TX, że ono odbiera.
async fn operator_confirms_receive(station: &Station) {
    let rig = &station.rigs[0].0;
    let off = RigCommand::SetPtt(false);
    let released = station
        .runtime
        .execute_cmd_for_rig(rig.clone(), off, Duration::from_secs(3))
        .await;
    assert!(released.is_err(), "the radio gives no reading");
    let mut hub = station.runtime.hub().lock().await;
    let confirmation = OperatorRxConfirmation {
        rigs: BTreeSet::from([rig.clone()]),
        generation: hub.tx_arbiter().generation(),
    };
    hub.confirm_receive_by_operator(&confirmation)
        .expect("confirmed");
    assert_eq!(*hub.tx_arbiter().state(), TxArbiterState::Idle);
}

/// Tekst przez CAT zatrzymany, a potem klucz lokalny na tym samym radiu: drugie radio czeka, aż
/// klucz skończy.
#[tokio::test(start_paused = true)]
async fn v160_7a1_a_stopped_cat_text_does_not_end_the_lease_of_the_local_key() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, _) = &station.rigs[0];
    send(&station, 0, TEXT).await.expect("accepted");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let stopped = station.runtime.stop_cw_confirmed(rig.clone(), LIMIT).await;
    stopped.expect("stopped");
    tokio::time::sleep(Duration::from_secs(5)).await;

    let lasts = Duration::from_secs(20);
    station
        .runtime
        .try_begin_local_cw(rig, lasts)
        .expect("lease");
    let started = Instant::now();
    while started.elapsed() < lasts {
        poll_hub(&station).await;
        assert!(key(&station, 1).await.is_err(), "the local key is keying");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(count(&station.rigs[1].1, "SetPtt(true)"), 0);
    station.runtime.try_end_local_cw(rig);
    key(&station, 1).await.expect("the local key has finished");
}

/// Limit czasu zatrzymał PTT, radio milczało, a operator potwierdził odbiór: klucz lokalny nadaje
/// potem bez nowej blokady.
#[tokio::test(start_paused = true)]
async fn v160_7a1_an_old_limit_stop_does_not_block_the_local_key() {
    let station = station(&["rig-a", "rig-b"], Duration::from_secs(2)).await;
    let (rig, a) = &station.rigs[0];
    key(&station, 0).await.expect("on");
    radio(a).no_reading = true;
    tokio::time::sleep(Duration::from_secs(8)).await;
    poll_hub(&station).await;
    let stop = station.runtime.snapshot().rigs[rig].tx_watchdog_stop;
    assert_eq!(stop.unwrap().outcome, TxWatchdogOutcome::Exhausted);
    assert!(matches!(
        tx_state(&station).await,
        TxArbiterState::Unknown { .. }
    ));
    operator_confirms_receive(&station).await;

    for text in 0..3 {
        let lease = station
            .runtime
            .try_begin_local_cw(rig, Duration::from_secs(5));
        assert_eq!(lease, Ok(()), "text {text}");
        poll_hub(&station).await;
        assert_eq!(tx_state(&station).await, TxArbiterState::Idle, "{text}");
        assert!(key(&station, 1).await.is_err(), "the local key is keying");
        station.runtime.try_end_local_cw(rig);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    key(&station, 1).await.expect("the local key has finished");
}

/// Tekst przez CAT zatrzymany przez limit bez łącza: stan jest nieznany raz. Po potwierdzeniu
/// operatora blokada nie wraca, choć szacowany czas tekstu jeszcze trwa.
#[tokio::test(start_paused = true)]
async fn v160_7a1_a_limit_stop_makes_the_state_unknown_only_once() {
    let station = station(&["rig-a", "rig-b"], Duration::from_secs(30)).await;
    let (rig, a) = &station.rigs[0];
    send(&station, 0, &TEXT.repeat(12)).await.expect("accepted");
    radio(a).link_down = true;
    tokio::time::sleep(Duration::from_secs(40)).await;
    poll_hub(&station).await;
    let stop = station.runtime.snapshot().rigs[rig].tx_watchdog_stop;
    assert_eq!(stop.unwrap().outcome, TxWatchdogOutcome::Exhausted);
    assert!(matches!(
        tx_state(&station).await,
        TxArbiterState::Unknown { .. }
    ));
    operator_confirms_receive(&station).await;
    for _ in 0..5 {
        poll_hub(&station).await;
        assert_eq!(tx_state(&station).await, TxArbiterState::Idle);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Klucz lokalny, a potem tekst przez CAT na tym samym radiu: koniec jednego nie odblokowuje
/// drugiego radia, dopóki trwa drugi.
#[tokio::test(start_paused = true)]
async fn v160_7a1_the_local_key_and_a_cat_text_end_separately() {
    // `StopCw` kończy tekst w radiu, a klucz nadaje dalej do swojego czasu.
    let first = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, _) = &first.rigs[0];
    let lasts = Duration::from_secs(10);
    let started = Instant::now();
    first.runtime.try_begin_local_cw(rig, lasts).expect("lease");
    send(&first, 0, TEXT).await.expect("accepted");
    let stopped = first.runtime.stop_cw_confirmed(rig.clone(), LIMIT).await;
    stopped.expect("stopped");
    while started.elapsed() < lasts {
        poll_hub(&first).await;
        assert!(key(&first, 1).await.is_err(), "the local key is keying");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // Zapas dzierżawy to 2 s: czas zatrzymanego tekstu już się nie liczy.
    tokio::time::sleep(Duration::from_secs(3)).await;
    key(&first, 1).await.expect("the time of the key is over");

    // Klucz skończył pierwszy, a radio dalej nadaje tekst.
    let second = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, a) = &second.rigs[0];
    second
        .runtime
        .try_begin_local_cw(rig, lasts)
        .expect("lease");
    send(&second, 0, TEXT).await.expect("accepted");
    tokio::time::sleep(Duration::from_secs(1)).await;
    second.runtime.try_end_local_cw(rig);
    while radio(a).transmits() {
        poll_hub(&second).await;
        assert!(key(&second, 1).await.is_err(), "rig-a is still keying");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(eventually(async || key(&second, 1).await.is_ok()).await);
}

/// Program podłączony przez proxy nadaje tekst (`b …`) i się rozłącza. Klucz lokalny, który
/// zaczął przed tym albo po tym, trzyma drugie radio.
#[tokio::test]
async fn v160_7a1_a_proxy_client_that_leaves_does_not_end_the_lease_of_the_local_key() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for key_first in [false, true] {
        let station = station(&["rig-a", "rig-b"], LONG).await;
        let (rig, a) = &station.rigs[0];
        let (proxy, _commands) = HamlibProxyServer::new(0, Arc::default());
        let proxy = proxy.with_runtime(station.runtime.clone(), rig.clone());
        let listener = proxy.bind_listener().expect("a free port");
        let address = listener.local_addr().expect("address");
        let serving = tokio::spawn(async move {
            let _ = proxy.run_on(listener).await;
        });
        // Zegar jest prawdziwy, więc hub bywa zajęty odczytem radia: dzierżawa na niego czeka.
        let lease = || station.runtime.begin_local_cw(rig, Duration::from_secs(60));
        if key_first {
            lease().await.expect("lease");
        }
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client.write_all(b"b CQ TEST\n").await.unwrap();
        let mut answer = [0; 7];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"RPRT 0\n");
        drop(client);
        assert!(eventually(async || count(a, "StopCw") == 1).await);
        // Rozłączenie rozlicza `StopCw` w hubie chwilę po tym, jak radio je wykonało.
        tokio::time::sleep(Duration::from_millis(300)).await;
        if !key_first {
            lease().await.expect("lease");
        }
        for _ in 0..5 {
            poll_hub(&station).await;
            let refused = key(&station, 1).await;
            assert!(refused.is_err(), "key first: {key_first}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(count(&station.rigs[1].1, "SetPtt(true)"), 0);
        station.runtime.try_end_local_cw(rig);
        assert!(eventually(async || key(&station, 1).await.is_ok()).await);
        serving.abort();
    }
}

/// Nowy tekst zaraz po żądaniu `StopCw`, na którego wynik ktoś jeszcze czeka: wynik dotyczy tylko
/// starego tekstu, a drugie radio czeka na koniec nowego.
#[tokio::test(start_paused = true)]
async fn v160_7b_a_stop_does_not_end_the_lease_of_a_later_text() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, a) = &station.rigs[0];
    send(&station, 0, TEXT).await.expect("accepted");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let stop = station.runtime.stop_cw_confirmed(rig.clone(), LIMIT);
    send(&station, 0, TEXT).await.expect("the new text");
    stop.await.expect("the old text is stopped");
    assert_eq!(count(a, "StopCw"), 1);
    assert!(radio(a).transmits());
    while radio(a).transmits() {
        poll_hub(&station).await;
        assert!(key(&station, 1).await.is_err(), "rig-a sends the new text");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(count(&station.rigs[1].1, "SetPtt(true)"), 0);
    assert!(eventually(async || key(&station, 1).await.is_ok()).await);

    // Następne żądanie kończy także nowy tekst.
    let station = self::station(&["rig-a", "rig-b"], LONG).await;
    let rig = &station.rigs[0].0;
    send(&station, 0, TEXT).await.expect("accepted");
    let first = station.runtime.stop_cw_confirmed(rig.clone(), LIMIT);
    send(&station, 0, TEXT).await.expect("the new text");
    let second = station.runtime.stop_cw_confirmed(rig.clone(), LIMIT);
    second.await.expect("stopped");
    first.await.expect("stopped");
    key(&station, 1).await.expect("both texts are over");
}

/// Oddanie dzierżawy klucza, które czekało na zajęty hub, dotyczy tekstu, który ją wziął.
#[tokio::test(start_paused = true)]
async fn v160_7b_a_late_end_does_not_release_the_next_text_of_the_local_key() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let rig = &station.rigs[0].0;
    let lasts = Duration::from_secs(10);
    let runtime = &station.runtime;
    runtime.try_begin_local_cw(rig, lasts).expect("lease");
    let busy = runtime.hub().lock().await;
    runtime.try_end_local_cw(rig);
    let next = runtime.begin_local_cw(rig, lasts);
    let (next, ()) = tokio::join!(next, async { drop(busy) });
    next.expect("the next text");
    let started = Instant::now();
    while started.elapsed() < lasts {
        poll_hub(&station).await;
        assert!(key(&station, 1).await.is_err(), "the local key is keying");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    runtime.try_end_local_cw(rig);
    key(&station, 1).await.expect("the local key has finished");

    // Bez następnego tekstu spóźnione oddanie zwalnia drugie radio.
    let station = self::station(&["rig-a", "rig-b"], LONG).await;
    let rig = &station.rigs[0].0;
    let runtime = &station.runtime;
    runtime.try_begin_local_cw(rig, lasts).expect("lease");
    let busy = runtime.hub().lock().await;
    runtime.try_end_local_cw(rig);
    drop(busy);
    tokio::time::sleep(Duration::from_millis(100)).await;
    key(&station, 1).await.expect("released");
}

/// Porzucony tekst, którego radio nie zatrzymało: stan jest nieznany, a drugie radio czeka. Sama
/// cisza po `StopCw` nie znaczy, że radio odbiera.
#[tokio::test(start_paused = true)]
async fn v160_7c_an_abandoned_text_that_does_not_stop_leaves_the_state_unknown() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    let (rig, a) = &station.rigs[0];
    radio(a).cw = CwAnswer::Silent;
    radio(a).no_reading = true;
    let (runtime, rig) = (station.runtime.clone(), rig.clone());
    let text = RigCommand::SendCw("TU".to_string());
    let sending = tokio::spawn(async move { runtime.execute_cmd_for_rig(rig, text, LONG).await });
    assert!(eventually(async || count(a, "SendCw") == 1).await);
    radio(a).fails_stop = true;
    sending.abort();
    tokio::time::sleep(Duration::from_secs(1)).await;
    poll_hub(&station).await;
    let state = tx_state(&station).await;
    assert!(matches!(state, TxArbiterState::Unknown { .. }), "{state:?}");
    // Szacowany czas krótkiego tekstu dawno minął, a radio nadal milczy.
    tokio::time::sleep(Duration::from_secs(30)).await;
    poll_hub(&station).await;
    assert!(key(&station, 1).await.is_err(), "rig-a may be keying");
}

async fn set_speed(station: &Station, rig: usize, wpm: u8) {
    let rig_id = station.rigs[rig].0.clone();
    let speed = RigCommand::SetCwSpeed(wpm);
    let set = station.runtime.execute_cmd_for_rig(rig_id, speed, LIMIT);
    set.await.expect("speed accepted");
}

async fn lease_left(station: &Station) -> Duration {
    let hub = station.runtime.hub().lock().await;
    hub.tx_arbiter().cw_lease_remaining().unwrap_or_default()
}

/// Tekst, który mieścił się w limicie, po zwolnieniu tempa już się nie mieści: limit i tak go
/// zatrzymuje (`RG-1-MED-01`).
#[tokio::test(start_paused = true)]
async fn v160_7c_a_slower_speed_starts_the_time_limit() {
    let limit = Duration::from_secs(30);
    let station = station(&["rig-a", "rig-b"], limit).await;
    let a = &station.rigs[0].1;
    set_speed(&station, 0, 40).await;
    let text = TEXT.repeat(2);
    assert!(estimated_duration(&text, 40) < limit && estimated_duration(&text, 10) > limit * 2);
    let started = Instant::now();
    send(&station, 0, &text).await.expect("accepted");
    set_speed(&station, 0, 10).await;
    tokio::time::sleep_until(started + Duration::from_secs(29)).await;
    assert_eq!(count(a, "StopCw"), 0);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let stopped = first(a, "StopCw").expect("the limit stops the text");
    assert!(stopped - started >= limit && stopped - started <= limit + LIMIT);
    assert!(!radio(a).transmits());
}

/// Szybsze tempo nie skraca czuwania nad tekstem, który radio nadaje dalej dawnym tempem,
/// a powrót do wolniejszego nie liczy tej samej reszty drugi raz.
#[tokio::test(start_paused = true)]
async fn v160_7c_a_faster_speed_shortens_nothing() {
    let station = station(&["rig-a", "rig-b"], LONG).await;
    set_speed(&station, 0, 10).await;
    send(&station, 0, TEXT).await.expect("accepted");
    let before = lease_left(&station).await;
    for wpm in [40, 10, 40, 10, 40] {
        set_speed(&station, 0, wpm).await;
    }
    let after = lease_left(&station).await;
    assert!(
        before - after < Duration::from_secs(1),
        "{before:?} {after:?}"
    );
    assert!(after <= before, "the rest is not counted twice: {after:?}");
    // Następny tekst czeka za resztą, która może iść jeszcze dawnym tempem.
    send(&station, 0, TEXT).await.expect("accepted");
    assert!(lease_left(&station).await >= after + estimated_duration(TEXT, 10));
}

/// To samo dla limitu: szybsze tempo w trakcie tekstu nie odwołuje czuwania.
#[tokio::test(start_paused = true)]
async fn v160_7c_a_faster_speed_does_not_hide_the_text_from_the_time_limit() {
    let limit = Duration::from_secs(30);
    let station = station(&["rig-a"], limit).await;
    let a = &station.rigs[0].1;
    set_speed(&station, 0, 10).await;
    let call = "CQ CQ DE SP6INA";
    let (slow, fast) = (estimated_duration(call, 10), estimated_duration(call, 40));
    assert!(slow < limit && fast * 5 < limit && slow + fast * 4 > limit);
    let started = Instant::now();
    send(&station, 0, call).await.expect("accepted");
    set_speed(&station, 0, 40).await;
    for _ in 0..4 {
        send(&station, 0, call).await.expect("accepted");
    }
    tokio::time::sleep(limit + LIMIT).await;
    let stopped = first(a, "StopCw").expect("the limit stops the text");
    assert!(stopped - started >= limit);
}

/// Hub zajęty tak długo, że dzierżawa klucza zdążyła minąć: zwolnienie tempa nie ginie, a reszta
/// tekstu dostaje dzierżawę z powrotem. Tekst, który się skończył, już nie.
#[tokio::test(start_paused = true)]
async fn v160_7c_a_busy_hub_does_not_lose_a_slower_speed() {
    for ended in [false, true] {
        let station = station(&["rig-a", "rig-b"], LONG).await;
        let rig = station.rigs[0].0.clone();
        let lasts = Duration::from_secs(10);
        station
            .runtime
            .try_begin_local_cw(&rig, lasts)
            .expect("free");
        let hub = station.runtime.hub().lock().await;
        station.runtime.slow_local_cw(&rig, 40, 10);
        if ended {
            station.runtime.try_end_local_cw(&rig);
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
        drop(hub);
        tokio::time::sleep(Duration::from_millis(10)).await;
        let left = lease_left(&station).await;
        if ended {
            assert_eq!(left, Duration::ZERO);
            assert!(key(&station, 1).await.is_ok());
        } else {
            assert!(left >= Duration::from_secs(19), "{left:?}");
            assert!(key(&station, 1).await.is_err(), "rig-a is keying");
        }
    }
}
