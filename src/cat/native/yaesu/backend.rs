// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Natywny backend Yaesu CAT sterowania transceiverem.
//!
//! Zapewnia bezpośrednią, asynchroniczną komunikację ze sprzętem
//! przez porty szeregowe (RS-232C, USB Virtual COM / Enhanced COM port):
//! - rygorystyczne bezpieczeństwo PTT (brak PTT podczas connect/probe, brak ponawiania SetPtt(true)),
//! - pełna obsługa trybu Auto Information (`AI1;`) z redukcją nadmiarowego pollingu,
//! - dekodowanie ramek transceivera (`FA`, `FB`, `MD0`, `TX`, `SM0`, `FT`, `IF`),
//! - wykrywanie ramek błędu `?;`,
//! - pełna zgodność z kontraktem [`RigBackend`] oraz typowanymi błędami [`RigError`].

use crate::cat::frame_log::{FrameEncoding, FrameTap};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::native::profile::RigModelProfile;
use crate::cat::native::transport::{
    AsyncFramedTransport, OPTIONAL_READ_TIMEOUT, PollHealth, READ_BACK_PAUSE, READ_BACK_TRIES,
    SerialConfig, open_serial_stream, same_frequency,
};
use crate::cat::native::yaesu::codec::{YaesuAsciiCodec, YaesuCat, YaesuFrame, YaesuIfInfo};
use crate::cat::native::yaesu::models::CUSTOM_YAESU_PROFILE;
use crate::cat::rig::{
    RigCapabilities, RigCommand, RigError, RigState, VfoButton, VfoPair, split_went_off,
    unknown_vfo, vfo_choice,
};

/// Pomocnicza cecha dla strumieni I/O (umożliwia testy na tokio::io::duplex).
pub trait AsyncReaderWriter: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncReaderWriter for T {}

/// Backend natywnego protokołu Yaesu CAT.
pub struct YaesuBackend {
    profile: RigModelProfile,
    serial_config: Option<SerialConfig>,
    transport: Option<AsyncFramedTransport<Box<dyn AsyncReaderWriter>>>,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
    mock_stream: Option<Box<dyn AsyncReaderWriter>>,
    state: RigState,
    /// Częstotliwości i emisje VFO A i B podane przez radio.
    vfos: VfoPair,
    modes: [String; 2],
    codec: YaesuAsciiCodec,
    ai_active: bool,
    /// Wysłano `AI1;`, a radio nic jeszcze nie odpowiedziało: `?;` w tym miejscu to odmowa.
    ai_unanswered: bool,
    confirmed_ptt: bool,
    /// Wysłano komendę TX, choć radio mogło jej nie potwierdzić.
    ptt_commanded: bool,
    raw_smeter: Option<u16>,
    /// Bieżący cykl `poll()` odczytał stan PTT z radia (`TX;`).
    ptt_read_in_poll: bool,
    health: PollHealth,
}

impl YaesuBackend {
    /// Tworzy nowy backend dla połączenia szeregowego / USB Virtual COM.
    pub fn new_serial(config: SerialConfig, profile: RigModelProfile) -> Self {
        Self {
            profile,
            serial_config: Some(config),
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            vfos: VfoPair::default(),
            modes: <[String; 2]>::default(),
            codec: YaesuAsciiCodec::new(),
            ai_active: false,
            ai_unanswered: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            raw_smeter: None,
            ptt_read_in_poll: false,
            health: PollHealth::default(),
        }
    }

    /// Tworzy backend z bezpośrednio wstrzykniętym strumieniem I/O (dla testów bez sprzętu).
    pub fn with_stream<S: AsyncReaderWriter + 'static>(
        stream: S,
        profile: RigModelProfile,
    ) -> Self {
        Self {
            profile,
            serial_config: None,
            transport: None,
            frame_tap: None,
            mock_stream: Some(Box::new(stream)),
            state: RigState::default(),
            vfos: VfoPair::default(),
            modes: <[String; 2]>::default(),
            codec: YaesuAsciiCodec::new(),
            ai_active: false,
            ai_unanswered: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            raw_smeter: None,
            ptt_read_in_poll: false,
            health: PollHealth::default(),
        }
    }

    /// Zwraca profil modelu radia.
    pub fn profile(&self) -> &RigModelProfile {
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

    /// Zwraca informację, czy stan nadawania (PTT) został potwierdzony przez transceiver.
    pub fn is_ptt_confirmed(&self) -> bool {
        self.confirmed_ptt
    }

    /// Zwraca ostatnio odczytaną surową wartość S-metra (000..255).
    /// Odczyt pochodzi bezpośrednio z transceivera (komenda SM0;) i nie jest
    /// poddawany arbitralnemu mapowaniu do nieoficjalnych progów S-jednostek ani dBm.
    pub fn raw_smeter(&self) -> Option<u16> {
        self.raw_smeter
    }

    /// Zwraca bieżący endpoint do komunikatów diagnostycznych.
    fn endpoint_name(&self) -> String {
        if let Some(ref serial) = self.serial_config {
            serial.port_name.clone()
        } else {
            "MOCK_STREAM".to_string()
        }
    }

    /// Zapewnia zainicjalizowany transport ramkowy (ze strumienia szeregowego lub mock streamu).
    fn ensure_transport(&mut self) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        if self.transport.is_none() {
            if let Some(mock) = self.mock_stream.take() {
                let framed = AsyncFramedTransport::from_stream(
                    mock,
                    1024,
                    Duration::from_millis(1500),
                    Duration::from_millis(1500),
                );
                self.transport = Some((framed).with_frame_tap(self.frame_tap.clone()));
            } else if let Some(ref config) = self.serial_config {
                let stream = open_serial_stream(config)
                    .map_err(|e| e.to_rig_error(CatBackendKind::Yaesu, &endpoint))?;
                let boxed_stream: Box<dyn AsyncReaderWriter> = Box::new(stream);
                let framed = AsyncFramedTransport::from_stream(
                    boxed_stream,
                    1024,
                    Duration::from_millis(1500),
                    Duration::from_millis(1500),
                );
                self.transport = Some((framed).with_frame_tap(self.frame_tap.clone()));
            } else {
                return Err(RigError::Connect {
                    endpoint: "unspecified".to_string(),
                    detail: "neither serial config nor mock stream provided".to_string(),
                });
            }
        }
        Ok(())
    }

    /// Bezpieczny odczyt parametrów bez zmiany konfiguracji radia i bez PTT (Probe).
    /// Probe jest operacją ściśle tylko do odczytu (read-only): wysyła wyłącznie zapytania
    /// diagnostyczne (np. FA;) i pod żadnym pozorem nie wysyła komend modyfikujących
    /// konfigurację transceivera (np. AI1;, TX1;).
    pub async fn probe_internal(&mut self) -> Result<RigState, RigError> {
        self.ensure_transport()?;

        if let Some(t) = self.transport.as_mut() {
            t.clear_buffer();
        }

        self.roundtrip_command(YaesuCat::read_freq(false), "FA")
            .await?;
        self.state.ptt = false;

        let mut state = self.state.clone();
        if state.vfo.is_empty() {
            // Próba połączenia pyta tylko o `FA` i jej wynik nie trafia do QSO.
            state.frequency_hz = self.vfos.get(false);
        }
        Ok(state)
    }

    /// Pomocnicza metoda inherentna delegująca do probe_internal.
    pub async fn probe(&mut self) -> Result<RigState, RigError> {
        self.probe_internal().await
    }

    /// Przetwarza zdekodowaną ramkę Yaesu i aktualizuje lokalny stan radia.
    fn handle_incoming_frame(&mut self, frame: &YaesuFrame) {
        self.ai_unanswered = false;
        match frame.command.as_str() {
            "FA" | "FB" => {
                if let Some((vfo_b, hz)) = YaesuCat::parse_freq_resp(&frame.raw) {
                    self.vfos.set(vfo_b, hz);
                }
            }
            "MD0" | "MD1" | "MD" => {
                let model = self.profile.model_id;
                if let Some(mode) = YaesuCat::parse_mode_resp_for_model(model, &frame.raw) {
                    let vfo_b = if YaesuCat::has_mode_per_vfo(model) {
                        frame.command == "MD1"
                    } else {
                        self.state.on_vfo_b()
                    };
                    self.modes[usize::from(vfo_b)] = mode.to_string();
                }
            }
            "TX" => {
                if let Some(ptt) = YaesuCat::parse_ptt_resp(&frame.raw) {
                    self.state.ptt = ptt;
                    self.confirmed_ptt = ptt;
                    if !ptt {
                        self.ptt_commanded = false;
                    }
                    self.ptt_read_in_poll = true;
                }
            }
            "SM0" | "SM" => {
                if let Some(raw) = YaesuCat::parse_smeter_resp(&frame.raw) {
                    self.raw_smeter = Some(raw);
                }
            }
            // `FT` podaje VFO nadawcze: bez odbiorczego nie mówi nic o splicie.
            "FT" if self.state.vfo.is_empty() => {}
            "FT" | "ST" => {
                if let Some(on) = YaesuCat::parse_split_resp(&frame.raw) {
                    // `FT` podaje VFO nadawcze, a `ST` sam split.
                    let split = if frame.command == "FT" {
                        on != self.state.on_vfo_b()
                    } else {
                        on
                    };
                    self.state.note_split(split);
                }
            }
            "VS" => {
                if let Some(vfo_b) = YaesuCat::parse_vfo_resp(&frame.raw) {
                    if !self.state.vfo.is_empty() && vfo_b != self.state.on_vfo_b() {
                        // Po zmianie VFO wszystko trzeba przeczytać od nowa: Auto-Info podaje
                        // tylko to, co się zmieniło.
                        self.vfos = VfoPair::default();
                        self.modes = <[String; 2]>::default();
                        self.state.tx_vfo.clear();
                    }
                    self.state.note_vfo(vfo_b);
                }
            }
            "PC" => {
                if let Some(watts) = YaesuCat::parse_power_resp(&frame.raw) {
                    self.state.rf_power_watts = watts;
                }
            }
            "OI" => {
                if let Some(info) = YaesuIfInfo::parse_for_model(self.profile.model_id, &frame.raw)
                {
                    self.vfos.b = info.frequency_hz;
                    self.modes[1] = info.mode.to_string();
                }
            }
            "IF" => {
                if let Some(info) = YaesuIfInfo::parse_for_model(self.profile.model_id, &frame.raw)
                {
                    // Ramka IF opisuje VFO A i nie jest źródłem prawdy o PTT ani SPLIT: te stany
                    // przychodzą osobnymi komendami TX/FT (lub ramkami AI TX/FT).
                    self.vfos.a = info.frequency_hz;
                    self.modes[0] = info.mode.to_string();
                    self.state.rit_hz = if info.rit_on { info.rit_offset_hz } else { 0 };
                    self.state.xit_hz = if info.xit_on { info.rit_offset_hz } else { 0 };
                }
            }
            _ => {}
        }
        self.show_vfos();
    }

    /// Stan programu to VFO, na którym radio odbiera.
    fn show_vfos(&mut self) {
        if self.state.vfo.is_empty() && !YaesuCat::reads_vfo(self.profile.model_id) {
            // Bez wyboru VFO radio odbiera zawsze na VFO A.
            self.state.note_vfo(false);
        }
        self.state.show_vfos(self.vfos);
        if self.state.vfo.is_empty() {
            self.state.mode.clear();
            return;
        }
        self.state
            .mode
            .clone_from(&self.modes[usize::from(self.state.on_vfo_b())]);
    }

    /// Polecenie i prefiks odczytu emisji wskazanego VFO. Model bez numeru VFO w `MD` podaje
    /// tylko emisję bieżącego.
    fn mode_read(&self, vfo_b: bool) -> (&'static str, &'static str) {
        if vfo_b && YaesuCat::has_mode_per_vfo(self.profile.model_id) {
            ("MD1;", "MD1")
        } else {
            (YaesuCat::read_mode(), "MD0")
        }
    }

    /// Najwyższe ustawienie mocy `PC` (W) dla modelu.
    fn max_power_level(&self) -> u16 {
        match self.profile.model_id {
            "FTDX101MP" => 200,
            _ => 100,
        }
    }

    /// Czyta to, czego radio jeszcze nie podało w tej sesji: Auto-Info mówi tylko o zmianach
    /// (`v1.6.0` 7A). Odmowa albo brak odpowiedzi zostawia wartość nieznaną do następnego cyklu.
    async fn read_unknown(&mut self) -> Result<(), RigError> {
        // Najpierw VFO: od niego zależy, czego dotyczą pozostałe pytania.
        if self.state.vfo.is_empty() {
            let vfo = YaesuCat::read_vfo();
            let reply = self.ask(vfo, vfo, "VS", OPTIONAL_READ_TIMEOUT).await;
            let refused = matches!(reply, Err(RigError::Protocol { .. }));
            self.health.optional(reply)?;
            if refused && self.profile.model_id == CUSTOM_YAESU_PROFILE {
                // Model spoza listy może nie mieć wyboru VFO, tak jak FT-891 i FT-991A.
                self.state.note_vfo(false);
                self.show_vfos();
            }
            if self.state.vfo.is_empty() {
                return Ok(());
            }
        }
        let on_b = self.state.on_vfo_b();
        if self.vfos.get(on_b) == 0 {
            self.read_vfo_frequency(on_b).await?;
        }
        if self.state.mode.is_empty() {
            let (cmd, prefix) = self.mode_read(on_b);
            self.read_optional(cmd, prefix).await?;
        }
        if !self.state.split_known() {
            let (cmd, prefix) = YaesuCat::read_split_for_model(self.profile.model_id);
            self.read_optional(cmd, prefix).await?;
        }
        if self.state.split_enabled && self.vfos.get(!on_b) == 0 {
            self.read_vfo_frequency(!on_b).await?;
        }
        Ok(())
    }

    async fn read_vfo_frequency(&mut self, vfo_b: bool) -> Result<(), RigError> {
        let prefix = if vfo_b { "FB" } else { "FA" };
        self.read_optional(YaesuCat::read_freq(vfo_b), prefix).await
    }

    async fn read_optional(&mut self, cmd: &str, prefix: &str) -> Result<(), RigError> {
        let reply = self.ask(cmd, cmd, prefix, OPTIONAL_READ_TIMEOUT).await;
        self.health.optional(reply).map(|_| ())
    }

    /// Polecenie zależy od VFO, na którym radio odbiera.
    async fn receiving_on_b(&mut self) -> Result<bool, RigError> {
        if self.state.vfo.is_empty() {
            self.read_unknown().await?;
        }
        if self.state.vfo.is_empty() {
            return Err(unknown_vfo());
        }
        Ok(self.state.on_vfo_b())
    }

    async fn set_vfo_frequency(&mut self, vfo_b: bool, hz: u64) -> Result<(), RigError> {
        let cmd = YaesuCat::format_freq_checked(vfo_b, hz, self.profile.frequency_digits())
            .ok_or_else(|| RigError::Protocol {
                detail: format!(
                    "frequency {hz} Hz out of bounds for profile {}",
                    self.profile.model_id
                ),
            })?;
        let prefix = if vfo_b { "FB" } else { "FA" };
        self.set_and_read_back(&[cmd], YaesuCat::read_freq(vfo_b), prefix, |answer| {
            YaesuCat::parse_freq_resp(answer).is_some_and(|(_, read)| same_frequency(read, hz))
        })
        .await
    }

    /// Ustawia emisję wskazanego VFO, a w modelu bez numeru VFO w `MD`: bieżącego.
    async fn set_vfo_mode(&mut self, vfo_b: bool, mode: &str) -> Result<(), RigError> {
        let Some(cmd) = YaesuCat::set_mode_for_model(self.profile.model_id, mode) else {
            return Err(RigError::Unsupported {
                backend: CatBackendKind::Yaesu,
                command: "SetMode",
            });
        };
        let (read, prefix) = self.mode_read(vfo_b);
        let cmd = cmd.replacen("MD0", prefix, 1);
        let wanted = cmd.clone();
        self.set_and_read_back(&[cmd], read, prefix, |answer| answer == wanted)
            .await
    }

    /// Wybór VFO odbiorczego (`VS`).
    async fn select_vfo(&mut self, vfo_b: bool) -> Result<(), RigError> {
        let cmd = if vfo_b { "VS1;" } else { "VS0;" };
        self.set_and_read_back(&[cmd.to_string()], YaesuCat::read_vfo(), "VS", |answer| {
            YaesuCat::parse_vfo_resp(answer) == Some(vfo_b)
        })
        .await
    }

    /// Zamiana zawartości VFO A i B (`SV`), sprawdzona odczytem częstotliwości.
    async fn swap_vfos(&mut self) -> Result<(), RigError> {
        for vfo_b in [false, true] {
            let prefix = if vfo_b { "FB" } else { "FA" };
            self.roundtrip_command(YaesuCat::read_freq(vfo_b), prefix)
                .await?;
        }
        let before = self.vfos;
        self.set_and_read_back(
            &["SV;".to_string()],
            YaesuCat::read_freq(false),
            "FA",
            |answer| {
                YaesuCat::parse_freq_resp(answer)
                    .is_some_and(|(_, read)| same_frequency(read, before.b))
            },
        )
        .await?;
        self.vfos.b = before.a;
        self.modes = <[String; 2]>::default();
        self.show_vfos();
        Ok(())
    }

    /// Emisja VFO nadawczego taka jak odbiorczego, zanim split pozwoli na nim nadawać
    /// (`v1.6.0` 7A). Wywołuj przy wyłączonym splicie: model bez numeru VFO w `MD` przechodzi
    /// na chwilę na drugie VFO.
    async fn copy_mode_to_transmit_vfo(&mut self, mode: &str) -> Result<(), RigError> {
        let model = self.profile.model_id;
        let on_b = self.receiving_on_b().await?;
        if YaesuCat::has_mode_per_vfo(model) {
            return self.set_vfo_mode(!on_b, mode).await;
        }
        // `OI` podaje emisję VFO B; gdy już się zgadza, radia nie trzeba przełączać.
        if !on_b {
            self.modes[1].clear();
            self.read_optional("OI;", "OI").await?;
            if self.modes[1] == mode {
                return Ok(());
            }
        }
        if YaesuCat::reads_vfo(model) {
            self.select_vfo(!on_b).await?;
            let set = self.set_vfo_mode(!on_b, mode).await;
            self.select_vfo(on_b).await?;
            set
        } else {
            self.swap_vfos().await?;
            let set = self.set_vfo_mode(on_b, mode).await;
            self.swap_vfos().await?;
            self.modes[usize::from(on_b)] = mode.to_string();
            self.show_vfos();
            set
        }
    }

    async fn switch_split(&mut self, enabled: bool) -> Result<(), RigError> {
        let model = self.profile.model_id;
        let on_b = self.receiving_on_b().await?;
        let Some(cmd) = YaesuCat::set_split_on_vfo(model, enabled, on_b) else {
            return Err(RigError::Unsupported {
                backend: CatBackendKind::Yaesu,
                command: "SetSplit",
            });
        };
        let (read, prefix) = YaesuCat::read_split_for_model(model);
        let wanted = if YaesuCat::answers_with_tx_vfo(model) {
            enabled != on_b
        } else {
            enabled
        };
        self.set_and_read_back(&[cmd.to_string()], read, prefix, |answer| {
            YaesuCat::parse_split_resp(answer) == Some(wanted)
        })
        .await
    }

    async fn set_split(&mut self, enabled: bool) -> Result<(), RigError> {
        if !enabled {
            return self.switch_split(false).await;
        }
        self.read_unknown().await?;
        let mode = self.state.mode.clone();
        if mode.is_empty() {
            return Err(RigError::Protocol {
                detail: "the mode of the receiving VFO is unknown".to_string(),
            });
        }
        if self.state.split_enabled && !YaesuCat::has_mode_per_vfo(self.profile.model_id) {
            self.switch_split(false).await?;
        }
        self.copy_mode_to_transmit_vfo(&mode).await?;
        self.switch_split(true).await
    }

    /// W splicie emisja trafia najpierw na VFO nadawcze.
    async fn set_mode(&mut self, mode: &str) -> Result<(), RigError> {
        let on_b = self.receiving_on_b().await?;
        if !self.state.split_enabled {
            return self.set_vfo_mode(on_b, mode).await;
        }
        if YaesuCat::has_mode_per_vfo(self.profile.model_id) {
            let read = if on_b { "MD0;" } else { "MD1;" };
            let prefix = read.trim_end_matches(';');
            let before = self.roundtrip_command(read, prefix).await?.raw;
            self.set_vfo_mode(!on_b, mode).await?;
            let Err(error) = self.set_vfo_mode(on_b, mode).await else {
                return Ok(());
            };
            // Odbiór został przy starej emisji, więc nadawanie też do niej wraca.
            let back = self
                .set_and_read_back(std::slice::from_ref(&before), read, prefix, |answer| {
                    answer == before
                })
                .await;
            if back.is_ok() {
                return Err(error);
            }
            self.switch_split(false).await?;
            return Err(split_went_off(error));
        }
        self.switch_split(false).await?;
        let set = self.set_vfo_mode(on_b, mode).await;
        match self.set_split(true).await {
            Ok(()) => set,
            Err(error) => Err(split_went_off(set.err().unwrap_or(error))),
        }
    }

    /// Ustawia wartość i czyta ją z powrotem: stan programu pochodzi z odpowiedzi radia, a nie
    /// z żądania. Odmowa i stara wartość to błąd.
    async fn set_and_read_back(
        &mut self,
        commands: &[String],
        read: &str,
        prefix: &str,
        holds: impl Fn(&str) -> bool,
    ) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        for command in commands {
            let encoded = self.codec.encode_command(command);
            let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
            transport
                .write_command(&encoded)
                .await
                .map_err(|e| e.to_rig_error(CatBackendKind::Yaesu, &endpoint))?;
        }
        // Radio odmawia bez podania, czego odmawia, więc błąd wymienia całą paczkę.
        let sent = commands.concat();
        let wanted = if sent.is_empty() { read } else { &sent };
        let mut answer = String::new();
        for attempt in 0..READ_BACK_TRIES {
            if attempt > 0 {
                tokio::time::sleep(READ_BACK_PAUSE).await;
            }
            answer = self
                .ask(wanted, read, prefix, OPTIONAL_READ_TIMEOUT)
                .await?
                .raw;
            if holds(&answer) {
                return Ok(());
            }
        }
        Err(RigError::Protocol {
            detail: format!("Yaesu radio did not follow '{wanted}': it reports '{answer}'"),
        })
    }

    /// Radio odpowiada po kolei, więc `?;` zaraz po `AI1;` odmawia powiadomień. Program pyta
    /// wtedy o wszystko sam (`v1.6.0` 7A).
    fn refused_auto_info(&mut self) -> bool {
        let refused = std::mem::take(&mut self.ai_unanswered);
        if refused {
            log::info!("CAT: the radio refused Auto Information, reading everything instead");
            self.ai_active = false;
        }
        refused
    }

    /// Odbiera oczekujące w buforze lub na łączu ramki (z krótkim timeoutem).
    async fn drain_incoming(&mut self) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        let mut frames = Vec::new();

        if let Some(transport) = self.transport.as_mut() {
            // 1. Zdekoduj wszystkie kompletne ramki już obecne w buforze transportu
            loop {
                match self.codec.decode_frame(transport.buffer()) {
                    Ok(Some((frame, consumed))) => {
                        transport.consume(consumed);
                        if !is_late_reply(transport, &frame) && !frame.command.is_empty() {
                            frames.push(frame);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        transport.clear_buffer();
                        return Err(RigError::Protocol {
                            detail: format!("Yaesu decode error: {e}"),
                        });
                    }
                }
            }

            // 2. Spróbuj pobrać kolejny pakiet z krótkim timeoutem (50 ms)
            let read_future = transport.read_chunk();
            if let Ok(res) = tokio::time::timeout(Duration::from_millis(50), read_future).await {
                match res {
                    Ok(_) => {
                        while let Ok(Some((frame, consumed))) =
                            self.codec.decode_frame(transport.buffer())
                        {
                            transport.consume(consumed);
                            if !is_late_reply(transport, &frame) && !frame.command.is_empty() {
                                frames.push(frame);
                            }
                        }
                    }
                    Err(crate::cat::native::transport::TransportError::Closed) => {
                        return Err(RigError::NotConnected);
                    }
                    Err(e) => {
                        return Err(e.to_rig_error(CatBackendKind::Yaesu, &endpoint));
                    }
                }
            }
        } else {
            return Err(RigError::NotConnected);
        }

        let mut error_frame: Option<String> = None;
        for frame in frames {
            if frame.is_error() {
                if !self.refused_auto_info() {
                    error_frame = Some(frame.raw);
                }
            } else {
                self.handle_incoming_frame(&frame);
            }
        }
        if let Some(raw_err) = error_frame {
            return Err(RigError::Protocol {
                detail: format!("Yaesu radio rejected command with error '{raw_err}'"),
            });
        }

        Ok(())
    }

    /// RIT (`RT`) albo XIT (`XT`): przełącznik i przesunięcie, sprawdzone ramką `IF;`.
    async fn set_clarifier(&mut self, switch: &str, hz: i32) -> Result<(), RigError> {
        let hz = hz.clamp(-9999, 9999);
        let mut commands = vec![format!("{switch}{};", u8::from(hz != 0))];
        commands.extend(YaesuCat::set_clarifier_offset_cmds(hz));
        let model = self.profile.model_id;
        self.set_and_read_back(&commands, YaesuCat::read_if(), "IF", |answer| {
            YaesuIfInfo::parse_for_model(model, answer).is_some_and(|info| {
                let on = if switch == "RT" {
                    info.rit_on
                } else {
                    info.xit_on
                };
                on == (hz != 0) && (hz == 0 || info.rit_offset_hz == hz)
            })
        })
        .await
    }

    /// Wysyła komendę i oczekuje na odpowiedź o zadanym prefiksie (np. "FA", "MD", "TX", "IF", "SM").
    async fn roundtrip_command(
        &mut self,
        cmd: &str,
        expected_cmd: &str,
    ) -> Result<YaesuFrame, RigError> {
        self.ask(cmd, cmd, expected_cmd, Duration::from_millis(1500))
            .await
    }

    /// Pytanie z własnym limitem czasu. `subject` to polecenie, którego dotyczy odmowa radia:
    /// ustawienie, jeśli pytanie sprawdza jego wynik.
    async fn ask(
        &mut self,
        subject: &str,
        cmd: &str,
        expected_cmd: &str,
        timeout_duration: Duration,
    ) -> Result<YaesuFrame, RigError> {
        let endpoint = self.endpoint_name();
        let encoded = self.codec.encode_command(cmd);

        let Some(transport) = self.transport.as_mut() else {
            return Err(RigError::NotConnected);
        };

        transport
            .write_question(expected_cmd, &encoded)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Yaesu, &endpoint))?;

        let start = tokio::time::Instant::now();

        loop {
            // Wszystkie wywołania to odczyty, więc po pominięciu spóźnionej odpowiedzi wolno
            // zapytać jeszcze raz.
            if let Some(transport) = self.transport.as_mut()
                && transport.replies.take_repeat()
            {
                let _ = transport.write_all(&encoded).await;
            }
            if start.elapsed() >= timeout_duration {
                return Err(RigError::Timeout {
                    endpoint,
                    operation: "roundtrip_command",
                });
            }

            let mut matched_frame = None;
            let mut frames_to_apply = Vec::new();
            let mut has_error = None;

            {
                let Some(transport) = self.transport.as_mut() else {
                    return Err(RigError::NotConnected);
                };

                match self.codec.decode_frame(transport.buffer()) {
                    Ok(Some((frame, consumed))) => {
                        transport.consume(consumed);
                        if is_late_reply(transport, &frame) {
                            // Odpowiedź na pytanie, na które nikt już nie czeka.
                        } else if frame.is_error() {
                            has_error = Some(frame.raw.clone());
                        } else if !frame.command.is_empty() {
                            if answers_query(&frame, expected_cmd) {
                                matched_frame = Some(frame.clone());
                            }
                            frames_to_apply.push(frame);
                        }
                    }
                    Ok(None) => {
                        let remaining = timeout_duration.saturating_sub(start.elapsed());
                        let repeat_at = transport.replies.repeat_at();
                        let wait_for = repeat_at.map_or(remaining, |at| {
                            remaining.min(at.saturating_duration_since(tokio::time::Instant::now()))
                        });
                        let read_fut = transport.read_chunk();
                        match tokio::time::timeout(wait_for, read_fut).await {
                            Ok(Ok(_)) => {}
                            Err(_) if repeat_at.is_some() => {
                                // Następna iteracja powtórzy odczyt albo skończy limitem czasu.
                            }
                            Ok(Err(e)) => {
                                return Err(e.to_rig_error(CatBackendKind::Yaesu, &endpoint));
                            }
                            Err(_) => {
                                return Err(RigError::Timeout {
                                    endpoint,
                                    operation: "read_chunk",
                                });
                            }
                        }
                    }
                    Err(e) => {
                        transport.clear_buffer();
                        return Err(RigError::Protocol {
                            detail: format!("Yaesu codec error during roundtrip: {e}"),
                        });
                    }
                }
            }

            for frame in frames_to_apply {
                self.handle_incoming_frame(&frame);
            }

            if let Some(raw_err) = has_error {
                if self.refused_auto_info() {
                    continue;
                }
                return Err(RigError::Protocol {
                    detail: format!(
                        "Yaesu radio rejected command '{subject}' with error '{raw_err}'"
                    ),
                });
            }

            if let Some(frame) = matched_frame {
                return Ok(frame);
            }
        }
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
        self.ai_unanswered = false;
        self.state.connected = false;
    }
}

impl RigBackend for YaesuBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        let tap = tap.with_encoding(FrameEncoding::Text);
        if let Some(transport) = self.transport.as_mut() {
            transport.set_frame_tap(Some(tap.clone()));
        }
        self.frame_tap = Some(tap);
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Yaesu
    }

    fn capabilities(&self) -> RigCapabilities {
        self.profile.capabilities
    }

    fn max_power_watts(&self) -> Option<f32> {
        self.profile
            .capabilities
            .power
            .then(|| f32::from(self.max_power_level()))
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            let endpoint = self.endpoint_name();

            // 1. Inicjalizacja transportu; pozostałość po przerwanej próbie nie jest sesją
            if !self.state.connected {
                self.drop_link().await;
            }
            self.state.forget_readings();
            self.vfos = VfoPair::default();
            self.modes = <[String; 2]>::default();
            if !YaesuCat::reads_vfo(self.profile.model_id) {
                // Bez wyboru VFO radio odbiera zawsze na VFO A.
                self.state.note_vfo(false);
            }
            self.ensure_transport()?;

            // 2. Bezpieczny odczyt probe (wyłącznie odczyt częstotliwości FA;, pod żadnym pozorem nie dotykamy PTT)
            if let Some(t) = self.transport.as_mut() {
                t.clear_buffer();
            }

            if let Err(e) = self
                .roundtrip_command(YaesuCat::read_freq(false), "FA")
                .await
            {
                // Nieudane połączenie: wycofanie transportu i zagwarantowanie, że AI nie pozostanie aktywne
                self.ai_active = false;
                self.state.connected = false;
                if let Some(mut transport) = self.transport.take() {
                    transport.close().await;
                }
                return Err(e);
            }

            // Sesja została potwierdzona odpowiedzią transceivera
            self.state.connected = true;

            // 3. Inicjalizacja modyfikująca konfigurację radia (state-changing):
            // Włączenie trybu Auto Information (AI1;) wyłącznie po potwierdzeniu sesji z radiem.
            if self.profile.extended_capabilities.transceive_broadcast {
                let ai_cmd = YaesuCat::set_ai(true);
                let encoded = self.codec.encode_command(ai_cmd);
                let write_res = if let Some(transport) = self.transport.as_mut() {
                    transport.write_command(&encoded).await
                } else {
                    Err(crate::cat::native::transport::TransportError::Closed)
                };

                if let Err(e) = write_res {
                    self.ai_active = false;
                    self.state.connected = false;
                    if let Some(mut transport) = self.transport.take() {
                        transport.close().await;
                    }
                    return Err(e.to_rig_error(CatBackendKind::Yaesu, &endpoint));
                }
                self.ai_active = true;
                self.ai_unanswered = true;
            }

            Ok(())
        })
    }

    fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            self.ptt_read_in_poll = false;

            // 1. Zawsze zbierz oczekujące ramki z łącza
            self.drain_incoming().await?;

            // 2. Jeśli AI jest aktywne i mamy już częstotliwość, odpytujemy PTT (Auto-Info nie
            //    raportuje przejść TX/RX), S-meter i to, czego radio jeszcze nie podało.
            self.health.start();
            if self.ai_active && self.state.frequency_hz > 0 {
                let ptt = self.roundtrip_command(YaesuCat::read_ptt(), "TX").await;
                self.health.required(ptt)?;
                self.read_unknown().await?;
            } else {
                // 3. Standardowy pełny polling: próba IF; lub odrębne odpytania, także wtedy,
                //    gdy ramka IF dotarła, ale parser jej nie zaakceptował.
                let info = self
                    .ask("IF;", YaesuCat::read_if(), "IF", OPTIONAL_READ_TIMEOUT)
                    .await;
                let parsed = self.health.optional(info)?.is_some_and(|frame| {
                    YaesuIfInfo::parse_for_model(self.profile.model_id, &frame.raw).is_some()
                });
                if !parsed {
                    let freq = self
                        .roundtrip_command(YaesuCat::read_freq(false), "FA")
                        .await;
                    self.health.required(freq)?;
                    self.modes[0].clear();
                }
                // Emisja z `IF` jest emisją VFO A; resztę trzeba przeczytać od nowa.
                self.vfos.b = 0;
                self.modes[1].clear();

                // PTT, VFO i SPLIT są odczytywane udokumentowanymi komendami, niezależnie od IF.
                let ptt = self.roundtrip_command(YaesuCat::read_ptt(), "TX").await;
                self.health.required(ptt)?;
                if YaesuCat::reads_vfo(self.profile.model_id) {
                    self.state.vfo.clear();
                }
                self.state.tx_vfo.clear();
                self.show_vfos();
                self.read_unknown().await?;
            }

            let meter = YaesuCat::read_smeter();
            let reply = self.ask(meter, meter, "SM0", OPTIONAL_READ_TIMEOUT).await;
            self.health.optional(reply)?;
            self.health.finish()?;

            Ok(self.state.clone())
        })
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            let endpoint = self.endpoint_name();
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            match command {
                RigCommand::ShowSpot(_) | RigCommand::ClearSpots => Err(RigError::Unsupported {
                    backend: CatBackendKind::Yaesu,
                    command: "ShowSpot",
                }),
                RigCommand::SendCw(_) | RigCommand::StopCw | RigCommand::SetCwSpeed(_) => {
                    Err(RigError::Unsupported {
                        backend: CatBackendKind::Yaesu,
                        command: "SendCw",
                    })
                }
                RigCommand::SetFrequency(hz) => {
                    let on_b = self.receiving_on_b().await?;
                    self.set_vfo_frequency(on_b, *hz).await
                }
                RigCommand::SetMode { mode, .. } => self.set_mode(mode).await,
                RigCommand::SetPtt(true) => {
                    // RYGORYSTYCZNE BEZPIECZEŃSTWO PTT:
                    // Jednokrotna próba przejścia na nadawanie. W razie błędu/timeoutu NIGDY nie ponawiaj.
                    let cmd = YaesuCat::set_ptt(true);
                    let encoded = self.codec.encode_command(cmd);

                    let Some(transport) = self.transport.as_mut() else {
                        return Err(RigError::NotConnected);
                    };

                    // Przed zapisem: radio mogło przyjąć TX1 także wtedy, gdy zapis przerwano.
                    self.ptt_commanded = true;
                    if let Err(e) = transport.write_command(&encoded).await {
                        return Err(e.to_rig_error(CatBackendKind::Yaesu, &endpoint));
                    }

                    // Wymóg potwierdzenia sprzętowego (CAT-006): odpytanie TX; o rzeczywisty stan
                    let roundtrip = self.roundtrip_command(YaesuCat::read_ptt(), "TX").await;
                    let f = match roundtrip {
                        Ok(f) => f,
                        Err(err) => {
                            // Stan PTT pozostaje niepotwierdzony: bez odczytu z radia nie wolno
                            // zapisać RX jako stanu radia.
                            self.confirmed_ptt = false;
                            // Brak odpowiedzi / timeout: radio mogło już przyjąć TX1.
                            // Wyślij natychmiastowe awaryjne TX0; przed zwrotem błędu.
                            let off = self.codec.encode_command(YaesuCat::set_ptt(false));
                            if let Some(transport) = self.transport.as_mut() {
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(300),
                                    transport.write_command(&off),
                                )
                                .await;
                            }
                            return Err(err);
                        }
                    };
                    let reading = YaesuCat::parse_ptt_resp(&f.raw);
                    if let Some(true) = reading {
                        self.confirmed_ptt = true;
                        self.ptt_commanded = true;
                        self.state.ptt = true;
                        Ok(())
                    } else {
                        self.confirmed_ptt = false;
                        // RX zapisujemy tylko wtedy, gdy radio samo go zgłosiło (`TX0;`).
                        if reading == Some(false) {
                            self.state.ptt = false;
                        }
                        // Brak potwierdzenia TX: radio mogło już przyjąć TX1. Wykonaj jedną
                        // ograniczoną czasowo próbę powrotu do RX, aby nie pozostawić nadajnika
                        // załączonego do czasu rozłączenia sesji.
                        let off = self.codec.encode_command(YaesuCat::set_ptt(false));
                        if let Some(transport) = self.transport.as_mut() {
                            let _ = tokio::time::timeout(
                                Duration::from_millis(300),
                                transport.write_command(&off),
                            )
                            .await;
                        }
                        Err(RigError::Protocol {
                            detail: format!(
                                "Yaesu radio did not confirm TX transition (got '{}')",
                                f.raw
                            ),
                        })
                    }
                }
                RigCommand::SetPtt(false) => {
                    let cmd = YaesuCat::set_ptt(false);
                    let encoded = self.codec.encode_command(cmd);

                    let Some(transport) = self.transport.as_mut() else {
                        return Err(RigError::NotConnected);
                    };

                    if let Err(e) = transport.write_command(&encoded).await {
                        return Err(e.to_rig_error(CatBackendKind::Yaesu, &endpoint));
                    }

                    // Wymóg potwierdzenia sprzętowego (CAT-006): odpytanie TX; o powrót do RX
                    let f = self.roundtrip_command(YaesuCat::read_ptt(), "TX").await?;
                    if let Some(false) = YaesuCat::parse_ptt_resp(&f.raw) {
                        self.confirmed_ptt = false;
                        self.ptt_commanded = false;
                        self.state.ptt = false;
                        Ok(())
                    } else {
                        // Brak potwierdzenia RX nie kasuje obowiązku odkluczenia: radio mogło
                        // nadal nadawać, więc disconnect ponowi pojedynczą próbę RX.
                        Err(RigError::Protocol {
                            detail: format!(
                                "Yaesu radio did not confirm RX transition (got '{}')",
                                f.raw
                            ),
                        })
                    }
                }
                RigCommand::SetSplit { enabled, .. } => self.set_split(*enabled).await,
                RigCommand::SetSplitFrequency(hz) => {
                    let on_b = self.receiving_on_b().await?;
                    self.set_vfo_frequency(!on_b, *hz).await
                }
                RigCommand::SetPassband(_) => Err(RigError::Unsupported {
                    backend: CatBackendKind::Yaesu,
                    command: "SetPassband",
                }),
                RigCommand::SetVfo(vfo) => {
                    let vfo_b = vfo_choice(vfo).ok_or(RigError::Unsupported {
                        backend: CatBackendKind::Yaesu,
                        command: "SetVfo",
                    })?;
                    if !YaesuCat::reads_vfo(self.profile.model_id) {
                        // To radio odbiera zawsze na VFO A.
                        return if vfo_b {
                            Err(RigError::Unsupported {
                                backend: CatBackendKind::Yaesu,
                                command: "SetVfo",
                            })
                        } else {
                            Ok(())
                        };
                    }
                    self.select_vfo(vfo_b).await?;
                    // Wybór VFO może zmienić także VFO nadawcze.
                    self.state.tx_vfo.clear();
                    self.read_unknown().await
                }
                RigCommand::SwapVfo => {
                    if self.capabilities().vfo_button != VfoButton::Swap {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Yaesu,
                            command: "SwapVfo",
                        });
                    }
                    self.swap_vfos().await?;
                    self.state.tx_vfo.clear();
                    self.read_unknown().await
                }
                RigCommand::SetRit(hz) => self.set_clarifier("RT", *hz).await,
                RigCommand::SetXit(hz) => self.set_clarifier("XT", *hz).await,
                RigCommand::SetPower(watts) => {
                    if !self.profile.capabilities.power {
                        return Err(RigError::Unsupported {
                            backend: CatBackendKind::Yaesu,
                            command: "SetPower",
                        });
                    }
                    let max_watts = self.max_power_level();
                    let clamped = (*watts).round().clamp(5.0, f32::from(max_watts)) as u16;
                    let cmd = format!("PC{clamped:03};");
                    self.set_and_read_back(&[cmd], "PC;", "PC", |answer| {
                        YaesuCat::parse_power_resp(answer) == Some(f32::from(clamped))
                    })
                    .await
                }
            }
        })
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // Idempotentne, bezpieczne rozłączenie sesji:
            let has_active_session = self.transport.is_some() && self.state.connected;

            if has_active_session {
                // 1. Jeśli PTT było potwierdzone **lub** wysłano TX bez potwierdzenia,
                //    podejmij pojedynczą, ograniczoną czasowo (500 ms) próbę RX (TX0;).
                //    Brak retry, błąd I/O nie blokuje zamknięcia transportu.
                if (self.confirmed_ptt || self.ptt_commanded)
                    && self.profile.capabilities.ptt
                    && let Some(transport) = self.transport.as_mut()
                {
                    let rx_cmd = YaesuCat::set_ptt(false);
                    let encoded = self.codec.encode_command(rx_cmd);
                    let write_fut = transport.write_command(&encoded);
                    let _ = tokio::time::timeout(Duration::from_millis(500), write_fut).await;
                }

                // 2. Jeśli AI było aktywne, wyślij pojedynczą, ograniczoną czasowo (500 ms) komendę wyłączenia AI (AI0;),
                //    aby radio nie zalewało portu po zamknięciu sesji.
                if self.ai_active
                    && let Some(transport) = self.transport.as_mut()
                {
                    let ai_cmd = YaesuCat::set_ai(false);
                    let encoded = self.codec.encode_command(ai_cmd);
                    let write_fut = transport.write_command(&encoded);
                    let _ = tokio::time::timeout(Duration::from_millis(500), write_fut).await;
                }
            }

            self.confirmed_ptt = false;
            self.ptt_commanded = false;
            self.state.ptt = false;
            self.ai_active = false;

            // 3. Zawsze zamknij transport
            if let Some(mut transport) = self.transport.take() {
                transport.close().await;
            }

            self.state.connected = false;
        })
    }

    /// Samo PTT (`TX;`).
    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            self.ptt_read_in_poll = false;
            let frame = self.roundtrip_command(YaesuCat::read_ptt(), "TX").await?;
            self.handle_incoming_frame(&frame);
            Ok(self.state.clone())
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
                identity: Some(format!("Yaesu ({})", self.profile.name)),
                model: Some(self.profile.name.to_string()),
                firmware: None,
                capabilities: self.capabilities(),
                state: Some(state),
                safe_diagnostic: format!("Połączenie z Yaesu ({}) powiodło się", self.profile.name),
            })
        })
    }
}

/// Czy ramka odpowiada na pytanie o przedrostku `prefix`.
fn answers_query(frame: &YaesuFrame, prefix: &str) -> bool {
    frame.command == prefix
        || frame.command.starts_with(prefix)
        || (prefix == "MD0" && frame.command.starts_with("MD"))
        || (prefix == "SM0" && frame.command.starts_with("SM"))
}

/// Czy ramka odpowiada na pytanie, na które nikt już nie czeka, albo jest echem.
fn is_late_reply(
    transport: &mut AsyncFramedTransport<Box<dyn AsyncReaderWriter>>,
    frame: &YaesuFrame,
) -> bool {
    if transport.is_own_echo(frame.raw.as_bytes()) {
        return true;
    }
    if frame.is_error() {
        return transport.replies.refusal_is_late();
    }
    transport
        .replies
        .is_late(|prefix| answers_query(frame, prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::native::registry::YAESU_FT891;
    use crate::cat::native::text_radio::{TextRadio, attach, lock};

    #[tokio::test]
    async fn test_yaesu_backend_capabilities_match_profile() {
        let (client_io, _server_io) = tokio::io::duplex(1024);
        let backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        assert_eq!(backend.kind(), CatBackendKind::Yaesu);
        assert_eq!(backend.capabilities(), YAESU_FT891.capabilities);
    }

    #[tokio::test]
    async fn test_yaesu_backend_no_ptt_during_probe() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        // Serwer odpowiada na FA; i przyjmuje AI1;
        let server_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut buf = [0u8; 128];
            let n = server_io.read(&mut buf).await.unwrap();
            let req = std::str::from_utf8(&buf[..n]).unwrap();
            assert_eq!(req, "FA;");
            // Upewnij się, że probe NIE wysyła żadnego polecenia PTT (TX1)
            assert!(!req.contains("TX1"));

            server_io.write_all(b"FA014074000;").await.unwrap();

            // Odczyt AI1;
            let n2 = server_io.read(&mut buf).await.unwrap();
            let req2 = std::str::from_utf8(&buf[..n2]).unwrap();
            assert_eq!(req2, "AI1;");
        });

        backend.connect().await.expect("connect should succeed");
        assert_eq!(backend.current_state().frequency_hz, 14_074_000);
        assert!(!backend.current_state().ptt);
        assert!(backend.is_ai_active());

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn test_yaesu_backend_poll_reads_state() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        backend.connect().await.unwrap();
        let state = backend.poll().await.expect("poll should succeed");
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(backend.raw_smeter(), Some(120));
        assert!(!state.ptt);
        assert!(backend.ptt_reading_fresh());

        // Gdy radio samo podaje zmiany, następny cykl pyta tylko o PTT i miernik.
        lock(&radio).forget_frames();
        backend.poll().await.expect("poll should succeed");
        assert_eq!(lock(&radio).asked, ["TX;", "SM0;"]);
    }

    async fn read_frame<R: tokio::io::AsyncReadExt + Unpin>(reader: &mut R) -> String {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b";") {
            let mut b = [0u8; 1];
            if reader.read_exact(&mut b).await.is_err() {
                break;
            }
            bytes.push(b[0]);
        }
        String::from_utf8(bytes).unwrap()
    }

    #[tokio::test]
    async fn test_yaesu_backend_execute_set_frequency_and_mode() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();

        backend
            .execute(&RigCommand::SetFrequency(21_074_000))
            .await
            .unwrap();
        assert_eq!(backend.current_state().frequency_hz, 21_074_000);

        backend
            .execute(&RigCommand::SetMode {
                mode: "DATA-U".to_string(),
                passband_hz: 3000,
            })
            .await
            .unwrap();
        assert_eq!(backend.current_state().mode, "DATA-U");
        // `MD0C;`: DATA-U / FT8.
        assert_eq!(lock(&radio).set, ["FA021074000;", "MD0C;"]);
    }

    #[tokio::test]
    async fn test_yaesu_backend_ptt_safety_never_retried() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;

            // Connect
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // Serwer zrywa połączenie przed komendą PTT
            drop(server_io);
        });

        backend.connect().await.unwrap();
        server_task.await.unwrap();

        // Kolejne wywołanie SetPtt po zerwaniu połączenia natychmiast raportuje błąd i NIE ponawia
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err(), "powinno zwrócić błąd po zerwaniu kanału");
        assert!(!backend.current_state().ptt);
    }

    #[tokio::test]
    async fn test_yaesu_backend_disconnect_with_confirmed_ptt_sends_rx() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;

            // Connect
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // SetPtt(true)
            assert_eq!(read_frame(&mut server_io).await, "TX1;");
            assert_eq!(read_frame(&mut server_io).await, "TX;");
            server_io.write_all(b"TX1;").await.unwrap();

            // Podczas disconnect, ponieważ PTT było confirmed true, backend wysyła TX0;
            assert_eq!(read_frame(&mut server_io).await, "TX0;");
            // Ponieważ AI było aktywne, backend wysyła również AI0;
            assert_eq!(read_frame(&mut server_io).await, "AI0;");
        });

        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();

        backend.disconnect().await;
        assert!(!backend.current_state().connected);

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_probe_is_strictly_read_only() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let cmd1 = read_frame(&mut server_io).await;
            // Probe wysyła wyłącznie odczyt częstotliwości (FA;)
            assert_eq!(cmd1, "FA;");
            assert!(!cmd1.contains("TX"));
            assert!(!cmd1.contains("AI"));
            server_io.write_all(b"FA014074000;").await.unwrap();

            // Upewnij się, że probe nie wysyła żadnych komend modyfikujących
            let mut buf = [0u8; 32];
            let res =
                tokio::time::timeout(Duration::from_millis(100), server_io.read(&mut buf)).await;
            assert!(matches!(res, Ok(Ok(0)) | Err(_)));
        });

        let state = backend.probe().await.expect("probe should succeed");
        assert_eq!(state.frequency_hz, 14_074_000);
        assert!(!backend.is_ai_active(), "probe must not activate AI");
        assert!(!state.ptt, "probe must not set PTT");
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_connect_never_sends_tx() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let req1 = read_frame(&mut server_io).await;
            assert!(!req1.starts_with("TX"), "connect probe must not send TX");
            server_io.write_all(b"FA014074000;").await.unwrap();

            let req2 = read_frame(&mut server_io).await;
            assert!(!req2.starts_with("TX"), "connect init must not send TX");
        });

        backend.connect().await.unwrap();
        assert!(!backend.current_state().ptt);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_connect_enables_ai_only_after_confirmation() {
        // Scenariusz A: brak potwierdzenia radia (błąd probe) nie aktywuje AI
        {
            let (client_io, mut server_io) = tokio::io::duplex(1024);
            let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

            let server_task = tokio::spawn(async move {
                assert_eq!(read_frame(&mut server_io).await, "FA;");
                tokio::io::AsyncWriteExt::write_all(&mut server_io, b"?;")
                    .await
                    .unwrap();
            });

            let res = backend.connect().await;
            assert!(res.is_err());
            assert!(!backend.is_ai_active());
            assert!(!backend.current_state().connected);
            server_task.await.unwrap();
        }

        // Scenariusz B: sesja potwierdzona -> włączenie AI1; dopiero po FA;
        {
            let (client_io, mut server_io) = tokio::io::duplex(1024);
            let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

            let server_task = tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                assert_eq!(read_frame(&mut server_io).await, "FA;");
                server_io.write_all(b"FA014074000;").await.unwrap();
                assert_eq!(read_frame(&mut server_io).await, "AI1;");
            });

            backend.connect().await.unwrap();
            assert!(backend.is_ai_active());
            assert!(backend.current_state().connected);
            server_task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn yaesu_disconnect_skips_ai0_when_ai_inactive() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut custom_profile = YAESU_FT891.clone();
        custom_profile.extended_capabilities.transceive_broadcast = false;
        let mut backend = YaesuBackend::with_stream(client_io, custom_profile);

        let server_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();

            // Disconnect: AI nie było aktywne, więc AI0; nie może zostać wysłane
            let mut buf = [0u8; 32];
            let res =
                tokio::time::timeout(Duration::from_millis(100), server_io.read(&mut buf)).await;
            assert!(matches!(res, Ok(Ok(0)) | Err(_)));
        });

        backend.connect().await.unwrap();
        assert!(!backend.is_ai_active());

        backend.disconnect().await;
        assert!(!backend.current_state().connected);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_disconnect_sends_ai0_once_when_ai_active() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // Rozłączenie: wysyła AI0; dokładnie raz
            assert_eq!(read_frame(&mut server_io).await, "AI0;");

            // Drugi disconnect: brak kolejnych ramek
            let mut buf = [0u8; 32];
            let res =
                tokio::time::timeout(Duration::from_millis(100), server_io.read(&mut buf)).await;
            assert!(matches!(res, Ok(Ok(0)) | Err(_)));
        });

        backend.connect().await.unwrap();
        assert!(backend.is_ai_active());

        backend.disconnect().await;
        assert!(!backend.is_ai_active());
        assert!(!backend.current_state().connected);

        // Idempotentność: drugie wywołanie disconnect
        backend.disconnect().await;

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_disconnect_skips_rx_when_ptt_not_confirmed() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // Disconnect: PTT nie było aktywne, więc jedyna komenda to AI0; (brak TX0;)
            let frame = read_frame(&mut server_io).await;
            assert_eq!(frame, "AI0;");
            assert!(!frame.contains("TX"));
        });

        backend.connect().await.unwrap();
        assert!(!backend.current_state().ptt);

        backend.disconnect().await;
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_disconnect_sends_rx_once_when_ptt_confirmed() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            assert_eq!(read_frame(&mut server_io).await, "TX1;");
            assert_eq!(read_frame(&mut server_io).await, "TX;");
            server_io.write_all(b"TX1;").await.unwrap();

            // Rozłączenie przy potwierdzonym PTT: najpierw TX0;, potem AI0;
            assert_eq!(read_frame(&mut server_io).await, "TX0;");
            assert_eq!(read_frame(&mut server_io).await, "AI0;");
        });

        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
        assert!(backend.current_state().ptt);

        backend.disconnect().await;
        assert!(!backend.current_state().ptt);
        assert!(!backend.current_state().connected);

        // Drugie wywołanie disconnect nie ponawia TX0;
        backend.disconnect().await;

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_disconnect_cleanup_is_bounded() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");
            assert_eq!(read_frame(&mut server_io).await, "TX1;");
            assert_eq!(read_frame(&mut server_io).await, "TX;");
            server_io.write_all(b"TX1;").await.unwrap();
            // Symulacja zablokowania odpowiedzi ze strony transceivera
            tokio::time::sleep(Duration::from_millis(600)).await;
        });

        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();

        let t0 = std::time::Instant::now();
        backend.disconnect().await;
        // Pojedyncza ograniczona czasowo próba powrotu do RX i wyłączenia AI musi skończyć się w zadanym oknie
        assert!(t0.elapsed() < Duration::from_millis(1500));
        assert!(!backend.current_state().connected);

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn yaesu_ptt_true_is_never_retried() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // Serwer celowo zrywa połączenie
            drop(server_io);
        });

        backend.connect().await.unwrap();
        server_task.await.unwrap();

        // Jednokrotna próba nadawania: błąd nie powoduje zapętlenia retry
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err());
        assert!(!backend.current_state().ptt);
    }

    #[tokio::test]
    async fn yaesu_disconnect_rx_attempt_is_single_and_bounded() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // SetPtt(true)
            assert_eq!(read_frame(&mut server_io).await, "TX1;");
            assert_eq!(read_frame(&mut server_io).await, "TX;");
            server_io.write_all(b"TX1;").await.unwrap();

            // Disconnect próbuje jednorazowo wysłać TX0;
            assert_eq!(read_frame(&mut server_io).await, "TX0;");
            // oraz AI0;
            assert_eq!(read_frame(&mut server_io).await, "AI0;");
        });

        backend.connect().await.unwrap();
        backend.execute(&RigCommand::SetPtt(true)).await.unwrap();

        let t0 = std::time::Instant::now();
        backend.disconnect().await;
        // Bounded: disconnect nie może wisieć dłużej niż limit fail-safe
        assert!(t0.elapsed() < Duration::from_millis(1500));
        assert!(!backend.current_state().connected);

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn test_yaesu_backend_handles_error_frame() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut buf = [0u8; 128];
            let _ = server_io.read(&mut buf).await.unwrap();
            // Odpowiedz ramką błędu ?;
            server_io.write_all(b"?;").await.unwrap();
        });

        let res = backend.connect().await;
        assert!(res.is_err());
        match res.unwrap_err() {
            RigError::Protocol { detail } => {
                assert!(detail.contains("error '?;'"));
            }
            other => panic!("nieoczekiwany typ błędu: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_yaesu_backend_timeout_handling() {
        let (client_io, _server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        // Brak odpowiedzi symuluje timeout
        let res = backend.connect().await;
        assert!(res.is_err());
        assert!(matches!(res.unwrap_err(), RigError::Timeout { .. }));
    }

    #[tokio::test]
    async fn test_yaesu_backend_ai_updates_reduce_polling() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        backend.connect().await.unwrap();
        backend.poll().await.expect("poll should succeed");

        // Operator kręci gałką i zmienia emisję: radio samo to podaje, program nie pyta.
        lock(&radio).forget_frames();
        lock(&radio).value("TX", "FA014080000;MD03;TX0;");
        let state = backend.poll().await.expect("poll should succeed");
        assert_eq!(state.frequency_hz, 14_080_000);
        assert_eq!(state.mode, "CW-U");
        assert_eq!(backend.raw_smeter(), Some(120));
        assert_eq!(lock(&radio).asked, ["TX;", "SM0;"]);
    }

    #[tokio::test]
    async fn test_yaesu_backend_interleaved_ai_and_response() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        backend.connect().await.unwrap();
        // Powiadomienie `TX1;` przychodzi tuż przed odpowiedzią na `SM0;`.
        lock(&radio).value("SM0", "TX1;SM00120;");
        let state = backend.poll().await.expect("poll should succeed");

        assert!(state.ptt);
        assert_eq!(backend.raw_smeter(), Some(120));
    }

    #[tokio::test]
    async fn test_yaesu_backend_partial_reads_over_stream() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;

            assert_eq!(read_frame(&mut server_io).await, "FA;");
            // Wyślij odpowiedź kawałkami po 2-3 bajty
            for chunk in b"FA014074000;".chunks(3) {
                server_io.write_all(chunk).await.unwrap();
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(read_frame(&mut server_io).await, "AI1;");
        });

        backend
            .connect()
            .await
            .expect("connect with fragmented packets");
        assert_eq!(backend.current_state().frequency_hz, 14_074_000);

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn test_yaesu_backend_execute_unsupported_commands() {
        use crate::cat::native::registry::YAESU_FTX1;
        // FTX-1: brak udokumentowanej regulacji mocy `PC` w profilu.
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FTX1.clone());

        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");
        });

        backend.connect().await.unwrap();

        let err_power = backend.execute(&RigCommand::SetPower(100.0)).await;
        assert!(matches!(
            err_power,
            Err(RigError::Unsupported {
                command: "SetPower",
                ..
            })
        ));

        let err_passband = backend.execute(&RigCommand::SetPassband(2400)).await;
        assert!(matches!(
            err_passband,
            Err(RigError::Unsupported {
                command: "SetPassband",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn test_yaesu_backend_execute_split_freq_and_vfo() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(
            client_io,
            crate::cat::native::registry::YAESU_FTDX10.clone(),
        );
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        lock(&radio).after = vec![
            ("RU0150;", "IF", "IF001014074000+015010200000;"),
            ("RU0200;", "IF", "IF001014074000+020011200000;"),
        ];

        backend
            .execute(&RigCommand::SetSplitFrequency(14_075_000))
            .await
            .unwrap();
        assert_eq!(
            backend.current_state().tx_frequency_hz,
            None,
            "no split yet"
        );

        backend
            .execute(&RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            })
            .await
            .unwrap();
        assert!(backend.current_state().split_enabled);
        assert_eq!(backend.current_state().tx_frequency_hz, Some(14_075_000));

        backend
            .execute(&RigCommand::SetVfo("VFOB".to_string()))
            .await
            .unwrap();
        assert_eq!(backend.current_state().vfo, "VFOB");

        backend.execute(&RigCommand::SetRit(150)).await.unwrap();
        assert_eq!(backend.current_state().rit_hz, 150);

        backend.execute(&RigCommand::SetXit(200)).await.unwrap();
        assert_eq!(backend.current_state().xit_hz, 200);

        assert_eq!(
            lock(&radio).set,
            [
                "FB014075000;",
                "MD12;",
                "ST1;",
                "VS1;",
                "RT1;",
                "RC;",
                "RU0150;",
                "XT1;",
                "RC;",
                "RU0200;"
            ]
        );
    }

    #[tokio::test]
    async fn test_yaesu_ftdx101mp_set_power_supports_up_to_200w() {
        use crate::cat::native::registry::YAESU_FTDX101MP;

        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FTDX101MP.clone());
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();

        backend.execute(&RigCommand::SetPower(175.0)).await.unwrap();
        assert_eq!(backend.current_state().rf_power_watts, 175.0);

        backend.execute(&RigCommand::SetPower(250.0)).await.unwrap();
        assert_eq!(backend.current_state().rf_power_watts, 200.0);

        backend.execute(&RigCommand::SetPower(1.0)).await.unwrap();
        assert_eq!(backend.current_state().rf_power_watts, 5.0);
        assert_eq!(lock(&radio).set, ["PC175;", "PC200;", "PC005;"]);
    }

    #[tokio::test]
    async fn rejected_split_frequency_and_vfo_are_reported_as_errors() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        backend.connect().await.unwrap();
        backend.poll().await.unwrap();
        lock(&radio).forget_frames();
        lock(&radio).refuses = vec!["FB0"];

        let split = backend
            .execute(&RigCommand::SetSplitFrequency(14_080_000))
            .await;
        assert!(split.is_err(), "{split:?}");
        assert_ne!(backend.current_state().tx_frequency_hz, Some(14_080_000));

        let vfo = backend
            .execute(&RigCommand::SetVfo("VFOB".to_string()))
            .await;
        assert!(vfo.is_err(), "{vfo:?}");
        assert_eq!(backend.current_state().vfo, "VFOA");
        // FT-891 nie ma wyboru VFO: program odmawia, zanim cokolwiek wyśle.
        assert_eq!(lock(&radio).set, ["FB014080000;"]);
    }

    #[tokio::test]
    async fn ft891_sets_power_with_pc_and_clamps_to_100w() {
        let (client_io, server_io) = tokio::io::duplex(1024);
        let radio = attach(server_io, TextRadio::yaesu());
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());
        assert!(backend.capabilities().power);
        backend.connect().await.unwrap();
        lock(&radio).forget_frames();
        backend.execute(&RigCommand::SetPower(50.0)).await.unwrap();
        backend.execute(&RigCommand::SetPower(150.0)).await.unwrap();
        assert_eq!(backend.current_state().rf_power_watts, 100.0);
        assert_eq!(lock(&radio).set, ["PC050;", "PC100;"]);
    }

    #[tokio::test]
    async fn unconfirmed_tx1_and_unread_ptt_never_count_as_confirmed_rx() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        let mut backend = YaesuBackend::with_stream(client_io, YAESU_FT891.clone());

        let server_task = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;

            assert_eq!(read_frame(&mut server_io).await, "FA;");
            server_io.write_all(b"FA014074000;").await.unwrap();
            assert_eq!(read_frame(&mut server_io).await, "AI1;");

            // SetPtt(true): radio nie odpowiada na TX; -> jedna awaryjna próba TX0;
            assert_eq!(read_frame(&mut server_io).await, "TX1;");
            assert_eq!(read_frame(&mut server_io).await, "TX;");
            assert_eq!(read_frame(&mut server_io).await, "TX0;");

            // Poll (AI): odczyt TX; bez odpowiedzi.
            assert_eq!(read_frame(&mut server_io).await, "TX;");

            // Poll (AI): radio potwierdza RX.
            assert_eq!(read_frame(&mut server_io).await, "TX;");
            server_io.write_all(b"TX0;").await.unwrap();
            crate::cat::native::text_radio::attach(server_io, TextRadio::yaesu());
        });

        backend.connect().await.unwrap();
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        assert!(res.is_err(), "unconfirmed TX1 must fail: {res:?}");
        assert!(!backend.confirmed_ptt);
        assert!(backend.ptt_commanded, "RX duty must survive the failure");

        let silent = backend.poll().await;
        assert!(silent.is_err(), "silence is not a fresh state: {silent:?}");
        assert!(
            !backend.ptt_reading_fresh(),
            "a poll without a TX; answer must not confirm the PTT state"
        );
        assert!(backend.ptt_commanded);

        let state = backend.poll().await.expect("poll");
        assert!(backend.ptt_reading_fresh());
        assert!(!state.ptt);
        assert!(!backend.ptt_commanded);

        server_task.await.unwrap();
    }
}
