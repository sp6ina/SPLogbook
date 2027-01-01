// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Natywny backend Icom CI-V sterowania transceiverem.
//!
//! Zapewnia pełną obsługę protokołu Icom CI-V przez port szeregowy / USB Virtual COM:
//! - trwała sesja I/O z eliminacją echa (CI-V Echo Back),
//! - bezpieczne rozkazy PTT bez automatycznego retry w razie błędu,
//! - odczyt i zapis częstotliwości BCD, emisji, filtrów, S-metra, mocy i PTT,
//! - pełna zgodność z kontraktem [`RigBackend`] oraz typowanymi błędami [`RigError`].

use crate::cat::frame_log::{FrameEncoding, FrameTap};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::native::icom::codec::{
    CI_V_CONTROLLER, CI_V_NAK, IcomCiVCodec, IcomCiVFrame, IcomCodecError, command, subcommand,
};
use crate::cat::native::icom::replies::{CivReplies, Owner};
use crate::cat::native::profile::{NativeRigCapabilities, RigModelProfile};
use crate::cat::native::transport::{AsyncFramedTransport, SerialConfig, open_serial_stream};
use crate::cat::native::{NativeRigCommand, NativeRigEvent};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState, vfo_choice};

/// Pomocnicza cecha dla strumieni I/O (umożliwia testy na tokio::io::duplex).
pub trait AsyncReaderWriter: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncReaderWriter for T {}

/// Po pominięciu cudzej odpowiedzi tyle czekamy w ciszy na własną, zanim zapytamy radio.
const SETTLE_AFTER_FOREIGN_REPLY: Duration = Duration::from_millis(150);
/// Ile razy wysłać ramkę zniszczoną przez kolizję (`FC`). `PTT ON` wychodzi zawsze raz.
const COLLISION_ATTEMPTS: u32 = 3;

/// Najdłuższe czekanie na odpowiedź, której starszy model może nie znać.
const OPTIONAL_READ_TIMEOUT: Duration = Duration::from_millis(300);
/// `07 B0`: VFO A i B (albo MAIN i SUB) zamieniają się miejscami.
const VFO_EXCHANGE: u8 = 0xB0;

/// Backend natywnego protokołu Icom CI-V.
pub struct IcomCiVBackend {
    config: SerialConfig,
    profile: RigModelProfile,
    radio_address: u8,
    controller_address: u8,
    transport: Option<AsyncFramedTransport<Box<dyn AsyncReaderWriter>>>,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
    mock_stream: Option<Box<dyn AsyncReaderWriter>>,
    state: RigState,
    codec: IcomCiVCodec,
    /// Polecenia bez odpowiedzi: do którego należy `FB`, `FA` albo ramka z danymi.
    replies: CivReplies,
    pending_events: Vec<NativeRigEvent>,
    /// Wysłano komendę TX, choć radio mogło jej nie potwierdzić.
    ptt_commanded: bool,
    /// Czy ostatni [`RigBackend::poll`] odczytał PTT z radia (`10B.1g`, `F-HIGH-05`).
    ptt_read_in_poll: bool,
    split_reading: SplitReading,
}

impl IcomCiVBackend {
    /// Tworzy nowy backend CI-V dla zadanego portu i profilu.
    pub fn new(config: SerialConfig, profile: RigModelProfile, radio_address: Option<u8>) -> Self {
        let addr = radio_address
            .or(profile.default_ci_v_address)
            .unwrap_or(0x94);
        Self {
            config,
            profile,
            radio_address: addr,
            controller_address: CI_V_CONTROLLER,
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            codec: IcomCiVCodec::new(CI_V_CONTROLLER, addr),
            replies: CivReplies::default(),
            pending_events: Vec::new(),
            ptt_commanded: false,
            ptt_read_in_poll: false,
            split_reading: SplitReading::default(),
        }
    }

    /// Tworzy backend z bezpośrednio wstrzykniętym strumieniem I/O (dla testów bez sprzętu).
    pub fn with_stream<S: AsyncReaderWriter + 'static>(
        stream: S,
        config: SerialConfig,
        profile: RigModelProfile,
        radio_address: Option<u8>,
    ) -> Self {
        let addr = radio_address
            .or(profile.default_ci_v_address)
            .unwrap_or(0x94);
        Self {
            config,
            profile,
            radio_address: addr,
            controller_address: CI_V_CONTROLLER,
            transport: None,
            frame_tap: None,
            mock_stream: Some(Box::new(stream)),
            state: RigState::default(),
            codec: IcomCiVCodec::new(CI_V_CONTROLLER, addr),
            replies: CivReplies::default(),
            pending_events: Vec::new(),
            ptt_commanded: false,
            ptt_read_in_poll: false,
            split_reading: SplitReading::default(),
        }
    }

    /// Zwraca adres CI-V transceivera.
    pub fn radio_address(&self) -> u8 {
        self.radio_address
    }

    /// Zwraca profil modelu radia.
    pub fn profile(&self) -> &RigModelProfile {
        &self.profile
    }

    /// Zwraca bieżący odczytany stan radia.
    pub fn current_state(&self) -> &RigState {
        &self.state
    }

    /// Pomocnicza metoda testowa do sprawdzania odczytu częstotliwości z fragmentacją.
    pub async fn poll_frequency_for_test(&mut self) -> Result<(), RigError> {
        self.poll_frequency().await
    }

    /// Rozszerzone możliwości techniczne danego modelu Icom.
    pub fn native_capabilities(&self) -> NativeRigCapabilities {
        self.profile.extended_capabilities
    }

    /// Pobiera zakolejkowane asynchroniczne zdarzenia transceive.
    pub fn drain_events(&mut self) -> Vec<NativeRigEvent> {
        std::mem::take(&mut self.pending_events)
    }

    /// Bezpieczny odczyt parametrów bez zmiany stanu i bez PTT (Probe).
    pub async fn probe_internal(&mut self) -> Result<RigState, RigError> {
        let was_connected = self.transport.is_some();
        if !was_connected {
            self.connect().await?;
        }

        // Probe pobiera wyłącznie częstotliwość i tryb (read-only)
        let freq_frame = self
            .send_query_and_await_reply(
                command::READ_FREQUENCY,
                None,
                &[],
                Duration::from_millis(600),
            )
            .await?;
        if freq_frame.command == command::READ_FREQUENCY {
            self.state.frequency_hz = self.decode_frequency(&freq_frame.data)?;
        }

        let mode_frame = self
            .send_query_and_await_reply(command::READ_MODE, None, &[], Duration::from_millis(600))
            .await?;
        if mode_frame.command == command::READ_MODE && !mode_frame.data.is_empty() {
            self.state.mode = IcomCiVCodec::code_to_mode(mode_frame.data[0]).to_string();
        }

        self.state.connected = true;
        self.state.ptt = false;
        let probed_state = self.state.clone();

        if !was_connected {
            self.disconnect().await;
        }

        Ok(probed_state)
    }

    /// Pomocnicza metoda inherentna delegująca do probe_internal.
    pub async fn probe(&mut self) -> Result<RigState, RigError> {
        self.probe_internal().await
    }

    /// Wykonuje rozszerzone polecenie natywne.
    pub async fn execute_native(&mut self, cmd: &NativeRigCommand) -> Result<(), RigError> {
        match cmd {
            NativeRigCommand::Common(c) => self.execute(c).await,
            NativeRigCommand::EmergencyRx => self.execute(&RigCommand::SetPtt(false)).await,
            NativeRigCommand::PollMeters => {
                if self.profile.capabilities.s_meter {
                    let _ = self.poll_smeter().await;
                }
                if self.profile.capabilities.power {
                    let _ = self.poll_rf_power().await;
                }
                Ok(())
            }
        }
    }

    // --- Prywatne metody obsługi protokołu CI-V ---

    /// Wpisuje polecenie do rachunku odpowiedzi i wysyła je. Bezpieczne do przerwania.
    async fn write_frame(&mut self, frame: &IcomCiVFrame, is_read: bool) -> Result<(), RigError> {
        let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
        if transport.discard_unstarted() {
            self.replies.forget_unwritten();
        }
        self.replies.begin(frame.clone(), is_read);
        self.write_begun(frame).await
    }

    async fn write_begun(&mut self, frame: &IcomCiVFrame) -> Result<(), RigError> {
        let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
        transport
            .write_all(&frame.encode())
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::IcomCiV, &self.config.port_name))?;
        self.replies.written();
        Ok(())
    }

    /// Wyjmuje z bufora następną ramkę.
    fn next_frame(&mut self) -> Result<Option<IcomCiVFrame>, IcomCodecError> {
        let Some(transport) = self.transport.as_mut() else {
            return Ok(None);
        };
        let mut rest = transport.buffer().to_vec();
        let frame = self.codec.extract_frame(&mut rest);
        let consumed = transport.buffer().len() - rest.len();
        transport.consume(consumed);
        frame
    }

    /// Wysyła polecenie i czeka na **jego** odpowiedź ([`CivReplies`]): dane na odczyt, `FB`
    /// albo `FA` na zapis. Pomija echo, ramki innych urządzeń i odpowiedzi na wcześniejsze
    /// polecenia, a po drodze zbiera ramki rozsyłane przez radio.
    async fn send_query_and_await_reply(
        &mut self,
        cmd: u8,
        sub: Option<u8>,
        data: &[u8],
        timeout: Duration,
    ) -> Result<IcomCiVFrame, RigError> {
        // Odczyt (np. `14 0A` bez danych) czeka na ramkę z danymi, a nie na samo ACK.
        let is_read = match cmd {
            command::READ_FREQUENCY | command::READ_MODE | command::READ_METER => true,
            command::READ_PTT
            | command::LEVEL_SET
            | command::SPLIT_SELECT
            | command::SPLIT_FREQ
            | command::VFO_MODE
            | command::DATA_MODE => data.is_empty(),
            _ => false,
        };
        let is_ptt_on = cmd == command::SET_PTT && data.first().is_some_and(|value| *value != 0);
        let sent = IcomCiVFrame::new(
            self.radio_address,
            self.controller_address,
            cmd,
            sub,
            data.to_vec(),
        );
        self.write_frame(&sent, is_read).await?;

        let deadline = tokio::time::Instant::now() + timeout;
        let mut attempts = 1;
        // Kiedy przestać czekać na własną odpowiedź po pominięciu cudzej.
        let mut settle_at: Option<tokio::time::Instant> = None;

        loop {
            match self.next_frame() {
                Ok(Some(frame)) => {
                    if frame.is_echo_of(self.controller_address, self.radio_address) {
                        self.replies.echo(&frame);
                        continue;
                    }
                    if frame.is_broadcast() {
                        if frame.from == self.radio_address {
                            self.process_broadcast_frame(&frame);
                        }
                        continue;
                    }
                    if !frame.is_response_to(self.controller_address, self.radio_address) {
                        continue;
                    }
                    if self.replies.claim(&frame) == Owner::Current {
                        if frame.is_nak() {
                            return Err(RigError::Rejected {
                                code: i32::from(CI_V_NAK),
                            });
                        }
                        return Ok(frame);
                    }
                    settle_at = Some(tokio::time::Instant::now() + SETTLE_AFTER_FOREIGN_REPLY);
                }
                Ok(None) => {
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        self.replies.timed_out();
                        return Err(RigError::Timeout {
                            endpoint: self.config.port_name.clone(),
                            operation: "CI-V query reply",
                        });
                    }
                    if settle_at.is_some_and(|at| at <= now) {
                        settle_at = None;
                        if is_read {
                            self.replies.repeat_read();
                            self.write_begun(&sent).await?;
                        } else {
                            // Nie wiadomo, czy pominięta odpowiedź nie była nasza.
                            return self.confirm_by_reading(&sent, deadline).await;
                        }
                    }
                    let until = settle_at.map_or(deadline, |at| at.min(deadline));
                    let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
                    // Upływ czasu rozstrzyga następna iteracja.
                    if let Ok(Err(e)) = tokio::time::timeout_at(until, transport.read_chunk()).await
                    {
                        self.replies.timed_out();
                        return Err(e.to_rig_error(CatBackendKind::IcomCiV, &self.config.port_name));
                    }
                }
                // Kolizja: odbiorca porzucił ramkę w toku, więc nadawca wysyła ją jeszcze raz.
                Err(IcomCodecError::Collision) if !is_ptt_on && attempts < COLLISION_ATTEMPTS => {
                    attempts += 1;
                    // Zapis zostaje w rachunku: który z dwóch przyjęto, rozstrzyga odczyt.
                    if is_read {
                        self.replies.collided();
                    }
                    self.write_frame(&sent, is_read).await?;
                }
                Err(e) => {
                    return Err(RigError::Protocol {
                        detail: e.to_string(),
                    });
                }
            }
        }
    }

    /// Rozstrzyga zapis, którego potwierdzenia nie da się przypisać: odczytuje wartość z radia.
    /// Odpowiedź z danymi rozlicza też wszystkie wcześniejsze polecenia. Zapis bez pasującego
    /// odczytu kończy się błędem, więc stan nie dostaje wartości, której radio nie potwierdziło.
    async fn confirm_by_reading(
        &mut self,
        sent: &IcomCiVFrame,
        deadline: tokio::time::Instant,
    ) -> Result<IcomCiVFrame, RigError> {
        let (cmd, sub, comparable) = match sent.command {
            command::SET_FREQUENCY => (command::READ_FREQUENCY, None, true),
            command::SET_MODE => (command::READ_MODE, None, true),
            command::SET_PTT | command::LEVEL_SET => (sent.command, sent.subcommand, true),
            _ => (command::READ_FREQUENCY, None, false),
        };
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let reply = Box::pin(self.send_query_and_await_reply(
            cmd,
            sub,
            &[],
            left.max(Duration::from_millis(200)),
        ))
        .await?;
        if comparable && reply.data.starts_with(&sent.data) {
            return Ok(IcomCiVFrame::ack(
                self.controller_address,
                self.radio_address,
            ));
        }
        Err(RigError::Timeout {
            endpoint: self.config.port_name.clone(),
            operation: "CI-V acknowledgement",
        })
    }

    /// Częstotliwość z odpowiedzi radia. Ucięta ramka dałaby inną, poprawnie wyglądającą
    /// wartość, więc liczy się tylko pełna długość dla tego modelu.
    fn decode_frequency(&self, data: &[u8]) -> Result<u64, RigError> {
        let expected = self.profile.frequency_bytes;
        let hz = IcomCiVCodec::decode_frequency_bcd(data).map_err(|e| RigError::Protocol {
            detail: format!("invalid frequency BCD: {e}"),
        })?;
        // Model z 10 GHz podaje niższe pasma w pięciu bajtach, a szósty dodaje dopiero tam.
        let lower_band = expected == 6 && data.len() == 5 && below_10_ghz_band(hz);
        if data.len() == expected || lower_band {
            return Ok(hz);
        }
        Err(RigError::Protocol {
            detail: format!(
                "invalid frequency frame: {} bytes instead of {expected}",
                data.len()
            ),
        })
    }

    /// Ramka z 10 GHz bez najstarszego bajtu wygląda jak częstotliwość 144 albo 430 MHz. Jest to
    /// możliwe, dopóki nie wiadomo, że radio było na niższym paśmie.
    fn may_be_cut_from_10_ghz(&self, data: &[u8], hz: u64) -> bool {
        let before = self.state.frequency_hz;
        data.len() < self.profile.frequency_bytes
            && hz < 500_000_000
            && (before == 0 || before >= 10_000_000_000)
    }

    /// Przetwarza asynchroniczny broadcast transceive.
    fn process_broadcast_frame(&mut self, frame: &IcomCiVFrame) {
        if matches!(
            frame.command,
            command::TRANSCEIVE_FREQUENCY | command::READ_FREQUENCY | command::SET_FREQUENCY
        ) {
            // Niepewną ramkę wyjaśni następny odczyt.
            if let Ok(hz) = self.decode_frequency(&frame.data)
                && !self.may_be_cut_from_10_ghz(&frame.data, hz)
            {
                self.state.frequency_hz = hz;
                self.pending_events
                    .push(NativeRigEvent::TransceiveFrequencyChanged {
                        vfo: self.state.vfo.clone(),
                        frequency_hz: hz,
                    });
            }
        } else if matches!(
            frame.command,
            command::TRANSCEIVE_MODE | command::READ_MODE | command::SET_MODE
        ) && !frame.data.is_empty()
        {
            let mode_str = IcomCiVCodec::code_to_mode(frame.data[0]).to_string();
            let filter = frame.data.get(1).copied();
            self.state.mode.clone_from(&mode_str);
            self.pending_events
                .push(NativeRigEvent::TransceiveModeChanged {
                    mode: mode_str,
                    filter,
                });
        }
        self.pending_events
            .push(NativeRigEvent::RawFrameReceived(frame.encode()));
    }

    async fn poll_frequency(&mut self) -> Result<(), RigError> {
        let (data, hz) = self.read_frequency().await?;
        if self.may_be_cut_from_10_ghz(&data, hz) && self.read_frequency().await?.1 != hz {
            return Err(RigError::Protocol {
                detail: "the radio gave two different frequencies in a row".to_string(),
            });
        }
        self.state.frequency_hz = hz;
        Ok(())
    }

    async fn read_frequency(&mut self) -> Result<(Vec<u8>, u64), RigError> {
        let frame = self
            .send_query_and_await_reply(
                command::READ_FREQUENCY,
                None,
                &[],
                self.config.read_timeout,
            )
            .await?;
        if frame.command != command::READ_FREQUENCY {
            return Err(RigError::Protocol {
                detail: format!(
                    "expected frequency frame (cmd 0x03), got 0x{:02X}",
                    frame.command
                ),
            });
        }
        let hz = self.decode_frequency(&frame.data)?;
        Ok((frame.data, hz))
    }

    async fn poll_mode(&mut self) -> Result<(), RigError> {
        let frame = self
            .send_query_and_await_reply(command::READ_MODE, None, &[], self.config.read_timeout)
            .await?;
        if frame.command != command::READ_MODE || frame.data.is_empty() {
            return Err(RigError::Protocol {
                detail: format!(
                    "expected mode frame (cmd 0x04), got 0x{:02X}",
                    frame.command
                ),
            });
        }
        self.state.mode = IcomCiVCodec::code_to_mode(frame.data[0]).to_string();
        Ok(())
    }

    async fn poll_smeter(&mut self) -> Result<(), RigError> {
        let frame = self
            .send_query_and_await_reply(
                command::READ_METER,
                Some(subcommand::METER_SMETER),
                &[],
                self.config.read_timeout,
            )
            .await?;
        if frame.command == command::READ_METER {
            let (dbm, unit) = IcomCiVCodec::decode_smeter(&frame.data);
            self.state.s_meter_dbm = dbm;
            self.state.s_meter_unit = unit;
        }
        Ok(())
    }

    /// Split (`0F`) i częstotliwość drugiego VFO (`25 01`). Starsze modele ich nie podają: po
    /// kilku kolejnych odmowach program więcej nie pyta. Radio, które już raz odpowiedziało, jest
    /// pytane dalej, a jego split jest wtedy nieznany.
    async fn poll_split(&mut self) -> Result<(), RigError> {
        if !self.profile.capabilities.split || self.split_reading.given_up() {
            return Ok(());
        }
        let Some(split) = self.read_optional(command::SPLIT_SELECT, None).await? else {
            self.split_reading.misses = self.split_reading.misses.saturating_add(1);
            if self.split_reading.answered && self.split_reading.misses >= SPLIT_READ_TRIES {
                self.state.split_enabled = false;
                self.state.tx_vfo.clear();
                self.state.tx_frequency_hz = None;
            }
            return Ok(());
        };
        self.split_reading = SplitReading {
            answered: true,
            misses: 0,
        };
        // `1x` to przesunięcie dupleksowe przemiennika, a nie praca na dwóch VFO.
        self.state
            .note_split(split.data.first().is_some_and(|value| *value == 1));
        self.state.tx_frequency_hz = None;
        if self.state.split_enabled
            && let Some(frame) = self
                .read_optional(command::SPLIT_FREQ, Some(subcommand::SPLIT_FREQ_SUB))
                .await?
        {
            let hz = self.decode_frequency(&frame.data).ok();
            self.state.tx_frequency_hz =
                hz.filter(|hz| !self.may_be_cut_from_10_ghz(&frame.data, *hz));
        }
        Ok(())
    }

    /// Odczyt, którego radio może nie znać: odmowa i brak odpowiedzi to `None`.
    async fn read_optional(
        &mut self,
        cmd: u8,
        sub: Option<u8>,
    ) -> Result<Option<IcomCiVFrame>, RigError> {
        let wait = self.config.read_timeout.min(OPTIONAL_READ_TIMEOUT);
        match self.send_query_and_await_reply(cmd, sub, &[], wait).await {
            Ok(frame) if frame.command == cmd => Ok(Some(frame)),
            Ok(_) | Err(RigError::Rejected { .. } | RigError::Timeout { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn switch_split(&mut self, enabled: bool) -> Result<(), RigError> {
        self.write_and_expect_ack(command::SPLIT_SELECT, None, &[u8::from(enabled)])
            .await?;
        self.state.note_split(enabled);
        if !enabled {
            self.state.tx_frequency_hz = None;
        }
        Ok(())
    }

    async fn write_and_expect_ack(
        &mut self,
        cmd: u8,
        sub: Option<u8>,
        data: &[u8],
    ) -> Result<(), RigError> {
        let reply = self
            .send_query_and_await_reply(cmd, sub, data, self.config.write_timeout)
            .await?;
        if reply.is_ack() {
            return Ok(());
        }
        Err(RigError::Protocol {
            detail: format!("the radio did not confirm command 0x{cmd:02X}"),
        })
    }

    /// Przed włączeniem splitu drugie VFO dostaje emisję, tryb DATA i filtr pierwszego
    /// (`v1.6.0` 7A). Model bez `26` zamienia VFO miejscami, ustawia emisję i zamienia z powrotem.
    async fn set_split(&mut self, enabled: bool) -> Result<(), RigError> {
        if !enabled || self.state.split_enabled {
            return self.switch_split(enabled).await;
        }
        self.copy_mode_to_transmit_vfo().await?;
        self.switch_split(true).await
    }

    async fn copy_mode_to_transmit_vfo(&mut self) -> Result<(), RigError> {
        if let Some(frame) = self.read_optional(command::VFO_MODE, Some(0x00)).await?
            && frame.data.len() >= 3
        {
            let data = frame.data.clone();
            self.write_and_expect_ack(command::VFO_MODE, Some(0x01), &data)
                .await?;
            // Potwierdza dopiero odczyt drugiego VFO.
            let read = self.read_optional(command::VFO_MODE, Some(0x01)).await?;
            if read.is_some_and(|read| read.data == data) {
                return Ok(());
            }
            return Err(RigError::Protocol {
                detail: "the radio did not set the mode of the second VFO".to_string(),
            });
        }
        let mode = self
            .send_query_and_await_reply(command::READ_MODE, None, &[], self.config.read_timeout)
            .await?;
        let data_mode = if IcomCiVCodec::supports_data_mode(self.profile.model_id) {
            self.read_optional(command::DATA_MODE, Some(subcommand::DATA_MODE_SUB))
                .await?
        } else {
            None
        };
        self.switch_split(false).await?;
        self.write_and_expect_ack(command::VFO_SELECT, None, &[VFO_EXCHANGE])
            .await?;
        let mut set = self
            .write_and_expect_ack(command::SET_MODE, None, &mode.data)
            .await;
        if let (Ok(()), Some(frame)) = (&set, &data_mode) {
            set = self
                .write_and_expect_ack(
                    command::DATA_MODE,
                    Some(subcommand::DATA_MODE_SUB),
                    &frame.data,
                )
                .await;
        }
        self.write_and_expect_ack(command::VFO_SELECT, None, &[VFO_EXCHANGE])
            .await?;
        set
    }

    async fn poll_rf_power(&mut self) -> Result<(), RigError> {
        let max_w = self.profile.max_power_watts_at(self.state.frequency_hz);
        if max_w <= 0.0 {
            return Ok(());
        }
        let frame = self
            .send_query_and_await_reply(
                command::LEVEL_SET,
                Some(subcommand::LEVEL_RF_POWER),
                &[],
                self.config.read_timeout,
            )
            .await?;
        if frame.command == command::LEVEL_SET {
            let watts = IcomCiVCodec::decode_power_watts(&frame.data, max_w);
            self.state.rf_power_watts = watts;
        }
        Ok(())
    }

    async fn poll_ptt(&mut self) -> Result<(), RigError> {
        let frame = self
            .send_query_and_await_reply(
                command::READ_PTT,
                Some(subcommand::PTT_CTRL),
                &[],
                self.config.read_timeout,
            )
            .await?;
        if frame.command == command::READ_PTT && !frame.data.is_empty() {
            self.state.ptt = frame.data[0] != 0;
            if !self.state.ptt {
                self.ptt_commanded = false;
            }
            self.ptt_read_in_poll = true;
        }
        Ok(())
    }

    /// Jedna ograniczona czasowo próba powrotu do RX po niepotwierdzonym TX. Nie zmienia
    /// `state.ptt` (`10B.1g`, `F-HIGH-05`): wysłanie ramki nie potwierdza stanu RX.
    async fn send_emergency_ptt_off(&mut self) {
        let frame = IcomCiVFrame::new(
            self.radio_address,
            self.controller_address,
            command::SET_PTT,
            Some(subcommand::PTT_CTRL),
            vec![0x00],
        );
        let _ =
            tokio::time::timeout(Duration::from_millis(300), self.write_frame(&frame, false)).await;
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
        self.state.connected = false;
    }
}

impl RigBackend for IcomCiVBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        let tap = tap.with_encoding(FrameEncoding::Binary);
        if let Some(transport) = self.transport.as_mut() {
            transport.set_frame_tap(Some(tap.clone()));
        }
        self.frame_tap = Some(tap);
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::IcomCiV
    }

    fn capabilities(&self) -> RigCapabilities {
        self.profile.capabilities
    }

    fn max_power_watts(&self) -> Option<f32> {
        let max = self.profile.max_power_watts_at(self.state.frequency_hz);
        (max > 0.0).then_some(max)
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            if self.transport.is_some() && self.state.connected {
                return Ok(());
            }
            self.drop_link().await;

            if let Some(mock) = self.mock_stream.take() {
                self.transport = Some(
                    (AsyncFramedTransport::from_stream(
                        mock,
                        self.config.max_buffer_size,
                        self.config.read_timeout,
                        self.config.write_timeout,
                    ))
                    .with_frame_tap(self.frame_tap.clone()),
                );
            } else {
                let stream = open_serial_stream(&self.config)
                    .map_err(|e| e.to_rig_error(CatBackendKind::IcomCiV, &self.config.port_name))?;

                let boxed_transport = AsyncFramedTransport::from_stream(
                    Box::new(stream) as Box<dyn AsyncReaderWriter>,
                    self.config.max_buffer_size,
                    self.config.read_timeout,
                    self.config.write_timeout,
                );
                self.transport = Some((boxed_transport).with_frame_tap(self.frame_tap.clone()));
            }

            self.state.forget_readings();
            self.split_reading = SplitReading::default();
            self.state.connected = true;
            self.replies = CivReplies::default();
            // PTT Safety: connect NIGDY nie załącza PTT
            self.state.ptt = false;
            tokio::task::yield_now().await;
            Ok(())
        })
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            self.ptt_read_in_poll = false;
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            if self.profile.capabilities.frequency {
                self.poll_frequency().await?;
            }

            if self.profile.capabilities.mode {
                self.poll_mode().await?;
            }
            self.poll_split().await?;

            if self.profile.capabilities.s_meter {
                let _ = self.poll_smeter().await;
            }

            if self.profile.capabilities.power {
                let _ = self.poll_rf_power().await;
            }

            // Brak odpowiedzi nie kończy sesji, ale stan PTT nie jest wtedy świeży.
            if self.profile.capabilities.ptt {
                let _ = self.poll_ptt().await;
            }

            Ok(self.state.clone())
        })
    }

    /// Samo PTT (`1C 00`).
    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            self.ptt_read_in_poll = false;
            self.poll_ptt().await?;
            Ok(self.state.clone())
        })
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            if !self.profile.capabilities.supports(command) {
                return Err(RigError::Unsupported {
                    backend: CatBackendKind::IcomCiV,
                    command: match command {
                        RigCommand::SetFrequency(_) => "SetFrequency",
                        RigCommand::ShowSpot(_) => "ShowSpot",
                        RigCommand::ClearSpots => "ClearSpots",
                        RigCommand::SetSplitFrequency(_) => "SetSplitFrequency",
                        RigCommand::SetMode { .. } => "SetMode",
                        RigCommand::SetPassband(_) => "SetPassband",
                        RigCommand::SetSplit { .. } => "SetSplit",
                        RigCommand::SetPtt(_) => "SetPtt",
                        RigCommand::SetVfo(_) => "SetVfo",
                        RigCommand::SwapVfo => "SwapVfo",
                        RigCommand::SetRit(_) => "SetRit",
                        RigCommand::SetXit(_) => "SetXit",
                        RigCommand::SetPower(_) => "SetPower",
                        RigCommand::SendCw(_) => "SendCw",
                        RigCommand::StopCw => "StopCw",
                        RigCommand::SetCwSpeed(_) => "SetCwSpeed",
                    },
                });
            }

            match command {
                RigCommand::ShowSpot(_) | RigCommand::ClearSpots => {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::IcomCiV,
                        command: "ShowSpot",
                    });
                }
                RigCommand::SendCw(_) | RigCommand::StopCw | RigCommand::SetCwSpeed(_) => {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::IcomCiV,
                        command: "SendCw",
                    });
                }
                RigCommand::SetFrequency(hz) => {
                    let bcd = IcomCiVCodec::encode_frequency_bcd(*hz, self.profile.frequency_bytes)
                        .map_err(|e| RigError::Protocol {
                            detail: e.to_string(),
                        })?;
                    let reply = self
                        .send_query_and_await_reply(
                            command::SET_FREQUENCY,
                            None,
                            &bcd,
                            self.config.write_timeout,
                        )
                        .await?;
                    if reply.is_ack() {
                        self.state.frequency_hz = *hz;
                    }
                }
                RigCommand::SetSplitFrequency(hz) => {
                    let bcd = IcomCiVCodec::encode_frequency_bcd(*hz, self.profile.frequency_bytes)
                        .map_err(|e| RigError::Protocol {
                            detail: e.to_string(),
                        })?;
                    // Icom CI-V komenda 0x25 0x01: ustawienie częstotliwości Split (TX)
                    let reply = self
                        .send_query_and_await_reply(
                            command::SPLIT_FREQ,
                            Some(subcommand::SPLIT_FREQ_SUB),
                            &bcd,
                            self.config.write_timeout,
                        )
                        .await?;
                    if reply.is_ack() && self.state.split_enabled {
                        self.state.tx_frequency_hz = Some(*hz);
                    }
                }
                RigCommand::SetMode { mode, .. } => {
                    let Some((code, filter)) =
                        IcomCiVCodec::mode_to_code_for_model(self.profile.model_id, mode)
                    else {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::IcomCiV,
                            command: "SetMode",
                        });
                    };
                    // W splicie VFO nadawcze dostaje tę samą emisję, zanim radio znów może na nim
                    // nadawać.
                    let split = self.state.split_enabled;
                    if split {
                        self.switch_split(false).await?;
                    }
                    let mut data = vec![code];
                    if let Some(f) = filter {
                        data.push(f);
                    }
                    let reply = self
                        .send_query_and_await_reply(
                            command::SET_MODE,
                            None,
                            &data,
                            self.config.write_timeout,
                        )
                        .await?;
                    if !reply.is_ack() {
                        return Err(RigError::Protocol {
                            detail: "failed to set mode".to_string(),
                        });
                    }
                    // Na razie radio przyjęło tylko emisję podstawową; tryb DATA osobno niżej.
                    self.state.mode = IcomCiVCodec::code_to_mode(code).to_string();
                    // M-41: tryb DATA przez 1A 06 (dwa bajty: tryb, filtr).
                    // ON wyłącznie dla emisji cyfrowych; zwykła fonia dostaje OFF.
                    let mode_upper = mode.to_ascii_uppercase();
                    let data_on = is_data_mode(&mode_upper);
                    let data_off = matches!(mode_upper.as_str(), "USB" | "LSB" | "AM" | "FM");
                    let payload: Option<[u8; 2]> = if data_on {
                        Some([1, 1])
                    } else if data_off {
                        Some([0, 0])
                    } else {
                        None
                    };
                    // Natywne kody PSK (0x12/0x13) same wybierają emisję cyfrową; `1A 06`
                    // dotyczy wyłącznie emisji fonicznych z trybem DATA.
                    let native_psk = matches!(code, 0x12 | 0x13);
                    if let Some(data) = payload
                        && !native_psk
                        && IcomCiVCodec::supports_data_mode(self.profile.model_id)
                    {
                        let accepted = self
                            .send_query_and_await_reply(
                                command::DATA_MODE,
                                Some(subcommand::DATA_MODE_SUB),
                                &data,
                                self.config.write_timeout,
                            )
                            .await;
                        if data_on && let Err(error) = accepted {
                            log::warn!("Icom CI-V: radio nie przyjęło trybu DATA: {error}");
                        } else {
                            self.state.mode.clone_from(mode);
                        }
                    } else {
                        self.state.mode.clone_from(mode);
                    }
                    if split {
                        self.set_split(true).await?;
                    }
                }
                RigCommand::SetPassband(hz) => {
                    // CI-V zna numer filtru, a nie szerokość: tę operator ustawia w radiu
                    // osobno dla FIL1, FIL2 i FIL3.
                    let filter = match hz {
                        2700.. => 1,
                        1200..2700 => 2,
                        _ => 3,
                    };
                    let mode = self.state.mode.to_ascii_uppercase();
                    let model = self.profile.model_id;
                    let code = IcomCiVCodec::mode_to_code_for_model(model, &mode);
                    let Some((code, Some(_))) = code.filter(|_| !mode.is_empty()) else {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::IcomCiV,
                            command: "SetPassband",
                        });
                    };
                    let data = is_data_mode(&mode)
                        && !matches!(code, 0x12 | 0x13)
                        && IcomCiVCodec::supports_data_mode(model);
                    let (cmd, sub, bytes) = if data {
                        let sub = Some(subcommand::DATA_MODE_SUB);
                        (command::DATA_MODE, sub, [1, filter])
                    } else {
                        (command::SET_MODE, None, [code, filter])
                    };
                    let limit = self.config.write_timeout;
                    let reply = self.send_query_and_await_reply(cmd, sub, &bytes, limit);
                    if !reply.await?.is_ack() {
                        return Err(RigError::Protocol {
                            detail: "failed to set filter".to_string(),
                        });
                    }
                }
                RigCommand::SetSplit { enabled, .. } => self.set_split(*enabled).await?,
                RigCommand::SetPtt(ptt) => {
                    // D15: modele bez potwierdzonej obsługi PTT (np. IC-706MKIIG)
                    // nie mogą wysłać ani jednego bajtu na magistralę.
                    if !self.profile.capabilities.ptt {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::IcomCiV,
                            command: "SetPtt",
                        });
                    }
                    let arg = u8::from(*ptt);
                    if *ptt {
                        // Radio może przyjąć komendę TX nawet bez odpowiedzi.
                        self.ptt_commanded = true;
                    }
                    // Rygor PTT: brak automatycznego ponawiania w razie błędu
                    let reply = self
                        .send_query_and_await_reply(
                            command::SET_PTT,
                            Some(subcommand::PTT_CTRL),
                            &[arg],
                            self.config.write_timeout,
                        )
                        .await;
                    let reply = match reply {
                        Ok(reply) => reply,
                        Err(error) => {
                            if *ptt {
                                // Radio mogło już przyjąć komendę TX; jedna ograniczona próba RX.
                                self.send_emergency_ptt_off().await;
                            }
                            return Err(error);
                        }
                    };
                    // `FB` na OFF znaczy tylko „przyjęte”: RX (i koniec obowiązku OFF przy
                    // rozłączeniu) potwierdza dopiero odczyt `1C 00`.
                    if *ptt && reply.is_ack() {
                        self.state.ptt = true;
                    }
                }
                RigCommand::SetVfo(vfo) => {
                    // H-20: IC-7610/IC-7760 rozróżniają MAIN (D0) i SUB (D1).
                    let main_sub = matches!(self.profile.model_id, "IC-7610" | "IC-7760");
                    let vfo_b = vfo_choice(vfo).ok_or(RigError::Unsupported {
                        backend: CatBackendKind::IcomCiV,
                        command: "SetVfo",
                    })?;
                    let code = if main_sub { 0xD0 } else { 0x00 } | u8::from(vfo_b);
                    let reply = self
                        .send_query_and_await_reply(
                            command::VFO_SELECT,
                            None,
                            &[code],
                            self.config.write_timeout,
                        )
                        .await?;
                    if reply.is_ack() {
                        self.state.note_vfo(vfo_b);
                        self.poll_frequency().await?;
                        self.poll_mode().await?;
                    }
                }
                RigCommand::SwapVfo => {
                    return Err(RigError::Unsupported {
                        backend: CatBackendKind::IcomCiV,
                        command: "SwapVfo",
                    });
                }
                RigCommand::SetRit(hz) => {
                    let (on_off, offset_opt) = if *hz == 0 {
                        (0x00u8, None)
                    } else {
                        let offset_bcd = IcomCiVCodec::encode_rit_offset(*hz).map_err(|e| {
                            RigError::Protocol {
                                detail: format!("invalid RIT offset: {e}"),
                            }
                        })?;
                        (0x01u8, Some(offset_bcd))
                    };

                    // 1. Włącz / wyłącz RIT (0x21 sub 0x01)
                    let reply = self
                        .send_query_and_await_reply(
                            command::RIT_XIT,
                            Some(subcommand::RIT_ON_OFF),
                            &[on_off],
                            self.config.write_timeout,
                        )
                        .await?;
                    if !reply.is_ack() {
                        return Err(RigError::Protocol {
                            detail: "failed to set RIT state".to_string(),
                        });
                    }

                    // 2. Jeśli RIT jest włączany, wyślij offset (0x21 sub 0x00)
                    if let Some(offset) = offset_opt {
                        let reply = self
                            .send_query_and_await_reply(
                                command::RIT_XIT,
                                Some(subcommand::RIT_FREQ),
                                &offset,
                                self.config.write_timeout,
                            )
                            .await?;
                        if !reply.is_ack() {
                            return Err(RigError::Protocol {
                                detail: "failed to set RIT offset".to_string(),
                            });
                        }
                    }

                    self.state.rit_hz = *hz;
                }
                RigCommand::SetXit(hz) => {
                    let (on_off, offset_opt) = if *hz == 0 {
                        (0x00u8, None)
                    } else {
                        let offset_bcd = IcomCiVCodec::encode_rit_offset(*hz).map_err(|e| {
                            RigError::Protocol {
                                detail: format!("invalid XIT offset: {e}"),
                            }
                        })?;
                        (0x01u8, Some(offset_bcd))
                    };

                    // 1. Włącz / wyłącz XIT (0x21 sub 0x02)
                    let reply = self
                        .send_query_and_await_reply(
                            command::RIT_XIT,
                            Some(subcommand::XIT_ON_OFF),
                            &[on_off],
                            self.config.write_timeout,
                        )
                        .await?;
                    if !reply.is_ack() {
                        return Err(RigError::Protocol {
                            detail: "failed to set XIT state".to_string(),
                        });
                    }

                    // 2. Jeśli XIT jest włączany, wyślij offset (0x21 sub 0x00)
                    if let Some(offset) = offset_opt {
                        let reply = self
                            .send_query_and_await_reply(
                                command::RIT_XIT,
                                Some(subcommand::RIT_FREQ),
                                &offset,
                                self.config.write_timeout,
                            )
                            .await?;
                        if !reply.is_ack() {
                            return Err(RigError::Protocol {
                                detail: "failed to set XIT offset".to_string(),
                            });
                        }
                    }

                    self.state.xit_hz = *hz;
                }
                RigCommand::SetPower(watts) => {
                    if !self.profile.capabilities.power {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::IcomCiV,
                            command: "SetPower",
                        });
                    }
                    let max_w = self
                        .profile
                        .max_power_watts_at(self.state.frequency_hz)
                        .max(1.0);
                    let raw_val = ((watts / max_w).clamp(0.0, 1.0) * 255.0).round() as u16;
                    let data = IcomCiVCodec::encode_level_bcd_be(raw_val).map_err(|e| {
                        RigError::Protocol {
                            detail: e.to_string(),
                        }
                    })?;
                    let reply = self
                        .send_query_and_await_reply(
                            command::LEVEL_SET,
                            Some(subcommand::LEVEL_RF_POWER),
                            &data,
                            self.config.write_timeout,
                        )
                        .await?;
                    if reply.is_ack() {
                        self.state.rf_power_watts = *watts;
                    }
                }
            }

            Ok(())
        })
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(mut transport) = self.transport.take() {
                // PTT Safety: pojedyncza próba RX także wtedy, gdy TX wysłano bez ACK.
                if self.state.ptt || self.ptt_commanded {
                    let rx_frame = IcomCiVFrame::new(
                        self.radio_address,
                        self.controller_address,
                        command::SET_PTT,
                        Some(subcommand::PTT_CTRL),
                        vec![0x00],
                    );
                    let _ = transport.write_command(&rx_frame.encode()).await;
                    self.state.ptt = false;
                    self.ptt_commanded = false;
                }
                transport.close().await;
            }
            self.state.connected = false;
        })
    }

    fn ptt_reading_fresh(&self) -> bool {
        self.ptt_read_in_poll
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            let was_connected = self.transport.is_some();
            let state = self.probe_internal().await?;
            if !was_connected {
                self.disconnect().await;
            }
            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("Icom CI-V (0x{:02X})", self.radio_address)),
                model: Some(self.profile.name.to_string()),
                firmware: None,
                capabilities: self.capabilities(),
                state: Some(state),
                safe_diagnostic: format!(
                    "Połączenie z Icom CI-V ({}) powiodło się",
                    self.profile.name
                ),
            })
        })
    }

    fn execute_native<'a>(
        &'a mut self,
        command: &'a crate::cat::native::NativeRigCommand,
    ) -> crate::cat::backend::BoxFuture<'a, Result<(), RigError>> {
        Box::pin(self.execute_native(command))
    }

    fn drain_native_events(&mut self) -> Vec<crate::cat::native::NativeRigEvent> {
        self.drain_events()
    }
}

/// Emisja, dla której radio Icom ma włączony tryb DATA.
fn is_data_mode(mode_upper: &str) -> bool {
    matches!(
        mode_upper,
        "DATA"
            | "DATA-U"
            | "DATA-L"
            | "USB-D"
            | "LSB-D"
            | "PKTUSB"
            | "PKTLSB"
            | "FT8"
            | "FT4"
            | "JS8"
            | "PSK"
            | "PSK31"
            | "JT65"
            | "JT9"
            | "Q65"
            | "FST4"
            | "MFSK"
            | "DIGU"
            | "DIGL"
    )
}

/// Czy częstotliwość leży w paśmie IC-905 poniżej 10 GHz, razem z krańcami.
fn below_10_ghz_band(hz: u64) -> bool {
    matches!(
        hz,
        144_000_000..=148_000_000
            | 430_000_000..=450_000_000
            | 1_240_000_000..=1_300_000_000
            | 2_300_000_000..=2_450_000_000
            | 5_650_000_000..=5_925_000_000
    )
}

/// Po tylu kolejnych pytaniach bez odpowiedzi program uznaje, że radio nie podaje splitu.
const SPLIT_READ_TRIES: u8 = 3;

/// Czy radio podaje split.
#[derive(Debug, Clone, Copy, Default)]
struct SplitReading {
    answered: bool,
    misses: u8,
}

impl SplitReading {
    fn given_up(self) -> bool {
        !self.answered && self.misses >= SPLIT_READ_TRIES
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    /// Odczytany stan PTT, na który radio ma odpowiedzieć; `None` — brak odpowiedzi.
    type PttReply = std::sync::Arc<std::sync::Mutex<Option<u8>>>;

    /// Atrapa IC-7300: odpowiada na odczyty, a na komendy PTT tylko przy `ack_ptt`.
    fn spawn_radio(mut io: tokio::io::DuplexStream, ptt: PttReply, ack_ptt: bool) {
        tokio::spawn(async move {
            let codec = IcomCiVCodec::new(CI_V_CONTROLLER, 0x94);
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 64];
            while let Ok(n @ 1..) = io.read(&mut chunk).await {
                buffer.extend_from_slice(&chunk[..n]);
                while let Ok(Some(frame)) = codec.extract_frame(&mut buffer) {
                    let data = match (frame.command, frame.subcommand) {
                        (command::READ_FREQUENCY, _) => vec![0x00, 0x40, 0x07, 0x14, 0x00],
                        (command::READ_MODE, _) => vec![0x01, 0x01],
                        (command::READ_METER, _) => vec![0x00, 0x50],
                        (command::LEVEL_SET, _) => vec![0x01, 0x28],
                        (command::READ_PTT, _) if frame.data.is_empty() => {
                            match *ptt.lock().unwrap() {
                                Some(state) => vec![state],
                                None => continue,
                            }
                        }
                        (command::SET_PTT, _) if !ack_ptt => continue,
                        _ => {
                            let ack = [0xFE, 0xFE, CI_V_CONTROLLER, 0x94, 0xFB, 0xFD];
                            io.write_all(&ack).await.unwrap();
                            continue;
                        }
                    };
                    let reply = IcomCiVFrame::new(
                        CI_V_CONTROLLER,
                        0x94,
                        frame.command,
                        frame.subcommand,
                        data,
                    );
                    io.write_all(&reply.encode()).await.unwrap();
                }
            }
        });
    }

    async fn session(ptt: &PttReply, ack_ptt: bool) -> IcomCiVBackend {
        let (client, radio) = tokio::io::duplex(1024);
        spawn_radio(radio, std::sync::Arc::clone(ptt), ack_ptt);
        let mut config = SerialConfig::new("mock", 115_200);
        config.read_timeout = Duration::from_millis(60);
        config.write_timeout = Duration::from_millis(60);
        let mut backend = IcomCiVBackend::with_stream(
            client,
            config,
            crate::cat::native::registry::ICOM_IC7300.clone(),
            None,
        );
        backend.connect().await.unwrap();
        backend
    }

    /// `10B.1g` (`F-HIGH-05`): cykl bez odpowiedzi na odczyt PTT zachowuje ostatni stan i nie
    /// jest świeżym odczytem.
    #[tokio::test]
    async fn f_high_05_a_missing_ptt_reply_is_not_a_fresh_reading() {
        let ptt = PttReply::default();
        let mut backend = session(&ptt, true).await;
        for (reply, fresh, expected) in [
            (Some(1), true, true),
            (None, false, true),
            (Some(0), true, false),
            (None, false, false),
        ] {
            *ptt.lock().unwrap() = reply;
            assert_eq!(backend.poll().await.unwrap().ptt, expected, "{reply:?}");
            assert_eq!(backend.ptt_reading_fresh(), fresh, "{reply:?}");
        }
    }

    /// `10B.1g` (`F-HIGH-05`): awaryjne PTT OFF po nieudanym PTT ON nie jest potwierdzeniem RX;
    /// stan TX zgłoszony przez radio zostaje do następnego odczytu.
    #[tokio::test]
    async fn f_high_05_emergency_release_does_not_invent_the_receive_state() {
        let ptt = PttReply::default();
        *ptt.lock().unwrap() = Some(1);
        let mut backend = session(&ptt, false).await;
        assert!(backend.poll().await.unwrap().ptt);

        assert!(backend.execute(&RigCommand::SetPtt(true)).await.is_err());
        assert!(backend.current_state().ptt);
        assert!(backend.ptt_commanded, "the disconnect still releases PTT");

        *ptt.lock().unwrap() = None;
        assert!(backend.poll().await.unwrap().ptt);
        assert!(!backend.ptt_reading_fresh());
    }
}
