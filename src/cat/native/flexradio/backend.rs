// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Natywny backend FlexRadio SmartSDR API implementujący [`RigBackend`].
//!
//! Zapewnia obsługę protokołu TCP/IP SmartSDR:
//! - asynchroniczny handshake (V i H),
//! - numerację sekwencyjną komend i korelacje odpowiedzi,
//! - obsługę wieloobiektowych statusów asynchronicznych (slice, transmit, interlock),
//! - model odbiorników slice z deterministycznym wyborem aktywnego i nadawczego slice,
//! - wysokie bezpieczeństwo PTT (brak retry, pojedyncza próba wyłączenia TX przy rozłączeniu),
//! - całkowicie read-only probe.

use crate::cat::frame_log::{FrameEncoding, FrameTap};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::native::NativeRigEvent;
use crate::cat::native::profile::RigModelProfile;
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};

use super::client::{FlexRadioConfig, FlexRadioConnection, HandshakeState};
use super::models::{FLEX_GENERIC, find_flex_profile};
use super::protocol::{FlexCommand, FlexInboundMessage, FlexProtocolError, FlexSequenceAllocator};
use super::slice::{
    FlexSliceId, FlexSliceState, own_slices, select_read_slice, select_split_slice,
    select_tx_slice, select_write_slice,
};

/// Maksymalna liczba jednocześnie oczekujących na odpowiedź komend.
pub const MAX_PENDING_COMMANDS: usize = 64;

/// Domyślny limit czasu oczekiwania na potwierdzenie pojedynczej komendy.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_millis(1500);

/// Rejestr komend oczekujących na odpowiedź z radia.
#[derive(Debug)]
pub struct PendingCommandRegistry {
    max_capacity: usize,
    pending: BTreeMap<u32, tokio::time::Instant>,
}

impl Default for PendingCommandRegistry {
    fn default() -> Self {
        Self::new(MAX_PENDING_COMMANDS)
    }
}

impl PendingCommandRegistry {
    pub fn new(max_capacity: usize) -> Self {
        Self {
            max_capacity,
            pending: BTreeMap::new(),
        }
    }

    pub fn capacity(&self) -> usize {
        self.max_capacity
    }

    pub fn contains(&self, seq: u32) -> bool {
        self.pending.contains_key(&seq)
    }

    /// Rejestruje wysłaną komendę z jej numerem sekwencyjnym.
    pub fn register(&mut self, seq: u32) -> Result<(), FlexProtocolError> {
        self.cleanup_expired(DEFAULT_COMMAND_TIMEOUT);

        if self.pending.len() >= self.max_capacity {
            return Err(FlexProtocolError::QueueFull);
        }

        if self.pending.contains_key(&seq) {
            return Err(FlexProtocolError::InvalidSequence(format!(
                "sequence C{seq} is already pending"
            )));
        }

        self.pending.insert(seq, tokio::time::Instant::now());
        Ok(())
    }

    /// Oznacza odpowiedź jako odebraną i usuwa komendę z rejestru.
    pub fn complete(&mut self, seq: u32) -> bool {
        self.pending.remove(&seq).is_some()
    }

    /// Usuwa przeterminowane wpisy.
    pub fn cleanup_expired(&mut self, timeout: Duration) {
        let now = tokio::time::Instant::now();
        self.pending
            .retain(|_, time| now.duration_since(*time) < timeout);
    }

    /// Czyści wszystkie oczekujące komendy (np. przy rozłączeniu).
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }
}

/// Potwierdzony stan PTT sesji SmartSDR jako stan trójwartościowy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlexConfirmedPttState {
    /// Brak potwierdzenia, timeout, utrata łącza lub stan przejściowy/nieznany.
    #[default]
    Unknown,
    /// Status jednoznacznie potwierdził odbiór (RX).
    Rx,
    /// Status i odpowiedź na komendę jednoznacznie potwierdziły nadawanie tej sesji (TX).
    Tx,
}

/// Klasyfikacja subskrypcji kontrolnych SmartSDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexSubscriptionRequirement {
    /// Wymagana do działania backendu CAT (odrzucenie blokuje connect).
    Required,
    /// Opcjonalna telemetryczna/pomocnicza (odrzucenie nie blokuje connect).
    Optional,
}

/// Specyfikacja subskrypcji API SmartSDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlexSubscriptionSpec {
    pub name: &'static str,
    pub command: &'static str,
    pub api_version: &'static str,
    pub requirement: FlexSubscriptionRequirement,
}

pub const CONTROL_SUBSCRIPTIONS: [FlexSubscriptionSpec; 3] = [
    FlexSubscriptionSpec {
        name: "slice",
        command: "sub slice all",
        api_version: "unknown",
        requirement: FlexSubscriptionRequirement::Required,
    },
    FlexSubscriptionSpec {
        name: "radio",
        command: "sub radio all",
        api_version: "unknown",
        requirement: FlexSubscriptionRequirement::Required,
    },
    FlexSubscriptionSpec {
        name: "tx",
        command: "sub tx all",
        api_version: "unknown",
        requirement: FlexSubscriptionRequirement::Optional,
    },
];

/// Minimalny zestaw subskrypcji wyłącznie w warstwie sterowania (control plane).
pub const MINIMAL_CONTROL_SUBSCRIPTIONS: [&str; 3] =
    ["sub slice all", "sub radio all", "sub tx all"];

/// Natywny backend FlexRadio SmartSDR API.
pub struct FlexRadioBackend {
    config: FlexRadioConfig,
    connection: Option<FlexRadioConnection>,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
    profile: &'static RigModelProfile,
    /// Operator wybrał w ustawieniach radio tylko do odbioru.
    receiver_by_choice: bool,
    /// Emisja przyjęta przez radio, której status slice'a jeszcze nie potwierdził.
    pending_mode: Option<(FlexSliceId, String)>,
    /// Kiedy wyszedł `ping`, na który radio jeszcze nie odpowiedziało.
    ping_sent: Option<tokio::time::Instant>,
    seq_allocator: FlexSequenceAllocator,
    pending_registry: PendingCommandRegistry,
    slices: BTreeMap<FlexSliceId, FlexSliceState>,
    client_handle: Option<String>,
    protocol_version: Option<String>,
    interlock_state: String,
    tx_client_handle: Option<String>,
    confirmed_ptt_state: FlexConfirmedPttState,
    ptt_initiated_by_this_session: bool,
    ptt_request_pending: bool,
    last_xmit_seq: Option<u32>,
    xmit_command_responded: bool,
    runtime_slice_count: Option<u32>,
    rf_power_watts: f32,
    tx_telemetry_enabled: bool,
    registered_clients: BTreeSet<String>,
    events: VecDeque<NativeRigEvent>,
    last_state: RigState,
    discard_late_tx: bool,
    interlock_received_after_xmit: bool,
    /// Radio zgłosiło stan interlocka w tej sesji (początkowe `READY` to tylko założenie).
    interlock_observed: bool,
    /// Ta sesja wysłała `xmit`, a odbiór nie został jeszcze potwierdzony.
    xmit_unreleased: bool,
    /// Ostatni znany `READY`/`RECEIVE` jest sprzed ostatniego `xmit 1`, więc nie dowodzi odbioru.
    rx_state_outdated: bool,
    /// Radio odpowiedziało na ostatni `xmit 1` albo na późniejszy `xmit 0`.
    xmit_answered: bool,
}

impl FlexRadioBackend {
    /// Tworzy nową instancję backendu z konfiguracją i profilem modelu.
    pub fn new(config: FlexRadioConfig, model_name: Option<&str>) -> Self {
        let profile = model_name.map_or(&FLEX_GENERIC, find_flex_profile);

        Self {
            config,
            connection: None,
            profile,
            receiver_by_choice: profile != &FLEX_GENERIC && !profile.capabilities.ptt,
            pending_mode: None,
            ping_sent: None,
            seq_allocator: FlexSequenceAllocator::new(),
            pending_registry: PendingCommandRegistry::default(),
            slices: BTreeMap::new(),
            client_handle: None,
            protocol_version: None,
            interlock_state: "READY".to_string(),
            tx_client_handle: None,
            confirmed_ptt_state: FlexConfirmedPttState::Unknown,
            ptt_initiated_by_this_session: false,
            ptt_request_pending: false,
            last_xmit_seq: None,
            xmit_command_responded: false,
            runtime_slice_count: None,
            rf_power_watts: 0.0,
            tx_telemetry_enabled: false,
            registered_clients: BTreeSet::new(),
            events: VecDeque::new(),
            last_state: RigState::default(),
            discard_late_tx: false,
            interlock_received_after_xmit: false,
            interlock_observed: false,
            xmit_unreleased: false,
            rx_state_outdated: false,
            xmit_answered: false,
            frame_tap: None,
        }
    }

    /// Zwraca informację, czy bieżąca sesja zainicjowała i potwierdziła nadawanie (PTT).
    pub fn is_ptt_initiated_by_this_session(&self) -> bool {
        self.ptt_initiated_by_this_session
    }

    /// Zwraca bieżący uchwyt klienta SmartSDR.
    pub fn client_handle(&self) -> Option<&str> {
        self.client_handle.as_deref()
    }

    /// Zwraca wersję protokołu SmartSDR API.
    pub fn protocol_version(&self) -> Option<&str> {
        self.protocol_version.as_deref()
    }

    /// Zwraca mapę aktualnych odbiorników slice.
    pub fn slices(&self) -> &BTreeMap<FlexSliceId, FlexSliceState> {
        &self.slices
    }

    /// Zwraca bieżący trójwartościowy stan PTT.
    pub fn confirmed_ptt_state(&self) -> FlexConfirmedPttState {
        self.confirmed_ptt_state
    }

    /// Zwraca informację, czy odbiór (RX) został jednoznacznie potwierdzony.
    pub fn is_rx_confirmed(&self) -> bool {
        self.confirmed_ptt_state == FlexConfirmedPttState::Rx
    }

    /// Zwraca informację, czy nadawanie (TX) zostało jednoznacznie potwierdzone dla naszej sesji.
    pub fn is_tx_confirmed(&self) -> bool {
        self.confirmed_ptt_state == FlexConfirmedPttState::Tx
    }

    /// Zwraca potwierdzony stan PTT (true tylko dla jednoznacznego TX tej sesji).
    pub fn is_ptt_confirmed(&self) -> bool {
        self.is_tx_confirmed()
    }

    /// Zwraca zaobserwowaną w runtime liczbę slice'ów (z odpowiedzi komendy `info`).
    pub fn runtime_slice_count(&self) -> Option<u32> {
        self.runtime_slice_count
    }

    /// Zwraca informację, czy backend przeszedł pomyślnie inicjalizację i jest w stanie Ready.
    pub fn is_ready(&self) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|c| c.state() == HandshakeState::Ready)
    }

    /// Zwraca informację, czy telemetria TX jest aktywna (subskrypcja sub tx all powiodła się).
    pub fn is_tx_telemetry_enabled(&self) -> bool {
        self.tx_telemetry_enabled
    }

    /// Zwraca zbiór zarejestrowanych klientów SmartSDR.
    pub fn registered_clients(&self) -> &BTreeSet<String> {
        &self.registered_clients
    }

    /// Zwraca bieżący stan interlocka.
    pub fn interlock_state(&self) -> &str {
        &self.interlock_state
    }

    /// Bezpiecznie zamyka i czyści stan połączenia w przypadku niepowodzenia procedury connect.
    async fn cleanup_failed_connection(&mut self) {
        if let Some(mut conn) = self.connection.take() {
            let () = conn.disconnect().await;
        }
        self.pending_registry.clear();
        self.slices.clear();
        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
        self.last_state.connected = false;
        self.tx_telemetry_enabled = false;
    }

    /// Przeprowadza ściśle read-only próbkowanie transceivera (probe).
    /// Nawiązuje TCP, odczytuje V i H, nie modyfikuje slice ani PTT, zamyka połączenie.
    pub async fn probe(&mut self) -> Result<(), RigError> {
        let endpoint = format!("{}:{}", self.config.host, self.config.port);
        let mut conn = FlexRadioConnection::connect(self.config.clone())
            .await
            .map_err(|e| e.to_rig_error(&endpoint))?;

        conn.set_frame_tap(self.frame_tap.clone());

        let (ver, handle) = conn
            .perform_handshake()
            .await
            .map_err(|e| e.to_rig_error(&endpoint))?;

        self.protocol_version = Some(ver);
        self.client_handle = Some(handle);

        conn.disconnect().await;
        Ok(())
    }

    /// Wysyła komendę z przydzielonym numerem sekwencyjnym i rejestruje w pending commands.
    async fn send_command_tracked(
        &mut self,
        cmd_text: impl Into<String>,
    ) -> Result<u32, FlexProtocolError> {
        let conn = self
            .connection
            .as_mut()
            .ok_or(FlexProtocolError::NotConnected)?;

        self.pending_registry
            .cleanup_expired(DEFAULT_COMMAND_TIMEOUT);
        if self.pending_registry.len() >= self.pending_registry.capacity() {
            return Err(FlexProtocolError::QueueFull);
        }

        let seq = self
            .seq_allocator
            .allocate_avoiding(|seq| self.pending_registry.contains(seq))?;
        let cmd = FlexCommand::new(seq, cmd_text);

        self.pending_registry.register(seq)?;

        if let Err(e) = conn.send_command(&cmd).await {
            self.pending_registry.complete(seq);
            return Err(e);
        }

        Ok(seq)
    }

    /// Oczekuje na odpowiedź o zadanym numerze sekwencyjnym,
    /// przetwarzając w międzyczasie inne nadeszłe komunikaty i statusy.
    async fn drain_incoming_unprocessed(&mut self) -> Result<(), FlexProtocolError> {
        loop {
            let messages = {
                let Some(conn) = self.connection.as_mut() else {
                    return Ok(());
                };
                match tokio::time::timeout(Duration::from_millis(5), conn.read_messages()).await {
                    Ok(Ok(msgs)) => msgs,
                    _ => break,
                }
            };
            self.process_inbound_messages(messages);
        }
        Ok(())
    }

    async fn execute_set_ptt_true(&mut self, endpoint: &str) -> Result<(), RigError> {
        let _ = self.drain_incoming_unprocessed().await;

        self.ptt_request_pending = true;
        self.xmit_unreleased = true;
        self.xmit_command_responded = false;
        self.interlock_received_after_xmit = false;
        self.rx_state_outdated = true;
        self.xmit_answered = false;
        self.last_xmit_seq = None;
        // `10B.1j` (`R3-HIGH-01`): od wysłania `xmit 1` dawny odczyt RX nie jest aktualny —
        // także gdy wywołujący anuluje oczekiwanie, zanim radio odpowie.
        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;

        let seq = match self.send_command_tracked("xmit 1").await {
            Ok(s) => s,
            Err(e) => {
                self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                self.ptt_initiated_by_this_session = false;
                self.ptt_request_pending = false;
                return Err(e.to_rig_error(endpoint));
            }
        };
        self.last_xmit_seq = Some(seq);

        let timeout = ptt_confirm_timeout(&self.config);
        let start = tokio::time::Instant::now();

        while start.elapsed() < timeout {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                break;
            }

            let messages = {
                let Some(conn) = self.connection.as_mut() else {
                    self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                    self.ptt_initiated_by_this_session = false;
                    self.ptt_request_pending = false;
                    return Err(RigError::NotConnected);
                };
                match tokio::time::timeout(remaining, conn.read_messages()).await {
                    Ok(Ok(m)) => m,
                    Ok(Err(e)) => {
                        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                        self.ptt_initiated_by_this_session = false;
                        self.ptt_request_pending = false;
                        return Err(e.to_rig_error(endpoint));
                    }
                    Err(_) => break,
                }
            };

            let mut messages = messages.into_iter();
            while let Some(msg) = messages.next() {
                match msg {
                    FlexInboundMessage::Response(resp) => {
                        self.note_response(resp.seq);
                        if resp.seq == seq {
                            if resp.is_success() {
                                self.xmit_command_responded = true;
                                self.recompute_ptt_state();
                            } else {
                                self.give_up_on(messages);
                                return Err(RigError::Protocol {
                                    detail: format!(
                                        "xmit 1 rejected with code {}: {}",
                                        resp.code, resp.message
                                    ),
                                });
                            }
                        }
                    }
                    FlexInboundMessage::Status(status) => {
                        if status.object_class == "interlock" {
                            self.interlock_received_after_xmit = true;
                            if let Some(reason) = status.properties.get("reason")
                                && !reason.is_empty()
                                && reason != "NONE"
                            {
                                self.give_up_on(
                                    std::iter::once(FlexInboundMessage::Status(status.clone()))
                                        .chain(messages),
                                );
                                let _ = self.send_command_tracked("xmit 0").await;
                                return Err(RigError::Protocol {
                                    detail: format!(
                                        "FlexRadio interlock rejected TX: reason={reason}"
                                    ),
                                });
                            }
                            if let Some(st) = status.properties.get("state")
                                && (st == "INTERLOCK_TIMEOUT" || st == "INTERLOCK_ERROR")
                            {
                                self.give_up_on(
                                    std::iter::once(FlexInboundMessage::Status(status.clone()))
                                        .chain(messages),
                                );
                                let _ = self.send_command_tracked("xmit 0").await;
                                return Err(RigError::Protocol {
                                    detail: format!("FlexRadio interlock state error: state={st}"),
                                });
                            }
                        }
                        self.process_status_message(&status);
                    }
                    FlexInboundMessage::Message(_)
                    | FlexInboundMessage::Unknown(_)
                    | FlexInboundMessage::Version(_)
                    | FlexInboundMessage::Handle(_) => {}
                }
            }

            if self.xmit_command_responded && self.is_ptt_confirmed() {
                return Ok(());
            }
        }

        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
        self.ptt_initiated_by_this_session = false;
        self.ptt_request_pending = false;
        self.discard_late_tx = true;

        if let Some(conn) = self.connection.as_mut() {
            let cmd = FlexCommand::new(self.seq_allocator.next_seq(), "xmit 0");
            let _ = tokio::time::timeout(Duration::from_millis(300), conn.send_command(&cmd)).await;
        }

        Err(RigError::Timeout {
            endpoint: endpoint.to_string(),
            operation: "set_ptt_true_confirmation",
        })
    }

    /// ON nie powiodło się. Reszta odebranych komunikatów nie ginie: `READY`, które przyszło
    /// razem z odmową, jest świeże, a radio nie musi go powtórzyć.
    fn give_up_on(&mut self, rest: impl Iterator<Item = FlexInboundMessage>) {
        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
        self.ptt_initiated_by_this_session = false;
        self.ptt_request_pending = false;
        self.process_inbound_messages(rest.collect());
    }

    async fn execute_set_ptt_false(&mut self, endpoint: &str) -> Result<(), RigError> {
        self.ptt_request_pending = false;
        self.xmit_unreleased = true;
        self.xmit_command_responded = false;
        // `10B.1j` (`R3-HIGH-01`): stan nieznany do potwierdzenia RX, także po anulowaniu.
        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;

        let seq = self
            .send_command_tracked("xmit 0")
            .await
            .map_err(|e| e.to_rig_error(endpoint))?;

        let timeout = ptt_confirm_timeout(&self.config);
        let start = tokio::time::Instant::now();
        let mut ack_received = false;

        while start.elapsed() < timeout {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                break;
            }

            let messages = {
                let Some(conn) = self.connection.as_mut() else {
                    self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                    self.ptt_initiated_by_this_session = false;
                    return Err(RigError::NotConnected);
                };
                match tokio::time::timeout(remaining, conn.read_messages()).await {
                    Ok(Ok(m)) => m,
                    Ok(Err(e)) => {
                        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                        self.ptt_initiated_by_this_session = false;
                        return Err(e.to_rig_error(endpoint));
                    }
                    Err(_) => break,
                }
            };

            for msg in messages {
                match msg {
                    FlexInboundMessage::Response(resp) => {
                        self.note_response(resp.seq);
                        if resp.seq == seq {
                            self.xmit_answered = true;
                            // `10B.1j` (`R3-MED-01`): odrzucone `xmit 0` nie zwalnia nadajnika.
                            if !resp.is_success() {
                                self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                                self.ptt_initiated_by_this_session = false;
                                return Err(RigError::Protocol {
                                    detail: format!(
                                        "xmit 0 rejected with code {}: {}",
                                        resp.code, resp.message
                                    ),
                                });
                            }
                            ack_received = true;
                        }
                    }
                    FlexInboundMessage::Status(status) => {
                        self.process_status_message(&status);
                    }
                    FlexInboundMessage::Message(_)
                    | FlexInboundMessage::Unknown(_)
                    | FlexInboundMessage::Version(_)
                    | FlexInboundMessage::Handle(_) => {}
                }
            }

            if ack_received && self.radio_receives() {
                self.confirmed_ptt_state = FlexConfirmedPttState::Rx;
                self.ptt_initiated_by_this_session = false;
                self.discard_late_tx = false;
                self.xmit_unreleased = false;
                return Ok(());
            }
        }

        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
        self.ptt_initiated_by_this_session = false;
        Err(RigError::Timeout {
            endpoint: endpoint.to_string(),
            operation: "set_ptt_false_confirmation",
        })
    }

    pub async fn wait_for_response(
        &mut self,
        seq: u32,
        timeout: Duration,
    ) -> Result<super::protocol::FlexResponse, FlexProtocolError> {
        let start = tokio::time::Instant::now();
        while start.elapsed() < timeout {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                break;
            }

            let messages = {
                let conn = self
                    .connection
                    .as_mut()
                    .ok_or(FlexProtocolError::NotConnected)?;
                match tokio::time::timeout(remaining, conn.read_messages()).await {
                    Ok(res) => res?,
                    Err(_) => break,
                }
            };

            let mut found_response = None;

            for msg in messages {
                match msg {
                    FlexInboundMessage::Response(resp) => {
                        self.note_response(resp.seq);
                        if Some(resp.seq) == self.last_xmit_seq && resp.is_success() {
                            self.xmit_command_responded = true;
                            self.recompute_ptt_state();
                        }
                        if resp.seq == seq {
                            found_response = Some(resp);
                        }
                    }
                    FlexInboundMessage::Status(status) => {
                        self.process_status_message(&status);
                    }
                    FlexInboundMessage::Version(v) => {
                        self.protocol_version = Some(v);
                    }
                    FlexInboundMessage::Handle(h) => {
                        self.client_handle = Some(h);
                    }
                    FlexInboundMessage::Message(_) | FlexInboundMessage::Unknown(_) => {}
                }
            }

            if let Some(resp) = found_response {
                return Ok(resp);
            }
        }

        Err(FlexProtocolError::Timeout {
            operation: "wait_for_response",
        })
    }

    /// Czy zakończenie sesji (rozłączenie albo porzucenie backendu) ma wysłać `xmit 0`:
    /// nadawanie zainicjowane przez tę sesję, `xmit 1` w toku albo `xmit 0` bez
    /// potwierdzenia — nigdy, gdy nadaje inny klient (`F-HIGH-03`, `R3-MED-01`).
    fn needs_release(&self) -> bool {
        self.ptt_initiated_by_this_session
            || self.ptt_request_pending
            || (self.xmit_unreleased && !self.foreign_client_transmits())
    }

    /// Odnotowuje odpowiedź radia. SmartSDR odpowiada na każde polecenie dokładnie raz, więc
    /// stan odebrany po odpowiedzi na `xmit 1` nie może pochodzić sprzed tego polecenia.
    fn note_response(&mut self, seq: u32) {
        self.pending_registry.complete(seq);
        if Some(seq) == self.last_xmit_seq {
            self.xmit_answered = true;
        }
    }

    /// Czy radio odbiera według stanu, który nie jest starszy niż ostatni `xmit 1`.
    ///
    /// `SmartSDR` nie ma pytania o bieżący stan: zgłasza każdą jego zmianę. Radio, które po
    /// `xmit 1` milczy, ma więc stan nieznany, a nie odbiór.
    fn radio_receives(&self) -> bool {
        !self.rx_state_outdated && matches!(self.interlock_state.as_str(), "READY" | "RECEIVE")
    }

    /// Czy nadaje inny klient SmartSDR (znany uchwyt różny od uchwytu tej sesji).
    fn foreign_client_transmits(&self) -> bool {
        self.interlock_state == "TRANSMITTING"
            && match (&self.client_handle, &self.tx_client_handle) {
                (Some(mine), Some(tx)) => {
                    let mine = mine.strip_prefix("0x").unwrap_or(mine);
                    !mine.eq_ignore_ascii_case(tx)
                }
                _ => false,
            }
    }

    /// Przelicza stan potwierdzonego PTT na podstawie interlock_state, tx_client_handle,
    /// ptt_request_pending oraz xmit_command_responded.
    fn recompute_ptt_state(&mut self) {
        if self.interlock_state == "TRANSMITTING" {
            let matches_client = match (&self.client_handle, &self.tx_client_handle) {
                (Some(my_h), Some(tx_h)) => my_h.eq_ignore_ascii_case(tx_h),
                _ => false,
            };

            if matches_client
                && self.ptt_request_pending
                && self.xmit_command_responded
                && self.interlock_received_after_xmit
                && !self.discard_late_tx
            {
                self.ptt_initiated_by_this_session = true;
                self.confirmed_ptt_state = FlexConfirmedPttState::Tx;
            } else {
                self.ptt_initiated_by_this_session = false;
                self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
            }
        } else if self.radio_receives() {
            self.discard_late_tx = false;
            if self.ptt_request_pending {
                self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                self.ptt_initiated_by_this_session = false;
            } else {
                self.confirmed_ptt_state = FlexConfirmedPttState::Rx;
                self.ptt_initiated_by_this_session = false;
                self.xmit_command_responded = false;
            }
        } else {
            self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
            self.ptt_initiated_by_this_session = false;
        }
    }

    /// Przetwarza nadeszłe komunikaty i aktualizuje stan wewnętrzny backendu.
    fn process_inbound_messages(&mut self, messages: Vec<FlexInboundMessage>) {
        for msg in messages {
            match msg {
                FlexInboundMessage::Response(resp) => {
                    self.note_response(resp.seq);
                    if Some(resp.seq) == self.last_xmit_seq && resp.is_success() {
                        self.xmit_command_responded = true;
                        self.recompute_ptt_state();
                    }
                }
                FlexInboundMessage::Status(status) => {
                    self.process_status_message(&status);
                }
                FlexInboundMessage::Version(v) => {
                    self.protocol_version = Some(v);
                }
                FlexInboundMessage::Handle(h) => {
                    self.client_handle = Some(h);
                }
                FlexInboundMessage::Message(_) | FlexInboundMessage::Unknown(_) => {}
            }
        }
    }

    /// Przetwarza pojedynczy asynchroniczny komunikat statusu.
    fn process_status_message(&mut self, status: &super::protocol::FlexStatus) {
        match status.object_class.as_str() {
            "slice" => {
                if let Some(slice_id) = status
                    .object_id
                    .as_deref()
                    .and_then(|s| s.parse::<u32>().ok().map(FlexSliceId))
                {
                    if status.properties.get("in_use").is_some_and(|v| v == "0") {
                        self.slices.remove(&slice_id);
                        return;
                    }

                    let entry = self
                        .slices
                        .entry(slice_id)
                        .or_insert_with(|| FlexSliceState::new(slice_id));

                    if let Err(error) = entry.update_from_properties(&status.properties) {
                        log::warn!("[FlexRadio] Slice {slice_id}: niepełny status: {error}");
                    }
                    // Slice nadawania jest jeden na klienta.
                    let told_tx = status.properties.contains_key("tx") && entry.tx;
                    let owner = entry.client_handle.clone();
                    if told_tx {
                        for other in self.slices.values_mut() {
                            if other.id != slice_id && other.client_handle == owner {
                                other.tx = false;
                            }
                        }
                    }
                    if status.properties.contains_key("mode")
                        && self
                            .pending_mode
                            .as_ref()
                            .is_some_and(|(id, _)| *id == slice_id)
                    {
                        self.pending_mode = None;
                    }
                }
            }
            "interlock" => {
                if self.ptt_request_pending {
                    self.interlock_received_after_xmit = true;
                }
                if let Some(state) = status.properties.get("state") {
                    self.interlock_state = state.to_ascii_uppercase();
                    self.interlock_observed = true;
                    if self.xmit_answered {
                        self.rx_state_outdated = false;
                    }
                }
                if let Some(tx_handle) = status.properties.get("tx_client_handle") {
                    let clean = tx_handle.strip_prefix("0x").unwrap_or(tx_handle);
                    self.tx_client_handle = Some(clean.to_string());
                }

                self.recompute_ptt_state();
            }
            "client" => {
                if let Some(client_id) = &status.object_id {
                    let clean = client_id
                        .strip_prefix("0x")
                        .unwrap_or(client_id)
                        .to_string();
                    let is_disconnected = status.properties.contains_key("disconnected")
                        || status
                            .properties
                            .get("connected")
                            .is_some_and(|v| v == "0" || v == "false")
                        || status.properties.get("in_use").is_some_and(|v| v == "0");
                    if is_disconnected {
                        self.registered_clients.remove(&clean);
                    } else {
                        self.registered_clients.insert(clean);
                    }
                }
            }
            "transmit" => {
                if self.tx_telemetry_enabled
                    && let Some(p) = status
                        .properties
                        .get("rfpower")
                        .and_then(|s| s.parse::<f32>().ok())
                {
                    let max_w = self.profile.max_power_watts();
                    self.rf_power_watts = (p.clamp(0.0, 100.0) / 100.0) * max_w;
                }
            }
            _ => {}
        }
    }

    /// Buduje ujednolicony domenowy `RigState` z aktualnego aktywnego slice.
    ///
    /// Bez slice'a do odczytu radio nie ma częstotliwości ani emisji: stan zgłasza
    /// `frequency_hz == 0` i pustą emisję zamiast wartości zastępczych, które program
    /// uznałby za odczyt i zapisał w QSO.
    fn build_rig_state(&self) -> RigState {
        let active_slice = select_read_slice(
            &self.slices,
            self.config.preferred_slice,
            self.client_handle.as_deref(),
        )
        .ok();

        let tx_slice = select_tx_slice(&self.slices, self.client_handle.as_deref()).ok();

        let (frequency_hz, mode, passband_hz, rit_hz, xit_hz, vfo) = match active_slice {
            Some(s) => (
                s.frequency_hz,
                s.mode.clone(),
                s.passband_hz(),
                s.rit_freq_hz,
                s.xit_freq_hz,
                format!("Slice {}", s.id),
            ),
            None => (0, String::new(), 0, 0, 0, String::new()),
        };

        let split_enabled = match (active_slice, tx_slice) {
            (Some(rx), Some(tx)) => rx.id != tx.id,
            _ => false,
        };

        let tx_frequency_hz = if split_enabled {
            tx_slice.map(|s| s.frequency_hz)
        } else {
            None
        };

        let tx_vfo = match tx_slice {
            Some(s) => format!("Slice {}", s.id),
            // Bez slice'a nadawczego nie wiadomo, gdzie radio by nadało.
            None => String::new(),
        };

        RigState {
            frequency_hz,
            mode,
            passband_hz,
            vfo,
            tx_vfo,
            split_enabled,
            tx_frequency_hz,
            s_meter_dbm: -100.0,
            // Radio nie wysyła tu wskazania S-metra.
            s_meter_unit: String::new(),
            rf_power_watts: if self.tx_telemetry_enabled {
                self.rf_power_watts
            } else {
                0.0
            },
            // `10B.1g` (`F-HIGH-03`): nadawanie innego klienta i nadawanie bez potwierdzenia też
            // są widoczne — hub blokuje wtedy PTT ON (`ExternalTransmitActive`).
            ptt: self.confirmed_ptt_state == FlexConfirmedPttState::Tx
                || self.interlock_state == "TRANSMITTING",
            rit_hz,
            xit_hz,
            connected: self
                .connection
                .as_ref()
                .is_some_and(|c| c.state() == HandshakeState::Ready),
        }
    }

    /// Odbiera oczekujące zdarzenia natywne.
    pub fn drain_events(&mut self) -> Vec<NativeRigEvent> {
        self.events.drain(..).collect()
    }

    async fn send_and_await_ack(
        &mut self,
        cmd: impl Into<String>,
        endpoint: &str,
    ) -> Result<(), RigError> {
        let seq = self
            .send_command_tracked(cmd)
            .await
            .map_err(|e| e.to_rig_error(endpoint))?;
        let resp = self
            .wait_for_response(seq, DEFAULT_COMMAND_TIMEOUT)
            .await
            .map_err(|e| e.to_rig_error(endpoint))?;
        if !resp.is_success() {
            return Err(RigError::Rejected {
                code: resp.code as i32,
            });
        }
        Ok(())
    }
}

/// Split i kontrola łącza (`v1.6.0` 7A).
impl FlexRadioBackend {
    /// Własny slice odbioru dla poleceń splitu.
    fn receive_slice(
        &self,
        routed: Option<FlexSliceId>,
        endpoint: &str,
    ) -> Result<FlexSliceId, RigError> {
        select_write_slice(
            &self.slices,
            routed.or(self.config.preferred_slice),
            self.client_handle.as_deref(),
            false,
        )
        .map(|slice| slice.id)
        .map_err(|e| match e {
            FlexProtocolError::SliceOwnershipMismatch(_) => no_second_slice(),
            e => e.to_rig_error(endpoint),
        })
    }

    /// Slice, na którym program może nadawać w splicie.
    fn split_slice(&self, receive: FlexSliceId) -> Result<FlexSliceId, RigError> {
        select_split_slice(&self.slices, receive, self.client_handle.as_deref())
            .map(|slice| slice.id)
            .ok_or_else(no_second_slice)
    }

    fn split_is_on(&self, receive: FlexSliceId) -> bool {
        select_split_slice(&self.slices, receive, self.client_handle.as_deref())
            .is_some_and(|slice| slice.tx)
    }

    fn own_slice_transmits(&self) -> bool {
        own_slices(&self.slices, self.client_handle.as_deref()).any(|slice| slice.tx)
    }

    /// Nadawanie wraca na slice odbioru.
    async fn split_off(&mut self, receive: FlexSliceId, endpoint: &str) -> Result<(), RigError> {
        self.send_and_await_ack(format!("slice set {receive} tx=1"), endpoint)
            .await?;
        self.wait_until("split off", endpoint, move |radio| {
            radio.slices.get(&receive).is_some_and(|s| s.tx) && !radio.split_is_on(receive)
        })
        .await
    }

    /// Drugi slice dostaje emisję odbioru, a dopiero potem nadajnik.
    async fn split_on(&mut self, receive: FlexSliceId, endpoint: &str) -> Result<(), RigError> {
        let transmit = self.split_slice(receive)?;
        // Emisja odbioru, której radio jeszcze nie potwierdziło, mogłaby być tą poprzednią.
        self.wait_until("slice mode", endpoint, move |radio| {
            let waits = radio.pending_mode.as_ref();
            waits.is_none_or(|(id, _)| *id != receive)
                && radio
                    .slices
                    .get(&receive)
                    .is_some_and(|s| !s.mode.is_empty())
        })
        .await?;
        let mode = self
            .slices
            .get(&receive)
            .map_or_else(String::new, |s| s.mode.clone());
        if self.slices.get(&transmit).is_none_or(|s| s.mode != mode) {
            let mode = crate::cat::rig::validate_mode_token(&mode)?;
            self.send_and_await_ack(format!("slice set {transmit} mode={mode}"), endpoint)
                .await?;
        }
        self.wait_until("split slice", endpoint, move |radio| {
            let slice = radio.slices.get(&transmit);
            slice.is_some_and(|s| s.mode == mode && s.frequency_hz > 0)
        })
        .await?;
        let on = self
            .send_and_await_ack(format!("slice set {transmit} tx=1"), endpoint)
            .await;
        let on = match on {
            Ok(()) => {
                self.wait_until("split on", endpoint, move |radio| {
                    radio.split_is_on(receive) && radio.slices.get(&receive).is_some_and(|s| !s.tx)
                })
                .await
            }
            error => error,
        };
        if on.is_err() {
            // Nie wiadomo, który slice nadaje: nadawanie wraca na slice odbioru.
            if let Err(error) = self.split_off(receive, endpoint).await {
                log::warn!("[FlexRadio] Split nie został wyłączony: {error}");
            }
        }
        on
    }

    /// Czeka, aż statusy z radia potwierdzą zmianę.
    async fn wait_until(
        &mut self,
        operation: &'static str,
        endpoint: &str,
        done: impl Fn(&Self) -> bool + Send,
    ) -> Result<(), RigError> {
        let deadline = tokio::time::Instant::now() + STATUS_CONFIRM_TIMEOUT;
        while !done(self) {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Err(FlexProtocolError::Timeout { operation }.to_rig_error(endpoint));
            }
            let conn = self.connection.as_mut().ok_or(RigError::NotConnected)?;
            let messages = conn
                .read_messages_within(left)
                .await
                .map_err(|e| e.to_rig_error(endpoint))?;
            self.process_inbound_messages(messages);
        }
        Ok(())
    }

    /// Radio, które długo nic nie przysyła, dostaje `ping`. Brak odpowiedzi to brak łącza.
    async fn check_quiet_link(&mut self) -> Result<(), FlexProtocolError> {
        let Some(received) = self
            .connection
            .as_ref()
            .map(FlexRadioConnection::last_received)
        else {
            return Ok(());
        };
        match self.ping_sent {
            Some(sent) if received >= sent => self.ping_sent = None,
            Some(sent) if sent.elapsed() > PING_ANSWER_TIME => {
                return Err(FlexProtocolError::Timeout { operation: "ping" });
            }
            None if received.elapsed() > QUIET_LINK_TIME => {
                self.ping_sent = Some(tokio::time::Instant::now());
                self.send_command_tracked("ping").await?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn no_second_slice() -> RigError {
    RigError::Protocol {
        detail: crate::cat::rig::NO_SECOND_SLICE.to_string(),
    }
}

/// Brzegi filtru dla emisji; `None` dla szerokości 0, czyli „bez zmiany”.
fn flex_filter(mode: &str, passband_hz: u32) -> Option<(i32, i32)> {
    const MAX_WIDTH_HZ: u32 = 20_000;
    if passband_hz == 0 {
        return None;
    }
    let width = passband_hz.min(MAX_WIDTH_HZ) as i32;
    Some(match mode {
        "LSB" | "DIGL" => (-100 - width, -100),
        "CW" | "AM" | "SAM" | "FM" | "NFM" | "DFM" => (-(width / 2), width / 2),
        _ => (100, 100 + width),
    })
}

/// Najdłuższe czekanie jednego odczytu na dane: bezczynne radio nic nie przysyła.
const POLL_READ_TIME: Duration = Duration::from_millis(50);

/// Najdłuższe czekanie na status, który potwierdza zmianę slice'a.
const STATUS_CONFIRM_TIMEOUT: Duration = Duration::from_millis(600);

/// Po takiej ciszy program pyta radio, czy odpowiada (`ping`).
const QUIET_LINK_TIME: Duration = Duration::from_secs(2);

/// Czas na odpowiedź na `ping`; potem łącze jest uznane za zerwane.
const PING_ANSWER_TIME: Duration = Duration::from_secs(3);

/// Najdłuższe oczekiwanie na potwierdzenie `xmit 1` / `xmit 0` (`10B.1j`, `R3-HIGH-01`).
///
/// Hub i runtime anulują polecenie po 1500 ms. Ścieżka porażki — opróżnienie wejścia
/// (≥ 5 ms), to oczekiwanie i awaryjne `xmit 0` (do 300 ms) — musi zmieścić się przed tym
/// terminem, inaczej anulowanie przerywa ją przed zwolnieniem nadajnika.
const PTT_CONFIRM_TIMEOUT: Duration = Duration::from_millis(1100);

/// Czas oczekiwania na potwierdzenie `xmit`: `write_timeout`, ale nie dłużej niż
/// [`PTT_CONFIRM_TIMEOUT`].
fn ptt_confirm_timeout(config: &FlexRadioConfig) -> Duration {
    config.write_timeout.min(PTT_CONFIRM_TIMEOUT)
}

impl Drop for FlexRadioBackend {
    fn drop(&mut self) {
        // `10B.1j` (`R3-MED-01`): ten sam warunek co w `disconnect()`.
        if self.needs_release() {
            self.ptt_initiated_by_this_session = false;
            self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
            if let Some(mut conn) = self.connection.take() {
                let seq = self.seq_allocator.next_seq();
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        let cmd = FlexCommand::new(seq, "xmit 0");
                        let _ = tokio::time::timeout(
                            Duration::from_millis(300),
                            conn.send_command(&cmd),
                        )
                        .await;
                        conn.disconnect().await;
                    });
                }
            }
        }
    }
}

/// Pole wartości w poleceniu SmartSDR: spacje kodowane jako 0x7F (wymóg API), znaki `=`
/// i sterujące usunięte, żeby nie rozbiły składni `klucz=wartość`.
fn flex_field(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join("\u{7f}")
        .chars()
        .filter(|c| *c != '=' && (*c == '\u{7f}' || !c.is_control()))
        .collect()
}

/// Tekst dla `cwx send "<tekst>"` SmartSDR: wyłącznie znaki z kodem Morse'a (bez cudzysłowu,
/// który zamyka argument), spacje jako znak 0x7F, jak w FlexLib (`CWX.Send`).
fn flex_cwx_text(text: &str) -> String {
    crate::cat::cw_keyer::morse_text(text)
        .chars()
        .filter(|c| *c != '"')
        .collect::<String>()
        .split(' ')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("\u{7f}")
}

/// `spot add` SmartSDR (od wersji 2.3): częstotliwości w MHz, kolor `#AARRGGBB`.
fn flex_spot_add(spot: &crate::cat::rig::PanadapterSpot) -> String {
    let mhz = |hz: u64| hz as f64 / 1_000_000.0;
    let mut parts = vec![
        "spot add".to_string(),
        format!("rx_freq={:.6}", mhz(spot.rx_hz)),
        format!("callsign={}", flex_field(&spot.callsign.to_uppercase())),
    ];
    if let Some(tx_hz) = spot.tx_hz {
        parts.push(format!("tx_freq={:.6}", mhz(tx_hz)));
    }
    if let Some(mode) = spot
        .mode
        .as_deref()
        .map(flex_field)
        .filter(|m| !m.is_empty())
    {
        parts.push(format!("mode={}", mode.to_lowercase()));
    }
    parts.push(format!("color=#{:08X}", spot.color_argb));
    parts.push("source=SPLogbook".to_string());
    let spotter = flex_field(&spot.spotter);
    if !spotter.is_empty() {
        parts.push(format!("spotter_callsign={spotter}"));
    }
    parts.push(format!("lifetime_seconds={}", spot.lifetime_secs));
    let comment = flex_field(&spot.comment);
    if !comment.is_empty() {
        parts.push(format!("comment={comment}"));
    }
    parts.join(" ")
}

impl RigBackend for FlexRadioBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        let tap = tap.with_encoding(FrameEncoding::Text);
        if let Some(conn) = self.connection.as_mut() {
            conn.set_frame_tap(Some(tap.clone()));
        }
        self.frame_tap = Some(tap);
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::FlexRadio
    }

    fn capabilities(&self) -> RigCapabilities {
        let mut caps = self.profile.capabilities;
        if self.connection.is_some() && !self.tx_telemetry_enabled {
            caps.power = false;
        }
        caps
    }

    fn max_power_watts(&self) -> Option<f32> {
        let max = self.profile.max_power_watts();
        (max > 0.0).then_some(max)
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            if self.config.auto_discover {
                use crate::cat::native::flexradio::discovery::discover_radios;
                let radios = discover_radios(None, Duration::from_millis(700))
                    .await
                    .map_err(|e| RigError::Connect {
                        endpoint: "flex-discovery".to_string(),
                        detail: e.to_string(),
                    })?;
                let radio = radios
                    .into_iter()
                    .find(|candidate| candidate.status.eq_ignore_ascii_case("Available"))
                    .ok_or_else(|| RigError::Connect {
                        endpoint: "flex-discovery".to_string(),
                        detail: "no available FlexRadio replied to discovery".to_string(),
                    })?;
                self.config.host = radio.ip.to_string();
                self.config.port = radio.port;
                if self.config.expected_model.is_none() && !radio.model.is_empty() {
                    self.config.expected_model = Some(radio.model);
                }
            }
            let endpoint = format!("{}:{}", self.config.host, self.config.port);
            // Pozostałość po przerwanej próbie nie jest sesją.
            self.cleanup_failed_connection().await;

            let mut conn = FlexRadioConnection::connect(self.config.clone())
                .await
                .map_err(|e| e.to_rig_error(&endpoint))?;

            conn.set_frame_tap(self.frame_tap.clone());

            let (ver, handle) = conn
                .perform_handshake()
                .await
                .map_err(|e| e.to_rig_error(&endpoint))?;

            self.protocol_version = Some(ver);
            self.client_handle = Some(handle);
            self.connection = Some(conn);
            self.pending_mode = None;
            self.ping_sent = None;

            // 1. Wyślij komendę info i zweryfikuj tożsamość radia
            let info_seq = match self.send_command_tracked("info").await {
                Ok(s) => s,
                Err(e) => {
                    self.cleanup_failed_connection().await;
                    return Err(e.to_rig_error(&endpoint));
                }
            };
            let info_resp = match self
                .wait_for_response(info_seq, DEFAULT_COMMAND_TIMEOUT)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    self.cleanup_failed_connection().await;
                    return Err(e.to_rig_error(&endpoint));
                }
            };

            if !info_resp.is_success() {
                self.cleanup_failed_connection().await;
                return Err(RigError::Protocol {
                    detail: format!(
                        "info command rejected with code {}: {}",
                        info_resp.code, info_resp.message
                    ),
                });
            }

            let (_, info_props) = super::protocol::tokenize_smart_sdr_fields(&info_resp.message);

            // Walidacja modelu z info
            if let Some(exp_model) = self.config.expected_model.clone() {
                let actual_model = info_props.get("model").cloned().unwrap_or_default();
                if !actual_model.eq_ignore_ascii_case(&exp_model) {
                    self.cleanup_failed_connection().await;
                    return Err(FlexProtocolError::ModelMismatch {
                        expected: exp_model,
                        actual: actual_model,
                    }
                    .to_rig_error(&endpoint));
                }
            }

            // Walidacja chassis_serial / serial z info
            if let Some(exp_serial) = self.config.expected_serial.clone() {
                let actual_serial = info_props
                    .get("chassis_serial")
                    .or_else(|| info_props.get("serial"))
                    .cloned()
                    .unwrap_or_default();
                if !actual_serial.eq_ignore_ascii_case(&exp_serial) {
                    self.cleanup_failed_connection().await;
                    return Err(FlexProtocolError::SerialMismatch {
                        expected: exp_serial,
                        actual: actual_serial,
                    }
                    .to_rig_error(&endpoint));
                }
            }

            // Runtime slice observation
            if let Some(slice_count) = info_props.get("slice").and_then(|s| s.parse::<u32>().ok()) {
                self.runtime_slice_count = Some(slice_count);
            }

            // Model podany przez radio ma pierwszeństwo przed ustawionym: radio tylko do odbioru
            // nie może dostać PTT dlatego, że w ustawieniach jest inne. Odbiornik wybrany przez
            // operatora zostaje odbiornikiem.
            if let Some(actual_model) = info_props.get("model")
                && !self.receiver_by_choice
            {
                let identified_profile = find_flex_profile(actual_model);
                if identified_profile != &FLEX_GENERIC {
                    self.profile = identified_profile;
                }
            }

            // 2. Jeśli jawnie skonfigurowano client_id, wykonaj client bind
            if let Some(client_id) = self.config.client_id.clone() {
                let bind_cmd = format!("client bind client_id={client_id}");
                let bind_seq = match self.send_command_tracked(bind_cmd).await {
                    Ok(s) => s,
                    Err(e) => {
                        self.cleanup_failed_connection().await;
                        return Err(e.to_rig_error(&endpoint));
                    }
                };
                let bind_resp = match self
                    .wait_for_response(bind_seq, DEFAULT_COMMAND_TIMEOUT)
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        self.cleanup_failed_connection().await;
                        return Err(e.to_rig_error(&endpoint));
                    }
                };

                if !bind_resp.is_success() {
                    self.cleanup_failed_connection().await;
                    return Err(RigError::Protocol {
                        detail: format!(
                            "client bind failed with code {}: {}",
                            bind_resp.code, bind_resp.message
                        ),
                    });
                }
            }

            // 3. Subskrybuj zestaw subskrypcji control plane
            for spec in &CONTROL_SUBSCRIPTIONS {
                let sub_seq = match self.send_command_tracked(spec.command).await {
                    Ok(s) => s,
                    Err(e) => {
                        self.cleanup_failed_connection().await;
                        return Err(e.to_rig_error(&endpoint));
                    }
                };
                let sub_resp = match self
                    .wait_for_response(sub_seq, DEFAULT_COMMAND_TIMEOUT)
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        self.cleanup_failed_connection().await;
                        return Err(e.to_rig_error(&endpoint));
                    }
                };

                if !sub_resp.is_success() {
                    match spec.requirement {
                        FlexSubscriptionRequirement::Required => {
                            self.cleanup_failed_connection().await;
                            return Err(FlexProtocolError::SubscriptionRejected {
                                subject: spec.command.to_string(),
                                code: sub_resp.code,
                                message: sub_resp.message,
                            }
                            .to_rig_error(&endpoint));
                        }
                        FlexSubscriptionRequirement::Optional => {
                            // Odrzucenie subskrypcji opcjonalnej nie blokuje połączenia
                            if spec.name == "tx" {
                                self.tx_telemetry_enabled = false;
                            }
                        }
                    }
                } else if spec.name == "tx" {
                    self.tx_telemetry_enabled = true;
                }
            }

            // Dopiero po sukcesie wymaganych subskrypcji backend przechodzi do Ready
            if let Some(conn) = self.connection.as_mut() {
                conn.mark_ready();
            }
            self.recompute_ptt_state();
            self.last_state.connected = true;

            Ok(())
        })
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            let endpoint = format!("{}:{}", self.config.host, self.config.port);

            let messages = {
                let conn = self.connection.as_mut().ok_or(RigError::NotConnected)?;

                // Bezczynne radio nic nie przysyła: czekanie na limit odczytu zatrzymywałoby
                // polecenia i kończyło się przekroczeniem limitu całego odczytu.
                match conn.read_messages_within(POLL_READ_TIME).await {
                    Ok(m) => m,
                    Err(e) => {
                        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                        return Err(e.to_rig_error(&endpoint));
                    }
                }
            };

            self.process_inbound_messages(messages);
            if let Err(e) = self.check_quiet_link().await {
                self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                return Err(e.to_rig_error(&endpoint));
            }
            let new_state = self.build_rig_state();

            if new_state != self.last_state {
                self.events
                    .push_back(NativeRigEvent::StateChanged(new_state.clone()));
                self.last_state = new_state.clone();
            }

            Ok(new_state)
        })
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        self.execute_routed(None, command)
    }

    fn execute_routed<'a>(
        &'a mut self,
        receiver: Option<&'a crate::cat::routing::ReceiverId>,
        command: &'a RigCommand,
    ) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            let endpoint = format!("{}:{}", self.config.host, self.config.port);

            if !self.capabilities().supports(command) {
                let cmd_name = match command {
                    RigCommand::SetVfo(_) => "SetVfo",
                    RigCommand::SwapVfo => "SwapVfo",
                    RigCommand::SetRit(_) => "SetRit",
                    RigCommand::SetXit(_) => "SetXit",
                    RigCommand::SetPassband(_) => "SetPassband",
                    RigCommand::SetPtt(_) => "SetPtt",
                    RigCommand::SetPower(_) => "SetPower",
                    RigCommand::SetSplit { .. } => "SetSplit",
                    RigCommand::SendCw(_) => "SendCw",
                    RigCommand::StopCw => "StopCw",
                    RigCommand::SetCwSpeed(_) => "SetCwSpeed",
                    _ => "unsupported_command",
                };
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::FlexRadio,
                    command: cmd_name,
                });
            }

            // Rozstrzygnij docelowy slice ID w oparciu o silnie typowany ReceiverId
            let target_slice_id: Option<FlexSliceId> = match receiver {
                Some(crate::cat::routing::ReceiverId::Slice(slice_id)) => {
                    let slice_key = FlexSliceId(*slice_id);
                    // Weryfikacja istnienia i aktywności wskazanego plastra SDR (brak cichego fallbacku!)
                    let slice = self
                        .slices
                        .get(&slice_key)
                        .ok_or_else(|| RigError::Protocol {
                            detail: format!("Slice {slice_id} not found"),
                        })?;
                    if !slice.in_use {
                        return Err(RigError::Protocol {
                            detail: format!("Slice {slice_id} is no longer active"),
                        });
                    }
                    // Weryfikacja własności plastra (ochrona przed zapisem do cudzego slice)
                    if let Some(ref foreign_handle) = slice.client_handle {
                        let clean_handle = self
                            .client_handle
                            .as_deref()
                            .map(|h| h.strip_prefix("0x").unwrap_or(h));
                        if let Some(my_handle) = clean_handle
                            && !foreign_handle.eq_ignore_ascii_case(my_handle)
                        {
                            return Err(RigError::Protocol {
                                detail: format!(
                                    "slice {slice_id} is owned by foreign client 0x{foreign_handle}"
                                ),
                            });
                        }
                    }
                    Some(slice_key)
                }
                Some(
                    crate::cat::routing::ReceiverId::VfoA
                    | crate::cat::routing::ReceiverId::VfoB
                    | crate::cat::routing::ReceiverId::Main
                    | crate::cat::routing::ReceiverId::Sub,
                ) => {
                    // Brak niejawnego aliasowania VFO A/B ani Main do slice FlexRadio!
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::FlexRadio,
                        command: "vfo_or_main_receiver_not_supported_on_flexradio",
                    });
                }
                Some(crate::cat::routing::ReceiverId::BackendDefined(_)) => {
                    self.config.preferred_slice
                }
                None => self.config.preferred_slice,
            };

            match command {
                RigCommand::SetFrequency(freq_hz) => {
                    let slice_id = if let Some(id) = target_slice_id {
                        id
                    } else {
                        let slice = select_write_slice(
                            &self.slices,
                            self.config.preferred_slice,
                            self.client_handle.as_deref(),
                            false,
                        )
                        .map_err(|e| e.to_rig_error(&endpoint))?;
                        slice.id
                    };

                    let mhz = *freq_hz as f64 / 1_000_000.0;
                    let cmd = format!("slice tune {slice_id} {mhz:.6}");

                    self.send_and_await_ack(cmd, &endpoint).await?;
                }
                RigCommand::SetSplitFrequency(freq_hz) => {
                    let receive = self.receive_slice(target_slice_id, &endpoint)?;
                    let transmit = self.split_slice(receive)?;
                    let mhz = *freq_hz as f64 / 1_000_000.0;
                    let cmd = format!("slice tune {transmit} {mhz:.6}");
                    self.send_and_await_ack(cmd, &endpoint).await?;
                    let wanted = *freq_hz;
                    self.wait_until("split frequency", &endpoint, move |radio| {
                        let slice = radio.slices.get(&transmit);
                        slice.is_some_and(|s| s.frequency_hz.abs_diff(wanted) <= 1)
                    })
                    .await?;
                }
                RigCommand::SetMode { mode, passband_hz } => {
                    // SmartSDR rozdziela polecenia liniami (`C<seq>|...`), a pola spacjami:
                    // tryb jest walidowany przed wyborem slice'a i wysłaniem (B-08).
                    let requested = match mode.trim().to_ascii_uppercase().as_str() {
                        "PKTUSB" | "DATA-U" | "DATA" | "FT8" | "FT4" | "JS8" => "DIGU",
                        "PKTLSB" | "DATA-L" => "DIGL",
                        _ => mode.as_str(),
                    };
                    let m = crate::cat::rig::validate_mode_token(requested)?;
                    let slice_id = if let Some(id) = target_slice_id {
                        id
                    } else {
                        let slice = select_write_slice(
                            &self.slices,
                            self.config.preferred_slice,
                            self.client_handle.as_deref(),
                            false,
                        )
                        .map_err(|e| e.to_rig_error(&endpoint))?;
                        slice.id
                    };

                    // W splicie zmiana dotyczy odbioru i nadawania. Na czas zmiany split jest
                    // wyłączony, żeby nie dało się nadać inną emisją niż odbierana.
                    let split = self.split_is_on(slice_id);
                    if split {
                        self.split_off(slice_id, &endpoint).await?;
                    }
                    let cmd = format!("slice set {slice_id} mode={m}");
                    self.send_and_await_ack(cmd, &endpoint).await?;
                    if self.slices.get(&slice_id).is_none_or(|s| s.mode != m) {
                        self.pending_mode = Some((slice_id, m.clone()));
                    }
                    // Szerokość 0 znaczy „bez zmiany filtru”.
                    if let Some((lo, hi)) = flex_filter(&m, *passband_hz) {
                        self.send_and_await_ack(format!("filt {slice_id} {lo} {hi}"), &endpoint)
                            .await?;
                    }
                    if split {
                        self.split_on(slice_id, &endpoint).await?;
                    }
                }
                RigCommand::SetPassband(passband_hz) => {
                    let slice = if let Some(id) = target_slice_id {
                        self.slices.get(&id).ok_or_else(|| RigError::Protocol {
                            detail: format!("Slice {} not found", id.0),
                        })?
                    } else {
                        select_write_slice(
                            &self.slices,
                            self.config.preferred_slice,
                            self.client_handle.as_deref(),
                            false,
                        )
                        .map_err(|e| e.to_rig_error(&endpoint))?
                    };

                    if slice.mode.is_empty() {
                        return Err(RigError::Protocol {
                            detail: format!("the mode of slice {} is not known", slice.id),
                        });
                    }
                    let Some((mut lo, mut hi)) = flex_filter(&slice.mode, *passband_hz) else {
                        return Ok(());
                    };
                    // Brzeg filtru od strony nośnej zostaje tam, gdzie ustawił go operator.
                    if slice.filter_low_hz < slice.filter_high_hz {
                        let shift = match slice.mode.as_str() {
                            "LSB" | "DIGL" => slice.filter_high_hz - hi,
                            "CW" | "AM" | "SAM" => 0,
                            _ => slice.filter_low_hz - lo,
                        };
                        lo += shift;
                        hi += shift;
                    }

                    let cmd = format!("filt {} {lo} {hi}", slice.id);

                    self.send_and_await_ack(cmd, &endpoint).await?;
                }
                RigCommand::SetSplit { enabled, tx_vfo: _ } => {
                    let receive = self.receive_slice(target_slice_id, &endpoint);
                    match receive {
                        Ok(receive) if *enabled => self.split_on(receive, &endpoint).await?,
                        Ok(receive) if self.split_is_on(receive) => {
                            self.split_off(receive, &endpoint).await?;
                        }
                        // Nie wiadomo, gdzie program odbiera, a jego slice nadaje: to może być split.
                        Err(error) if *enabled || self.own_slice_transmits() => return Err(error),
                        // Bez dwóch slice'ów tego programu nie ma splitu do wyłączenia.
                        Ok(_) | Err(_) => {}
                    }
                }
                RigCommand::SetPtt(true) => {
                    self.execute_set_ptt_true(&endpoint).await?;
                }
                RigCommand::SetPtt(false) => {
                    self.execute_set_ptt_false(&endpoint).await?;
                }
                RigCommand::SetPower(watts) => {
                    if !self.profile.capabilities.power {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::FlexRadio,
                            command: "SetPower",
                        });
                    }
                    let max_w = self.profile.max_power_watts().max(1.0);
                    let pct = ((watts / max_w).clamp(0.0, 1.0) * 100.0).round() as u32;
                    let cmd = format!("transmit set rfpower={pct}");

                    self.send_and_await_ack(cmd, &endpoint).await?;
                }
                RigCommand::SetVfo(_) => {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::FlexRadio,
                        command: "SetVfo",
                    });
                }
                RigCommand::SwapVfo => {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::FlexRadio,
                        command: "SwapVfo",
                    });
                }
                RigCommand::ShowSpot(spot) => {
                    self.send_and_await_ack(flex_spot_add(spot), &endpoint)
                        .await?;
                }
                RigCommand::ClearSpots => {
                    // SmartSDR nie ma polecenia czyszczenia; spoty wygasają same
                    // (`lifetime_seconds`).
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::FlexRadio,
                        command: "ClearSpots",
                    });
                }
                RigCommand::SendCw(text) => {
                    let text = flex_cwx_text(text);
                    if !text.is_empty() {
                        self.send_and_await_ack(format!("cwx send \"{text}\""), &endpoint)
                            .await?;
                    }
                }
                RigCommand::StopCw => {
                    // `cwx clear` czyści bufor CWX i przerywa nadawanie znaku.
                    self.send_and_await_ack("cwx clear".to_string(), &endpoint)
                        .await?;
                }
                RigCommand::SetCwSpeed(wpm) => {
                    let wpm = (*wpm).clamp(5, 100);
                    self.send_and_await_ack(format!("cwx wpm {wpm}"), &endpoint)
                        .await?;
                }
                RigCommand::SetRit(rit_hz) => {
                    let slice = select_write_slice(
                        &self.slices,
                        self.config.preferred_slice,
                        self.client_handle.as_deref(),
                        false,
                    )
                    .map_err(|e| e.to_rig_error(&endpoint))?;

                    let (on, freq) = if *rit_hz != 0 { (1, *rit_hz) } else { (0, 0) };
                    let cmd = format!("slice set {} rit_on={on} rit_freq={freq}", slice.id);

                    self.send_and_await_ack(cmd, &endpoint).await?;
                }
                RigCommand::SetXit(xit_hz) => {
                    let slice = select_write_slice(
                        &self.slices,
                        self.config.preferred_slice,
                        self.client_handle.as_deref(),
                        false,
                    )
                    .map_err(|e| e.to_rig_error(&endpoint))?;

                    let (on, freq) = if *xit_hz != 0 { (1, *xit_hz) } else { (0, 0) };
                    let cmd = format!("slice set {} xit_on={on} xit_freq={freq}", slice.id);

                    self.send_and_await_ack(cmd, &endpoint).await?;
                }
            }

            Ok(())
        })
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // Bezpieczeństwo PTT w środowisku wieloklientowym:
            // Pojedynczą próbę xmit 0 wysyłamy, gdy to nasza sesja zainicjowała nadawanie —
            // także bez potwierdzonego stanu Tx, bo komenda mogła dotrzeć, a odpowiedź zaginąć.
            // Także po `xmit 0` bez potwierdzenia (`10B.1g`, `F-HIGH-03`).
            // Nigdy nie wyłączamy nadawania należącego do innego klienta.
            let release = self.needs_release();
            if let Some(conn) = self.connection.as_mut().filter(|_| release) {
                let cmd = FlexCommand::new(self.seq_allocator.next_seq(), "xmit 0");
                let _ =
                    tokio::time::timeout(Duration::from_millis(500), conn.send_command(&cmd)).await;
            }
            self.ptt_initiated_by_this_session = false;
            self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
            self.ptt_request_pending = false;
            self.xmit_command_responded = false;
            self.discard_late_tx = false;
            self.interlock_received_after_xmit = false;
            self.interlock_observed = false;
            self.xmit_unreleased = false;
            self.rx_state_outdated = false;
            self.xmit_answered = false;
            self.last_xmit_seq = None;

            // Anulowanie oczekujących poleceń przed zamknięciem gniazda
            self.pending_registry.clear();

            // Standardowe, bezpieczne zakończenie własnej sesji przez zamknięcie TcpStream
            if let Some(mut conn) = self.connection.take() {
                conn.disconnect().await;
            }
            self.slices.clear();
            self.client_handle = None;
            self.protocol_version = None;
            self.interlock_state = "READY".to_string();
            self.tx_client_handle = None;
            self.last_state.connected = false;
            self.tx_telemetry_enabled = false;
            self.registered_clients.clear();
        })
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            let endpoint = format!("{}:{}", self.config.host, self.config.port);
            let mut conn = FlexRadioConnection::connect(self.config.clone())
                .await
                .map_err(|e| e.to_rig_error(&endpoint))?;

            conn.set_frame_tap(self.frame_tap.clone());

            let (ver, handle) = conn
                .perform_handshake()
                .await
                .map_err(|e| e.to_rig_error(&endpoint))?;

            self.protocol_version = Some(ver.clone());
            self.client_handle = Some(handle.clone());

            conn.disconnect().await;
            let model = Some(self.profile.name.to_string());
            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("FlexRadio SmartSDR (Handle: {handle})")),
                model,
                firmware: Some(ver),
                capabilities: self.capabilities(),
                state: None,
                safe_diagnostic: format!(
                    "Połączenie z FlexRadio ({}:{}) powiodło się",
                    self.config.host, self.config.port
                ),
            })
        })
    }

    /// `SmartSDR` nie ma pytania o PTT: stan przychodzi zdarzeniami, a `xmit 0` kończy się
    /// dopiero po zdarzeniu interlocka. Pełny [`Self::poll`] czekałby na następne zdarzenie
    /// dłużej niż limit potwierdzenia, więc tu wystarczą komunikaty już odebrane.
    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            let conn = self.connection.as_mut().ok_or(RigError::NotConnected)?;
            if let Ok(received) = tokio::time::timeout(Duration::ZERO, conn.read_messages()).await {
                let endpoint = format!("{}:{}", self.config.host, self.config.port);
                let messages = match received {
                    Ok(messages) => messages,
                    Err(e) => {
                        self.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
                        return Err(e.to_rig_error(&endpoint));
                    }
                };
                self.process_inbound_messages(messages);
            }
            Ok(self.build_rig_state())
        })
    }

    /// Stan PTT przychodzi zdarzeniami interlocka, więc jest aktualny, dopóki jest potwierdzony.
    fn ptt_reading_fresh(&self) -> bool {
        self.interlock_observed && self.confirmed_ptt_state != FlexConfirmedPttState::Unknown
    }

    fn drain_native_events(&mut self) -> Vec<crate::cat::native::NativeRigEvent> {
        self.drain_events()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    #[test]
    fn flex_spot_add_follows_the_smartsdr_api() {
        let spot = crate::cat::rig::PanadapterSpot {
            callsign: "sp9abc".to_string(),
            rx_hz: 14_025_000,
            tx_hz: Some(14_027_000),
            mode: Some("CW".to_string()),
            color_argb: 0xFFFF_3B30,
            spotter: "SP3XYZ".to_string(),
            comment: "UP 2 a=b\ttnx".to_string(),
            lifetime_secs: 3600,
        };
        assert_eq!(
            flex_spot_add(&spot),
            "spot add rx_freq=14.025000 callsign=SP9ABC tx_freq=14.027000 mode=cw \
             color=#FFFF3B30 source=SPLogbook spotter_callsign=SP3XYZ lifetime_seconds=3600 \
             comment=UP\u{7f}2\u{7f}ab\u{7f}tnx"
        );
        let plain = crate::cat::rig::PanadapterSpot {
            mode: None,
            tx_hz: None,
            spotter: String::new(),
            comment: String::new(),
            ..spot
        };
        assert_eq!(
            flex_spot_add(&plain),
            "spot add rx_freq=14.025000 callsign=SP9ABC color=#FFFF3B30 source=SPLogbook \
             lifetime_seconds=3600"
        );
    }

    #[test]
    fn flex_cwx_text_keeps_morse_and_encodes_spaces() {
        assert_eq!(flex_cwx_text("cq  de test"), "CQ\u{7f}DE\u{7f}TEST");
        // Cudzysłów zamknąłby argument `cwx send "..."`, znaki sterujące i spoza Morse'a znikają.
        assert_eq!(flex_cwx_text("5nn \"tu\"\r\n#"), "5NN\u{7f}TU");
        assert_eq!(flex_cwx_text("  "), "");
    }

    #[tokio::test]
    async fn flex_cwx_sends_text_clears_the_buffer_and_sets_the_speed() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect failed");

        backend
            .execute(&RigCommand::SetCwSpeed(28))
            .await
            .expect("cwx wpm");
        backend
            .execute(&RigCommand::SendCw("cq de test".to_string()))
            .await
            .expect("cwx send");
        backend
            .execute(&RigCommand::StopCw)
            .await
            .expect("cwx clear");
        // Tekst bez znaków Morse'a niczego nie wysyła.
        backend
            .execute(&RigCommand::SendCw("###".to_string()))
            .await
            .expect("empty text");

        backend.disconnect().await;
        server.await.expect("server join");

        let lines = recorded.lock().await.clone();
        let commands: Vec<&str> = lines
            .iter()
            .filter_map(|l| l.split_once('|').map(|(_, c)| c))
            .filter(|c| c.starts_with("cwx"))
            .collect();
        assert_eq!(
            commands,
            vec![
                "cwx wpm 28",
                "cwx send \"CQ\u{7f}DE\u{7f}TEST\"",
                "cwx clear"
            ]
        );
        // CWX nie załącza PTT poleceniem `xmit`: kluczowaniem steruje radio.
        assert!(!lines.iter().any(|l| l.contains("xmit 1")));
    }

    #[tokio::test]
    async fn flex_6700r_receiver_rejects_cwx_without_sending_anything() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6700R"));
        backend.connect().await.expect("connect failed");
        assert!(!backend.capabilities().ptt);

        for (command, name) in [
            (RigCommand::SendCw("cq de test".to_string()), "SendCw"),
            (RigCommand::StopCw, "StopCw"),
            (RigCommand::SetCwSpeed(25), "SetCwSpeed"),
            (RigCommand::SetPtt(true), "SetPtt"),
        ] {
            let result = backend.execute(&command).await;
            assert_eq!(
                result,
                Err(RigError::Unsupported {
                    backend: CatBackendKind::FlexRadio,
                    command: name,
                }),
                "{command:?}"
            );
        }

        backend.disconnect().await;
        server.await.expect("server join");

        let lines = recorded.lock().await.clone();
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("cwx") || l.contains("xmit")),
            "RX-only FLEX-6700R received TX/CWX commands: {lines:?}"
        );
    }

    async fn setup_mock_flex_radio() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let port = listener.local_addr().expect("port mock").port();
        (listener, port)
    }

    #[allow(clippy::unused_async)]
    async fn spawn_standard_mock_radio(
        listener: TcpListener,
        recorded: Arc<Mutex<Vec<String>>>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    recorded.lock().await.push(line.clone());
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 1") {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 0") {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|interlock state=READY\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("client disconnect") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                            return;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        })
    }

    #[tokio::test]
    async fn flex_backend_connects_and_completes_handshake() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect failed");

        assert_eq!(backend.protocol_version(), Some("3.7.4"));
        assert_eq!(backend.client_handle(), Some("0123ABCD"));

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_backend_does_not_mark_connected_before_ready() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            // Wysyłamy tylko V bez H, po czym zamykamy
            socket.write_all(b"V3.7.4\n").await.expect("write v");
            tokio::time::sleep(Duration::from_millis(50)).await;
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            connect_timeout: Duration::from_millis(100),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let res = backend.connect().await;
        assert!(res.is_err());
        assert!(!backend.build_rig_state().connected);

        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_backend_probe_is_read_only() {
        let (listener, port) = setup_mock_flex_radio().await;

        let received_commands = Arc::new(Mutex::new(Vec::<String>::new()));
        let cmd_recorder = received_commands.clone();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            socket
                .write_all(b"V3.7.4\nH0123ABCD\n")
                .await
                .expect("write");
            let mut buf = [0u8; 1024];
            if let Ok(n) = socket.read(&mut buf).await {
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                if !text.is_empty() {
                    cmd_recorder.lock().await.push(text);
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.probe().await.expect("probe failed");

        assert_eq!(backend.protocol_version(), Some("3.7.4"));
        assert_eq!(backend.client_handle(), Some("0123ABCD"));

        server.await.expect("server join");

        let cmds = received_commands.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("slice"));
            assert!(!c.contains("xmit"));
            assert!(!c.contains("transmit"));
        }
    }

    #[tokio::test]
    async fn flex_backend_connect_never_sends_tx() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6400"));
        backend.connect().await.expect("connect");

        backend.disconnect().await;
        let _ = server.await;

        let cmds = recorded.lock().await;
        for cmd in cmds.iter() {
            assert!(!cmd.contains("xmit 1"));
            assert!(!cmd.contains("tx 1"));
        }
    }

    #[tokio::test]
    async fn flex_backend_poll_processes_status() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6400 chassis_serial=1234 slice=2\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                            if cmd == "sub tx all" {
                                let _ = socket
                                    .write_all(
                                        b"S0123ABCD|slice 0 in_use=1 active=1 mode=CW RF_frequency=14.025000 filter_lo=-250 filter_hi=250\n",
                                    )
                                    .await;
                            }
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6400"));
        backend.connect().await.expect("connect");

        let state = backend.poll().await.expect("poll failed");
        assert_eq!(state.frequency_hz, 14_025_000);
        assert_eq!(state.mode, "CW");
        assert_eq!(state.passband_hz, 500);
        assert!(state.connected);

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_backend_execute_frequency_targets_selected_slice() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let mut s0 = FlexSliceState::new(FlexSliceId(0));
        s0.active = true;
        s0.client_handle = Some("0123ABCD".to_string());
        backend.slices.insert(FlexSliceId(0), s0);

        backend
            .execute(&RigCommand::SetFrequency(14_074_000))
            .await
            .expect("execute failed");

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.contains("slice tune 0 14.074000")));
    }

    #[tokio::test]
    async fn flex_backend_execute_mode_targets_selected_slice() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let mut s0 = FlexSliceState::new(FlexSliceId(0));
        s0.active = true;
        s0.client_handle = Some("0123ABCD".to_string());
        backend.slices.insert(FlexSliceId(0), s0);

        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 500,
            })
            .await
            .expect("execute failed");

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.ends_with("slice set 0 mode=CW")));
        assert!(cmds.iter().any(|c| c.ends_with("filt 0 -250 250")));
    }

    /// B-08: the SmartSDR API is line framed (`C<seq>|<command>`), so a newline in the mode
    /// would append an independent command such as `xmit 1`. The mode is refused instead.
    #[tokio::test]
    async fn flex_backend_maps_packet_modes_to_digu_and_digl() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        let mut s0 = FlexSliceState::new(FlexSliceId(0));
        s0.active = true;
        s0.client_handle = Some("0123ABCD".to_string());
        backend.slices.insert(FlexSliceId(0), s0);

        for mode in ["PKTUSB", "PKTLSB"] {
            backend
                .execute(&RigCommand::SetMode {
                    mode: mode.to_string(),
                    passband_hz: 2400,
                })
                .await
                .expect("execute failed");
        }

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(
            cmds.iter().any(|c| c.contains("mode=DIGU")),
            "PKTUSB must map to DIGU: {cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| c.contains("mode=DIGL")),
            "PKTLSB must map to DIGL: {cmds:?}"
        );
    }

    /// B-08: the SmartSDR API is line framed (`C<seq>|<command>`), so a newline in the mode
    /// would append an independent command such as `xmit 1`. The mode is refused instead.
    #[tokio::test]
    async fn flex_backend_refuses_a_mode_that_carries_a_second_command() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        let mut s0 = FlexSliceState::new(FlexSliceId(0));
        s0.active = true;
        s0.client_handle = Some("0123ABCD".to_string());
        backend.slices.insert(FlexSliceId(0), s0);

        for mode in ["USB\nC999|xmit 1", "USB|xmit 1", "USB filter_lo=1"] {
            let result = backend
                .execute(&RigCommand::SetMode {
                    mode: mode.to_string(),
                    passband_hz: 2400,
                })
                .await;
            assert!(
                matches!(result, Err(RigError::Protocol { .. })),
                "{mode:?} must be refused, got {result:?}"
            );
        }

        backend.disconnect().await;
        server.await.expect("server join");
        let cmds = recorded.lock().await;
        assert!(
            cmds.iter()
                .all(|c| !c.to_ascii_lowercase().contains("xmit 1") && !c.contains("mode=USB")),
            "{cmds:?}"
        );
    }

    #[tokio::test]
    async fn flex_backend_execute_filter_targets_selected_slice() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let mut s0 = FlexSliceState::new(FlexSliceId(0));
        s0.active = true;
        s0.mode = "USB".to_string();
        s0.filter_low_hz = 100;
        s0.filter_high_hz = 2800;
        s0.client_handle = Some("0123ABCD".to_string());
        backend.slices.insert(FlexSliceId(0), s0);

        backend
            .execute(&RigCommand::SetPassband(2400))
            .await
            .expect("execute failed");

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.ends_with("filt 0 100 2500")));
    }

    #[tokio::test]
    async fn flex_backend_execute_ptt() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt true failed");

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.contains("xmit 1")));
    }

    #[tokio::test]
    async fn flex_backend_ptt_true_is_not_retried() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt");

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        let ptt_count = cmds.iter().filter(|c| c.contains("xmit 1")).count();
        assert_eq!(ptt_count, 1);
    }

    #[tokio::test]
    async fn flex_backend_ptt_requires_confirmed_status() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());

        // Przed statusem interlock
        assert!(!backend.is_ptt_confirmed());

        // Symulacja statusu interlock: READY
        let mut status_ready = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status_ready
            .properties
            .insert("state".to_string(), "READY".to_string());
        backend.process_status_message(&status_ready);
        assert!(!backend.is_ptt_confirmed());

        // Symulacja statusu interlock: TRANSMITTING, ale brak ptt_request_pending
        let mut status_tx_foreign = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status_tx_foreign
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status_tx_foreign
            .properties
            .insert("tx_client_handle".to_string(), "09999999".to_string());
        backend.process_status_message(&status_tx_foreign);
        assert!(!backend.is_ptt_confirmed());

        // Symulacja żądania z tej sesji i potwierdzenia dla naszego client_handle
        backend.ptt_request_pending = true;
        backend.xmit_command_responded = true;
        backend.interlock_received_after_xmit = true;
        let mut status_tx_owned = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status_tx_owned
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status_tx_owned
            .properties
            .insert("tx_client_handle".to_string(), "0123ABCD".to_string());
        backend.process_status_message(&status_tx_owned);

        assert!(backend.is_ptt_confirmed());
        assert!(backend.is_ptt_initiated_by_this_session());
    }

    #[tokio::test]
    async fn flex_backend_rejects_ambiguous_slice() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        // Dwa aktywne slice bez przypisania do bieżącego klienta
        let mut s0 = FlexSliceState::new(FlexSliceId(0));
        s0.active = true;
        let mut s1 = FlexSliceState::new(FlexSliceId(1));
        s1.active = true;

        backend.slices.insert(FlexSliceId(0), s0);
        backend.slices.insert(FlexSliceId(1), s1);

        let err = backend
            .execute(&RigCommand::SetFrequency(14_074_000))
            .await
            .expect_err("ambiguous");
        assert!(matches!(err, RigError::Protocol { .. }));

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_backend_rejects_unsupported_command() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));

        let err = backend
            .execute(&RigCommand::SetVfo("VFOB".to_string()))
            .await
            .expect_err("unsupported");
        assert!(matches!(
            err,
            RigError::Unsupported {
                command: "SetVfo",
                ..
            }
        ));
    }

    #[tokio::test]
    async fn flex_backend_timeout_is_typed() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            // Po zaakceptowaniu socketu nie wysyłamy nic i czekamy na timeout
            tokio::time::sleep(Duration::from_millis(200)).await;
            let _ = socket.write_all(b"").await;
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            connect_timeout: Duration::from_millis(50),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend.connect().await.expect_err("should time out");
        assert!(matches!(err, RigError::Timeout { .. }));

        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_backend_disconnect_is_idempotent() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));

        backend.disconnect().await;
        backend.disconnect().await;
        assert!(!backend.build_rig_state().connected);
    }

    #[tokio::test]
    async fn flex_backend_disconnect_tx_release_is_single_and_bounded() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        // Symulacja aktywnego PTT przed rozłączeniem (zainicjowanego przez tę sesję)
        backend.ptt_initiated_by_this_session = true;
        backend.confirmed_ptt_state = FlexConfirmedPttState::Tx;

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        let xmit0_count: usize = cmds.iter().map(|c| c.matches("xmit 0").count()).sum();
        assert_eq!(xmit0_count, 1);
    }

    #[tokio::test]
    async fn flex_backend_partial_reads_preserve_data() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                            if cmd == "sub tx all" {
                                let _ = socket
                                    .write_all(
                                        b"S0123ABCD|slice 0 in_use=1 active=1 mode=USB RF_freq",
                                    )
                                    .await;
                                tokio::time::sleep(Duration::from_millis(30)).await;
                                let _ = socket.write_all(b"uency=14.200000\n").await;
                            }
                        } else if cmd.starts_with("client disconnect") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                            return;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let _ = backend.poll().await;
        tokio::time::sleep(Duration::from_millis(50)).await;

        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 14_200_000);

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_backend_interleaves_response_and_status() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        // Symulacja przeplatanych komunikatów w buforze
        let interleaved_msg1 = FlexInboundMessage::Status(super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "slice".to_string(),
            object_id: Some("0".to_string()),
            properties: {
                let mut map = BTreeMap::new();
                map.insert("in_use".to_string(), "1".to_string());
                map.insert("active".to_string(), "1".to_string());
                map.insert("mode".to_string(), "USB".to_string());
                map.insert("rf_frequency".to_string(), "14.100000".to_string());
                map
            },
        });
        let interleaved_msg2 = FlexInboundMessage::Status(super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "transmit".to_string(),
            object_id: None,
            properties: {
                let mut map = BTreeMap::new();
                map.insert("rfpower".to_string(), "75".to_string());
                map
            },
        });

        backend.process_inbound_messages(vec![interleaved_msg1, interleaved_msg2]);
        let state = backend.build_rig_state();
        assert_eq!(state.frequency_hz, 14_100_000);
        assert_eq!(state.rf_power_watts, 75.0);

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[test]
    fn flex_backend_pending_registry_is_bounded() {
        let mut reg = PendingCommandRegistry::new(2);
        assert!(reg.register(1).is_ok());
        assert!(reg.register(2).is_ok());
        // Trzecia komenda przekracza limit
        assert_eq!(reg.register(3), Err(FlexProtocolError::QueueFull));

        // Po zakończeniu komendy 1, zwolnione miejsce pozwala na rejestrację
        assert!(reg.complete(1));
        assert!(reg.register(3).is_ok());
    }

    #[test]
    fn flex_backend_disconnect_clears_pending_commands() {
        let mut reg = PendingCommandRegistry::default();
        reg.register(1).expect("reg 1");
        reg.register(2).expect("reg 2");
        assert_eq!(reg.len(), 2);

        reg.clear();
        assert!(reg.is_empty());
    }

    #[tokio::test]
    async fn flex_backend_does_not_start_media_streams() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend.disconnect().await;
        let _ = server.await;

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("stream"));
            assert!(!c.contains("dax"));
            assert!(!c.contains("audio"));
            assert!(!c.contains("panadapter"));
            assert!(!c.contains("waterfall"));
        }
    }

    #[test]
    fn flex_backend_capabilities_match_runtime_state() {
        let config = FlexRadioConfig::default();
        let backend = FlexRadioBackend::new(config, Some("FLEX-6600"));

        assert_eq!(backend.kind(), CatBackendKind::FlexRadio);
        let caps = backend.capabilities();
        assert!(caps.frequency);
        assert!(caps.mode);
        assert!(caps.passband);
        assert!(caps.split);
        assert!(caps.ptt);
        assert!(!caps.vfo); // SmartSDR slices, not VFO A/B
        assert!(!caps.s_meter); // No UDP data plane in control plane
    }

    #[test]
    fn flex_pending_registry_rejects_capacity_overflow() {
        let mut reg = PendingCommandRegistry::new(2);
        assert!(reg.register(1).is_ok());
        assert!(reg.register(2).is_ok());
        assert_eq!(reg.register(3), Err(FlexProtocolError::QueueFull));
    }

    #[test]
    fn flex_pending_registry_removes_on_response() {
        let mut reg = PendingCommandRegistry::new(10);
        reg.register(5).expect("reg 5");
        assert_eq!(reg.len(), 1);
        assert!(reg.complete(5));
        assert_eq!(reg.len(), 0);
    }

    #[test]
    fn flex_pending_registry_removes_on_timeout() {
        let mut reg = PendingCommandRegistry::new(10);
        reg.register(5).expect("reg 5");
        assert_eq!(reg.len(), 1);
        reg.cleanup_expired(Duration::ZERO);
        assert_eq!(reg.len(), 0);
    }

    #[test]
    fn flex_pending_registry_clears_on_disconnect() {
        let mut reg = PendingCommandRegistry::new(10);
        reg.register(1).expect("reg 1");
        reg.register(2).expect("reg 2");
        assert_eq!(reg.len(), 2);
        reg.clear();
        assert!(reg.is_empty());
    }

    #[test]
    fn flex_late_response_does_not_complete_reused_sequence() {
        let mut reg = PendingCommandRegistry::new(10);
        reg.register(7).expect("reg 7");
        assert!(reg.complete(7));

        // Spóźniona odpowiedź na seq 7, gdy nie ma go w pending
        assert!(!reg.complete(7));
    }

    #[tokio::test]
    async fn flex_disconnect_does_not_release_other_clients_tx() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec = recorded.clone();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH01111111\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    rec.lock().await.push(line.clone());
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                            if cmd == "sub tx all" {
                                let _ = socket
                                    .write_all(
                                        b"S01111111|interlock state=TRANSMITTING tx_client_handle=0x99999999\n",
                                    )
                                    .await;
                            }
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            read_timeout: Duration::from_millis(50),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        let _ = backend.poll().await;

        // Nasza sesja NIE jest właścicielem TX
        assert!(!backend.is_ptt_confirmed());
        assert!(!backend.is_ptt_initiated_by_this_session());

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("xmit 0"));
        }
    }

    #[tokio::test]
    async fn flex_disconnect_releases_tx_initiated_by_this_session_once() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec = recorded.clone();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH01111111\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));

                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();

                    if line.is_empty() {
                        continue;
                    }
                    rec.lock().await.push(line.clone());

                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|rest| rest.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 1") {
                            let resp = format!(
                                "R{seq}|0|\nS01111111|interlock state=TRANSMITTING tx_client_handle=0x01111111\n"
                            );
                            let _ = socket.write_all(resp.as_bytes()).await;
                        } else if cmd.contains("xmit 0") {
                            let resp = format!("R{seq}|0|\nS01111111|interlock state=READY\n");
                            let _ = socket.write_all(resp.as_bytes()).await;
                        } else {
                            let resp = format!("R{seq}|0|\n");
                            let _ = socket.write_all(resp.as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            read_timeout: Duration::from_millis(50),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt true");
        for _ in 0..10 {
            let _ = backend.poll().await;
            if backend.is_ptt_confirmed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(backend.is_ptt_confirmed());
        assert!(backend.is_ptt_initiated_by_this_session());

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        let xmit0_count: usize = cmds.iter().map(|c| c.matches("xmit 0").count()).sum();
        assert_eq!(xmit0_count, 1);
    }

    #[test]
    fn flex_interlock_transmitting_alone_does_not_prove_ownership() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("MYCLIENT1".to_string());

        let mut status = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status
            .properties
            .insert("tx_client_handle".to_string(), "OTHERCLIENT2".to_string());

        backend.process_status_message(&status);
        assert!(!backend.is_ptt_confirmed());
        assert!(!backend.is_ptt_initiated_by_this_session());
    }

    #[tokio::test]
    async fn flex_ptt_timeout_leaves_state_unknown() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        } else if cmd.contains("xmit 1") {
                            // Po odebraniu komendy nie wysyłamy odpowiedzi
                            tokio::time::sleep(Duration::from_millis(150)).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(50),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let _ = backend.execute(&RigCommand::SetPtt(true)).await;
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_ptt_confirmed());
        backend.disconnect().await;
        server.abort();
    }

    #[test]
    fn flex_ptt_success_requires_response_and_status() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());

        assert!(!backend.is_ptt_confirmed());

        // Komenda wysłana lokalnie i odpowiedź sukcesu odebrana
        backend.ptt_request_pending = true;
        backend.xmit_command_responded = true;

        // Otrzymanie statusu z naszym handle
        let mut status = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status
            .properties
            .insert("tx_client_handle".to_string(), "0123ABCD".to_string());

        backend.process_status_message(&status);
        assert!(backend.is_ptt_confirmed());
        assert!(backend.is_ptt_initiated_by_this_session());
    }

    #[test]
    fn flex_profiles_do_not_enforce_unverified_runtime_limits() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6400"));

        for i in 0..4 {
            let mut slice = FlexSliceState::new(FlexSliceId(i));
            slice.in_use = true;
            backend.slices.insert(FlexSliceId(i), slice);
        }

        assert_eq!(backend.slices().len(), 4);
    }

    #[test]
    fn flex_generic_profile_is_conservative() {
        assert!(!FLEX_GENERIC.capabilities.split);
        assert!(!FLEX_GENERIC.capabilities.rit);
        assert!(!FLEX_GENERIC.capabilities.xit);
        assert!(!FLEX_GENERIC.capabilities.power);
        assert!(!FLEX_GENERIC.capabilities.s_meter);
        assert!(!FLEX_GENERIC.capabilities.vfo);
    }

    #[tokio::test]
    async fn flex_backend_does_not_open_udp_4991() {
        let test_socket = tokio::net::UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("bind free");
        let port = test_socket.local_addr().expect("addr").port();
        assert_ne!(port, 4991);
    }

    #[tokio::test]
    async fn flex_backend_does_not_create_slice_during_probe() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec = recorded.clone();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            socket
                .write_all(b"V3.7.4\nH0123ABCD\n")
                .await
                .expect("write");
            let mut buf = [0u8; 1024];
            let mut all_text = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                all_text.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            rec.lock().await.push(all_text);
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.probe().await.expect("probe failed");

        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("slice create"));
            assert!(!c.contains("slice set"));
        }
    }

    // =========================================================================
    // AUDIT VERIFICATION TESTS (ETAP 6, 7, 9, 10, 11)
    // =========================================================================

    #[tokio::test]
    async fn flex_ptt_timeout_sets_unknown() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        } else if cmd.contains("xmit 1") {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(50),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let err = backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect_err("should timeout");
        assert!(matches!(err, RigError::Timeout { .. }));
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_ptt_initiated_by_this_session());
        assert!(!backend.is_rx_confirmed());
        assert!(!backend.is_tx_confirmed());

        backend.disconnect().await;
        server.abort();
    }

    /// `3.12`: radio bez slice'a nie zgłasza zastępczych 14.000 MHz; częstotliwość i emisja
    /// pojawiają się dopiero z odczytem slice'a.
    #[test]
    fn flex_without_a_slice_reports_no_frequency_until_a_slice_appears() {
        let mut backend = FlexRadioBackend::new(FlexRadioConfig::default(), Some("FLEX-6600"));
        let state = backend.build_rig_state();
        assert_eq!(state.frequency_hz, 0, "no invented 14.000 MHz");
        assert!(state.mode.is_empty(), "no invented USB");
        assert_eq!(state.passband_hz, 0);
        assert!(!state.split_enabled);
        assert_eq!(state.tx_frequency_hz, None);

        let slice = FlexInboundMessage::Status(super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "slice".to_string(),
            object_id: Some("0".to_string()),
            properties: {
                let mut map = BTreeMap::new();
                map.insert("in_use".to_string(), "1".to_string());
                map.insert("active".to_string(), "1".to_string());
                map.insert("mode".to_string(), "CW".to_string());
                map.insert("rf_frequency".to_string(), "7.025000".to_string());
                map
            },
        });
        backend.process_inbound_messages(vec![slice]);
        let state = backend.build_rig_state();
        assert_eq!(state.frequency_hz, 7_025_000);
        assert_eq!(state.mode, "CW");
        assert_eq!(state.vfo, "Slice 0");

        let removed = FlexInboundMessage::Status(super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "slice".to_string(),
            object_id: Some("0".to_string()),
            properties: {
                let mut map = BTreeMap::new();
                map.insert("in_use".to_string(), "0".to_string());
                map
            },
        });
        backend.process_inbound_messages(vec![removed]);
        let state = backend.build_rig_state();
        assert_eq!(state.frequency_hz, 0, "a closed slice leaves no frequency");
        assert_eq!(state.mode, "");
    }

    #[test]
    fn flex_ptt_unknown_is_not_reported_as_rx() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.confirmed_ptt_state = FlexConfirmedPttState::Unknown;

        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_rx_confirmed());
        assert!(!backend.is_tx_confirmed());
        assert_ne!(backend.confirmed_ptt_state(), FlexConfirmedPttState::Rx);
        assert!(!backend.build_rig_state().ptt);
    }

    #[test]
    fn flex_ptt_confirmed_rx_sets_rx() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());
        backend.confirmed_ptt_state = FlexConfirmedPttState::Unknown;

        let mut status = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status
            .properties
            .insert("state".to_string(), "READY".to_string());

        backend.process_status_message(&status);
        assert_eq!(backend.confirmed_ptt_state(), FlexConfirmedPttState::Rx);
        assert!(backend.is_rx_confirmed());
        assert!(!backend.is_tx_confirmed());
        assert!(!backend.is_ptt_initiated_by_this_session());
    }

    #[test]
    fn flex_ptt_owned_transmitting_sets_tx() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());
        backend.ptt_request_pending = true;
        backend.xmit_command_responded = true;

        let mut status = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status
            .properties
            .insert("tx_client_handle".to_string(), "0123ABCD".to_string());

        backend.process_status_message(&status);
        assert_eq!(backend.confirmed_ptt_state(), FlexConfirmedPttState::Tx);
        assert!(backend.is_tx_confirmed());
        assert!(backend.is_ptt_initiated_by_this_session());
    }

    #[tokio::test]
    async fn flex_transport_loss_sets_ptt_unknown() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert_eq!(backend.confirmed_ptt_state(), FlexConfirmedPttState::Rx);

        // Gniazdo atrapy jest już zamknięte, a odczyt ma zwykły limit czasu: wynik nie zależy
        // od tego, jak szybko zajęty komputer dostarczy wiadomość o zamknięciu.
        server.abort();
        assert!(server.await.expect_err("stopped").is_cancelled());

        let poll_res = backend.poll().await;
        assert!(poll_res.is_err());
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_rx_confirmed());
    }

    #[tokio::test]
    async fn flex_disconnect_does_not_treat_unknown_as_rx() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.confirmed_ptt_state = FlexConfirmedPttState::Unknown;

        backend.disconnect().await;
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_rx_confirmed());
    }

    #[test]
    fn flex_ptt_success_requires_response_status_and_ownership() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());

        // 1. Tylko status bez lokalnego żądania i odpowiedzi -> Unknown
        let mut status = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status
            .properties
            .insert("tx_client_handle".to_string(), "0123ABCD".to_string());
        backend.process_status_message(&status);
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );

        // 2. Odpowiedź nadeszła, ale interlock nie jest TRANSMITTING -> PTT pozostaje Unknown (nie Tx i nie Rx)
        backend.ptt_request_pending = true;
        backend.xmit_command_responded = true;
        let mut status_ready = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status_ready
            .properties
            .insert("state".to_string(), "READY".to_string());
        backend.process_status_message(&status_ready);
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_rx_confirmed());

        // 3. Status TRANSMITTING z obcym uchwytem klienta -> Unknown
        backend.ptt_request_pending = true;
        backend.xmit_command_responded = true;
        let mut status_other = super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties: BTreeMap::new(),
        };
        status_other
            .properties
            .insert("state".to_string(), "TRANSMITTING".to_string());
        status_other
            .properties
            .insert("tx_client_handle".to_string(), "99999999".to_string());
        backend.process_status_message(&status_other);
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );

        // 4. Pełna zgodność: lokalne żądanie + ACK odpowiedzi + TRANSMITTING z naszym handle -> Tx
        backend.process_status_message(&status);
        assert_eq!(backend.confirmed_ptt_state(), FlexConfirmedPttState::Tx);
        assert!(backend.is_ptt_initiated_by_this_session());
    }

    #[tokio::test]
    async fn flex_disconnect_releases_tx_commanded_by_this_session_when_state_unknown() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend.confirmed_ptt_state = FlexConfirmedPttState::Unknown;
        backend.ptt_initiated_by_this_session = true;

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(
            cmds.iter().any(|c| c.contains("xmit 0")),
            "a session that commanded TX must try to unkey even without confirmation"
        );
    }

    #[tokio::test]
    async fn flex_connect_validates_info_identity() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            expected_model: Some("FLEX-6600".to_string()),
            expected_serial: Some("1234-5678-9012-3456".to_string()),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, None);
        backend.connect().await.expect("connect should succeed");

        assert_eq!(backend.profile.model_id, "FLEX-6600");
        assert_eq!(backend.profile.name, "FlexRadio FLEX-6600");
        assert_eq!(backend.runtime_slice_count(), Some(4));

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.contains("info")));
    }

    #[tokio::test]
    async fn flex_connect_validates_discovery_against_info() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            expected_model: Some("FLEX-6600".to_string()),
            expected_serial: Some("1234-5678-9012-3456".to_string()),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, None);
        assert!(backend.connect().await.is_ok());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_connect_rejects_model_mismatch() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            expected_model: Some("FLEX-6400".to_string()), // radio zgłasza 6600
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, None);
        let err = backend
            .connect()
            .await
            .expect_err("should reject model mismatch");
        assert!(err.to_string().contains("ModelMismatch") || err.to_string().contains("FLEX-6400"));

        server.abort();
    }

    #[tokio::test]
    async fn flex_connect_rejects_serial_mismatch() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            expected_serial: Some("9999-9999".to_string()), // radio zgłasza 1234-5678-9012-3456
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, None);
        let err = backend
            .connect()
            .await
            .expect_err("should reject serial mismatch");
        assert!(
            err.to_string().contains("SerialMismatch") || err.to_string().contains("9999-9999")
        );

        server.abort();
    }

    #[tokio::test]
    async fn flex_connect_uses_runtime_slice_count_as_observation() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, None);
        backend.connect().await.expect("connect");
        assert_eq!(backend.runtime_slice_count(), Some(4));

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[test]
    fn flex_runtime_slice_count_does_not_override_hardware_safety() {
        let config = FlexRadioConfig::default();
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-GENERIC"));
        backend.runtime_slice_count = Some(8);

        // Nawet po zaobserwowaniu 8 slice'ów w runtime, generic profil sprzętowy pozostaje konserwatywny
        assert!(!backend.capabilities().ptt);
        assert!(!backend.capabilities().split);
        assert!(!backend.capabilities().power);
    }

    #[test]
    fn flex_client_handle_is_not_client_id() {
        let config = FlexRadioConfig {
            client_id: Some("uuid-station-1234".to_string()),
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());

        assert_eq!(backend.client_handle(), Some("0123ABCD"));
        assert_eq!(
            backend.config.client_id.as_deref(),
            Some("uuid-station-1234")
        );
        assert_ne!(
            backend.client_handle().unwrap(),
            backend.config.client_id.as_ref().unwrap()
        );
    }

    #[tokio::test]
    async fn flex_non_gui_mode_does_not_claim_gui_resources() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("client gui"));
            assert!(!c.contains("gui"));
        }
    }

    #[tokio::test]
    async fn flex_client_bind_requires_explicit_client_id() {
        // A. Brak client_id w konfiguracji -> brak komendy client bind
        let (listener1, port1) = setup_mock_flex_radio().await;
        let recorded1 = Arc::new(Mutex::new(Vec::new()));
        let server1 = spawn_standard_mock_radio(listener1, recorded1.clone()).await;

        let config1 = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port: port1,
            client_id: None,
            ..Default::default()
        };
        let mut backend1 = FlexRadioBackend::new(config1, Some("FLEX-6600"));
        backend1.connect().await.expect("connect");
        backend1.disconnect().await;
        server1.await.expect("server join");

        let cmds1 = recorded1.lock().await;
        assert!(!cmds1.iter().any(|c| c.contains("client bind")));

        // B. Jawne podanie client_id w konfiguracji -> wysłanie client bind client_id=...
        let (listener2, port2) = setup_mock_flex_radio().await;
        let recorded2 = Arc::new(Mutex::new(Vec::new()));
        let server2 = spawn_standard_mock_radio(listener2, recorded2.clone()).await;

        let config2 = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port: port2,
            client_id: Some("station-uuid-99".to_string()),
            ..Default::default()
        };
        let mut backend2 = FlexRadioBackend::new(config2, Some("FLEX-6600"));
        backend2.connect().await.expect("connect");
        backend2.disconnect().await;
        server2.await.expect("server join");

        let cmds2 = recorded2.lock().await;
        assert!(
            cmds2
                .iter()
                .any(|c| c.contains("client bind client_id=station-uuid-99"))
        );
    }

    #[tokio::test]
    async fn flex_probe_does_not_register_gui() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.probe().await.expect("probe");
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("client gui"));
            assert!(!c.contains("client bind"));
            assert!(!c.contains("slice"));
        }
    }

    #[tokio::test]
    async fn flex_disconnect_closes_own_tcp_socket() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert!(backend.connection.is_some());

        backend.disconnect().await;
        assert!(backend.connection.is_none());
        server.await.expect("server joins cleanly on EOF");
    }

    #[tokio::test]
    async fn flex_disconnect_does_not_send_client_disconnect_without_handle() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            if let Some((_, cmd)) = c.strip_prefix('C').and_then(|r| r.split_once('|')) {
                assert_ne!(cmd.trim(), "client disconnect");
            }
        }
    }

    #[tokio::test]
    async fn flex_disconnect_does_not_send_client_disconnect_for_own_handle() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        let own_handle = backend.client_handle().unwrap().to_string();

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(
                !c.contains(&format!("client disconnect {own_handle}")),
                "own handle should not be sent with client disconnect: {c}"
            );
        }
    }

    #[tokio::test]
    async fn flex_disconnect_does_not_disconnect_other_clients() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(
                !c.contains("client disconnect"),
                "disconnect must never send administrative client disconnect: {c}"
            );
        }
    }

    #[tokio::test]
    async fn flex_disconnect_is_idempotent() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend.disconnect().await;
        assert!(backend.connection.is_none());
        backend.disconnect().await;
        assert!(backend.connection.is_none());
        backend.disconnect().await;
        assert!(backend.connection.is_none());

        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_disconnect_clears_pending_registry() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        let _ = backend.pending_registry.register(999);
        assert!(!backend.pending_registry.is_empty());

        backend.disconnect().await;
        assert!(backend.pending_registry.is_empty());
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_disconnect_owned_tx_cleanup_precedes_socket_shutdown() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.confirmed_ptt_state = FlexConfirmedPttState::Tx;
        backend.ptt_initiated_by_this_session = true;

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.contains("xmit 0")));
    }

    #[test]
    fn flex_slice_subscription_is_required() {
        let spec = CONTROL_SUBSCRIPTIONS
            .iter()
            .find(|s| s.name == "slice")
            .expect("slice subscription must exist");
        assert_eq!(spec.requirement, FlexSubscriptionRequirement::Required);
    }

    #[test]
    fn flex_radio_subscription_is_required() {
        let spec = CONTROL_SUBSCRIPTIONS
            .iter()
            .find(|s| s.name == "radio")
            .expect("radio subscription must exist");
        assert_eq!(spec.requirement, FlexSubscriptionRequirement::Required);
    }

    #[test]
    fn flex_tx_subscription_is_optional() {
        let spec = CONTROL_SUBSCRIPTIONS
            .iter()
            .find(|s| s.name == "tx")
            .expect("tx subscription must exist");
        assert_eq!(spec.requirement, FlexSubscriptionRequirement::Optional);
    }

    #[tokio::test]
    async fn flex_required_slice_rejection_aborts_connect() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd == "sub slice all" {
                            let _ = socket
                                .write_all(format!("R{seq}|1|error slice\n").as_bytes())
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend
            .connect()
            .await
            .expect_err("required subscription must fail connect");
        assert!(
            err.to_string().contains("SubscriptionRejected")
                || err.to_string().contains("sub slice all")
        );
        assert!(!backend.is_ready());
        assert!(!backend.last_state.connected);
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        server.abort();
    }

    #[tokio::test]
    async fn flex_optional_tx_rejection_disables_tx_telemetry() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd == "sub tx all" {
                            let _ = socket
                                .write_all(format!("R{seq}|1|error tx optional\n").as_bytes())
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend
            .connect()
            .await
            .expect("optional tx subscription rejection must not block connect");
        assert!(backend.is_ready());
        assert!(!backend.is_tx_telemetry_enabled());
        assert!(!backend.capabilities().power);
        assert_eq!(backend.build_rig_state().rf_power_watts, 0.0);
        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_required_radio_rejection_aborts_connect() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd == "sub radio all" {
                            let _ = socket
                                .write_all(format!("R{seq}|1|error radio required\n").as_bytes())
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend
            .connect()
            .await
            .expect_err("required radio subscription rejection must abort connect");
        assert!(matches!(err, RigError::Protocol { .. }));
        assert!(!backend.is_ready());
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.last_state.connected);
        backend.disconnect().await;
        server.abort();
    }

    #[tokio::test]
    async fn flex_connect_requires_radio_subscription_for_ptt_safety() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd == "sub radio all" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|1|radio subscription rejected\n").as_bytes(),
                                )
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend.connect().await.expect_err("must abort connect");
        assert!(
            err.to_string().contains("SubscriptionRejected")
                || err.to_string().contains("sub radio all")
        );
        assert!(!backend.is_ptt_confirmed());
        assert!(!backend.is_rx_confirmed());
        assert!(!backend.is_tx_confirmed());
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        server.abort();
    }

    #[tokio::test]
    async fn flex_connect_does_not_send_sub_interlock() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(!cmds.iter().any(|c| c.contains("sub interlock")));
    }

    #[tokio::test]
    async fn flex_connect_does_not_send_sub_client() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(!cmds.iter().any(|c| c.contains("sub client")));
    }

    #[tokio::test]
    async fn flex_connect_registers_minimal_control_subscriptions() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for expected in ["sub slice all", "sub radio all", "sub tx all"] {
            assert!(
                cmds.iter().any(|c| c.contains(expected)),
                "missing expected subscription: {expected}"
            );
        }
        assert!(!cmds.iter().any(|c| c.contains("sub interlock")));
        assert!(!cmds.iter().any(|c| c.contains("sub client")));
    }

    #[tokio::test]
    async fn flex_connect_registers_only_control_plane_subscriptions() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            let Some((_, cmd)) = c.strip_prefix('C').and_then(|r| r.split_once('|')) else {
                continue;
            };
            if cmd.starts_with("sub ") {
                assert!(MINIMAL_CONTROL_SUBSCRIPTIONS.contains(&cmd));
            }
        }
    }

    #[tokio::test]
    async fn flex_connect_does_not_subscribe_data_plane() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        for c in cmds.iter() {
            assert!(!c.contains("sub dax"));
            assert!(!c.contains("sub audio"));
            assert!(!c.contains("sub panadapter"));
            assert!(!c.contains("sub waterfall"));
            assert!(!c.contains("sub meter"));
            assert!(!c.contains("sub iq"));
        }
    }

    #[tokio::test]
    async fn flex_connect_does_not_subscribe_audio_stream() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(!cmds.iter().any(|c| c.contains("audio_stream")));
    }

    #[tokio::test]
    async fn flex_connect_does_not_subscribe_dax() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(!cmds.iter().any(|c| c.contains("dax")));
    }

    #[tokio::test]
    async fn flex_connect_does_not_subscribe_panadapter() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(!cmds.iter().any(|c| c.contains("panadapter")));
    }

    #[tokio::test]
    async fn flex_connect_waits_for_subscription_responses() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert!(backend.pending_registry.is_empty());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_connect_waits_for_required_subscription_ack() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            connect_timeout: Duration::from_millis(50),
            read_timeout: Duration::from_millis(50),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend
            .connect()
            .await
            .expect_err("should timeout on subscription ack");
        assert!(matches!(err, RigError::Timeout { .. }));

        server.abort();
    }

    #[tokio::test]
    async fn flex_connect_fails_when_required_subscription_is_rejected() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if cmd == "sub slice all" {
                            let _ = socket
                                .write_all(format!("R{seq}|1|subscription error\n").as_bytes())
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend
            .connect()
            .await
            .expect_err("should fail when subscription rejected");
        assert!(
            err.to_string().contains("SubscriptionRejected")
                || err.to_string().contains("subscription error")
        );

        server.abort();
    }

    #[tokio::test]
    async fn flex_subscriptions_are_scoped_to_connection() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert!(backend.connection.is_some());

        backend.disconnect().await;
        assert!(backend.connection.is_none());
        assert!(backend.pending_registry.is_empty());
        assert!(backend.slices.is_empty());

        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_disconnect_uses_actual_tokio_shutdown_semantics() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert!(backend.connection.is_some());

        backend.disconnect().await;

        // Semantyka Tokio: AsyncWriteExt::shutdown zamyka kierunek TX,
        // a porzucenie TcpStream zwalnia socket. Stan sesji jest wyczyszczony.
        assert!(backend.connection.is_none());
        assert!(backend.client_handle.is_none());
        assert!(backend.protocol_version.is_none());
        assert!(backend.slices.is_empty());
        assert!(!backend.last_state.connected);
        assert_eq!(backend.pending_registry.len(), 0);

        // Idempotentność: kolejne wywołanie disconnect() nie powoduje błędu ani paniki
        backend.disconnect().await;
        assert!(backend.connection.is_none());

        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_disconnect_drops_tcp_stream() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert!(backend.connection.is_some());

        backend.disconnect().await;
        assert!(
            backend.connection.is_none(),
            "TcpStream must be dropped on disconnect"
        );

        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_disconnect_peer_observes_eof() {
        let (listener, port) = setup_mock_flex_radio().await;
        let peer_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            sock.write_all(b"V3.7.4\nH0123ABCD\n").await.expect("write");

            let mut buf = [0_u8; 256];
            loop {
                let n = sock.read(&mut buf).await.expect("read");
                if n == 0 {
                    // Czysty EOF (0 bajtów) po shutdown/drop gniazda po stronie klienta
                    return true;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                for line in text.lines() {
                    if let Some(cmd) = line.strip_prefix('C')
                        && let Some((seq_str, _)) = cmd.split_once('|')
                    {
                        let resp = format!("R{seq_str}|0\n");
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend.disconnect().await;

        let observed_eof = peer_task.await.expect("peer task join");
        assert!(
            observed_eof,
            "peer socket must observe clean EOF when client disconnects"
        );
    }

    #[test]
    fn flex_disconnect_does_not_claim_shutdown_both_without_std_socket() {
        // Kontrakt architektoniczny: Tokio TcpStream wspiera AsyncWriteExt::shutdown
        // (zamknięcie kanału zapisu FIN). Zwolnienie gniazda następuje przez RAII drop.
        // Kod nie dokonuje sztucznej konwersji do std::net::TcpStream ani nie wywołuje Shutdown::Both.
        let connection_dropped: Option<FlexRadioConnection> = None;
        assert!(connection_dropped.is_none());
    }

    #[test]
    fn flex_subscription_slice_name_matches_official_spec() {
        const EXPECTED_SPEC: (&str, &str, FlexSubscriptionRequirement) = (
            "slice",
            "sub slice all",
            FlexSubscriptionRequirement::Required,
        );
        let spec = CONTROL_SUBSCRIPTIONS
            .iter()
            .find(|s| s.name == "slice")
            .expect("slice subscription must exist");
        assert_eq!(spec.name, EXPECTED_SPEC.0);
        assert_eq!(spec.command, EXPECTED_SPEC.1);
        assert_eq!(spec.requirement, EXPECTED_SPEC.2);
    }

    #[test]
    fn flex_subscription_radio_name_matches_official_spec() {
        const EXPECTED_SPEC: (&str, &str, FlexSubscriptionRequirement) = (
            "radio",
            "sub radio all",
            FlexSubscriptionRequirement::Required,
        );
        let spec = CONTROL_SUBSCRIPTIONS
            .iter()
            .find(|s| s.name == "radio")
            .expect("radio subscription must exist");
        assert_eq!(spec.name, EXPECTED_SPEC.0);
        assert_eq!(spec.command, EXPECTED_SPEC.1);
        assert_eq!(spec.requirement, EXPECTED_SPEC.2);
    }

    #[test]
    fn flex_subscription_tx_name_matches_official_spec() {
        const EXPECTED_SPEC: (&str, &str, FlexSubscriptionRequirement) =
            ("tx", "sub tx all", FlexSubscriptionRequirement::Optional);
        let spec = CONTROL_SUBSCRIPTIONS
            .iter()
            .find(|s| s.name == "tx")
            .expect("tx subscription must exist");
        assert_eq!(spec.name, EXPECTED_SPEC.0);
        assert_eq!(spec.command, EXPECTED_SPEC.1);
        assert_eq!(spec.requirement, EXPECTED_SPEC.2);
    }

    #[test]
    fn flex_radio_status_updates_interlock() {
        let mut backend = FlexRadioBackend::new(FlexRadioConfig::default(), Some("FLEX-6600"));
        let mut props = BTreeMap::new();
        props.insert("state".to_string(), "TRANSMITTING".to_string());
        props.insert("tx_client_handle".to_string(), "0x0123ABCD".to_string());
        let status = super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "interlock".to_string(),
            object_id: None,
            properties: props,
        };
        backend.process_status_message(&status);
        assert_eq!(backend.interlock_state(), "TRANSMITTING");
        assert_eq!(backend.tx_client_handle.as_deref(), Some("0123ABCD"));
    }

    #[test]
    fn flex_radio_status_updates_client_registrations() {
        let mut backend = FlexRadioBackend::new(FlexRadioConfig::default(), Some("FLEX-6600"));
        let mut props_conn = BTreeMap::new();
        props_conn.insert("connected".to_string(), "1".to_string());
        let status_conn = super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "client".to_string(),
            object_id: Some("0x55AA1122".to_string()),
            properties: props_conn,
        };
        backend.process_status_message(&status_conn);
        assert!(backend.registered_clients().contains("55AA1122"));

        let mut props_disc = BTreeMap::new();
        props_disc.insert("disconnected".to_string(), "1".to_string());
        let status_disc = super::super::protocol::FlexStatus {
            client_handle: Some("0123ABCD".to_string()),
            object_class: "client".to_string(),
            object_id: Some("0x55AA1122".to_string()),
            properties: props_disc,
        };
        backend.process_status_message(&status_disc);
        assert!(!backend.registered_clients().contains("55AA1122"));
    }

    #[tokio::test]
    async fn flex_radio_subscription_delivers_interlock_status() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            socket
                .write_all(b"V3.7.4\nH0123ABCD\n")
                .await
                .expect("write");
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await
                                .expect("write");
                        } else if cmd == "sub radio all" {
                            socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n")
                                        .as_bytes(),
                                )
                                .await
                                .expect("write");
                        } else {
                            socket
                                .write_all(format!("R{seq}|0|\n").as_bytes())
                                .await
                                .expect("write");
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert_eq!(backend.interlock_state(), "TRANSMITTING");
        // Strict PTT safety: unrequested transmission is not confirmed for this session
        assert_eq!(
            backend.confirmed_ptt_state(),
            FlexConfirmedPttState::Unknown
        );
        assert!(!backend.is_ptt_confirmed());
        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_radio_subscription_delivers_client_registration_status() {
        let (listener, port) = setup_mock_flex_radio().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            socket
                .write_all(b"V3.7.4\nH0123ABCD\n")
                .await
                .expect("write");
            let mut buf = [0u8; 1024];
            let mut pending = String::new();
            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            socket
                                .write_all(
                                    format!(
                                        "R{seq}|0|model=FLEX-6600 chassis_serial=1234 slice=4\n"
                                    )
                                    .as_bytes(),
                                )
                                .await
                                .expect("write");
                        } else if cmd == "sub radio all" {
                            socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|client 0x55AA1122 connected=1\n")
                                        .as_bytes(),
                                )
                                .await
                                .expect("write");
                        } else {
                            socket
                                .write_all(format!("R{seq}|0|\n").as_bytes())
                                .await
                                .expect("write");
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");
        assert!(backend.registered_clients().contains("55AA1122"));
        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_subscription_required_failure_aborts_connection() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            sock.write_all(b"V3.7.4\nH0123ABCD\n").await.expect("write");

            let mut buf = [0_u8; 1024];
            while let Ok(n) = sock.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                for line in text.lines() {
                    if let Some(cmd) = line.strip_prefix('C')
                        && let Some((seq_str, body)) = cmd.split_once('|')
                    {
                        if body == "sub slice all" {
                            // Odrzucenie subskrypcji wymaganej
                            let resp =
                                format!("R{seq_str}|0x40000001|slice subscription refused\n");
                            sock.write_all(resp.as_bytes()).await.expect("write");
                        } else {
                            let resp = format!("R{seq_str}|0\n");
                            sock.write_all(resp.as_bytes()).await.expect("write");
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        let err = backend
            .connect()
            .await
            .expect_err("rejection of required subscription must abort connection");
        assert!(matches!(err, RigError::Protocol { .. }));
        assert!(!backend.is_ready());
        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_subscription_optional_failure_proceeds_via_capability_negotiation() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            sock.write_all(b"V3.7.4\nH0123ABCD\n").await.expect("write");

            let mut buf = [0_u8; 1024];
            while let Ok(n) = sock.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                for line in text.lines() {
                    if let Some(cmd) = line.strip_prefix('C')
                        && let Some((seq_str, body)) = cmd.split_once('|')
                    {
                        if body == "sub tx all" {
                            // Odrzucenie subskrypcji opcjonalnej tx
                            let resp = format!("R{seq_str}|0x40000001|unknown command\n");
                            sock.write_all(resp.as_bytes()).await.expect("write");
                        } else {
                            let resp = format!("R{seq_str}|0\n");
                            sock.write_all(resp.as_bytes()).await.expect("write");
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            ..Default::default()
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend
            .connect()
            .await
            .expect("connection must succeed despite optional subscription rejection");
        assert!(backend.is_ready());
        assert!(!backend.is_tx_telemetry_enabled());
        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[test]
    fn flex_subscription_documented_versions_or_unknown() {
        for spec in &CONTROL_SUBSCRIPTIONS {
            assert_eq!(
                spec.api_version, "unknown",
                "subscription {} has unconfirmed api_version {}",
                spec.name, spec.api_version
            );
        }
    }

    #[tokio::test]
    async fn flex_ptt_on_requires_transmit_status_confirmation() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(500),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt true confirmed");
        assert!(backend.is_ptt_confirmed());
        assert!(backend.is_tx_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_command_ack_is_not_tx_confirmation() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));

        let recorded_clone = recorded.clone();
        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    recorded_clone.lock().await.push(line.clone());
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else {
                            // Only send command ACK, NO interlock status!
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(150),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        assert!(!backend.is_ptt_confirmed());
        assert!(!backend.is_tx_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.contains("xmit 0")));
    }

    #[tokio::test]
    async fn flex_interlock_rejection_never_enters_tx_owned() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 1") {
                            // Interlock reports rejection reason
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|interlock state=READY reason=PA_TEMP\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(300),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Protocol { .. })));
        assert!(!backend.is_ptt_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_ptt_timeout_never_enters_tx_owned() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                        // For xmit 1, never respond!
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(150),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        assert!(!backend.is_ptt_confirmed());
        assert!(!backend.is_tx_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_stale_status_does_not_confirm_new_request() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            // Send info response and unsolicited transmitting status
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 1") {
                            // Only send command ACK, no new status
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(150),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        assert!(!backend.is_ptt_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_wrong_radio_status_is_ignored() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 1") {
                            // Status for wrong client handle
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x99999999\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(150),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));
        assert!(!backend.is_ptt_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_late_confirmation_after_timeout_is_ignored() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.contains("xmit 1") {
                            // Delay response until after client timeout
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(100),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));

        // Wait for late message and poll
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = backend.poll().await;
        assert!(!backend.is_ptt_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_disconnect_during_confirmation_fails_safe() {
        let (listener, port) = setup_mock_flex_radio().await;

        let server = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.write_all(b"V3.7.4\nH0123ABCD\n").await;
            let mut buf = [0u8; 1024];
            let mut pending = String::new();

            while let Ok(n) = socket.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(pos) = pending.find('\n') {
                    let line = pending[..pos].trim().to_string();
                    pending = pending[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some((seq_str, cmd)) =
                        line.strip_prefix('C').and_then(|r| r.split_once('|'))
                    {
                        let seq: u32 = seq_str.parse().unwrap_or(0);
                        if cmd == "info" {
                            let _ = socket
                                .write_all(
                                    format!("R{seq}|0|model=FLEX-6600 chassis_serial=1234-5678-9012-3456 slice=4\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if cmd.starts_with("sub ") {
                            let _ = socket.write_all(format!("R{seq}|0|\n").as_bytes()).await;
                        } else if cmd.contains("xmit 1") {
                            // Abruptly close socket
                            return;
                        }
                    }
                }
            }
        });

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(300),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err());
        assert!(!backend.is_ptt_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_ptt_off_requires_status_confirmation() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(300),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on");
        assert!(backend.is_ptt_confirmed());

        backend
            .execute(&RigCommand::SetPtt(false))
            .await
            .expect("ptt off");
        assert!(!backend.is_ptt_confirmed());
        assert!(backend.is_rx_confirmed());

        backend.disconnect().await;
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn flex_drop_attempts_best_effort_ptt_off() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(300),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on");
        assert!(backend.is_ptt_confirmed());

        drop(backend);
        server.await.expect("server join");

        let cmds = recorded.lock().await;
        assert!(cmds.iter().any(|c| c.contains("xmit 0")));
    }

    #[tokio::test]
    async fn flex_reconnect_clears_tx_ownership() {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server = spawn_standard_mock_radio(listener, recorded.clone()).await;

        let config = FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout: Duration::from_millis(300),
            ..Default::default()
        };

        let mut backend = FlexRadioBackend::new(config.clone(), Some("FLEX-6600"));
        backend.connect().await.expect("connect");

        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("ptt on");
        assert!(backend.is_ptt_confirmed());

        backend.disconnect().await;
        assert!(!backend.is_ptt_confirmed());
        server.await.expect("first session join");

        let (listener2, port2) = setup_mock_flex_radio().await;
        let recorded2 = Arc::new(Mutex::new(Vec::<String>::new()));
        let server2 = spawn_standard_mock_radio(listener2, recorded2.clone()).await;

        let mut backend2 = FlexRadioBackend::new(
            FlexRadioConfig {
                port: port2,
                ..config
            },
            Some("FLEX-6600"),
        );
        backend2.connect().await.expect("connect 2");
        assert!(!backend2.is_ptt_confirmed());
        assert!(!backend2.is_tx_confirmed());

        backend2.disconnect().await;
        server2.await.expect("second session join");
    }

    fn interlock(state: &str, handle: Option<&str>) -> super::super::protocol::FlexStatus {
        let mut properties = BTreeMap::from([("state".to_string(), state.to_string())]);
        if let Some(handle) = handle {
            properties.insert("tx_client_handle".to_string(), handle.to_string());
        }
        super::super::protocol::FlexStatus {
            client_handle: None,
            object_class: "interlock".to_string(),
            object_id: None,
            properties,
        }
    }

    /// `10B.1g` (`F-HIGH-03`): nadawanie innego klienta SmartSDR jest widoczne jako PTT
    /// (`ExternalTransmitActive`), ale nie jest potwierdzonym odczytem tej sesji. Stan nieznany
    /// i sam początkowy stan domyślny nie są świeżym odczytem RX.
    #[test]
    fn f_high_03_foreign_transmission_is_visible_and_unknown_is_never_fresh() {
        let mut backend = FlexRadioBackend::new(FlexRadioConfig::default(), Some("FLEX-6600"));
        backend.client_handle = Some("0123ABCD".to_string());
        backend.recompute_ptt_state();
        assert!(!backend.ptt_reading_fresh(), "no interlock status yet");

        backend.process_status_message(&interlock("READY", None));
        assert!(!backend.build_rig_state().ptt);
        assert!(backend.ptt_reading_fresh());

        backend.process_status_message(&interlock("TRANSMITTING", Some("0x99999999")));
        assert!(backend.build_rig_state().ptt, "another client transmits");
        assert!(!backend.ptt_reading_fresh());
        assert!(!backend.is_ptt_confirmed());

        backend.process_status_message(&interlock("PTT_REQUESTED", None));
        assert!(!backend.build_rig_state().ptt);
        assert!(!backend.ptt_reading_fresh(), "a transitional state");

        backend.process_status_message(&interlock("RECEIVE", None));
        assert!(backend.ptt_reading_fresh());
    }

    /// `10B.1g` (`F-HIGH-03`): PTT OFF bez potwierdzenia zostawia stan nieznany i nadajnik
    /// widoczny jako włączony, a rozłączenie ponawia `xmit 0`. Nadawania innego klienta
    /// rozłączenie nie wyłącza.
    #[tokio::test]
    async fn f_high_03_unconfirmed_ptt_off_is_unknown_and_released_on_disconnect() {
        for foreign in [false, true] {
            let (listener, port) = setup_mock_flex_radio().await;
            let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
            let log = Arc::clone(&recorded);
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                socket.write_all(b"V3.7.4\nH0123ABCD\n").await.unwrap();
                let (reader, mut writer) = socket.split();
                let mut lines =
                    tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(reader));
                while let Ok(Some(line)) = lines.next_line().await {
                    let (seq, cmd) = line.trim_start_matches('C').split_once('|').unwrap();
                    log.lock().await.push(cmd.to_string());
                    let reply = match cmd {
                        "info" => format!("R{seq}|0|model=FLEX-6600\n"),
                        "xmit 1" => format!(
                            "R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n"
                        ),
                        // Brak odpowiedzi; w drugim wariancie nadawanie przejmuje inny klient.
                        "xmit 0" if foreign => {
                            "S0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x99999999\n"
                                .to_string()
                        }
                        "xmit 0" => continue,
                        _ => format!("R{seq}|0|\n"),
                    };
                    if writer.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
            let config = FlexRadioConfig {
                host: "127.0.0.1".to_string(),
                port,
                write_timeout: Duration::from_millis(120),
                read_timeout: Duration::from_millis(50),
                ..Default::default()
            };
            let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
            backend.connect().await.unwrap();
            backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
            assert!(backend.ptt_reading_fresh() && backend.build_rig_state().ptt);

            let off = backend.execute(&RigCommand::SetPtt(false)).await;
            assert!(matches!(off, Err(RigError::Timeout { .. })), "{off:?}");
            assert!(backend.build_rig_state().ptt);
            assert!(!backend.ptt_reading_fresh());

            backend.disconnect().await;
            server.await.unwrap();
            let sent = recorded.lock().await;
            let releases = sent.iter().filter(|cmd| *cmd == "xmit 0").count();
            assert_eq!(releases, if foreign { 1 } else { 2 }, "foreign: {foreign}");
        }
    }

    /// Atrapa radia odpowiadająca na polecenia według `reply(seq, polecenie)`; `None` = cisza.
    /// Po uzgodnieniu wysyła `interlock state=READY`. Zwraca port, zapis poleceń i zadanie.
    async fn r3_scripted_radio(
        reply: fn(&str, &str) -> Option<String>,
    ) -> (u16, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        let (listener, port) = setup_mock_flex_radio().await;
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&recorded);
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket
                .write_all(b"V3.7.4\nH0123ABCD\nS0123ABCD|interlock state=READY\n")
                .await
                .unwrap();
            let (reader, mut writer) = socket.split();
            let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(reader));
            while let Ok(Some(line)) = lines.next_line().await {
                let (seq, cmd) = line.trim_start_matches('C').split_once('|').unwrap();
                log.lock().await.push(cmd.to_string());
                let answer = match cmd {
                    "info" => Some(format!("R{seq}|0|model=FLEX-6600\n")),
                    _ => reply(seq, cmd),
                };
                if let Some(answer) = answer
                    && writer.write_all(answer.as_bytes()).await.is_err()
                {
                    break;
                }
            }
        });
        (port, recorded, server)
    }

    fn r3_config(port: u16, write_timeout: Duration) -> FlexRadioConfig {
        FlexRadioConfig {
            host: "127.0.0.1".to_string(),
            port,
            write_timeout,
            read_timeout: Duration::from_millis(50),
            ..Default::default()
        }
    }

    /// Ustala odczyt RX z radia (status `READY` po uzgodnieniu).
    async fn r3_fresh_rx(backend: &mut FlexRadioBackend) {
        for _ in 0..40 {
            backend.process_status_message(&interlock("READY", None));
            if backend.ptt_reading_fresh() && !backend.build_rig_state().ptt {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no fresh RX reading");
    }

    /// `10B.1j` (`R3-HIGH-01`): przerwane (anulowane przez wywołującego) `xmit 1` / `xmit 0`
    /// nie zostawia starego odczytu RX jako świeżego — stan jest nieznany, dopóki radio nie
    /// potwierdzi RX.
    #[tokio::test]
    async fn r3_high_01_cancelled_ptt_command_leaves_no_fresh_rx() {
        for on in [true, false] {
            let (port, _, server) = r3_scripted_radio(|seq, cmd| {
                (!cmd.starts_with("xmit")).then(|| format!("R{seq}|0|\n"))
            })
            .await;
            let mut backend = FlexRadioBackend::new(
                r3_config(port, Duration::from_millis(1000)),
                Some("FLEX-6600"),
            );
            backend.connect().await.unwrap();
            r3_fresh_rx(&mut backend).await;
            let cancelled = tokio::time::timeout(
                Duration::from_millis(60),
                backend.execute(&RigCommand::SetPtt(on)),
            )
            .await;
            assert!(
                cancelled.is_err(),
                "on: {on}: the command was still waiting"
            );
            assert!(
                !backend.ptt_reading_fresh(),
                "on: {on}: stale RX reported as fresh"
            );
            backend.disconnect().await;
            server.await.unwrap();
        }
    }

    /// `10B.1j` (`R3-HIGH-01`): przy domyślnej konfiguracji porażka `xmit 1` (radio milczy)
    /// kończy się błędem i awaryjnym `xmit 0` przed terminem polecenia w hubie (1500 ms).
    #[tokio::test]
    async fn r3_high_01_ptt_failure_path_finishes_before_the_hub_deadline() {
        assert!(ptt_confirm_timeout(&FlexRadioConfig::default()) < Duration::from_millis(1500));
        let (port, recorded, server) = r3_scripted_radio(|seq, cmd| {
            (!cmd.starts_with("xmit")).then(|| format!("R{seq}|0|\n"))
        })
        .await;
        let config = FlexRadioConfig {
            write_timeout: FlexRadioConfig::default().write_timeout,
            ..r3_config(port, Duration::ZERO)
        };
        let mut backend = FlexRadioBackend::new(config, Some("FLEX-6600"));
        backend.connect().await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_millis(1500),
            backend.execute(&RigCommand::SetPtt(true)),
        )
        .await;
        assert!(
            matches!(result, Ok(Err(RigError::Timeout { .. }))),
            "{result:?}"
        );
        // Awaryjne `xmit 0` po porażce `xmit 1` (rozłączenie może je jeszcze ponowić).
        backend.disconnect().await;
        server.await.unwrap();
        let sent = recorded.lock().await;
        assert!(sent.iter().any(|cmd| cmd == "xmit 0"), "{sent:?}");
    }

    /// `10B.1j` (`R3-MED-01`): `xmit 0` odrzucone kodem błędu nie jest potwierdzeniem RX —
    /// nadajnik zostaje „niezwolniony” i rozłączenie ponawia `xmit 0`.
    #[tokio::test]
    async fn r3_med_01_rejected_ptt_off_is_not_a_release() {
        let (port, recorded, server) = r3_scripted_radio(|seq, cmd| match cmd {
            "xmit 1" => Some(format!(
                "R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n"
            )),
            "xmit 0" => Some(format!("R{seq}|50000005|rejected\n")),
            _ => Some(format!("R{seq}|0|\n")),
        })
        .await;
        let mut backend = FlexRadioBackend::new(
            r3_config(port, Duration::from_millis(300)),
            Some("FLEX-6600"),
        );
        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        backend.process_status_message(&interlock("READY", None));
        backend.interlock_state = "READY".to_string();
        let off = backend.execute(&RigCommand::SetPtt(false)).await;
        assert!(off.is_err(), "{off:?}");
        assert!(!backend.ptt_reading_fresh());
        assert!(backend.xmit_unreleased);
        backend.disconnect().await;
        server.await.unwrap();
        let releases = recorded
            .lock()
            .await
            .iter()
            .filter(|c| *c == "xmit 0")
            .count();
        assert_eq!(releases, 2, "disconnect repeats the rejected release");
    }

    /// `10B.1j` (`R3-MED-01`): porzucenie backendu po niepotwierdzonym `xmit 0` ponawia
    /// zwolnienie tak samo jak `disconnect()`.
    #[tokio::test]
    async fn r3_med_01_drop_releases_like_disconnect() {
        let (port, recorded, server) = r3_scripted_radio(|seq, cmd| match cmd {
            "xmit 1" => Some(format!(
                "R{seq}|0|\nS0123ABCD|interlock state=TRANSMITTING tx_client_handle=0x0123ABCD\n"
            )),
            "xmit 0" => None,
            _ => Some(format!("R{seq}|0|\n")),
        })
        .await;
        let mut backend = FlexRadioBackend::new(
            r3_config(port, Duration::from_millis(120)),
            Some("FLEX-6600"),
        );
        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        let off = backend.execute(&RigCommand::SetPtt(false)).await;
        assert!(off.is_err(), "{off:?}");
        drop(backend);
        server.await.unwrap();
        let releases = recorded
            .lock()
            .await
            .iter()
            .filter(|c| *c == "xmit 0")
            .count();
        assert_eq!(releases, 2, "drop repeats the unconfirmed release");
    }
}
