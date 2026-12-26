// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #9 (9B.2): kolejność i opóźnienie ścieżki `Klawisz → CAT / PTT OFF`.
//!
//! **Zero sprzętu, zero portów szeregowych, zero RF.** Radio to atrapa w pamięci:
//! [`TimedRig`] (produkcyjny trait `RigBackend`, znacznik `Instant` przy wejściu polecenia do
//! sterownika) albo produkcyjny `KenwoodBackend` na `tokio::io::duplex` z atrapą drutu
//! (`tests/support/kenwood_wire.rs`, znacznik odbioru bajtów `TX;`/`RX;`/`FA…;`). Produkcyjna
//! ścieżka PTT, `RigService` i `CatRuntime` są używane bez zmian (O11).
//!
//! * Zawsze uruchamiane, deterministyczne testy kolejności (bez progów czasowych):
//!   - `PTT OFF` zawsze dociera do radia **dokładnie raz** i wyprzedza wszystkie polecenia
//!     oczekujące na hub (`v1.6.0` 5A, `3.1`; w `v1.5.0` stało za nimi — ustalenie **F-b**).
//!   - `Abort` CW wyprzedza zakolejkowany tekst i czyści zaległą kolejkę.
//! * Opt-in benchmark (`SPLOG_RUN_CAT_LATENCY=1`, wyłącznie `--release`): 200 próbek na
//!   scenariusz, raport JSON (`SPLOG_CAT_LATENCY_REPORT`, domyślnie
//!   `target/perf/perf_v150_cat_latency.json`). Wiążące (fail-closed) są scenariusze bezczynności
//!   L1/L2 (p99 ≤ 5 ms dla polecenia CAT i p99 ≤ 10 ms dla `PTT OFF`) oraz od `v1.6.0` 5A
//!   `PTT OFF` w czasie `poll()` (F-a) i przy zajętym hubie (F-b): p99 ≤ 25 ms. L0 (klawisz
//!   w headless `egui::Context`, obejmuje czas klatki), polecenia CAT w czasie `poll()`
//!   i `Abort` CW są raportowe.

#[path = "support/kenwood_wire.rs"]
mod kenwood_wire;

use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use splogbook::cat::cw_keyer::{CW_TEXT_CAPACITY, CwCommand, CwKeyerKind, spawn_cat_keyer};
use splogbook::cat::hub::RigHub;
use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use splogbook::cat::routing::{RigId, RigTarget};
use splogbook::cat::runtime::CatRuntime;
use splogbook::cat::service::{RigService, RigServiceState};
use splogbook::cat::tx_arbiter::TxArbiterState;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const RUN_ENV: &str = "SPLOG_RUN_CAT_LATENCY";
const REPORT_ENV: &str = "SPLOG_CAT_LATENCY_REPORT";
const SAMPLES: usize = 200;
/// Wiążące budżety D-13 (§5.6): polecenie CAT / PTT OFF, p99, bezczynność.
const BUDGET_CAT_MS: f64 = 5.0;
const BUDGET_PTT_OFF_MS: f64 = 10.0;
/// Budżet `PTT OFF` w czasie odczytu i przy zajętym hubie (`v1.6.0` 5A, `3.1`), p99.
const BUDGET_CONTENDED_PTT_OFF_MS: f64 = 25.0;
/// Limit czasu oczekiwania na pojawienie się polecenia w atrapie (bezpiecznik, nie próg).
const WAIT: Duration = Duration::from_secs(5);
/// Limit czasu żądań TX jak w GUI (`app_cat.rs`).
const TX_TIMEOUT: Duration = Duration::from_millis(1500);
/// Cisza przed próbką bezczynności (zakończone przejście TX).
const QUIET: Duration = Duration::from_millis(20);
/// Poll produkcyjnego `KenwoodBackend` trwa ≥ 50 ms (okno ramek AI, `kenwood/backend.rs`):
/// bezczynność L2 czeka dłużej, aby poll po poleceniu był zakończony.
const KENWOOD_QUIET: Duration = Duration::from_millis(80);

type Log = Arc<Mutex<Vec<(Instant, String)>>>;

fn entries(log: &Log) -> Vec<(Instant, String)> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Zachowanie atrapy radia.
#[derive(Clone, Default)]
struct Timing {
    /// Czas trwania `poll()` (F-a).
    poll_delay: Duration,
    /// `SetFrequency(slow_hz)` trwa `slow` (polecenie w toku blokujące hub — F-b).
    slow_hz: u64,
    slow: Duration,
    /// `SetFrequency(gate_hz)` czeka na zwolnienie bramki przez test (kolejność deterministyczna).
    gate_hz: u64,
    gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Czas „nadawania” każdego `SendCw`.
    cw_delay: Duration,
}

/// Atrapa radia: zapisuje `Instant` wejścia każdego polecenia do sterownika.
struct TimedRig {
    log: Log,
    ptt: bool,
    timing: Timing,
}

impl RigBackend for TimedRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        let state = RigState {
            frequency_hz: 14_074_000,
            ptt: self.ptt,
            connected: true,
            ..Default::default()
        };
        let delay = self.timing.poll_delay;
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            Ok(state)
        })
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((Instant::now(), format!("{command:?}")));
        if let RigCommand::SetPtt(on) = command {
            self.ptt = *on;
        }
        let timing = self.timing.clone();
        let command = command.clone();
        Box::pin(async move {
            match command {
                RigCommand::SetFrequency(hz) if hz == timing.slow_hz && hz != 0 => {
                    tokio::time::sleep(timing.slow).await;
                }
                RigCommand::SetFrequency(hz) if hz == timing.gate_hz && hz != 0 => {
                    if let Some(gate) = &timing.gate {
                        let _permit = gate.acquire().await;
                    }
                }
                RigCommand::SendCw(_) if !timing.cw_delay.is_zero() => {
                    tokio::time::sleep(timing.cw_delay).await;
                }
                _ => {}
            }
            Ok(())
        })
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Stacja: `CatRuntime` → `RigHub` → `RigService` → backend (produkcyjnie, bez zmian).
struct Station {
    runtime: CatRuntime,
    rig_id: RigId,
}

async fn station_with(backend: Box<dyn RigBackend>, poll_interval: Duration) -> Station {
    let rig_id = RigId::new("bench").expect("valid rig id");
    let (service, mut handle) = RigService::spawn(rig_id.clone(), backend, poll_interval);
    let worker = tokio::spawn(service.run());
    handle.attach_join_handle(worker);
    let mut hub = RigHub::new();
    hub.register_rig(rig_id.clone(), handle)
        .expect("register rig");
    let runtime = CatRuntime::with_hub(hub);
    runtime.set_active_rx(RigTarget::rig_only(rig_id.clone()));
    runtime.set_active_tx(RigTarget::rig_only(rig_id.clone()));
    let deadline = Instant::now() + WAIT;
    // `set_active_rx` / `set_active_tx` są asynchroniczne: czekamy, aż hub je zastosuje.
    while {
        let snapshot = runtime.snapshot();
        snapshot
            .rigs
            .get(&rig_id)
            .is_none_or(|rig| rig.lifecycle != RigServiceState::Ready)
            || snapshot.active_rx.is_none()
            || snapshot.active_tx.is_none()
    } {
        assert!(
            Instant::now() < deadline,
            "radio-atrapa nie osiągnęła stanu Ready"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Station { runtime, rig_id }
}

async fn timed_station(timing: Timing, poll_interval: Duration) -> (Station, Log) {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let rig = TimedRig {
        log: Arc::clone(&log),
        ptt: false,
        timing,
    };
    (station_with(Box::new(rig), poll_interval).await, log)
}

/// Czeka na pierwsze polecenie `entry` zapisane w atrapie po chwili `since`.
async fn wait_entry(log: &Log, entry: &str, since: Instant) -> Instant {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some((at, _)) = entries(log)
            .into_iter()
            .find(|(at, e)| *at >= since && e == entry)
        {
            return at;
        }
        assert!(
            Instant::now() < deadline,
            "polecenie {entry} nie dotarło do radia"
        );
        tokio::time::sleep(Duration::from_micros(200)).await;
    }
}

/// Przejęcie nadawania (na atrapie) — `PTT OFF` jest przyjmowane tylko od właściciela TX.
async fn acquire_tx(station: &Station) {
    station
        .runtime
        .request_tx_confirmed(station.rig_id.clone(), TX_TIMEOUT)
        .await
        .expect("TX na atrapie");
}

/// Stan TX ustabilizowany: migawka `CatRuntime` pokazuje nadawanie (pętla synchronizacji
/// obsłużyła przejście), potem cisza `QUIET` — jak operator naciskający PTT OFF chwilę po
/// rozpoczęciu nadawania, a nie w trakcie samego przejścia.
async fn wait_tx_settled(station: &Station) {
    let deadline = Instant::now() + WAIT;
    while !matches!(
        station.runtime.snapshot().tx_state,
        TxArbiterState::Owned { .. }
    ) {
        assert!(Instant::now() < deadline, "migawka nie pokazała TX");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(QUIET).await;
}

async fn wait_idle(station: &Station) {
    let deadline = Instant::now() + WAIT;
    while !matches!(station.runtime.snapshot().tx_state, TxArbiterState::Idle) {
        assert!(Instant::now() < deadline, "arbiter TX nie wrócił do Idle");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

// =============================================================================================
// Zawsze uruchamiane, deterministyczne testy kolejności (bez progów czasowych)
// =============================================================================================

/// `PTT OFF` dociera do radia dokładnie raz, w trakcie czekania na odpowiedź polecenia w toku
/// i przed wszystkimi poleceniami oczekującymi na hub; te polecenia nie giną, a arbiter wraca do Idle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_cat_order_ptt_off_reaches_the_radio_once_before_waiting_commands() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let timing = Timing {
        gate_hz: 7_000_000,
        gate: Some(Arc::clone(&gate)),
        ..Timing::default()
    };
    let (station, log) = timed_station(timing, Duration::from_millis(250)).await;
    acquire_tx(&station).await;

    let start = Instant::now();
    // Polecenie w toku trzyma hub (bramka zamknięta przez test).
    station.runtime.set_frequency(7_000_000);
    wait_entry(&log, "SetFrequency(7000000)", start).await;
    // Trzy polecenia CAT oczekują na hub, potem PTT OFF.
    for hz in [7_001_000, 7_002_000, 7_003_000] {
        station.runtime.set_frequency(hz);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    station
        .runtime
        .release_tx(station.rig_id.clone(), TX_TIMEOUT);
    // Bramka jest zamknięta: OFF przerywa polecenie w toku i nie czeka na jego odpowiedź.
    wait_entry(&log, "SetPtt(false)", start).await;
    for hz in [7_001_000, 7_002_000, 7_003_000] {
        wait_entry(&log, &format!("SetFrequency({hz})"), start).await;
    }
    wait_idle(&station).await;
    let commands: Vec<String> = entries(&log)
        .into_iter()
        .filter(|(at, _)| *at >= start)
        .map(|(_, e)| e)
        .collect();
    assert_eq!(
        commands.iter().filter(|c| *c == "SetPtt(false)").count(),
        1,
        "PTT OFF dokładnie raz: {commands:?}"
    );
    assert_eq!(
        commands.first().map(String::as_str),
        Some("SetFrequency(7000000)")
    );
    assert_eq!(
        commands.get(1).map(String::as_str),
        Some("SetPtt(false)"),
        "PTT OFF wyprzedza polecenia oczekujące na hub: {commands:?}"
    );
    let mut queued: Vec<&str> = commands[2..].iter().map(String::as_str).collect();
    queued.sort_unstable();
    assert_eq!(
        queued,
        [
            "SetFrequency(7001000)",
            "SetFrequency(7002000)",
            "SetFrequency(7003000)"
        ],
        "{commands:?}"
    );
}

/// `Abort` CW wyprzedza zakolejkowany tekst (pełna kolejka) i czyści zaległości: po `StopCw`
/// żaden tekst nie dociera do radia.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v150_cat_order_cw_abort_preempts_queued_text_and_clears_the_queue() {
    let timing = Timing {
        cw_delay: Duration::from_millis(100),
        ..Timing::default()
    };
    let (station, log) = timed_station(timing, Duration::from_millis(250)).await;
    let start = Instant::now();
    let keyer = spawn_cat_keyer(
        station.runtime.clone(),
        station.rig_id.clone(),
        CwKeyerKind::Tci,
        25,
    );
    wait_entry(&log, "SetCwSpeed(25)", start).await;
    let mut queued = 0;
    for index in 0..CW_TEXT_CAPACITY + 8 {
        if keyer.try_send(CwCommand::Send(format!("M{index}"))).is_ok() {
            queued += 1;
        }
    }
    assert!(
        queued >= CW_TEXT_CAPACITY,
        "kolejka tekstu pełna ({queued})"
    );
    wait_entry(&log, "SendCw(\"M0\")", start).await;
    assert!(keyer.send(CwCommand::Abort));
    wait_entry(&log, "StopCw", start).await;
    // Zaległe polecenia miałyby czas dotrzeć — żadne nie może.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let commands: Vec<String> = entries(&log).into_iter().map(|(_, e)| e).collect();
    let stop = commands
        .iter()
        .position(|c| c == "StopCw")
        .expect("StopCw dotarło do radia");
    assert_eq!(
        commands.iter().filter(|c| *c == "StopCw").count(),
        1,
        "{commands:?}"
    );
    assert!(
        commands[stop..].iter().all(|c| !c.starts_with("SendCw")),
        "tekst po Abort: {commands:?}"
    );
    let sent = commands.iter().filter(|c| c.starts_with("SendCw")).count();
    assert!(
        sent <= 2,
        "Abort nie czekał na kolejkę ({sent} makr wysłanych): {commands:?}"
    );
    drop(keyer);
}

// =============================================================================================
// Opt-in benchmark
// =============================================================================================

struct Scenario {
    name: &'static str,
    level: &'static str,
    /// Wiążący budżet p99 [ms] (fail-closed) albo `None` (raport).
    budget_ms: Option<f64>,
    samples_ms: Vec<f64>,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Percentyl metodą najbliższej rangi (jak `perf_v141_baseline`).
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn stats(samples: &[f64]) -> serde_json::Value {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    serde_json::json!({
        "n": sorted.len(),
        "p50_ms": round(percentile(&sorted, 0.50)),
        "p95_ms": round(percentile(&sorted, 0.95)),
        "p99_ms": round(percentile(&sorted, 0.99)),
        "max_ms": round(sorted.last().copied().unwrap_or(f64::NAN)),
        "min_ms": round(sorted.first().copied().unwrap_or(f64::NAN)),
    })
}

fn p99(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    percentile(&sorted, 0.99)
}

/// L1: `CatRuntime::set_frequency` → `execute(SetFrequency)` w atrapie.
async fn l1_cat(station: &Station, log: &Log, base_hz: u64) -> Vec<f64> {
    let mut samples = Vec::with_capacity(SAMPLES);
    for i in 0..SAMPLES as u64 {
        let hz = base_hz + i * 10;
        let t0 = Instant::now();
        station.runtime.set_frequency(hz);
        let at = wait_entry(log, &format!("SetFrequency({hz})"), t0).await;
        samples.push(ms(at.saturating_duration_since(t0)));
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    samples
}

/// L1: `CatRuntime::release_tx` → `execute(SetPtt(false))` w atrapie (po przejęciu TX).
/// `settle = false`: PTT OFF tuż po przyznaniu TX, gdy hub obsługuje jeszcze przejście
/// (wariant F-b).
async fn l1_ptt_off(station: &Station, log: &Log, settle: bool) -> Vec<f64> {
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        acquire_tx(station).await;
        if settle {
            wait_tx_settled(station).await;
        }
        let t0 = Instant::now();
        station
            .runtime
            .release_tx(station.rig_id.clone(), TX_TIMEOUT);
        let at = wait_entry(log, "SetPtt(false)", t0).await;
        samples.push(ms(at.saturating_duration_since(t0)));
        wait_idle(station).await;
    }
    samples
}

/// F-b: `PTT OFF` za poleceniem w toku (20 ms) i trzema oczekującymi poleceniami CAT.
async fn fb_ptt_off(station: &Station, log: &Log) -> Vec<f64> {
    let mut samples = Vec::with_capacity(SAMPLES);
    for i in 0..SAMPLES as u64 {
        acquire_tx(station).await;
        let start = Instant::now();
        station.runtime.set_frequency(7_000_000);
        wait_entry(log, "SetFrequency(7000000)", start).await;
        for k in 1..=3 {
            station.runtime.set_frequency(7_100_000 + i * 10 + k);
        }
        let t0 = Instant::now();
        station
            .runtime
            .release_tx(station.rig_id.clone(), TX_TIMEOUT);
        let at = wait_entry(log, "SetPtt(false)", t0).await;
        samples.push(ms(at.saturating_duration_since(t0)));
        wait_idle(station).await;
    }
    samples
}

/// `Abort` CW przy pełnej kolejce tekstu: `send(Abort)` → `execute(StopCw)`.
async fn cw_abort(station: &Station, log: &Log) -> Vec<f64> {
    let spawned = Instant::now();
    let keyer = spawn_cat_keyer(
        station.runtime.clone(),
        station.rig_id.clone(),
        CwKeyerKind::Tci,
        25,
    );
    wait_entry(log, "SetCwSpeed(25)", spawned).await;
    let mut samples = Vec::with_capacity(SAMPLES);
    for round in 0..SAMPLES {
        let start = Instant::now();
        for index in 0..CW_TEXT_CAPACITY + 8 {
            let _ = keyer.try_send(CwCommand::Send(format!("R{round}M{index}")));
        }
        wait_entry(log, &format!("SendCw(\"R{round}M0\")"), start).await;
        let t0 = Instant::now();
        assert!(keyer.send(CwCommand::Abort));
        let at = wait_entry(log, "StopCw", t0).await;
        samples.push(ms(at.saturating_duration_since(t0)));
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    drop(keyer);
    samples
}

/// L2: produkcyjny `KenwoodBackend` na `duplex`; pomiar do odbioru bajtów przez atrapę drutu.
async fn l2_kenwood(poll_interval: Duration, quiet: Duration) -> (Vec<f64>, Vec<f64>) {
    use kenwood_wire::{KenwoodWireConfig, spawn_kenwood_wire};
    let (client_io, radio_io) = tokio::io::duplex(4096);
    let wire = spawn_kenwood_wire(radio_io, KenwoodWireConfig::ts590s());
    let backend = splogbook::cat::native::kenwood::KenwoodBackend::with_stream(
        client_io,
        splogbook::cat::native::registry::KENWOOD_TS590S.clone(),
    );
    let station = station_with(Box::new(backend), poll_interval).await;
    tokio::time::sleep(quiet).await;

    let mut cat = Vec::with_capacity(SAMPLES);
    for i in 0..SAMPLES as u64 {
        let hz = 7_010_000 + i * 10;
        let frame = format!("FA{hz:011};");
        let t0 = Instant::now();
        station.runtime.set_frequency(hz);
        let deadline = Instant::now() + WAIT;
        let at = loop {
            if let Some(at) = wire.first_at_or_after(&frame, t0) {
                break at;
            }
            assert!(
                Instant::now() < deadline,
                "ramka {frame} nie dotarła na drut"
            );
            tokio::time::sleep(Duration::from_micros(200)).await;
        };
        cat.push(ms(at.saturating_duration_since(t0)));
        tokio::time::sleep(quiet).await;
    }

    let mut ptt_off = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        acquire_tx(&station).await;
        wait_tx_settled(&station).await;
        tokio::time::sleep(quiet).await;
        let t0 = Instant::now();
        station
            .runtime
            .release_tx(station.rig_id.clone(), TX_TIMEOUT);
        let deadline = Instant::now() + WAIT;
        let at = loop {
            if let Some(at) = wire.first_at_or_after("RX;", t0) {
                break at;
            }
            assert!(Instant::now() < deadline, "ramka RX; nie dotarła na drut");
            tokio::time::sleep(Duration::from_micros(200)).await;
        };
        ptt_off.push(ms(at.saturating_duration_since(t0)));
        wait_idle(&station).await;
    }
    (cat, ptt_off)
}

/// L0: zdarzenie klawisza `Ctrl+F7` (PTT OFF) w headless `egui::Context` → `execute(SetPtt(false))`.
/// Obejmuje czas klatki aplikacji — wyłącznie raport.
async fn l0_key_ptt_off(station: &Station, log: &Log) -> Vec<f64> {
    use eframe::egui;
    use splogbook::core::database::LogDatabase;
    use splogbook::core::prefix::PrefixMatcher;
    use splogbook::core::scp::ScpEngine;
    use splogbook::core::station::AppConfig;
    use splogbook::gui::app::{AppDeps, AppInit, SpLogApp};

    let work = std::env::temp_dir().join(format!("splog_cat_latency_l0_{}", std::process::id()));
    std::fs::create_dir_all(&work).expect("work dir");
    let init = AppInit {
        config: AppConfig {
            qrz_auto_lookup: false,
            ..AppConfig::default()
        },
        config_file_path: work.join("station_config.json"),
        active_db_path: work.join("SPLogbook.db"),
        shutdown_policy: splogbook::gui::state::runtime::ShutdownPolicy::None,
    };
    let deps = AppDeps {
        log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().expect("db"))),
        prefix_matcher: Arc::new(PrefixMatcher::empty()),
        scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
    };
    let mut app = SpLogApp::for_tests(init, deps);
    app.gui.chrome.show_welcome_wizard = false;
    app.cat.runtime = station.runtime.clone();
    let ctx = egui::Context::default();

    let frame = |app: &mut SpLogApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            events,
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| app.handle_input_and_shortcuts(ui.ctx()));
        output.textures_delta.clear();
    };
    frame(&mut app, Vec::new());

    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        acquire_tx(station).await;
        // Dispatcher GUI czyta stan TX z migawki `CatRuntime` (odświeżanej asynchronicznie):
        // klawisz naciskamy dopiero, gdy aplikacja widzi nadawanie — jak operator.
        wait_tx_settled(station).await;
        let key = |pressed| egui::Event::Key {
            key: egui::Key::F7,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        let t0 = Instant::now();
        frame(&mut app, vec![key(true)]);
        frame(&mut app, vec![key(false)]);
        let at = wait_entry(log, "SetPtt(false)", t0).await;
        samples.push(ms(at.saturating_duration_since(t0)));
        wait_idle(station).await;
    }
    let _ = std::fs::remove_dir_all(&work);
    samples
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn perf_v150_cat_latency_benchmark() {
    if std::env::var(RUN_ENV).as_deref() != Ok("1") {
        println!("CAT LATENCY BENCHMARK NOT REQUESTED (set {RUN_ENV}=1, release build)");
        return;
    }
    if cfg!(debug_assertions) {
        panic!(
            "CAT LATENCY FAIL-CLOSED: the benchmark must run on an optimised build \
             (cargo test --release --test perf_v150_cat_latency)"
        );
    }

    let mut scenarios = Vec::new();

    // Bezczynność (wiążące).
    let (idle, idle_log) = timed_station(Timing::default(), Duration::from_millis(250)).await;
    scenarios.push(Scenario {
        name: "idle_cat_command",
        level: "L1",
        budget_ms: Some(BUDGET_CAT_MS),
        samples_ms: l1_cat(&idle, &idle_log, 7_000_000).await,
    });
    scenarios.push(Scenario {
        name: "idle_ptt_off",
        level: "L1",
        budget_ms: Some(BUDGET_PTT_OFF_MS),
        samples_ms: l1_ptt_off(&idle, &idle_log, true).await,
    });
    scenarios.push(Scenario {
        name: "fb_ptt_off_right_after_tx_grant",
        level: "L1",
        budget_ms: Some(BUDGET_CONTENDED_PTT_OFF_MS),
        samples_ms: l1_ptt_off(&idle, &idle_log, false).await,
    });
    // L2 bezczynność: brak polla w toku (długi interwał, cisza po każdym poleceniu).
    let (l2_cat, l2_ptt) = l2_kenwood(Duration::from_secs(30), KENWOOD_QUIET).await;
    scenarios.push(Scenario {
        name: "idle_cat_command",
        level: "L2",
        budget_ms: Some(BUDGET_CAT_MS),
        samples_ms: l2_cat,
    });
    scenarios.push(Scenario {
        name: "idle_ptt_off",
        level: "L2",
        budget_ms: Some(BUDGET_PTT_OFF_MS),
        samples_ms: l2_ptt,
    });
    scenarios.push(Scenario {
        name: "key_ctrl_f7_ptt_off",
        level: "L0",
        budget_ms: None,
        samples_ms: l0_key_ptt_off(&idle, &idle_log).await,
    });

    // F-a: poll() w toku. PTT OFF ma budżet, polecenie CAT czeka na koniec odczytu (raport).
    for (delay_ms, cat_name, ptt_name) in [
        (20, "fa_poll_20ms_cat_command", "fa_poll_20ms_ptt_off"),
        (50, "fa_poll_50ms_cat_command", "fa_poll_50ms_ptt_off"),
    ] {
        let timing = Timing {
            poll_delay: Duration::from_millis(delay_ms),
            ..Timing::default()
        };
        let (st, log) = timed_station(timing, Duration::from_millis(100)).await;
        scenarios.push(Scenario {
            name: cat_name,
            level: "L1",
            budget_ms: None,
            samples_ms: l1_cat(&st, &log, 7_000_000).await,
        });
        scenarios.push(Scenario {
            name: ptt_name,
            level: "L1",
            budget_ms: Some(BUDGET_CONTENDED_PTT_OFF_MS),
            samples_ms: l1_ptt_off(&st, &log, true).await,
        });
    }

    // F-a z produkcyjnym Kenwoodem: poll co 250 ms (≥ 50 ms okna AI), losowa faza.
    let (kw_cat, kw_ptt) = l2_kenwood(Duration::from_millis(250), Duration::from_millis(2)).await;
    scenarios.push(Scenario {
        name: "fa_kenwood_poll_250ms_cat_command",
        level: "L2",
        budget_ms: None,
        samples_ms: kw_cat,
    });
    scenarios.push(Scenario {
        name: "fa_kenwood_poll_250ms_ptt_off",
        level: "L2",
        budget_ms: Some(BUDGET_CONTENDED_PTT_OFF_MS),
        samples_ms: kw_ptt,
    });

    // F-b: zajęty hub.
    let timing = Timing {
        slow_hz: 7_000_000,
        slow: Duration::from_millis(20),
        ..Timing::default()
    };
    let (busy, busy_log) = timed_station(timing, Duration::from_millis(250)).await;
    scenarios.push(Scenario {
        name: "fb_busy_hub_ptt_off",
        level: "L1",
        budget_ms: Some(BUDGET_CONTENDED_PTT_OFF_MS),
        samples_ms: fb_ptt_off(&busy, &busy_log).await,
    });

    // Abort CW przy pełnej kolejce (raport), także z F-a.
    for (poll_ms, name) in [
        (0, "cw_abort_full_queue"),
        (50, "cw_abort_full_queue_fa_poll_50ms"),
    ] {
        let timing = Timing {
            poll_delay: Duration::from_millis(poll_ms),
            cw_delay: Duration::from_millis(20),
            ..Timing::default()
        };
        let poll_interval = Duration::from_millis(if poll_ms == 0 { 250 } else { 100 });
        let (st, log) = timed_station(timing, poll_interval).await;
        scenarios.push(Scenario {
            name,
            level: "L1",
            budget_ms: None,
            samples_ms: cw_abort(&st, &log).await,
        });
    }

    let identity = splogbook::core::build_info::BuildIdentity::current();
    let report = serde_json::json!({
        "stage": "v1.5.0 #9 (9B.2) CAT latency",
        "generated_utc": jiff::Timestamp::now().to_string(),
        "git_commit": identity.git_commit_hash,
        "git_dirty": identity.git_dirty,
        "app_version": identity.package_version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "logical_cpus": std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
        "samples_per_scenario": SAMPLES,
        "method": {
            "L0": "headless egui::Context: Ctrl+F7 key event -> SpLogApp::handle_input_and_shortcuts -> CatRuntime::release_tx -> TimedRig::execute (includes the app frame; report only)",
            "L1": "CatRuntime call -> RigHub -> RigService -> TimedRig::execute entry (Instant)",
            "L2": "CatRuntime call -> production KenwoodBackend over tokio::io::duplex -> wire double receives the terminating ';' (Instant)",
            "idle": "no poll in flight and no concurrent command: L1 TimedRig with an instant poll; PTT OFF sampled after the TX transition settled (snapshot Owned + 20 ms quiet); L2 with a 30 s poll interval and 80 ms quiet after each command (the production Kenwood poll lasts >= 50 ms: AI frame window)",
            "fa_kenwood": "production Kenwood poll every 250 ms (>= 50 ms each) with a random key phase: F-a",
            "binding": "idle L1/L2: p99 <= 5 ms CAT command, p99 <= 10 ms PTT OFF (D-13 §5.6); PTT OFF during a poll and with a busy hub: p99 <= 25 ms; other contention scenarios are report-only (O11)",
            "percentiles": "nearest-rank",
        },
        "scenarios": scenarios.iter().map(|s| serde_json::json!({
            "name": s.name,
            "level": s.level,
            "binding_p99_budget_ms": s.budget_ms,
            "stats": stats(&s.samples_ms),
            "samples_ms": s.samples_ms.iter().map(|v| (v * 1000.0).round() / 1000.0).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    let path = std::env::var(REPORT_ENV).map_or_else(
        |_| std::path::PathBuf::from("target/perf/perf_v150_cat_latency.json"),
        Into::into,
    );
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("report dir");
    }
    std::fs::write(&path, serde_json::to_string_pretty(&report).expect("json"))
        .expect("write report");

    println!("CAT LATENCY REPORT: {}", path.display());
    let mut failures = Vec::new();
    for s in &scenarios {
        let p = p99(&s.samples_ms);
        let st = stats(&s.samples_ms);
        println!(
            "{:<3} {:<34} p50 {:>8} p95 {:>8} p99 {:>8} max {:>8} ms {}",
            s.level,
            s.name,
            st["p50_ms"],
            st["p95_ms"],
            st["p99_ms"],
            st["max_ms"],
            s.budget_ms
                .map_or_else(|| "report".to_string(), |b| format!("budget p99 <= {b} ms"))
        );
        if let Some(budget) = s.budget_ms
            && p > budget
        {
            failures.push(format!(
                "{} {}: p99 {p:.3} ms > {budget} ms",
                s.level, s.name
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "budżety opóźnień przekroczone: {failures:?}"
    );
}
