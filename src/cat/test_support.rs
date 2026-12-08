// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wyposażenie testów CAT (kompilowane wyłącznie w testach): radio zapisujące każde
//! polecenie, które dotarło do backendu, i runtime z jednym takim radiem.
//!
//! Moduł żyje w `src/cat`, bo warstwa GUI (`src/gui/**`) nie może budować poleceń PTT
//! nawet w testach (strażnik F-17); testy GUI dostają stąd gotowe polecenia proxy.

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};
use crate::cat::routing::{RigId, RigTarget};
use crate::cat::runtime::CatRuntime;
use crate::cat::server::RigServerCommand;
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
        if matches!(command, RigCommand::SendCw(_)) && !self.cw_delay.is_zero() {
            let delay = self.cw_delay;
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
    let log: CommandLog = Arc::new(Mutex::new(Vec::new()));
    let mut hub = crate::cat::hub::RigHub::new();
    let rig_id = RigId::new("rig-1").expect("valid rig id");
    let (service, mut handle) = crate::cat::service::RigService::spawn(
        rig_id.clone(),
        Box::new(CountingRig {
            log: log.clone(),
            ptt: false,
            cw_delay: Duration::ZERO,
        }),
        Duration::from_millis(20),
    );
    let worker = tokio::spawn(service.run());
    handle.attach_join_handle(worker);
    hub.register_rig(rig_id.clone(), handle)
        .expect("register test rig");
    let runtime = CatRuntime::with_hub(hub);
    if active_rx {
        runtime.set_active_rx(RigTarget::rig_only(rig_id.clone()));
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    (runtime, rig_id, log)
}

/// Runtime z jednym radiem `rig-1`, którego backend „nadaje” każde `SendCw` przez `cw_delay`
/// (polecenie trwa, a kolejka klucza czeka) — do testów pierwszeństwa `Abort`.
pub(crate) async fn slow_cw_runtime(cw_delay: Duration) -> (CatRuntime, RigId, CommandLog) {
    let log: CommandLog = Arc::new(Mutex::new(Vec::new()));
    let mut hub = crate::cat::hub::RigHub::new();
    let rig_id = RigId::new("rig-1").expect("valid rig id");
    let (service, mut handle) = crate::cat::service::RigService::spawn(
        rig_id.clone(),
        Box::new(CountingRig {
            log: log.clone(),
            ptt: false,
            cw_delay,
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
