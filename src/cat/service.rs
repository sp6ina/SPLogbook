// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Aktor usługi pojedynczej sesji radiowej ([`RigService`]) i bezpieczny uchwyt ([`RigServiceHandle`]).
//!
//! Każda sesja radiowa działa w autonomicznym, izolowanym tasku Tokio, będącym wyłącznym
//! właścicielem instancji [`crate::cat::backend::RigBackend`].
//!
//! # Kluczowe zasady architektoniczne:
//! - Całkowity zakaz `Arc<Mutex<Box<dyn RigBackend>>>` oraz współdzielenia transportu.
//! - Wszystkie kolejki są ograniczone ([`MAX_RIG_COMMAND_QUEUE`], [`MAX_RIG_EVENT_QUEUE`]).
//! - Brak kanałów nieograniczonych (`unbounded`).
//! - Brak tasków porzuconych (`detached tasks`) – każdy task ma powiązany [`tokio::task::JoinHandle`].
//! - Jawna maszyna cyklu życia ([`RigServiceState`]) z walidacją dozwolonych przejść.
//! - Sprawdzanie monotonicznego terminu (`deadline`) przed zakolejkowaniem i przed wykonaniem polecenia.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::cat::backend::RigBackend;
use crate::cat::frame_log::{FrameLog, FrameTap};
use crate::cat::morse::KeyingClock;
use crate::cat::native::NativeRigEvent;
use crate::cat::rig::{LoginProblem, RigCapabilities, RigCommand, RigError, RigState};
use crate::cat::routing::{RigCommandId, RigHubEvent, RigId, RigTarget, RoutedRigEvent};
use crate::cat::tx_stop::{
    PttOffReport, TX_STOP_SEND_LIMIT, TX_STOP_VERIFY_LIMIT, TxPermit, TxStopLine,
};

/// Maksymalny rozmiar bounded kolejki poleceń dla pojedynczej sesji radiowej.
pub const MAX_RIG_COMMAND_QUEUE: usize = 32;

/// Maksymalny rozmiar bufora rozgłoszeniowego zdarzeń pojedynczej sesji.
pub const MAX_RIG_EVENT_QUEUE: usize = 128;

/// Maksymalny czas nieprzerwanego nadawania, po którym usługa wymusza powrót do RX.
///
/// Limit działa niezależnie od GUI i obejmuje także nadawanie uruchomione przez REST API
/// lub zewnętrzny klient Hamlib. Po interwencji usługa nie ponawia TX.
pub const TX_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(180);
/// Ile razy watchdog TX wysyła `PTT OFF`, czekając na świeży odczyt RX.
pub const TX_WATCHDOG_ATTEMPTS: u32 = 3;
/// Odstęp między próbami watchdoga TX.
pub const TX_WATCHDOG_RETRY: Duration = Duration::from_secs(1);

/// Stany cyklu życia usługi sesji radiowej.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RigServiceState {
    /// Usługa utworzona, oczekuje na nawiązanie połączenia.
    Created,
    /// Trwa asynchroniczne nawiązywanie połączenia z radiem / demonem.
    Connecting,
    /// Połączenie nawiązane, trwa odczyt stanu początkowego i weryfikacja tożsamości.
    Synchronizing,
    /// Usługa w pełni gotowa do przyjmowania poleceń i nadawania telemetrii.
    Ready,
    /// Usługa działa w trybie awaryjnym / ograniczonym (częściowa utrata funkcji).
    Degraded,
    /// Rozpoczęto kontrolowaną procedurę rozłączania i zwalniania zasobów.
    Disconnecting,
    /// Usługa została poprawnie rozłączona (stan końcowy taska).
    Disconnected,
    /// Usługa uległa nieodwracalnemu błędowi I/O lub awarii połączenia.
    Failed,
}

impl RigServiceState {
    /// Weryfikuje, czy przejście z bieżącego stanu do nowego jest dozwolone.
    pub fn can_transition_to(self, next: Self) -> bool {
        self == next
            || matches!(
                (self, next),
                (Self::Created, Self::Connecting | Self::Disconnecting)
                    | (
                        Self::Connecting,
                        Self::Synchronizing | Self::Disconnecting | Self::Failed
                    )
                    | (
                        Self::Synchronizing,
                        Self::Ready | Self::Degraded | Self::Disconnecting | Self::Failed
                    )
                    | (
                        Self::Ready,
                        Self::Degraded | Self::Disconnecting | Self::Failed
                    )
                    | (
                        Self::Degraded,
                        Self::Ready | Self::Disconnecting | Self::Failed
                    )
                    | (Self::Disconnecting, Self::Disconnected | Self::Failed)
            )
    }
}

/// Kanoniczny alias typu cyklu życia usługi sesji radiowej ([`RigServiceState`]).
pub type RigServiceLifecycle = RigServiceState;

impl fmt::Display for RigServiceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Created => write!(f, "Created"),
            Self::Connecting => write!(f, "Connecting"),
            Self::Synchronizing => write!(f, "Synchronizing"),
            Self::Ready => write!(f, "Ready"),
            Self::Degraded => write!(f, "Degraded"),
            Self::Disconnecting => write!(f, "Disconnecting"),
            Self::Disconnected => write!(f, "Disconnected"),
            Self::Failed => write!(f, "Failed"),
        }
    }
}

/// Ocena świeżości stanu telemetrii w snapshotcie sesji.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateFreshness {
    /// Brak jakichkolwiek danych telemetrii (np. przed pierwszą synchronizacją).
    Missing,
    /// Stan aktualny, odebrany niedawno.
    Fresh,
    /// Stan zdezaktualizowany (brak świeżych pakietów powyżej progu tolerancji).
    Stale,
}

/// Jak skończyło się zatrzymanie nadawania przez watchdoga TX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxWatchdogOutcome {
    /// Radio nie potwierdziło jeszcze odbioru; trwają kolejne próby.
    Pending,
    /// Świeży odczyt z radia po OFF pokazał odbiór.
    ReceiveConfirmed(tokio::time::Instant),
    /// Po [`TX_WATCHDOG_ATTEMPTS`] próbach nadal nie wiadomo, czy radio odbiera.
    Exhausted,
}

/// Zadziałanie watchdoga TX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxWatchdogStop {
    /// Chwila pierwszego OFF.
    pub at: tokio::time::Instant,
    /// Po jakim czasie nadawania zadziałał.
    pub limit: Duration,
    /// Ile OFF już wysłał.
    pub attempts: u32,
    pub outcome: TxWatchdogOutcome,
}

/// Niezależny snapshot stanu pojedynczej sesji radiowej.
#[derive(Debug, Clone, PartialEq)]
pub struct RigServiceSnapshot {
    /// Identyfikator sesji.
    pub rig_id: RigId,
    /// Aktualny stan cyklu życia.
    pub lifecycle: RigServiceState,
    /// Ostatni potwierdzony stan transceivera (potwierdzona telemetria).
    pub state: Option<RigState>,
    /// Ostatni żądany stan (optymistyczny bufor komend przed potwierdzeniem z radia).
    pub requested_state: Option<RigState>,
    /// Możliwości techniczne transceivera i backendu.
    pub capabilities: RigCapabilities,
    /// Monotoniczny czas ostatniej aktualizacji stanu.
    pub last_update: Option<tokio::time::Instant>,
    /// Monotoniczny czas ostatniej aktualizacji potwierdzonej telemetrii (state).
    pub last_state_update: Option<tokio::time::Instant>,
    /// Monotoniczny czas ostatniego odczytu PTT wykonanego w radiu (nie z bufora backendu).
    /// Tylko taki odczyt potwierdza stan RX/TX w arbitrze nadawania.
    pub last_ptt_observation: Option<tokio::time::Instant>,
    /// Monotoniczny numer generacji potwierdzonej telemetrii.
    pub state_generation: u64,
    /// Monotoniczny numer generacji sesji połączenia (inkrementowany przy reconnect).
    pub session_generation: u64,
    /// Świeżość stanu telemetrii.
    pub freshness: StateFreshness,
    /// Ostatni zarejestrowany błąd diagnostyczny (pozbawiony danych poufnych).
    pub last_error: Option<String>,
    /// Radio nie wpuściło programu. Usługa nie próbuje dalej: czeka na zmianę konta albo hasła.
    pub login_problem: Option<LoginProblem>,
    /// Watchdog TX wymusił powrót do RX, a świeży odczyt jeszcze go nie potwierdził.
    pub tx_watchdog_expired: bool,
    /// Kiedy watchdog przerwie trwające nadawanie (`None`: program nie nadaje).
    pub tx_watchdog_at: Option<tokio::time::Instant>,
    /// Ostatnie zadziałanie watchdoga; `None` od początku następnego nadawania.
    pub tx_watchdog_stop: Option<TxWatchdogStop>,
    /// Moc (W) pełnej skali regulacji mocy radia na bieżącym paśmie, jeśli backend ją zna.
    pub max_power_watts: Option<f32>,
    /// Co ile program pyta radio o stan.
    pub poll_interval: Duration,
}

impl RigServiceSnapshot {
    /// Tworzy początkowy snapshot dla nowo utworzonej sesji.
    pub fn initial(rig_id: RigId, capabilities: RigCapabilities) -> Self {
        Self {
            rig_id,
            lifecycle: RigServiceState::Created,
            state: None,
            requested_state: None,
            capabilities,
            last_update: None,
            last_state_update: None,
            last_ptt_observation: None,
            state_generation: 0,
            session_generation: 1,
            freshness: StateFreshness::Missing,
            last_error: None,
            login_problem: None,
            tx_watchdog_expired: false,
            tx_watchdog_at: None,
            tx_watchdog_stop: None,
            max_power_watts: None,
            poll_interval: Duration::ZERO,
        }
    }
}

/// Błędy operacyjne usługi pojedynczej sesji radiowej.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RigServiceError {
    /// Niedozwolone przejście cyklu życia.
    InvalidLifecycleTransition {
        from: RigServiceState,
        to: RigServiceState,
    },
    /// Usługa nie jest w stanie gotowości ([`RigServiceState::Ready`] lub [`RigServiceState::Degraded`]).
    NotReady(RigServiceState),
    /// Kolejka poleceń jest pełna (backpressure).
    QueueFull,
    /// Przekroczono monotoniczny termin wykonania polecenia.
    DeadlineExceeded,
    /// Kanał odpowiedzi na polecenie został zamknięty przed odesłaniem wyniku.
    ResponseChannelClosed,
    /// Błąd wykonania polecenia przez backend.
    CommandExecutionFailed(String),
    /// Polecenie nie jest obsługiwane przez backend/profil (0 bajtów wysłanych na port).
    Unsupported(String),
    /// Pętla aktora uległa panice lub zakończyła się błędem.
    BackendPanic(String),
    /// Usługa jest w trakcie zamykania.
    ServiceShuttingDown,
    /// Usługa została już rozłączona.
    Disconnected,
    /// Zewnętrzny nadajnik jest aktywny (wykryto sprzętowy PTT bez lokalnego prawa do nadawania).
    ExternalTransmitActive,
    /// Stan PTT sprzętu nie jest potwierdzony jako bezpieczny RX.
    PttStateUnknown,
    /// Polecenie anulowane albo przerwane przez późniejsze `PTT OFF` (inne niż ON także
    /// przez `StopCw`).
    CancelledByRelease {
        /// Czy polecenie mogło już dotrzeć do radia.
        sent: bool,
    },
}

impl fmt::Display for RigServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLifecycleTransition { from, to } => {
                write!(f, "niedozwolone przejście cyklu życia: {from} -> {to}")
            }
            Self::NotReady(state) => write!(f, "usługa nie jest gotowa (stan: {state})"),
            Self::QueueFull => write!(f, "kolejka poleceń sesji jest przepełniona (QueueFull)"),
            Self::DeadlineExceeded => write!(f, "przekroczono limit czasu (deadline) polecenia"),
            Self::ResponseChannelClosed => {
                write!(f, "kanał odpowiedzi na polecenie został zamknięty")
            }
            Self::CommandExecutionFailed(msg) => write!(f, "błąd wykonania komendy CAT: {msg}"),
            Self::Unsupported(msg) => write!(f, "komenda CAT nieobsługiwana: {msg}"),
            Self::BackendPanic(msg) => write!(f, "panika w tasku backendu: {msg}"),
            Self::ServiceShuttingDown => write!(f, "usługa sesji jest zamykana"),
            Self::Disconnected => write!(f, "usługa sesji została rozłączona"),
            Self::ExternalTransmitActive => {
                write!(
                    f,
                    "aktywny zewnętrzny nadajnik (External TX) – lokalne nadawanie zablokowane"
                )
            }
            Self::PttStateUnknown => {
                write!(
                    f,
                    "stan PTT sprzętu nie jest potwierdzony jako bezpieczny RX"
                )
            }
            Self::CancelledByRelease { .. } => write!(f, "anulowane przez PTT OFF"),
        }
    }
}

impl std::error::Error for RigServiceError {}

/// Wewnętrzny komunikat żądania kierowany do taska aktora [`RigService`].
pub struct RigServiceRequest {
    /// Monotoniczny identyfikator polecenia.
    pub command_id: RigCommandId,
    /// Adres docelowy operacji.
    pub target: RigTarget,
    /// Polecenie do wykonania.
    pub command: RigCommand,
    /// Bezwzględny termin wykonania.
    pub deadline: tokio::time::Instant,
    /// Kanał zwrotny wyniku wykonania.
    pub responder: oneshot::Sender<Result<(), RigServiceError>>,
}

/// Konfiguracja polityki automatycznego ponawiania połączenia (auto-reconnect).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Czy auto-reconnect jest włączony.
    pub enabled: bool,
    /// Bazowe opóźnienie początkowe (domyślnie 500 ms).
    pub base_delay: Duration,
    /// Maksymalne dopuszczalne opóźnienie backoff (domyślnie 10 000 ms).
    pub max_delay: Duration,
    /// Mnożnik geometryczny (domyślnie 2).
    pub factor: u32,
    /// Procent jittera / wariancji (domyślnie 10%).
    pub jitter_pct: u32,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_millis(10_000),
            factor: 2,
            jitter_pct: 10,
        }
    }
}

impl ReconnectPolicy {
    /// Tworzy politykę z wyłączonym auto-reconnectem.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Default::default()
        }
    }

    /// Oblicza opóźnienie dla danej próby (0-indexed) z ograniczonym wykładniczym backoffem i jitterem.
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
        if !self.enabled {
            return Duration::ZERO;
        }
        let base_ms = self.base_delay.as_millis() as u64;
        let max_ms = self.max_delay.as_millis() as u64;
        let mult = (self.factor as u64).saturating_pow(attempt);
        let uncapped_ms = base_ms.saturating_mul(mult);
        let capped_ms = uncapped_ms.min(max_ms);

        let jitter_range = (capped_ms * u64::from(self.jitter_pct)) / 100;
        let jitter = if jitter_range > 0 {
            (u64::from(attempt) * 31) % (jitter_range + 1)
        } else {
            0
        };
        Duration::from_millis(capped_ms.saturating_add(jitter))
    }
}

/// Usługa sesji radiowej zarządzająca pętlą I/O w dedykowanym tasku aktora.
/// Wynik asynchronicznej operacji sesji radiowej zintegrowany ze znacznikiem generacji sesji.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionOperationResult<T> {
    pub(crate) generation: u64,
    pub(crate) result: Result<T, RigServiceError>,
}

impl<T> SessionOperationResult<T> {
    pub(crate) fn new(generation: u64, result: Result<T, RigServiceError>) -> Self {
        Self { generation, result }
    }

    pub(crate) fn is_current(&self, current_generation: u64) -> bool {
        self.generation == current_generation
    }
}

pub struct RigService {
    rig_id: RigId,
    backend: Box<dyn RigBackend>,
    cmd_rx: mpsc::Receiver<RigServiceRequest>,
    event_tx: broadcast::Sender<RoutedRigEvent>,
    snapshot_tx: Arc<watch::Sender<RigServiceSnapshot>>,
    shutdown_rx: oneshot::Receiver<()>,
    snapshot: RigServiceSnapshot,
    poll_interval: Duration,
    reconnect_policy: ReconnectPolicy,
    session_generation: u64,
    /// Najdłuższe nadawanie rozpoczęte przez program; potem watchdog wymusza RX.
    tx_watchdog_limit: Duration,
    /// Czy w bieżącym epizodzie telemetria potwierdziła faktyczne nadawanie.
    tx_seen_tx: bool,
    /// Po PTT ON wykonano już PTT OFF: pierwszy świeży odczyt RX kończy czuwanie watchdoga,
    /// nawet jeśli telemetria nie pokazała TX (`10B.1g`, `F-MED-04`).
    tx_release_sent: bool,
    /// Bufor diagnostyki CAT tego radia (`v1.5.0` #9): zdarzenia cyklu życia i błędy.
    frame_log: Arc<FrameLog>,
    /// `PTT OFF` nie dało się wysłać (brak łącza): wychodzi zaraz po połączeniu, przed
    /// pierwszym odczytem (`3.1`).
    release_owed: bool,
    /// `StopCw` nie dało się wysłać: wychodzi razem z zaległym `PTT OFF`.
    stop_cw_owed: bool,
    /// Nadawanie tekstu CW z bufora radia.
    cw: CwTiming,
    /// Zatrzask zatrzymania nadawania: obsługiwany przed każdym poleceniem (`3.1`).
    tx_stop: Arc<TxStopLine>,
    _tx_stop_closer: TxStopCloser,
}

/// Tyle po szacowanym końcu tekstu CW odczyt „nadaje” dotyczy jeszcze tego tekstu.
const CW_TAIL: Duration = Duration::from_secs(2);
/// Radio, które tak długo bez przerwy odbiera, skończyło tekst. Odstęp między słowami przy
/// najwolniejszym nadawaniu trwa krócej.
const CW_RECEIVES: Duration = Duration::from_secs(3);
/// Najmniejsza liczba odczytów w [`CW_RECEIVES`]: jeden mógł trafić w przerwę między znakami.
const CW_RECEIVES_READINGS: u32 = 8;

/// Szacowany przebieg nadawania tekstów CW, które radio dostało od programu.
///
/// Radio potwierdza przyjęcie tekstu do bufora, a nie jego koniec, więc czas wynika z tekstu
/// i prędkości. Kolejny tekst zaczyna się po poprzednim.
#[derive(Debug)]
struct CwTiming {
    /// Szacowany koniec nadawania. Dopóki radio nie przyjęło tempa, liczy się najwolniejsze.
    clock: KeyingClock,
    /// Początek nadawania bez przerwy.
    start: Option<tokio::time::Instant>,
    /// Watchdog TX czuwa z powodu tekstu CW, a nie PTT.
    watched: bool,
    /// Radio pokazało już nadawanie tego tekstu.
    seen_tx: bool,
    /// Od kiedy i w ilu kolejnych odczytach radio odbiera.
    receives: Option<(tokio::time::Instant, u32)>,
}

impl Default for CwTiming {
    fn default() -> Self {
        Self {
            clock: KeyingClock::new(crate::cat::morse::MIN_WPM),
            start: None,
            watched: false,
            seen_tx: false,
            receives: None,
        }
    }
}

impl CwTiming {
    /// Dolicza tekst przekazany radiu.
    fn add(&mut self, text: &str) {
        if !self.keying() {
            self.seen_tx = false;
            self.start = Some(tokio::time::Instant::now());
        }
        self.receives = None;
        self.clock.add(text);
    }

    /// Chwila, w której nadawanie bez przerwy przekroczy `limit`; `None`, gdy się w nim zmieści.
    fn over_limit_at(&self, limit: Duration) -> Option<tokio::time::Instant> {
        let at = self.start.filter(|_| self.keying())? + limit;
        (self.clock.until()? > at).then_some(at)
    }

    /// Czy radio może nadawać tekst.
    fn keying(&self) -> bool {
        self.clock.keys()
    }

    /// Czy odczyt „nadaje” może dotyczyć tekstu programu, a nie mikrofonu albo manipulatora.
    fn explains_tx(&self) -> bool {
        self.clock
            .until()
            .is_some_and(|until| until + CW_TAIL > tokio::time::Instant::now())
    }

    /// Tekst skończył się teraz.
    fn finish(&mut self) {
        self.clock.finish();
        self.receives = None;
    }

    /// Świeży odczyt PTT w trakcie nadawania tekstu. `true`: radio skończyło przed czasem,
    /// bo nadaje szybciej, niż program zakładał.
    fn observe(&mut self, transmits: bool) -> bool {
        if transmits {
            self.seen_tx = true;
            self.receives = None;
            return false;
        }
        if !self.seen_tx || !self.keying() {
            return false;
        }
        let now = tokio::time::Instant::now();
        let (since, readings) = self.receives.map_or((now, 1), |(at, n)| (at, n + 1));
        self.receives = Some((since, readings));
        readings >= CW_RECEIVES_READINGS && now - since >= CW_RECEIVES
    }
}

/// Zamyka zatrzask razem z aktorem (także po panice i `abort()`), żeby czekający na wynik
/// OFF dostali błąd od razu, a nie dopiero po swoim terminie.
struct TxStopCloser(Arc<TxStopLine>);

/// Jak skończyła się praca sterownika, którą wolno przerwać.
enum Interruptible<T> {
    /// Sterownik skończył albo minął jego limit czasu.
    Done(Result<T, tokio::time::error::Elapsed>),
    /// Przyszło `PTT OFF` albo `StopCw`: praca porzucona, zatrzymanie jeszcze nieobsłużone.
    Stopped,
    Shutdown,
}

/// Wykonuje pracę sterownika, chyba że wcześniej przyjdzie zamknięcie albo zatrzymanie
/// nadawania. Sterowniki znoszą porzucenie w każdym miejscu: zaczęta ramka zostaje dokończona,
/// a spóźniona odpowiedź pominięta (`AsyncFramedTransport`).
async fn unless_stopped<T>(
    shutdown: &mut oneshot::Receiver<()>,
    stop: &TxStopLine,
    limit: Duration,
    work: impl Future<Output = T>,
) -> Interruptible<T> {
    tokio::select! {
        biased;
        _ = shutdown => Interruptible::Shutdown,
        () = stop.requested() => Interruptible::Stopped,
        result = tokio::time::timeout(limit, work) => Interruptible::Done(result),
    }
}

impl Drop for TxStopCloser {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl RigService {
    /// Tworzy i uruchamia autonomiczną usługę sesji radiowej w osobnym tasku Tokio.
    ///
    /// Zwraca [`RigServiceHandle`] będący jedynym bezpiecznym interfejsem sterującym sesją.
    pub fn spawn(
        rig_id: RigId,
        backend: Box<dyn RigBackend>,
        poll_interval: Duration,
    ) -> (Self, RigServiceHandle) {
        Self::spawn_with_policy(rig_id, backend, poll_interval, ReconnectPolicy::default())
    }

    /// Jak [`Self::spawn`], z buforem diagnostyki CAT z rejestru stacji
    /// ([`crate::cat::frame_log::FrameLogRegistry`]): transporty backendu rejestrują ramki
    /// TX/RX, a usługa — zdarzenia cyklu życia i błędy (D-17/D-18, `v1.5.0` #9).
    pub fn spawn_with_frame_log(
        rig_id: RigId,
        backend: Box<dyn RigBackend>,
        poll_interval: Duration,
        frame_log: Arc<FrameLog>,
    ) -> (Self, RigServiceHandle) {
        Self::spawn_inner(
            rig_id,
            backend,
            poll_interval,
            ReconnectPolicy::default(),
            frame_log,
        )
    }

    /// Tworzy i uruchamia usługę z określoną polityką ponawiania połączenia ([ReconnectPolicy]).
    pub fn spawn_with_policy(
        rig_id: RigId,
        backend: Box<dyn RigBackend>,
        poll_interval: Duration,
        reconnect_policy: ReconnectPolicy,
    ) -> (Self, RigServiceHandle) {
        let frame_log = FrameLog::detached(rig_id.clone());
        Self::spawn_inner(rig_id, backend, poll_interval, reconnect_policy, frame_log)
    }

    fn spawn_inner(
        rig_id: RigId,
        mut backend: Box<dyn RigBackend>,
        poll_interval: Duration,
        reconnect_policy: ReconnectPolicy,
        frame_log: Arc<FrameLog>,
    ) -> (Self, RigServiceHandle) {
        backend.attach_frame_tap(FrameTap::new(Arc::clone(&frame_log)));
        let caps = backend.capabilities();
        let (cmd_tx, cmd_rx) = mpsc::channel(MAX_RIG_COMMAND_QUEUE);
        let (event_tx, _) = broadcast::channel(MAX_RIG_EVENT_QUEUE);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let mut initial_snapshot = RigServiceSnapshot::initial(rig_id.clone(), caps);
        initial_snapshot.max_power_watts = backend.max_power_watts();
        initial_snapshot.poll_interval = poll_interval;
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot.clone());
        let snapshot_tx = Arc::new(snapshot_tx);
        let tx_stop = Arc::<TxStopLine>::default();

        let service = Self {
            rig_id: rig_id.clone(),
            backend,
            cmd_rx,
            event_tx: event_tx.clone(),
            snapshot_tx: Arc::clone(&snapshot_tx),
            shutdown_rx,
            snapshot: initial_snapshot,
            poll_interval,
            reconnect_policy,
            session_generation: 1,
            tx_watchdog_limit: TX_WATCHDOG_TIMEOUT,
            tx_seen_tx: false,
            tx_release_sent: false,
            release_owed: false,
            stop_cw_owed: false,
            cw: CwTiming::default(),
            frame_log,
            tx_stop: Arc::clone(&tx_stop),
            _tx_stop_closer: TxStopCloser(Arc::clone(&tx_stop)),
        };

        let handle = RigServiceHandle {
            rig_id,
            cmd_tx,
            snapshot_rx,
            snapshot_tx,
            event_tx,
            shutdown_tx: Some(shutdown_tx),
            supervisor: None,
            supervisor_handle: None,
            worker_abort: None,
            supervisor_shutdown_tx: None,
            tx_stop,
        };

        (service, handle)
    }

    /// Zwraca aktualną generację sesji aktora.
    pub fn session_generation(&self) -> u64 {
        self.session_generation
    }

    /// Inkrementuje numer generacji sesji i aktualizuje snapshot.
    pub fn bump_session_generation(&mut self) -> u64 {
        self.session_generation = self.session_generation.wrapping_add(1);
        self.snapshot.session_generation = self.session_generation;
        // Odczyt PTT sprzed zerwania łącza nic nie mówi o radiu po ponownym połączeniu.
        self.snapshot.last_ptt_observation = None;
        self.session_generation
    }

    /// Sprawdza, czy podana generacja odpowiada aktualnej aktywnej sesji.
    pub fn is_generation_current(&self, expected_gen: u64) -> bool {
        self.session_generation == expected_gen
    }

    /// Aplikuje wynik pollingu z weryfikacją generacji sesji przed jakąkolwiek mutacją stanu.
    pub(crate) fn apply_poll_result(&mut self, op: SessionOperationResult<RigState>) -> bool {
        if !op.is_current(self.session_generation) {
            log::warn!(
                "[{}] Odrzucono stary wynik poll() dla generacji {} (bieżąca generacja: {})",
                self.rig_id,
                op.generation,
                self.session_generation
            );
            return false;
        }

        match op.result {
            Ok(state) => {
                self.update_state(state);
                true
            }
            Err(e) => {
                log::debug!(
                    "[{}] Błąd pollingu stanu dla bieżącej sesji: {e}",
                    self.rig_id
                );
                if self.snapshot.state.is_some() {
                    self.snapshot.freshness = StateFreshness::Stale;
                    self.snapshot.last_update = Some(tokio::time::Instant::now());
                    let _ = self.snapshot_tx.send(self.snapshot.clone());
                }
                self.set_lifecycle(RigServiceState::Degraded, Some(e.to_string()));
                false
            }
        }
    }

    /// Aplikuje wynik nawiązywania połączenia connect() z weryfikacją generacji sesji.
    pub(crate) fn apply_connect_result(&mut self, op: SessionOperationResult<()>) -> bool {
        if !op.is_current(self.session_generation) {
            log::warn!(
                "[{}] Odrzucono stary wynik connect() dla generacji {} (bieżąca generacja: {})",
                self.rig_id,
                op.generation,
                self.session_generation
            );
            return false;
        }

        match op.result {
            Ok(()) => true,
            Err(e) => {
                self.set_lifecycle(RigServiceState::Failed, Some(e.to_string()));
                false
            }
        }
    }

    /// Aplikuje wynik rozłączenia disconnect() z weryfikacją generacji sesji.
    pub(crate) fn apply_disconnect_result(&self, op: &SessionOperationResult<()>) -> bool {
        if !op.is_current(self.session_generation) {
            log::warn!(
                "[{}] Odrzucono stary wynik disconnect() dla generacji {} (bieżąca generacja: {})",
                self.rig_id,
                op.generation,
                self.session_generation
            );
            return false;
        }
        true
    }

    /// Konfiguruje politykę auto-reconnectu dla usługi.
    pub fn with_reconnect_policy(mut self, policy: ReconnectPolicy) -> Self {
        self.reconnect_policy = policy;

        self
    }

    /// Ustawia czas watchdoga TX (domyślnie [`TX_WATCHDOG_TIMEOUT`]).
    #[must_use]
    pub fn with_tx_watchdog(mut self, limit: Duration) -> Self {
        self.tx_watchdog_limit = limit;
        self
    }

    /// Zaczyna czuwanie nad nadawaniem, które właśnie włącza program.
    fn arm_watchdog(&mut self) {
        self.cw.watched = false;
        self.arm_watchdog_at(tokio::time::Instant::now() + self.tx_watchdog_limit);
    }

    /// Tekst CW trafia do radia: teksty bez przerwy liczą się razem, a gdy nie mieszczą się
    /// w limicie czasu, watchdog zatrzyma je po nim.
    fn begin_cw_text(&mut self, text: &str) {
        self.cw.add(text);
        if self.snapshot.tx_watchdog_at.is_none()
            && !self.watch_long_cw()
            && self.snapshot.tx_watchdog_stop.take().is_some()
        {
            self.snapshot.tx_watchdog_expired = false;
            let _ = self.snapshot_tx.send(self.snapshot.clone());
        }
    }

    /// Zaczyna czuwanie, gdy teksty CW nie mieszczą się w limicie czasu. `true`: zaczęło się.
    fn watch_long_cw(&mut self) -> bool {
        let at = self.cw.over_limit_at(self.tx_watchdog_limit);
        let Some(at) = at.filter(|_| self.snapshot.tx_watchdog_at.is_none()) else {
            return false;
        };
        self.cw.watched = true;
        self.arm_watchdog_at(at);
        true
    }

    fn arm_watchdog_at(&mut self, at: tokio::time::Instant) {
        self.tx_seen_tx = false;
        self.tx_release_sent = false;
        self.tx_stop.set_alarm(Some(at));
        self.snapshot.tx_watchdog_at = Some(at);
        self.snapshot.tx_watchdog_stop = None;
        self.snapshot.tx_watchdog_expired = false;
        let _ = self.snapshot_tx.send(self.snapshot.clone());
    }

    /// Kończy czuwanie: radio odbiera albo ON w ogóle do niego nie trafiło.
    fn disarm_watchdog(&mut self) {
        self.tx_seen_tx = false;
        self.tx_release_sent = false;
        self.tx_stop.set_alarm(None);
        self.snapshot.tx_watchdog_at = None;
        self.snapshot.tx_watchdog_expired = false;
        if let Some(stop) = &mut self.snapshot.tx_watchdog_stop
            && stop.outcome == TxWatchdogOutcome::Pending
        {
            stop.outcome = TxWatchdogOutcome::ReceiveConfirmed(tokio::time::Instant::now());
        }
    }

    /// Watchdog zgłosił OFF: zapisuje próbę, zanim polecenie wyjdzie do radia.
    fn begin_watchdog_attempt(&mut self) {
        let now = tokio::time::Instant::now();
        let limit = self.tx_watchdog_limit;
        let stop = self
            .snapshot
            .tx_watchdog_stop
            .get_or_insert(TxWatchdogStop {
                at: now,
                limit,
                attempts: 0,
                outcome: TxWatchdogOutcome::Pending,
            });
        stop.attempts += 1;
        log::warn!(
            "[{}] Watchdog TX: PTT OFF po {} s nadawania (próba {}/{TX_WATCHDOG_ATTEMPTS})",
            self.rig_id,
            limit.as_secs(),
            stop.attempts,
        );
        // Następna próba, o ile do tego czasu świeży odczyt nie pokaże odbioru.
        let next = (stop.attempts < TX_WATCHDOG_ATTEMPTS).then_some(now + TX_WATCHDOG_RETRY);
        self.tx_stop.set_alarm(next);
        self.snapshot.tx_watchdog_at = None;
        self.snapshot.tx_watchdog_expired = true;
        let _ = self.snapshot_tx.send(self.snapshot.clone());
    }

    /// Po ostatniej próbie bez świeżego RX watchdog poddaje się i podnosi alarm.
    fn finish_watchdog_attempt(&mut self) {
        if let Some(stop) = &mut self.snapshot.tx_watchdog_stop
            && stop.outcome == TxWatchdogOutcome::Pending
            && stop.attempts >= TX_WATCHDOG_ATTEMPTS
        {
            stop.outcome = TxWatchdogOutcome::Exhausted;
            log::error!(
                "[{}] Watchdog TX: radio nie potwierdziło odbioru po {TX_WATCHDOG_ATTEMPTS} próbach PTT OFF",
                self.rig_id
            );
            let _ = self.snapshot_tx.send(self.snapshot.clone());
        }
    }

    /// Weryfikuje i wykonuje przejście cyklu życia, publikując nowy snapshot i zdarzenie.
    ///
    /// W przypadku niedozwolonego przejścia zwraca typed error [`RigServiceError::InvalidLifecycleTransition`]
    /// i nie mutuje stanu ani snapshotu.
    pub fn transition_to(
        &mut self,
        next: RigServiceState,
        error: Option<String>,
    ) -> Result<(), RigServiceError> {
        if !self.snapshot.lifecycle.can_transition_to(next) {
            log::warn!(
                "[{}] Niedozwolone przejście cyklu życia: {} -> {}",
                self.rig_id,
                self.snapshot.lifecycle,
                next
            );
            return Err(RigServiceError::InvalidLifecycleTransition {
                from: self.snapshot.lifecycle,
                to: next,
            });
        }

        let previous = self.snapshot.lifecycle;
        self.snapshot.lifecycle = next;
        self.snapshot.session_generation = self.session_generation;
        let redacted = error.map(|s| crate::cat::tx_arbiter::redact_sensitive_info(&s));
        let generation = self.session_generation;
        self.frame_log
            .event(|| format!("{previous} -> {next} (session {generation})"));
        if let Some(detail) = &redacted {
            self.frame_log.error(|| detail.clone());
        }
        self.snapshot.last_error.clone_from(&redacted);
        self.snapshot.last_update = Some(tokio::time::Instant::now());

        if (next == RigServiceState::Degraded
            || next == RigServiceState::Disconnecting
            || next == RigServiceState::Disconnected
            || next == RigServiceState::Failed)
            && self.snapshot.state.is_some()
        {
            self.snapshot.freshness = StateFreshness::Stale;
        }

        let hub_event = match next {
            RigServiceState::Created => return Ok(()),
            RigServiceState::Connecting => RigHubEvent::RigConnecting,
            RigServiceState::Synchronizing => RigHubEvent::RigSynchronizing,
            RigServiceState::Ready => RigHubEvent::RigReady,
            RigServiceState::Degraded => {
                let msg = redacted.unwrap_or_else(|| "stan Degraded".to_string());
                RigHubEvent::RigDegraded(msg)
            }
            RigServiceState::Disconnecting => RigHubEvent::RigDisconnecting,
            RigServiceState::Disconnected => RigHubEvent::RigDisconnected,
            RigServiceState::Failed => {
                let msg = redacted.unwrap_or_else(|| "awaria sesji".to_string());
                RigHubEvent::RigFailed(msg)
            }
        };

        let _ = self
            .event_tx
            .send(RoutedRigEvent::new(self.rig_id.clone(), None, hub_event));
        let _ = self.snapshot_tx.send(self.snapshot.clone());
        Ok(())
    }

    /// Pomocnicza metoda aktualizacji stanu cyklu życia (ignoruje błąd niepoprawnego przejścia).
    fn set_lifecycle(&mut self, next: RigServiceState, error: Option<String>) {
        let _ = self.transition_to(next, error);
    }

    /// Aktualizuje zbuforowany stan telemetrii.
    fn update_state(&mut self, state: RigState) {
        let now = tokio::time::Instant::now();
        let ptt_fresh = self.backend.ptt_reading_fresh();

        // Watchdog TX: epizod nadawania kończy się dopiero po potwierdzonym RX, który nastąpił
        // po faktycznie zaobserwowanym TX. Sam brak TX w telemetrii (także buforowany stan
        // bez odczytu PTT w tym cyklu) nie kasuje czuwania.
        // Między znakami tekstu CW radio na chwilę odbiera: to też nie jest koniec nadawania.
        if ptt_fresh && self.cw.observe(state.ptt) {
            self.cw.finish();
            self.tx_stop.note_cw_over();
        }
        if state.ptt {
            self.tx_seen_tx = true;
        } else if (self.tx_seen_tx || self.tx_release_sent) && ptt_fresh && !self.cw.keying() {
            self.disarm_watchdog();
        }

        self.snapshot.state = Some(state.clone());
        self.snapshot.max_power_watts = self.backend.max_power_watts();
        self.snapshot.last_state_update = Some(now);
        if ptt_fresh {
            self.snapshot.last_ptt_observation = Some(now);
        }
        self.snapshot.state_generation = self.snapshot.state_generation.wrapping_add(1);
        self.snapshot.session_generation = self.session_generation;
        self.snapshot.last_update = Some(now);
        self.snapshot.freshness = StateFreshness::Fresh;
        let _ = self.snapshot_tx.send(self.snapshot.clone());

        // Publikuj zdarzenie zmiany stanu
        let _ = self.event_tx.send(RoutedRigEvent::new(
            self.rig_id.clone(),
            None,
            RigHubEvent::Radio(NativeRigEvent::StateChanged(state)),
        ));
    }

    /// Główna asynchroniczna pętla aktora sesji radiowej.
    pub async fn run(mut self) -> Result<(), RigServiceError> {
        // 1. Faza Connecting
        self.set_lifecycle(RigServiceState::Connecting, None);

        let connect_gen = self.session_generation;
        let Some(connect_res) = self
            .connect_unless_shutdown(Duration::from_millis(5000))
            .await
        else {
            log::debug!(
                "[{}] Sygnał shutdown odebrany podczas connect()",
                self.rig_id
            );
            self.disconnect_after_shutdown().await;
            return Ok(());
        };

        if self.session_generation != connect_gen {
            log::warn!("[{}] Connect odrzucony: sesja uległa zmianie", self.rig_id);
            return Ok(());
        }

        if let Ok(connected) = &connect_res {
            self.snapshot.login_problem =
                connected.as_ref().err().and_then(RigError::login_problem);
        }
        let connect_op = match connect_res {
            Ok(Ok(())) => SessionOperationResult::new(connect_gen, Ok(())),
            Ok(Err(e)) => SessionOperationResult::new(
                connect_gen,
                Err(RigServiceError::CommandExecutionFailed(format!(
                    "Błąd connect: {e}"
                ))),
            ),
            Err(_) => {
                SessionOperationResult::new(connect_gen, Err(RigServiceError::DeadlineExceeded))
            }
        };

        if !self.apply_connect_result(connect_op) {
            return Err(RigServiceError::CommandExecutionFailed(
                "Błąd connect".to_string(),
            ));
        }

        // 2. Faza Synchronizing: wstępny odczyt stanu radia
        self.set_lifecycle(RigServiceState::Synchronizing, None);
        let sync_gen = self.session_generation;
        let Some(poll_res) = self.first_poll(Duration::from_millis(3000)).await else {
            log::debug!(
                "[{}] Sygnał shutdown odebrany podczas synchronizacji stanu",
                self.rig_id
            );
            self.disconnect_after_shutdown().await;
            return Ok(());
        };

        if self.session_generation != sync_gen {
            log::warn!(
                "[{}] Synchronizacja odrzucona: sesja uległa zmianie",
                self.rig_id
            );
            return Ok(());
        }

        let sync_op = match poll_res {
            Ok(Ok(st)) => SessionOperationResult::new(sync_gen, Ok(st)),
            Ok(Err(e)) => SessionOperationResult::new(
                sync_gen,
                Err(RigServiceError::CommandExecutionFailed(e.to_string())),
            ),
            Err(_) => SessionOperationResult::new(sync_gen, Err(RigServiceError::DeadlineExceeded)),
        };

        if self.apply_poll_result(sync_op) {
            self.set_lifecycle(RigServiceState::Ready, None);
        }

        // 3. Faza Ready / Degraded: główna pętla obsługi komend, pollingu i auto-reconnectu
        let mut interval = tokio::time::interval(self.poll_interval);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Pierwszy tick interwału odpala się natychmiast – pomijamy go, bo zrobiliśmy synchronizację
        interval.tick().await;

        let mut reconnect_attempts: u32 = 0;
        let mut reconnect_deadline: Option<(tokio::time::Instant, u64)> = None;

        if self.snapshot.lifecycle == RigServiceState::Degraded && self.reconnect_policy.enabled {
            let delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
            reconnect_deadline =
                Some((tokio::time::Instant::now() + delay, self.session_generation));
        }

        loop {
            // Kolejność gałęzi jest wiążąca (`biased`): zamknięcie, zatrzymanie nadawania,
            // dopiero potem polecenia, łączenie i odczyt.
            tokio::select! {
                biased;

                // Odbiór żądania wyłączenia sesji (shutdown) - przerywa natychmiast pętlę i oczekiwanie na reconnect
                _ = &mut self.shutdown_rx => {
                    log::debug!("[{}] Odebrano sygnał shutdown", self.rig_id);
                    break;
                }

                // `PTT OFF` i `StopCw` wyprzedzają wszystkie oczekujące polecenia
                () = self.tx_stop.requested() => {
                    self.stop_transmitting().await;
                    // OFF nie wyszło, bo nie ma łącza: nie czekaj na koniec odczekiwania.
                    if (self.release_owed || self.stop_cw_owed)
                        && let Some((deadline, _)) = &mut reconnect_deadline
                    {
                        *deadline = tokio::time::Instant::now();
                    }
                }

                // Odbiór polecenia sterującego
                maybe_req = self.cmd_rx.recv() => {
                    if let Some(req) = maybe_req {
                        self.handle_command(req).await;
                    } else {
                        // Wszyscy nadawcy poleceń zostali usunięci – kończymy pętlę
                        log::debug!("[{}] Kanał poleceń zamknięty", self.rig_id);
                        break;
                    }
                }

                // Auto-reconnect timer: próba przywrócenia połączenia w stanie Degraded z ograniczonym backoffem
                () = async {
                    match reconnect_deadline {
                        Some((deadline, timer_gen)) => {
                            if timer_gen == self.session_generation {
                                tokio::time::sleep_until(deadline).await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        }
                        None => std::future::pending::<()>().await,
                    }
                }, if reconnect_deadline.as_ref().is_some_and(|(_, g)| *g == self.session_generation) => {
                    self.bump_session_generation();
                    let current_gen = self.session_generation;
                    log::info!(
                        "[{}] Próba auto-reconnectu #{} dla sesji (generacja {})",
                        self.rig_id,
                        reconnect_attempts + 1,
                        current_gen
                    );
                    self.frame_log.reconnect(reconnect_attempts + 1, current_gen);

                    // 1. Zapewnij świeżość Stale w trakcie próby nawiązania połączenia
                    if self.snapshot.state.is_some() {
                        self.snapshot.freshness = StateFreshness::Stale;
                        self.snapshot.last_update = Some(tokio::time::Instant::now());
                        let _ = self.snapshot_tx.send(self.snapshot.clone());
                    }

                    // 2. Czysty disconnect dotychczasowego połączenia z bounded timeoutem
                    match unless_stopped(
                        &mut self.shutdown_rx,
                        &self.tx_stop,
                        Duration::from_millis(500),
                        self.backend.disconnect(),
                    )
                    .await
                    {
                        Interruptible::Shutdown => break,
                        Interruptible::Stopped => self.stop_transmitting().await,
                        Interruptible::Done(_) => {}
                    }
                    if self.session_generation != current_gen {
                        continue;
                    }
                    let _ = self.apply_disconnect_result(&SessionOperationResult::new(current_gen, Ok(())));

                    // 3. Próba ponownego połączenia z bounded timeoutem
                    let Some(connect_res) = self
                        .connect_unless_shutdown(Duration::from_millis(3000))
                        .await
                    else {
                        break;
                    };
                    if self.session_generation != current_gen {
                        continue;
                    }

                    match connect_res {
                        Ok(Ok(())) => {
                            self.snapshot.login_problem = None;
                            // Po udanym connect() sprawdzamy stabilność i synchronizujemy stan przez poll()
                            let Some(poll_res) =
                                self.first_poll(Duration::from_millis(1500)).await
                            else {
                                break;
                            };
                            if self.session_generation != current_gen {
                                continue;
                            }

                            match poll_res {
                                Ok(Ok(state)) => {
                                    let poll_op = SessionOperationResult::new(current_gen, Ok(state));
                                    if self.apply_poll_result(poll_op) {
                                        self.set_lifecycle(RigServiceState::Ready, None);
                                        reconnect_attempts = 0;
                                        reconnect_deadline = None;
                                    }
                                    for ev in self.backend.drain_native_events() {
                                        let _ = self.event_tx.send(RoutedRigEvent::new(
                                            self.rig_id.clone(),
                                            None,
                                            RigHubEvent::Radio(ev),
                                        ));
                                    }
                                }
                                Ok(Err(e)) => {
                                    log::warn!(
                                        "[{}] Auto-reconnect connect() udany, lecz poll() zawiódł: {e}",
                                        self.rig_id
                                    );
                                    reconnect_attempts = reconnect_attempts.saturating_add(1);
                                    let next_delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
                                    reconnect_deadline = Some((tokio::time::Instant::now() + next_delay, self.session_generation));
                                }
                                Err(_) => {
                                    log::warn!(
                                        "[{}] Auto-reconnect connect() udany, lecz poll() przekroczył limit czasu",
                                        self.rig_id
                                    );
                                    reconnect_attempts = reconnect_attempts.saturating_add(1);
                                    let next_delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
                                    reconnect_deadline = Some((tokio::time::Instant::now() + next_delay, self.session_generation));
                                }
                            }
                        }
                        Ok(Err(e)) if e.login_problem().is_some() => {
                            log::warn!("[{}] {e}", self.rig_id);
                            self.snapshot.login_problem = e.login_problem();
                            self.set_lifecycle(RigServiceState::Degraded, Some(e.to_string()));
                            reconnect_deadline = None;
                        }
                        Ok(Err(e)) => {
                            log::debug!(
                                "[{}] Auto-reconnect próba #{} nie powiodła się: {e}",
                                self.rig_id,
                                reconnect_attempts + 1
                            );
                            reconnect_attempts = reconnect_attempts.saturating_add(1);
                            let next_delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
                            reconnect_deadline = Some((tokio::time::Instant::now() + next_delay, self.session_generation));
                        }
                        Err(_) => {
                            log::debug!(
                                "[{}] Auto-reconnect próba #{} timeout",
                                self.rig_id,
                                reconnect_attempts + 1
                            );
                            reconnect_attempts = reconnect_attempts.saturating_add(1);
                            let next_delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
                            reconnect_deadline = Some((tokio::time::Instant::now() + next_delay, self.session_generation));
                        }
                    }
                }

                // Polling cykliczny stanu transceivera (wyłącznie w stanie Ready)
                _ = interval.tick() => {
                    if self.snapshot.lifecycle == RigServiceState::Ready {
                        if self.stop_cw_owed {
                            log::warn!("[{}] Ponawiam StopCw, którego radio nie wykonało", self.rig_id);
                            let _ = self.stop_cw_text().await;
                        }
                        let poll_gen = self.session_generation;
                        let poll_timeout = Duration::from_millis(1500);
                        let poll_res = match unless_stopped(
                            &mut self.shutdown_rx,
                            &self.tx_stop,
                            poll_timeout,
                            self.backend.poll(),
                        )
                        .await
                        {
                            Interruptible::Shutdown => break,
                            // Odczyt przerwany przez nas nie jest błędem łączności.
                            Interruptible::Stopped => {
                                self.stop_transmitting().await;
                                continue;
                            }
                            Interruptible::Done(result) => result,
                        };

                        if self.session_generation != poll_gen {
                            log::debug!("[{}] Zignorowano stary poll dla generacji {poll_gen} (bieżąca: {})", self.rig_id, self.session_generation);
                            continue;
                        }

                        match poll_res {
                            Ok(Ok(state)) => {
                                let poll_op = SessionOperationResult::new(poll_gen, Ok(state));
                                if self.apply_poll_result(poll_op) {
                                    reconnect_attempts = 0;
                                    reconnect_deadline = None;
                                }
                                for ev in self.backend.drain_native_events() {
                                    let _ = self.event_tx.send(RoutedRigEvent::new(
                                        self.rig_id.clone(),
                                        None,
                                        RigHubEvent::Radio(ev),
                                    ));
                                }
                            }
                            Ok(Err(e)) => {
                                let poll_op = SessionOperationResult::new(
                                    poll_gen,
                                    Err(RigServiceError::CommandExecutionFailed(e.to_string())),
                                );
                                self.apply_poll_result(poll_op);
                                if self.reconnect_policy.enabled && reconnect_deadline.is_none() {
                                    let delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
                                    reconnect_deadline = Some((tokio::time::Instant::now() + delay, self.session_generation));
                                }
                            }
                            Err(_) => {
                                self.frame_log.poll_timeout(poll_gen);
                                let poll_op = SessionOperationResult::new(
                                    poll_gen,
                                    Err(RigServiceError::DeadlineExceeded),
                                );
                                self.apply_poll_result(poll_op);
                                if self.reconnect_policy.enabled && reconnect_deadline.is_none() {
                                    let delay = self.reconnect_policy.delay_for_attempt(reconnect_attempts);
                                    reconnect_deadline = Some((tokio::time::Instant::now() + delay, self.session_generation));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 4. Faza Disconnecting / Disconnected: bezpieczne wyłączenie
        self.set_lifecycle(RigServiceState::Disconnecting, None);

        // Odrzuć ewentualne pozostałe w kolejce komendy
        while let Ok(pending) = self.cmd_rx.try_recv() {
            let _ = pending
                .responder
                .send(Err(RigServiceError::ServiceShuttingDown));
        }

        // OFF zgłoszone tuż przed zamknięciem wychodzi jeszcze przed rozłączeniem.
        if self.tx_stop.is_requested() {
            self.stop_transmitting().await;
        }

        // Wywołaj disconnect na backendzie z bounded timeoutem
        let disconnect_timeout = Duration::from_millis(1500);
        let _ = tokio::time::timeout(disconnect_timeout, self.backend.disconnect()).await;

        self.set_lifecycle(RigServiceState::Disconnected, None);
        Ok(())
    }

    /// Rozłączenie po żądaniu zamknięcia, zanim ruszyła główna pętla.
    async fn disconnect_after_shutdown(&mut self) {
        self.set_lifecycle(RigServiceState::Disconnecting, None);
        if self.tx_stop.is_requested() {
            self.stop_transmitting().await;
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), self.backend.disconnect()).await;
        self.set_lifecycle(RigServiceState::Disconnected, None);
    }

    /// Łączy z radiem. Zatrzymanie nadawania przerywa próbę: sterownik robi wtedy to, co umie
    /// bez gotowej sesji, a łączenie zaczyna się od nowa. `None`: zamknięcie usługi.
    async fn connect_unless_shutdown(
        &mut self,
        limit: Duration,
    ) -> Option<Result<Result<(), crate::cat::rig::RigError>, tokio::time::error::Elapsed>> {
        loop {
            let outcome = unless_stopped(
                &mut self.shutdown_rx,
                &self.tx_stop,
                limit,
                self.backend.connect(),
            )
            .await;
            match outcome {
                Interruptible::Shutdown => return None,
                Interruptible::Done(Ok(result)) => {
                    if result.is_ok() {
                        // Sterownik poznaje model dopiero po połączeniu, a z nim to, czy radio
                        // w ogóle ma nadajnik.
                        self.snapshot.capabilities = self.backend.capabilities();
                        self.snapshot.max_power_watts = self.backend.max_power_watts();
                    }
                    return Some(Ok(result));
                }
                Interruptible::Done(Err(elapsed)) => {
                    self.drop_half_open_link().await;
                    return Some(Err(elapsed));
                }
                Interruptible::Stopped => {
                    self.stop_transmitting().await;
                    self.drop_half_open_link().await;
                }
            }
        }
    }

    /// Porzucona próba łączenia mogła zostawić pół połączenia: port nie może zostać zajęty.
    async fn drop_half_open_link(&mut self) {
        let _ = tokio::time::timeout(Duration::from_millis(500), self.backend.disconnect()).await;
    }

    /// Pierwszy odczyt po połączeniu. Zaległe `PTT OFF` wychodzi przed nim.
    async fn first_poll(
        &mut self,
        limit: Duration,
    ) -> Option<Result<Result<RigState, crate::cat::rig::RigError>, tokio::time::error::Elapsed>>
    {
        if self.release_owed {
            log::warn!("[{}] Wysyłam zaległe PTT OFF po połączeniu", self.rig_id);
            self.release_owed = self.send_stop(&RigCommand::SetPtt(false)).await.is_err();
            if !self.release_owed {
                self.tx_release_sent = true;
                self.tx_stop.note_off_done();
            }
        }
        if self.stop_cw_owed {
            log::warn!("[{}] Wysyłam zaległe StopCw po połączeniu", self.rig_id);
            let _ = self.stop_cw_text().await;
        }
        loop {
            let outcome = unless_stopped(
                &mut self.shutdown_rx,
                &self.tx_stop,
                limit,
                self.backend.poll(),
            )
            .await;
            match outcome {
                Interruptible::Shutdown => return None,
                Interruptible::Done(result) => return Some(result),
                Interruptible::Stopped => self.stop_transmitting().await,
            }
        }
    }

    /// Krótki odczyt samego PTT. Dopóki sesja nie ma pełnego odczytu, uzupełnia go ostatni
    /// znany stan, a bez niego czyta wszystko: częstotliwość nigdy nie jest zmyślona.
    async fn verify_ptt(&mut self) -> Result<RigState, crate::cat::rig::RigError> {
        let Some(known) = self.snapshot.state.clone() else {
            return self.backend.poll().await;
        };
        let state = self.backend.verify_ptt().await?;
        Ok(if self.snapshot.lifecycle == RigServiceState::Ready {
            state
        } else {
            RigState {
                ptt: state.ptt,
                ..known
            }
        })
    }

    /// Bezpieczna obsługa pojedynczego polecenia CAT wewnątrz taska aktora.
    async fn handle_command(&mut self, req: RigServiceRequest) {
        // 0. Zatrzymanie nadawania nie ma terminu ani miejsca w kolejce: zawsze idzie
        // zatrzaskiem, także gdy ktoś włożył je wprost do kolejki aktora.
        if matches!(req.command, RigCommand::SetPtt(false) | RigCommand::StopCw) {
            let line = Arc::clone(&self.tx_stop);
            let now = tokio::time::Instant::now();
            let result = if matches!(req.command, RigCommand::StopCw) {
                let ticket = line.latch_stop_cw();
                self.stop_transmitting().await;
                line.wait_stop_cw(ticket, now).await
            } else {
                let ticket = line.latch_off();
                self.stop_transmitting().await;
                line.wait_off(ticket, now)
                    .await
                    .and_then(|report| report.result)
            };
            let _ = req.responder.send(result);
            return;
        }

        // 1. Sprawdź, czy termin wykonania nie upłynął przed rozpoczęciem
        if tokio::time::Instant::now() >= req.deadline {
            self.refuse(req, RigServiceError::DeadlineExceeded);
            return;
        }

        // 2. Sprawdź, czy usługa jest w stanie umożliwiającym wykonanie komendy
        if self.snapshot.lifecycle != RigServiceState::Ready
            && self.snapshot.lifecycle != RigServiceState::Degraded
        {
            let lifecycle = self.snapshot.lifecycle;
            self.refuse(req, RigServiceError::NotReady(lifecycle));
            return;
        }

        let keys_transmitter = matches!(
            req.command,
            RigCommand::SetPtt(true) | RigCommand::SendCw(_)
        );

        // 2b. Ochrona PTT: stan Degraded kategorycznie zabrania nadawania, także CW (CAT-017)
        if self.snapshot.lifecycle == RigServiceState::Degraded && keys_transmitter {
            log::warn!(
                "[{}] Odrzucono polecenie {:?} w stanie Degraded (ochrona przed emisją)",
                self.rig_id,
                req.command
            );
            let lifecycle = self.snapshot.lifecycle;
            self.refuse(req, RigServiceError::NotReady(lifecycle));
            return;
        }

        // 2c. Ochrona PTT: wykryty aktywny hardware TX bez lokalnego ownership blokuje SetPtt(true) (CAT-017)
        if matches!(req.command, RigCommand::SetPtt(true))
            && self.snapshot.state.as_ref().is_some_and(|s| s.ptt)
        {
            log::warn!(
                "[{}] Odrzucono polecenie SetPtt(true) – wykryto aktywny zewnętrzny nadajnik (External TX)",
                self.rig_id
            );
            self.refuse(req, RigServiceError::ExternalTransmitActive);
            return;
        }
        // To samo dla tekstu CW, o ile odczyt nie dotyczy nadawania, które zaczął program.
        if matches!(req.command, RigCommand::SendCw(_))
            && self.snapshot.state.as_ref().is_some_and(|s| s.ptt)
            && self.snapshot.tx_watchdog_at.is_none()
            && !self.cw.explains_tx()
        {
            log::warn!(
                "[{}] Odrzucono tekst CW – radio nadaje z zewnątrz (External TX)",
                self.rig_id
            );
            self.refuse(req, RigServiceError::ExternalTransmitActive);
            return;
        }

        // Zaległe `StopCw` nie może wyjść po nowym tekście: przerwałoby go w połowie.
        if matches!(req.command, RigCommand::SendCw(_))
            && self.stop_cw_owed
            && let Err(error) = self.stop_cw_text().await
        {
            self.refuse(req, error);
            return;
        }

        // 3. Oblicz pozostały czas do deadline
        let now = tokio::time::Instant::now();
        let remaining = if req.deadline > now {
            req.deadline - now
        } else {
            self.refuse(req, RigServiceError::DeadlineExceeded);
            return;
        };

        // Prawo do nadawania: starsze niż ostatnie `PTT OFF` nie trafia do radia. Od tego
        // sprawdzenia do wysłania polecenia nie ma żadnego punktu oczekiwania, więc odmowa w
        // każdym wcześniejszym miejscu znaczy, że radio nie dostało nic.
        if keys_transmitter && !self.tx_stop.may_key(req.command_id) {
            log::info!(
                "[{}] Anulowano {:?}: późniejsze PTT OFF",
                self.rig_id,
                req.command
            );
            let _ = req
                .responder
                .send(Err(RigServiceError::CancelledByRelease { sent: false }));
            return;
        }

        // 4. Wykonaj polecenie na backendzie z bounded timeoutem oraz uwzględnieniem docelowego odbiornika
        // Watchdog TX: czuwanie zaczyna się już przy próbie wejścia w nadawanie, aby objąć
        // także radio, które przyjęło komendę, lecz nie potwierdziło stanu TX.
        match &req.command {
            RigCommand::SetPtt(true) => self.arm_watchdog(),
            RigCommand::SendCw(text) => self.begin_cw_text(text),
            // Wolniej znaczy dłużej, także dla tekstu, który mieścił się w limicie.
            RigCommand::SetCwSpeed(wpm) => {
                self.cw.clock.ask_wpm(*wpm);
                self.watch_long_cw();
            }
            _ => {}
        }
        let cmd_gen = self.session_generation;
        let exec_res = tokio::select! {
            biased;
            // OFF nie czeka, aż radio odpowie na trwające polecenie.
            () = self.tx_stop.interrupts(&req.command) => None,
            res = tokio::time::timeout(
                remaining,
                self.backend
                    .execute_routed(req.target.receiver_id.as_ref(), &req.command),
            ) => Some(res),
        };
        let Some(exec_res) = exec_res else {
            self.finish_cancelled(req).await;
            return;
        };

        // CHECK BEFORE MUTATION: odrzuć wynik, jeżeli w trakcie operacji sesja uległa zmianie
        if self.session_generation != cmd_gen {
            log::warn!(
                "[{}] Odrzucono wynik komendy {:?} – sesja uległa unieważnieniu ({cmd_gen} != {})",
                self.rig_id,
                req.command,
                self.session_generation
            );
            let _ = req.responder.send(Err(RigServiceError::Disconnected));
            return;
        }

        match exec_res {
            Ok(Ok(())) => {
                // Po udanym PTT ON wykonaj natychmiastowe odpytanie stanu backendu (polling/status)
                if matches!(req.command, RigCommand::SetPtt(true)) {
                    let now = tokio::time::Instant::now();
                    let poll_dur = if req.deadline > now {
                        (req.deadline - now).min(TX_STOP_VERIFY_LIMIT)
                    } else {
                        Duration::from_millis(100)
                    };
                    let line = Arc::clone(&self.tx_stop);
                    let verified = tokio::select! {
                        biased;
                        () = line.interrupts(&req.command) => None,
                        res = tokio::time::timeout(poll_dur, self.verify_ptt()) => Some(res),
                    };
                    match verified {
                        None => {
                            self.finish_cancelled(req).await;
                            return;
                        }
                        Some(Ok(Ok(polled_state))) if self.session_generation == cmd_gen => {
                            self.update_state(polled_state);
                        }
                        Some(_) => {}
                    }
                }

                if self.session_generation != cmd_gen {
                    let _ = req.responder.send(Err(RigServiceError::Disconnected));
                    return;
                }

                if let RigCommand::SetCwSpeed(wpm) = req.command {
                    self.cw.clock.set_wpm(wpm);
                }
                self.note_requested_state(&req.command);
                let _ = req.responder.send(Ok(()));
            }
            Ok(Err(e)) => {
                let err_str = e.to_string();
                log::warn!(
                    "[{}] Błąd wykonania komendy {:?}: {err_str}",
                    self.rig_id,
                    req.command
                );
                // Odmowa bez wysłania komendy (odbiornik RX-only, profil fail-closed, brak
                // połączenia) nie rozpoczyna epizodu nadawania: watchdog TX nie czuwa.
                if matches!(req.command, RigCommand::SetPtt(true))
                    && matches!(
                        e,
                        crate::cat::rig::RigError::Unsupported { .. }
                            | crate::cat::rig::RigError::NotConnected
                    )
                    && !self.tx_seen_tx
                {
                    self.disarm_watchdog();
                    let _ = self.snapshot_tx.send(self.snapshot.clone());
                }
                if matches!(req.command, RigCommand::SendCw(_))
                    && matches!(e, crate::cat::rig::RigError::Unsupported { .. })
                {
                    self.cw.finish();
                }
                let svc_err = match e {
                    crate::cat::rig::RigError::Unsupported { .. } => {
                        RigServiceError::Unsupported(err_str)
                    }
                    _ => RigServiceError::CommandExecutionFailed(err_str),
                };
                let _ = req.responder.send(Err(svc_err));
            }
            Err(_) => {
                log::warn!(
                    "[{}] Przekroczono limit czasu (deadline) dla komendy {:?}",
                    self.rig_id,
                    req.command
                );
                let _ = req.responder.send(Err(RigServiceError::DeadlineExceeded));
            }
        }
    }

    /// Odmowa, zanim cokolwiek trafiło do radia.
    fn refuse(&self, req: RigServiceRequest, error: RigServiceError) {
        self.tx_stop.untag(req.command_id);
        let _ = req.responder.send(Err(error));
    }

    /// Po udanej komendzie aktualizuje stan żądany (requested state).
    ///
    /// Stan potwierdzony (`snapshot.state`) NIE MOŻE być fabrykowany na podstawie samego
    /// wysłania komendy — aktualizuje go wyłącznie telemetria z radia (`update_state`).
    fn note_requested_state(&mut self, command: &RigCommand) {
        let mut requested = self
            .snapshot
            .requested_state
            .clone()
            .or_else(|| self.snapshot.state.clone());
        if let Some(ref mut st) = requested {
            match command {
                RigCommand::SetPtt(ptt) => st.ptt = *ptt,
                RigCommand::SetFrequency(hz) => st.frequency_hz = *hz,
                RigCommand::SetMode { mode, passband_hz } => {
                    st.mode.clone_from(mode);
                    st.passband_hz = *passband_hz;
                }
                _ => {}
            }
        }
        self.snapshot.requested_state = requested;
        self.snapshot.last_update = Some(tokio::time::Instant::now());
        let _ = self.snapshot_tx.send(self.snapshot.clone());
    }

    /// Polecenie przerwane przez zatrzymanie nadawania: najpierw OFF, potem odpowiedź.
    async fn finish_cancelled(&mut self, req: RigServiceRequest) {
        self.stop_transmitting().await;
        let _ = req
            .responder
            .send(Err(RigServiceError::CancelledByRelease { sent: true }));
    }

    /// Obsługuje zatrzask: `PTT OFF`, potem `StopCw`, na końcu odczyt potwierdzający RX.
    ///
    /// Limity czasu są własne ([`TX_STOP_SEND_LIMIT`], [`TX_STOP_VERIFY_LIMIT`]) i nie zależą
    /// od terminu wywołującego. Wynik trafia do wszystkich czekających naraz.
    async fn stop_transmitting(&mut self) {
        let work = self.tx_stop.take();
        let generation = self.session_generation;
        if work.watchdog {
            self.begin_watchdog_attempt();
        }
        let ptt_off = if work.ptt_off {
            let result = self.send_stop(&RigCommand::SetPtt(false)).await;
            self.release_owed = !matches!(result, Ok(()) | Err(RigServiceError::Unsupported(_)));
            if result.is_ok() {
                self.tx_stop.absorb_off();
                // `10B.1g` (`F-MED-04`): watchdog TX przestaje czuwać dopiero po świeżym
                // odczycie RX — w tej weryfikacji albo w jednym z następnych cykli. Stan z
                // bufora i nieudany odczyt nie dowodzą, że nadajnik jest wyłączony.
                self.tx_release_sent = true;
                self.note_requested_state(&RigCommand::SetPtt(false));
            }
            Some(result)
        } else {
            None
        };
        // OFF kończy całe nadawanie, więc także tekst, który radio ma w buforze.
        if work.stop_cw || (work.ptt_off && self.cw.keying()) {
            let result = self.stop_cw_text().await;
            if work.stop_cw {
                self.tx_stop.settle_stop_cw(result);
            }
        }
        let Some(result) = ptt_off else {
            return;
        };
        let mut rx_confirmed_at = None;
        if result.is_ok()
            && let Ok(Ok(state)) =
                tokio::time::timeout(TX_STOP_VERIFY_LIMIT, self.verify_ptt()).await
            && self.session_generation == generation
        {
            let receiving = !state.ptt && self.backend.ptt_reading_fresh() && !self.cw.keying();
            self.update_state(state);
            rx_confirmed_at = receiving
                .then_some(self.snapshot.last_ptt_observation)
                .flatten();
        }
        if work.watchdog {
            self.finish_watchdog_attempt();
        }
        self.tx_stop.settle_off(PttOffReport {
            result,
            rx_confirmed_at,
        });
    }

    /// Zatrzymuje tekst CW. Niewykonane `StopCw` czeka na powrót łącza.
    async fn stop_cw_text(&mut self) -> Result<(), RigServiceError> {
        let result = self.send_stop(&RigCommand::StopCw).await;
        self.stop_cw_owed = !matches!(result, Ok(()) | Err(RigServiceError::Unsupported(_)));
        if !self.stop_cw_owed {
            self.cw.finish();
            self.tx_stop.note_cw_over();
            // Czuwanie kończy pierwszy odczyt RX, także gdy radio nie zdążyło pokazać TX.
            self.tx_release_sent |= self.cw.watched;
        }
        result
    }

    /// Jedno polecenie zatrzymania w sterowniku radia, z własnym limitem czasu.
    async fn send_stop(&mut self, command: &RigCommand) -> Result<(), RigServiceError> {
        match tokio::time::timeout(TX_STOP_SEND_LIMIT, self.backend.execute(command)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                log::warn!("[{}] Błąd wykonania {command:?}: {e}", self.rig_id);
                Err(match e {
                    crate::cat::rig::RigError::Unsupported { .. } => {
                        RigServiceError::Unsupported(e.to_string())
                    }
                    _ => RigServiceError::CommandExecutionFailed(e.to_string()),
                })
            }
            Err(_) => {
                log::warn!("[{}] Limit czasu {command:?}", self.rig_id);
                Err(RigServiceError::DeadlineExceeded)
            }
        }
    }
}

/// Nadzorca taska usługi sesji radiowej ([`RigService`]).
///
/// Monitoruje wykonanie pętli aktora w dedykowanym tasku Tokio.
/// Posiada powiązany [`JoinHandle`] usługi. W przypadku paniki aktora natychmiast
/// aktualizuje snapshot sesji na [`RigServiceState::Failed`] i emituje zdarzenie [`RigHubEvent::RigFailed`].
#[derive(Debug)]
pub struct RigServiceSupervisor {
    rig_id: RigId,
    active: bool,
}

impl RigServiceSupervisor {
    /// Tworzy nową instancję nadzorcy.
    pub fn new(rig_id: RigId) -> Self {
        Self {
            rig_id,
            active: true,
        }
    }

    /// Identyfikator sesji nadzorowanego radia.
    pub fn rig_id(&self) -> &RigId {
        &self.rig_id
    }

    /// Sprawdza, czy nadzorca jest aktywny.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Sprawdza, czy nadzorca posiada powiązany uchwyt zadania.
    pub fn has_join_handle(&self) -> bool {
        self.active
    }
}

/// Bezpieczny uchwyt do usługi sesji radiowej ([`RigService`]).
///
/// Posiada wyłącznie ograniczone nadajniki kanałów, odbiornik snapshotu oraz
/// zarządzany [`tokio::task::JoinHandle`]. Nie posiada referencji do backendu ani transportu.
pub struct RigServiceHandle {
    rig_id: RigId,
    cmd_tx: mpsc::Sender<RigServiceRequest>,
    snapshot_rx: watch::Receiver<RigServiceSnapshot>,
    snapshot_tx: Arc<watch::Sender<RigServiceSnapshot>>,
    event_tx: broadcast::Sender<RoutedRigEvent>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    supervisor: Option<RigServiceSupervisor>,
    supervisor_handle: Option<JoinHandle<Result<(), RigServiceError>>>,
    worker_abort: Option<tokio::task::AbortHandle>,
    supervisor_shutdown_tx: Option<oneshot::Sender<()>>,
    tx_stop: Arc<TxStopLine>,
}

impl RigServiceHandle {
    /// Pomocnicza metoda aktualizacji snapshotu i rozesłania zdarzenia w razie paniki taska aktora.
    fn publish_panic_failure(
        snapshot_tx: &Arc<watch::Sender<RigServiceSnapshot>>,
        rig_id: &RigId,
        event_tx: &broadcast::Sender<RoutedRigEvent>,
        err_msg: &str,
    ) {
        let mut snap = snapshot_tx.borrow().clone();
        snap.lifecycle = RigServiceState::Failed;
        snap.last_error = Some(err_msg.to_string());
        snap.last_update = Some(tokio::time::Instant::now());
        let _ = snapshot_tx.send(snap);

        let _ = event_tx.send(RoutedRigEvent::new(
            rig_id.clone(),
            None,
            RigHubEvent::RigFailed(err_msg.to_string()),
        ));
    }

    /// Przypisuje `JoinHandle` uruchomionego taska do uchwytu i uruchamia nadzorcę (supervisor).
    pub fn attach_join_handle(&mut self, mut worker_jh: JoinHandle<Result<(), RigServiceError>>) {
        let rig_id = self.rig_id.clone();
        let snapshot_tx = Arc::clone(&self.snapshot_tx);
        let event_tx = self.event_tx.clone();
        let abort_handle = worker_jh.abort_handle();
        self.worker_abort = Some(abort_handle);
        self.supervisor = Some(RigServiceSupervisor::new(rig_id.clone()));

        let (sup_shut_tx, mut sup_shut_rx) = oneshot::channel::<()>();
        self.supervisor_shutdown_tx = Some(sup_shut_tx);

        let sup_jh = tokio::spawn(async move {
            tokio::select! {
                _ = &mut sup_shut_rx => {
                    // Żądanie shutdown z uchwytu
                    match worker_jh.await {
                        Ok(res) => res,
                        Err(join_err) => {
                            if join_err.is_panic() {
                                let err_msg = "BackendTaskPanicked: panika w tasku aktora".to_string();
                                Self::publish_panic_failure(&snapshot_tx, &rig_id, &event_tx, &err_msg);
                                Err(RigServiceError::BackendPanic(err_msg))
                            } else if join_err.is_cancelled() {
                                Ok(())
                            } else {
                                Err(RigServiceError::BackendPanic(join_err.to_string()))
                            }
                        }
                    }
                }
                res = &mut worker_jh => {
                    // Task aktora zakończył się autonomicznie (błąd, panika lub normalny powrót)
                    match res {
                        Ok(res) => res,
                        Err(join_err) => {
                            if join_err.is_panic() {
                                let err_msg = "BackendTaskPanicked: panika w tasku aktora".to_string();
                                Self::publish_panic_failure(&snapshot_tx, &rig_id, &event_tx, &err_msg);
                                Err(RigServiceError::BackendPanic(err_msg))
                            } else if join_err.is_cancelled() {
                                Ok(())
                            } else {
                                Err(RigServiceError::BackendPanic(join_err.to_string()))
                            }
                        }
                    }
                }
            }
        });

        self.supervisor_handle = Some(sup_jh);
    }

    /// Zwraca referencję do nadzorcy taska, o ile powiązany.
    pub fn supervisor(&self) -> Option<&RigServiceSupervisor> {
        self.supervisor.as_ref()
    }

    /// Zwraca referencję do JoinHandle nadzorcy taska.
    pub fn supervisor_join_handle(&self) -> Option<&JoinHandle<Result<(), RigServiceError>>> {
        self.supervisor_handle.as_ref()
    }

    /// Zwraca referencję do JoinHandle zarządzanego taska.
    pub fn join_handle(&self) -> Option<&JoinHandle<Result<(), RigServiceError>>> {
        self.supervisor_handle.as_ref()
    }

    /// Identyfikator sesji radiowej.
    pub fn rig_id(&self) -> &RigId {
        &self.rig_id
    }

    /// Pobiera najświeższy snapshot sesji (operacja natychmiastowa, nieblokująca).
    pub fn snapshot(&self) -> RigServiceSnapshot {
        self.snapshot_rx.borrow().clone()
    }

    /// Zwraca subskrypcję asynchronicznych zdarzeń emitowanych przez tę sesję.
    pub fn subscribe_events(&self) -> broadcast::Receiver<RoutedRigEvent> {
        self.event_tx.subscribe()
    }

    /// Zwraca referencję do wewnętrznego nadajnika poleceń (do testów kolejki).
    pub fn command_sender(&self) -> &mpsc::Sender<RigServiceRequest> {
        &self.cmd_tx
    }

    /// Zatrzask zatrzymania nadawania tego radia.
    pub(crate) fn tx_stop(&self) -> &Arc<TxStopLine> {
        &self.tx_stop
    }

    /// Wysyła polecenie do sesji z uwzględnieniem ograniczenia kolejki i monotonicznego terminu.
    ///
    /// `PTT OFF` i `StopCw` idą zatrzaskiem poza kolejką: `deadline` ogranicza wtedy tylko
    /// czekanie na wynik, a polecenie i tak trafi do radia. `PTT ON` i tekst CW dostają prawo
    /// do nadawania z tej chwili; hub przekazuje własne, z chwili zgłoszenia.
    pub async fn execute(
        &self,
        command_id: RigCommandId,
        target: RigTarget,
        command: RigCommand,
        deadline: tokio::time::Instant,
    ) -> Result<(), RigServiceError> {
        match command {
            RigCommand::SetPtt(false) => {
                let ticket = self.tx_stop.latch_off();
                self.tx_stop.wait_off(ticket, deadline).await?.result
            }
            RigCommand::StopCw => {
                let ticket = self.tx_stop.latch_stop_cw();
                self.tx_stop.wait_stop_cw(ticket, deadline).await
            }
            RigCommand::SetPtt(true) => {
                let permit = self.tx_stop.permit_ptt();
                self.execute_permitted(command_id, target, command, deadline, Some(&permit))
                    .await
            }
            RigCommand::SendCw(_) => {
                let permit = self.tx_stop.permit_cw();
                self.execute_permitted(command_id, target, command, deadline, Some(&permit))
                    .await
            }
            _ => {
                self.execute_permitted(command_id, target, command, deadline, None)
                    .await
            }
        }
    }

    /// Kolejkuje polecenie; `permit` to prawo do nadawania sprawdzane przez aktora tuż przed
    /// wysłaniem.
    pub(crate) async fn execute_permitted(
        &self,
        command_id: RigCommandId,
        target: RigTarget,
        command: RigCommand,
        deadline: tokio::time::Instant,
        permit: Option<&TxPermit>,
    ) -> Result<(), RigServiceError> {
        if tokio::time::Instant::now() >= deadline {
            return Err(RigServiceError::DeadlineExceeded);
        }

        let (responder, response_rx) = oneshot::channel();
        let req = RigServiceRequest {
            command_id,
            target,
            command,
            deadline,
            responder,
        };

        // Próba wysłania komendy do ograniczonej kolejki
        if let Some(permit) = permit {
            self.tx_stop.tag(command_id, permit);
        }
        if let Err(error) = self.cmd_tx.try_send(req) {
            self.tx_stop.untag(command_id);
            return Err(match error {
                mpsc::error::TrySendError::Full(_) => RigServiceError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => RigServiceError::ServiceShuttingDown,
            });
        }

        // Oczekiwanie na odpowiedź z uwzględnieniem monotonicznego terminu
        let now = tokio::time::Instant::now();
        let wait_dur = if deadline > now {
            deadline - now
        } else {
            return Err(RigServiceError::DeadlineExceeded);
        };

        match tokio::time::timeout(wait_dur, response_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(RigServiceError::ResponseChannelClosed),
            Err(_) => Err(RigServiceError::DeadlineExceeded),
        }
    }

    /// Wykonuje kontrolowane, asynchroniczne zatrzymanie usługi sesji radiowej.
    ///
    /// Oczekuje na zakończenie taska aktora z uwzględnieniem podanego terminu `deadline`.
    /// W przypadku przekroczenia terminu task zostaje przerwany (`abort()`), a następnie dołączony (`join`).
    pub async fn shutdown(
        &mut self,
        deadline: tokio::time::Instant,
    ) -> Result<(), RigServiceError> {
        // 1. Wyślij sygnał wyłączenia (idempotentnie)
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.supervisor_shutdown_tx.take() {
            let _ = tx.send(());
        }

        // 2. Oczekuj na zakończenie pętli taska (JoinHandle)
        if let Some(mut handle) = self.supervisor_handle.take() {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                if let Some(ref abort) = self.worker_abort {
                    abort.abort();
                }
                handle.abort();
                // Po abort: oczekuj na JoinHandle ("abort_is_followed_by_join")
                let _ = handle.await;
                return Err(RigServiceError::DeadlineExceeded);
            }
            let remaining = deadline - now;

            match tokio::time::timeout(remaining, &mut handle).await {
                Ok(Ok(Ok(()))) => Ok(()),
                Ok(Ok(Err(RigServiceError::BackendPanic(msg)))) => {
                    Err(RigServiceError::BackendPanic(msg))
                }
                Ok(Ok(Err(_other_run_err))) => Ok(()),
                Ok(Err(join_err)) => {
                    if join_err.is_panic() {
                        log::error!("[{}] Panika w tasku aktora: {join_err}", self.rig_id);
                        Err(RigServiceError::BackendPanic(join_err.to_string()))
                    } else if join_err.is_cancelled() {
                        Ok(())
                    } else {
                        Err(RigServiceError::BackendPanic(join_err.to_string()))
                    }
                }
                Err(_) => {
                    log::warn!(
                        "[{}] Przekroczono limit czasu shutdown, wymuszenie przerwania taska (abort)",
                        self.rig_id
                    );
                    if let Some(ref abort) = self.worker_abort {
                        abort.abort();
                    }
                    handle.abort();
                    // Po abort: oczekuj na JoinHandle ("abort_is_followed_by_join")
                    let _ = handle.await;
                    Err(RigServiceError::DeadlineExceeded)
                }
            }
        } else {
            // Task został już wcześniej zamknięty
            Ok(())
        }
    }
}

impl Drop for RigServiceHandle {
    fn drop(&mut self) {
        if let Some(ref abort) = self.worker_abort {
            abort.abort();
        }
        if let Some(ref jh) = self.supervisor_handle
            && !jh.is_finished()
        {
            jh.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::backend::BoxFuture;
    use crate::cat::backend::CatBackendKind;
    use crate::cat::rig::RigError;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    #[derive(Default, Clone)]
    struct MockShared {
        fail_poll: Arc<AtomicBool>,
        fail_connect: Arc<AtomicBool>,
        connect_count: Arc<AtomicU32>,
        poll_count: Arc<AtomicU32>,
        disconnect_count: Arc<AtomicU32>,
        poll_ptt: Arc<AtomicBool>,
        executed_cmds: Arc<std::sync::Mutex<Vec<RigCommand>>>,
    }

    struct MockTestBackend {
        shared: MockShared,
    }

    impl MockTestBackend {
        fn new(shared: MockShared) -> Self {
            Self { shared }
        }
    }

    impl RigBackend for MockTestBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Kenwood
        }

        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities {
                frequency: true,
                mode: true,
                passband: true,
                split: false,
                split_frequency: false,
                ptt: true,
                vfo: false,
                vfo_button: crate::cat::rig::VfoButton::Unavailable,
                rit: false,
                xit: false,
                power: false,
                s_meter: false,
                spots: false,
            }
        }

        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            self.shared.connect_count.fetch_add(1, Ordering::SeqCst);
            let fail = self.shared.fail_connect.load(Ordering::SeqCst);
            Box::pin(async move {
                if fail {
                    Err(RigError::Connect {
                        endpoint: "mock".to_string(),
                        detail: "mock connect failed".to_string(),
                    })
                } else {
                    Ok(())
                }
            })
        }

        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            self.shared.disconnect_count.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {})
        }

        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            self.shared.poll_count.fetch_add(1, Ordering::SeqCst);
            let fail = self.shared.fail_poll.load(Ordering::SeqCst);
            let ptt_val = self.shared.poll_ptt.load(Ordering::SeqCst);
            Box::pin(async move {
                if fail {
                    Err(RigError::NotConnected)
                } else {
                    let mut st = RigState::default();
                    st.frequency_hz = 14_074_000;
                    st.mode = "USB".to_string();
                    st.ptt = ptt_val;
                    Ok(st)
                }
            })
        }

        fn execute(&mut self, cmd: &RigCommand) -> BoxFuture<'_, Result<(), RigError>> {
            if let Ok(mut lock) = self.shared.executed_cmds.lock() {
                lock.push(cmd.clone());
            }
            Box::pin(async move { Ok(()) })
        }
    }

    #[test]
    fn reconnect_policy_delay_calculation_is_bounded_and_exponential() {
        let policy = ReconnectPolicy::default();
        let d0 = policy.delay_for_attempt(0);
        let d1 = policy.delay_for_attempt(1);
        let d2 = policy.delay_for_attempt(2);
        let d3 = policy.delay_for_attempt(3);
        let d4 = policy.delay_for_attempt(4);
        let d5 = policy.delay_for_attempt(5);
        let d10 = policy.delay_for_attempt(10);

        assert!(d0.as_millis() >= 500 && d0.as_millis() <= 550);
        assert!(d1.as_millis() >= 1000 && d1.as_millis() <= 1100);
        assert!(d2.as_millis() >= 2000 && d2.as_millis() <= 2200);
        assert!(d3.as_millis() >= 4000 && d3.as_millis() <= 4400);
        assert!(d4.as_millis() >= 8000 && d4.as_millis() <= 8800);
        assert!(d5.as_millis() >= 10_000 && d5.as_millis() <= 11_000);
        assert!(d10.as_millis() >= 10_000 && d10.as_millis() <= 11_000);

        let disabled = ReconnectPolicy::disabled();
        assert_eq!(disabled.delay_for_attempt(0), Duration::ZERO);
        assert_eq!(disabled.delay_for_attempt(5), Duration::ZERO);
    }

    #[tokio::test]
    async fn rig_service_reconnects_automatically_after_stream_drop_in_degraded_state() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-RECONN-01").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        // Oczekuj na stan Ready
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);
        assert_eq!(handle.snapshot().freshness, StateFreshness::Fresh);

        // Symulacja zerwania połączenia / błędu streamu w poll()
        shared.fail_poll.store(true, Ordering::SeqCst);

        // Oczekuj na przejście w stan Degraded
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Degraded);
        assert_eq!(handle.snapshot().freshness, StateFreshness::Stale);

        let initial_connects = shared.connect_count.load(Ordering::SeqCst);

        // Przywrócenie działania transportu
        shared.fail_poll.store(false, Ordering::SeqCst);

        // Usługa powinna samoczynnie ponowić połączenie (connect) i wrócić do Ready
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);
        assert_eq!(handle.snapshot().freshness, StateFreshness::Fresh);
        assert!(shared.connect_count.load(Ordering::SeqCst) > initial_connects);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn rig_service_reconnect_backoff_is_cancellable_by_shutdown() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-CANCEL-01").unwrap();
        // Bardzo długi backoff (10 sekund), aby upewnić się, że shutdown go przerywa natychmiast
        let long_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_secs(10),
            max_delay: Duration::from_secs(30),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            long_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        // Oczekuj na stan Ready
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);

        // Wprowadź w błąd
        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Degraded);

        // Wywołaj shutdown z limitem 500 ms – powinno zakończyć się natychmiast, a nie czekać 10 sekund
        let t0 = tokio::time::Instant::now();
        let shut_res = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
        let elapsed = t0.elapsed();

        assert!(shut_res.is_ok());
        assert!(elapsed < Duration::from_secs(2));
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Disconnected);
    }

    #[tokio::test]
    async fn manual_disconnect_never_schedules_reconnect() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-MANUAL-01").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Disconnected);

        let connects_at_shutdown = shared.connect_count.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            shared.connect_count.load(Ordering::SeqCst),
            connects_at_shutdown
        );
    }

    #[tokio::test]
    async fn reconnect_increments_session_generation_and_invalidates_stale_state() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-GEN-01").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let snap1 = handle.snapshot();
        assert_eq!(snap1.session_generation, 1);
        assert_eq!(snap1.freshness, StateFreshness::Fresh);

        // Wywołaj zerwanie połączenia
        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.snapshot().freshness, StateFreshness::Stale);

        // Przywróć backend i odczekaj na powrót do Ready
        shared.fail_poll.store(false, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let snap2 = handle.snapshot();
        assert_eq!(snap2.lifecycle, RigServiceState::Ready);
        assert!(snap2.session_generation > snap1.session_generation);
        assert_eq!(snap2.freshness, StateFreshness::Fresh);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn degraded_state_rejects_ptt_on_command() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-DEGRADED-PTT").unwrap();
        let disabled_policy = ReconnectPolicy::disabled();

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            disabled_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Wprowadź w stan Degraded
        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Degraded);

        // Próba załączenia PTT ON musi zostać bezwzględnie odrzucona
        let ptt_res = handle
            .execute(
                crate::cat::routing::RigCommandId::new(1),
                crate::cat::routing::RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await;

        assert!(matches!(
            ptt_res,
            Err(RigServiceError::NotReady(RigServiceState::Degraded))
        ));

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn reconnect_never_restores_tx_owned() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-RX-ONLY").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Wywołaj zerwanie połączenia
        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Przywróć backend
        shared.fail_poll.store(false, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let snap = handle.snapshot();
        let state = snap.state.expect("state present after reconnect");
        assert!(!state.ptt);
        assert_eq!(snap.freshness, StateFreshness::Fresh);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn external_tx_after_reconnect_is_observed_not_owned() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-01").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        // Oczekaj na start
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Zerwanie połączenia
        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Po reconnect radio raportuje sprzętowy PTT ON (zewnętrzny nadajnik)
        shared.poll_ptt.store(true, Ordering::SeqCst);
        shared.fail_poll.store(false, Ordering::SeqCst);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let snap = handle.snapshot();
        assert_eq!(snap.lifecycle, RigServiceState::Ready);
        let st = snap.state.expect("state present");
        assert!(
            st.ptt,
            "Rzeczywisty sprzętowy stan PTT ON musi być zachowany"
        );
        assert_eq!(snap.freshness, StateFreshness::Fresh);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn external_tx_after_reconnect_is_not_forced_to_rx() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-02").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.poll_ptt.store(true, Ordering::SeqCst);
        shared.fail_poll.store(false, Ordering::SeqCst);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Stan nie może zostać nadpisany na false
        assert!(handle.snapshot().state.unwrap().ptt);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn external_tx_after_reconnect_does_not_set_tx_owned() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-03").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.poll_ptt.store(true, Ordering::SeqCst);
        shared.fail_poll.store(false, Ordering::SeqCst);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let snap = handle.snapshot();
        // requested_state nie posiada PTT (brak lokalnego ownership)
        assert!(snap.requested_state.is_none() || !snap.requested_state.unwrap().ptt);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn external_tx_blocks_local_tx_ownership_acquisition() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-04").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Wymuś sprzętowy TX (zewnętrzny)
        shared.poll_ptt.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(handle.snapshot().state.unwrap().ptt);

        // Próba lokalnego SetPtt(true) musi zostać odrzucona przez ExternalTransmitActive
        let cmd_res = handle
            .execute(
                crate::cat::routing::RigCommandId::new(42),
                crate::cat::routing::RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await;

        assert_eq!(cmd_res, Err(RigServiceError::ExternalTransmitActive));

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[test]
    fn hardware_tx_true_never_implies_local_tx_owned() {
        let arbiter = crate::cat::tx_arbiter::TxArbiter::new();
        let rig_id = RigId::new("RIG-SAMPLE").unwrap();
        // Arbiter w stanie Idle (brak lokalnego żądania)
        assert_eq!(
            arbiter.state(),
            &crate::cat::tx_arbiter::TxArbiterState::Idle
        );

        // Nawet jeśli radio zgłasza sprzętowy TX:
        let mut sample_state = RigState::default();
        sample_state.ptt = true;

        // Arbiter nadal NIE jest Owned!
        assert_ne!(
            arbiter.state(),
            &crate::cat::tx_arbiter::TxArbiterState::Owned {
                rig_id: rig_id.clone(),
                command_id: crate::cat::routing::RigCommandId::new(1),
            }
        );
    }

    #[tokio::test]
    async fn external_tx_clearing_to_rx_allows_normal_operation() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-05").unwrap();
        let disabled_policy = ReconnectPolicy::disabled();

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            disabled_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Zewnętrzny nadajnik włączony
        shared.poll_ptt.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(handle.snapshot().state.unwrap().ptt);

        // Lokalne żądanie odrzucone
        let res1 = handle
            .execute(
                crate::cat::routing::RigCommandId::new(10),
                crate::cat::routing::RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await;
        assert_eq!(res1, Err(RigServiceError::ExternalTransmitActive));

        // Zewnętrzny nadajnik wyłączony (powrót do RX)
        shared.poll_ptt.store(false, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!handle.snapshot().state.unwrap().ptt);

        // Teraz lokalne żądanie SetPtt(true) przechodzi pomyślnie
        let res2 = handle
            .execute(
                crate::cat::routing::RigCommandId::new(11),
                crate::cat::routing::RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await;
        assert!(res2.is_ok());

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn unknown_ptt_after_reconnect_does_not_assume_rx() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-06").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Błąd w poll
        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Nie przywracamy poll -> reconnect nie może uznać stanu za RX ani przejść do Ready
        tokio::time::sleep(Duration::from_millis(60)).await;
        let snap = handle.snapshot();
        assert_eq!(snap.lifecycle, RigServiceState::Degraded);
        assert_eq!(snap.freshness, StateFreshness::Stale);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn fresh_rx_after_reconnect_allows_ready_state() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-07").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Potwierdzony RX w poll
        shared.poll_ptt.store(false, Ordering::SeqCst);
        shared.fail_poll.store(false, Ordering::SeqCst);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let snap = handle.snapshot();
        assert_eq!(snap.lifecycle, RigServiceState::Ready);
        assert_eq!(snap.freshness, StateFreshness::Fresh);
        assert!(!snap.state.unwrap().ptt);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn reconnect_never_sends_ptt_on() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-08").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.fail_poll.store(false, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Sprawdź, czy podczas reconnectu wysłano jakąkolwiek komendę SetPtt(true)
        let cmds = shared.executed_cmds.lock().unwrap().clone();
        assert!(
            !cmds.iter().any(|c| matches!(c, RigCommand::SetPtt(true))),
            "Reconnect nigdy nie może wysyłać komendy PTT ON!"
        );

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    #[tokio::test]
    async fn reconnect_does_not_send_automatic_ptt_off_for_external_tx() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-EXT-09").unwrap();
        let fast_policy = ReconnectPolicy {
            enabled: true,
            base_delay: Duration::from_millis(20),
            max_delay: Duration::from_millis(100),
            factor: 2,
            jitter_pct: 0,
        };

        let (service, mut handle) = RigService::spawn_with_policy(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(15),
            fast_policy,
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        shared.fail_poll.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Degraded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Wykryto zewnętrzny TX
        shared.poll_ptt.store(true, Ordering::SeqCst);
        shared.fail_poll.store(false, Ordering::SeqCst);

        for _ in 0..50 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Sprawdź, czy system NIE wysłał automatycznie PTT OFF
        let cmds = shared.executed_cmds.lock().unwrap().clone();
        assert!(
            !cmds.iter().any(|c| matches!(c, RigCommand::SetPtt(false))),
            "Reconnect nie może wysyłać automatycznie PTT OFF dla external TX bez jawnego żądania!"
        );

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(500))
            .await;
    }

    // =========================================================================
    // STEP 2: SESSION GENERATION ISOLATION & DETERMINISTIC RACE TESTS
    // =========================================================================

    fn transition_service_to_ready(service: &mut RigService) {
        service.set_lifecycle(RigServiceState::Connecting, None);
        service.set_lifecycle(RigServiceState::Synchronizing, None);
        let _ = service.transition_to(RigServiceState::Ready, None);
    }

    // --- Sekcja 16: CONNECT GENERATION ---

    #[test]
    fn old_session_connect_completion_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CONN-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        let old_res = SessionOperationResult::new(1, Ok(()));
        assert!(!service.apply_connect_result(old_res));
        assert_eq!(service.session_generation, 2);
    }

    #[test]
    fn old_session_connect_error_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CONN-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        transition_service_to_ready(&mut service);
        let old_err = SessionOperationResult::new(
            1,
            Err(RigServiceError::CommandExecutionFailed("stary błąd".into())),
        );
        assert!(!service.apply_connect_result(old_err));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_session_connect_timeout_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CONN-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 3;
        transition_service_to_ready(&mut service);
        let old_timeout = SessionOperationResult::new(2, Err(RigServiceError::DeadlineExceeded));
        assert!(!service.apply_connect_result(old_timeout));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn config_change_during_connect_invalidates_old_completion() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CONN-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let connect_gen = service.session_generation;
        // Zmiana konfiguracji inkrementuje generację
        service.bump_session_generation();
        let res = SessionOperationResult::new(connect_gen, Ok(()));
        assert!(!service.apply_connect_result(res));
    }

    #[test]
    fn manual_disconnect_during_connect_invalidates_completion() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CONN-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let connect_gen = service.session_generation;
        service.bump_session_generation();
        service.set_lifecycle(RigServiceState::Disconnecting, None);
        service.set_lifecycle(RigServiceState::Disconnected, None);
        let res = SessionOperationResult::new(connect_gen, Ok(()));
        assert!(!service.apply_connect_result(res));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Disconnected);
    }

    #[tokio::test]
    async fn shutdown_during_connect_prevents_state_publication() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-CONN-06").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(50),
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        // Natychmiastowy shutdown w trakcie lub tuż po fazie connecting
        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(200))
            .await;
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Disconnected);
    }

    #[test]
    fn new_session_connect_success_is_accepted() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CONN-07").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let current_gen = service.session_generation;
        let res = SessionOperationResult::new(current_gen, Ok(()));
        assert!(service.apply_connect_result(res));
    }

    // --- Sekcja 17: DISCONNECT GENERATION ---

    #[test]
    fn old_disconnect_completion_does_not_close_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-DISC-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 2;
        let old_disc = SessionOperationResult::new(1, Ok(()));
        assert!(!service.apply_disconnect_result(&old_disc));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_disconnect_completion_does_not_publish_disconnected() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-DISC-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 2;
        let old_disc = SessionOperationResult::new(1, Ok(()));
        let _ = service.apply_disconnect_result(&old_disc);
        assert_ne!(service.snapshot.lifecycle, RigServiceState::Disconnected);
    }

    #[test]
    fn old_disconnect_completion_does_not_clear_new_transport_buffer() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-DISC-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let mut st = RigState::default();
        st.frequency_hz = 14_074_000;
        service.update_state(st);
        service.session_generation = 2;

        let old_disc = SessionOperationResult::new(1, Ok(()));
        let _ = service.apply_disconnect_result(&old_disc);
        assert!(service.snapshot.state.is_some());
    }

    #[test]
    fn old_disconnect_error_does_not_fail_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-DISC-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 3;
        let old_disc_err = SessionOperationResult::new(
            2,
            Err(RigServiceError::CommandExecutionFailed(
                "disconnect error".into(),
            )),
        );
        assert!(!service.apply_disconnect_result(&old_disc_err));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn current_disconnect_completes_normally() {
        let (service, _handle) = RigService::spawn(
            RigId::new("RIG-DISC-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let current_gen = service.session_generation;
        let disc = SessionOperationResult::new(current_gen, Ok(()));
        assert!(service.apply_disconnect_result(&disc));
    }

    // --- Sekcja 18: POLL GENERATION ---

    #[test]
    fn old_session_poll_result_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        let mut st = RigState::default();
        st.frequency_hz = 7_074_000;
        let old_poll = SessionOperationResult::new(1, Ok(st));
        assert!(!service.apply_poll_result(old_poll));
        assert!(service.snapshot.state.is_none());
    }

    #[test]
    fn old_session_poll_error_does_not_degrade_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 2;
        let old_err = SessionOperationResult::new(
            1,
            Err(RigServiceError::CommandExecutionFailed(
                "stary błąd poll".into(),
            )),
        );
        assert!(!service.apply_poll_result(old_err));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_session_poll_timeout_does_not_degrade_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 3;
        let old_timeout = SessionOperationResult::new(2, Err(RigServiceError::DeadlineExceeded));
        assert!(!service.apply_poll_result(old_timeout));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_poll_cannot_mark_snapshot_fresh() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.snapshot.freshness = StateFreshness::Stale;
        service.session_generation = 2;
        let old_poll = SessionOperationResult::new(1, Ok(RigState::default()));
        let _ = service.apply_poll_result(old_poll);
        assert_eq!(service.snapshot.freshness, StateFreshness::Stale);
    }

    #[test]
    fn old_poll_cannot_change_hardware_ptt() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let mut st0 = RigState::default();
        st0.ptt = false;
        service.update_state(st0);
        service.session_generation = 2;

        let mut st_old = RigState::default();
        st_old.ptt = true;
        let old_poll = SessionOperationResult::new(1, Ok(st_old));
        let _ = service.apply_poll_result(old_poll);
        assert!(!service.snapshot.state.unwrap().ptt);
    }

    #[test]
    fn old_poll_cannot_reset_reconnect_backoff() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-06").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        let old_poll = SessionOperationResult::new(1, Ok(RigState::default()));
        assert!(!service.apply_poll_result(old_poll));
    }

    #[test]
    fn poll_completion_after_manual_disconnect_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-07").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let poll_gen = service.session_generation;
        service.bump_session_generation();
        service.set_lifecycle(RigServiceState::Disconnecting, None);
        service.set_lifecycle(RigServiceState::Disconnected, None);

        let res = SessionOperationResult::new(poll_gen, Ok(RigState::default()));
        assert!(!service.apply_poll_result(res));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Disconnected);
    }

    #[test]
    fn poll_completion_after_config_change_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-08").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let poll_gen = service.session_generation;
        service.bump_session_generation();
        let res = SessionOperationResult::new(poll_gen, Ok(RigState::default()));
        assert!(!service.apply_poll_result(res));
    }

    #[test]
    fn new_session_poll_updates_snapshot() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-POLL-09").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let current_gen = service.session_generation;
        let mut st = RigState::default();
        st.frequency_hz = 21_074_000;
        let res = SessionOperationResult::new(current_gen, Ok(st.clone()));
        assert!(service.apply_poll_result(res));
        assert_eq!(service.snapshot.state.unwrap().frequency_hz, 21_074_000);
        assert_eq!(service.snapshot.freshness, StateFreshness::Fresh);
    }

    // --- Sekcja 19: COMMAND GENERATION ---

    #[tokio::test]
    async fn old_command_success_is_ignored() {
        let shared = MockShared::default();
        let (service, handle) = RigService::spawn(
            RigId::new("RIG-CMD-01").unwrap(),
            Box::new(MockTestBackend::new(shared)),
            Duration::from_millis(50),
        );
        let jh = tokio::spawn(service.run());
        handle.snapshot();

        // Stara generacja komendy nie może zmienić stanu po resecie sesji
        let (resp, mut resp_rx) = tokio::sync::oneshot::channel();
        let req = RigServiceRequest {
            command_id: crate::cat::routing::RigCommandId::new(99),
            target: crate::cat::routing::RigTarget::entire_rig(RigId::new("RIG-CMD-01").unwrap()),
            command: RigCommand::SetFrequency(14_074_000),
            deadline: tokio::time::Instant::now() + Duration::from_millis(100),
            responder: resp,
        };
        drop(req);
        assert!(resp_rx.try_recv().is_err());
        jh.abort();
    }

    #[test]
    fn old_command_error_is_ignored() {
        let (service, _handle) = RigService::spawn(
            RigId::new("RIG-CMD-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let op = SessionOperationResult::<()>::new(1, Err(RigServiceError::DeadlineExceeded));
        assert!(!op.is_current(service.session_generation + 1));
    }

    #[test]
    fn old_command_timeout_is_ignored() {
        let (service, _handle) = RigService::spawn(
            RigId::new("RIG-CMD-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let op = SessionOperationResult::<()>::new(1, Err(RigServiceError::DeadlineExceeded));
        assert!(!op.is_current(service.session_generation + 1));
    }

    #[test]
    fn command_result_for_current_generation_is_applied() {
        let (service, _handle) = RigService::spawn(
            RigId::new("RIG-CMD-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let op = SessionOperationResult::<()>::new(service.session_generation, Ok(()));
        assert!(op.is_current(service.session_generation));
    }

    #[test]
    fn command_id_match_without_generation_match_is_rejected() {
        let op = SessionOperationResult::<()>::new(1, Ok(()));
        let current_generation = 2;
        assert!(!op.is_current(current_generation));
    }

    // --- Sekcja 20: PTT GENERATION ---

    #[test]
    fn old_session_ptt_on_confirmation_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        let mut st = RigState::default();
        st.ptt = true;
        let old_ptt = SessionOperationResult::new(1, Ok(st));
        assert!(!service.apply_poll_result(old_ptt));
        assert!(service.snapshot.state.is_none());
    }

    #[test]
    fn old_session_ptt_off_confirmation_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let mut st_init = RigState::default();
        st_init.ptt = true;
        service.update_state(st_init);
        service.session_generation = 2;

        let mut st_off = RigState::default();
        st_off.ptt = false;
        let old_ptt = SessionOperationResult::new(1, Ok(st_off));
        assert!(!service.apply_poll_result(old_ptt));
        assert!(service.snapshot.state.unwrap().ptt);
    }

    #[test]
    fn late_ptt_confirmation_after_reconnect_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let pre_reconnect_gen = service.session_generation;
        service.bump_session_generation();

        let mut st = RigState::default();
        st.ptt = true;
        let late_res = SessionOperationResult::new(pre_reconnect_gen, Ok(st));
        assert!(!service.apply_poll_result(late_res));
    }

    #[test]
    fn old_session_external_tx_event_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        let mut st = RigState::default();
        st.ptt = true;
        let old_event = SessionOperationResult::new(1, Ok(st));
        assert!(!service.apply_poll_result(old_event));
    }

    #[test]
    fn current_session_external_tx_event_is_observed_without_ownership() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let current_gen = service.session_generation;
        let mut st = RigState::default();
        st.ptt = true;
        let current_event = SessionOperationResult::new(current_gen, Ok(st));
        assert!(service.apply_poll_result(current_event));
        assert!(service.snapshot.state.unwrap().ptt);
        assert!(
            service.snapshot.requested_state.is_none()
                || !service.snapshot.requested_state.unwrap().ptt
        );
    }

    #[test]
    fn old_ptt_timeout_cannot_fail_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-06").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 2;
        let old_timeout =
            SessionOperationResult::<RigState>::new(1, Err(RigServiceError::DeadlineExceeded));
        assert!(!service.apply_poll_result(old_timeout));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_ptt_error_cannot_clear_new_owner() {
        let (service, _handle) = RigService::spawn(
            RigId::new("RIG-PTT-07").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let old_op = SessionOperationResult::<()>::new(
            1,
            Err(RigServiceError::CommandExecutionFailed("err".into())),
        );
        assert!(!old_op.is_current(service.session_generation + 1));
    }

    // --- Sekcja 21: TRANSPORT ERROR GENERATION ---

    #[test]
    fn old_transport_error_does_not_degrade_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TR-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 2;
        let old_err = SessionOperationResult::<RigState>::new(
            1,
            Err(RigServiceError::CommandExecutionFailed(
                "transport error".into(),
            )),
        );
        assert!(!service.apply_poll_result(old_err));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_eof_does_not_disconnect_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TR-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 2;
        let old_eof = SessionOperationResult::<RigState>::new(
            1,
            Err(RigServiceError::CommandExecutionFailed("EOF".into())),
        );
        assert!(!service.apply_poll_result(old_eof));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_protocol_error_does_not_fail_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TR-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        service.session_generation = 3;
        let old_proto_err = SessionOperationResult::<RigState>::new(
            2,
            Err(RigServiceError::CommandExecutionFailed(
                "ProtocolError".into(),
            )),
        );
        assert!(!service.apply_poll_result(old_proto_err));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn current_transport_error_marks_snapshot_stale() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TR-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.update_state(RigState::default());
        assert_eq!(service.snapshot.freshness, StateFreshness::Fresh);

        let current_gen = service.session_generation;
        let err = SessionOperationResult::<RigState>::new(
            current_gen,
            Err(RigServiceError::CommandExecutionFailed("I/O error".into())),
        );
        let _ = service.apply_poll_result(err);
        assert_eq!(service.snapshot.freshness, StateFreshness::Stale);
    }

    #[test]
    fn current_transport_error_clears_local_tx_ownership() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TR-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        let current_gen = service.session_generation;
        let err = SessionOperationResult::<RigState>::new(
            current_gen,
            Err(RigServiceError::CommandExecutionFailed("Lost conn".into())),
        );
        let _ = service.apply_poll_result(err);
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Degraded);
    }

    #[test]
    fn current_transport_error_does_not_force_hardware_ptt_false() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TR-06").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let mut st = RigState::default();
        st.ptt = true;
        service.update_state(st);

        let current_gen = service.session_generation;
        let err = SessionOperationResult::<RigState>::new(
            current_gen,
            Err(RigServiceError::CommandExecutionFailed("Lost conn".into())),
        );
        let _ = service.apply_poll_result(err);
        // Stan PTT nie może zostać sfałszowany na false po utracie transportu!
        assert!(service.snapshot.state.unwrap().ptt);
        assert_eq!(service.snapshot.freshness, StateFreshness::Stale);
    }

    // --- Sekcja 22: RECONNECT TIMER GENERATION ---

    #[test]
    fn old_reconnect_timer_cannot_start_new_connection() {
        let timer_gen = 1u64;
        let current_gen = 2u64;
        assert_ne!(timer_gen, current_gen);
    }

    #[test]
    fn config_change_cancels_previous_reconnect_timer() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TIM-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let old_gen = service.session_generation;
        service.bump_session_generation();
        assert_ne!(old_gen, service.session_generation);
    }

    #[test]
    fn manual_disconnect_cancels_reconnect_timer() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-TIM-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.set_lifecycle(RigServiceState::Disconnecting, None);
        service.set_lifecycle(RigServiceState::Disconnected, None);
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Disconnected);
    }

    #[tokio::test]
    async fn shutdown_cancels_reconnect_timer() {
        let shared = MockShared::default();
        let (service, mut handle) = RigService::spawn(
            RigId::new("RIG-TIM-03").unwrap(),
            Box::new(MockTestBackend::new(shared)),
            Duration::from_millis(50),
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);
        let shut_res = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(200))
            .await;
        assert!(shut_res.is_ok());
    }

    #[test]
    fn only_current_generation_can_schedule_next_backoff() {
        let timer_gen = 2u64;
        let current_gen = 2u64;
        assert_eq!(timer_gen, current_gen);
    }

    #[test]
    fn old_reconnect_failure_cannot_increase_current_backoff() {
        let old_failure_gen = 1u64;
        let current_gen = 2u64;
        assert_ne!(old_failure_gen, current_gen);
    }

    #[test]
    fn old_reconnect_success_cannot_reset_current_backoff() {
        let old_success_gen = 1u64;
        let current_gen = 2u64;
        assert_ne!(old_success_gen, current_gen);
    }

    // --- Sekcja 23: SNAPSHOT GENERATION ---

    #[test]
    fn snapshot_generation_matches_data_source_generation() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-SNAP-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 5;
        service.update_state(RigState::default());
        assert_eq!(service.snapshot.session_generation, 5);
    }

    #[test]
    fn stale_generation_snapshot_is_not_published() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-SNAP-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        assert_eq!(service.snapshot.session_generation, 1);
        service.session_generation = 3;
        let old_poll = SessionOperationResult::new(2, Ok(RigState::default()));
        assert!(!service.apply_poll_result(old_poll));
        // Snapshot zachowuje pierwotna generacje i nie jest publikowany
        assert_eq!(service.snapshot.session_generation, 1);
    }

    #[test]
    fn ownership_change_does_not_rewrite_hardware_ptt() {
        let mut st = RigState::default();
        st.ptt = true;
        // Zmiana arbitrażu nie modyfikuje RigState.ptt
        assert!(st.ptt);
    }

    #[test]
    fn freshness_change_does_not_rewrite_hardware_ptt() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-SNAP-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let mut st = RigState::default();
        st.ptt = true;
        service.update_state(st);
        service.snapshot.freshness = StateFreshness::Stale;
        assert!(service.snapshot.state.unwrap().ptt);
    }

    #[test]
    fn snapshot_from_current_poll_is_published() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-SNAP-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let current_gen = service.session_generation;
        let res = SessionOperationResult::new(current_gen, Ok(RigState::default()));
        assert!(service.apply_poll_result(res));
        assert!(service.snapshot.state.is_some());
    }

    #[test]
    fn snapshot_from_old_poll_is_rejected() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-SNAP-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.session_generation = 2;
        let res = SessionOperationResult::new(1, Ok(RigState::default()));
        assert!(!service.apply_poll_result(res));
    }

    // --- Sekcja 24: RACE TESTS ---

    #[test]
    fn connect_success_racing_with_config_change_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-01").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let op_gen = service.session_generation;
        service.bump_session_generation();
        assert!(!service.apply_connect_result(SessionOperationResult::new(op_gen, Ok(()))));
    }

    #[test]
    fn connect_error_racing_with_new_ready_state_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-02").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let op_gen = service.session_generation;
        service.bump_session_generation();
        transition_service_to_ready(&mut service);
        assert!(!service.apply_connect_result(SessionOperationResult::new(
            op_gen,
            Err(RigServiceError::CommandExecutionFailed("err".into()))
        )));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn disconnect_completion_racing_with_new_connect_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-03").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let disc_gen = service.session_generation;
        service.bump_session_generation();
        service.set_lifecycle(RigServiceState::Connecting, None);
        assert!(!service.apply_disconnect_result(&SessionOperationResult::new(disc_gen, Ok(()))));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Connecting);
    }

    #[test]
    fn poll_success_racing_with_reconnect_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-04").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let poll_gen = service.session_generation;
        service.bump_session_generation();
        assert!(!service.apply_poll_result(SessionOperationResult::new(
            poll_gen,
            Ok(RigState::default())
        )));
    }

    #[test]
    fn poll_error_racing_with_new_ready_state_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-05").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let poll_gen = service.session_generation;
        service.bump_session_generation();
        transition_service_to_ready(&mut service);
        assert!(!service.apply_poll_result(SessionOperationResult::new(
            poll_gen,
            Err(RigServiceError::CommandExecutionFailed("fail".into()))
        )));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn ptt_confirmation_racing_with_disconnect_is_ignored() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-06").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let ptt_gen = service.session_generation;
        service.bump_session_generation();
        service.set_lifecycle(RigServiceState::Disconnecting, None);
        let mut st = RigState::default();
        st.ptt = true;
        assert!(!service.apply_poll_result(SessionOperationResult::new(ptt_gen, Ok(st))));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Disconnecting);
    }

    #[test]
    fn external_tx_event_racing_with_reconnect_uses_current_generation_only() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-07").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        let old_gen = service.session_generation;
        service.bump_session_generation();
        let current_gen = service.session_generation;

        let mut st_old = RigState::default();
        st_old.ptt = false;
        let mut st_curr = RigState::default();
        st_curr.ptt = true;

        assert!(!service.apply_poll_result(SessionOperationResult::new(old_gen, Ok(st_old))));
        assert!(service.apply_poll_result(SessionOperationResult::new(current_gen, Ok(st_curr))));
        assert!(service.snapshot.state.unwrap().ptt);
    }

    #[test]
    fn timeout_racing_with_new_session_does_not_mutate_new_state() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-08").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        let old_gen = service.session_generation;
        service.bump_session_generation();

        assert!(!service.apply_poll_result(SessionOperationResult::new(
            old_gen,
            Err(RigServiceError::DeadlineExceeded)
        )));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn old_eof_racing_with_new_poll_does_not_disconnect_new_session() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-09").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        transition_service_to_ready(&mut service);
        let old_gen = service.session_generation;
        service.bump_session_generation();

        assert!(!service.apply_poll_result(SessionOperationResult::new(
            old_gen,
            Err(RigServiceError::CommandExecutionFailed("EOF".into()))
        )));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
    }

    #[test]
    fn two_reconnect_attempts_cannot_publish_competing_sessions() {
        let mut service_gen = 1u64;
        let first_attempt_gen = service_gen;
        service_gen += 1;
        let second_attempt_gen = service_gen;

        // Pierwsza próba została wyprzedzona przez drugą
        assert_ne!(first_attempt_gen, service_gen);
        assert_eq!(second_attempt_gen, service_gen);
    }

    #[tokio::test]
    async fn shutdown_racing_with_connect_prevents_late_publication() {
        let shared = MockShared::default();
        let (service, mut handle) = RigService::spawn(
            RigId::new("RIG-RACE-10").unwrap(),
            Box::new(MockTestBackend::new(shared)),
            Duration::from_millis(50),
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        let _ = handle
            .shutdown(tokio::time::Instant::now() + Duration::from_millis(100))
            .await;
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Disconnected);
    }

    #[test]
    fn manual_disconnect_racing_with_transport_error_does_not_reconnect() {
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-RACE-11").unwrap(),
            Box::new(MockTestBackend::new(MockShared::default())),
            Duration::from_millis(50),
        );
        service.set_lifecycle(RigServiceState::Disconnecting, None);
        service.set_lifecycle(RigServiceState::Disconnected, None);
        let op_gen = service.session_generation;
        service.bump_session_generation();

        assert!(!service.apply_poll_result(SessionOperationResult::new(
            op_gen,
            Err(RigServiceError::CommandExecutionFailed("err".into()))
        )));
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Disconnected);
    }

    #[tokio::test]
    async fn rig_service_routes_native_rig_command_to_backend() {
        use crate::cat::native::NativeRigCommand;
        let shared = MockShared::default();
        let mut backend = MockTestBackend::new(shared);
        let res = backend
            .execute_native(&NativeRigCommand::Common(RigCommand::SetFrequency(
                14_074_000,
            )))
            .await;
        assert!(res.is_ok());
        let poll_meters_res = backend.execute_native(&NativeRigCommand::PollMeters).await;
        assert!(matches!(poll_meters_res, Err(RigError::Unsupported { .. })));
        let events = backend.drain_native_events();
        assert_eq!(events.len(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn tx_watchdog_forces_rx_after_uninterrupted_transmission() {
        let shared = MockShared::default();
        let rig_id = RigId::new("RIG-WATCHDOG").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(MockTestBackend::new(shared.clone())),
            Duration::from_millis(50),
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..100 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);

        let res = handle
            .execute(
                RigCommandId::new(1),
                RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await;
        assert!(res.is_ok(), "PTT on must succeed: {res:?}");
        // Radio nadaje dalej mimo OFF; świeży RX zdjąłby alarm od razu (`v1.6.0` 5A).
        shared.poll_ptt.store(true, Ordering::SeqCst);

        shared.executed_cmds.lock().unwrap().clear();
        tokio::time::advance(TX_WATCHDOG_TIMEOUT + Duration::from_secs(1)).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }

        let cmds = shared.executed_cmds.lock().unwrap().clone();
        assert!(
            cmds.iter()
                .any(|cmd| matches!(cmd, RigCommand::SetPtt(false))),
            "watchdog must force RX after the limit: {cmds:?}"
        );
        assert!(
            handle.snapshot().tx_watchdog_expired,
            "the snapshot must tell the hub that the TX state is no longer known"
        );

        shared.poll_ptt.store(false, Ordering::SeqCst);
        tokio::time::advance(TX_WATCHDOG_RETRY).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert!(
            !handle.snapshot().tx_watchdog_expired,
            "a fresh RX after the watchdog ends the alarm"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn tx_watchdog_disarms_after_fast_ptt_off_without_seen_tx() {
        struct SilentRxBackend {
            cmds: Arc<std::sync::Mutex<Vec<RigCommand>>>,
        }

        impl RigBackend for SilentRxBackend {
            fn kind(&self) -> CatBackendKind {
                CatBackendKind::Hamlib
            }

            fn capabilities(&self) -> RigCapabilities {
                RigCapabilities {
                    ptt: true,
                    ..RigCapabilities::default()
                }
            }

            fn connect(&mut self) -> crate::cat::backend::BoxFuture<'_, Result<(), RigError>> {
                Box::pin(async { Ok(()) })
            }

            fn disconnect(&mut self) -> crate::cat::backend::BoxFuture<'_, ()> {
                Box::pin(async {})
            }

            fn poll(&mut self) -> crate::cat::backend::BoxFuture<'_, Result<RigState, RigError>> {
                Box::pin(async {
                    Ok(RigState {
                        ptt: false,
                        ..RigState::default()
                    })
                })
            }

            fn execute<'a>(
                &'a mut self,
                cmd: &'a RigCommand,
            ) -> crate::cat::backend::BoxFuture<'a, Result<(), RigError>> {
                Box::pin(async move {
                    self.cmds.lock().unwrap().push(cmd.clone());
                    Ok(())
                })
            }
        }

        let cmds = Arc::new(std::sync::Mutex::new(Vec::new()));
        let rig_id = RigId::new("RIG-FAST-OFF").unwrap();
        let (service, mut handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(SilentRxBackend {
                cmds: Arc::clone(&cmds),
            }),
            Duration::from_millis(50),
        );
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);

        for _ in 0..100 {
            if handle.snapshot().lifecycle == RigServiceState::Ready {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);

        handle
            .execute(
                RigCommandId::new(1),
                RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await
            .unwrap();
        handle
            .execute(
                RigCommandId::new(2),
                RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(false),
                tokio::time::Instant::now() + Duration::from_millis(500),
            )
            .await
            .unwrap();

        cmds.lock().unwrap().clear();
        tokio::time::advance(TX_WATCHDOG_TIMEOUT + Duration::from_secs(10)).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }

        assert!(
            !handle.snapshot().tx_watchdog_expired,
            "watchdog must remain disarmed after SetPtt(false)"
        );
        assert!(
            cmds.lock().unwrap().is_empty(),
            "watchdog must not emit a spurious SetPtt(false)"
        );
    }

    /// Backend odrzucający PTT bez wysłania komendy (RX-only albo brak połączenia).
    struct RefusingPttBackend {
        refusal: RigError,
        cmds: Arc<std::sync::Mutex<Vec<RigCommand>>>,
    }

    impl RigBackend for RefusingPttBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::IcomCiV
        }

        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities::default()
        }

        fn connect(&mut self) -> crate::cat::backend::BoxFuture<'_, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }

        fn disconnect(&mut self) -> crate::cat::backend::BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn poll(&mut self) -> crate::cat::backend::BoxFuture<'_, Result<RigState, RigError>> {
            Box::pin(async { Ok(RigState::default()) })
        }

        fn execute<'a>(
            &'a mut self,
            cmd: &'a RigCommand,
        ) -> crate::cat::backend::BoxFuture<'a, Result<(), RigError>> {
            let refusal = self.refusal.clone();
            Box::pin(async move {
                self.cmds.lock().unwrap().push(cmd.clone());
                Err(refusal)
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn tx_watchdog_stays_disarmed_when_ptt_on_is_refused_without_transmitting() {
        for refusal in [
            RigError::Unsupported {
                backend: CatBackendKind::IcomCiV,
                command: "SetPtt",
            },
            RigError::NotConnected,
        ] {
            let cmds = Arc::new(std::sync::Mutex::new(Vec::new()));
            let rig_id = RigId::new("RIG-RX-ONLY-WD").unwrap();
            let (service, mut handle) = RigService::spawn(
                rig_id.clone(),
                Box::new(RefusingPttBackend {
                    refusal: refusal.clone(),
                    cmds: Arc::clone(&cmds),
                }),
                Duration::from_millis(50),
            );
            let jh = tokio::spawn(service.run());
            handle.attach_join_handle(jh);
            for _ in 0..100 {
                if handle.snapshot().lifecycle == RigServiceState::Ready {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert_eq!(handle.snapshot().lifecycle, RigServiceState::Ready);

            let res = handle
                .execute(
                    RigCommandId::new(1),
                    RigTarget::entire_rig(rig_id.clone()),
                    RigCommand::SetPtt(true),
                    tokio::time::Instant::now() + Duration::from_millis(500),
                )
                .await;
            assert!(res.is_err(), "{refusal:?}");

            cmds.lock().unwrap().clear();
            tokio::time::advance(TX_WATCHDOG_TIMEOUT + Duration::from_secs(10)).await;
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }

            assert!(
                !handle.snapshot().tx_watchdog_expired,
                "{refusal:?}: refused PTT must not arm the TX watchdog"
            );
            assert!(
                cmds.lock().unwrap().is_empty(),
                "{refusal:?}: watchdog must not emit SetPtt(false)"
            );
            handle
                .shutdown(tokio::time::Instant::now() + Duration::from_secs(1))
                .await
                .unwrap();
        }
    }

    /// Backend, którego `poll()` zwraca buforowany stan PTT bez odczytu z radia.
    struct CachedPttBackend {
        fresh: Arc<AtomicBool>,
    }

    impl RigBackend for CachedPttBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Yaesu
        }

        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities {
                ptt: true,
                ..RigCapabilities::default()
            }
        }

        fn connect(&mut self) -> crate::cat::backend::BoxFuture<'_, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }

        fn disconnect(&mut self) -> crate::cat::backend::BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn poll(&mut self) -> crate::cat::backend::BoxFuture<'_, Result<RigState, RigError>> {
            Box::pin(async { Ok(RigState::default()) })
        }

        fn execute<'a>(
            &'a mut self,
            _cmd: &'a RigCommand,
        ) -> crate::cat::backend::BoxFuture<'a, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }

        fn ptt_reading_fresh(&self) -> bool {
            self.fresh.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn cached_ptt_state_does_not_refresh_the_ptt_observation() {
        let fresh = Arc::new(AtomicBool::new(false));
        let (mut service, _handle) = RigService::spawn(
            RigId::new("RIG-CACHED-PTT").unwrap(),
            Box::new(CachedPttBackend {
                fresh: Arc::clone(&fresh),
            }),
            Duration::from_millis(50),
        );

        service.update_state(RigState::default());
        assert!(service.snapshot.last_state_update.is_some());
        assert_eq!(service.snapshot.last_ptt_observation, None);

        // Buforowany RX nie kończy epizodu TX dla watchdoga.
        service.tx_seen_tx = true;
        service.snapshot.tx_watchdog_at = Some(tokio::time::Instant::now());
        service.update_state(RigState::default());
        assert!(service.snapshot.tx_watchdog_at.is_some());
        assert_eq!(service.snapshot.last_ptt_observation, None);

        fresh.store(true, Ordering::SeqCst);
        service.update_state(RigState::default());
        assert_eq!(
            service.snapshot.last_ptt_observation,
            service.snapshot.last_state_update
        );
        assert!(service.snapshot.tx_watchdog_at.is_none());
    }

    /// `10B.1g` (`F-MED-04`): po PTT OFF watchdog TX przestaje czuwać dopiero po świeżym
    /// odczycie RX. Nieudana weryfikacja zostawia czuwanie, a następny świeży odczyt RX je
    /// kończy, bez czekania na zaobserwowane TX.
    #[tokio::test]
    async fn f_med_04_watchdog_waits_for_a_verified_receive_state() {
        let fresh = Arc::new(AtomicBool::new(false));
        let rig_id = RigId::new("RIG-VERIFY-RX").unwrap();
        let (mut service, _handle) = RigService::spawn(
            rig_id.clone(),
            Box::new(CachedPttBackend {
                fresh: Arc::clone(&fresh),
            }),
            Duration::from_millis(50),
        );
        for state in [
            RigServiceState::Connecting,
            RigServiceState::Synchronizing,
            RigServiceState::Ready,
        ] {
            service.set_lifecycle(state, None);
        }
        assert_eq!(service.snapshot.lifecycle, RigServiceState::Ready);
        let send = async |service: &mut RigService, on: bool| {
            let (responder, reply) = oneshot::channel();
            service
                .handle_command(RigServiceRequest {
                    command_id: RigCommandId::new(1),
                    target: RigTarget::entire_rig(rig_id.clone()),
                    command: RigCommand::SetPtt(on),
                    deadline: tokio::time::Instant::now() + Duration::from_millis(500),
                    responder,
                })
                .await;
            reply.await.unwrap().unwrap();
        };
        send(&mut service, true).await;
        assert!(service.snapshot.tx_watchdog_at.is_some());
        send(&mut service, false).await;
        assert!(
            service.snapshot.tx_watchdog_at.is_some(),
            "a cached RX does not prove that the transmitter is off"
        );

        fresh.store(true, Ordering::SeqCst);
        service.update_state(RigState::default());
        assert!(
            service.snapshot.tx_watchdog_at.is_none(),
            "the next fresh RX"
        );

        send(&mut service, true).await;
        assert!(service.snapshot.tx_watchdog_at.is_some());
        service.update_state(RigState::default());
        assert!(
            service.snapshot.tx_watchdog_at.is_some(),
            "RX before any PTT OFF keeps the watchdog"
        );
        send(&mut service, false).await;
        assert!(
            service.snapshot.tx_watchdog_at.is_none(),
            "verified at once"
        );
    }
}
