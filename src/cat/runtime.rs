// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Komponent aplikacyjny zarządzający węzłem wieloradiowym ([`CatRuntime`]) (NATIVE-6B).
//!
//! Odpowiada za:
//! - Koordynację cyklu życia sesji radiowych w aplikacji,
//! - Powoływanie backendów przez [`crate::cat::factory::RigBackendFactory`],
//! - Nadzór nad taskami aktorów [`crate::cat::service::RigService`],
//! - Bieżące publikowanie spójnego snapshotu ([`RigHubSnapshot`]) dla GUI bez blokowania renderera,
//! - Bezpieczne i asynchroniczne delegowanie poleceń domenowych,
//! - Kontrolowany, deterministyczny i idempotentny shutdown.

use crate::cat::frame_log::FrameLogRegistry;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock as StdRwLock};
use std::time::Duration;
use tokio::sync::Mutex as TokioMutex;
use tokio::sync::broadcast;

use crate::cat::config::{CatConfigValidationError, CatStationConfig, RigConfig};
use crate::cat::factory::{FactoryError, RigBackendFactory};
use crate::cat::hub::{RigHub, RigHubError, RigHubSnapshot};
use crate::cat::rig::RigCommand;
use crate::cat::routing::{RigId, RigTarget, RoutedRigEvent};
use crate::cat::service::{RigService, RigServiceError, RigServiceHandle};
use crate::cat::tx_arbiter::{
    OperatorRxConfirmation, TxArbiterError, TxArbiterState, TxUnknownReason,
};
use crate::cat::tx_insight::TxJournalKind;
use crate::cat::tx_stop::{PttOffTicket, TX_STOP_SETTLE_LIMIT, TxClaim, TxStopBoard};
use crate::core::cat_config::{KnsLogin, KnsLogins};

/// Aktywny odbiornik huba jako cel sekwencji strojenia.
struct ActiveRxSink<'a>(&'a mut RigHub);

impl crate::cat::tune::CommandSink for ActiveRxSink<'_> {
    type Error = RigHubError;

    async fn execute(&mut self, command: RigCommand) -> Result<(), RigHubError> {
        self.0
            .execute_on_active_rx(command.clone(), command_time(&command))
            .await
    }

    fn is_unsupported(error: &RigHubError) -> bool {
        matches!(error, RigHubError::Service(RigServiceError::Unsupported(_)))
    }
}

/// Ile czeka się na wykonanie polecenia. Split, emisja i zamiana VFO to po kilka wymian z
/// radiem; zwolnienie nadawania na nie nie czeka.
fn command_time(command: &RigCommand) -> Duration {
    match command {
        RigCommand::SetSplit { .. } | RigCommand::SetMode { .. } | RigCommand::SwapVfo => {
            Duration::from_secs(4)
        }
        _ => Duration::from_millis(1500),
    }
}

/// Co radio zrobiło z poleceniem wysłanym w tle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RadioNotice {
    /// Polecenie nie zostało wykonane.
    Refused(String),
    /// FlexRadio nie ma drugiego slice'a tego programu, więc split jest niemożliwy.
    NoSecondSlice,
    Tune(crate::cat::tune::TuneProblem),
    /// Radio odbiera na podanym VFO.
    VfoSelected(String),
    /// VFO A i B wymieniły się częstotliwością.
    VfoSwapped,
    /// Radio przyjęło szerokość filtru z przycisku panelu.
    FilterSet {
        preset: &'static str,
        hz: u32,
    },
}

/// Wyniki, których okno programu jeszcze nie pokazało.
type RadioNotices = Arc<std::sync::Mutex<Vec<RadioNotice>>>;

const MAX_RADIO_NOTICES: usize = 8;

fn note(notices: &RadioNotices, notice: RadioNotice) {
    let mut notices = notices
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Ta sama odmowa powtórzona co ruch pokrętłem to jeden komunikat.
    if notices.contains(&notice) {
        return;
    }
    if notices.len() == MAX_RADIO_NOTICES {
        notices.remove(0);
    }
    notices.push(notice);
}

/// Błędy środowiska wykonawczego CAT ([`CatRuntime`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatRuntimeError {
    /// Błąd walidacji konfiguracji stacji CAT.
    Validation(CatConfigValidationError),
    /// Błąd fabryki przy tworzeniu backendu.
    Factory(FactoryError),
    /// Błąd węzła [`RigHub`].
    Hub(RigHubError),
    /// Środowisko wykonawcze jest w trakcie zamykania lub zostało już zamknięte.
    ShuttingDown,
    /// Przekroczono limit czasu operacji runtime.
    Timeout,
}

impl fmt::Display for CatRuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(e) => write!(f, "błąd konfiguracji CAT: {e}"),
            Self::Factory(e) => write!(f, "błąd fabryki backendów: {e}"),
            Self::Hub(e) => write!(f, "błąd węzła RigHub: {e}"),
            Self::ShuttingDown => write!(f, "runtime CAT jest w trakcie wyłączania"),
            Self::Timeout => write!(f, "przekroczono limit czasu operacji CAT"),
        }
    }
}

impl std::error::Error for CatRuntimeError {}

impl From<CatConfigValidationError> for CatRuntimeError {
    fn from(e: CatConfigValidationError) -> Self {
        Self::Validation(e)
    }
}

impl From<FactoryError> for CatRuntimeError {
    fn from(e: FactoryError) -> Self {
        Self::Factory(e)
    }
}

impl From<RigHubError> for CatRuntimeError {
    fn from(e: RigHubError) -> Self {
        Self::Hub(e)
    }
}

/// Najwięcej spotów czekających na wysłanie do panoramy SDR; nadmiar jest odrzucany (H-04).
pub const SPOT_QUEUE_CAPACITY: usize = 32;
/// Limit czasu jednego spotu: krótki, bo spot nigdy nie może długo trzymać huba przed PTT.
const SPOT_COMMAND_TIMEOUT: Duration = Duration::from_millis(500);

/// Runtime CAT współdzielony przez GUI, REST API i proxy Hamlib (H-03).
///
/// GUI publikuje w nim każdy nowo uruchomiony runtime; API i proxy odczytują bieżący runtime
/// przy każdym poleceniu, więc nie zostają przypięte do instancji już zatrzymanej.
pub type SharedCatRuntime = Arc<tokio::sync::RwLock<CatRuntime>>;

/// Tworzy współdzielony slot z runtime `runtime`.
pub fn shared_runtime(runtime: CatRuntime) -> SharedCatRuntime {
    Arc::new(tokio::sync::RwLock::new(runtime))
}

/// Centralny komponent aplikacyjny zarządzający warstwą wykonawczą CAT.
#[derive(Clone)]
pub struct CatRuntime {
    hub: Arc<TokioMutex<RigHub>>,
    snapshot: Arc<StdRwLock<RigHubSnapshot>>,
    event_tx: broadcast::Sender<RoutedRigEvent>,
    shutting_down: Arc<AtomicBool>,
    sync_handle: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    sync_panic_observed: Arc<AtomicBool>,
    wake_signal: Arc<std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    /// Ograniczona kolejka spotów dla panoramy SDR (H-04); zadanie powstaje przy pierwszym spocie.
    spot_queue: Arc<std::sync::Mutex<Option<tokio::sync::mpsc::Sender<RigCommand>>>>,
    /// Bufory diagnostyki CAT per `RigId` (`v1.5.0` #9); przekazywane między uruchomieniami.
    frame_logs: FrameLogRegistry,
    /// Ustawienia, z którymi działają sesje: stacja i konta sieciowe radiów Kenwood.
    settings: Arc<StdRwLock<(CatStationConfig, KnsLogins)>>,
    /// Żądania PTT ON z [`Self::request_tx`], które jeszcze się nie zakończyły.
    tx_requests: Arc<AtomicUsize>,
    /// Zatrzaski `PTT OFF` stacji: jedyna droga zatrzymania nadawania, bez blokady huba (`3.1`).
    tx_stop: Arc<TxStopBoard>,
    /// Ostatnie polecenie, którego radio nie wykonało, do pokazania operatorowi.
    notices: RadioNotices,
    /// Stan radia po poleceniach programów podłączonych przez proxy, zanim radio go potwierdzi.
    accepted: AcceptedStates,
}

/// Stan z przyjętych poleceń i chwila ostatniego z nich, osobno dla każdego radia.
type AcceptedStates =
    Arc<std::sync::Mutex<BTreeMap<RigId, (crate::cat::rig::RigState, tokio::time::Instant)>>>;

/// Jedno żądanie PTT ON w toku; licznik maleje także po przerwaniu zadania.
struct TxRequestInFlight(Arc<AtomicUsize>);

impl TxRequestInFlight {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for TxRequestInFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl CatRuntime {
    /// Jeden stan dla wszystkich programów podłączonych do tego radia.
    pub(crate) fn accepted_states(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<RigId, (crate::cat::rig::RigState, tokio::time::Instant)>>
    {
        self.accepted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for CatRuntime {
    fn default() -> Self {
        Self::new()
    }
}

/// Uruchamia sesję jednego radia.
fn spawn_rig(
    config: &CatStationConfig,
    rig: &RigConfig,
    login: Option<&KnsLogin>,
    frame_logs: &FrameLogRegistry,
) -> Result<RigServiceHandle, FactoryError> {
    let backend = RigBackendFactory::create_with_login(rig, login)?;
    let (service, mut handle) = RigService::spawn_with_frame_log(
        rig.id.clone(),
        backend,
        Duration::from_millis(rig.poll_interval_ms),
        frame_logs.log_for(&rig.id),
    );
    let service = service.with_tx_watchdog(config.tx_watchdog(&rig.id));
    let worker = tokio::spawn(async move { service.run().await });
    handle.attach_join_handle(worker);
    Ok(handle)
}

/// Migawka huba dla GUI, publikowana jeszcze pod jego blokadą.
fn store_snapshot(cache: &StdRwLock<RigHubSnapshot>, hub: &RigHub) {
    *cache
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = hub.snapshot();
}

/// Termin rozliczenia zatrzymania, które już wyszło; nie zależy od wywołującego.
fn stop_deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + TX_STOP_SETTLE_LIMIT
}

/// Uruchamia rozliczenie zatrzymania we własnym zadaniu i czeka na wynik najwyżej `timeout`.
fn wait_for_stop(
    timeout: Duration,
    settle: impl Future<Output = Result<(), RigHubError>> + Send + 'static,
) -> impl Future<Output = Result<(), CatRuntimeError>> + Send {
    let settled = tokio::spawn(settle);
    let deadline = tokio::time::Instant::now() + timeout;
    async move {
        match tokio::time::timeout_at(deadline, settled).await {
            Ok(Ok(result)) => result.map_err(CatRuntimeError::Hub),
            Ok(Err(_)) => Err(RigHubError::Service(RigServiceError::ResponseChannelClosed).into()),
            Err(_) => Err(RigHubError::Service(RigServiceError::DeadlineExceeded).into()),
        }
    }
}

/// Zgłasza `PTT OFF` od razu, a stan arbitra uzgadnia we własnym zadaniu.
fn release_in_background(
    tx_stop: &TxStopBoard,
    hub: Arc<TokioMutex<RigHub>>,
    snapshot_cache: Arc<StdRwLock<RigHubSnapshot>>,
    target_rig: RigId,
    timeout: Duration,
) -> impl Future<Output = Result<(), CatRuntimeError>> + Send + use<> {
    let ticket = tx_stop.request_off(&target_rig);
    settle_in_background(hub, snapshot_cache, target_rig, ticket, timeout)
}

/// Uzgadnia stan arbitra po zgłoszonym `PTT OFF` we własnym zadaniu.
fn settle_in_background(
    hub: Arc<TokioMutex<RigHub>>,
    snapshot_cache: Arc<StdRwLock<RigHubSnapshot>>,
    target_rig: RigId,
    ticket: PttOffTicket,
    timeout: Duration,
) -> impl Future<Output = Result<(), CatRuntimeError>> + Send + use<> {
    wait_for_stop(timeout, async move {
        let mut hub = hub.lock().await;
        let command_id = hub.next_command_id();
        let result = hub
            .finish_release(&target_rig, None, command_id, ticket, stop_deadline())
            .await;
        store_snapshot(&snapshot_cache, &hub);
        result
    })
}

/// Żądanie ON, które zajęło hub.
///
/// Migawka z wynikiem trafia do okna, zanim żądanie przestanie być „w toku”. Porzucone zadanie
/// (klient REST zerwał połączenie, sesja proxy skończyła się) zostawia arbiter w `Unknown`
/// (`TxTransition` w hubie), a stąd wychodzi zwykłe zwolnienie, które kończy się `Idle` po
/// świeżym odczycie RX.
struct KeyingOn {
    hub: tokio::sync::OwnedMutexGuard<RigHub>,
    shared_hub: Arc<TokioMutex<RigHub>>,
    snapshot_cache: Arc<StdRwLock<RigHubSnapshot>>,
    tx_stop: Arc<TxStopBoard>,
    rig_id: RigId,
    finished: bool,
    _in_flight: TxRequestInFlight,
}

impl Drop for KeyingOn {
    fn drop(&mut self) {
        store_snapshot(&self.snapshot_cache, &self.hub);
        if self.finished || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        log::warn!(
            "[CatRuntime] Porzucono żądanie TX na '{}': wysyłam PTT OFF",
            self.rig_id
        );
        drop(release_in_background(
            &self.tx_stop,
            Arc::clone(&self.shared_hub),
            Arc::clone(&self.snapshot_cache),
            self.rig_id.clone(),
            TX_STOP_SETTLE_LIMIT,
        ));
    }
}

impl CatRuntime {
    /// Tworzy nowe, puste środowisko wykonawcze CAT z pustym węzłem [`RigHub`].
    pub fn new() -> Self {
        let hub = RigHub::new();
        let initial_snapshot = hub.snapshot();
        let (event_tx, _) = broadcast::channel(crate::cat::hub::MAX_HUB_EVENT_QUEUE);

        Self {
            tx_stop: Arc::clone(hub.tx_stop()),
            hub: Arc::new(TokioMutex::new(hub)),
            snapshot: Arc::new(StdRwLock::new(initial_snapshot)),
            event_tx,
            shutting_down: Arc::new(AtomicBool::new(false)),
            sync_handle: Arc::new(std::sync::Mutex::new(None)),
            sync_panic_observed: Arc::new(AtomicBool::new(false)),
            wake_signal: Arc::new(std::sync::Mutex::new(None)),
            spot_queue: Arc::new(std::sync::Mutex::new(None)),
            notices: RadioNotices::default(),
            accepted: Arc::default(),
            frame_logs: FrameLogRegistry::default(),
            settings: Arc::default(),
            tx_requests: Arc::default(),
        }
    }

    /// Tworzy środowisko wykonawcze z istniejącym węzłem [`RigHub`].
    pub fn with_hub(hub: RigHub) -> Self {
        let initial_snapshot = hub.snapshot();
        let event_rx = hub.subscribe_events();
        let (event_tx, _) = broadcast::channel(crate::cat::hub::MAX_HUB_EVENT_QUEUE);

        let runtime = Self {
            tx_stop: Arc::clone(hub.tx_stop()),
            hub: Arc::new(TokioMutex::new(hub)),
            snapshot: Arc::new(StdRwLock::new(initial_snapshot)),
            event_tx,
            shutting_down: Arc::new(AtomicBool::new(false)),
            sync_handle: Arc::new(std::sync::Mutex::new(None)),
            sync_panic_observed: Arc::new(AtomicBool::new(false)),
            wake_signal: Arc::new(std::sync::Mutex::new(None)),
            spot_queue: Arc::new(std::sync::Mutex::new(None)),
            notices: RadioNotices::default(),
            accepted: Arc::default(),
            frame_logs: FrameLogRegistry::default(),
            settings: Arc::default(),
            tx_requests: Arc::default(),
        };

        runtime.spawn_sync_loop(event_rx);
        runtime
    }

    /// Tworzy i inicjalizuje środowisko wykonawcze na podstawie konfiguracji stacji [`CatStationConfig`].
    ///
    /// # Procedura startowa:
    /// 1. Weryfikuje konfigurację.
    /// 2. Tworzy instancję [`RigHub`].
    /// 3. Dla każdego aktywnego radia tworzy backend przez [`RigBackendFactory`].
    /// 4. Uruchamia autonomiczną pętlę aktora [`RigService`] i wiąże `JoinHandle`.
    /// 5. Rejestruje usługi w hubie.
    /// 6. Odtwarza Active RX.
    /// 7. Odtwarza Active TX wyłącznie po walidacji i w stanie `Idle`.
    /// 8. Publikuje początkowy snapshot.
    pub async fn start(config: &CatStationConfig) -> Result<Self, CatRuntimeError> {
        Self::start_with_frame_logs(config, FrameLogRegistry::default()).await
    }

    /// Jak [`Self::start`], z rejestrem buforów diagnostyki CAT przeżywającym restart
    /// środowiska (nowy `CatRuntime` po zmianie konfiguracji) — O4.
    pub async fn start_with_frame_logs(
        config: &CatStationConfig,
        frame_logs: FrameLogRegistry,
    ) -> Result<Self, CatRuntimeError> {
        Self::start_with_logins(config, KnsLogins::new(), frame_logs).await
    }

    /// Jak [`Self::start_with_frame_logs`], z kontami sieciowymi radiów Kenwood.
    pub async fn start_with_logins(
        config: &CatStationConfig,
        logins: KnsLogins,
        frame_logs: FrameLogRegistry,
    ) -> Result<Self, CatRuntimeError> {
        config.validate()?;
        // `10B.1a` (`C-03`): hosty tej konfiguracji zostają w rejestrze do redakcji raportu
        // także po późniejszej zmianie konfiguracji (bufor ramek przeżywa restart — O4).
        frame_logs.remember_hidden_hosts(crate::cat::diagnostics_report::configured_hidden_hosts(
            &config.rigs,
        ));
        tokio::task::yield_now().await;

        let mut hub = RigHub::new();
        let mut startup_errors = Vec::new();

        for rig_cfg in &config.rigs {
            if !rig_cfg.enabled {
                continue;
            }

            match spawn_rig(config, rig_cfg, logins.get(&rig_cfg.id), &frame_logs) {
                Ok(handle) => {
                    if let Err(e) = hub.register_service(handle) {
                        log::error!("[CatRuntime] Błąd rejestracji usługi '{}': {e}", rig_cfg.id);
                        startup_errors.push(format!("{}: {e}", rig_cfg.id));
                    }
                }
                Err(err) => {
                    log::error!(
                        "[CatRuntime] Błąd utworzenia backendu dla '{}': {err}",
                        rig_cfg.id
                    );
                    startup_errors.push(format!("{}: {err}", rig_cfg.id));
                }
            }
        }

        // Odtwarzanie celów
        if let Some(ref rx) = config.active_rx
            && hub.contains_rig(&rx.rig_id)
        {
            let target = RigTarget {
                rig_id: rx.rig_id.clone(),
                receiver_id: rx.receiver_id.clone(),
            };
            let _ = hub.set_active_rx_target(target);
        }

        if let Some(ref tx) = config.active_tx
            && hub.contains_rig(&tx.rig_id)
        {
            let target = RigTarget {
                rig_id: tx.rig_id.clone(),
                receiver_id: tx.receiver_id.clone(),
            };
            let _ = hub.set_active_tx_target(target);
        }

        let initial_snapshot = hub.snapshot();
        let event_rx = hub.subscribe_events();
        let (event_tx, _) = broadcast::channel(crate::cat::hub::MAX_HUB_EVENT_QUEUE);

        let runtime = Self {
            tx_stop: Arc::clone(hub.tx_stop()),
            hub: Arc::new(TokioMutex::new(hub)),
            snapshot: Arc::new(StdRwLock::new(initial_snapshot)),
            event_tx: event_tx.clone(),
            shutting_down: Arc::new(AtomicBool::new(false)),
            sync_handle: Arc::new(std::sync::Mutex::new(None)),
            sync_panic_observed: Arc::new(AtomicBool::new(false)),
            wake_signal: Arc::new(std::sync::Mutex::new(None)),
            spot_queue: Arc::new(std::sync::Mutex::new(None)),
            notices: RadioNotices::default(),
            accepted: Arc::default(),
            frame_logs,
            settings: Arc::new(StdRwLock::new((config.clone(), logins))),
            tx_requests: Arc::default(),
        };

        // Uruchomienie pętli synchronizującej snapshot i zdarzenia
        runtime.spawn_sync_loop(event_rx);

        if !startup_errors.is_empty() {
            log::warn!(
                "[CatRuntime] Częściowy start stacji CAT: {}",
                startup_errors.join("; ")
            );
        }

        Ok(runtime)
    }

    /// Pobiera najświeższy snapshot węzła [`RigHub`] i wszystkich sesji.
    ///
    /// Jest to operacja natychmiastowa i nieblokująca, bezpieczna do wywołania
    /// w każdej klatce renderera GUI (np. w `ui()`).
    pub fn snapshot(&self) -> RigHubSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Ustawienia, z którymi działają sesje radiowe.
    #[must_use]
    pub fn settings(&self) -> (CatStationConfig, KnsLogins) {
        let settings = self.settings.read();
        settings.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Rejestr buforów diagnostyki CAT (migawka z licznikiem generacji, przełącznik,
    /// czyszczenie). Synchronizacja wyłącznie wewnątrz `src/cat/**`.
    #[must_use]
    pub fn frame_logs(&self) -> &FrameLogRegistry {
        &self.frame_logs
    }

    /// Zwraca subskrypcję zdarzeń emitowanych przez sesje radiowe i hub.
    pub fn subscribe_events(&self) -> broadcast::Receiver<RoutedRigEvent> {
        self.event_tx.subscribe()
    }

    /// Rejestruje funkcję wybudzania renderera GUI lub pętli zdarzeń.
    pub fn set_wake_signal<F>(&self, f: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.wake_signal.lock() {
            *guard = Some(Arc::new(f));
        }
    }

    /// Ręcznie wyzwala sygnał wybudzenia zarejestrowany w runtime.
    pub fn trigger_wake(&self) {
        if let Ok(guard) = self.wake_signal.lock()
            && let Some(ref sig) = *guard
        {
            sig();
        }
    }

    /// Zwraca informację, czy pętla synchronizacji posiada aktywny uchwyt `JoinHandle`.
    pub fn has_sync_loop_handle(&self) -> bool {
        self.sync_handle.lock().is_ok_and(|l| l.is_some())
    }

    /// Zwraca informację, czy odnotowano panic w pętli synchronizacji.
    pub fn is_sync_loop_panic_observed(&self) -> bool {
        self.sync_panic_observed.load(Ordering::SeqCst)
    }

    /// Zwraca referencję do współdzielonego muteksu [`RigHub`] (dla zaawansowanych operacji).
    pub fn hub(&self) -> &Arc<TokioMutex<RigHub>> {
        &self.hub
    }

    /// Uruchamia pętlę synchronizacji stanu snapshotu i retransmisji zdarzeń.
    fn spawn_sync_loop(&self, mut hub_event_rx: broadcast::Receiver<RoutedRigEvent>) {
        let snapshot_cache = Arc::clone(&self.snapshot);
        let hub_ref = Arc::clone(&self.hub);
        let event_tx = self.event_tx.clone();
        // Słaby uchwyt: pętla nie podtrzymuje życia runtime. `Drop` ostatniego uchwytu
        // widzi wtedy jedyną silną referencję, a pętla kończy się, gdy uchwytów już nie ma (H-04).
        let shutting_down = Arc::downgrade(&self.shutting_down);
        let panic_observed = Arc::clone(&self.sync_panic_observed);
        let wake_signal = Arc::clone(&self.wake_signal);

        let sync_jh = tokio::spawn(async move {
            use futures_util::FutureExt;
            let res = std::panic::AssertUnwindSafe(async {
                let mut ticker = tokio::time::interval(Duration::from_millis(100));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                while shutting_down
                    .upgrade()
                    .is_some_and(|flag| !flag.load(Ordering::Relaxed))
                {
                    tokio::select! {
                        event_res = hub_event_rx.recv() => {
                            match event_res {
                                Ok(event) => {
                                    // Retransmituj zdarzenie do subskrybentów GUI
                                    let _ = event_tx.send(event);
                                    if let Ok(guard) = wake_signal.lock()
                                        && let Some(ref sig) = *guard {
                                            sig();
                                        }
                                    // Odśwież snapshot
                                    let snap = {
                                        let hub_lock = hub_ref.lock().await;
                                        hub_lock.snapshot()
                                    };
                                    *snapshot_cache.write().unwrap_or_else(std::sync::PoisonError::into_inner) = snap;
                                }
                                Err(broadcast::error::RecvError::Lagged(dropped)) => {
                                    log::warn!("[CatRuntime] Wykryto opóźnienie w kolejce zdarzeń (utracono {dropped}), pobieranie pełnego snapshotu");
                                    let snap = {
                                        let hub_lock = hub_ref.lock().await;
                                        hub_lock.snapshot()
                                    };
                                    *snapshot_cache.write().unwrap_or_else(std::sync::PoisonError::into_inner) = snap;
                                }
                                Err(broadcast::error::RecvError::Closed) => {
                                    break;
                                }
                            }
                        }
                        _ = ticker.tick() => {
                            let snap = {
                                let mut hub_lock = hub_ref.lock().await;
                                hub_lock.poll_service_health();
                                hub_lock.snapshot()
                            };
                            *snapshot_cache.write().unwrap_or_else(std::sync::PoisonError::into_inner) = snap;
                        }
                    }
                }
            });

            if res.catch_unwind().await.is_err() {
                log::error!("[CatRuntime] Wykryto panikę w pętli synchronizacji sync_loop!");
                panic_observed.store(true, Ordering::SeqCst);
            }
        });

        if let Ok(mut lock) = self.sync_handle.lock() {
            *lock = Some(sync_jh);
        }
    }

    /// Asynchronicznie przesyła polecenie zmiany częstotliwości do aktywnego celu odbiorczego.
    pub fn set_frequency(&self, freq_hz: u64) {
        self.send_to_active_rx(RigCommand::SetFrequency(freq_hz));
    }

    /// Asynchronicznie przesyła polecenie zmiany emisji i szerokości pasma do aktywnego celu odbiorczego.
    pub fn set_mode(&self, mode: String, passband_hz: u32) {
        self.send_to_active_rx(RigCommand::SetMode { mode, passband_hz });
    }

    /// Strojenie na stację jedną sekwencją: częstotliwość, emisja, split
    /// (zob. [`crate::cat::tune::apply_tune`]).
    pub fn tune(&self, request: crate::cat::tune::TuneRequest) {
        let hub_ref = Arc::clone(&self.hub);
        let notices = Arc::clone(&self.notices);
        tokio::spawn(async move {
            let mut hub = hub_ref.lock().await;
            let mut active = ActiveRxSink(&mut hub);
            let outcome = crate::cat::tune::apply_tune(&mut active, request).await;
            drop(hub);
            if let Some(problem) = outcome.problem {
                note(&notices, RadioNotice::Tune(problem));
            }
        });
    }

    /// Asynchronicznie przesyła polecenie trybu Split do aktywnego celu odbiorczego.
    pub fn set_split(&self, enabled: bool, tx_vfo: String) {
        self.send_to_active_rx(RigCommand::SetSplit { enabled, tx_vfo });
    }

    /// Asynchronicznie przesyła polecenie wyboru VFO do aktywnego celu odbiorczego.
    pub fn set_vfo(&self, vfo: String) {
        self.send_and_tell(
            RigCommand::SetVfo(vfo.clone()),
            Some(RadioNotice::VfoSelected(vfo)),
        );
    }

    /// Zamienia częstotliwości VFO A i B w radiu, które ma taki rozkaz.
    pub fn swap_vfo(&self) {
        self.send_and_tell(RigCommand::SwapVfo, Some(RadioNotice::VfoSwapped));
    }

    /// Ustawia szerokość filtru. Panel pokazuje ją dopiero po odpowiedzi radia.
    pub fn set_filter(&self, preset: &'static str, hz: u32) {
        self.send_and_tell(
            RigCommand::SetPassband(hz),
            Some(RadioNotice::FilterSet { preset, hz }),
        );
    }

    /// Przekazuje spot (albo czyszczenie spotów) do panoramy aktywnego radia przez
    /// ograniczoną kolejkę (H-04).
    ///
    /// Jedno zadanie wysyła spoty po kolei, więc na blokadę huba czeka naraz najwyżej jeden
    /// spot, a zwolnienie PTT nie stoi w kolejce za setkami zadań. Spot ponad
    /// [`SPOT_QUEUE_CAPACITY`] jest odrzucany (`false`). Zadanie trzyma hub słabą referencją
    /// i kończy się razem z ostatnim uchwytem runtime.
    pub fn show_spot(&self, cmd: RigCommand) -> bool {
        let mut queue = self
            .spot_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let sender = queue.get_or_insert_with(|| {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<RigCommand>(SPOT_QUEUE_CAPACITY);
            let hub_ref = Arc::downgrade(&self.hub);
            tokio::spawn(async move {
                while let Some(cmd) = rx.recv().await {
                    let Some(hub) = hub_ref.upgrade() else {
                        break;
                    };
                    let mut hub = hub.lock().await;
                    if let Err(e) = hub.execute_on_active_rx(cmd, SPOT_COMMAND_TIMEOUT).await {
                        log::debug!("[CatRuntime] Spot nie trafił na panoramę: {e}");
                    }
                }
            });
            tx
        });
        sender.try_send(cmd).is_ok()
    }

    /// Asynchronicznie przesyła dowolne polecenie [`RigCommand`] do aktywnego celu odbiorczego.
    pub fn execute_cmd(&self, cmd: RigCommand) {
        self.send_to_active_rx(cmd);
    }

    /// Wysyła polecenie w tle i zapamiętuje odmowę dla [`Self::take_notices`].
    fn send_to_active_rx(&self, cmd: RigCommand) {
        self.send_and_tell(cmd, None);
    }

    fn send_and_tell(&self, cmd: RigCommand, done: Option<RadioNotice>) {
        let hub_ref = Arc::clone(&self.hub);
        let notices = Arc::clone(&self.notices);
        tokio::spawn(async move {
            let mut hub = hub_ref.lock().await;
            let limit = command_time(&cmd);
            let result = hub.execute_on_active_rx(cmd, limit).await;
            drop(hub);
            let Err(error) = result else {
                if let Some(done) = done {
                    note(&notices, done);
                }
                return;
            };
            log::warn!("[CatRuntime] Radio nie wykonało polecenia: {error}");
            // Brak radia widać w stanie połączenia: osobny komunikat jest tylko dla radia,
            // które działa, a polecenia nie wykonało.
            let detail = match error {
                RigHubError::Service(
                    RigServiceError::CommandExecutionFailed(detail)
                    | RigServiceError::Unsupported(detail),
                ) => detail,
                RigHubError::Service(error @ RigServiceError::DeadlineExceeded) => {
                    error.to_string()
                }
                _ => return,
            };
            note(
                &notices,
                if detail.contains(crate::cat::rig::NO_SECOND_SLICE) {
                    RadioNotice::NoSecondSlice
                } else {
                    RadioNotice::Refused(detail)
                },
            );
        });
    }

    /// Wyniki poleceń od ostatniego wywołania.
    #[must_use]
    pub fn take_notices(&self) -> Vec<RadioNotice> {
        let mut notices = self
            .notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *notices)
    }

    /// Bezpiecznie żąda załączenia nadawania (PTT on) z pełną weryfikacją w [`crate::cat::tx_arbiter::TxArbiter`].
    ///
    /// Wynik można porzucić: niepotwierdzone ON kończy się `PTT OFF` bez udziału wywołującego.
    pub(crate) fn request_tx(
        &self,
        target_rig: RigId,
        timeout: Duration,
    ) -> tokio::task::JoinHandle<(TxClaim, Result<(), CatRuntimeError>)> {
        let request = self.request_tx_claimed(target_rig.clone(), timeout);
        tokio::spawn(async move {
            let result = request.await;
            if let Err(e) = &result.1 {
                log::warn!("[CatRuntime] Odrzucono załączenie TX na '{target_rig}': {e}");
            }
            result
        })
    }

    /// Czy trwa żądanie PTT ON z [`Self::request_tx`] (`10B.1g`, `F-HIGH-07`).
    ///
    /// Hub jest zablokowany przez cały czas oczekiwania na radio, więc migawka pokazuje wtedy
    /// jeszcze `Idle`, choć nadajnik może być już włączony.
    #[must_use]
    pub fn tx_request_in_flight(&self) -> bool {
        self.tx_requests.load(Ordering::SeqCst) > 0
    }

    /// Żądanie PTT ON „w toku” aż do porzucenia uchwytu (testy bramek GUI, bez nadawania).
    #[cfg(test)]
    pub(crate) fn hold_pending_tx_request(&self) -> impl Drop + use<> {
        TxRequestInFlight::new(&self.tx_requests)
    }

    /// Bezpiecznie żąda wyłączenia nadawania (PTT off) ze zwolnieniem blokady w arbitralnym zarządcy TX.
    ///
    /// Zatrzask radia jest ustawiony, zanim metoda wróci: OFF nie czeka na hub ani w kolejce
    /// poleceń i unieważnia każde wcześniejsze żądanie ON tego radia, także czekające
    /// (`3.1`; zob. [`crate::cat::tx_stop`]).
    ///
    /// Wynik można porzucić: OFF i tak wychodzi.
    pub fn release_tx(
        &self,
        target_rig: RigId,
        timeout: Duration,
    ) -> tokio::task::JoinHandle<Result<(), CatRuntimeError>> {
        let release = self.release_tx_confirmed(target_rig.clone(), timeout);
        tokio::spawn(async move {
            let result = release.await;
            if let Err(e) = &result {
                log::warn!("[CatRuntime] Błąd wyłączenia TX na '{target_rig}': {e}");
            }
            result
        })
    }

    /// Radia, które mogą teraz nadawać albo mają ON, które jeszcze czeka. Bez czekania na hub.
    #[must_use]
    pub fn keyed_rigs(&self) -> Vec<RigId> {
        self.tx_stop.keyed_rigs()
    }

    /// „STOP nadawania”: `PTT OFF` i `StopCw` dla każdego radia, które może nadawać albo samo
    /// zgłasza nadawanie. Unieważnia też wszystkie czekające ON i teksty CW stacji.
    ///
    /// Zatrzaski są ustawione, zanim metoda wróci. Wynik to radia, które nie potwierdziły
    /// odbioru, z przyczyną; można go porzucić.
    pub fn stop_transmission(
        &self,
        timeout: Duration,
    ) -> tokio::task::JoinHandle<Vec<(RigId, CatRuntimeError)>> {
        let reporting: Vec<RigId> = self
            .snapshot()
            .rigs
            .into_iter()
            .filter(|(_, rig)| {
                rig.capabilities.ptt && rig.state.as_ref().is_some_and(|state| state.ptt)
            })
            .map(|(rig_id, _)| rig_id)
            .collect();
        let stop = self.tx_stop.stop_all(&reporting);
        let deadline = tokio::time::Instant::now() + timeout;
        let mut waiting: Vec<(RigId, crate::cat::backend::BoxFuture<'static, _>)> = Vec::new();
        for (rig_id, ticket) in stop.off {
            let sent = ticket.clone();
            let settled = settle_in_background(
                Arc::clone(&self.hub),
                Arc::clone(&self.snapshot),
                rig_id.clone(),
                ticket,
                timeout,
            );
            // Arbiter nie prowadzi nadawania z mikrofonu, więc wynik daje sam odczyt po OFF.
            let confirmed = async move {
                settled.await?;
                let report = sent.wait(deadline).await.map_err(RigHubError::Service)?;
                report.result.map_err(RigHubError::Service)?;
                if report.rx_confirmed_at.is_none() {
                    return Err(RigHubError::TxArbiter(TxArbiterError::StateUnknown {
                        reason: TxUnknownReason::UnconfirmedState,
                    })
                    .into());
                }
                Ok(())
            };
            waiting.push((rig_id, Box::pin(confirmed)));
        }
        if let Some((rig_id, ticket)) = stop.stop_cw {
            let hub = Arc::clone(&self.hub);
            let rig = rig_id.clone();
            let settled = wait_for_stop(timeout, async move {
                let mut hub = hub.lock().await;
                hub.finish_stop_cw(&rig, &ticket, stop_deadline()).await
            });
            waiting.push((rig_id, Box::pin(settled)));
        }
        tokio::spawn(async move {
            let mut failed = Vec::new();
            for (rig_id, result) in waiting {
                if let Err(error) = result.await {
                    log::warn!("[CatRuntime] STOP nadawania na '{rig_id}': {error}");
                    failed.push((rig_id, error));
                }
            }
            failed
        })
    }

    /// Czy arbiter nie prowadzi żadnego nadawania (`Idle`). Bez czekania na hub.
    #[must_use]
    pub fn tx_is_idle(&self) -> bool {
        self.tx_stop.is_idle()
    }

    /// Rezerwuje TX dla lokalnego kluczowania CW (WinKeyer/DTR) na czas trwania tekstu.
    ///
    /// Zwraca błąd, gdy inne radio jest właścicielem TX albo stan TX jest nieznany.
    pub async fn begin_local_cw(
        &self,
        target_rig: &RigId,
        duration: Duration,
    ) -> Result<(), crate::cat::tx_arbiter::TxArbiterError> {
        let mut hub = self.hub.lock().await;
        hub.begin_local_cw(target_rig, duration)
    }

    /// Kończy dzierżawę lokalnego kluczowania CW.
    pub async fn end_local_cw(&self, target_rig: &RigId) {
        let last = self.tx_stop.last_local_cw();
        let mut hub = self.hub.lock().await;
        hub.end_local_cw_up_to(target_rig, last);
    }

    /// Synchroniczna próba zajęcia dzierżawy CW dla lokalnego klucza.
    ///
    /// Fail-closed: gdy muteks huba jest zajęty, żądanie jest odrzucane, a nie kolejkowane,
    /// aby UI nie blokowało się i nie wysyłało CW bez potwierdzonej dzierżawy.
    pub fn try_begin_local_cw(
        &self,
        target_rig: &RigId,
        duration: Duration,
    ) -> Result<(), crate::cat::tx_arbiter::TxArbiterError> {
        match self.hub.try_lock() {
            Ok(mut hub) => hub.begin_local_cw(target_rig, duration),
            Err(_) => Err(crate::cat::tx_arbiter::TxArbiterError::Busy {
                current_owner: target_rig.clone(),
            }),
        }
    }

    /// Wydłuża trwającą dzierżawę lokalnego klucza, który zwolnił teraz z `from` do `to`.
    /// Przy zajętym hubie zmiana czeka na niego w tle, a czas liczy się od tej chwili.
    pub fn slow_local_cw(&self, target_rig: &RigId, from: u8, to: u8) {
        let at = tokio::time::Instant::now();
        if let Ok(mut hub) = self.hub.try_lock() {
            hub.slow_local_cw(target_rig, at, from, to);
            return;
        }
        let (hub, rig) = (Arc::clone(&self.hub), target_rig.clone());
        tokio::spawn(async move { hub.lock().await.slow_local_cw(&rig, at, from, to) });
    }

    /// Synchroniczne zwolnienie dzierżawy CW.
    ///
    /// Gdy muteks huba jest chwilowo zajęty (np. przez polling CAT), zwolnienie jest
    /// przekazywane do zadania asynchronicznego, aby nie zginęło i nie blokowało PTT
    /// innego radia aż do wygaśnięcia dzierżawy. Dotyczy tylko tekstów zaczętych do tej chwili.
    pub fn try_end_local_cw(&self, target_rig: &RigId) {
        self.try_end_local_cw_up_to(target_rig, self.last_local_cw());
    }

    /// Numer tekstu klucza lokalnego, który ostatnio wziął dzierżawę.
    #[must_use]
    pub fn last_local_cw(&self) -> u64 {
        self.tx_stop.last_local_cw()
    }

    /// Jak [`Self::try_end_local_cw`], ale dzierżawę oddaje tylko tekst, który ją wziął:
    /// późniejszy niż `last` trzyma ją dalej.
    pub fn try_end_local_cw_up_to(&self, target_rig: &RigId, last: u64) {
        if let Ok(mut hub) = self.hub.try_lock() {
            hub.end_local_cw_up_to(target_rig, last);
        } else {
            let hub = Arc::clone(&self.hub);
            let rig = target_rig.clone();
            tokio::spawn(async move {
                let mut hub = hub.lock().await;
                hub.end_local_cw_up_to(&rig, last);
            });
        }
    }

    /// Bezpiecznie i asynchronicznie żąda załączenia nadawania (PTT on) z potwierdzeniem z [crate::cat::tx_arbiter::TxArbiter].
    ///
    /// Prawo do ON powstaje w chwili wywołania, a nie dopiero po zajęciu huba: `PTT OFF`
    /// zgłoszone później unieważnia to żądanie, nawet gdy ono jeszcze czeka.
    pub fn request_tx_confirmed(
        &self,
        target_rig: RigId,
        timeout: Duration,
    ) -> impl Future<Output = Result<(), CatRuntimeError>> + Send + use<> {
        let request = self.request_tx_claimed(target_rig, timeout);
        async move { request.await.1 }
    }

    /// Jak [`Self::request_tx_confirmed`]; [`TxClaim`] mówi, co trzeba później wyłączyć.
    pub(crate) fn request_tx_claimed(
        &self,
        target_rig: RigId,
        timeout: Duration,
    ) -> impl Future<Output = (TxClaim, Result<(), CatRuntimeError>)> + Send + use<> {
        // `10B.1j` (`R3-MED-02`): żądanie jest „w toku” od razu (także w oczekiwaniu na hub),
        // a migawka z wynikiem trafia do GUI, zanim przestanie nim być.
        let in_flight = TxRequestInFlight::new(&self.tx_requests);
        let permit = self.tx_stop.permit_ptt(&target_rig);
        let hub = Arc::clone(&self.hub);
        let snapshot_cache = Arc::clone(&self.snapshot);
        let tx_stop = Arc::clone(&self.tx_stop);
        async move {
            let mut keying = KeyingOn {
                hub: Arc::clone(&hub).lock_owned().await,
                shared_hub: hub,
                snapshot_cache,
                tx_stop,
                rig_id: target_rig,
                finished: false,
                _in_flight: in_flight,
            };
            let rig_id = keying.rig_id.clone();
            let unknown_before = keying.hub.tx_arbiter().is_unknown();
            let result = keying
                .hub
                .request_tx_permitted(&rig_id, permit, timeout)
                .await
                .map_err(CatRuntimeError::Hub);
            keying.finished = true;
            let claim = match (keying.hub.tx_arbiter().state(), &result) {
                (TxArbiterState::Owned { command_id, .. }, Ok(())) => TxClaim::Owned(*command_id),
                (TxArbiterState::Unknown { .. }, Err(_)) if !unknown_before => TxClaim::Unconfirmed,
                _ => TxClaim::NotSent,
            };
            (claim, result)
        }
    }

    /// Wyłącza nadawanie, które zaczęła kończąca się sesja. `None`: nie ma czego wyłączać albo
    /// radio nadaje już dla kogoś innego.
    pub(crate) fn release_tx_claimed(
        &self,
        target_rig: RigId,
        claim: TxClaim,
        timeout: Duration,
    ) -> Option<impl Future<Output = Result<(), CatRuntimeError>> + Send + use<>> {
        let ticket = self.tx_stop.request_off_for(&target_rig, claim)?;
        Some(settle_in_background(
            Arc::clone(&self.hub),
            Arc::clone(&self.snapshot),
            target_rig,
            ticket,
            timeout,
        ))
    }

    /// Bezpiecznie i asynchronicznie żąda wyłączenia nadawania (PTT off) z potwierdzeniem z arbitra nadawania.
    ///
    /// Zatrzask jest ustawiony, zanim metoda wróci. Uzgodnienie stanu arbitra biegnie we
    /// własnym zadaniu, więc porzucenie wyniku niczego nie cofa, a `timeout` ogranicza tylko
    /// czekanie wywołującego. Wymaga działającego środowiska Tokio.
    pub fn release_tx_confirmed(
        &self,
        target_rig: RigId,
        timeout: Duration,
    ) -> impl Future<Output = Result<(), CatRuntimeError>> + Send + use<> {
        release_in_background(
            &self.tx_stop,
            Arc::clone(&self.hub),
            Arc::clone(&self.snapshot),
            target_rig,
            timeout,
        )
    }

    /// Zatrzymuje tekst CW nadawany przez radio (`StopCw`) tą samą drogą co `PTT OFF`:
    /// bez czekania na hub i na polecenie w toku.
    pub fn stop_cw_confirmed(
        &self,
        rig_id: RigId,
        timeout: Duration,
    ) -> impl Future<Output = Result<(), CatRuntimeError>> + Send + use<> {
        let ticket = self.tx_stop.request_stop_cw(&rig_id);
        let hub = Arc::clone(&self.hub);
        wait_for_stop(timeout, async move {
            let mut hub = hub.lock().await;
            let ticket = ticket.ok_or_else(|| RigHubError::RigNotFound(rig_id.clone()))?;
            hub.finish_stop_cw(&rig_id, &ticket, stop_deadline()).await
        })
    }

    /// Asynchronicznie wykonuje polecenie na wskazanym radiu z oczekiwaniem na potwierdzenie.
    ///
    /// Zatrzymanie nadawania idzie zatrzaskiem radia, a prawo do nadawania (`SetPtt(true)`,
    /// `SendCw`) powstaje w chwili pierwszego odpytania, przed czekaniem na hub.
    pub async fn execute_cmd_for_rig(
        &self,
        rig_id: RigId,
        cmd: RigCommand,
        timeout: Duration,
    ) -> Result<(), CatRuntimeError> {
        let permit = match cmd {
            RigCommand::SetPtt(true) => return self.request_tx_confirmed(rig_id, timeout).await,
            RigCommand::SetPtt(false) => return self.release_tx_confirmed(rig_id, timeout).await,
            RigCommand::StopCw => return self.stop_cw_confirmed(rig_id, timeout).await,
            RigCommand::SendCw(_) => Some(self.tx_stop.permit_cw(&rig_id)),
            _ => None,
        };
        let mut hub = self.hub.lock().await;
        let command_id = hub.next_command_id();
        let deadline = tokio::time::Instant::now() + timeout;
        let target = crate::cat::routing::RigTarget::rig_only(rig_id);
        let routed = crate::cat::routing::RoutedRigCommand::new(command_id, target, cmd, deadline);
        hub.route_permitted(routed, permit)
            .await
            .map_err(CatRuntimeError::Hub)
    }

    /// Zdejmuje blokadę TX decyzją operatora z okna stanu TX (`3.14`); warunki opisuje
    /// [`RigHub::confirm_receive_by_operator`]. Każde przyjęte potwierdzenie zostawia wpis
    /// w diagnostyce CAT.
    pub fn confirm_receive_by_operator(
        &self,
        confirmation: OperatorRxConfirmation,
    ) -> tokio::task::JoinHandle<Result<(), CatRuntimeError>> {
        let runtime = self.clone();
        tokio::spawn(async move {
            let mut hub = runtime.hub.lock().await;
            // ON, które czeka na hub, jest żądaniem w toku.
            if let Some(current_rig) = confirmation.rigs.first()
                && runtime.tx_request_in_flight()
            {
                return Err(RigHubError::TxArbiter(TxArbiterError::AlreadyRequesting {
                    current_rig: current_rig.clone(),
                })
                .into());
            }
            let confirmed = hub.confirm_receive_by_operator(&confirmation)?;
            store_snapshot(&runtime.snapshot, &hub);
            for rig_id in &confirmed {
                log::warn!("[CatRuntime] Operator potwierdził odbiór radia '{rig_id}'");
                runtime
                    .frame_logs
                    .log_for(rig_id)
                    .event(|| TxJournalKind::OperatorConfirmedReceive.describe());
            }
            Ok(())
        })
    }

    /// Bezpieczna resynchronizacja arbitra nadawania po wejściu w stan `Unknown`.
    pub fn resync_tx(&self, rig_id: RigId, timeout: Duration) {
        let hub_ref = Arc::clone(&self.hub);
        tokio::spawn(async move {
            let mut hub = hub_ref.lock().await;
            if let Err(e) = hub.resync_tx_arbiter(&rig_id, timeout).await {
                log::warn!("[CatRuntime] Resynchronizacja TX dla '{rig_id}' nie powiodła się: {e}");
            }
        });
    }

    /// Ustawia aktywny cel odbiorczy (Active RX).
    pub fn set_active_rx(&self, target: RigTarget) {
        let hub_ref = Arc::clone(&self.hub);
        tokio::spawn(async move {
            let mut hub = hub_ref.lock().await;
            if let Err(e) = hub.set_active_rx_target(target) {
                log::warn!("[CatRuntime] Błąd ustawienia Active RX: {e}");
            }
        });
    }

    /// Ustawia aktywny cel nadawczy (Active TX).
    pub fn set_active_tx(&self, target: RigTarget) {
        let hub_ref = Arc::clone(&self.hub);
        tokio::spawn(async move {
            let mut hub = hub_ref.lock().await;
            if let Err(e) = hub.set_active_tx_target(target) {
                log::warn!("[CatRuntime] Błąd ustawienia Active TX: {e}");
            }
        });
    }

    /// Łączy ponownie jedno radio, z nowym kontem sieciowym. Pozostałe radia pracują dalej, a
    /// wybór aktywnego radia (RX i TX) zostaje.
    pub async fn reconnect_rig(
        &self,
        rig_id: &RigId,
        login: Option<&KnsLogin>,
    ) -> Result<(), CatRuntimeError> {
        let config = {
            let settings = self.settings.write();
            let mut settings = settings.unwrap_or_else(PoisonError::into_inner);
            match login {
                Some(login) => settings.1.insert(rig_id.clone(), login.clone()),
                None => settings.1.remove(rig_id),
            };
            settings.0.clone()
        };
        let Some(rig) = config.rigs.iter().find(|rig| &rig.id == rig_id) else {
            return Ok(());
        };
        let mut hub = self.hub.lock().await;
        let rx = hub.active_rx_target().map(|rx| rx.target().clone());
        let tx = hub.active_tx_target().map(|tx| tx.target().clone());
        if let Err(e) = hub.remove_rig(rig_id, Duration::from_millis(1500)).await {
            log::debug!("[CatRuntime] {rig_id}: {e}");
        }
        hub.register_service(spawn_rig(&config, rig, login, &self.frame_logs)?)?;
        if let Some(target) = rx.filter(|target| &target.rig_id == rig_id) {
            hub.set_active_rx_target(target)?;
        }
        if let Some(target) = tx.filter(|target| &target.rig_id == rig_id) {
            hub.set_active_tx_target(target)?;
        }
        Ok(())
    }

    /// Aktualizuje działającą stację na podstawie nowej konfiguracji [`CatStationConfig`].
    pub async fn apply_config(&mut self, config: &CatStationConfig) -> Result<(), CatRuntimeError> {
        config.validate()?;

        // 1. Zatrzymanie bieżących sesji w hubie
        self.shutdown(Duration::from_millis(2000)).await?;

        // 2. Start nowego huba i usług
        let (_, logins) = self.settings();
        let new_runtime = Self::start_with_logins(config, logins, self.frame_logs.clone()).await?;
        *self = new_runtime;
        Ok(())
    }

    /// Kontrolowany, asynchroniczny shutdown całego środowiska wykonawczego.
    pub async fn shutdown(&mut self, timeout: Duration) -> Result<(), CatRuntimeError> {
        self.shutting_down.store(true, Ordering::SeqCst);

        // OFF wychodzi od razu, także gdy hub jest zajęty poleceniem w toku.
        let stop = self.tx_stop.stop_all(&[]);
        let mut hub = self.hub.lock().await;
        let hub_res = hub.shutdown_after(stop, timeout).await;

        // Zaktualizuj snapshot na stan końcowy
        *self
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = hub.snapshot();
        drop(hub);

        // Dołącz i zamknij pętlę synchronizacji snapshotu
        let handle_opt = self.sync_handle.lock().ok().and_then(|mut l| l.take());
        if let Some(mut handle) = handle_opt {
            let _ = tokio::time::timeout(Duration::from_millis(500), &mut handle).await;
        }

        hub_res.map_err(Into::into)
    }

    /// Synchroniczne opakowanie metody shutdown do wywołania podczas zamykania aplikacji (np. `on_exit`).
    ///
    /// # Gwarancje bezpieczeństwa:
    /// - Bezpieczne do wywołania zarówno z wnętrza aktywnego środowiska Tokio, jak i poza nim,
    /// - Nigdy nie powoduje błędu `Cannot start a runtime from within a runtime` (brak nested runtime panic),
    /// - Globalny deadline obejmuje cały proces shutdownu,
    /// - Całkowita idempotentność: wielokrotne wywołanie nie wykonuje zbędnych operacji.
    pub fn shutdown_blocking(&mut self, timeout: Duration) {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut self_clone = self.clone();

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let res = handle.block_on(async move { self_clone.shutdown(timeout).await });
                let _ = tx.send(res);
            });
            let _ = rx.recv_timeout(timeout + Duration::from_millis(200));
        } else if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            let _ = rt.block_on(async move { self_clone.shutdown(timeout).await });
        }
    }
}

impl Drop for CatRuntime {
    fn drop(&mut self) {
        if Arc::strong_count(&self.shutting_down) == 1 {
            self.shutting_down.store(true, Ordering::SeqCst);
            if let Ok(mut lock) = self.sync_handle.lock()
                && let Some(jh) = lock.take()
            {
                jh.abort();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
    use crate::cat::rig::{PanadapterSpot, RigCapabilities, RigError, RigState};

    /// Radio SDR, którego panorama długo obsługuje każdy spot (zdegradowany backend).
    struct SlowSpotRig {
        ptt: bool,
    }

    impl RigBackend for SlowSpotRig {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Tci
        }
        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities::all()
        }
        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            Box::pin(std::future::ready(Ok(())))
        }
        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            let st = RigState {
                ptt: self.ptt,
                connected: true,
                ..Default::default()
            };
            Box::pin(std::future::ready(Ok(st)))
        }
        fn execute<'a>(
            &'a mut self,
            command: &'a RigCommand,
        ) -> BoxFuture<'a, Result<(), RigError>> {
            match command {
                RigCommand::ShowSpot(_) | RigCommand::ClearSpots => Box::pin(async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    Ok(())
                }),
                RigCommand::SetPtt(on) => {
                    self.ptt = *on;
                    Box::pin(std::future::ready(Ok(())))
                }
                _ => Box::pin(std::future::ready(Ok(()))),
            }
        }
        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }

    fn spot(n: u32) -> RigCommand {
        RigCommand::ShowSpot(Box::new(PanadapterSpot {
            callsign: format!("SP{n}ABC"),
            rx_hz: 14_025_000 + u64::from(n),
            tx_hz: None,
            mode: Some("CW".to_string()),
            color_argb: 0xFF00_FF00,
            spotter: String::new(),
            comment: String::new(),
            lifetime_secs: 600,
        }))
    }

    /// H-04: seria spotów z klastra przy powolnej panoramie jest ograniczona i nie
    /// odkłada zwolnienia PTT za setkami zadań czekających na hub.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flood_of_spots_is_bounded_and_never_holds_back_the_ptt_release() {
        let mut hub = RigHub::new();
        let rig_id = RigId::new("sdr-1").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(SlowSpotRig { ptt: false }),
            Duration::from_millis(20),
        );
        let worker = tokio::spawn(service.run());
        handle.attach_join_handle(worker);
        hub.register_rig(rig_id.clone(), handle).unwrap();
        let runtime = CatRuntime::with_hub(hub);
        runtime.set_active_rx(RigTarget::rig_only(rig_id.clone()));
        tokio::time::sleep(Duration::from_millis(80)).await;

        runtime
            .request_tx_confirmed(rig_id.clone(), Duration::from_millis(1500))
            .await
            .expect("TX on");
        let accepted = (0..200).filter(|n| runtime.show_spot(spot(*n))).count();
        assert!(
            accepted <= SPOT_QUEUE_CAPACITY + 1,
            "{accepted} spots were queued"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;

        let started = tokio::time::Instant::now();
        let released = tokio::time::timeout(
            Duration::from_secs(3),
            runtime.release_tx_confirmed(rig_id, Duration::from_millis(1500)),
        )
        .await;
        assert!(matches!(released, Ok(Ok(()))), "{released:?}");
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "PTT release waited {:?} behind the spots",
            started.elapsed()
        );
    }

    /// `10B.1a` (`C-03`): start środowiska CAT zapamiętuje w rejestrze buforów hosty
    /// konfiguracji niewidoczne według O8 (także radia wyłączonego), więc raport po zmianie
    /// konfiguracji nadal je redaguje. Bez połączeń: radio jest wyłączone.
    #[tokio::test]
    async fn c_03_runtime_start_remembers_hidden_hosts_for_the_report() {
        use crate::core::cat_config::{
            CatStationConfig, KenwoodConfig, KenwoodTransportConfig, RigBackendConfig, RigConfig,
        };
        let config = CatStationConfig {
            rigs: vec![RigConfig {
                id: RigId::new("ts890").unwrap(),
                enabled: false,
                display_name: "TS-890S".to_string(),
                backend: RigBackendConfig::Kenwood(KenwoodConfig {
                    transport: KenwoodTransportConfig::Lan {
                        host: " Shack.Example.org ".to_string(),
                        port: 60000,
                    },
                    ..KenwoodConfig::default()
                }),
                poll_interval_ms: 500,
                command_timeout_ms: 1500,
            }],
            ..CatStationConfig::default()
        };
        let registry = FrameLogRegistry::default();
        let runtime = CatRuntime::start_with_frame_logs(&config, registry.clone())
            .await
            .expect("runtime");
        drop(runtime);
        assert_eq!(
            registry.snapshot().hidden_hosts,
            vec!["Shack.Example.org".to_string()]
        );
    }

    /// H-04: porzucenie ostatniego uchwytu runtime (bez jawnego `shutdown`) zatrzymuje pętlę
    /// synchronizacji, a z nią hub, sesje radiowe i porty.
    #[tokio::test]
    async fn dropping_the_last_runtime_stops_the_sync_loop_and_frees_the_hub() {
        let runtime = CatRuntime::with_hub(RigHub::new());
        let hub = Arc::downgrade(runtime.hub());
        drop(runtime);
        for _ in 0..50 {
            if hub.upgrade().is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the sync loop kept the hub alive after the last runtime was dropped");
    }

    /// Radio, które potwierdza PTT ON dopiero po 200 ms.
    struct SlowPttRig {
        ptt: bool,
        commands: Arc<std::sync::Mutex<Vec<bool>>>,
    }

    impl crate::cat::backend::RigBackend for SlowPttRig {
        fn kind(&self) -> crate::cat::backend::CatBackendKind {
            crate::cat::backend::CatBackendKind::Hamlib
        }
        fn capabilities(&self) -> crate::cat::rig::RigCapabilities {
            crate::cat::rig::RigCapabilities::ALL
        }
        fn connect(
            &mut self,
        ) -> crate::cat::backend::BoxFuture<'_, Result<(), crate::cat::rig::RigError>> {
            Box::pin(async { Ok(()) })
        }
        fn disconnect(&mut self) -> crate::cat::backend::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn poll(
            &mut self,
        ) -> crate::cat::backend::BoxFuture<
            '_,
            Result<crate::cat::rig::RigState, crate::cat::rig::RigError>,
        > {
            let state = crate::cat::rig::RigState {
                connected: true,
                ptt: self.ptt,
                ..Default::default()
            };
            Box::pin(async move { Ok(state) })
        }
        fn execute<'a>(
            &'a mut self,
            command: &'a RigCommand,
        ) -> crate::cat::backend::BoxFuture<'a, Result<(), crate::cat::rig::RigError>> {
            Box::pin(async move {
                if let RigCommand::SetPtt(on) = command {
                    self.commands.lock().unwrap().push(*on);
                    if *on {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    self.ptt = *on;
                }
                Ok(())
            })
        }
    }

    /// `10B.1g` (`F-HIGH-07`): oczekiwanie na potwierdzenie PTT ON jest widoczne od razu, choć
    /// migawka huba pokazuje jeszcze `Idle`, a PTT OFF wysłane w tym czasie trafia do radia po
    /// PTT ON i kończy nadawanie.
    #[tokio::test]
    async fn f_high_07_release_during_a_pending_request_follows_it() {
        use crate::cat::tx_arbiter::TxArbiterState;
        let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut hub = RigHub::new();
        let rig_id = RigId::new("slow-1").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(SlowPttRig {
                ptt: false,
                commands: Arc::clone(&commands),
            }),
            Duration::from_millis(20),
        );
        handle.attach_join_handle(tokio::spawn(service.run()));
        hub.register_rig(rig_id.clone(), handle).unwrap();
        let runtime = CatRuntime::with_hub(hub);
        tokio::time::sleep(Duration::from_millis(80)).await;

        let limit = Duration::from_millis(1500);
        runtime.request_tx(rig_id.clone(), limit);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(runtime.tx_request_in_flight());
        assert!(matches!(runtime.snapshot().tx_state, TxArbiterState::Idle));
        runtime.release_tx(rig_id, limit);

        let deadline = tokio::time::Instant::now() + limit;
        while commands.lock().unwrap().len() < 2 {
            assert!(tokio::time::Instant::now() < deadline, "PTT OFF was lost");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(*commands.lock().unwrap(), [true, false]);
        assert!(!runtime.tx_request_in_flight());
        assert!(matches!(runtime.snapshot().tx_state, TxArbiterState::Idle));
    }

    /// `10B.1j` (`R3-MED-02`): PTT ON z potwierdzeniem (Voice Keyer, wtyczki, REST API) jest
    /// „w toku” przez całe oczekiwanie, a po powrocie migawka pokazuje już wynik — utrata fokusu
    /// w tym czasie nie widzi fałszywego `Idle`.
    #[tokio::test]
    async fn r3_med_02_confirmed_request_is_in_flight_and_refreshes_the_snapshot() {
        use crate::cat::tx_arbiter::TxArbiterState;
        let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut hub = RigHub::new();
        let rig_id = RigId::new("slow-1").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(SlowPttRig {
                ptt: false,
                commands: Arc::clone(&commands),
            }),
            Duration::from_millis(20),
        );
        handle.attach_join_handle(tokio::spawn(service.run()));
        hub.register_rig(rig_id.clone(), handle).unwrap();
        let runtime = Arc::new(CatRuntime::with_hub(hub));
        tokio::time::sleep(Duration::from_millis(80)).await;

        let request = {
            let runtime = Arc::clone(&runtime);
            let rig_id = rig_id.clone();
            tokio::spawn(async move {
                runtime
                    .request_tx_confirmed(rig_id, Duration::from_millis(1500))
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(runtime.tx_request_in_flight(), "waiting for the radio");
        request.await.unwrap().unwrap();
        assert!(!runtime.tx_request_in_flight());
        assert!(
            !matches!(runtime.snapshot().tx_state, TxArbiterState::Idle),
            "the snapshot shows the result: {:?}",
            runtime.snapshot().tx_state
        );
        runtime
            .release_tx_confirmed(rig_id, Duration::from_millis(1500))
            .await
            .unwrap();
    }
}
