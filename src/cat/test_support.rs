// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wyposażenie testów CAT (kompilowane wyłącznie w testach): radio zapisujące każde
//! polecenie, które dotarło do backendu, i runtime z jednym takim radiem.
//!
//! Moduł żyje w `src/cat`, bo warstwa GUI (`src/gui/**`) nie może budować poleceń PTT
//! nawet w testach (strażnik F-17); testy GUI dostają stąd gotowe polecenia proxy.

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState, VfoButton};
use crate::cat::routing::{RigId, RigTarget};
use crate::cat::runtime::CatRuntime;
use crate::cat::server::RigServerCommand;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Dziennik poleceń wykonanych przez backend (`format!("{command:?}")`).
pub(crate) type CommandLog = Arc<Mutex<Vec<String>>>;

/// Radio zapisujące każde wykonane polecenie; stan PTT odzwierciedla ostatnie `SetPtt`.
pub(crate) struct CountingRig {
    log: CommandLog,
    ptt: bool,
    /// Czas „nadawania” każdego `SendCw` (zero — natychmiast).
    cw_delay: Duration,
    /// Tyle radio przyjmuje `SetPtt(true)`; nadaje od początku tego czasu.
    on_delay: Duration,
    /// Radio włącza nadawanie, ale polecenie kończy się błędem.
    on_fails: bool,
}

impl RigBackend for CountingRig {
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
        let st = RigState {
            frequency_hz: 14_074_000,
            ptt: self.ptt,
            connected: true,
            ..Default::default()
        };
        Box::pin(std::future::ready(Ok(st)))
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        if let RigCommand::SetPtt(on) = command {
            self.ptt = *on;
        }
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("{command:?}"));
        if self.on_fails && matches!(command, RigCommand::SetPtt(true)) {
            return Box::pin(std::future::ready(Err(RigError::NotConnected)));
        }
        let delay = match command {
            RigCommand::SendCw(_) => self.cw_delay,
            RigCommand::SetPtt(true) => self.on_delay,
            _ => Duration::ZERO,
        };
        if !delay.is_zero() {
            return Box::pin(async move {
                tokio::time::sleep(delay).await;
                Ok(())
            });
        }
        Box::pin(std::future::ready(Ok(())))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Runtime z jednym radiem `rig-1` ([`CountingRig`]); `active_rx` ustawia je jako aktywny
/// cel odbiorczy.
pub(crate) async fn counting_runtime(active_rx: bool) -> (CatRuntime, RigId, CommandLog) {
    let (runtime, rig_id, log) = runtime_with(Duration::ZERO, Duration::ZERO, false).await;
    if active_rx {
        runtime.set_active_rx(RigTarget::rig_only(rig_id.clone()));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (runtime, rig_id, log)
}

/// Runtime z jednym radiem `rig-1`, którego backend „nadaje” każde `SendCw` przez `cw_delay`
/// (polecenie trwa, a kolejka klucza czeka) — do testów pierwszeństwa `Abort`.
pub(crate) async fn slow_cw_runtime(cw_delay: Duration) -> (CatRuntime, RigId, CommandLog) {
    runtime_with(cw_delay, Duration::ZERO, false).await
}

/// Runtime z jednym radiem `rig-1`, które przyjmuje `SetPtt(true)` przez `on_delay`.
pub(crate) async fn slow_on_runtime(on_delay: Duration) -> (CatRuntime, RigId, CommandLog) {
    runtime_with(Duration::ZERO, on_delay, false).await
}

/// Runtime z jednym radiem `rig-1`, które nadaje, choć `SetPtt(true)` kończy się błędem.
pub(crate) async fn failing_on_runtime() -> (CatRuntime, RigId, CommandLog) {
    runtime_with(Duration::ZERO, Duration::ZERO, true).await
}

async fn runtime_with(
    cw_delay: Duration,
    on_delay: Duration,
    on_fails: bool,
) -> (CatRuntime, RigId, CommandLog) {
    let log: CommandLog = Arc::new(Mutex::new(Vec::new()));
    let mut hub = crate::cat::hub::RigHub::new();
    let rig_id = RigId::new("rig-1").expect("valid rig id");
    let (service, mut handle) = crate::cat::service::RigService::spawn(
        rig_id.clone(),
        Box::new(CountingRig {
            log: log.clone(),
            ptt: false,
            cw_delay,
            on_delay,
            on_fails,
        }),
        Duration::from_millis(20),
    );
    let worker = tokio::spawn(service.run());
    handle.attach_join_handle(worker);
    hub.register_rig(rig_id.clone(), handle)
        .expect("register test rig");
    let runtime = CatRuntime::with_hub(hub);
    tokio::time::sleep(Duration::from_millis(80)).await;
    (runtime, rig_id, log)
}

/// Radio, z którym nie da się połączyć: sesja zostaje w hubie w stanie `Failed`.
struct UnreachableRig;

impl RigBackend for UnreachableRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities::all()
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(std::future::ready(Err(RigError::NotConnected)))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(std::future::ready(Err(RigError::NotConnected)))
    }
    fn execute<'a>(&'a mut self, _command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(std::future::ready(Err(RigError::NotConnected)))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Runtime z jednym radiem `rig-1`, aktywnym jako RX, którego połączenie się nie udało:
/// radio jest w `snapshot().rigs`, ale w stanie `Failed` (czeka, aż hub to pokaże).
pub(crate) async fn unreachable_runtime() -> (CatRuntime, RigId) {
    let mut hub = crate::cat::hub::RigHub::new();
    let rig_id = RigId::new("rig-1").expect("valid rig id");
    let (service, mut handle) = crate::cat::service::RigService::spawn(
        rig_id.clone(),
        Box::new(UnreachableRig),
        Duration::from_millis(20),
    );
    let worker = tokio::spawn(service.run());
    handle.attach_join_handle(worker);
    hub.register_rig(rig_id.clone(), handle)
        .expect("register test rig");
    let runtime = CatRuntime::with_hub(hub);
    runtime.set_active_rx(RigTarget::rig_only(rig_id.clone()));
    for _ in 0..150 {
        let failed = runtime
            .snapshot()
            .rigs
            .get(&rig_id)
            .is_some_and(|rig| rig.lifecycle == crate::cat::service::RigServiceState::Failed);
        if failed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (runtime, rig_id)
}

/// Radio, które po pierwszym udanym odczycie stanu traci telemetrię: każdy kolejny `poll`
/// kończy się błędem, więc sesja przechodzi do `Degraded` (stan `Stale`, auto-reconnect)
/// i w nim zostaje.
struct DegradingRig {
    polls: u32,
}

impl RigBackend for DegradingRig {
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
        self.polls += 1;
        let result = if self.polls == 1 {
            Ok(RigState {
                frequency_hz: 14_074_000,
                connected: true,
                ..Default::default()
            })
        } else {
            Err(RigError::NotConnected)
        };
        Box::pin(std::future::ready(result))
    }
    fn execute<'a>(&'a mut self, _command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(std::future::ready(Err(RigError::NotConnected)))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Runtime z jednym radiem `rig-1`, aktywnym jako RX, którego sesja jest w stanie
/// `Degraded` (czeka, aż hub to pokaże).
pub(crate) async fn degraded_runtime() -> (CatRuntime, RigId) {
    let mut hub = crate::cat::hub::RigHub::new();
    let rig_id = RigId::new("rig-1").expect("valid rig id");
    let (service, mut handle) = crate::cat::service::RigService::spawn(
        rig_id.clone(),
        Box::new(DegradingRig { polls: 0 }),
        Duration::from_millis(20),
    );
    let worker = tokio::spawn(service.run());
    handle.attach_join_handle(worker);
    hub.register_rig(rig_id.clone(), handle)
        .expect("register test rig");
    let runtime = CatRuntime::with_hub(hub);
    runtime.set_active_rx(RigTarget::rig_only(rig_id.clone()));
    for _ in 0..150 {
        let degraded = runtime
            .snapshot()
            .rigs
            .get(&rig_id)
            .is_some_and(|rig| rig.lifecycle == crate::cat::service::RigServiceState::Degraded);
        if degraded {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (runtime, rig_id)
}

/// Runtime z radiami o podanych identyfikatorach; każde [`CountingRig`] ma własny dziennik.
/// Żadne radio nie jest aktywnym celem.
pub(crate) async fn counting_station(ids: &[&str]) -> (CatRuntime, Vec<(RigId, CommandLog)>) {
    let mut hub = crate::cat::hub::RigHub::new();
    let mut rigs = Vec::new();
    for id in ids {
        let log: CommandLog = Arc::new(Mutex::new(Vec::new()));
        let rig_id = RigId::new(*id).expect("valid rig id");
        let (service, mut handle) = crate::cat::service::RigService::spawn(
            rig_id.clone(),
            Box::new(CountingRig {
                log: log.clone(),
                ptt: false,
                cw_delay: Duration::ZERO,
                on_delay: Duration::ZERO,
                on_fails: false,
            }),
            Duration::from_millis(20),
        );
        let worker = tokio::spawn(service.run());
        handle.attach_join_handle(worker);
        hub.register_rig(rig_id.clone(), handle)
            .expect("register test rig");
        rigs.push((rig_id, log));
    }
    let runtime = CatRuntime::with_hub(hub);
    tokio::time::sleep(Duration::from_millis(80)).await;
    (runtime, rigs)
}

/// Czeka (najwyżej 2 s), aż dziennik zawiera `entry`.
pub(crate) async fn wait_for_entry(log: &CommandLog, entry: &str) -> bool {
    for _ in 0..100 {
        if log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|l| l == entry)
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// Polecenie PTT, które klient proxy Hamlib wysłał do serwera (dla testów lustra GUI).
pub(crate) fn proxy_ptt_command(on: bool) -> RigServerCommand {
    RigServerCommand::SetPtt(on)
}

/// Wywołania odebrane przez [`slow_flrig_server`]: numer połączenia i metoda, a dla
/// `rig.set_ptt` także wartość, np. `rig.set_ptt(1)`.
pub(crate) type FlrigLog = Arc<Mutex<Vec<(usize, String)>>>;

/// Atrapa serwera FLRig (keep-alive). Jak prawdziwy obsługuje wszystkie połączenia jednym
/// wątkiem: kolejne żądanie czeka, aż poprzednie się skończy. Pierwsze wywołanie metody `slow`
/// trwa `delay`. Dla `rig.get_smeter` opóźnienie działa dopiero podczas nadawania.
pub(crate) async fn slow_flrig_server(slow: &'static str, delay: Duration) -> (u16, FlrigLog) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = FlrigLog::default();
    let shared = Arc::clone(&log);
    // (PTT, czy opóźnienie już wystąpiło); blokada oznacza zajęty wątek serwera.
    let server = Arc::new(tokio::sync::Mutex::new((false, false)));
    tokio::spawn(async move {
        let mut connection = 0;
        while let Ok((mut stream, _)) = listener.accept().await {
            connection += 1;
            let (log, server) = (Arc::clone(&shared), Arc::clone(&server));
            tokio::spawn(async move {
                let mut seen = Vec::new();
                let mut chunk = [0_u8; 4096];
                loop {
                    let text = String::from_utf8_lossy(&seen).into_owned();
                    let Some(end) = text.find("</methodCall>") else {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => seen.extend_from_slice(&chunk[..n]),
                        }
                        continue;
                    };
                    seen.drain(..end + "</methodCall>".len());
                    let request = &text[..end];
                    let method = request
                        .split("<methodName>")
                        .nth(1)
                        .and_then(|rest| rest.split('<').next())
                        .unwrap()
                        .to_string();

                    let mut state = server.lock().await;
                    let entry = if method == "rig.set_ptt" {
                        state.0 = request.contains(">1<");
                        format!("{method}({})", u8::from(state.0))
                    } else {
                        method.clone()
                    };
                    log.lock().unwrap().push((connection, entry));
                    if method == slow && !state.1 && (state.0 || method != "rig.get_smeter") {
                        state.1 = true;
                        tokio::time::sleep(delay).await;
                    }
                    let value = match method.as_str() {
                        "rig.get_vfo" => "<value>7030000</value>".to_string(),
                        "rig.get_mode" => "<value>CW</value>".to_string(),
                        "rig.get_smeter" => "<value>30</value>".to_string(),
                        "rig.get_AB" => "<value>A</value>".to_string(),
                        "rig.get_split" => "<value><int>0</int></value>".to_string(),
                        "rig.get_ptt" => {
                            format!("<value><int>{}</int></value>", u8::from(state.0))
                        }
                        _ => String::new(),
                    };
                    let body = format!(
                        "<?xml version=\"1.0\"?>\r\n<methodResponse><params><param>{value}</param></params></methodResponse>"
                    );
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if stream.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                    drop(state);
                }
            });
        }
    });
    (port, log)
}

/// Zachowanie radia [`ScriptedRig`], zmieniane w trakcie testu.
#[derive(Default)]
pub(crate) struct RigScript {
    pub(crate) log: CommandLog,
    /// Stan PTT w radiu; test może go ustawić, jak mikrofon przy radiu.
    pub(crate) transmits: AtomicBool,
    /// Radio nie ma odczytu PTT: każdy stan pochodzi z pamięci sterownika.
    pub(crate) no_ptt_reading: AtomicBool,
    /// Radio przyjmuje OFF, ale dalej nadaje.
    pub(crate) stuck: AtomicBool,
    /// Radio odmawia każdego ustawienia poza PTT.
    pub(crate) refuses_settings: AtomicBool,
    /// Radio odbiera na VFO B.
    pub(crate) on_b: AtomicBool,
    /// Częstotliwość radia; `0` to `14 074 000 Hz`.
    pub(crate) frequency_hz: std::sync::atomic::AtomicU64,
    /// Emisja, którą podaje radio; pusta: radio jej nie podaje.
    pub(crate) mode: std::sync::Mutex<String>,
    /// Radio nie ma rozkazu szerokości filtru.
    fixed_filter: bool,
    /// Radio jest samym odbiornikiem.
    receiver_only: bool,
    /// Radio umie tylko zamienić VFO miejscami.
    only_swaps: bool,
}

impl RigScript {
    /// Ile razy radio dostało `SetPtt(on)`.
    pub(crate) fn ptt_commands(&self, on: bool) -> usize {
        let entry = format!("SetPtt({on})");
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|line| **line == entry)
            .count()
    }
}

/// Radio sterowane przez [`RigScript`].
struct ScriptedRig(Arc<RigScript>);

impl RigBackend for ScriptedRig {
    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }
    fn capabilities(&self) -> RigCapabilities {
        RigCapabilities {
            ptt: !self.0.receiver_only,
            passband: !self.0.fixed_filter,
            vfo_button: if self.0.only_swaps {
                VfoButton::Swap
            } else {
                VfoButton::Select
            },
            ..RigCapabilities::all()
        }
    }
    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        let mut state = RigState {
            frequency_hz: match self.0.frequency_hz.load(Ordering::SeqCst) {
                0 => 14_074_000,
                hz => hz,
            },
            mode: self.0.mode.lock().unwrap().clone(),
            ptt: self.0.transmits.load(Ordering::SeqCst),
            connected: true,
            ..Default::default()
        };
        state.note_vfo(self.0.on_b.load(Ordering::SeqCst));
        Box::pin(std::future::ready(Ok(state)))
    }
    fn ptt_reading_fresh(&self) -> bool {
        !self.0.no_ptt_reading.load(Ordering::SeqCst)
    }
    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        if let RigCommand::SetPtt(on) = command
            && (*on || !self.0.stuck.load(Ordering::SeqCst))
        {
            self.0.transmits.store(*on, Ordering::SeqCst);
        }
        self.0
            .log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("{command:?}"));
        let setting = !matches!(command, RigCommand::SetPtt(_) | RigCommand::StopCw);
        let refused = setting && self.0.refuses_settings.load(Ordering::SeqCst);
        if let RigCommand::SetFrequency(hz) = command
            && !refused
        {
            self.0.frequency_hz.store(*hz, Ordering::SeqCst);
        }
        if let RigCommand::SetVfo(vfo) = command
            && !refused
        {
            let on_b = crate::cat::rig::is_vfo_b(vfo);
            self.0.on_b.store(on_b, Ordering::SeqCst);
        }
        Box::pin(std::future::ready(if refused {
            Err(RigError::Protocol {
                detail: "the radio answered '?;'".to_string(),
            })
        } else {
            Ok(())
        }))
    }
    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Runtime z radiami o podanych identyfikatorach, każde ze swoim [`RigScript`]. Pierwsze jest
/// aktywnym celem odbiorczym. Identyfikator zaczynający się od `rx-` to sam odbiornik, a od
/// `fixed-` radio bez rozkazu szerokości filtru.
pub(crate) async fn scripted_station(ids: &[&str]) -> (CatRuntime, Vec<(RigId, Arc<RigScript>)>) {
    let mut hub = crate::cat::hub::RigHub::new();
    let mut rigs = Vec::new();
    for id in ids {
        let script = Arc::new(RigScript {
            receiver_only: id.starts_with("rx-"),
            only_swaps: id.starts_with("swap-"),
            fixed_filter: id.starts_with("fixed-"),
            ..RigScript::default()
        });
        let rig_id = RigId::new(*id).expect("valid rig id");
        let (service, mut handle) = crate::cat::service::RigService::spawn(
            rig_id.clone(),
            Box::new(ScriptedRig(Arc::clone(&script))),
            Duration::from_millis(20),
        );
        handle.attach_join_handle(tokio::spawn(service.run()));
        hub.register_rig(rig_id.clone(), handle)
            .expect("register test rig");
        rigs.push((rig_id, script));
    }
    let runtime = CatRuntime::with_hub(hub);
    runtime.set_active_rx(RigTarget::rig_only(rigs[0].0.clone()));
    tokio::time::sleep(Duration::from_millis(150)).await;
    (runtime, rigs)
}

/// Nadawanie, które zaczął ktoś poza oknem programu (REST, proxy, klucz głosowy).
pub(crate) async fn key_by_another_client(runtime: &CatRuntime, rig_id: &RigId) {
    runtime
        .request_tx_confirmed(rig_id.clone(), Duration::from_secs(2))
        .await
        .expect("the scripted radio transmits");
}
