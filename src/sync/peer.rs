// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Implementacja węzła Peer synchronizacji LAN z automatycznym reconnectem i backoffem (`src/sync/peer.rs`).

use super::error::SyncError;
use super::handshake::peer_handshake_from;
use super::host::{receive, restarted, stop_requested};
use super::protocol::{JournalTag, Message, ProposedChange};
use super::service::{SyncEvent, SyncState, SyncStatus};
use super::session::{SessionSender, SyncSession, finish_or_abort};
use super::shared::{Offer, Remote, SessionLink, SharedRemote, SyncShared};
use super::store::SyncStore;
use super::work::{CatchUpWork, event_of};
use crate::core::qso::{QsoIdentity, QsoRecord};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub const INITIAL_BACKOFF: Duration = Duration::from_secs(2);
pub const MAX_BACKOFF: Duration = Duration::from_secs(30);
pub const PING_INTERVAL: Duration = Duration::from_secs(15);
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
/// Limit połączenia TCP i handshake'u z Hostem (`10B.1h`, `F-HIGH-13`).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Czas na pierwszą zaszyfrowaną wiadomość Hosta: dowód, że zna sekret. Dłuższy niż odstęp
/// `Ping` Hosta `1.4.1`, który nie wysyła `Hello` po handshake'u.
pub const HOST_PROOF_TIMEOUT: Duration = Duration::from_secs(20);

/// Kalkulator opóźnień ponownych prób połączenia (wykładniczy backoff).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectBackoff {
    current: Duration,
}

impl Default for ReconnectBackoff {
    fn default() -> Self {
        Self::new()
    }
}

impl ReconnectBackoff {
    pub fn new() -> Self {
        Self {
            current: INITIAL_BACKOFF,
        }
    }

    pub fn current(&self) -> Duration {
        self.current
    }

    /// Rejestruje niepowodzenie: zwraca czas do odczekania, a kolejny backoff podwaja (max 30s).
    pub fn fail(&mut self) -> Duration {
        let delay = self.current;
        self.current = (self.current * 2).min(MAX_BACKOFF);
        delay
    }

    /// Resetuje backoff do wartości początkowej (2s) po udanym połączeniu.
    pub fn reset(&mut self) {
        self.current = INITIAL_BACKOFF;
    }
}

/// Połączony Host.
#[derive(Clone)]
struct ActiveHost {
    sender: SessionSender,
    remote: SharedRemote,
}

/// Węzeł Peer łączący się z węzłem Host.
pub struct SyncPeer {
    stop_tx: watch::Sender<bool>,
    current_backoff: Arc<Mutex<Duration>>,
    active: Arc<Mutex<Option<ActiveHost>>>,
    runner_handle: Option<JoinHandle<()>>,
    events: std::sync::mpsc::Sender<SyncEvent>,
}

impl SyncPeer {
    /// Tworzy i uruchamia węzeł Peer w tle.
    pub fn start(
        host_addr: SocketAddr,
        station: String,
        secret: String,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Self {
        Self::start_with_store(host_addr, station, secret, None, None, events)
    }

    /// Tworzy i uruchamia węzeł Peer z opcjonalnym magazynem i aktywnym dziennikiem do procedury Catch-Up.
    pub fn start_with_store(
        host_addr: SocketAddr,
        station: String,
        secret: String,
        journal: Option<String>,
        store: Option<Arc<dyn SyncStore>>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Self {
        let journal_holder = journal.map(|id| SyncShared::new(JournalTag::unnamed(&id)));
        Self::start_with_target(
            host_addr.to_string(),
            station,
            secret,
            journal_holder,
            store,
            events,
        )
    }

    /// Tworzy i uruchamia węzeł Peer na podstawie docelowego adresu hosta w formacie `host:port`
    /// oraz współdzielonego uchwytu do aktywnego dziennika.
    pub fn start_with_target(
        target: String,
        station: String,
        secret: String,
        journal: Option<Arc<SyncShared>>,
        store: Option<Arc<dyn SyncStore>>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Self {
        let (stop_tx, stop_rx) = watch::channel(false);
        let current_backoff = Arc::new(Mutex::new(INITIAL_BACKOFF));
        let active = Arc::new(Mutex::new(None));

        let runner_handle = tokio::spawn(run_peer_loop(
            target,
            station,
            secret,
            journal,
            store,
            events.clone(),
            stop_rx,
            current_backoff.clone(),
            active.clone(),
        ));

        Self {
            stop_tx,
            current_backoff,
            active,
            runner_handle: Some(runner_handle),
            events,
        }
    }

    /// Zwraca aktualne opóźnienie backoff.
    pub fn current_backoff(&self) -> Duration {
        *self
            .current_backoff
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Sprawdza, czy Peer jest aktualnie połączony z Hostem.
    pub fn is_connected(&self) -> bool {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    /// Wysyła lokalne QSO do Hosta (który zretransmituje je do pozostałych peerów).
    pub fn broadcast_qso(&self, qso: QsoRecord) -> Result<(), SyncError> {
        self.send(Message::Qso(Box::new(qso)))
    }

    /// Host, który nie przyjmie wiadomości (inny dziennik, starsza wersja), jej nie dostaje.
    fn send(&self, msg: Message) -> Result<(), SyncError> {
        let host = {
            self.active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        };
        match host {
            Some(host) => match host.remote.offer(&msg) {
                Offer::Send => host.sender.try_send(msg),
                Offer::Later | Offer::Never => Ok(()),
                Offer::TooMany => Err(SyncError::QueueFull),
            },
            None => Err(SyncError::ConnectionClosed),
        }
    }

    /// Wysyła poprawkę albo usunięcie do Hosta, który przekaże je pozostałym stacjom.
    pub fn propose(&self, changes: Vec<ProposedChange>) {
        for chunk in super::catchup::chunk_proposals(changes) {
            let _ = self.send(chunk);
        }
    }

    /// Prosi Hosta o wskazane QSO. `false`: nie wszystkie prośby wyszły.
    pub fn request(&self, identities: &[QsoIdentity]) -> bool {
        super::catchup::chunk_requests(identities)
            .into_iter()
            .all(|chunk| !matches!(self.send(chunk), Err(SyncError::QueueFull)))
    }

    /// Zatrzymuje pętlę reconnectu i zamyka bieżące połączenie.
    pub fn stop(&mut self) {
        let _ = self.stop_tx.send(true);
        // Sesja sama wysyła `Bye` po sygnale zatrzymania (`F-LOW-11`).
        if let Some(handle) = self.runner_handle.take() {
            finish_or_abort(vec![handle.abort_handle()]);
        }
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let _ = self.events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Starting,
            peers: 0,
        }));
    }
}

impl Drop for SyncPeer {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_peer_loop(
    target: String,
    station: String,
    secret: String,
    journal: Option<Arc<SyncShared>>,
    store: Option<Arc<dyn SyncStore>>,
    events: std::sync::mpsc::Sender<SyncEvent>,
    mut stop_rx: watch::Receiver<bool>,
    current_backoff: Arc<Mutex<Duration>>,
    active: Arc<Mutex<Option<ActiveHost>>>,
) {
    let mut backoff = ReconnectBackoff::new();
    {
        *current_backoff
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = backoff.current();
    }

    loop {
        if *stop_rx.borrow() {
            break;
        }
        let mut restarts = journal.as_ref().map(|shared| shared.restarts());

        let _ = events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Reconnecting,
            peers: 0,
        }));

        // Połączenie, handshake i dowód Hosta, każde z limitem czasu (`F-HIGH-13`).
        let connected = tokio::select! {
            changed = stop_rx.changed() => {
                if stop_requested(&changed, &stop_rx) {
                    break;
                }
                continue;
            }
            res = connect_to_host(&target, &station, &secret, journal.as_deref()) => res,
        };

        match connected {
            Ok((session, first, remote)) => {
                let remote = SharedRemote::new(remote, journal.is_some() && store.is_some());
                // Sukces: reset backoffu do wartości początkowej!
                backoff.reset();
                {
                    *current_backoff
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = backoff.current();
                }
                {
                    // `stop` ustawia sygnał, zanim weźmie tę blokadę: po nim nie ma już stanu
                    // „połączono”.
                    let mut current = active
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if *stop_rx.borrow() {
                        break;
                    }
                    *current = Some(ActiveHost {
                        sender: session.sender(),
                        remote: remote.clone(),
                    });
                    let _ = events.send(SyncEvent::Status(SyncStatus {
                        state: SyncState::Connected,
                        peers: 1,
                    }));
                }

                // Pętla sesji
                let again = run_peer_session(
                    session,
                    first,
                    events.clone(),
                    &mut stop_rx,
                    journal.clone(),
                    store.clone(),
                    remote,
                )
                .await;

                // Koniec sesji (rozłączenie)
                {
                    *active
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                }
                // Operator zmienił dziennik: nowa sesja od razu.
                if again {
                    continue;
                }
            }
            Err(err) => {
                let _ = events.send(SyncEvent::Error(err));
            }
        }

        if *stop_rx.borrow() {
            break;
        }

        // Zastosowanie backoffu
        let delay = backoff.fail();
        {
            *current_backoff
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = backoff.current();
        }

        let _ = events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Reconnecting,
            peers: 0,
        }));

        tokio::select! {
            changed = stop_rx.changed() => {
                if stop_requested(&changed, &stop_rx) {
                    break;
                }
            }
            // Operator zmienił dziennik: następna próba od razu.
            () = restarted(&mut restarts) => {}
            () = tokio::time::sleep(delay) => {},
        }
    }
    // Pętla kończy się tylko po `stop`, a ono samo ogłasza koniec. Drugie ogłoszenie stąd
    // przychodziłoby z opóźnieniem, już w trakcie następnego uruchomienia.
}

/// Połączenie z Hostem: TCP, handshake i pierwsza zaszyfrowana wiadomość Hosta. Dopiero ona
/// dowodzi, że Host zna sekret; zwracana jest do obsłużenia w sesji (`10B.1h`, `F-HIGH-13`).
async fn connect_to_host(
    target: &str,
    station: &str,
    secret: &str,
    journal: Option<&SyncShared>,
) -> Result<(SyncSession, Message, Remote), SyncError> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(target))
        .await
        .map_err(|_| SyncError::Timeout)?
        .map_err(|e| SyncError::Io(e.to_string()))?;
    let tag = journal.map(SyncShared::journal);
    let handshake = peer_handshake_from(stream, station, secret, tag);
    let joined = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| SyncError::Timeout)??;
    let mut session = joined.session;
    let first = tokio::time::timeout(HOST_PROOF_TIMEOUT, session.recv())
        .await
        .map_err(|_| SyncError::Timeout)??;
    Ok((session, first, joined.remote))
}

/// Zwraca `true`, gdy sesja ma się zacząć od nowa po zmianie dziennika albo decyzji operatora.
async fn run_peer_session(
    mut session: SyncSession,
    first: Message,
    events: std::sync::mpsc::Sender<SyncEvent>,
    stop_rx: &mut watch::Receiver<bool>,
    journal: Option<Arc<SyncShared>>,
    store: Option<Arc<dyn SyncStore>>,
    remote: SharedRemote,
) -> bool {
    let mut restarts = journal.as_ref().map(|shared| shared.restarts());
    let link = journal.map(|shared| SessionLink::new(shared, remote.clone(), events.clone()));
    let mut work = link
        .as_ref()
        .zip(store)
        .map(|(link, store)| CatchUpWork::start(link.clone(), store, session.sender(), None));

    let mut ping_interval = tokio::time::interval(PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_interval.tick().await;

    let mut idle_sleep = Box::pin(tokio::time::sleep(IDLE_TIMEOUT));
    let mut pending = Some(first);

    loop {
        let blocked = work.as_ref().is_some_and(CatchUpWork::is_blocked);
        let msg = if let Some(first) = pending.take() {
            Ok(first)
        } else {
            tokio::select! {
                changed = stop_rx.changed() => {
                    if stop_requested(&changed, stop_rx) {
                        session.shutdown().await;
                        break;
                    }
                    continue;
                }
                () = restarted(&mut restarts) => {
                    session.shutdown().await;
                    return true;
                }
                event = event_of(&mut work) => {
                    if let Some(error) = event {
                        let _ = events.send(SyncEvent::Error(error));
                        break;
                    }
                    idle_sleep
                        .as_mut()
                        .reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
                    continue;
                }
                () = &mut idle_sleep, if !blocked => {
                    let _ = events.send(SyncEvent::Error(SyncError::Timeout));
                    break;
                }
                _ = ping_interval.tick() => {
                    if session.sender().try_send(Message::Ping).is_err() {
                        break;
                    }
                    continue;
                }
                msg = session.recv(), if !blocked => msg,
            }
        };
        let msg = match msg {
            Ok(Message::Bye) => break,
            Ok(msg) => msg,
            Err(err) => {
                let _ = events.send(SyncEvent::Error(err));
                break;
            }
        };
        idle_sleep
            .as_mut()
            .reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
        let sender = session.sender();
        // Błąd procedury Catch-Up kończy sesję z komunikatem (`F-HIGH-15`).
        let handled = match msg {
            Message::Ping => {
                let _ = sender.try_send(Message::Pong);
                Ok(())
            }
            msg => receive(msg, link.as_ref(), work.as_mut(), &events),
        };
        if let Err(err) = handled {
            let _ = events.send(SyncEvent::Error(err));
            break;
        }
    }
    false
}
