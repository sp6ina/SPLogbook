// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Implementacja węzła Host synchronizacji LAN/P2P z echo-free relay (`src/sync/host.rs`).

use super::crypto::random_salt;
use super::error::SyncError;
use super::handshake::{
    derive_key_off_runtime, finish_host_handshake, recv_and_validate_client_hello,
};
use super::protocol::{JournalTag, Message, ProposedChange};
use super::service::{SyncEvent, SyncState, SyncStatus};
use super::session::{SessionSender, SyncSession, finish_or_abort};
use super::shared::{Offer, SessionLink, SharedRemote, SyncShared};
use super::store::SyncStore;
use super::work::{CatchUpWork, event_of};
use crate::core::qso::{QsoIdentity, QsoRecord};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::{AbortHandle, JoinHandle};

pub const MAX_ACTIVE_PEERS: usize = 32;
/// Najwięcej równoległych wyprowadzeń klucza Argon2id (19 MiB każde).
pub const MAX_HANDSHAKES: usize = 5;
/// Najwięcej połączeń w trakcie handshake'u (`10B.1h`, `F-HIGH-14`). Gniazdo, które nic nie
/// wysyła, nie zajmuje miejsca na Argon2id i jest zamykane po [`CLIENT_HELLO_TIMEOUT`].
pub const MAX_PENDING_HANDSHAKES: usize = 64;
/// Najwięcej połączeń w trakcie handshake'u z jednego adresu IP: kilka instancji programu na
/// jednym komputerze nadal łączy się od razu, a jeden adres nie zajmie wszystkich miejsc.
pub const MAX_HANDSHAKES_PER_IP: usize = 16;
/// Czas na `ClientHello` od nawiązania połączenia TCP.
pub const CLIENT_HELLO_TIMEOUT: Duration = Duration::from_secs(2);
pub const PING_INTERVAL: Duration = Duration::from_secs(15);
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
pub const HOST_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Połączenia w trakcie handshake'u: liczniki (ogólny i per adres IP) oraz zadania, które
/// [`SyncHost::stop`] przerywa (`10B.1h`, `F-HIGH-12`).
#[derive(Default)]
struct PendingHandshakes {
    next_id: u64,
    active: HashSet<u64>,
    per_ip: HashMap<IpAddr, usize>,
    tasks: HashMap<u64, AbortHandle>,
}

type SharedPending = Arc<Mutex<PendingHandshakes>>;

fn lock_pending(pending: &SharedPending) -> std::sync::MutexGuard<'_, PendingHandshakes> {
    pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Miejsce na jeden handshake; zwalniane przy porzuceniu (koniec, błąd, przerwanie zadania).
struct PendingSlot {
    pending: SharedPending,
    id: u64,
    ip: IpAddr,
}

impl PendingSlot {
    fn reserve(pending: &SharedPending, ip: IpAddr) -> Option<Self> {
        let mut state = lock_pending(pending);
        let from_ip = state.per_ip.get(&ip).copied().unwrap_or(0);
        if state.active.len() >= MAX_PENDING_HANDSHAKES || from_ip >= MAX_HANDSHAKES_PER_IP {
            return None;
        }
        state.next_id += 1;
        let id = state.next_id;
        state.active.insert(id);
        *state.per_ip.entry(ip).or_default() += 1;
        Some(Self {
            pending: Arc::clone(pending),
            id,
            ip,
        })
    }

    /// Zapamiętuje zadanie handshake'u do przerwania przez `stop`, jeśli jeszcze trwa.
    fn attach(pending: &SharedPending, id: u64, task: AbortHandle) {
        let mut state = lock_pending(pending);
        if state.active.contains(&id) {
            state.tasks.insert(id, task);
        }
    }
}

impl Drop for PendingSlot {
    fn drop(&mut self) {
        let mut state = lock_pending(&self.pending);
        state.active.remove(&self.id);
        state.tasks.remove(&self.id);
        if let Some(count) = state.per_ip.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                state.per_ip.remove(&self.ip);
            }
        }
    }
}

/// Czy pętla ma się zakończyć: zatrzymanie albo zamknięty kanał (nadawca porzucony). Zamknięty
/// kanał zwraca błąd od razu przy każdym wywołaniu, więc bez tego pętla kręciłaby się w kółko
/// (`10B.1h`, `F-HIGH-12`).
pub(super) fn stop_requested(
    changed: &Result<(), watch::error::RecvError>,
    stop_rx: &watch::Receiver<bool>,
) -> bool {
    changed.is_err() || *stop_rx.borrow()
}

pub(super) struct PeerEntry {
    station: String,
    remote: SharedRemote,
    sender: SessionSender,
    abort_handle: AbortHandle,
}

/// Węzeł Host synchronizacji LAN.
pub struct SyncHost {
    local_addr: SocketAddr,
    peers: Arc<Mutex<HashMap<u64, PeerEntry>>>,
    handshake_sem: Arc<Semaphore>,
    pending: SharedPending,
    stop_tx: watch::Sender<bool>,
    events: std::sync::mpsc::Sender<SyncEvent>,
    listener_handle: Option<JoinHandle<()>>,
}

impl SyncHost {
    /// Rozpoczyna nasłuchiwanie na podanym adresie TCP.
    pub async fn bind(
        addr: SocketAddr,
        station: String,
        secret: String,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Result<Self, SyncError> {
        Self::bind_with_store(addr, station, secret, None, None, events).await
    }

    /// Rozpoczyna nasłuchiwanie z opcjonalnym magazynem i aktywnym dziennikiem do procedury Catch-Up.
    pub async fn bind_with_store(
        addr: SocketAddr,
        station: String,
        secret: String,
        journal: Option<String>,
        store: Option<Arc<dyn SyncStore>>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Result<Self, SyncError> {
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| SyncError::Io(e.to_string()))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| SyncError::Io(e.to_string()))?;

        let peers = Arc::new(Mutex::new(HashMap::new()));
        let next_peer_id = Arc::new(AtomicU64::new(1));
        let handshake_sem = Arc::new(Semaphore::new(MAX_HANDSHAKES));
        let (stop_tx, stop_rx) = watch::channel(false);

        let journal_holder = journal.map(|id| SyncShared::new(JournalTag::unnamed(&id)));
        let pending = SharedPending::default();
        let listener_handle = tokio::spawn(run_listener_loop(
            listener,
            peers.clone(),
            next_peer_id,
            handshake_sem.clone(),
            pending.clone(),
            station,
            secret,
            journal_holder,
            store,
            events.clone(),
            stop_rx,
            stop_tx.clone(),
        ));

        let _ = events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Listening,
            peers: 0,
        }));

        Ok(Self {
            local_addr,
            peers,
            handshake_sem,
            pending,
            stop_tx,
            events,
            listener_handle: Some(listener_handle),
        })
    }

    /// Inicjuje i uruchamia Host na podstawie istniejącego gniazda `std::net::TcpListener`.
    pub fn from_std_listener(
        std_listener: std::net::TcpListener,
        station: String,
        secret: String,
        journal: Option<Arc<SyncShared>>,
        store: Option<Arc<dyn SyncStore>>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Result<Self, SyncError> {
        let listener =
            TcpListener::from_std(std_listener).map_err(|e| SyncError::Io(e.to_string()))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| SyncError::Io(e.to_string()))?;

        let peers = Arc::new(Mutex::new(HashMap::new()));
        let next_peer_id = Arc::new(AtomicU64::new(1));
        let handshake_sem = Arc::new(Semaphore::new(MAX_HANDSHAKES));
        let (stop_tx, stop_rx) = watch::channel(false);

        let pending = SharedPending::default();
        let listener_handle = tokio::spawn(run_listener_loop(
            listener,
            peers.clone(),
            next_peer_id,
            handshake_sem.clone(),
            pending.clone(),
            station,
            secret,
            journal,
            store,
            events.clone(),
            stop_rx,
            stop_tx.clone(),
        ));

        let _ = events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Listening,
            peers: 0,
        }));

        Ok(Self {
            local_addr,
            peers,
            handshake_sem,
            pending,
            stop_tx,
            events,
            listener_handle: Some(listener_handle),
        })
    }

    /// Zwraca lokalny adres gniazda TCP.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Zwraca liczbę aktualnie połączonych i uwierzytelnionych peerów.
    pub fn connected_peers(&self) -> usize {
        self.peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Zwraca listę znaków stacji aktualnie połączonych peerów.
    pub fn peer_stations(&self) -> Vec<String> {
        self.peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .map(|p| p.station.clone())
            .collect()
    }

    /// Zwraca liczbę wolnych zezwoleń na wyprowadzenie klucza Argon2id (do celów testowych).
    pub fn available_handshake_permits(&self) -> usize {
        self.handshake_sem.available_permits()
    }

    /// Liczba połączeń w trakcie handshake'u (do celów testowych).
    pub fn pending_handshakes(&self) -> usize {
        lock_pending(&self.pending).active.len()
    }

    /// Retransmituje lokalne QSO Hosta do wszystkich połączonych peerów.
    /// Zwraca liczbę peerów, do których wysłano wiadomość.
    pub fn broadcast_qso(&self, qso: QsoRecord) -> usize {
        relay_to_peers(
            &self.peers,
            &self.events,
            &self.stop_tx.subscribe(),
            None,
            &Message::Qso(Box::new(qso)),
        )
    }

    /// Wysyła poprawkę albo usunięcie do stacji, które umieją o nią zapytać operatora.
    pub fn propose(&self, changes: Vec<ProposedChange>) {
        for chunk in super::catchup::chunk_proposals(changes) {
            relay_to_peers(
                &self.peers,
                &self.events,
                &self.stop_tx.subscribe(),
                None,
                &chunk,
            );
        }
    }

    /// Prosi połączone stacje `station` o wskazane QSO. `false`: nie wszystkie prośby wyszły.
    pub fn request(&self, station: &str, identities: &[QsoIdentity]) -> bool {
        let peers = self
            .peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for peer in peers.values().filter(|peer| peer.station == station) {
            for chunk in super::catchup::chunk_requests(identities) {
                if matches!(peer.sender.try_send(chunk), Err(SyncError::QueueFull)) {
                    return false;
                }
            }
        }
        true
    }

    /// Zatrzymuje działanie Hosta, rozłącza wszystkich peerów i zamyka gniazdo.
    pub fn stop(&mut self) {
        let _ = self.stop_tx.send(true);
        if let Some(handle) = self.listener_handle.take() {
            handle.abort();
        }
        // Handshake'i w toku nie mogą po zatrzymaniu dodać peera (`F-HIGH-12`).
        let handshakes: Vec<AbortHandle> = lock_pending(&self.pending)
            .tasks
            .drain()
            .map(|(_, t)| t)
            .collect();
        for task in handshakes {
            task.abort();
        }

        // Sesja sama wysyła `Bye` po sygnale zatrzymania (`F-LOW-11`).
        let sessions: Vec<AbortHandle> = self
            .peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .map(|(_, peer)| peer.abort_handle)
            .collect();
        if !sessions.is_empty() {
            finish_or_abort(sessions);
        }

        let _ = self.events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Starting,
            peers: 0,
        }));
    }
}

impl Drop for SyncHost {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_listener_loop(
    listener: TcpListener,
    peers: Arc<Mutex<HashMap<u64, PeerEntry>>>,
    next_peer_id: Arc<AtomicU64>,
    handshake_sem: Arc<Semaphore>,
    pending: SharedPending,
    station: String,
    secret: String,
    journal: Option<Arc<SyncShared>>,
    store: Option<Arc<dyn SyncStore>>,
    events: std::sync::mpsc::Sender<SyncEvent>,
    mut stop_rx: watch::Receiver<bool>,
    stop_tx: watch::Sender<bool>,
) {
    loop {
        // `10B.1h` (`F-HIGH-14`): `accept()` nie czeka na semafor Argon2id. Połączenia bez
        // `ClientHello` nie blokują innych: każde zajmuje miejsce na liście handshake'ów (limit
        // ogólny i per adres IP) najwyżej przez `CLIENT_HELLO_TIMEOUT`, a semafor Argon2id
        // pobiera dopiero poprawne `ClientHello`.
        let (stream, remote) = tokio::select! {
            changed = stop_rx.changed() => {
                if stop_requested(&changed, &stop_rx) {
                    break;
                }
                continue;
            }
            res = listener.accept() => {
                match res {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        let _ = events.send(SyncEvent::Error(SyncError::Io(e.to_string())));
                        continue;
                    }
                }
            }
        };

        // Sprawdzenie limitu aktywnych klientów przed handshake'iem
        if peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
            >= MAX_ACTIVE_PEERS
        {
            let _ = events.send(SyncEvent::Error(SyncError::ClientLimitReached));
            drop(stream);
            continue;
        }

        let Some(slot) = PendingSlot::reserve(&pending, remote.ip()) else {
            let _ = events.send(SyncEvent::Error(SyncError::ClientLimitReached));
            drop(stream);
            continue;
        };
        let slot_id = slot.id;

        let peers = peers.clone();
        let next_peer_id = next_peer_id.clone();
        let events = events.clone();
        let handshake_sem = handshake_sem.clone();
        let peer_stop_rx = stop_tx.subscribe();
        let station = station.clone();
        let secret = secret.clone();
        let peer_journal = journal.clone();
        let peer_store = store.clone();

        let task = tokio::spawn(async move {
            let server_salt = random_salt();
            let handshake = async {
                let mut stream = stream;
                let hello = tokio::time::timeout(
                    CLIENT_HELLO_TIMEOUT,
                    recv_and_validate_client_hello(&mut stream),
                )
                .await
                .map_err(|_| SyncError::Timeout)??;
                let key = {
                    let _argon = handshake_sem
                        .acquire()
                        .await
                        .map_err(|_| SyncError::ConnectionClosed)?;
                    derive_key_off_runtime(&secret, &server_salt).await?
                };
                finish_host_handshake(stream, hello, &station, &server_salt, &key).await
            };
            let handshake_result =
                match tokio::time::timeout(HOST_HANDSHAKE_TIMEOUT, handshake).await {
                    Ok(Ok(res)) => res,
                    Ok(Err(err)) => {
                        let _ = events.send(SyncEvent::Error(err));
                        return;
                    }
                    Err(_) => {
                        let _ = events.send(SyncEvent::Error(SyncError::Timeout));
                        return;
                    }
                };
            drop(slot);
            if *peer_stop_rx.borrow() {
                return;
            }

            let stopped = peer_stop_rx.clone();
            let peer_id = next_peer_id.fetch_add(1, Ordering::Relaxed);
            let session = handshake_result.session;
            let peer_station = handshake_result.remote_station;
            let remote = SharedRemote::new(
                handshake_result.remote,
                peer_journal.is_some() && peer_store.is_some(),
            );
            let sender = session.sender();

            let session_handle = {
                let mut p = peers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if p.len() >= MAX_ACTIVE_PEERS {
                    let _ = events.send(SyncEvent::Error(SyncError::ClientLimitReached));
                    return;
                }
                // Sprawdzone pod blokadą listy: `stop` opróżnia ją pod tą samą blokadą.
                if *peer_stop_rx.borrow() {
                    return;
                }
                // Uruchomienie sesji peera
                let session_handle = tokio::spawn(run_host_peer_session(
                    peer_id,
                    session,
                    peers.clone(),
                    events.clone(),
                    peer_stop_rx,
                    peer_journal,
                    peer_store,
                    station,
                    remote.clone(),
                ));
                p.insert(
                    peer_id,
                    PeerEntry {
                        station: peer_station,
                        remote,
                        sender,
                        abort_handle: session_handle.abort_handle(),
                    },
                );
                let _ = events.send(SyncEvent::Status(SyncStatus {
                    state: SyncState::Listening,
                    peers: p.len(),
                }));
                session_handle
            };

            // Oczekiwanie na zakończenie sesji peera
            let _ = session_handle.await;

            // Sprzątanie po rozłączeniu peera
            {
                let mut p = peers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                p.remove(&peer_id);
                send_listening(&events, &stopped, p.len());
            }
        });
        PendingSlot::attach(&pending, slot_id, task.abort_handle());
    }
}

/// Sesja jednego peera po handshake'u. Najpierw zaszyfrowane `Hello`: dowód znajomości sekretu
/// dla Peera, zanim uzna połączenie za nawiązane (`10B.1h`, `F-HIGH-13`); Peer `1.4.1` traktuje
/// je jak sygnał życia. Błąd procedury Catch-Up kończy sesję (`F-HIGH-15`).
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_host_peer_session(
    peer_id: u64,
    mut session: SyncSession,
    peers: Arc<Mutex<HashMap<u64, PeerEntry>>>,
    events: std::sync::mpsc::Sender<SyncEvent>,
    mut stop_rx: watch::Receiver<bool>,
    journal: Option<Arc<SyncShared>>,
    store: Option<Arc<dyn SyncStore>>,
    station: String,
    remote: SharedRemote,
) {
    // Sygnał zmiany dziennika jest brany przed odczytem dziennika, więc żadna nie umknie.
    let mut restarts = journal.as_ref().map(|shared| shared.restarts());
    let link = journal.map(|shared| SessionLink::new(shared, remote, events.clone()));
    let hello = Message::hello(&station, link.as_ref().map(SessionLink::tag));
    if let Err(err) = session.send(hello).await {
        let _ = events.send(SyncEvent::Error(err));
        return;
    }
    if let Some(link) = &link {
        link.check_greeting();
    }
    let mut work = link.as_ref().zip(store).map(|(link, store)| {
        let relay = RecordRelay {
            peers: peers.clone(),
            events: events.clone(),
            stopped: stop_rx.clone(),
            from: peer_id,
            journal: link.ours().to_string(),
        };
        CatchUpWork::start(link.clone(), store, session.sender(), Some(relay))
    });

    let mut ping_interval = tokio::time::interval(PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_interval.tick().await;

    let mut idle_sleep = Box::pin(tokio::time::sleep(IDLE_TIMEOUT));

    loop {
        let blocked = work.as_ref().is_some_and(CatchUpWork::is_blocked);
        tokio::select! {
            changed = stop_rx.changed() => {
                if stop_requested(&changed, &stop_rx) {
                    session.shutdown().await;
                    break;
                }
            }
            () = restarted(&mut restarts) => {
                session.shutdown().await;
                break;
            }
            event = event_of(&mut work) => {
                if let Some(error) = event {
                    let _ = events.send(SyncEvent::Error(error));
                    break;
                }
                idle_sleep.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
            }
            () = &mut idle_sleep, if !blocked => {
                let _ = events.send(SyncEvent::Error(SyncError::Timeout));
                break;
            }
            _ = ping_interval.tick() => {
                if session.sender().try_send(Message::Ping).is_err() {
                    break;
                }
            }
            msg = session.recv(), if !blocked => {
                let msg = match msg {
                    Ok(Message::Bye) => break,
                    Ok(msg) => msg,
                    Err(err) => {
                        let _ = events.send(SyncEvent::Error(err));
                        break;
                    }
                };
                idle_sleep.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
                let sender = session.sender();
                let handled = match msg {
                    Message::Ping => {
                        let _ = sender.try_send(Message::Pong);
                        Ok(())
                    }
                    Message::Qso(_) | Message::Proposal { .. } => {
                        // Echo-free relay: przekazanie do pozostałych peerów oprócz nadawcy!
                        relay_to_peers(&peers, &events, &stop_rx, Some(peer_id), &msg);
                        receive(msg, link.as_ref(), work.as_mut(), &events)
                    }
                    msg => receive(msg, link.as_ref(), work.as_mut(), &events),
                };
                if let Err(err) = handled {
                    let _ = events.send(SyncEvent::Error(err));
                    break;
                }
            }
        }
    }
}

/// Wiadomość drugiej stacji, wspólna dla Hosta i Peera.
pub(super) fn receive(
    msg: Message,
    link: Option<&SessionLink>,
    work: Option<&mut CatchUpWork>,
    events: &std::sync::mpsc::Sender<SyncEvent>,
) -> Result<(), SyncError> {
    match msg {
        Message::Qso(qso) => {
            let qso = match link {
                Some(link) => link.live_qso(qso),
                None => Some(qso),
            };
            if let Some(qso) = qso {
                let _ = events.send(SyncEvent::IncomingQso(qso));
            }
            Ok(())
        }
        Message::Hello {
            journal, features, ..
        } => {
            if let Some(link) = link {
                link.greeted(journal, &features);
            }
            Ok(())
        }
        Message::Ping | Message::Pong | Message::Bye => Ok(()),
        msg => match work {
            Some(work) => work.take(msg),
            None => Ok(()),
        },
    }
}

/// Czeka na zmianę dziennika albo decyzji operatora, która zaczyna sesję od nowa.
pub(super) async fn restarted(restarts: &mut Option<watch::Receiver<u64>>) {
    if let Some(restarts) = restarts
        && restarts.changed().await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

/// Przekazuje pozostałym stacjom QSO z uzupełniania braków (`G-07-MED-02`): one same proszą o
/// braki tylko przy łączeniu.
pub(super) struct RecordRelay {
    peers: Arc<Mutex<HashMap<u64, PeerEntry>>>,
    events: std::sync::mpsc::Sender<SyncEvent>,
    stopped: watch::Receiver<bool>,
    from: u64,
    journal: String,
}

impl RecordRelay {
    /// Tylko stacje w tym samym dzienniku: porcja QSO nie mówi, skąd pochodzi.
    pub(super) async fn pass_on(&self, qsos: Vec<QsoRecord>) {
        let others: Vec<(u64, SessionSender)> = {
            let peers = self
                .peers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            peers
                .iter()
                .filter(|(id, peer)| {
                    **id != self.from && peer.remote.read().works_in(&self.journal)
                })
                .map(|(id, peer)| (*id, peer.sender.clone()))
                .collect()
        };
        // Naraz, żeby wolna stacja nie zatrzymywała pozostałych.
        let mut sending = tokio::task::JoinSet::new();
        for (id, sender) in others {
            let msg = Message::Records {
                qsos: qsos.clone(),
                last: true,
            };
            sending.spawn(async move { (id, super::catchup::send_chunk(&sender, msg).await) });
        }
        while let Some(sent) = sending.join_next().await {
            if let Ok((id, Err(SyncError::Timeout))) = sent {
                drop_slow_peers(&self.peers, &self.events, &self.stopped, &[id]);
            }
        }
    }
}

/// Rozłącza stacje, które nie nadążają: po ponownym połączeniu dostaną braki.
fn drop_slow_peers(
    peers: &Arc<Mutex<HashMap<u64, PeerEntry>>>,
    events: &std::sync::mpsc::Sender<SyncEvent>,
    stopped: &watch::Receiver<bool>,
    slow: &[u64],
) {
    if slow.is_empty() {
        return;
    }
    let mut p = peers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for id in slow {
        if let Some(peer) = p.remove(id) {
            peer.abort_handle.abort();
        }
        let _ = events.send(SyncEvent::Error(SyncError::QueueFull));
    }
    send_listening(events, stopped, p.len());
}

/// Stan „nasłuchuje” po zmianie liczby peerów. Wołać pod blokadą listy: `stop` ustawia sygnał
/// zatrzymania, zanim ją opróżni, więc po `stop` ten stan już nie przychodzi (`R3-LOW-03`).
fn send_listening(
    events: &std::sync::mpsc::Sender<SyncEvent>,
    stopped: &watch::Receiver<bool>,
    peers: usize,
) {
    if !*stopped.borrow() {
        let _ = events.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Listening,
            peers,
        }));
    }
}

fn relay_to_peers(
    peers: &Arc<Mutex<HashMap<u64, PeerEntry>>>,
    events: &std::sync::mpsc::Sender<SyncEvent>,
    stopped: &watch::Receiver<bool>,
    exclude_id: Option<u64>,
    msg: &Message,
) -> usize {
    let mut sent = 0;
    let mut slow_peers = Vec::new();
    {
        let p = peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (&id, peer) in p.iter() {
            if Some(id) == exclude_id {
                continue;
            }
            let passed = match peer.remote.offer(msg) {
                Offer::Send => peer.sender.try_send(msg.clone()),
                Offer::Later | Offer::Never => continue,
                Offer::TooMany => Err(SyncError::QueueFull),
            };
            match passed {
                Ok(()) => {
                    sent += 1;
                }
                Err(SyncError::QueueFull) => {
                    slow_peers.push(id);
                }
                Err(_) => {}
            }
        }
    }

    drop_slow_peers(peers, events, stopped, &slow_peers);

    sent
}
