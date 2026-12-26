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
    CI_V_CONTROLLER, CI_V_NAK, IcomCiVCodec, IcomCiVFrame, command, subcommand,
};
use crate::cat::native::profile::{NativeRigCapabilities, RigModelProfile};
use crate::cat::native::transport::{AsyncFramedTransport, SerialConfig, open_serial_stream};
use crate::cat::native::{NativeRigCommand, NativeRigEvent};
use crate::cat::rig::{RigCapabilities, RigCommand, RigError, RigState};

/// Pomocnicza cecha dla strumieni I/O (umożliwia testy na tokio::io::duplex).
pub trait AsyncReaderWriter: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncReaderWriter for T {}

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
    pending_events: Vec<NativeRigEvent>,
    /// Wysłano komendę TX, choć radio mogło jej nie potwierdzić.
    ptt_commanded: bool,
    /// Czy ostatni [`RigBackend::poll`] odczytał PTT z radia (`10B.1g`, `F-HIGH-05`).
    ptt_read_in_poll: bool,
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
            pending_events: Vec::new(),
            ptt_commanded: false,
            ptt_read_in_poll: false,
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
            pending_events: Vec::new(),
            ptt_commanded: false,
            ptt_read_in_poll: false,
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
        if freq_frame.command == command::READ_FREQUENCY
            && let Ok(hz) = IcomCiVCodec::decode_frequency_bcd(&freq_frame.data)
        {
            self.state.frequency_hz = hz;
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

    /// Wysyła ramkę i oczekuje na odpowiedź lub ACK, filtrując własne echo i zbierając zdarzenia transceive.
    async fn send_query_and_await_reply(
        &mut self,
        cmd: u8,
        sub: Option<u8>,
        data: &[u8],
        timeout: Duration,
    ) -> Result<IcomCiVFrame, RigError> {
        let tx_frame = IcomCiVFrame::new(
            self.radio_address,
            self.controller_address,
            cmd,
            sub,
            data.to_vec(),
        );
        let encoded_tx = tx_frame.encode();

        // Odczyt (np. `14 0A` bez danych) czeka na ramkę z danymi, a nie na samo ACK.
        let is_data_query = match cmd {
            command::READ_FREQUENCY | command::READ_MODE | command::READ_METER => true,
            command::READ_PTT | command::LEVEL_SET => data.is_empty(),
            _ => false,
        };

        {
            let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
            let key = if is_data_query {
                reading_key(cmd, sub)
            } else {
                "ACK".to_string()
            };
            transport
                .write_question(&key, &encoded_tx)
                .await
                .map_err(|e| e.to_rig_error(CatBackendKind::IcomCiV, &self.config.port_name))?;
        }

        let deadline = tokio::time::Instant::now() + timeout;

        loop {
            if let Some(transport) = self.transport.as_mut()
                && transport.replies.take_repeat()
                && is_data_query
            {
                transport
                    .write_all(&encoded_tx)
                    .await
                    .map_err(|e| e.to_rig_error(CatBackendKind::IcomCiV, &self.config.port_name))?;
            }
            // Sprawdź czy w buforze jest gotowa ramka
            let maybe_frame = {
                let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
                let mut buf = transport.buffer().to_vec();
                let res = self.codec.extract_frame(&mut buf);
                if let Ok(Some(_)) = res {
                    let consumed = transport.buffer().len() - buf.len();
                    transport.consume(consumed);
                }
                res
            };

            match maybe_frame {
                Ok(Some(frame)) => {
                    // 1. Filtracja echa (jeśli transceiver ma CI-V Echo Back włączone)
                    if frame.is_echo_of(self.controller_address, self.radio_address) {
                        // To jest nasze własne echo wysłanej komendy — ignorujemy
                        continue;
                    }

                    // 2. Obsługa odmowy NAK (0xFA) — błąd natychmiastowy
                    if frame.is_nak() {
                        return Err(RigError::Rejected {
                            code: CI_V_NAK as i32,
                        });
                    }

                    // 3. Asynchroniczne zdarzenia transceive (broadcasty na adres 0x00)
                    if frame.is_broadcast() {
                        self.process_broadcast_frame(&frame);
                        continue;
                    }

                    // 4. Odrzucenie ramek dla innych adresów lub innych urządzeń na magistrali
                    if !frame.is_response_to(self.controller_address, self.radio_address) {
                        continue;
                    }

                    // 4b. Spóźniona odpowiedź na przerwany odczyt nie dotyczy tego polecenia.
                    if !frame.is_ack()
                        && self.transport.as_mut().is_some_and(|transport| {
                            let key = reading_key(frame.command, frame.subcommand);
                            transport.replies.is_late(|prefix| prefix == key)
                        })
                    {
                        continue;
                    }

                    // 5. Dopasowanie odpowiedzi:
                    if is_data_query {
                        // W przypadku zapytania o dane (np. częstotliwość, tryb, S-meter),
                        // ACK (0xFB) nie jest danymi — ignorujemy ACK i czekamy na ramkę danych.
                        if frame.command == cmd {
                            return Ok(frame);
                        }
                    } else {
                        // W przypadku poleceń mutujących (settery), radio odpowiada ACK lub echem komendy.
                        if frame.is_ack() || frame.command == cmd {
                            return Ok(frame);
                        }
                    }
                }
                Ok(None) => {
                    // Brak kompletnej ramki — odczytaj kolejny fragment ze strumienia
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        return Err(RigError::Timeout {
                            endpoint: self.config.port_name.clone(),
                            operation: "CI-V query reply",
                        });
                    }

                    let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
                    let repeat_at = transport.replies.repeat_at();
                    let wait_for = repeat_at.map_or(remaining, |at| {
                        remaining.min(at.saturating_duration_since(tokio::time::Instant::now()))
                    });
                    match tokio::time::timeout(wait_for, transport.read_chunk()).await {
                        Ok(Ok(_)) => {}
                        Err(_) if repeat_at.is_some() => {
                            // Następna iteracja powtórzy odczyt albo skończy limitem czasu.
                        }
                        Ok(Err(e)) => {
                            return Err(
                                e.to_rig_error(CatBackendKind::IcomCiV, &self.config.port_name)
                            );
                        }
                        Err(_) => {
                            return Err(RigError::Timeout {
                                endpoint: self.config.port_name.clone(),
                                operation: "CI-V read chunk",
                            });
                        }
                    }
                }
                Err(e) => {
                    return Err(RigError::Protocol {
                        detail: e.to_string(),
                    });
                }
            }
        }
    }

    /// Przetwarza asynchroniczny broadcast transceive.
    fn process_broadcast_frame(&mut self, frame: &IcomCiVFrame) {
        if frame.command == command::READ_FREQUENCY || frame.command == command::SET_FREQUENCY {
            if let Ok(hz) = IcomCiVCodec::decode_frequency_bcd(&frame.data) {
                self.state.frequency_hz = hz;
                self.pending_events
                    .push(NativeRigEvent::TransceiveFrequencyChanged {
                        vfo: self.state.vfo.clone(),
                        frequency_hz: hz,
                    });
            }
        } else if (frame.command == command::READ_MODE || frame.command == command::SET_MODE)
            && !frame.data.is_empty()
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
        let hz =
            IcomCiVCodec::decode_frequency_bcd(&frame.data).map_err(|e| RigError::Protocol {
                detail: format!("invalid frequency BCD: {e}"),
            })?;
        self.state.frequency_hz = hz;
        Ok(())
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
        if let Some(transport) = self.transport.as_mut() {
            let _ = tokio::time::timeout(
                Duration::from_millis(300),
                transport.write_command(&frame.encode()),
            )
            .await;
        }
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
            if self.transport.is_some() {
                return Ok(());
            }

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

            self.state.connected = true;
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
                    if reply.is_ack() || reply.command == command::SET_FREQUENCY {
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
                    if reply.is_ack() || reply.command == command::SPLIT_FREQ {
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
                    if reply.is_ack() || reply.command == command::SET_MODE {
                        self.state.mode.clone_from(mode);
                    }
                    // M-41: tryb DATA przez 1A 06 (dwa bajty: tryb, filtr).
                    // ON wyłącznie dla emisji cyfrowych; zwykła fonia dostaje OFF.
                    let mode_upper = mode.to_ascii_uppercase();
                    let data_on = matches!(
                        mode_upper.as_str(),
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
                    );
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
                        let _ = self
                            .send_query_and_await_reply(
                                command::DATA_MODE,
                                Some(subcommand::DATA_MODE_SUB),
                                &data,
                                self.config.write_timeout,
                            )
                            .await;
                    }
                }
                RigCommand::SetPassband(_) => {
                    // Filtry passband w Icom CI-V są zintegrowane z komendą SET_MODE
                }
                RigCommand::SetSplit { enabled, tx_vfo } => {
                    let arg = u8::from(*enabled);
                    let reply = self
                        .send_query_and_await_reply(
                            command::SPLIT_SELECT,
                            None,
                            &[arg],
                            self.config.write_timeout,
                        )
                        .await?;
                    if reply.is_ack() || reply.command == command::SPLIT_SELECT {
                        self.state.split_enabled = *enabled;
                        self.state.tx_vfo.clone_from(tx_vfo);
                    }
                }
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
                    if reply.is_ack() || reply.command == command::SET_PTT {
                        self.state.ptt = *ptt;
                        self.ptt_commanded = *ptt;
                    } else if *ptt {
                        self.send_emergency_ptt_off().await;
                    }
                }
                RigCommand::SetVfo(vfo) => {
                    // H-20: IC-7610/IC-7760 rozróżniają MAIN (D0) i SUB (D1).
                    let main_sub = matches!(self.profile.model_id, "IC-7610" | "IC-7760");
                    let code = match vfo.to_ascii_uppercase().as_str() {
                        "VFOB" | "SUB" => {
                            if main_sub {
                                0xD1
                            } else {
                                0x01
                            }
                        }
                        _ => {
                            if main_sub {
                                0xD0
                            } else {
                                0x00
                            }
                        }
                    };
                    let reply = self
                        .send_query_and_await_reply(
                            command::VFO_SELECT,
                            None,
                            &[code],
                            self.config.write_timeout,
                        )
                        .await?;
                    if reply.is_ack() || reply.command == command::VFO_SELECT {
                        self.state.vfo.clone_from(vfo);
                    }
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
                    if !reply.is_ack() && reply.command != command::RIT_XIT {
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
                        if !reply.is_ack() && reply.command != command::RIT_XIT {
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
                    if !reply.is_ack() && reply.command != command::RIT_XIT {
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
                        if !reply.is_ack() && reply.command != command::RIT_XIT {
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
                    if reply.is_ack() || reply.command == command::LEVEL_SET {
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

/// Klucz odczytu w rachunku odpowiedzi: polecenie i podpolecenie ramki z danymi.
fn reading_key(cmd: u8, sub: Option<u8>) -> String {
    format!("{cmd:02X}/{:02X}", sub.unwrap_or(0))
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
