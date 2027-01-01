// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Główny dyspozytor i koordynator stacji wieloradiowej ([`RigHub`]) (NATIVE-6A).
//!
//! Zarządza rejestrem sesji radiowych ([`BTreeMap<RigId, RigServiceHandle>`]),
//! deterministycznym routingiem poleceń ([`RoutedRigCommand`]), fokusami odbioru
//! i nadawania ([`ActiveRxTarget`], [`ActiveTxTarget`]), bezpiecznym arbitrem TX
//! ([`TxArbiter`]) oraz kontrolowanym, idempotentnym zamykaniem wszystkich sesji.
//!
//! # Kluczowe zasady:
//! - Brak `Box<dyn RigBackend>`, socketów czy transportów w `RigHub`.
//! - Brak niejawnego fallbacku routingu na pierwsze radio w rejestrze.
//! - Brak aliasowania VFO A/B ze slice FlexRadio.
//! - Całkowita izolacja awarii pojedynczej sesji radiowej.
//! - Gwarancja oczekiwania na wszystkie [`tokio::task::JoinHandle`] podczas shutdown.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::broadcast;

use crate::cat::rig::RigCommand;
use crate::cat::routing::{
    ActiveRxTarget, ActiveTxTarget, ReceiverId, RigCommandId, RigHubEvent, RigId, RigTarget,
    RoutedRigCommand, RoutedRigEvent, RoutingError,
};
use crate::cat::service::{
    RigServiceError, RigServiceHandle, RigServiceSnapshot, RigServiceState, TxWatchdogOutcome,
};
use crate::cat::tx_arbiter::{
    OperatorRxConfirmation, PttCommandOutcome, TxArbiter, TxArbiterError, TxArbiterState,
    TxUnknownReason,
};
use crate::cat::tx_insight::{
    TxInsight, TxJournal, TxJournalKind, TxReading, TxUnknownInfo, UnknownEpisode,
};
use crate::cat::tx_stop::{
    PttOffTicket, StationStop, StopCwTicket, TX_STOP_SETTLE_LIMIT, TxPermit, TxStopBoard,
};

/// Maksymalna liczba zdarzeń buforowanych w globalnej magistrali huba.
pub const MAX_HUB_EVENT_QUEUE: usize = 256;

/// Maksymalna dopuszczalna liczba oczekujących asynchronicznych żądań w hubie.
pub const MAX_PENDING_HUB_COMMANDS: usize = 64;

/// Niezależny snapshot stanu całego [`RigHub`] i wszystkich zarejestrowanych sesji.
#[derive(Debug, Clone, PartialEq)]
pub struct RigHubSnapshot {
    /// Snapshoty poszczególnych sesji radiowych w stabilnej kolejności kluczy [`RigId`].
    pub rigs: BTreeMap<RigId, RigServiceSnapshot>,
    /// Aktualny cel odbiorczy (Active RX), o ile skonfigurowany.
    pub active_rx: Option<RigTarget>,
    /// Aktualny cel nadawczy (Active TX), o ile skonfigurowany.
    pub active_tx: Option<RigTarget>,
    /// Stan arbitra nadawania TX.
    pub tx_state: TxArbiterState,
    /// Czy hub znajduje się w trakcie procedury shutdown.
    pub shutting_down: bool,
    /// Pobyt w `Unknown` i dziennik nadawania (`3.14`).
    pub tx: TxInsight,
}

/// Błędy operacyjne węzła sterowania wieloradiowego [`RigHub`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RigHubError {
    /// Błąd routingu lub adresowania celu.
    Routing(RoutingError),
    /// Błąd wykonania zwrócony przez usługę sesji radiowej.
    Service(RigServiceError),
    /// Błąd arbitrażu nadawania TX.
    TxArbiter(TxArbiterError),
    /// Sesja o podanym identyfikatorze już istnieje w hubie.
    RigAlreadyExists(RigId),
    /// Wskazana sesja radiowa nie została odnaleziona w rejestrze.
    RigNotFound(RigId),
    /// Próba wykonania operacji na aktywnym RX, gdy cel nie został ustawiony.
    ActiveRxNotConfigured,
    /// Próba wykonania operacji na aktywnym TX, gdy cel nie został ustawiony.
    ActiveTxNotConfigured,
    /// Zmiana celu Active TX na inne radio jest zablokowana w trakcie trwania nadawania (stan Owned).
    CannotChangeActiveTxWhileOwned {
        /// Radio aktualnie posiadające nadajnik.
        current_owner: RigId,
        /// Żądane nowe radio docelowe.
        requested_rig: RigId,
    },
    /// Przekroczono dopuszczalny limit czasu operacji w hubie.
    Timeout,
    /// Przepełnienie kolejki żądań huba.
    QueueFull,
    /// Hub jest w trakcie zamykania (shutdown) i odrzuca nowe polecenia.
    HubShuttingDown,
    /// Błąd w trakcie procedury shutdown.
    ShutdownError(String),
    /// Żądanie nadawania unieważnione przez późniejsze `PTT OFF` tego radia.
    CancelledByPttOff,
}

impl fmt::Display for RigHubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Routing(e) => write!(f, "błąd routingu: {e}"),
            Self::Service(e) => write!(f, "błąd usługi sesji: {e}"),
            Self::TxArbiter(e) => write!(f, "błąd arbitrażu TX: {e}"),
            Self::RigAlreadyExists(id) => write!(f, "radio '{id}' jest już zarejestrowane w hubie"),
            Self::RigNotFound(id) => write!(f, "radio '{id}' nie zostało odnalezione w hubie"),
            Self::ActiveRxNotConfigured => {
                write!(f, "aktywny cel odbiorczy (Active RX) nie jest ustawiony")
            }
            Self::ActiveTxNotConfigured => {
                write!(f, "aktywny cel nadawczy (Active TX) nie jest ustawiony")
            }
            Self::CannotChangeActiveTxWhileOwned {
                current_owner,
                requested_rig,
            } => write!(
                f,
                "nie można zmienić celu TX na '{requested_rig}': radio '{current_owner}' aktualnie nadaje (Owned)"
            ),
            Self::Timeout => write!(f, "przekroczono limit czasu operacji w hubie"),
            Self::QueueFull => write!(f, "kolejka operacji huba jest przepełniona"),
            Self::HubShuttingDown => {
                write!(f, "RigHub jest w trakcie wyłączania (HubShuttingDown)")
            }
            Self::ShutdownError(msg) => write!(f, "błąd zamykania huba: {msg}"),
            Self::CancelledByPttOff => write!(f, "anulowane przez PTT OFF"),
        }
    }
}

impl std::error::Error for RigHubError {}

impl From<RoutingError> for RigHubError {
    fn from(e: RoutingError) -> Self {
        Self::Routing(e)
    }
}

impl From<RigServiceError> for RigHubError {
    fn from(e: RigServiceError) -> Self {
        Self::Service(e)
    }
}

impl From<TxArbiterError> for RigHubError {
    fn from(e: TxArbiterError) -> Self {
        Self::TxArbiter(e)
    }
}

/// Strażnik RAII rejestracji identyfikatora polecenia w puli oczekujących żądań huba.
///
/// Usuwa identyfikator w destruktorze `Drop`, zapobiegając wyciekom ID w przypadku
/// pomyślnego zakończenia, błędu wykonania, timeoutu, zamknięcia kanału, anulowania future (cancellation) lub paniki.
#[derive(Debug)]
pub struct PendingCommandGuard {
    id: RigCommandId,
    registry: Arc<StdMutex<BTreeSet<RigCommandId>>>,
}

impl PendingCommandGuard {
    /// Tworzy nowego strażnika rejestracji identyfikatora polecenia.
    pub fn new(id: RigCommandId, registry: Arc<StdMutex<BTreeSet<RigCommandId>>>) -> Self {
        Self { id, registry }
    }

    /// Identyfikator zarejestrowanego polecenia.
    pub fn id(&self) -> RigCommandId {
        self.id
    }
}

impl Drop for PendingCommandGuard {
    fn drop(&mut self) {
        let mut pending = self
            .registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.remove(&self.id);
    }
}

/// Centralny zarządca sesji radiowych i arbitrażu nadawania.
pub struct RigHub {
    services: BTreeMap<RigId, RigServiceHandle>,
    active_rx: Option<ActiveRxTarget>,
    active_tx: Option<ActiveTxTarget>,
    tx_arbiter: TxArbiter,
    event_tx: broadcast::Sender<RoutedRigEvent>,
    next_cmd_counter: AtomicU64,
    pending_commands: Arc<StdMutex<BTreeSet<RigCommandId>>>,
    shutting_down: bool,
    /// Ostatnia prędkość CW przyjęta przez każde radio (`SetCwSpeed`); wyznacza czas
    /// dzierżawy TX dla tekstu `SendCw`.
    cw_wpm: BTreeMap<RigId, u8>,
    /// Najwolniejsze tempo, którym radio mogło nadawać podczas trwającej dzierżawy CW: według
    /// niego liczony jest jej koniec.
    cw_slowest: Option<(RigId, u8)>,
    /// Kto trzyma dzierżawę CW arbitra: tekst z huba, klucz lokalny albo oba.
    cw_shares: CwShares,
    /// Zatrzymania tekstów, na których wynik nikt już nie czeka: sprawdza je hub.
    abandoned_cw: BTreeMap<RigId, StopCwTicket>,
    /// Zatrzaski `PTT OFF` wszystkich radii, dostępne także bez blokady huba.
    tx_stop: Arc<TxStopBoard>,
    /// Bieżący pobyt arbitra w `Unknown`.
    unknown: Option<UnknownEpisode>,
    /// Sesja radia, w której potwierdzono trwające nadawanie. Po ponownym połączeniu radio
    /// może już odbierać.
    owned_session: Option<u64>,
    tx_journal: TxJournal,
}

/// Prędkość przyjmowana do wyliczenia dzierżawy CW, gdy radio nie potwierdziło jeszcze
/// żadnego `SetCwSpeed`. Najwolniejsza obsługiwana prędkość daje najdłuższą (bezpieczną)
/// dzierżawę: radio wolniejsze niż założenie nie wyjdzie spod blokady w trakcie nadawania.
pub const CW_LEASE_FALLBACK_WPM: u8 = crate::cat::morse::MIN_WPM;

/// Zapas dzierżawy CW, jeden na całe nadawanie: opóźnienie radia przed kluczowaniem i po nim.
const CW_LEASE_MARGIN: Duration = Duration::from_secs(2);

/// Kto kluczuje CW pod dzierżawą arbitra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CwSource {
    /// Tekst `SendCw` w buforze radia: o jego końcu mówi sesja radia.
    Hub,
    /// Klucz lokalny (WinKeyer, DTR/RTS, klucz Hamlib): sesja radia nic o nim nie wie.
    Local,
}

/// Część dzierżawy CW, którą trzyma jedno źródło.
#[derive(Debug, Clone)]
struct CwShare {
    rig_id: RigId,
    since: tokio::time::Instant,
    until: tokio::time::Instant,
    /// Numer ostatniego tekstu: dla huba numer unieważnień radia, dla klucza kolejny numer
    /// dzierżawy. Koniec, który dotyczy tylko wcześniejszych tekstów, tej części nie kończy.
    text: u64,
}

/// Podział dzierżawy CW między tekst z huba i klucz lokalny.
///
/// Arbiter ma jedną dzierżawę radia i nie wie, kto ją trzyma. Koniec jednego źródła nie może
/// zdjąć blokady, której potrzebuje drugie.
#[derive(Debug, Default)]
struct CwShares {
    hub: Option<CwShare>,
    local: Option<CwShare>,
    /// Ostatnie zatrzymanie po limicie czasu, z którego wynikł już stan `Unknown` albo które
    /// rozstrzygnął operator: chwila pierwszego OFF. Drugi raz stanu nie zmienia.
    settled_stops: BTreeMap<RigId, tokio::time::Instant>,
}

impl CwShares {
    fn slot(&mut self, source: CwSource) -> &mut Option<CwShare> {
        match source {
            CwSource::Hub => &mut self.hub,
            CwSource::Local => &mut self.local,
        }
    }

    /// Trwająca część dzierżawy wskazanego radia.
    fn live(&self, source: CwSource, rig_id: &RigId) -> Option<&CwShare> {
        match source {
            CwSource::Hub => self.hub.as_ref(),
            CwSource::Local => self.local.as_ref(),
        }
        .filter(|share| share.rig_id == *rig_id && share.until > tokio::time::Instant::now())
    }

    /// Zapisuje, że `source` kluczuje jeszcze przez `remaining`.
    fn begin(&mut self, source: CwSource, rig_id: &RigId, remaining: Duration, text: u64) {
        let now = tokio::time::Instant::now();
        let since = self.live(source, rig_id).map_or(now, |share| share.since);
        *self.slot(source) = Some(CwShare {
            rig_id: rig_id.clone(),
            since,
            until: now + remaining,
            text,
        });
    }

    /// Czy ostatni tekst `source` jest późniejszy niż te, których dotyczy `covered`.
    fn has_later_text(
        &self,
        source: CwSource,
        rig_id: &RigId,
        covered: impl Fn(u64) -> bool,
    ) -> bool {
        self.live(source, rig_id)
            .is_some_and(|share| !covered(share.text))
    }

    /// Reszta nadawania potrwa co najmniej `remaining`. Nigdy go nie skraca.
    fn stretch(&mut self, source: CwSource, rig_id: &RigId, remaining: Duration) {
        if self.live(source, rig_id).is_some()
            && let Some(share) = self.slot(source)
        {
            share.until = share.until.max(tokio::time::Instant::now() + remaining);
        }
    }

    fn remaining(&self, source: CwSource, rig_id: &RigId) -> Option<Duration> {
        self.live(source, rig_id).map(|share| {
            share
                .until
                .saturating_duration_since(tokio::time::Instant::now())
        })
    }

    fn end(&mut self, source: CwSource, rig_id: &RigId) {
        self.slot(source).take_if(|share| share.rig_id == *rig_id);
    }
}

impl Default for RigHub {
    fn default() -> Self {
        Self::new()
    }
}

/// Przejście arbitra w toku (`Requesting` albo `Releasing`), prowadzone przez jedno zadanie.
///
/// Zadanie można porzucić w każdym miejscu oczekiwania (`F-LOW-05`). Jeżeli arbiter nie dostał
/// wtedy wyniku, nikt już go nie poda: stan jest `Unknown`, a do radia idzie `PTT OFF`.
struct TxTransition<'a> {
    hub: &'a mut RigHub,
    rig_id: RigId,
}

impl<'a> TxTransition<'a> {
    fn new(hub: &'a mut RigHub, rig_id: &RigId) -> Self {
        Self {
            hub,
            rig_id: rig_id.clone(),
        }
    }
}

impl Drop for TxTransition<'_> {
    fn drop(&mut self) {
        let unfinished = matches!(
            self.hub.tx_arbiter.state(),
            TxArbiterState::Requesting { rig_id, .. } | TxArbiterState::Releasing { rig_id, .. }
                if *rig_id == self.rig_id
        );
        if unfinished {
            self.hub
                .switch_off_unconfirmed(&self.rig_id, TxUnknownReason::UnconfirmedState);
            self.hub.announce_tx(&self.rig_id, None);
        }
    }
}

/// Tekst CW w drodze do radia. Zgłaszający może porzucić zadanie, zanim radio odpowie: wtedy
/// do radia idzie `StopCw`, a dzierżawa trwa, dopóki radio go nie wykona.
struct CwSending<'a> {
    hub: &'a mut RigHub,
    rig_id: RigId,
    command_id: RigCommandId,
    answered: bool,
}

impl Drop for CwSending<'_> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        let line = self.hub.tx_stop.line(&self.rig_id);
        let not_sent = line.is_some_and(|line| line.withdraw(self.command_id));
        let stop = self.hub.tx_stop.request_stop_cw(&self.rig_id);
        if let Some(stop) = stop.filter(|_| !not_sent) {
            self.hub.abandoned_cw.insert(self.rig_id.clone(), stop);
        }
    }
}

impl RigHub {
    /// Tworzy nowy pusty węzeł [`RigHub`].
    pub fn new() -> Self {
        let (event_tx, _event_rx) = broadcast::channel(MAX_HUB_EVENT_QUEUE);
        Self {
            services: BTreeMap::new(),
            active_rx: None,
            active_tx: None,
            tx_arbiter: TxArbiter::new(),
            event_tx,
            next_cmd_counter: AtomicU64::new(1),
            pending_commands: Arc::new(StdMutex::new(BTreeSet::new())),
            shutting_down: false,
            cw_wpm: BTreeMap::new(),
            cw_slowest: None,
            cw_shares: CwShares::default(),
            abandoned_cw: BTreeMap::new(),
            tx_stop: Arc::default(),
            unknown: None,
            owned_session: None,
            tx_journal: TxJournal::default(),
        }
    }

    /// Zatrzaski `PTT OFF` stacji: droga, która nie czeka na blokadę huba (`3.1`).
    pub fn tx_stop(&self) -> &Arc<TxStopBoard> {
        &self.tx_stop
    }

    /// Publikuje stan arbitra dla zatrzasków, żeby OFF mogło go sprawdzić bez huba.
    fn publish_tx(&self) {
        self.tx_stop
            .publish(self.tx_arbiter.state(), self.tx_arbiter.cw_lease_rig());
    }

    /// Zaczyna albo kończy opis pobytu w `Unknown`. Ponowne wejście w `Unknown` tego samego
    /// radia (nieudane OFF) to nadal ten sam pobyt.
    fn track_unknown(&mut self) {
        match self.tx_arbiter.state() {
            TxArbiterState::Unknown { rig_id, .. } => {
                if self
                    .unknown
                    .as_ref()
                    .is_none_or(|now| now.rig_id != *rig_id)
                {
                    self.unknown = Some(UnknownEpisode::new(rig_id.clone()));
                }
            }
            _ => self.unknown = None,
        }
    }

    /// Radia, które w stanie `Unknown` mogą nadawać: wskazane albo każdy nadajnik stacji.
    fn suspects(&self, episode: &UnknownEpisode) -> BTreeSet<RigId> {
        episode.rig_id.as_ref().map_or_else(
            || {
                self.services
                    .iter()
                    .filter(|(_, handle)| handle.snapshot().capabilities.ptt)
                    .map(|(rig_id, _)| rig_id.clone())
                    .collect()
            },
            |rig_id| BTreeSet::from([rig_id.clone()]),
        )
    }

    /// Opis pobytu w `Unknown` dla okna.
    fn unknown_info(&self) -> Option<TxUnknownInfo> {
        let episode = self.unknown.as_ref()?;
        Some(TxUnknownInfo {
            since: episode.since,
            since_utc: episode.since_utc,
            generation: self.tx_arbiter.generation(),
            suspects: self
                .suspects(episode)
                .iter()
                .map(|rig_id| {
                    let session = self.services.get(rig_id).map(RigServiceHandle::snapshot);
                    episode.suspect(rig_id, session.as_ref())
                })
                .collect(),
        })
    }

    /// Radio mogło zacząć nadawać i nikt tego nie potwierdził: stan jest `Unknown`, a `PTT OFF`
    /// wychodzi od razu, bez czekania na limit czasu nadawania. `Idle` da dopiero odczyt po OFF.
    fn switch_off_unconfirmed(&mut self, rig_id: &RigId, reason: TxUnknownReason) {
        self.tx_arbiter.set_unknown(Some(rig_id.clone()), reason);
        self.track_unknown();
        self.publish_tx();
        let ticket = self.tx_stop.force_off(rig_id);
        if let Some(episode) = &mut self.unknown {
            episode
                .off_tried
                .insert(rig_id.clone(), ticket.requested_at());
        }
    }

    /// Ogłasza zmianę stanu arbitra: zatrzaskom i subskrybentom zdarzeń.
    fn announce_tx(&mut self, rig_id: &RigId, receiver: Option<&ReceiverId>) {
        self.track_unknown();
        self.publish_tx();
        let _ = self.event_tx.send(RoutedRigEvent::new(
            rig_id.clone(),
            receiver.cloned(),
            RigHubEvent::TxArbiterStateChanged(self.tx_arbiter.state().clone()),
        ));
    }

    /// Generuje kolejny unikalny, monotoniczny identyfikator polecenia [`RigCommandId`],
    /// rejestrując go w puli oczekujących żądań oraz pomijając aktywne ID przy wraparound (ETAP 8).
    pub fn next_command_id(&self) -> RigCommandId {
        let mut pending = self
            .pending_commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            let val = self.next_cmd_counter.fetch_add(1, Ordering::Relaxed);
            if let Some(id) = RigCommandId::from_u64(val)
                && !pending.contains(&id)
            {
                if pending.len() < MAX_PENDING_HUB_COMMANDS {
                    pending.insert(id);
                }
                return id;
            }
            // Wraparound 0 pomijany automatycznie
        }
    }

    /// Zwraca liczbę aktualnie oczekujących poleceń w rejestrze huba.
    pub fn pending_command_count(&self) -> usize {
        self.pending_commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Oznacza polecenie jako ukończone, zwalniając identyfikator z rejestru oczekujących.
    pub fn complete_command(&self, id: RigCommandId) {
        let mut pending = self
            .pending_commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.remove(&id);
    }

    /// Sprawdza, czy polecenie o danym ID znajduje się w rejestrze oczekujących huba.
    pub fn is_command_pending(&self, id: RigCommandId) -> bool {
        self.pending_commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&id)
    }

    /// Rejestruje identyfikator polecenia i zwraca strażnika RAII gwarantującego usunięcie ID przy wyjściu z zakresu.
    pub fn register_pending(&self, id: RigCommandId) -> PendingCommandGuard {
        {
            let mut pending = self
                .pending_commands
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if pending.len() < MAX_PENDING_HUB_COMMANDS {
                pending.insert(id);
            }
        }
        PendingCommandGuard::new(id, Arc::clone(&self.pending_commands))
    }

    /// Zwraca liczbę zarejestrowanych sesji radiowych.
    pub fn rig_count(&self) -> usize {
        self.services.len()
    }

    /// Sprawdza, czy radio o danym identyfikatorze jest zarejestrowane.
    pub fn contains_rig(&self, rig_id: &RigId) -> bool {
        self.services.contains_key(rig_id)
    }

    /// Rejestruje nową sesję radiową w hubie.
    ///
    /// # Błędy
    /// Zwraca [`RigHubError::RigAlreadyExists`], jeśli radio o danym `RigId` jest już zarejestrowane.
    pub fn register_rig(
        &mut self,
        rig_id: RigId,
        handle: RigServiceHandle,
    ) -> Result<(), RigHubError> {
        if self.shutting_down {
            return Err(RigHubError::HubShuttingDown);
        }

        if self.services.contains_key(&rig_id) {
            return Err(RigHubError::RigAlreadyExists(rig_id));
        }

        let _ = self.event_tx.send(RoutedRigEvent::new(
            rig_id.clone(),
            None,
            RigHubEvent::RigRegistered,
        ));

        self.tx_stop.add(
            rig_id.clone(),
            Arc::clone(handle.tx_stop()),
            handle.snapshot().capabilities.ptt,
        );
        self.services.insert(rig_id, handle);
        Ok(())
    }

    /// Rejestruje usługę sesji radiowej pobierając `RigId` bezpośrednio z uchwytu.
    pub fn register_service(&mut self, handle: RigServiceHandle) -> Result<(), RigHubError> {
        let rig_id = handle.rig_id().clone();
        self.register_rig(rig_id, handle)
    }

    /// Wyrejestrowuje i zatrzymuje usługę sesji radiowej o danym `RigId`.
    pub async fn unregister_service(&mut self, rig_id: &RigId) -> Result<(), RigHubError> {
        self.remove_rig(rig_id, Duration::from_secs(5)).await
    }

    /// Zwraca listę wszystkich zarejestrowanych identyfikatorów radiowych.
    pub fn registered_rig_ids(&self) -> Vec<RigId> {
        self.services.keys().cloned().collect()
    }

    /// Usuwa sesję radiową z huba z wykonaniem jej kontrolowanego rozłączenia.
    ///
    /// Automatycznie unieważnia cele Active RX / Active TX wskazujące usuwane radio
    /// oraz przełącza [`TxArbiter`] w stan `Unknown`, jeżeli usuwana sesja brała udział w nadawaniu.
    pub async fn remove_rig(
        &mut self,
        rig_id: &RigId,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let mut handle = self
            .services
            .remove(rig_id)
            .ok_or_else(|| RigHubError::RigNotFound(rig_id.clone()))?;

        // 1. Unieważnij cele, jeśli wskazywały usuwane radio
        if let Some(ref rx) = self.active_rx
            && rx.rig_id() == rig_id
        {
            self.active_rx = None;
            let _ = self.event_tx.send(RoutedRigEvent::new(
                rig_id.clone(),
                None,
                RigHubEvent::ActiveRxChanged(None),
            ));
        }

        if let Some(ref tx) = self.active_tx
            && tx.rig_id() == rig_id
        {
            self.active_tx = None;
            let _ = self.event_tx.send(RoutedRigEvent::new(
                rig_id.clone(),
                None,
                RigHubEvent::ActiveTxChanged(None),
            ));
        }

        // 2. Jeśli usuwane radio może być w stanie TX/CW (aktywne, oczekujące lub Unknown),
        // wyślij awaryjne StopCw / SetPtt(false) przed zatrzymaniem sesji.
        let deadline = tokio::time::Instant::now() + timeout;
        let has_cw_lease = self.tx_arbiter.cw_lease_rig() == Some(rig_id);
        let needs_tx_release = self.tx_arbiter.emergency_release_target().as_ref() == Some(rig_id)
            || self.tx_arbiter.requires_broadcast_emergency_release()
            || has_cw_lease
            || handle.snapshot().state.as_ref().is_some_and(|s| s.ptt);
        if needs_tx_release {
            let now = tokio::time::Instant::now();
            let release_deadline = if deadline > now {
                now + (deadline - now).min(Duration::from_millis(1000))
            } else {
                now
            };
            if has_cw_lease {
                let cmd_id = self.next_command_id();
                let _ = handle
                    .execute(
                        cmd_id,
                        RigTarget::rig_only(rig_id.clone()),
                        RigCommand::StopCw,
                        release_deadline,
                    )
                    .await;
                self.cw_shares.end(CwSource::Hub, rig_id);
                self.cw_shares.end(CwSource::Local, rig_id);
                self.tx_arbiter.end_cw(rig_id);
            }
            if handle.snapshot().capabilities.ptt
                || self.tx_arbiter.emergency_release_target().as_ref() == Some(rig_id)
            {
                let cmd_id = self.next_command_id();
                let _ = handle
                    .execute(
                        cmd_id,
                        RigTarget::rig_only(rig_id.clone()),
                        RigCommand::SetPtt(false),
                        release_deadline,
                    )
                    .await;
            }
        }

        self.cw_wpm.remove(rig_id);
        self.cw_shares.settled_stops.remove(rig_id);

        // 3. Jeśli usunięte radio brało udział w procedurze TX, ustaw Unknown
        self.tx_arbiter
            .handle_session_failure(rig_id, "sesja radiowa została usunięta z RigHub");

        self.tx_stop.remove(rig_id);
        self.publish_tx();

        // 4. Kontrolowane zatrzymanie taska sesji
        let shutdown_res = handle.shutdown(deadline).await;

        let _ = self.event_tx.send(RoutedRigEvent::new(
            rig_id.clone(),
            None,
            RigHubEvent::RigRemoved,
        ));

        shutdown_res.map_err(RigHubError::Service)
    }

    /// Ustawia aktywny cel odbiorczy (Active RX).
    ///
    /// Weryfikuje istnienie radia w rejestrze. Nie wysyła żadnych komend sterujących do radia.
    pub fn set_active_rx_target(&mut self, target: RigTarget) -> Result<(), RigHubError> {
        if self.shutting_down {
            return Err(RigHubError::HubShuttingDown);
        }

        if !self.services.contains_key(&target.rig_id) {
            return Err(RigHubError::RigNotFound(target.rig_id));
        }

        let new_target = target.clone();
        self.active_rx = Some(ActiveRxTarget::new(target.clone()));
        let _ = self.event_tx.send(RoutedRigEvent::new(
            target.rig_id,
            target.receiver_id,
            RigHubEvent::ActiveRxChanged(Some(new_target)),
        ));

        Ok(())
    }

    /// Ustawia aktywny cel nadawczy (Active TX).
    ///
    /// # Zasady bezpieczeństwa:
    /// - Jeżeli arbiter nadawania znajduje się w stanie `Requesting`, `Owned` lub `Releasing`
    ///   z innym radiem albo inne radio kluczuje CW (aktywna dzierżawa), zmiana celu jest
    ///   natychmiast odrzucana z błędem [`RigHubError::CannotChangeActiveTxWhileOwned`].
    /// - Zmiana celu nadawczego nigdy samoczynnie nie załącza PTT ani nie wysyła komend do radia.
    pub fn set_active_tx_target(&mut self, target: RigTarget) -> Result<(), RigHubError> {
        if self.shutting_down {
            return Err(RigHubError::HubShuttingDown);
        }

        if !self.services.contains_key(&target.rig_id) {
            return Err(RigHubError::RigNotFound(target.rig_id));
        }

        // Blokada zmiany celu TX w trakcie trwającej procedury nadawania (żądanie,
        // nadawanie, zwalnianie) oraz kluczowania CW innego radia.
        if let Some(owner) = self.tx_in_progress_rig()
            && owner != &target.rig_id
        {
            return Err(RigHubError::CannotChangeActiveTxWhileOwned {
                current_owner: owner.clone(),
                requested_rig: target.rig_id,
            });
        }

        let new_target = target.clone();
        self.active_tx = Some(ActiveTxTarget::new(target.clone()));
        let _ = self.event_tx.send(RoutedRigEvent::new(
            target.rig_id,
            target.receiver_id,
            RigHubEvent::ActiveTxChanged(Some(new_target)),
        ));

        Ok(())
    }

    /// Radio zaangażowane w nadawanie: stan `Requesting`/`Owned`/`Releasing` arbitra albo
    /// aktywna dzierżawa CW.
    fn tx_in_progress_rig(&self) -> Option<&RigId> {
        self.tx_arbiter
            .active_target()
            .or_else(|| self.tx_arbiter.cw_lease_rig())
    }

    /// Czyści aktywny cel odbiorczy (Active RX).
    pub fn clear_active_rx_target(&mut self) {
        self.active_rx = None;
        let _ = self.event_tx.send(RoutedRigEvent::new(
            RigId::hub(),
            None,
            RigHubEvent::ActiveRxChanged(None),
        ));
    }

    /// Czyści aktywny cel nadawczy (Active TX).
    ///
    /// # Błędy
    /// Zwraca błąd, jeżeli trwa procedura nadawania (`Requesting`, `Owned`, `Releasing`)
    /// albo kluczowanie CW.
    pub fn clear_active_tx_target(&mut self) -> Result<(), RigHubError> {
        if let Some(owner) = self.tx_in_progress_rig() {
            return Err(RigHubError::CannotChangeActiveTxWhileOwned {
                current_owner: owner.clone(),
                requested_rig: RigId::none(),
            });
        }
        self.active_tx = None;
        let _ = self.event_tx.send(RoutedRigEvent::new(
            RigId::hub(),
            None,
            RigHubEvent::ActiveTxChanged(None),
        ));
        Ok(())
    }

    /// Referencja do aktualnego celu Active RX.
    pub fn active_rx_target(&self) -> Option<&ActiveRxTarget> {
        self.active_rx.as_ref()
    }

    /// Referencja do aktualnego celu Active TX.
    pub fn active_tx_target(&self) -> Option<&ActiveTxTarget> {
        self.active_tx.as_ref()
    }

    /// Referencja do aktualnego stanu arbitra TX.
    pub fn tx_arbiter(&self) -> &TxArbiter {
        &self.tx_arbiter
    }

    /// Mutowalna referencja do arbitra TX (np. dla zaawansowanego sterowania lub testów).
    pub fn tx_arbiter_mut(&mut self) -> &mut TxArbiter {
        &mut self.tx_arbiter
    }

    /// Mutowalna referencja do arbitra TX w celach testowych.
    pub fn tx_arbiter_mut_for_test(&mut self) -> &mut TxArbiter {
        &mut self.tx_arbiter
    }

    /// Zwraca subskrypcję globalnego strumienia zdarzeń huba.
    pub fn subscribe_events(&self) -> broadcast::Receiver<RoutedRigEvent> {
        self.event_tx.subscribe()
    }

    /// Deterministyczne wykonanie polecenia zaadresowanego z uwzględnieniem podanego timeoutu.
    pub async fn execute_routed(
        &mut self,
        cmd: RoutedRigCommand,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let mut cmd = cmd;
        cmd.deadline = tokio::time::Instant::now() + timeout;
        self.route_command(cmd).await
    }

    /// Wykonuje polecenie na radiu wskazanym przez [`ActiveRxTarget`].
    pub async fn execute_on_active_rx(
        &mut self,
        command: RigCommand,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let target = self
            .active_rx
            .as_ref()
            .map(|t| t.target().clone())
            .ok_or(RigHubError::ActiveRxNotConfigured)?;

        let command_id = self.next_command_id();
        let deadline = tokio::time::Instant::now() + timeout;
        let routed = RoutedRigCommand::new(command_id, target, command, deadline);
        self.route_command(routed).await
    }

    /// Wykonuje polecenie na radiu wskazanym przez [`ActiveTxTarget`].
    pub async fn execute_on_active_tx(
        &mut self,
        command: RigCommand,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let target = self
            .active_tx
            .as_ref()
            .map(|t| t.target().clone())
            .ok_or(RigHubError::ActiveTxNotConfigured)?;

        let command_id = self.next_command_id();
        let deadline = tokio::time::Instant::now() + timeout;
        let routed = RoutedRigCommand::new(command_id, target, command, deadline);
        self.route_command(routed).await
    }

    /// Sprawdza stan zdrowia sesji radiowych powiązanych z arbitrem TX i przełącza arbiter w `Unknown` w razie awarii.
    pub fn poll_service_health(&mut self) {
        self.track_unknown();
        for (rig_id, handle) in &self.services {
            if let Some(stop) = handle.snapshot().tx_watchdog_stop {
                self.tx_journal.follow_watchdog(rig_id, &stop);
            }
        }
        self.publish_tx();
        if let Some(target) = self.tx_arbiter.active_target().cloned()
            && let Some(handle) = self.services.get(&target)
        {
            let snap = handle.snapshot();
            if snap.lifecycle == RigServiceState::Failed {
                let err_msg = snap
                    .last_error
                    .unwrap_or_else(|| "awaria usługi sesji radiowej".to_string());
                self.tx_arbiter.handle_session_failure(&target, &err_msg);
                self.announce_tx(&target, None);
                return;
            }
        }
        self.settle_cw();
        self.settle_abandoned_cw();
        self.settle_watchdog();
        self.settle_reconnected();
        self.settle_after_off();
    }

    /// Uzgadnia dzierżawę CW z radiem, które dostało tekst przez hub.
    ///
    /// Zatrzymanie po limicie czasu, którego radio nie potwierdziło, daje `Unknown`, tak samo
    /// jak przy PTT: raz i tylko wtedy, gdy przerwało ten tekst. Tekst kończy wykonane `StopCw`
    /// albo radio, które już odbiera. Klucza lokalnego nic z tego nie dotyczy.
    fn settle_cw(&mut self) {
        let Some(rig_id) = self.tx_arbiter.cw_lease_rig().cloned() else {
            return;
        };
        let Some(since) = self
            .cw_shares
            .live(CwSource::Hub, &rig_id)
            .map(|share| share.since)
        else {
            return;
        };
        let Some(handle) = self.services.get(&rig_id) else {
            return;
        };
        let stop = handle.snapshot().tx_watchdog_stop;
        let over = handle.tx_stop().take_cw_over();
        let unsettled = stop.filter(|stop| {
            !matches!(stop.outcome, TxWatchdogOutcome::ReceiveConfirmed(_))
                && stop.at >= since
                && self.cw_shares.settled_stops.get(&rig_id) != Some(&stop.at)
        });
        if let Some(stop) = unsettled {
            let idle = self.tx_arbiter.is_idle();
            // PTT tego radia też zatrzymał ten limit, a jego `Unknown` mówi już to samo.
            let known = match self.tx_arbiter.state() {
                TxArbiterState::Owned { rig_id: rig, .. }
                | TxArbiterState::Unknown {
                    rig_id: Some(rig), ..
                } => *rig == rig_id,
                _ => false,
            };
            if idle || known {
                self.cw_shares.settled_stops.insert(rig_id.clone(), stop.at);
            }
            if idle {
                self.tx_arbiter
                    .set_unknown(Some(rig_id.clone()), TxUnknownReason::UnconfirmedState);
                self.announce_tx(&rig_id, None);
            }
        }
        if over {
            self.end_cw_share(CwSource::Hub, &rig_id);
        }
    }

    /// Porzucony tekst, którego radio nie zatrzymało, mógł nie dobiec końca: stan jest `Unknown`,
    /// a do radia idzie `PTT OFF`, tak samo jak po niejasnym błędzie tekstu.
    fn settle_abandoned_cw(&mut self) {
        let services = &self.services;
        self.abandoned_cw
            .retain(|rig_id, _| services.contains_key(rig_id));
        let failed: Vec<RigId> = self
            .abandoned_cw
            .iter()
            .filter(|(_, stop)| {
                stop.outcome().is_some_and(|result| {
                    !matches!(result, Ok(()) | Err(RigServiceError::Unsupported(_)))
                })
            })
            .map(|(rig_id, _)| rig_id.clone())
            .collect();
        self.abandoned_cw.retain(|_, stop| stop.outcome().is_none());
        for rig_id in failed {
            if self.tx_arbiter.is_idle() {
                self.switch_off_unconfirmed(&rig_id, TxUnknownReason::UnconfirmedState);
                self.announce_tx(&rig_id, None);
            }
        }
    }

    /// Kończy część dzierżawy CW, którą trzyma `source`. Drugie radio pozostaje zablokowane,
    /// dopóki na tym samym radiu kluczuje drugie źródło.
    fn end_cw_share(&mut self, source: CwSource, rig_id: &RigId) {
        self.cw_shares.end(source, rig_id);
        let other = match source {
            CwSource::Hub => CwSource::Local,
            CwSource::Local => CwSource::Hub,
        };
        let left = self.cw_shares.remaining(other, rig_id);
        match (left, self.tx_arbiter.cw_lease_remaining()) {
            // Dzierżawa sumowała czasy obu źródeł: zostaje czas tego, które kluczuje dalej.
            (Some(left), Some(total)) if self.tx_arbiter.cw_lease_rig() == Some(rig_id) => {
                self.tx_arbiter.undo_cw(rig_id, total.saturating_sub(left));
            }
            _ => self.tx_arbiter.end_cw(rig_id),
        }
        self.publish_tx();
    }

    /// Łącze padło podczas nadawania i wróciło: arbiter uzgadnia się z radiem.
    ///
    /// Świeży odczyt „odbiera” kończy nadawanie. Odczyt „nadaje” albo jego brak nie mówi, kto
    /// teraz nadaje: stan jest `Unknown`, a do radia idzie OFF.
    fn settle_reconnected(&mut self) {
        let TxArbiterState::Owned { rig_id, .. } = self.tx_arbiter.state() else {
            self.owned_session = None;
            return;
        };
        let (rig_id, Some(session)) = (rig_id.clone(), self.owned_session) else {
            return;
        };
        let Some(snapshot) = self.services.get(&rig_id).map(RigServiceHandle::snapshot) else {
            return;
        };
        if snapshot.lifecycle != RigServiceState::Ready || snapshot.session_generation == session {
            return;
        }
        let receiving = snapshot.last_ptt_observation.is_some()
            && snapshot.state.as_ref().is_some_and(|state| !state.ptt);
        if !receiving || !self.end_confirmed(&rig_id) {
            self.switch_off_unconfirmed(&rig_id, TxUnknownReason::TransportLoss);
        }
        self.owned_session = None;
        self.announce_tx(&rig_id, None);
    }

    /// `Unknown` wskazanego radia kończy świeży odczyt „odbiera” wykonany po OFF, które radio
    /// na pewno dostało w tym stanie.
    fn settle_after_off(&mut self) {
        let TxArbiterState::Unknown {
            rig_id: Some(rig_id),
            ..
        } = self.tx_arbiter.state()
        else {
            return;
        };
        let rig_id = rig_id.clone();
        let (Some(since), Some(handle)) =
            (self.tx_arbiter.unknown_since(), self.services.get(&rig_id))
        else {
            return;
        };
        let snapshot = handle.snapshot();
        let off_done = handle.tx_stop().off_done_at().filter(|at| *at >= since);
        let reading = snapshot
            .last_ptt_observation
            .filter(|at| off_done.is_some_and(|off| *at >= off));
        if snapshot.lifecycle == RigServiceState::Ready
            && reading.is_some()
            && snapshot.state.as_ref().is_some_and(|state| !state.ptt)
            && self
                .tx_arbiter
                .resync_with_fresh_audit(&rig_id, true, reading)
                .is_ok()
        {
            self.announce_tx(&rig_id, None);
        }
    }

    /// Kończy nadawanie, o którym świeży odczyt powiedział, że już go nie ma.
    fn end_confirmed(&mut self, rig_id: &RigId) -> bool {
        let command_id = self.next_command_id();
        self.tx_arbiter
            .begin_release(rig_id, command_id)
            .and_then(|()| {
                self.tx_arbiter.apply_ptt_outcome(
                    rig_id,
                    command_id,
                    PttCommandOutcome::ConfirmedRx,
                )
            })
            .is_ok()
    }

    /// Uzgadnia arbiter z watchdogiem TX, który wysłał OFF poza hubem.
    ///
    /// Świeży RX po OFF watchdoga kończy nadawanie w `Idle`, tak samo jak zwykłe zwolnienie.
    /// Dopóki go nie ma, stan jest `Unknown`.
    fn settle_watchdog(&mut self) {
        let (rig_id, owned) = match self.tx_arbiter.state() {
            TxArbiterState::Owned { rig_id, .. } => (rig_id.clone(), true),
            TxArbiterState::Unknown {
                rig_id: Some(rig_id),
                ..
            } => (rig_id.clone(), false),
            _ => return,
        };
        let Some(stop) = self
            .services
            .get(&rig_id)
            .and_then(|handle| handle.snapshot().tx_watchdog_stop)
        else {
            return;
        };
        let receiving = match stop.outcome {
            TxWatchdogOutcome::ReceiveConfirmed(at) => Some(at),
            TxWatchdogOutcome::Pending | TxWatchdogOutcome::Exhausted => None,
        };
        let settled = if owned && receiving.is_some() {
            self.end_confirmed(&rig_id)
        } else if owned {
            self.tx_arbiter
                .set_unknown(Some(rig_id.clone()), TxUnknownReason::UnconfirmedState);
            true
        } else {
            // `Unknown` zdejmuje tylko odczyt wykonany po wejściu w ten stan.
            receiving >= self.tx_arbiter.unknown_since()
                && self
                    .tx_arbiter
                    .resync_with_fresh_audit(&rig_id, true, receiving)
                    .is_ok()
        };
        if settled {
            self.announce_tx(&rig_id, None);
        }
    }

    /// Bezpieczne żądanie załączenia PTT na wskazanym radiu.
    ///
    /// Wykonuje pełną produkcyjną ścieżkę autoryzacji i potwierdzenia:
    /// RigHub::request_tx -> TxArbiter::Requesting -> RigService -> RigBackend::execute_routed(SetPtt(true))
    /// -> ACK transportu -> polling/status backendu -> potwierdzony TX -> ConfirmedTx -> TxArbiter::Owned
    pub async fn request_tx(
        &mut self,
        target_rig: &RigId,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let cmd_id = self.next_command_id();
        let deadline = tokio::time::Instant::now() + timeout;
        let routed = RoutedRigCommand::new(
            cmd_id,
            RigTarget::rig_only(target_rig.clone()),
            RigCommand::SetPtt(true),
            deadline,
        );
        self.route_command(routed).await
    }

    /// Jak [`Self::request_tx`], z prawem do ON zapamiętanym w chwili zgłoszenia.
    pub(crate) async fn request_tx_permitted(
        &mut self,
        target_rig: &RigId,
        permit: TxPermit,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let routed = RoutedRigCommand::with_timeout(
            self.next_command_id(),
            RigTarget::rig_only(target_rig.clone()),
            RigCommand::SetPtt(true),
            timeout,
        );
        self.route_permitted(routed, Some(permit)).await
    }

    /// Bezpieczne żądanie wyłączenia PTT na wskazanym radiu.
    ///
    /// Wykonuje pełną produkcyjną ścieżkę zwalniania i potwierdzenia:
    /// RigHub::release_tx -> TxArbiter::Releasing -> RigService -> RigBackend::execute_routed(SetPtt(false))
    /// -> ACK transportu -> polling/status backendu -> potwierdzony RX -> ConfirmedRx -> TxArbiter::Idle
    pub async fn release_tx(
        &mut self,
        target_rig: &RigId,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        let cmd_id = self.next_command_id();
        let deadline = tokio::time::Instant::now() + timeout;
        let routed = RoutedRigCommand::new(
            cmd_id,
            RigTarget::rig_only(target_rig.clone()),
            RigCommand::SetPtt(false),
            deadline,
        );
        self.route_command(routed).await
    }

    /// Deterministyczny routing polecenia do wskazanej sesji radiowej z uwzględnieniem arbitrażu TX.
    ///
    /// # Zasady routingu:
    /// - Brak niejawnego fallbacku na pierwsze radio w mapie.
    /// - Brak kierowania komend nadawczych na cel odbiorczy i na odwrót.
    /// - Komenda `SetPtt(true)` przechodzi dwufazową autoryzację w [`TxArbiter`].
    /// - ON, które mogło dojść do radia i nie zostało potwierdzone, daje [`TxArbiterState::Unknown`]
    ///   i od razu `PTT OFF`. ON nie jest ponawiane.
    /// - `SetPtt(false)` i `StopCw` idą zatrzaskiem radia ([`TxStopBoard`]), poza kolejką poleceń.
    pub async fn route_command(&mut self, cmd: RoutedRigCommand) -> Result<(), RigHubError> {
        self.route_permitted(cmd, None).await
    }

    /// Jak [`Self::route_command`]; `permit` to prawo do nadawania z chwili zgłoszenia
    /// polecenia. Bez niego prawo powstaje teraz.
    pub(crate) async fn route_permitted(
        &mut self,
        cmd: RoutedRigCommand,
        permit: Option<TxPermit>,
    ) -> Result<(), RigHubError> {
        self.poll_service_health();
        if self.shutting_down {
            return Err(RigHubError::HubShuttingDown);
        }

        let _pending_guard = self.register_pending(cmd.command_id);
        let target_rig = cmd.target.rig_id.clone();
        let handle = self
            .services
            .get(&target_rig)
            .ok_or_else(|| RigHubError::RigNotFound(target_rig.clone()))?;

        // 1. Walidacja odbiornika i unikanie błędnych aliasów VFO/Slice
        if let Some(ref rx) = cmd.target.receiver_id {
            let snap = handle.snapshot();
            if rx.is_slice() && !snap.capabilities.split && snap.capabilities.vfo {
                // Tradycyjny backend VFO jednokanałowy nie obsługuje slice
                return Err(RigHubError::Routing(RoutingError::Unsupported {
                    rig_id: target_rig,
                    operation: format!(
                        "odbiornik slice '{rx}' nie jest obsługiwany przez tradycyjny backend"
                    ),
                }));
            }
        }

        // 2. Obsługa arbitrażu nadawania PTT
        match cmd.command {
            RigCommand::SetPtt(true) => {
                let permit = permit.unwrap_or_else(|| self.tx_stop.permit_ptt(&target_rig));
                self.key_tx(cmd, &permit).await
            }
            RigCommand::SetPtt(false) => {
                let ticket = self.tx_stop.request_off(&target_rig);
                let receiver = cmd.target.receiver_id;
                self.finish_release(&target_rig, receiver, cmd.command_id, ticket, cmd.deadline)
                    .await
            }
            RigCommand::SendCw(text) => {
                // Tekst CW kluczuje nadajnik (enkoder radia sam przechodzi na TX): dzierżawa
                // w arbitrze blokuje jednocześnie PTT i kluczowanie z innego radia. Dzierżawa
                // wygasa po szacowanym czasie nadania z prędkością ustawioną w radiu, więc
                // awaria klucza nie blokuje stacji. Odbiornik bez nadajnika nie dostaje
                // tekstu i nie bierze dzierżawy.
                if !handle.snapshot().capabilities.ptt {
                    return Err(RigHubError::Service(RigServiceError::Unsupported(format!(
                        "radio '{target_rig}' nie ma nadajnika: SendCw odrzucone"
                    ))));
                }
                let permit = permit.unwrap_or_else(|| self.tx_stop.permit_cw(&target_rig));
                if !permit.is_current() {
                    return Err(RigHubError::CancelledByPttOff);
                }
                let command = RigCommand::SendCw(text);
                self.key_cw(cmd.command_id, cmd.target, command, cmd.deadline, &permit)
                    .await
            }
            RigCommand::StopCw => {
                let result = handle
                    .execute(cmd.command_id, cmd.target, RigCommand::StopCw, cmd.deadline)
                    .await;
                // `StopCw`, którego radio nie wykonało, nie odblokowuje drugiego radia: tekst
                // może trwać do końca, a sesja ponowi zatrzymanie po powrocie łącza.
                if matches!(result, Ok(()) | Err(RigServiceError::Unsupported(_))) {
                    self.end_cw_share(CwSource::Hub, &target_rig);
                }
                result.map_err(RigHubError::Service)
            }
            RigCommand::SetCwSpeed(wpm) => {
                // Wolniejsze tempo radio mogło przyjąć także wtedy, gdy nie odpowie, a reszta
                // tekstu z bufora trwa wtedy dłużej. Szybsze niczego nie skraca.
                let pace = self.cw_pace(&target_rig);
                if wpm < pace && self.tx_arbiter.cw_lease_rig() == Some(&target_rig) {
                    let now = tokio::time::Instant::now();
                    self.slow_cw(&target_rig, now, pace, wpm);
                    self.cw_slowest = Some((target_rig.clone(), wpm));
                }
                let handle = self
                    .services
                    .get(&target_rig)
                    .ok_or_else(|| RigHubError::RigNotFound(target_rig.clone()))?;
                let result = handle
                    .execute(
                        cmd.command_id,
                        cmd.target,
                        RigCommand::SetCwSpeed(wpm),
                        cmd.deadline,
                    )
                    .await;
                if result.is_ok() || wpm < self.cw_wpm_for(&target_rig) {
                    self.cw_wpm.insert(target_rig, wpm);
                }
                result.map_err(RigHubError::Service)
            }
            // Wspólna zapora dla wszystkich dróg (`F-LOW-06`): sterownik zamieniłby taką wartość
            // na inną, na przykład nieskończoność na pełną moc.
            RigCommand::SetPower(watts) if !watts.is_finite() || watts < 0.0 => {
                Err(RigHubError::Routing(RoutingError::Unsupported {
                    rig_id: target_rig,
                    operation: format!("SetPower({watts})"),
                }))
            }
            other_cmd => {
                // Komendy niemutujące PTT są przesyłane bezpośrednio do sesji
                handle
                    .execute(cmd.command_id, cmd.target, other_cmd, cmd.deadline)
                    .await
                    .map_err(RigHubError::Service)
            }
        }
    }

    /// Przekazuje radiu tekst CW pod dzierżawą na cały jego czas.
    ///
    /// Błąd, przy którym tekst mógł dojść do radia, kończy się tak samo jak niepotwierdzone ON:
    /// `StopCw` i `PTT OFF` od razu, a stan jest `Unknown`, dopóki radio nie odbiera.
    async fn key_cw(
        &mut self,
        command_id: RigCommandId,
        target: RigTarget,
        command: RigCommand,
        deadline: tokio::time::Instant,
        permit: &TxPermit,
    ) -> Result<(), RigHubError> {
        let rig_id = target.rig_id.clone();
        let RigCommand::SendCw(text) = &command else {
            return Ok(());
        };
        let pace = self.cw_pace(&rig_id);
        let duration = crate::cat::morse::estimated_duration(text, pace);
        let earlier_texts = self.cw_shares.hub.clone();
        let duration = self.begin_cw_share(CwSource::Hub, &rig_id, duration, permit.cw_epoch())?;
        self.cw_slowest = Some((rig_id.clone(), pace));
        let mut sending = CwSending {
            hub: self,
            rig_id: rig_id.clone(),
            command_id,
            answered: false,
        };
        let result = match sending.hub.services.get(&rig_id) {
            Some(handle) => {
                handle
                    .execute_permitted(command_id, target, command, deadline, Some(permit))
                    .await
            }
            None => Err(RigServiceError::Disconnected),
        };
        sending.answered = true;
        let hub = &mut *sending.hub;
        let Err(error) = result else {
            return Ok(());
        };
        let not_sent = match &error {
            RigServiceError::QueueFull
            | RigServiceError::Unsupported(_)
            | RigServiceError::NotReady(_)
            | RigServiceError::ExternalTransmitActive
            | RigServiceError::CancelledByRelease { sent: false } => true,
            RigServiceError::DeadlineExceeded => hub
                .tx_stop
                .line(&rig_id)
                .is_some_and(|line| line.withdraw(command_id)),
            _ => false,
        };
        if not_sent {
            hub.cw_shares.hub = earlier_texts;
            hub.tx_arbiter.undo_cw(&rig_id, duration);
            hub.publish_tx();
        } else if matches!(error, RigServiceError::CancelledByRelease { .. }) {
            // Zatrzymanie, które przerwało tekst, już wyszło do radia.
            hub.settle_cw();
        } else {
            let _ = hub.tx_stop.request_stop_cw(&rig_id);
            let reason = match &error {
                RigServiceError::DeadlineExceeded => TxUnknownReason::Timeout,
                other => TxUnknownReason::BackendError(other.to_string()),
            };
            hub.switch_off_unconfirmed(&rig_id, reason);
            hub.announce_tx(&rig_id, None);
        }
        Err(match error {
            RigServiceError::CancelledByRelease { .. } => RigHubError::CancelledByPttOff,
            RigServiceError::ExternalTransmitActive => {
                RigHubError::TxArbiter(TxArbiterError::ExternalTransmitActive { rig_id })
            }
            other => RigHubError::Service(other),
        })
    }

    /// Bierze dzierżawę CW na tekst, który trwa `duration`, i zwraca czas, o który ją wydłużył:
    /// pierwszy tekst każdego źródła dostaje zapas.
    fn begin_cw_share(
        &mut self,
        source: CwSource,
        rig_id: &RigId,
        duration: Duration,
        text: u64,
    ) -> Result<Duration, TxArbiterError> {
        let duration = if self.cw_shares.live(source, rig_id).is_some() {
            duration
        } else {
            duration + CW_LEASE_MARGIN
        };
        if self.tx_arbiter.cw_lease_rig() != Some(rig_id) {
            self.cw_slowest = None;
        }
        self.tx_arbiter.begin_cw(rig_id, duration)?;
        // Radio może nadawać oba teksty z jednego bufora, więc ten kończy się po tamtym.
        let total = self.tx_arbiter.cw_lease_remaining().unwrap_or(duration);
        self.cw_shares.begin(source, rig_id, total, text);
        self.publish_tx();
        Ok(duration)
    }

    /// Załącza nadawanie: `Idle -> Requesting -> Owned`, dokładnie jedna komenda do radia.
    async fn key_tx(
        &mut self,
        cmd: RoutedRigCommand,
        permit: &TxPermit,
    ) -> Result<(), RigHubError> {
        let target_rig = cmd.target.rig_id.clone();
        let receiver = cmd.target.receiver_id.clone();
        let handle = self
            .services
            .get(&target_rig)
            .ok_or_else(|| RigHubError::RigNotFound(target_rig.clone()))?;
        let request_start = tokio::time::Instant::now();

        // Późniejsze OFF unieważniło to żądanie, zanim doszło do huba.
        if !permit.is_current() {
            return Err(RigHubError::CancelledByPttOff);
        }

        // Krok 0: Weryfikacja czy radio nie nadaje już zewnętrznie (External TX)
        let snap = handle.snapshot();
        if snap.state.as_ref().is_some_and(|s| s.ptt) && !self.tx_arbiter.is_owned_by(&target_rig) {
            return Err(RigHubError::TxArbiter(
                TxArbiterError::ExternalTransmitActive { rig_id: target_rig },
            ));
        }
        let pre_generation = snap.state_generation;

        // Krok 1: Weryfikacja arbitrażu (Idle -> Requesting)
        self.tx_arbiter
            .begin_request(target_rig.clone(), cmd.command_id)?;
        if !self.tx_stop.begin_on(permit, self.tx_arbiter.state()) {
            self.tx_arbiter
                .reject_request(&target_rig, cmd.command_id)?;
            return Err(RigHubError::CancelledByPttOff);
        }
        self.announce_tx(&target_rig, receiver.as_ref());
        // Od tej chwili porzucenie zadania w dowolnym miejscu daje `Unknown` i OFF.
        let tx = TxTransition::new(self, &target_rig);
        let hub = &mut *tx.hub;
        let handle = hub
            .services
            .get(&target_rig)
            .ok_or_else(|| RigHubError::RigNotFound(target_rig.clone()))?;

        // Krok 2: Wysłanie dokładnie jednej komendy do wybranego backendu
        let exec_res = handle
            .execute_permitted(
                cmd.command_id,
                cmd.target,
                RigCommand::SetPtt(true),
                cmd.deadline,
                Some(permit),
            )
            .await;

        let error = match exec_res {
            // OFF przyszło, gdy ON było już w drodze: wynik ON nie może dać `Owned`.
            Ok(()) | Err(RigServiceError::CancelledByRelease { sent: true })
                if !permit.is_current() =>
            {
                let settled = handle
                    .tx_stop()
                    .wait_last_off(tokio::time::Instant::now() + TX_STOP_SETTLE_LIMIT)
                    .await;
                let receiving =
                    settled.is_ok_and(|off| off.result.is_ok() && off.rx_confirmed_at.is_some());
                if receiving {
                    hub.tx_arbiter.cancel_requesting(&target_rig)?;
                } else {
                    hub.tx_arbiter
                        .set_unknown(Some(target_rig.clone()), TxUnknownReason::ReleaseTimeout);
                }
                RigHubError::CancelledByPttOff
            }
            Ok(()) => {
                // Krok 3a: Weryfikacja czy stan po komendzie to fizycznie potwierdzony stan TX
                let snap = handle.snapshot();
                let is_target_rig = snap.rig_id == target_rig;
                let confirmed_tx = snap.state.as_ref().is_some_and(|s| s.ptt);
                let is_fresh = snap
                    .last_ptt_observation
                    .is_some_and(|t| t >= request_start)
                    && snap.state_generation > pre_generation;

                if is_target_rig && confirmed_tx && is_fresh {
                    hub.tx_arbiter.apply_ptt_outcome(
                        &target_rig,
                        cmd.command_id,
                        PttCommandOutcome::ConfirmedTx,
                    )?;
                    hub.owned_session = Some(snap.session_generation);
                    hub.announce_tx(&target_rig, receiver.as_ref());
                    return Ok(());
                }
                hub.switch_off_unconfirmed(&target_rig, TxUnknownReason::UnconfirmedState);
                RigHubError::TxArbiter(TxArbiterError::StateUnknown {
                    reason: TxUnknownReason::UnconfirmedState,
                })
            }
            // Nic nie trafiło do radia: sesja bez łącza, nadawanie z mikrofonu, przepełniona
            // kolejka, odbiornik bez nadajnika, ON unieważnione przed wysłaniem albo wycofane
            // z kolejki. Żądanie wraca do `Idle`, a OFF nie wychodzi: przerwałoby nadawanie
            // zaczęte z radia.
            Err(
                error @ (RigServiceError::QueueFull
                | RigServiceError::Unsupported(_)
                | RigServiceError::NotReady(_)
                | RigServiceError::ExternalTransmitActive
                | RigServiceError::CancelledByRelease { sent: false }),
            ) => {
                let _ = hub.tx_arbiter.apply_ptt_outcome(
                    &target_rig,
                    cmd.command_id,
                    PttCommandOutcome::Rejected,
                );
                match error {
                    RigServiceError::CancelledByRelease { .. } => RigHubError::CancelledByPttOff,
                    other => RigHubError::Service(other),
                }
            }
            Err(RigServiceError::DeadlineExceeded) => {
                if handle.tx_stop().withdraw(cmd.command_id) {
                    let _ = hub.tx_arbiter.apply_ptt_outcome(
                        &target_rig,
                        cmd.command_id,
                        PttCommandOutcome::Rejected,
                    );
                } else {
                    // Krok 3b: Timeout prowadzi do bezpiecznego stanu Unknown (brak retry!)
                    hub.switch_off_unconfirmed(&target_rig, TxUnknownReason::Timeout);
                }
                RigHubError::Service(RigServiceError::DeadlineExceeded)
            }
            Err(RigServiceError::ResponseChannelClosed | RigServiceError::ServiceShuttingDown) => {
                // Krok 3c: Zamknięcie kanału prowadzi do Unknown
                hub.switch_off_unconfirmed(&target_rig, TxUnknownReason::ChannelClosed);
                RigHubError::Service(RigServiceError::ResponseChannelClosed)
            }
            Err(e) => {
                // Krok 3d: Błąd wykonania PTT pozostawia niejednoznaczny stan nadajnika -> Unknown (brak retry!)
                hub.switch_off_unconfirmed(
                    &target_rig,
                    TxUnknownReason::BackendError(e.to_string()),
                );
                RigHubError::Service(e)
            }
        };
        hub.announce_tx(&target_rig, receiver.as_ref());
        Err(error)
    }

    /// Uzgadnia stan arbitra po `PTT OFF`, które zatrzask już przekazał do radia.
    ///
    /// Zwolnienie właściciela przechodzi `Owned -> Releasing -> Idle`. Jeżeli arbiter nie ma
    /// właściciela, lecz nadajnik może być załączony (`Requesting`/`Releasing`/`Unknown`),
    /// OFF jest awaryjne i nie zmienia stanu maszyny poza anulowaniem oczekującego żądania
    /// i resynchronizacją z `Unknown` po świeżym RX. `Idle` nadaje tylko odczyt RX wykonany
    /// po OFF; wszystko inne kończy się `Unknown`.
    pub(crate) async fn finish_release(
        &mut self,
        target_rig: &RigId,
        receiver: Option<ReceiverId>,
        command_id: RigCommandId,
        mut ticket: PttOffTicket,
        deadline: tokio::time::Instant,
    ) -> Result<(), RigHubError> {
        self.track_unknown();
        if let Some(episode) = &mut self.unknown
            && episode.rig_id.as_ref().is_none_or(|rig| rig == target_rig)
            && ticket.requested_at() >= episode.since
        {
            episode
                .off_tried
                .insert(target_rig.clone(), ticket.requested_at());
        }
        if !self.services.contains_key(target_rig) {
            return Err(RigHubError::RigNotFound(target_rig.clone()));
        }
        // Po tym OFF zaczęło się już nowe ON: jego stan nie należy do tego żądania.
        if self.tx_stop.newer_on_started(&ticket) {
            return if ticket.had_effect() {
                Ok(())
            } else {
                Err(RigHubError::TxArbiter(TxArbiterError::NotOwner {
                    rig_id: target_rig.clone(),
                    owner: self.tx_arbiter.current_owner().cloned(),
                }))
            };
        }

        match self.tx_arbiter.begin_release(target_rig, command_id) {
            Ok(()) => {}
            Err(_) if self.tx_arbiter.is_idle() && ticket.had_effect() => return Ok(()),
            Err(error) => {
                if !self.tx_arbiter.allows_emergency_release(target_rig) {
                    return Err(error.into());
                }
            }
        }
        self.announce_tx(target_rig, receiver.as_ref());
        let tx = TxTransition::new(self, target_rig);
        let hub = &mut *tx.hub;

        // Zatrzask nie widział tego radia jako nadającego, a arbiter widzi: OFF wychodzi teraz.
        if !ticket.is_latched() {
            ticket = hub.tx_stop.force_off(target_rig);
        }
        let mut outcome = ticket.wait(deadline).await;
        // Odczyt RX sprzed wejścia w `Unknown` nie zdejmuje blokady: jeszcze jedno OFF.
        if let (Ok(report), Some(unknown_since)) = (&outcome, hub.unknown_since())
            && report.rx_confirmed_at.is_some_and(|at| at < unknown_since)
        {
            outcome = hub.tx_stop.force_off(target_rig).wait(deadline).await;
        }

        let failure =
            match outcome.and_then(|report| report.result.map(|()| report.rx_confirmed_at)) {
                Ok(rx_confirmed_at) => {
                    let settled = hub.settle_release(target_rig, rx_confirmed_at);
                    hub.announce_tx(target_rig, receiver.as_ref());
                    return settled;
                }
                Err(RigServiceError::ServiceShuttingDown) => RigServiceError::ResponseChannelClosed,
                Err(error) => error,
            };
        let reason = if failure == RigServiceError::ResponseChannelClosed {
            TxUnknownReason::ChannelClosed
        } else {
            TxUnknownReason::ReleaseTimeout
        };
        // Milczenie jednego radia nie mówi nic o pozostałych: stan bez wskazanego radia
        // zostaje stanem całej stacji.
        let suspect =
            (!hub.tx_arbiter.requires_broadcast_emergency_release()).then(|| target_rig.clone());
        hub.tx_arbiter.set_unknown(suspect, reason);
        hub.announce_tx(target_rig, receiver.as_ref());
        Err(RigHubError::Service(failure))
    }

    /// Chwila wejścia w `Unknown`, o ile arbiter jest w tym stanie.
    fn unknown_since(&self) -> Option<tokio::time::Instant> {
        self.tx_arbiter
            .is_unknown()
            .then(|| self.tx_arbiter.unknown_since())
            .flatten()
    }

    /// Stan arbitra po wykonanym OFF: `Idle` tylko po świeżym odczycie RX, inaczej `Unknown`.
    fn settle_release(
        &mut self,
        target_rig: &RigId,
        rx_confirmed_at: Option<tokio::time::Instant>,
    ) -> Result<(), RigHubError> {
        let receiving = rx_confirmed_at.is_some();
        match self.tx_arbiter.state() {
            // Także zwolnienie zaczęte wcześniej i niedokończone (`F-LOW-05`): rozstrzyga je
            // ten sam odczyt.
            TxArbiterState::Releasing {
                command_id: started,
                ..
            } => {
                let command_id = *started;
                let outcome = if receiving {
                    PttCommandOutcome::ConfirmedRx
                } else {
                    PttCommandOutcome::Unconfirmed
                };
                self.tx_arbiter
                    .apply_ptt_outcome(target_rig, command_id, outcome)?;
                Ok(())
            }
            TxArbiterState::Requesting { .. } if receiving => {
                self.tx_arbiter.cancel_requesting(target_rig)?;
                Ok(())
            }
            TxArbiterState::Unknown { .. } if receiving => {
                self.tx_arbiter
                    .resync_with_fresh_audit(target_rig, true, rx_confirmed_at)?;
                Ok(())
            }
            TxArbiterState::Unknown { .. } => Err(TxUnknownReason::ReleaseTimeout),
            _ => {
                self.tx_arbiter
                    .set_unknown(Some(target_rig.clone()), TxUnknownReason::ReleaseTimeout);
                Err(TxUnknownReason::ReleaseTimeout)
            }
        }
        .map_err(|reason| RigHubError::TxArbiter(TxArbiterError::StateUnknown { reason }))
    }

    /// Kończy dzierżawę tekstu CW po `StopCw`, które radio wykonało. Po nieudanym radio może
    /// nadawać dalej, więc dzierżawa trwa do końca tekstu. Klucza lokalnego `StopCw` nie
    /// zatrzymuje, więc jego dzierżawa zostaje. Tekst zgłoszony po tym `StopCw` też zostaje: radio
    /// właśnie go nadaje.
    pub(crate) async fn finish_stop_cw(
        &mut self,
        rig_id: &RigId,
        ticket: &StopCwTicket,
        deadline: tokio::time::Instant,
    ) -> Result<(), RigHubError> {
        let line = self
            .tx_stop
            .line(rig_id)
            .ok_or_else(|| RigHubError::RigNotFound(rig_id.clone()))?;
        ticket.wait(deadline).await.map_err(RigHubError::Service)?;
        let later =
            (self.cw_shares).has_later_text(CwSource::Hub, rig_id, |text| ticket.covers(text));
        if ticket.is_for(&line) && !later {
            self.end_cw_share(CwSource::Hub, rig_id);
        }
        Ok(())
    }

    /// Zdejmuje blokadę TX decyzją operatora, który sprawdził radio (`3.14`).
    ///
    /// Odrzuca ją, gdy radio nie dostało jeszcze OFF w tym stanie, gdy odczyt po OFF mówi TX,
    /// gdy stan zmienił się od chwili, którą operator widział, albo gdy wskazano inne radio.
    /// Radio, które jednak odpowiedziało RX, zdejmuje blokadę zwykłą drogą, bez decyzji
    /// operatora. Potwierdzenie nie zmienia `state.ptt` ani konfiguracji.
    ///
    /// Zwraca radia, które zwolniła decyzja operatora.
    pub fn confirm_receive_by_operator(
        &mut self,
        confirmation: &OperatorRxConfirmation,
    ) -> Result<BTreeSet<RigId>, RigHubError> {
        if self.shutting_down {
            return Err(RigHubError::HubShuttingDown);
        }
        self.track_unknown();
        let info = self.unknown_info();
        let suspects = info.as_ref().map_or(&[][..], |info| &info.suspects);
        for rig in suspects {
            if matches!(rig.reading, TxReading::Transmit(_)) {
                return Err(TxArbiterError::ExternalTransmitActive {
                    rig_id: rig.rig_id.clone(),
                }
                .into());
            }
            if !rig.off_tried {
                return Err(TxArbiterError::ResyncFailed(format!(
                    "radio '{}' nie dostało jeszcze PTT OFF w tym stanie",
                    rig.rig_id
                ))
                .into());
            }
        }
        let transmitters = suspects.iter().map(|rig| rig.rig_id.clone()).collect();
        let answered = match suspects {
            [rig] if confirmation.rigs.contains(&rig.rig_id) => match rig.reading {
                TxReading::Receive(at) => Some((rig.rig_id.clone(), at)),
                _ => None,
            },
            _ => None,
        };
        if let Some((rig_id, at)) = answered {
            self.tx_arbiter
                .resync_with_fresh_audit(&rig_id, true, Some(at))?;
            self.announce_tx(&rig_id, None);
            return Ok(BTreeSet::new());
        }
        self.tx_arbiter
            .confirm_receive_by_operator(confirmation, &transmitters)?;
        for rig_id in &confirmation.rigs {
            // Czuwanie dotyczyło nadawania, które operator właśnie uznał za zakończone.
            if let Some(handle) = self.services.get(rig_id) {
                handle.tx_stop().set_alarm(None);
                if let Some(stop) = handle.snapshot().tx_watchdog_stop {
                    self.cw_shares.settled_stops.insert(rig_id.clone(), stop.at);
                }
            }
            self.tx_journal
                .push(rig_id.clone(), TxJournalKind::OperatorConfirmedReceive);
            self.announce_tx(rig_id, None);
        }
        Ok(confirmation.rigs.clone())
    }

    /// Prędkość CW, z jaką radio nadaje tekst `SendCw`: ostatnia przyjęta przez radio
    /// albo [`CW_LEASE_FALLBACK_WPM`].
    pub fn cw_wpm_for(&self, rig_id: &RigId) -> u8 {
        self.cw_wpm
            .get(rig_id)
            .copied()
            .unwrap_or(CW_LEASE_FALLBACK_WPM)
    }

    /// Rezerwuje TX dla lokalnego kluczowania CW (WinKeyer/DTR) na tekst, który trwa `duration`.
    ///
    /// Odbiornik bez nadajnika (`capabilities.ptt == false`) nie dostaje dzierżawy.
    pub fn begin_local_cw(
        &mut self,
        rig_id: &RigId,
        duration: Duration,
    ) -> Result<(), TxArbiterError> {
        if let Some(handle) = self.services.get(rig_id)
            && !handle.snapshot().capabilities.ptt
        {
            return Err(TxArbiterError::TxNotSupported {
                rig_id: rig_id.clone(),
            });
        }
        let text = self.tx_stop.next_local_cw();
        self.begin_cw_share(CwSource::Local, rig_id, duration, text)
            .map(drop)
    }

    /// Tempo, według którego liczy się tekst CW tego radia: reszta bufora może iść jeszcze
    /// najwolniejszym tempem z trwającej dzierżawy.
    fn cw_pace(&self, rig_id: &RigId) -> u8 {
        let wpm = self.cw_wpm_for(rig_id);
        let slowest = self.cw_slowest.as_ref().filter(|(rig, _)| rig == rig_id);
        match slowest {
            Some((_, slowest)) if self.tx_arbiter.cw_lease_rig() == Some(rig_id) => {
                wpm.min(*slowest)
            }
            _ => wpm,
        }
    }

    /// Radio zwolniło w chwili `at` z `from` do `to`: wszystko, co wtedy zostało, trwa dłużej.
    fn slow_cw(&mut self, rig_id: &RigId, at: tokio::time::Instant, from: u8, to: u8) {
        let since = at.elapsed();
        let longer = |left: Duration| {
            crate::cat::morse::slowed(left + since, from, to).saturating_sub(since)
        };
        if let Some(left) = self.tx_arbiter.cw_lease_remaining() {
            self.tx_arbiter.stretch_cw(rig_id, longer(left));
        }
        for source in [CwSource::Hub, CwSource::Local] {
            if let Some(left) = self.cw_shares.remaining(source, rig_id) {
                self.cw_shares.stretch(source, rig_id, longer(left));
            }
        }
    }

    /// Klucz lokalny zwolnił w chwili `at` z `from` do `to`. Hub mógł być wtedy zajęty, więc
    /// dzierżawa, która tymczasem minęła, zaczyna się od nowa na resztę tekstu.
    pub(crate) fn slow_local_cw(
        &mut self,
        rig_id: &RigId,
        at: tokio::time::Instant,
        from: u8,
        to: u8,
    ) {
        let share = self.cw_shares.local.as_ref();
        let Some(share) = share.filter(|share| share.rig_id == *rig_id && share.until > at) else {
            return;
        };
        if self.cw_shares.live(CwSource::Local, rig_id).is_some() {
            self.slow_cw(rig_id, at, from, to);
            return;
        }
        let (until, text) = (share.until, share.text);
        let until = at + crate::cat::morse::slowed(until - at, from, to);
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        if !left.is_zero()
            && let Err(error) = self.begin_cw_share(CwSource::Local, rig_id, left, text)
        {
            log::warn!("[{rig_id}] the slower CW text is no longer covered: {error}");
        }
    }

    /// Kończy dzierżawę lokalnego kluczowania CW. Tekst z huba, który to radio jeszcze nadaje,
    /// dalej blokuje drugie radio.
    pub fn end_local_cw(&mut self, rig_id: &RigId) {
        self.end_local_cw_up_to(rig_id, self.tx_stop.last_local_cw());
    }

    /// Jak [`Self::end_local_cw`], ale tylko dla tekstów do numeru `last`: oddanie, które czekało
    /// na hub albo na klucz, nie dotyczy tekstu zaczętego w tym czasie.
    pub(crate) fn end_local_cw_up_to(&mut self, rig_id: &RigId, last: u64) {
        let later = (self.cw_shares).has_later_text(CwSource::Local, rig_id, |text| text <= last);
        if !later {
            self.end_cw_share(CwSource::Local, rig_id);
        }
    }

    /// Bezpieczna resynchronizacja arbitra TX ze stanu [`TxArbiterState::Unknown`] do [`TxArbiterState::Idle`].
    ///
    /// Weryfikuje bieżącą telemetrię wskazanego radia. Jeśli radio potwierdza stan RX (`ptt == false`)
    /// ze świeżym znacznikiem czasu wykonanym po wejściu w stan Unknown, stan `Unknown` zostaje skasowany.
    /// W przeciwnym razie blokada pozostaje nienaruszona.
    pub async fn resync_tx_arbiter(
        &mut self,
        rig_id: &RigId,
        _timeout: Duration,
    ) -> Result<(), RigHubError> {
        let handle = self
            .services
            .get(rig_id)
            .ok_or_else(|| RigHubError::RigNotFound(rig_id.clone()))?;

        let snapshot = handle.snapshot();
        if snapshot.lifecycle != RigServiceState::Ready {
            return Err(RigHubError::TxArbiter(TxArbiterError::ResyncFailed(
                format!("radio '{rig_id}' nie jest w stanie Ready"),
            )));
        }

        if snapshot.freshness != crate::cat::service::StateFreshness::Fresh {
            return Err(RigHubError::TxArbiter(TxArbiterError::ResyncFailed(
                format!(
                    "telemetria radia '{rig_id}' nie jest świeża (freshness: {:?})",
                    snapshot.freshness
                ),
            )));
        }

        let is_rx = snapshot.state.as_ref().is_some_and(|s| !s.ptt);
        if !is_rx {
            return Err(RigHubError::TxArbiter(TxArbiterError::ResyncFailed(
                format!("telemetria radia '{rig_id}' nie potwierdza stanu RX"),
            )));
        }

        // Stan RX musi pochodzić z odczytu PTT wykonanego w radiu po wejściu w Unknown;
        // buforowany stan backendu (np. po nieudanym odczycie) nie zdejmuje blokady.
        let update_time = snapshot.last_ptt_observation.ok_or_else(|| {
            RigHubError::TxArbiter(TxArbiterError::ResyncFailed(
                "brak odczytu PTT z radia".to_string(),
            ))
        })?;
        if let Some(unknown_since) = self.tx_arbiter.unknown_since()
            && update_time < unknown_since
        {
            return Err(RigHubError::TxArbiter(TxArbiterError::ResyncFailed(
                format!("ostatni odczyt PTT radia '{rig_id}' poprzedza wejście w stan Unknown"),
            )));
        }

        // Asynchroniczne ustąpienie wykonania usuwa ostrzeżenie clippy unused_async
        tokio::task::yield_now().await;

        self.tx_arbiter
            .resync_with_fresh_audit(rig_id, true, Some(update_time))?;
        self.announce_tx(rig_id, None);

        Ok(())
    }

    /// Pobiera spójny logicznie snapshot całego węzła [`RigHub`] i wszystkich sesji.
    pub fn snapshot(&self) -> RigHubSnapshot {
        let mut rigs = BTreeMap::new();
        for (id, handle) in &self.services {
            rigs.insert(id.clone(), handle.snapshot());
        }

        let mut tx_state = self.tx_arbiter.state().clone();
        if let Some(target) = self.tx_arbiter.active_target()
            && let Some(handle) = self.services.get(target)
        {
            let snap = handle.snapshot();
            if snap.lifecycle == RigServiceState::Failed
                && !matches!(tx_state, TxArbiterState::Unknown { .. })
            {
                tx_state = TxArbiterState::Unknown {
                    rig_id: Some(target.clone()),
                    reason: TxUnknownReason::BackendError(
                        snap.last_error
                            .unwrap_or_else(|| "panika w usłudze sesji radiowej".to_string()),
                    ),
                };
            }
        }

        RigHubSnapshot {
            rigs,
            active_rx: self.active_rx.as_ref().map(|t| t.target().clone()),
            active_tx: self.active_tx.as_ref().map(|t| t.target().clone()),
            tx_state,
            shutting_down: self.shutting_down,
            tx: TxInsight {
                unknown: self.unknown_info(),
                journal: self.tx_journal.entries(),
                figures: self
                    .services
                    .iter()
                    .map(|(id, handle)| (id.clone(), handle.tx_stop().figures()))
                    .collect(),
            },
        }
    }

    /// Kontrolowane, asynchroniczne i idempotentne zatrzymanie całego [`RigHub`].
    ///
    /// # Procedura:
    /// 1. Ustawia flagę `shutting_down` i odrzuca nowe polecenia.
    /// 2. Sprawdza, czy którekolwiek radio nadaje (`Owned`). Jeśli tak, wykonuje JEDNĄ bounded próbę wyłączenia PTT.
    /// 3. Wysyła sygnał shutdown do wszystkich zarejestrowanych sesji radiowych.
    /// 4. Oczekuje na zakończenie wszystkich tasków (`JoinHandle`) z zachowaniem jednego bezwzględnego `deadline`.
    /// 5. Czyści rejestr sesji, cele focusu i oczekujące żądania.
    pub async fn shutdown(&mut self, timeout: Duration) -> Result<(), RigHubError> {
        self.publish_tx();
        let stop = self.tx_stop.stop_all(&[]);
        self.shutdown_after(stop, timeout).await
    }

    /// Jak [`Self::shutdown`], gdy OFF dla nadających radii już wyszło (zatrzaskiem, przed
    /// zajęciem huba).
    pub(crate) async fn shutdown_after(
        &mut self,
        stop: StationStop,
        timeout: Duration,
    ) -> Result<(), RigHubError> {
        if self.shutting_down && self.services.is_empty() {
            return Ok(());
        }

        self.shutting_down = true;
        let deadline = tokio::time::Instant::now() + timeout;

        // 1. Bezpieczne zwolnienie PTT dla radii zaangażowanych w nadawanie (także Unknown).
        // Między zgłoszeniem OFF a zajęciem huba mogło zacząć się nadawanie, więc arbiter
        // rozstrzyga jeszcze raz.
        self.publish_tx();
        let late = self.tx_stop.stop_unless(&stop);
        let release_deadline =
            tokio::time::Instant::now() + timeout.min(Duration::from_millis(1000));
        for (rig, ticket) in [&stop, &late]
            .into_iter()
            .filter_map(|s| s.stop_cw.as_ref())
        {
            let _ = ticket.wait(release_deadline).await;
            self.tx_arbiter.end_cw(rig);
        }
        for ticket in stop.off.values().chain(late.off.values()) {
            let _ = ticket.wait(release_deadline).await;
        }

        // 2. Wyślij shutdown i dołącz (join) wszystkie taski sesji z zachowaniem jednego bezwzględnego deadline
        let mut shutdown_errors = Vec::new();
        let service_ids: Vec<RigId> = self.services.keys().cloned().collect();

        for id in service_ids {
            if let Some(mut handle) = self.services.remove(&id)
                && let Err(e) = handle.shutdown(deadline).await
            {
                log::warn!("[{id}] Błąd podczas shutdown sesji: {e}");
                shutdown_errors.push(format!("{id}: {e}"));
            }
        }

        // 3. Wyczyść cele, rejestr poleceń i stan
        self.active_rx = None;
        self.active_tx = None;
        self.pending_commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();

        if shutdown_errors.is_empty() {
            Ok(())
        } else {
            Err(RigHubError::ShutdownError(shutdown_errors.join("; ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
    use crate::cat::morse::estimated_duration;
    use crate::cat::rig::{RigCapabilities, RigError, RigState};
    use crate::cat::service::RigService;
    use std::sync::{Arc, Mutex};

    struct RecordingHubBackend {
        caps: RigCapabilities,
        cmds: Arc<Mutex<Vec<RigCommand>>>,
        /// Stan PTT radia: odzwierciedla ostatnie przyjęte `SetPtt`.
        ptt_on: bool,
    }

    impl RecordingHubBackend {
        fn new(ptt: bool) -> (Self, Arc<Mutex<Vec<RigCommand>>>) {
            let cmds = Arc::new(Mutex::new(Vec::new()));
            let caps = RigCapabilities {
                ptt,
                ..RigCapabilities::default()
            };
            (
                Self {
                    caps,
                    cmds: Arc::clone(&cmds),
                    ptt_on: false,
                },
                cmds,
            )
        }
    }

    impl RigBackend for RecordingHubBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Hamlib
        }

        fn capabilities(&self) -> RigCapabilities {
            self.caps
        }

        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }

        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            let ptt = self.ptt_on;
            Box::pin(async move {
                Ok(RigState {
                    ptt,
                    ..RigState::default()
                })
            })
        }

        fn execute<'a>(&'a mut self, cmd: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
            Box::pin(async move {
                if !self.caps.ptt && matches!(cmd, RigCommand::SetPtt(_)) {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::IcomCiV,
                        command: "SetPtt",
                    });
                }
                if let RigCommand::SetPtt(on) = cmd {
                    self.ptt_on = *on;
                }
                self.cmds.lock().unwrap().push(cmd.clone());
                Ok(())
            })
        }
    }

    fn spawn_and_register(hub: &mut RigHub, rig_id: &RigId, backend: RecordingHubBackend) {
        let (service, mut handle) =
            RigService::spawn(rig_id.clone(), Box::new(backend), Duration::from_millis(50));
        let jh = tokio::spawn(service.run());
        handle.attach_join_handle(jh);
        hub.register_service(handle).unwrap();
    }

    async fn wait_ready(hub: &RigHub, rig_id: &RigId) {
        for _ in 0..100 {
            if hub
                .services
                .get(rig_id)
                .is_some_and(|h| h.snapshot().lifecycle == RigServiceState::Ready)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("rig {rig_id} did not reach Ready");
    }

    #[tokio::test]
    async fn emergency_ptt_off_cancels_requesting_state_cleanly() {
        let mut hub = RigHub::new();
        let rig_id = RigId::new("RIG-REQ").unwrap();
        let (backend, cmds) = RecordingHubBackend::new(true);
        spawn_and_register(&mut hub, &rig_id, backend);
        wait_ready(&hub, &rig_id).await;

        hub.tx_arbiter
            .begin_request(rig_id.clone(), RigCommandId::new(42))
            .unwrap();
        assert!(matches!(
            hub.tx_arbiter.state(),
            TxArbiterState::Requesting { .. }
        ));

        let res = hub
            .route_command(RoutedRigCommand::new(
                RigCommandId::new(99),
                RigTarget::entire_rig(rig_id.clone()),
                RigCommand::SetPtt(false),
                tokio::time::Instant::now() + Duration::from_millis(500),
            ))
            .await;
        assert!(res.is_ok(), "emergency PTT OFF must succeed: {res:?}");
        assert_eq!(
            hub.tx_arbiter.state(),
            &TxArbiterState::Idle,
            "arbiter must leave Requesting after confirmed RX"
        );
        assert!(
            cmds.lock()
                .unwrap()
                .iter()
                .any(|c| matches!(c, RigCommand::SetPtt(false)))
        );

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_in_unknown_without_rig_releases_all_ptt_capable_rigs() {
        let mut hub = RigHub::new();
        let tx_a = RigId::new("TX-A").unwrap();
        let tx_b = RigId::new("TX-B").unwrap();
        let rx_only = RigId::new("RX-ONLY").unwrap();

        let (backend_a, cmds_a) = RecordingHubBackend::new(true);
        let (backend_b, cmds_b) = RecordingHubBackend::new(true);
        let (backend_rx, cmds_rx) = RecordingHubBackend::new(false);

        spawn_and_register(&mut hub, &tx_a, backend_a);
        spawn_and_register(&mut hub, &tx_b, backend_b);
        spawn_and_register(&mut hub, &rx_only, backend_rx);

        wait_ready(&hub, &tx_a).await;
        wait_ready(&hub, &tx_b).await;
        wait_ready(&hub, &rx_only).await;

        hub.tx_arbiter.set_unknown(None, TxUnknownReason::Timeout);

        hub.shutdown(Duration::from_secs(2)).await.unwrap();

        assert!(
            cmds_a
                .lock()
                .unwrap()
                .iter()
                .any(|c| matches!(c, RigCommand::SetPtt(false))),
            "TX-A must receive emergency PTT OFF on shutdown"
        );
        assert!(
            cmds_b
                .lock()
                .unwrap()
                .iter()
                .any(|c| matches!(c, RigCommand::SetPtt(false))),
            "TX-B must receive emergency PTT OFF on shutdown"
        );
        assert!(
            !cmds_rx
                .lock()
                .unwrap()
                .iter()
                .any(|c| matches!(c, RigCommand::SetPtt(false))),
            "receive-only rig must not receive PTT OFF"
        );
    }

    #[tokio::test]
    async fn rx_only_ptt_rejection_keeps_tx_arbiter_idle_and_allows_tx_rig() {
        let mut hub = RigHub::new();
        let rx_only = RigId::new("IC-R8600").unwrap();
        let tx_rig = RigId::new("IC-7300").unwrap();

        let (backend_rx, cmds_rx) = RecordingHubBackend::new(false);
        let (backend_tx, cmds_tx) = RecordingHubBackend::new(true);

        spawn_and_register(&mut hub, &rx_only, backend_rx);
        spawn_and_register(&mut hub, &tx_rig, backend_tx);

        wait_ready(&hub, &rx_only).await;
        wait_ready(&hub, &tx_rig).await;

        let rx_err = hub
            .route_command(RoutedRigCommand::new(
                RigCommandId::new(1),
                RigTarget::entire_rig(rx_only.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_secs(1),
            ))
            .await
            .unwrap_err();
        assert!(
            matches!(
                rx_err,
                RigHubError::Service(RigServiceError::Unsupported(_))
            ),
            "RX-only rig must fail cleanly with RigServiceError::Unsupported, got {rx_err:?}"
        );
        assert_eq!(
            hub.tx_arbiter.state(),
            &TxArbiterState::Idle,
            "RX-only rejection must NEVER lock TxArbiter in Unknown"
        );
        assert!(
            cmds_rx.lock().unwrap().is_empty(),
            "zero commands must be sent to RX-only backend"
        );

        // Drugie radio TX-capable w konfiguracji SO2R musi nadal móc wejść na TX bez blokady.
        let tx_res = hub
            .route_command(RoutedRigCommand::new(
                RigCommandId::new(2),
                RigTarget::entire_rig(tx_rig.clone()),
                RigCommand::SetPtt(true),
                tokio::time::Instant::now() + Duration::from_secs(1),
            ))
            .await;
        assert!(
            !matches!(
                tx_res,
                Err(RigHubError::TxArbiter(TxArbiterError::StateUnknown { .. }))
            ),
            "second TX-capable rig must not be blocked by Unknown state after RX-only rejection: {tx_res:?}"
        );
        assert!(
            cmds_tx
                .lock()
                .unwrap()
                .iter()
                .any(|c| matches!(c, RigCommand::SetPtt(true))),
            "TX-capable rig must receive SetPtt(true)"
        );

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }
    fn cmd(id: u64, rig: &RigId, command: RigCommand) -> RoutedRigCommand {
        RoutedRigCommand::new(
            RigCommandId::new(id),
            RigTarget::entire_rig(rig.clone()),
            command,
            tokio::time::Instant::now() + Duration::from_secs(1),
        )
    }

    fn has(cmds: &Arc<Mutex<Vec<RigCommand>>>, wanted: &RigCommand) -> bool {
        cmds.lock().unwrap().iter().any(|c| c == wanted)
    }

    const CW_TEXT: &str = "CQ CQ DE SP6INA SP6INA TEST";

    async fn so2r_hub_keying_rig_a_at_5_wpm() -> (
        RigHub,
        RigId,
        RigId,
        Arc<Mutex<Vec<RigCommand>>>,
        Arc<Mutex<Vec<RigCommand>>>,
    ) {
        let mut hub = RigHub::new();
        let rig_a = RigId::new("SO2R-A").unwrap();
        let rig_b = RigId::new("SO2R-B").unwrap();
        let (backend_a, cmds_a) = RecordingHubBackend::new(true);
        let (backend_b, cmds_b) = RecordingHubBackend::new(true);
        spawn_and_register(&mut hub, &rig_a, backend_a);
        spawn_and_register(&mut hub, &rig_b, backend_b);
        wait_ready(&hub, &rig_a).await;
        wait_ready(&hub, &rig_b).await;

        hub.route_command(cmd(1, &rig_a, RigCommand::SetCwSpeed(5)))
            .await
            .unwrap();
        assert_eq!(hub.cw_wpm_for(&rig_a), 5);
        hub.route_command(cmd(2, &rig_a, RigCommand::SendCw(CW_TEXT.to_string())))
            .await
            .unwrap();
        (hub, rig_a, rig_b, cmds_a, cmds_b)
    }

    #[tokio::test]
    async fn so2r_cw_lease_at_5_wpm_refuses_ptt_of_the_other_rig_and_remove_sends_stop_cw() {
        let (mut hub, rig_a, rig_b, cmds_a, cmds_b) = so2r_hub_keying_rig_a_at_5_wpm().await;

        // Dzierżawa odpowiada prędkości ustawionej w radiu, a nie stałemu założeniu.
        let remaining = hub.tx_arbiter.cw_lease_remaining().expect("CW lease");
        let at_5_wpm = estimated_duration(CW_TEXT, 5);
        assert!(
            remaining + Duration::from_millis(500) >= at_5_wpm,
            "lease {remaining:?} shorter than the 5 WPM keying time {at_5_wpm:?}"
        );
        assert!(remaining > estimated_duration(CW_TEXT, 12));
        assert_eq!(hub.tx_arbiter.cw_lease_rig(), Some(&rig_a));

        let refused = hub
            .route_command(cmd(3, &rig_b, RigCommand::SetPtt(true)))
            .await
            .unwrap_err();
        assert!(
            matches!(
                refused,
                RigHubError::TxArbiter(TxArbiterError::Busy { ref current_owner })
                    if current_owner == &rig_a
            ),
            "PTT of rig B must be refused while rig A keys CW, got {refused:?}"
        );
        assert!(!has(&cmds_b, &RigCommand::SetPtt(true)));

        hub.remove_rig(&rig_a, Duration::from_secs(1))
            .await
            .unwrap();
        assert!(has(&cmds_a, &RigCommand::StopCw));
        assert_eq!(hub.tx_arbiter.cw_lease_rig(), None);

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_during_so2r_cw_keying_sends_stop_cw() {
        let (mut hub, _rig_a, _rig_b, cmds_a, cmds_b) = so2r_hub_keying_rig_a_at_5_wpm().await;
        hub.shutdown(Duration::from_secs(1)).await.unwrap();
        assert!(has(&cmds_a, &RigCommand::StopCw));
        assert!(!has(&cmds_b, &RigCommand::StopCw));
    }

    #[tokio::test]
    async fn cw_lease_falls_back_to_the_slowest_speed_without_set_cw_speed() {
        let mut hub = RigHub::new();
        let rig = RigId::new("CW-NO-SPEED").unwrap();
        let (backend, _cmds) = RecordingHubBackend::new(true);
        spawn_and_register(&mut hub, &rig, backend);
        wait_ready(&hub, &rig).await;

        assert_eq!(hub.cw_wpm_for(&rig), CW_LEASE_FALLBACK_WPM);
        hub.route_command(cmd(1, &rig, RigCommand::SendCw(CW_TEXT.to_string())))
            .await
            .unwrap();
        let remaining = hub.tx_arbiter.cw_lease_remaining().expect("CW lease");
        assert!(remaining + Duration::from_millis(500) >= estimated_duration(CW_TEXT, 5));

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }

    #[tokio::test]
    async fn rx_only_rig_gets_no_cw_text_and_no_cw_lease() {
        let mut hub = RigHub::new();
        let rx_only = RigId::new("RX-ONLY-CW").unwrap();
        let (backend, cmds) = RecordingHubBackend::new(false);
        spawn_and_register(&mut hub, &rx_only, backend);
        wait_ready(&hub, &rx_only).await;

        let err = hub
            .route_command(cmd(1, &rx_only, RigCommand::SendCw("CQ".to_string())))
            .await
            .unwrap_err();
        assert!(
            matches!(err, RigHubError::Service(RigServiceError::Unsupported(_))),
            "got {err:?}"
        );
        assert!(cmds.lock().unwrap().is_empty());
        assert_eq!(hub.tx_arbiter.cw_lease_rig(), None);

        let local = hub.begin_local_cw(&rx_only, Duration::from_secs(5));
        assert!(
            matches!(local, Err(TxArbiterError::TxNotSupported { ref rig_id }) if rig_id == &rx_only),
            "got {local:?}"
        );
        assert_eq!(hub.tx_arbiter.cw_lease_rig(), None);

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }

    #[tokio::test]
    async fn rx_only_receiver_profiles_get_no_cw_and_no_lease() {
        for model in ["IC-R8600", "FLEX-6700R"] {
            let profile =
                crate::cat::native::registry::find_profile_by_model(model).expect("profile");
            assert!(!profile.capabilities.ptt, "{model} must be receive-only");

            let mut hub = RigHub::new();
            let rig = RigId::new(model).unwrap();
            let cmds = Arc::new(Mutex::new(Vec::new()));
            let backend = RecordingHubBackend {
                caps: profile.capabilities,
                cmds: Arc::clone(&cmds),
                ptt_on: false,
            };
            spawn_and_register(&mut hub, &rig, backend);
            wait_ready(&hub, &rig).await;
            hub.set_active_tx_target(RigTarget::rig_only(rig.clone()))
                .unwrap();

            let err = hub
                .route_command(cmd(1, &rig, RigCommand::SendCw("CQ TEST".to_string())))
                .await
                .unwrap_err();
            assert!(
                matches!(err, RigHubError::Service(RigServiceError::Unsupported(_))),
                "{model}: got {err:?}"
            );
            assert!(
                matches!(
                    hub.begin_local_cw(&rig, Duration::from_secs(10)),
                    Err(TxArbiterError::TxNotSupported { .. })
                ),
                "{model}: local CW lease must be refused"
            );
            assert!(
                cmds.lock().unwrap().is_empty(),
                "{model}: bytes reached RX-only rig"
            );
            assert_eq!(hub.tx_arbiter.cw_lease_rig(), None, "{model}");
            assert!(hub.tx_arbiter.is_idle(), "{model}");

            hub.shutdown(Duration::from_secs(1)).await.unwrap();
        }
    }

    /// Radio RX, którego stan PTT jest odczytywany z radia tylko wtedy, gdy `fresh == true`.
    struct ControlledPttBackend {
        fresh: Arc<std::sync::atomic::AtomicBool>,
    }

    impl RigBackend for ControlledPttBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Yaesu
        }

        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities {
                ptt: true,
                ..RigCapabilities::default()
            }
        }

        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }

        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            Box::pin(async { Ok(RigState::default()) })
        }

        fn execute<'a>(&'a mut self, _cmd: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }

        fn ptt_reading_fresh(&self) -> bool {
            self.fresh.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn resync_requires_a_ptt_reading_taken_after_entering_unknown() {
        let mut hub = RigHub::new();
        let rig = RigId::new("RESYNC-PTT").unwrap();
        let fresh = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (service, mut handle) = RigService::spawn(
            rig.clone(),
            Box::new(ControlledPttBackend {
                fresh: Arc::clone(&fresh),
            }),
            Duration::from_millis(20),
        );
        handle.attach_join_handle(tokio::spawn(service.run()));
        hub.register_service(handle).unwrap();
        wait_ready(&hub, &rig).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            hub.services[&rig].snapshot().last_ptt_observation.is_some(),
            "a fresh PTT reading exists before Unknown"
        );

        // Od teraz radio odpowiada tylko buforowanym stanem PTT.
        fresh.store(false, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(60)).await;
        hub.tx_arbiter
            .set_unknown(Some(rig.clone()), TxUnknownReason::Timeout);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            hub.services[&rig].snapshot().freshness,
            crate::cat::service::StateFreshness::Fresh
        );

        let refused = hub.resync_tx_arbiter(&rig, Duration::from_secs(1)).await;
        assert!(
            matches!(
                refused,
                Err(RigHubError::TxArbiter(TxArbiterError::ResyncFailed(_)))
            ),
            "cached RX must not clear Unknown: {refused:?}"
        );
        assert!(hub.tx_arbiter.is_unknown());

        fresh.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.resync_tx_arbiter(&rig, Duration::from_secs(1))
            .await
            .expect("fresh RX reading clears Unknown");
        assert!(hub.tx_arbiter.is_idle());

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }

    #[tokio::test]
    async fn active_tx_target_is_locked_during_requesting_releasing_and_cw() {
        let mut hub = RigHub::new();
        let rig_a = RigId::new("TGT-A").unwrap();
        let rig_b = RigId::new("TGT-B").unwrap();
        let (backend_a, _) = RecordingHubBackend::new(true);
        let (backend_b, _) = RecordingHubBackend::new(true);
        spawn_and_register(&mut hub, &rig_a, backend_a);
        spawn_and_register(&mut hub, &rig_b, backend_b);
        wait_ready(&hub, &rig_a).await;
        wait_ready(&hub, &rig_b).await;
        hub.set_active_tx_target(RigTarget::rig_only(rig_a.clone()))
            .unwrap();

        let locked = |hub: &mut RigHub| {
            let switch = hub.set_active_tx_target(RigTarget::rig_only(rig_b.clone()));
            let clear = hub.clear_active_tx_target();
            matches!(
                switch,
                Err(RigHubError::CannotChangeActiveTxWhileOwned { .. })
            ) && matches!(
                clear,
                Err(RigHubError::CannotChangeActiveTxWhileOwned { .. })
            )
        };

        // Requesting
        hub.tx_arbiter
            .begin_request(rig_a.clone(), RigCommandId::new(10))
            .unwrap();
        assert!(locked(&mut hub), "target must stay locked while Requesting");

        // Owned -> Releasing
        hub.tx_arbiter
            .confirm_owned(&rig_a, RigCommandId::new(10))
            .unwrap();
        assert!(locked(&mut hub), "target must stay locked while Owned");
        hub.tx_arbiter
            .begin_release(&rig_a, RigCommandId::new(11))
            .unwrap();
        assert!(locked(&mut hub), "target must stay locked while Releasing");
        hub.tx_arbiter
            .confirm_release(&rig_a, RigCommandId::new(11))
            .unwrap();
        assert!(hub.tx_arbiter.is_idle());

        // Dzierżawa CW
        hub.begin_local_cw(&rig_a, Duration::from_secs(30)).unwrap();
        assert!(locked(&mut hub), "target must stay locked while keying CW");
        hub.end_local_cw(&rig_a);

        hub.set_active_tx_target(RigTarget::rig_only(rig_b.clone()))
            .unwrap();
        assert_eq!(
            hub.active_tx_target().map(|t| t.rig_id().clone()),
            Some(rig_b.clone())
        );

        hub.shutdown(Duration::from_secs(1)).await.unwrap();
    }
}
