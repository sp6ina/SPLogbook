// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Natywny backend sterowania transceiverami Elecraft (K3, K3S, KX2, KX3, K4, K4D).
//!
//! Zapewnia bezpośrednią komunikację ze sprzętem przez porty szeregowe / USB Virtual COM
//! oraz Ethernet TCP (Elecraft K4 port 9200):
//! - rygorystyczne bezpieczeństwo PTT (brak PTT podczas probe/connect, brak retry dla SetPtt(true)),
//! - dwufazowy connect (faza 1: read-only, faza 2: aktywacja Auto-Info `AI2;`),
//! - pełna obsługa trybu Auto Information z przeplataniem odpowiedzi na zapytania GET,
//! - dekodowanie ramek transceivera (`FA`, `FB`, `MD`, `DT`, `IF`, `TQ`, `PC`, `PO`, `BW`, `SM`, `SMH`),
//! - obsługa odpowiedzi błędu `?;`,
//! - pełna zgodność z kontraktem [`RigBackend`] oraz typowanymi błędami [`RigError`].

use crate::cat::frame_log::{FrameEncoding, FrameTap};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::hamlib::HamlibClient;
use crate::cat::native::elecraft::codec::{ElecraftCat, ElecraftCodec, ElecraftMessage};
use crate::cat::native::elecraft::k4_tcp::{ElecraftTcpConfig, open_k4_tcp_stream};
use crate::cat::native::elecraft::models::{ElecraftModelProfile, ElecraftProtocolFamily};
use crate::cat::native::transport::{
    AsyncFramedTransport, OPTIONAL_READ_TIMEOUT, PollHealth, READ_BACK_PAUSE, SerialConfig,
    open_serial_stream, same_frequency,
};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState, VfoPair, vfo_choice};

/// Zmiana pasma trwa około 0,5 s i do jej końca radio odkłada polecenia (K3 Programmer's
/// Reference, `FA`), dlatego sprawdzenie ustawienia trwa dłużej niż u innych.
const SETTLE_TRIES: u8 = 12;

/// Cecha strumienia we/wy dla testów deterministycznych i połączeń asynchronicznych.
pub trait AsyncReaderWriter: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncReaderWriter for T {}

/// Rodzaj fizycznego połączenia z transceiverem Elecraft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElecraftConnection {
    /// Port szeregowy RS-232 lub USB Virtual COM.
    Serial(SerialConfig),
    /// Kanał Ethernet TCP (K4 / K4D, domyślnie port 9200).
    Tcp(ElecraftTcpConfig),
    /// Połączenie testowe lub brak zdefiniowanego transportu.
    None,
}

/// Główny natywny backend Elecraft implementujący cechę [`RigBackend`].
pub struct ElecraftBackend {
    profile: ElecraftModelProfile,
    connection: ElecraftConnection,
    transport: Option<AsyncFramedTransport<Box<dyn AsyncReaderWriter>>>,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
    mock_stream: Option<Box<dyn AsyncReaderWriter>>,
    state: RigState,
    /// Częstotliwości VFO A i B oraz emisja VFO B podane przez radio.
    vfos: VfoPair,
    mode_b: String,
    codec: ElecraftCodec,
    session_active: bool,
    ai_active: bool,
    confirmed_ptt: bool,
    /// Wysłano komendę TX, choć radio mogło jej nie potwierdzić.
    ptt_commanded: bool,
    /// Ostatnie wysłanie PING; na połączeniu TCP K4.
    last_k4_ping: tokio::time::Instant,
    raw_smeter: Option<u16>,
    subreceiver_detected: Option<bool>,
    /// Bieżący cykl `poll()` odebrał stan PTT z radia (`TQ`, `IF`).
    ptt_read_in_poll: bool,
    clarifier: Clarifier,
    /// Rodzaj DATA z ostatniej odpowiedzi `DT;`.
    last_submode: Option<u8>,
    health: PollHealth,
}

/// RIT i XIT mają wspólne przesunięcie (`RO`) i osobne przełączniki (`RT`, `XT`).
#[derive(Debug, Clone, Copy, Default)]
struct Clarifier {
    rit_on: bool,
    xit_on: bool,
    offset_hz: i32,
}

impl ElecraftBackend {
    /// Tworzy nowy backend dla połączenia szeregowego / USB Virtual COM.
    pub fn new_serial(config: SerialConfig, profile: ElecraftModelProfile) -> Self {
        Self {
            profile,
            connection: ElecraftConnection::Serial(config),
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            vfos: VfoPair::default(),
            mode_b: String::new(),
            codec: ElecraftCodec::new(),
            session_active: false,
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            last_k4_ping: tokio::time::Instant::now(),
            raw_smeter: None,
            subreceiver_detected: None,
            ptt_read_in_poll: false,
            clarifier: Clarifier::default(),
            last_submode: None,
            health: PollHealth::default(),
        }
    }

    /// Tworzy nowy backend dla połączenia sieciowego TCP (K4).
    pub fn new_tcp(config: ElecraftTcpConfig, profile: ElecraftModelProfile) -> Self {
        Self {
            profile,
            connection: ElecraftConnection::Tcp(config),
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            vfos: VfoPair::default(),
            mode_b: String::new(),
            codec: ElecraftCodec::new(),
            session_active: false,
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            last_k4_ping: tokio::time::Instant::now(),
            raw_smeter: None,
            subreceiver_detected: None,
            ptt_read_in_poll: false,
            clarifier: Clarifier::default(),
            last_submode: None,
            health: PollHealth::default(),
        }
    }

    /// Tworzy backend z bezpośrednio wstrzykniętym strumieniem I/O (dla testów bez sprzętu).
    pub fn with_stream<S: AsyncReaderWriter + 'static>(
        stream: S,
        profile: ElecraftModelProfile,
    ) -> Self {
        Self {
            profile,
            connection: ElecraftConnection::None,
            transport: None,
            frame_tap: None,
            mock_stream: Some(Box::new(stream)),
            state: RigState::default(),
            vfos: VfoPair::default(),
            mode_b: String::new(),
            codec: ElecraftCodec::new(),
            session_active: false,
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            last_k4_ping: tokio::time::Instant::now(),
            raw_smeter: None,
            subreceiver_detected: None,
            ptt_read_in_poll: false,
            clarifier: Clarifier::default(),
            last_submode: None,
            health: PollHealth::default(),
        }
    }

    /// Tworzy backend na podstawie ogólnej konfiguracji [`ElecraftConnection`].
    pub fn new(connection: ElecraftConnection, profile: ElecraftModelProfile) -> Self {
        Self {
            profile,
            connection,
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            vfos: VfoPair::default(),
            mode_b: String::new(),
            codec: ElecraftCodec::new(),
            session_active: false,
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            last_k4_ping: tokio::time::Instant::now(),
            raw_smeter: None,
            subreceiver_detected: None,
            ptt_read_in_poll: false,
            clarifier: Clarifier::default(),
            last_submode: None,
            health: PollHealth::default(),
        }
    }

    /// Zwraca profil modelu transceivera.
    pub fn profile(&self) -> &ElecraftModelProfile {
        &self.profile
    }

    /// Zwraca bieżący odczytany stan radia.
    pub fn current_state(&self) -> &RigState {
        &self.state
    }

    /// Zwraca informację, czy tryb Auto Information jest aktywny.
    pub fn is_ai_active(&self) -> bool {
        self.ai_active
    }

    /// Zwraca informację, czy sesja sterowania radiem jest aktywna.
    pub fn is_session_active(&self) -> bool {
        self.session_active
    }

    /// Zwraca informację, czy stan nadawania (PTT) został potwierdzony przez transceiver.
    pub fn is_ptt_confirmed(&self) -> bool {
        self.confirmed_ptt
    }

    /// Zwraca ostatnio odczytaną surową wartość S-metra (słupki LCD).
    pub fn raw_smeter(&self) -> Option<u16> {
        self.raw_smeter
    }

    /// Informuje, czy w transceiverze wykryto aktywny/zainstalowany drugi odbiornik (KRX3/KRX4).
    pub fn has_subreceiver(&self) -> bool {
        self.subreceiver_detected
            .unwrap_or(self.profile.supports_subreceiver)
    }

    /// Zwraca nazwę punktu końcowego (COM lub IP:port) do logów i błędów.
    fn endpoint_name(&self) -> String {
        match &self.connection {
            ElecraftConnection::Serial(cfg) => cfg.port_name.clone(),
            ElecraftConnection::Tcp(cfg) => format!("{}:{}", cfg.host, cfg.port),
            ElecraftConnection::None => "memory_stream".to_string(),
        }
    }

    /// Otwiera transport bazowy (szeregowy, TCP lub mock).
    async fn open_transport(&mut self) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();

        if let Some(stream) = self.mock_stream.take() {
            let boxed_stream: Box<dyn AsyncReaderWriter> = Box::new(stream);
            let transport = AsyncFramedTransport::from_stream(
                boxed_stream,
                self.profile.max_message_length.max(1024),
                Duration::from_millis(1500),
                Duration::from_millis(1500),
            );
            self.transport = Some((transport).with_frame_tap(self.frame_tap.clone()));
            return Ok(());
        }

        match &self.connection {
            ElecraftConnection::Serial(config) => {
                let stream = open_serial_stream(config)
                    .map_err(|e| e.to_rig_error(CatBackendKind::Elecraft, &endpoint))?;
                let boxed_stream: Box<dyn AsyncReaderWriter> = Box::new(stream);
                let transport = AsyncFramedTransport::from_stream(
                    boxed_stream,
                    self.profile.max_message_length.max(1024),
                    Duration::from_millis(1500),
                    Duration::from_millis(1500),
                );
                self.transport = Some((transport).with_frame_tap(self.frame_tap.clone()));
                Ok(())
            }
            ElecraftConnection::Tcp(config) => {
                if !self.profile.supports_tcp {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::Elecraft,
                        command: "tcp_transport",
                    });
                }
                let stream = open_k4_tcp_stream(config)
                    .await
                    .map_err(|e| e.to_rig_error(CatBackendKind::Elecraft, &endpoint))?;
                let boxed_stream: Box<dyn AsyncReaderWriter> = Box::new(stream);
                let transport = AsyncFramedTransport::from_stream(
                    boxed_stream,
                    config.max_buffer_size,
                    config.read_timeout,
                    config.write_timeout,
                );
                self.transport = Some((transport).with_frame_tap(self.frame_tap.clone()));
                Ok(())
            }
            ElecraftConnection::None => Err(RigError::NotConnected),
        }
    }

    /// Wysyła surowe polecenie ASCII zakończone średnikiem.
    async fn send_command_raw(&mut self, cmd: &str) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        let bytes = self.codec.encode_command(cmd);

        let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
        transport
            .write_command(&bytes)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Elecraft, &endpoint))
    }

    /// Aktualizuje wewnętrzny stan radia na podstawie zdekodowanego komunikatu.
    fn apply_message_to_state(&mut self, msg: &ElecraftMessage) {
        if let ElecraftMessage::DataSubMode {
            vfo_b: false,
            submode,
            ..
        } = msg
        {
            self.last_submode = Some(*submode);
        }
        match msg {
            ElecraftMessage::Frequency { vfo_b: false, hz } => {
                self.vfos.a = *hz;
            }
            ElecraftMessage::Frequency { vfo_b: true, hz } => {
                self.vfos.b = *hz;
            }
            ElecraftMessage::Mode {
                vfo_b: true, mode, ..
            } => note_mode(&mut self.mode_b, mode),
            ElecraftMessage::DataSubMode {
                vfo_b: true, name, ..
            } => note_data_mode(&mut self.mode_b, name),
            ElecraftMessage::Mode {
                vfo_b: false, mode, ..
            } => note_mode(&mut self.state.mode, mode),
            ElecraftMessage::DataSubMode {
                vfo_b: false, name, ..
            } => note_data_mode(&mut self.state.mode, name),
            ElecraftMessage::IfInfo(info) => {
                self.vfos.a = info.frequency_hz;
                note_mode(&mut self.state.mode, info.mode);
                self.state.ptt = info.tx;
                self.note_split(info.split);
                self.clarifier = Clarifier {
                    rit_on: info.rit_on,
                    xit_on: info.xit_on,
                    offset_hz: info.rit_offset_hz,
                };
                self.note_clarifier();
                self.confirmed_ptt = info.tx;
                self.ptt_read_in_poll = true;
            }
            ElecraftMessage::TransmitStatus(tx) => {
                self.state.ptt = *tx;
                self.confirmed_ptt = *tx;
                self.ptt_read_in_poll = true;
            }
            ElecraftMessage::TransmitVfo { split, .. } => {
                self.note_split(*split);
            }
            ElecraftMessage::Passband {
                vfo_b: false,
                passband_hz,
            } => {
                self.state.passband_hz = *passband_hz;
            }
            ElecraftMessage::RitState {
                vfo_b: false,
                enabled,
            } => {
                self.clarifier.rit_on = *enabled;
                self.note_clarifier();
            }
            ElecraftMessage::XitState {
                vfo_b: false,
                enabled,
            } => {
                self.clarifier.xit_on = *enabled;
                self.note_clarifier();
            }
            ElecraftMessage::RitOffset {
                vfo_b: false,
                offset_hz,
            } => {
                self.clarifier.offset_hz = *offset_hz;
                self.note_clarifier();
            }
            ElecraftMessage::PowerControl { watts, .. } | ElecraftMessage::PowerOutput(watts) => {
                self.state.rf_power_watts = *watts;
            }
            ElecraftMessage::RawSMeter { vfo_b: false, raw } => {
                self.raw_smeter = Some(*raw);
            }
            ElecraftMessage::HighResSMeter {
                vfo_b: false, dbm, ..
            } => {
                self.state.s_meter_dbm = *dbm;
                let over_s9 = *dbm - crate::cat::hamlib::S9_DBM;
                self.state.s_meter_unit = HamlibClient::raw_str_to_s_unit(over_s9);
            }
            ElecraftMessage::OptionModule(opts) => {
                let has_krx3 = opts.contains('S');
                self.subreceiver_detected = Some(has_krx3);
            }
            _ => {}
        }
        if self.state.vfo.is_empty() {
            // Radio odbiera zawsze na VFO A.
            self.state.note_vfo(false);
        }
        self.state.show_vfos(self.vfos);
    }

    /// Radio zawsze odbiera na VFO A, a split nadaje na VFO B (`FR`, `FT`).
    fn note_split(&mut self, split: bool) {
        self.state.note_vfo(false);
        self.state.note_split(split);
    }

    fn note_clarifier(&mut self) {
        let Clarifier {
            rit_on,
            xit_on,
            offset_hz,
        } = self.clarifier;
        self.state.rit_hz = if rit_on { offset_hz } else { 0 };
        self.state.xit_hz = if xit_on { offset_hz } else { 0 };
    }

    /// Czyta to, czego radio jeszcze nie podało w tej sesji: Auto-Info mówi tylko o zmianach
    /// (`v1.6.0` 7A).
    async fn read_unknown(&mut self) -> Result<(), RigError> {
        if self.state.mode.is_empty() {
            self.read_optional("MD;", "MD").await?;
        }
        if matches!(self.state.mode.as_str(), "DATA" | "DATA-R") {
            self.read_optional("DT;", "DT").await?;
        }
        if !self.state.split_known() {
            self.read_optional("FT;", "FT").await?;
        }
        if self.state.split_enabled && self.vfos.b == 0 {
            self.read_optional("FB;", "FB").await?;
        }
        Ok(())
    }

    /// Ustawia emisję VFO A albo B razem z rodzajem DATA. K3 i KX mają jedno `DT` dla obu VFO,
    /// a K4 osobne `DT$`.
    async fn set_vfo_mode(&mut self, vfo_b: bool, mode: &str) -> Result<(), RigError> {
        let reversed =
            mode.strip_suffix("-R")
                .and_then(|base| match self.profile.map_mode_to_code(base) {
                    Some(("6", submode)) => Some(("9", submode)),
                    _ => None,
                });
        let (code, submode) =
            self.profile
                .map_mode_to_code(mode)
                .or(reversed)
                .ok_or(RigError::Unsupported {
                    backend: CatBackendKind::Elecraft,
                    command: "mode_not_supported",
                })?;
        let base = code
            .chars()
            .next()
            .and_then(|code| self.profile.map_code_to_mode(code, None));
        let cmd = ElecraftCat::set_mode(vfo_b, code);
        let read = if vfo_b { "MD$;" } else { "MD;" };
        self.set_and_read_back(&[&cmd], read, |radio| {
            let mode = radio.mode_of(vfo_b);
            base == Some(data_mode(mode).unwrap_or(mode))
        })
        .await?;
        let Some(submode) = submode else {
            return Ok(());
        };
        let side = vfo_b && self.profile.family == ElecraftProtocolFamily::K4;
        let cmd = ElecraftCat::set_data_submode(side, submode);
        let read = if side { "DT$;" } else { "DT;" };
        if vfo_b && !side {
            // Wspólne `DT`: odpowiedź opisuje VFO A, o ile ono też jest w DATA.
            return self
                .set_and_read_back(&[&cmd], read, |radio| radio.last_submode == Some(submode))
                .await;
        }
        let name = crate::cat::native::elecraft::codec::data_submode_name(submode);
        self.set_and_read_back(&[&cmd], read, |radio| {
            let mode = radio.mode_of(vfo_b);
            name == Some(mode.strip_suffix("-R").unwrap_or(mode))
        })
        .await
    }

    fn mode_of(&self, vfo_b: bool) -> &str {
        if vfo_b {
            &self.mode_b
        } else {
            &self.state.mode
        }
    }

    /// Przed włączeniem splitu VFO B dostaje emisję i rodzaj DATA z VFO A (`v1.6.0` 7A).
    async fn set_split(&mut self, enabled: bool) -> Result<(), RigError> {
        if enabled {
            self.read_unknown().await?;
            let mode = self.state.mode.clone();
            if mode.is_empty() {
                return Err(RigError::Protocol {
                    detail: "the mode of the receiving VFO is unknown".to_string(),
                });
            }
            self.set_vfo_mode(true, &mode).await?;
        }
        let cmd = ElecraftCat::set_split(enabled);
        self.set_and_read_back(&[cmd], "FT;", |radio| {
            radio.state.split_known() && radio.state.split_enabled == enabled
        })
        .await
    }

    /// Zamiana VFO A i B: K4 ma do tego polecenie, a K3 i KX3 przycisk `A/B`.
    async fn swap_vfos(&mut self) -> Result<(), RigError> {
        let cmd = match self.profile.model_id {
            "K4" | "K4D" | "K4HD" => "AB5;",
            "K3" | "K3S" => "SWT11;",
            "KX3" => "SWT24;",
            _ => {
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::Elecraft,
                    command: "SwapVfo",
                });
            }
        };
        self.query_and_await_response("FA;", "FA").await?;
        self.query_and_await_response("FB;", "FB").await?;
        let before = self.vfos;
        self.set_and_read_back(&[cmd], "FA;", |radio| {
            same_frequency(radio.vfos.a, before.b)
        })
        .await?;
        self.vfos.b = 0;
        self.state.mode.clear();
        self.state.tx_vfo.clear();
        self.state.show_vfos(self.vfos);
        self.read_unknown().await
    }

    async fn read_optional(&mut self, read: &str, prefix: &str) -> Result<(), RigError> {
        let reply = self.ask(read, prefix, OPTIONAL_READ_TIMEOUT).await;
        self.health.optional(reply).map(|_| ())
    }

    /// Ustawia wartość i czyta ją z powrotem: stan programu pochodzi z odpowiedzi radia, a nie
    /// z żądania. Odmowa i stara wartość to błąd.
    async fn set_and_read_back(
        &mut self,
        commands: &[&str],
        read: &str,
        holds: impl Fn(&Self) -> bool,
    ) -> Result<(), RigError> {
        for command in commands {
            self.send_command_raw(command).await?;
        }
        let mut refusal = None;
        for attempt in 0..SETTLE_TRIES {
            if attempt > 0 {
                tokio::time::sleep(READ_BACK_PAUSE).await;
            }
            let prefix = read.trim_end_matches(';');
            match self.ask(read, prefix, Duration::from_millis(1500)).await {
                Ok(_) if holds(self) => return Ok(()),
                Ok(_) if refusal.is_some() => break,
                Ok(_) => {}
                // Odmowa dotyczy ustawienia albo pytania w trakcie zmiany pasma: rozstrzyga odczyt.
                Err(refused @ RigError::Rejected { .. }) => refusal = Some(refused),
                Err(error) => return Err(error),
            }
        }
        let wanted = commands.concat();
        Err(refusal.unwrap_or_else(|| RigError::Protocol {
            detail: format!("Elecraft radio did not follow '{wanted}'"),
        }))
    }

    /// RIT (`RT`) albo XIT (`XT`) ze wspólnym przesunięciem `RO`, sprawdzone odczytem `IF;`.
    async fn set_clarifier(&mut self, switch: &str, hz: i32) -> Result<(), RigError> {
        let hz = hz.clamp(-9999, 9999);
        let offset = ElecraftCat::set_rit_offset(false, hz);
        let commands = [switch, offset.as_str()];
        let commands = if hz == 0 { &commands[..1] } else { &commands };
        self.set_and_read_back(commands, "IF;", |radio| {
            let read = if switch.starts_with("RT") {
                radio.state.rit_hz
            } else {
                radio.state.xit_hz
            };
            read == hz
        })
        .await
    }

    /// Opróżnia bufor transportu, przetwarzając asynchroniczne zdarzenia Auto-Info.
    async fn drain_incoming_events(&mut self) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        let family = self.profile.family;

        let mut messages = Vec::new();

        if let Some(transport) = self.transport.as_mut() {
            // 1. Najpierw przetwórz to, co już znajduje się w buforze transportu
            loop {
                let decode_res = self.codec.decode_frame(transport.buffer());
                match decode_res {
                    Ok(Some((frame, consumed))) => {
                        transport.consume(consumed);
                        if !transport.is_own_echo(frame.raw.as_bytes())
                            && let Ok(msg) = self.codec.decode_message(&frame, family)
                            && !is_late_reply(transport, &msg)
                        {
                            messages.push(msg);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        transport.clear_buffer();
                        return Err(RigError::Protocol {
                            detail: format!("Elecraft codec error on {endpoint}: {e}"),
                        });
                    }
                }
            }

            // 2. Krótka próba odczytu asynchronicznych powiadomień ze strumienia
            let read_future = transport.read_chunk();
            if let Ok(res) = tokio::time::timeout(Duration::from_millis(20), read_future).await {
                match res {
                    Ok(_) => {
                        while let Ok(Some((frame, consumed))) =
                            self.codec.decode_frame(transport.buffer())
                        {
                            transport.consume(consumed);
                            if !transport.is_own_echo(frame.raw.as_bytes())
                                && let Ok(msg) = self.codec.decode_message(&frame, family)
                                && !is_late_reply(transport, &msg)
                            {
                                messages.push(msg);
                            }
                        }
                    }
                    Err(crate::cat::native::transport::TransportError::Closed) => {
                        return Err(RigError::NotConnected);
                    }
                    Err(crate::cat::native::transport::TransportError::Timeout { .. }) => {}
                    Err(e) => {
                        return Err(e.to_rig_error(CatBackendKind::Elecraft, &endpoint));
                    }
                }
            }
        } else {
            return Err(RigError::NotConnected);
        }

        for msg in &messages {
            self.apply_message_to_state(msg);
        }

        Ok(())
    }

    /// Wysyła zapytanie GET i oczekuje na dopasowaną odpowiedź, bezpiecznie
    /// przetwarzając i zachowując przeplatane zdarzenia Auto-Info.
    async fn query_and_await_response(
        &mut self,
        cmd: &str,
        expected_prefix: &str,
    ) -> Result<ElecraftMessage, RigError> {
        self.ask(cmd, expected_prefix, Duration::from_millis(1500))
            .await
    }

    async fn ask(
        &mut self,
        cmd: &str,
        expected_prefix: &str,
        timeout: Duration,
    ) -> Result<ElecraftMessage, RigError> {
        let endpoint = self.endpoint_name();
        let family = self.profile.family;

        let encoded = self.codec.encode_command(cmd);
        self.transport
            .as_mut()
            .ok_or(RigError::NotConnected)?
            .write_question(expected_prefix, &encoded)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Elecraft, &endpoint))?;

        let deadline = tokio::time::Instant::now() + timeout;
        // Po pominięciu spóźnionej odpowiedzi wolno zapytać jeszcze raz, ale tylko o odczyt.
        let is_read = cmd.trim_end_matches(';') == expected_prefix;

        loop {
            if let Some(transport) = self.transport.as_mut()
                && transport.replies.take_repeat()
                && is_read
            {
                transport
                    .write_all(&encoded)
                    .await
                    .map_err(|e| e.to_rig_error(CatBackendKind::Elecraft, &endpoint))?;
            }
            // Sprawdź, czy w buforze znajduje się już gotowa ramka
            let maybe_frame = {
                let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
                match self.codec.decode_frame(transport.buffer()) {
                    Ok(Some((frame, consumed))) => {
                        transport.consume(consumed);
                        Some(frame)
                    }
                    Ok(None) => None,
                    Err(e) => {
                        // Zły bajt zostałby na początku bufora i zatrzymał każdy następny odczyt.
                        transport.clear_buffer();
                        return Err(RigError::Protocol {
                            detail: format!("Elecraft codec error on {endpoint}: {e}"),
                        });
                    }
                }
            };

            if let Some(frame) = maybe_frame {
                let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
                if transport.is_own_echo(frame.raw.as_bytes()) {
                    continue;
                }
                if frame.is_error() {
                    let late = self
                        .transport
                        .as_mut()
                        .is_some_and(|transport| transport.replies.refusal_is_late());
                    if late {
                        continue;
                    }
                    return Err(RigError::Rejected { code: -1 });
                }

                let msg =
                    self.codec
                        .decode_message(&frame, family)
                        .map_err(|e| RigError::Protocol {
                            detail: format!("Elecraft parse error on {endpoint}: {e}"),
                        })?;

                if self
                    .transport
                    .as_mut()
                    .is_some_and(|transport| is_late_reply(transport, &msg))
                {
                    continue;
                }
                self.apply_message_to_state(&msg);

                if msg.matches_query_prefix(expected_prefix) {
                    return Ok(msg);
                }
                // W przeciwnym razie była to ramka Auto-Info; pętla kontynuuje oczekiwanie na dopasowaną odpowiedź
                continue;
            }

            // Oczekuj na nowe dane ze strumienia
            if tokio::time::Instant::now() >= deadline {
                return Err(RigError::Timeout {
                    endpoint,
                    operation: "query_response",
                });
            }

            let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
            let until = transport
                .replies
                .repeat_at()
                .map_or(deadline, |at| at.min(deadline));
            // Upływ czasu rozstrzyga następna iteracja: powtórka odczytu albo koniec czekania.
            if let Ok(read) = tokio::time::timeout_at(until, transport.read_chunk()).await {
                read.map_err(|e| e.to_rig_error(CatBackendKind::Elecraft, &endpoint))?;
            }
        }
    }

    /// Sonda read-only weryfikująca obecność i tożsamość transceivera bez wysyłania komend PTT/TX ani zapisu menu.
    pub async fn probe_internal(&mut self) -> Result<RigState, RigError> {
        self.state.forget_readings();
        self.open_transport().await?;

        // 1. Wyślij wyłącznie odczyt tożsamości (ID;)
        let id_msg = self.query_and_await_response("ID;", "ID").await?;
        if let ElecraftMessage::Identification(_) = id_msg {
            // Sukces identyfikacji
        } else {
            self.disconnect().await;
            return Err(RigError::Protocol {
                detail: "Unexpected response to ID; during probe".to_string(),
            });
        }

        // 2. Odczyt częstotliwości i emisji (read-only)
        let _ = self.query_and_await_response("FA;", "FA").await?;
        let _ = self.query_and_await_response("MD;", "MD").await?;

        let mut probed_state = self.state.clone();
        probed_state.connected = true;
        probed_state.ptt = false;
        self.disconnect().await;
        Ok(probed_state)
    }

    /// Pomocnicza metoda inherentna delegująca do probe_internal.
    pub async fn probe(&mut self) -> Result<RigState, RigError> {
        self.probe_internal().await
    }

    /// K4 TCP rozłącza klienta po 10 s bezczynności; wysyłaj `PING;` co sekundę.
    async fn maintain_k4_keepalive(&mut self) -> Result<(), RigError> {
        if self.profile.family != ElecraftProtocolFamily::K4
            || !matches!(self.connection, ElecraftConnection::Tcp(_))
            || self.transport.is_none()
        {
            return Ok(());
        }
        if self.last_k4_ping.elapsed() < Duration::from_secs(1) {
            return Ok(());
        }
        self.last_k4_ping = tokio::time::Instant::now();
        self.send_command_raw("PING;").await
    }

    /// Otwiera łącze, sprawdza tożsamość radia i włącza Auto-Info.
    async fn open_session(&mut self) -> Result<(), RigError> {
        self.state.forget_readings();
        self.vfos = VfoPair::default();
        self.mode_b.clear();
        self.clarifier = Clarifier::default();
        self.open_transport().await?;

        // Faza 1: Odczyt tożsamości i stanu początkowego (Strictly Read-Only)
        self.query_and_await_response("ID;", "ID").await?;
        let _ = self.query_and_await_response("FA;", "FA").await?;
        let _ = self.query_and_await_response("MD;", "MD").await;

        // Wykryj obecność opcjonalnego modułu KRX3 na K3/K3S za pomocą OM;
        if self.profile.static_subreceiver_capable
            && self.profile.family == ElecraftProtocolFamily::K3Compatible
        {
            match self.query_and_await_response("OM;", "OM").await {
                Ok(ElecraftMessage::OptionModule(opts)) => {
                    self.subreceiver_detected = Some(opts.contains('S'));
                }
                _ => {
                    self.subreceiver_detected = Some(false);
                }
            }
        } else if self.profile.family == ElecraftProtocolFamily::K4 {
            self.subreceiver_detected = Some(true);
        } else {
            self.subreceiver_detected = Some(false);
        }

        // Faza 2: Inicjalizacja sesji i Auto-Info (jeśli wspierane przez profil)
        if self.profile.supports_auto_info {
            let ai_cmd = ElecraftCat::set_auto_info(self.profile.preferred_auto_info_mode);
            match self.query_and_await_response(&ai_cmd, "AI").await {
                Ok(_) => {
                    self.ai_active = true;
                }
                Err(_) => {
                    // W razie braku akceptacji AI przez starszy firmware przejdź bezpiecznie do trybu pollingu
                    self.ai_active = false;
                }
            }
        }

        self.session_active = true;
        self.state.connected = true;
        Ok(())
    }

    /// Podstawia strumień dla następnego [`RigBackend::connect`] (testy bez sprzętu).
    pub fn replace_stream<S: AsyncReaderWriter + 'static>(&mut self, stream: S) {
        self.mock_stream = Some(Box::new(stream));
    }

    /// Zamyka łącze, które nie jest sesją: pozostałość po nieudanej albo przerwanej próbie
    /// (`F-LOW-07`). Nic nie wysyła do radia.
    async fn drop_link(&mut self) {
        if let Some(mut transport) = self.transport.take() {
            transport.close().await;
        }
        self.ai_active = false;
        self.state.connected = false;
    }
}

impl RigBackend for ElecraftBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        let tap = tap.with_encoding(FrameEncoding::Text);
        if let Some(transport) = self.transport.as_mut() {
            transport.set_frame_tap(Some(tap.clone()));
        }
        self.frame_tap = Some(tap);
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Elecraft
    }

    fn capabilities(&self) -> RigCapabilities {
        self.profile.capabilities
    }

    fn max_power_watts(&self) -> Option<f32> {
        self.profile
            .capabilities
            .power
            .then(|| self.profile.max_power_watts())
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            if self.session_active {
                self.disconnect().await;
            }
            self.drop_link().await;
            let opened = self.open_session().await;
            if opened.is_err() {
                self.drop_link().await;
            }
            opened
        })
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            if !self.session_active || self.transport.is_none() {
                return Err(RigError::NotConnected);
            }
            self.ptt_read_in_poll = false;

            self.maintain_k4_keepalive().await?;
            // 1. Zawsze najpierw opróżnij bufor z nadchodzących zdarzeń Auto-Info
            self.drain_incoming_events().await?;
            self.health.start();

            // 2. Jeśli Auto-Info jest aktywne, zweryfikuj stan PTT, w przeciwnym razie odpytaj brakujące pola
            if self.ai_active {
                let ptt = self.query_and_await_response("TQ;", "TQ").await;
                self.health.required(ptt)?;
            } else {
                for (read, prefix) in [("TQ;", "TQ"), ("FA;", "FA"), ("MD;", "MD")] {
                    let reply = self.query_and_await_response(read, prefix).await;
                    self.health.required(reply)?;
                }
                // Bez powiadomień split mógł się zmienić między cyklami.
                self.state.tx_vfo.clear();
                self.vfos.b = 0;
            }
            self.read_unknown().await?;

            // 3. Odczyt mierników (w zależności od możliwości profilu)
            if self.profile.family == ElecraftProtocolFamily::K4
                && self.profile.capabilities.s_meter
            {
                self.read_optional("SMH;", "SMH").await?;
            } else if self.profile.family == ElecraftProtocolFamily::K3Compatible {
                self.read_optional("SM;", "SM").await?;
            }

            if self.profile.capabilities.power && self.state.ptt {
                self.read_optional("PO;", "PO").await?;
            }
            self.health.finish()?;

            Ok(self.state.clone())
        })
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            if !self.session_active || self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            match command {
                RigCommand::ShowSpot(_) | RigCommand::ClearSpots => Err(RigError::Unsupported {
                    backend: CatBackendKind::Elecraft,
                    command: "ShowSpot",
                }),
                RigCommand::SendCw(_) | RigCommand::StopCw | RigCommand::SetCwSpeed(_) => {
                    Err(RigError::Unsupported {
                        backend: CatBackendKind::Elecraft,
                        command: "SendCw",
                    })
                }
                RigCommand::SetFrequency(hz) => {
                    if !self.profile.capabilities.frequency {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetFrequency",
                        });
                    }
                    let cmd = ElecraftCat::set_freq(false, *hz);
                    self.set_and_read_back(&[&cmd], "FA;", |radio| {
                        same_frequency(radio.vfos.a, *hz)
                    })
                    .await?;
                    // Zmiana pasma przywraca jego ustawienia, więc emisję i split trzeba
                    // przeczytać od nowa.
                    self.state.mode.clear();
                    self.state.tx_vfo.clear();
                    self.read_unknown().await
                }
                RigCommand::SetSplitFrequency(hz) => {
                    if !self.profile.capabilities.split_frequency {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetSplitFrequency",
                        });
                    }
                    if !self.profile.supports_vfo_b_modifier {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "vfo_b_unsupported",
                        });
                    }
                    let cmd = ElecraftCat::set_freq(true, *hz);
                    self.set_and_read_back(&[&cmd], "FB;", |radio| {
                        same_frequency(radio.vfos.b, *hz)
                    })
                    .await
                }
                RigCommand::SetMode { mode, .. } => {
                    if !self.profile.capabilities.mode {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetMode",
                        });
                    }
                    if !self.state.split_known() {
                        self.read_unknown().await?;
                    }
                    // W splicie emisja trafia najpierw na VFO nadawcze.
                    if self.state.split_enabled {
                        self.set_vfo_mode(true, mode).await?;
                    }
                    self.set_vfo_mode(false, mode).await
                }
                RigCommand::SetPassband(hz) => {
                    if !self.profile.capabilities.passband {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetPassband",
                        });
                    }
                    let cmd = ElecraftCat::set_passband(false, *hz);
                    // Radio zaokrągla i ogranicza szerokość zależnie od emisji: wystarczy zmiana.
                    self.query_and_await_response("BW;", "BW").await?;
                    let before = self.state.passband_hz;
                    self.set_and_read_back(&[&cmd], "BW;", |radio| {
                        let read = radio.state.passband_hz;
                        read != before || read.abs_diff(*hz) <= 50
                    })
                    .await
                }
                RigCommand::SetSplit { enabled, .. } => {
                    if !self.profile.capabilities.split {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetSplit",
                        });
                    }
                    self.set_split(*enabled).await
                }
                RigCommand::SetPtt(ptt) => {
                    if !self.profile.capabilities.ptt {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetPtt",
                        });
                    }

                    if *ptt {
                        // Krytyczny rygor PTT: SetPtt(true) NIE JEST PONAWIANE w razie błędu/timeoutu
                        let cmd = ElecraftCat::set_ptt(true);
                        // Przed zapisem: radio mogło przyjąć TX także wtedy, gdy zapis przerwano.
                        self.ptt_commanded = self.transport.is_some();
                        self.send_command_raw(cmd).await?;
                        // Wymóg potwierdzenia sprzętowego (CAT-006): zapytanie TQ;
                        let reply = self.query_and_await_response("TQ;", "TQ").await;
                        if let Ok(ElecraftMessage::TransmitStatus(true)) = reply {
                            self.confirmed_ptt = true;
                            self.ptt_commanded = true;
                            self.state.ptt = true;
                            Ok(())
                        } else {
                            // Brak potwierdzenia TX (odmowa, timeout, błąd łącza): radio mogło
                            // już przyjąć TX. Stan PTT pozostaje niepotwierdzony — RX zapisuje
                            // wyłącznie odczyt `TQ0` — i wykonujemy jedną ograniczoną czasowo
                            // próbę powrotu do RX.
                            self.confirmed_ptt = false;
                            let off = ElecraftCat::set_ptt(false);
                            let _ = tokio::time::timeout(
                                Duration::from_millis(300),
                                self.send_command_raw(off),
                            )
                            .await;
                            match reply {
                                Err(err) => Err(err),
                                Ok(_) => Err(RigError::Protocol {
                                    detail: "Elecraft radio did not confirm TX transition"
                                        .to_string(),
                                }),
                            }
                        }
                    } else {
                        // SetPtt(false): jednorazowa próba wyłączenia nadawania
                        let cmd = ElecraftCat::set_ptt(false);
                        self.send_command_raw(cmd).await?;
                        // Wymóg potwierdzenia sprzętowego (CAT-006): K4 używa TQX; (omija 300 ms
                        // holdoff), natomiast K3/K3S/KX2/KX3 obsługują wyłącznie TQ;.
                        let (ptt_query, expected_prefix) =
                            if self.profile.family == ElecraftProtocolFamily::K4 {
                                ("TQX;", "TQX")
                            } else {
                                ("TQ;", "TQ")
                            };
                        let reply = self
                            .query_and_await_response(ptt_query, expected_prefix)
                            .await?;
                        if let ElecraftMessage::TransmitStatus(false) = reply {
                            self.confirmed_ptt = false;
                            self.ptt_commanded = false;
                            self.state.ptt = false;
                            Ok(())
                        } else {
                            // Brak potwierdzenia RX nie kasuje obowiązku odkluczenia.
                            Err(RigError::Protocol {
                                detail: "Elecraft radio did not confirm RX transition".to_string(),
                            })
                        }
                    }
                }
                RigCommand::SwapVfo => self.swap_vfos().await,
                RigCommand::SetVfo(vfo) => {
                    if !self.profile.capabilities.vfo {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetVfo",
                        });
                    }
                    if vfo_choice(vfo) != Some(false) {
                        // Radio odbiera zawsze na VFO A: `FR1;` wyłącza tylko split.
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetVfo",
                        });
                    }
                    Ok(())
                }
                RigCommand::SetRit(hz) => {
                    if !self.profile.capabilities.rit {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetRit",
                        });
                    }
                    let cmd = ElecraftCat::set_rit(false, *hz != 0);
                    self.set_clarifier(cmd, *hz).await
                }
                RigCommand::SetXit(hz) => {
                    if !self.profile.capabilities.xit {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetXit",
                        });
                    }
                    let cmd = ElecraftCat::set_xit(false, *hz != 0);
                    self.set_clarifier(cmd, *hz).await
                }
                RigCommand::SetPower(watts) => {
                    if !self.profile.capabilities.power {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Elecraft,
                            command: "SetPower",
                        });
                    }
                    let is_k4 = self.profile.family == ElecraftProtocolFamily::K4;
                    let is_qrp = self.profile.model_id == "KX2" || self.profile.model_id == "KX3";
                    let max_w = self.profile.max_power_watts();
                    let cmd = ElecraftCat::set_power(*watts, max_w, is_k4, is_qrp);
                    let wanted = watts.clamp(0.0, max_w);
                    self.set_and_read_back(&[&cmd], "PC;", |radio| {
                        (radio.state.rf_power_watts - wanted).abs() <= 0.5
                    })
                    .await
                }
            }
        })
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(mut transport) = self.transport.take() {
                // Jeśli sesja była aktywna i potwierdzono załączenie PTT, wykonaj pojedynczą ograniczoną próbę RX;
                if self.session_active
                    && (self.confirmed_ptt || self.ptt_commanded)
                    && self.profile.capabilities.ptt
                {
                    let rx_cmd = ElecraftCat::set_ptt(false);
                    let bytes = self.codec.encode_command(rx_cmd);
                    let _ = tokio::time::timeout(
                        Duration::from_millis(200),
                        transport.write_command(&bytes),
                    )
                    .await;
                    self.confirmed_ptt = false;
                    self.ptt_commanded = false;
                }

                // Jeśli Auto-Info było aktywne, wykonaj pojedynczą ograniczoną próbę wyłączenia AI0;
                if self.session_active && self.ai_active && self.profile.supports_auto_info {
                    let ai_off_cmd = ElecraftCat::set_auto_info(0);
                    let bytes = self.codec.encode_command(&ai_off_cmd);
                    let _ = tokio::time::timeout(
                        Duration::from_millis(200),
                        transport.write_command(&bytes),
                    )
                    .await;
                    self.ai_active = false;
                }
            }

            self.session_active = false;
            self.ai_active = false;
            self.confirmed_ptt = false;
            self.ptt_commanded = false;
            self.subreceiver_detected = None;
            self.state.connected = false;
        })
    }

    /// Samo PTT: `TQX;` na K4 (bez podtrzymania 300 ms), `TQ;` na pozostałych.
    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            if !self.session_active || self.transport.is_none() {
                return Err(RigError::NotConnected);
            }
            self.ptt_read_in_poll = false;
            let (query, prefix) = if self.profile.family == ElecraftProtocolFamily::K4 {
                ("TQX;", "TQX")
            } else {
                ("TQ;", "TQ")
            };
            self.query_and_await_response(query, prefix).await?;
            Ok(self.state.clone())
        })
    }

    fn ptt_reading_fresh(&self) -> bool {
        self.ptt_read_in_poll
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            let state = self.probe_internal().await?;
            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("Elecraft ({})", self.profile.name)),
                model: Some(self.profile.name.to_string()),
                firmware: None,
                capabilities: self.capabilities(),
                state: Some(state),
                safe_diagnostic: format!(
                    "Połączenie z Elecraft ({}) powiodło się",
                    self.profile.name
                ),
            })
        })
    }
}

/// Zapisuje emisję z `MD` albo `IF`. Obie podają samo „DATA”; rodzaj jest w `DT` i zostaje,
/// dopóki radio nie wyjdzie z DATA.
fn note_mode(shown: &mut String, mode: &str) {
    if data_mode(shown) != Some(mode) {
        *shown = mode.to_string();
    }
}

fn note_data_mode(shown: &mut String, name: &str) {
    match data_mode(shown) {
        Some("DATA") => *shown = name.to_string(),
        Some(_) => *shown = format!("{name}-R"),
        None => {}
    }
}

/// Rodzina DATA nazwy emisji: `Some("DATA")` także dla `FSK D`, `Some("DATA-R")` dla `FSK D-R`.
fn data_mode(mode: &str) -> Option<&'static str> {
    let (name, family) = match mode.strip_suffix("-R") {
        Some(name) => (name, "DATA-R"),
        None => (mode, "DATA"),
    };
    let known = name == "DATA"
        || (0..=3)
            .any(|code| crate::cat::native::elecraft::codec::data_submode_name(code) == Some(name));
    known.then_some(family)
}

/// Czy komunikat odpowiada na pytanie, na które nikt już nie czeka.
fn is_late_reply(
    transport: &mut AsyncFramedTransport<Box<dyn AsyncReaderWriter>>,
    message: &ElecraftMessage,
) -> bool {
    transport
        .replies
        .is_late(|prefix| message.matches_query_prefix(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::native::elecraft::models::{ELECRAFT_K3_PROFILE, ELECRAFT_KX2_PROFILE};
    use crate::cat::native::text_radio::{TextRadio, attach, lock};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    async fn read_command<R: tokio::io::AsyncReadExt + Unpin>(reader: &mut R) -> String {
        let mut cmd = String::new();
        let mut buf = [0u8; 1];
        while let Ok(1) = reader.read(&mut buf).await {
            cmd.push(buf[0] as char);
            if buf[0] == b';' {
                break;
            }
        }
        cmd
    }

    #[tokio::test]
    async fn elecraft_backend_connects_read_only_first() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // Krok 1: Radio musi odebrać wyłącznie ID; jako pierwszy rozkaz
            let n = server.read(&mut buf).await.unwrap();
            let s = std::str::from_utf8(&buf[..n]).unwrap();
            assert_eq!(s, "ID;");
            server.write_all(b"ID017;").await.unwrap();

            // Następnie odpytanie stanu początkowego
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;OMAP1S;")
                .await
                .unwrap();

            // Faza 2: Aktywacja AI2;
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.unwrap();
        assert!(backend.is_session_active());
        assert!(backend.is_ai_active());
        assert!(backend.has_subreceiver());
        assert_eq!(backend.current_state().frequency_hz, 14_074_000);

        server_jh.await.unwrap();
    }

    /// Odczyt `SMH` ma opis w stopniach S; bez niego program uznałby siłę sygnału za nieznaną.
    #[test]
    fn v160_7a_the_signal_of_a_k4_is_a_known_reading() {
        use crate::cat::native::elecraft::models::ELECRAFT_K4_PROFILE;
        let (client, _server) = duplex(64);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K4_PROFILE.clone());
        assert_eq!(backend.state.s_meter_unit, "");
        for (dbm, unit) in [(-85.0, "S7"), (-53.0, "S9+20dB")] {
            let vfo_b = false;
            backend.apply_message_to_state(&ElecraftMessage::HighResSMeter { vfo_b, dbm });
            assert_eq!(backend.state.s_meter_dbm, dbm);
            assert_eq!(backend.state.s_meter_unit, unit);
        }
    }

    #[tokio::test]
    async fn elecraft_backend_probe_is_strictly_read_only() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // Probe wysyła wyłącznie ID;, FA;, MD;
            let n = server.read(&mut buf).await.unwrap();
            let s = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(!s.contains("TX"));
            assert!(!s.contains("RX"));
            assert!(!s.contains("AI"));
            server.write_all(b"ID017;").await.unwrap();

            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"FA00014074000;").await.unwrap();

            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"MD2;").await.unwrap();
        });

        let state = backend.probe().await.unwrap();
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.mode, "USB");

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_connect_never_sends_tx() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            let mut all_received = String::new();
            while let Ok(n) = server.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let s = std::str::from_utf8(&buf[..n]).unwrap();
                all_received.push_str(s);

                if s.contains("ID;") {
                    server.write_all(b"ID017;").await.unwrap();
                } else if s.contains("FA;") {
                    server
                        .write_all(
                            b"FA00014074000;FB00007074000;MD2;IF00014074000     +000000 000200001;OMAP1S;",
                        )
                        .await
                        .unwrap();
                } else if s.contains("AI2;") {
                    server.write_all(b"AI2;").await.unwrap();
                    break;
                }
            }
            assert!(!all_received.contains("TX;"));
            assert!(!all_received.contains("TX1;"));
        });

        backend.connect().await.unwrap();
        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_enables_ai_only_after_confirmation() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(
                    b"FA00014074000;FB00007074000;MD2;IF00014074000     +000000 000200001;OMAP1S;",
                )
                .await
                .unwrap();

            // Radio odrzuca komendę AI2; zwracając błąd ?;
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"?;").await.unwrap();
        });

        backend.connect().await.unwrap();
        // Ponieważ radio odrzuciło AI2;, backend musi pozostać w trybie ai_active == false
        assert!(!backend.is_ai_active());
        assert!(backend.is_session_active());

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_poll_reads_state() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        backend.connect().await.unwrap();
        let state = backend.poll().await.unwrap();
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.mode, "USB");
        assert!(!state.ptt);
        assert_eq!(backend.raw_smeter(), Some(12));

        // Gdy radio samo podaje zmiany, następny cykl pyta tylko o PTT i miernik.
        lock(&radio).forget_frames();
        backend.poll().await.unwrap();
        assert_eq!(lock(&radio).asked, ["TQ;", "SM;"]);
        assert_eq!(lock(&radio).set, [] as [String; 0]);
    }

    #[tokio::test]
    async fn elecraft_backend_execute_frequency() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        backend
            .execute(&RigCommand::SetFrequency(7_040_000))
            .await
            .unwrap();
        assert_eq!(backend.current_state().frequency_hz, 7_040_000);
        assert_eq!(lock(&radio).set, ["FA00007040000;"]);
    }

    #[tokio::test]
    async fn elecraft_backend_execute_mode() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 500,
            })
            .await
            .unwrap();
        assert_eq!(backend.current_state().mode, "CW");
        assert_eq!(lock(&radio).set, ["MD3;"]);
    }

    #[tokio::test]
    async fn elecraft_backend_execute_split() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        backend
            .execute(&RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            })
            .await
            .unwrap();
        assert!(backend.current_state().split_enabled);
        // Emisja VFO nadawczego jest gotowa, zanim split pozwoli na nim nadawać.
        assert_eq!(lock(&radio).set, ["MD$2;", "FT1;"]);
    }

    #[tokio::test]
    async fn elecraft_backend_execute_ptt() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            assert_eq!(read_command(&mut server).await, "ID;");
            server.write_all(b"ID017;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "FA;");
            server
                .write_all(b"FA00014074000;FB00007074000;")
                .await
                .unwrap();

            assert_eq!(read_command(&mut server).await, "MD;");
            server.write_all(b"MD2;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "OM;");
            server.write_all(b"OMAP1S;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "AI2;");
            server.write_all(b"AI2;").await.unwrap();

            // SetPtt(true): komenda TX; oraz zapytanie TQ;
            assert_eq!(read_command(&mut server).await, "TX;");
            assert_eq!(read_command(&mut server).await, "TQ;");
            server.write_all(b"TQ1;").await.unwrap();

            // SetPtt(false): na K3 komenda RX; oraz zapytanie TQ; (TQX; wyłącznie dla K4)
            assert_eq!(read_command(&mut server).await, "RX;");
            assert_eq!(read_command(&mut server).await, "TQ;");
            server.write_all(b"TQ0;").await.unwrap();
        });

        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        assert!(backend.current_state().ptt);

        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        assert!(!backend.current_state().ptt);

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_rejects_unsupported_command() {
        let (client, mut server) = duplex(1024);
        // KX2 nie wspiera subreceivera ani nieobsługiwanych trybów
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_KX2_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.unwrap();
        // Emisja niewspierana
        let res = backend
            .execute(&RigCommand::SetMode {
                mode: "UNKNOWN_MODE".to_string(),
                passband_hz: 500,
            })
            .await;
        assert!(matches!(res, Err(RigError::Unsupported { .. })));

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_timeout_is_typed() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            // Serwer milczy (nie odpowiada na ID;)
            tokio::time::sleep(Duration::from_millis(2000)).await;
        });

        let res = backend.connect().await;
        assert!(matches!(res, Err(RigError::Timeout { .. })));

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_disconnect_is_idempotent() {
        let (client, _) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        backend.disconnect().await;
        backend.disconnect().await;
        backend.disconnect().await;
        assert!(!backend.is_session_active());
    }

    #[tokio::test]
    async fn elecraft_backend_ptt_true_is_not_retried() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;OMAP1S;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();

            // Zamykamy połączenie od strony serwera tuż przed PTT
            drop(server);
        });

        backend.connect().await.unwrap();
        // Próba PTT przy zerwanym połączeniu
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err());
        assert!(!backend.confirmed_ptt);

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_handles_interleaved_ai_and_response() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        backend.connect().await.unwrap();
        // Radio wysyła powiadomienie `BG` tuż przed odpowiedzią na `TQ;`.
        lock(&radio).value("TQ", "BG05R;TQ0;");
        let st = backend.poll().await.unwrap();
        assert!(!st.ptt);
        assert_eq!(backend.raw_smeter(), Some(12));
    }

    #[tokio::test]
    async fn elecraft_backend_partial_reads_preserve_data() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            // Wysyłamy w kawałkach:
            server.write_all(b"FA00014").await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            server
                .write_all(b"074000;FB00007074000;MD2;OMAP1S;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.unwrap();
        assert_eq!(backend.current_state().frequency_hz, 14_074_000);

        server_jh.await.unwrap();
    }

    #[test]
    fn elecraft_backend_capabilities_match_profile() {
        let (client, _) = duplex(64);
        let backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        let caps = backend.capabilities();
        assert!(caps.frequency);
        assert!(caps.mode);
        assert!(caps.ptt);
        assert!(caps.power);
        assert!(!caps.s_meter);
    }

    #[tokio::test]
    async fn elecraft_disconnect_skips_ai_off_when_ai_inactive() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;OMAP1S;")
                .await
                .unwrap();
            // Odrzucenie AI
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"?;").await.unwrap();

            // Przy rozłączeniu AI0; nie powinno zostać wysłane
            let n = server.read(&mut buf).await.unwrap_or(0);
            if n > 0 {
                let s = std::str::from_utf8(&buf[..n]).unwrap();
                assert!(!s.contains("AI0;"));
            }
        });

        backend.connect().await.unwrap();
        assert!(!backend.is_ai_active());
        backend.disconnect().await;

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_disconnect_sends_ai_off_once_when_active() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;OMAP1S;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();

            // Przy rozłączeniu powinno przyjść AI0;
            let n = server.read(&mut buf).await.unwrap();
            let s = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(s.contains("AI0;"));
        });

        backend.connect().await.unwrap();
        assert!(backend.is_ai_active());
        backend.disconnect().await;

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_disconnect_skips_rx_when_ptt_not_confirmed() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;OMAP1S;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();

            let n = server.read(&mut buf).await.unwrap_or(0);
            if n > 0 {
                let s = std::str::from_utf8(&buf[..n]).unwrap();
                // Nie było PTT, więc nie wysyłaj RX;
                assert!(!s.contains("RX;"));
            }
        });

        backend.connect().await.unwrap();
        assert!(!backend.confirmed_ptt);
        backend.disconnect().await;

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_disconnect_sends_rx_once_when_ptt_confirmed() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            assert_eq!(read_command(&mut server).await, "ID;");
            server.write_all(b"ID017;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "FA;");
            server
                .write_all(b"FA00014074000;FB00007074000;")
                .await
                .unwrap();

            assert_eq!(read_command(&mut server).await, "MD;");
            server.write_all(b"MD2;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "OM;");
            server.write_all(b"OMAP1S;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "AI2;");
            server.write_all(b"AI2;").await.unwrap();

            // SetPtt(true)
            assert_eq!(read_command(&mut server).await, "TX;");
            assert_eq!(read_command(&mut server).await, "TQ;");
            server.write_all(b"TQ1;").await.unwrap();

            // Disconnect sends RX; and AI0;
            assert_eq!(read_command(&mut server).await, "RX;");
            assert_eq!(read_command(&mut server).await, "AI0;");
        });

        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        assert!(backend.confirmed_ptt);

        backend.disconnect().await;
        assert!(!backend.confirmed_ptt);

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_disconnect_cleanup_is_bounded() {
        let (client, server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        drop(server); // Druga strona jest zamknięta

        // Disconnect nie może wisieć ani panikować
        let start = std::time::Instant::now();
        backend.disconnect().await;
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn elecraft_backend_k3_krx3_detection_with_s() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            // OM zawiera 'S' (KRX3 zainstalowany)
            server.write_all(b"OMAP1S;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.unwrap();
        assert!(backend.has_subreceiver());
        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_k3_krx3_detection_without_s() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            // OM bez 'S' (brak modułu KRX3)
            server.write_all(b"OMAP1;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.unwrap();
        assert!(!backend.has_subreceiver());
        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_backend_kx2_has_subreceiver_false() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_KX2_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"ID017;").await.unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"FA00014074000;FB00007074000;MD2;")
                .await
                .unwrap();
            let _ = server.read(&mut buf).await.unwrap();
            server.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.unwrap();
        // KX2 nie ma modułu drugiego odbiornika w.cz.
        assert!(!backend.has_subreceiver());
        server_jh.await.unwrap();
    }

    #[test]
    fn elecraft_backend_data_submode_preserves_data_r() {
        let (client, _) = duplex(64);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());
        backend.state.mode = "DATA-R".to_string();

        let msg = ElecraftMessage::DataSubMode {
            vfo_b: false,
            submode: 3,
            name: "PSK D",
        };
        backend.apply_message_to_state(&msg);
        assert_eq!(backend.current_state().mode, "PSK D-R");
    }

    #[tokio::test]
    async fn elecraft_backend_kx2_set_split_frequency_allowed() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_KX2_PROFILE.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        backend
            .execute(&RigCommand::SetSplitFrequency(14_075_000))
            .await
            .unwrap();
        assert_eq!(
            backend.current_state().tx_frequency_hz,
            None,
            "no split yet"
        );
        assert_eq!(lock(&radio).set, ["FB00014075000;"]);
    }

    #[tokio::test]
    async fn elecraft_backend_power_qrp_scale() {
        let (client, server) = duplex(1024);
        let radio = attach(server, TextRadio::elecraft());
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_KX2_PROFILE.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        // KX2: `PC005;` bez sufiksu L, który ma tylko K4.
        backend.execute(&RigCommand::SetPower(5.0)).await.unwrap();
        assert_eq!(backend.current_state().rf_power_watts, 5.0);
        assert_eq!(lock(&radio).set, ["PC005;"]);
    }

    #[tokio::test]
    async fn elecraft_k4_uses_tqx_on_ptt_off_and_tolerates_mid_query_pong() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(
            client,
            crate::cat::native::elecraft::ELECRAFT_K4_PROFILE.clone(),
        );

        let server_jh = tokio::spawn(async move {
            assert_eq!(read_command(&mut server).await, "ID;");
            server.write_all(b"ID017;").await.unwrap();
            assert_eq!(read_command(&mut server).await, "FA;");
            // Wstrzyknij PONG; przed odpowiedzią na FA; — nie może przerwać zapytania.
            server
                .write_all(b"PONG;FA00014074000;FB00007074000;")
                .await
                .unwrap();
            assert_eq!(read_command(&mut server).await, "MD;");
            server.write_all(b"MD2;").await.unwrap();
            assert_eq!(read_command(&mut server).await, "AI2;");
            server.write_all(b"AI2;").await.unwrap();

            assert_eq!(read_command(&mut server).await, "RX;");
            assert_eq!(read_command(&mut server).await, "TQX;");
            server.write_all(b"PONG;TQX0;").await.unwrap();
        });

        backend.connect().await.unwrap();
        assert_eq!(backend.current_state().frequency_hz, 14_074_000);
        backend.execute(&RigCommand::SetPtt(false)).await.unwrap();
        assert!(!backend.current_state().ptt);
        server_jh.await.unwrap();
    }

    /// Połączenie K3 do stanu gotowości (AI2 aktywne).
    async fn k3_connect_script(server: &mut tokio::io::DuplexStream) {
        assert_eq!(read_command(server).await, "ID;");
        server.write_all(b"ID017;").await.unwrap();
        assert_eq!(read_command(server).await, "FA;");
        server
            .write_all(b"FA00014074000;FB00007074000;")
            .await
            .unwrap();
        assert_eq!(read_command(server).await, "MD;");
        server.write_all(b"MD2;").await.unwrap();
        assert_eq!(read_command(server).await, "OM;");
        server.write_all(b"OMAP1S;").await.unwrap();
        assert_eq!(read_command(server).await, "AI2;");
        server.write_all(b"AI2;").await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_rejected_tq_after_tx_sends_one_rx_and_keeps_ptt_unconfirmed() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            k3_connect_script(&mut server).await;
            assert_eq!(read_command(&mut server).await, "TX;");
            assert_eq!(read_command(&mut server).await, "TQ;");
            server.write_all(b"?;").await.unwrap();
            assert_eq!(read_command(&mut server).await, "RX;");
        });

        backend.connect().await.unwrap();
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(
            matches!(res, Err(RigError::Rejected { .. })),
            "rejected TQ must fail the TX request: {res:?}"
        );
        assert!(!backend.confirmed_ptt);
        assert!(backend.ptt_commanded, "RX duty must survive the failure");

        server_jh.await.unwrap();
    }

    #[tokio::test]
    async fn elecraft_tq_timeout_after_tx_sends_one_rx_and_keeps_ptt_unconfirmed() {
        let (client, mut server) = duplex(1024);
        let mut backend = ElecraftBackend::with_stream(client, ELECRAFT_K3_PROFILE.clone());

        let server_jh = tokio::spawn(async move {
            k3_connect_script(&mut server).await;
            assert_eq!(read_command(&mut server).await, "TX;");
            assert_eq!(read_command(&mut server).await, "TQ;");
            // Brak odpowiedzi: backend po limicie czasu wysyła jedno RX;
            assert_eq!(read_command(&mut server).await, "RX;");
            // Poll: TQ; bez odpowiedzi nie potwierdza stanu PTT.
            assert_eq!(read_command(&mut server).await, "TQ;");
            let _ = read_command(&mut server).await;
        });

        backend.connect().await.unwrap();
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err(), "TQ timeout must fail the TX request");
        assert!(!backend.confirmed_ptt);
        assert!(backend.ptt_commanded);

        let _ = backend.poll().await;
        assert!(!backend.ptt_reading_fresh());

        drop(backend);
        server_jh.await.unwrap();
    }
}
