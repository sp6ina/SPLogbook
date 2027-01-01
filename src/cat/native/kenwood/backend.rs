// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Natywny backend Kenwood PC Control sterowania transceiverem.
//!
//! Zapewnia bezpośrednią, asynchroniczną komunikację ze sprzętem
//! przez porty szeregowe (RS-232C, USB Virtual COM) oraz interfejs sieciowy KNS LAN (TCP port 60000):
//! - rygorystyczne bezpieczeństwo PTT (brak PTT podczas connect/probe, brak ponawiania SetPtt(true)),
//! - pełna obsługa trybu Auto Information (`AI2;`) z redukcją zbędnego pollingu,
//! - dekodowanie ramek transceivera (`FA`, `FB`, `MD`, `TX`, `SM`, `FT`, `IF`),
//! - pełna zgodność z kontraktem [`RigBackend`] oraz typowanymi błędami [`RigError`].

use crate::cat::frame_log::{FrameEncoding, FrameTap};
use std::time::Duration;

use crate::cat::backend::{BoxFuture, CatBackendKind, RigBackend, RigProbeResult};
use crate::cat::native::kenwood::codec::{
    KenwoodCat, KenwoodCodec, KenwoodCodecError, KenwoodFamily, KenwoodFrame, KenwoodIfInfo,
};
use crate::cat::native::kenwood::lan::{AsyncReaderWriter, KenwoodLanConfig, KenwoodLanTransport};
use crate::cat::native::kenwood::models::{CUSTOM_KENWOOD_PROFILE, KenwoodPttContract};
use crate::cat::native::profile::RigModelProfile;
use crate::cat::native::transport::{
    AsyncFramedTransport, OPTIONAL_READ_TIMEOUT, PollHealth, READ_BACK_PAUSE, READ_BACK_TRIES,
    SerialConfig, TransportError, open_serial_stream, same_frequency,
};
use crate::cat::rig::{
    RigCapabilities, RigCommand, RigError, RigState, VfoPair, split_went_off, unknown_vfo,
    vfo_choice,
};

/// Twardy limit czasu jednej komendy PTT z udokumentowaną weryfikacją `IF;`.
const PTT_STATUS_TIMEOUT: Duration = Duration::from_millis(1500);

/// Opóźnienie po wysłaniu komendy PTT, po którym wysyłany jest udokumentowany odczyt statusu `IF;`.
const PTT_STATUS_QUERY_DELAY: Duration = Duration::from_millis(150);

/// Okno oczekiwania na udokumentowaną odpowiedź Auto Information (`TX P1;` / `RX;`) na modelach,
/// których dokument **nie** definiuje odczytu statusu `IF;`. Po jego upływie komenda jest uznana
/// za wysłaną, ale stan pozostaje **niepotwierdzony**.
const PTT_AI_ANSWER_WINDOW: Duration = Duration::from_millis(250);

/// Backend natywnego protokołu Kenwood PC Control.
pub struct KenwoodBackend {
    profile: RigModelProfile,
    serial_config: Option<SerialConfig>,
    lan_config: Option<KenwoodLanConfig>,
    transport: Option<AsyncFramedTransport<Box<dyn AsyncReaderWriter>>>,
    /// Rejestracja ramek CAT (diagnostyka `v1.5.0` #9).
    frame_tap: Option<FrameTap>,
    mock_stream: Option<Box<dyn AsyncReaderWriter>>,
    state: RigState,
    /// Częstotliwości VFO A i B podane przez radio.
    vfos: VfoPair,
    codec: KenwoodCodec,
    ai_active: bool,
    /// Stan PTT potwierdzony udokumentowaną odpowiedzią transceivera.
    confirmed_ptt: bool,
    /// Wysłano udokumentowaną komendę `TX;`, ale stan nie został potwierdzony.
    ///
    /// Służy wyłącznie jako obowiązek bezpiecznego `RX;` przy rozłączeniu. **Nie** jest
    /// potwierdzeniem fizycznego nadawania i nigdy nie jest raportowany jako `ConfirmedTx`.
    ptt_commanded: bool,
    /// Ramka z udokumentowanym stanem PTT (`TX` / `RX` / `IF`) odebrana po ostatnim odczycie
    /// stanu — w [`RigBackend::poll`] albo jako potwierdzenie komendy tuż przed nim.
    ptt_frame_seen: bool,
    /// Czy stan PTT z ostatniego [`RigBackend::poll`] pochodzi z takiej ramki (`F-HIGH-04`).
    ptt_read_in_poll: bool,
    health: PollHealth,
}

impl KenwoodBackend {
    /// Tworzy nowy backend dla połączenia szeregowego / USB Virtual COM.
    pub fn new_serial(config: SerialConfig, profile: RigModelProfile) -> Self {
        Self {
            profile,
            serial_config: Some(config),
            lan_config: None,
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            vfos: VfoPair::default(),
            codec: KenwoodCodec::new(),
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            ptt_frame_seen: false,
            ptt_read_in_poll: false,
            health: PollHealth::default(),
        }
    }

    /// Tworzy nowy backend dla połączenia sieciowego KNS LAN (TS-890S, TS-990S).
    pub fn new_lan(lan_config: KenwoodLanConfig, profile: RigModelProfile) -> Self {
        Self {
            profile,
            serial_config: None,
            lan_config: Some(lan_config),
            transport: None,
            frame_tap: None,
            mock_stream: None,
            state: RigState::default(),
            vfos: VfoPair::default(),
            codec: KenwoodCodec::new(),
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            ptt_frame_seen: false,
            ptt_read_in_poll: false,
            health: PollHealth::default(),
        }
    }

    /// Tworzy backend z bezpośrednio wstrzykniętym strumieniem I/O (dla testów szeregowych).
    pub fn with_stream<S: AsyncReaderWriter + 'static>(
        stream: S,
        profile: RigModelProfile,
    ) -> Self {
        Self {
            profile,
            serial_config: None,
            lan_config: None,
            transport: None,
            frame_tap: None,
            mock_stream: Some(Box::new(stream)),
            state: RigState::default(),
            vfos: VfoPair::default(),
            codec: KenwoodCodec::new(),
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            ptt_frame_seen: false,
            ptt_read_in_poll: false,
            health: PollHealth::default(),
        }
    }

    /// Tworzy backend z wstrzykniętym strumieniem I/O i konfiguracją LAN (dla testów sieciowych).
    pub fn with_lan_stream<S: AsyncReaderWriter + 'static>(
        stream: S,
        lan_config: KenwoodLanConfig,
        profile: RigModelProfile,
    ) -> Self {
        Self {
            profile,
            serial_config: None,
            lan_config: Some(lan_config),
            transport: None,
            frame_tap: None,
            mock_stream: Some(Box::new(stream)),
            state: RigState::default(),
            vfos: VfoPair::default(),
            codec: KenwoodCodec::new(),
            ai_active: false,
            confirmed_ptt: false,
            ptt_commanded: false,
            ptt_frame_seen: false,
            ptt_read_in_poll: false,
            health: PollHealth::default(),
        }
    }

    /// Zwraca profil modelu radia.
    pub fn profile(&self) -> &RigModelProfile {
        &self.profile
    }

    /// Rodzina protokołu wybrana z modelu radia.
    fn family(&self) -> KenwoodFamily {
        KenwoodFamily::for_model(self.profile.model_id)
    }

    /// Zwraca bieżący odczytany stan radia.
    pub fn current_state(&self) -> &RigState {
        &self.state
    }

    /// Zwraca flagę aktywności trybu Auto Information.
    pub fn is_ai_active(&self) -> bool {
        self.ai_active
    }

    /// Zwraca bieżący endpoint do komunikatów diagnostycznych.
    fn endpoint_name(&self) -> String {
        if let Some(ref serial) = self.serial_config {
            serial.port_name.clone()
        } else if let Some(ref lan) = self.lan_config {
            format!("{}:{}", lan.host, lan.port)
        } else {
            "MOCK_STREAM".to_string()
        }
    }

    /// Zwraca udokumentowany kontrakt PTT modelu tego profilu.
    ///
    /// Model spoza tabeli udokumentowanych kontraktów nie ma oficjalnego dokumentu → błąd
    /// `Unsupported` (fail-closed), bez wysyłania jakiejkolwiek komendy PTT.
    fn ptt_contract(&self) -> Result<&'static KenwoodPttContract, RigError> {
        KenwoodPttContract::for_model(self.profile.model_id).ok_or(RigError::Unsupported {
            backend: CatBackendKind::Kenwood,
            command: "SetPtt",
        })
    }

    /// Czy dokument tego modelu definiuje odczyt statusu `IF;`.
    fn documents_status_read(&self) -> bool {
        KenwoodPttContract::for_model(self.profile.model_id)
            .is_some_and(KenwoodPttContract::documents_status_read)
    }

    /// Buduje typowany błąd dla udokumentowanej ramki błędu transceivera (`?;`, `E;`, `O;`).
    fn documented_error(frame: &KenwoodFrame) -> Option<RigError> {
        frame.documented_error().map(|error| RigError::Protocol {
            detail: format!(
                "Kenwood documented error frame '{}': {}",
                error.wire(),
                error.description()
            ),
        })
    }

    /// Przetwarza zdekodowaną ramkę Kenwood i aktualizuje lokalny stan radia.
    fn handle_incoming_frame(&mut self, frame: &KenwoodFrame) {
        match frame.command.as_str() {
            "FA" | "FB" => {
                if let Some((vfo_b, hz)) = KenwoodCat::parse_freq_resp(&frame.raw) {
                    self.vfos.set(vfo_b, hz);
                }
            }
            // `OM1` to na TS-990S pasmo SUB, a na TS-890S drugie VFO.
            "OM" if frame.raw.trim().starts_with("OM1")
                != self.mode_side(self.state.on_vfo_b())
                || (self.family() == KenwoodFamily::Ts990 && self.state.vfo.is_empty()) => {}
            "MD" | "OM" => {
                if let Some(mode) = crate::cat::native::kenwood::codec::parse_mode_resp_for_model(
                    self.family(),
                    &frame.raw,
                ) {
                    self.state.mode = mode.to_string();
                }
            }
            "TX" | "RX" => {
                if let Some(ptt) = KenwoodCat::parse_ptt_resp(&frame.raw) {
                    self.ptt_frame_seen = true;
                    self.state.ptt = ptt;
                    self.confirmed_ptt = ptt;
                    if !ptt {
                        self.ptt_commanded = false;
                    }
                }
            }
            "SM" => {
                if let Some(raw) = KenwoodCat::parse_smeter_resp(&frame.raw) {
                    let (dbm, unit) =
                        KenwoodCat::smeter_to_dbm_and_unit_for_model(self.family(), raw);
                    self.state.s_meter_dbm = dbm;
                    self.state.s_meter_unit = unit;
                }
            }
            "CB" => {
                let trimmed = frame.raw.trim().trim_end_matches(';');
                if trimmed == "CB1" || trimmed == "CB0" {
                    self.note_vfo(trimmed == "CB1");
                }
            }
            "FR" if self.family() != KenwoodFamily::Ts990 => {
                let transmits_on_b = self.state.tx_vfo == "VFOB";
                let vfo_b = match frame.raw.trim() {
                    "FR0;" => false,
                    "FR1;" => true,
                    // Kanał pamięci nie jest wyborem VFO.
                    _ => return,
                };
                self.note_vfo(vfo_b);
                if self.family() == KenwoodFamily::Ts590 && self.state.split_known() {
                    self.state.note_split(transmits_on_b != vfo_b);
                }
            }
            // `FT` podaje VFO nadawcze: bez odbiorczego nie mówi nic o splicie.
            "FT" if self.state.vfo.is_empty() => {}
            "FT" | "TB" => {
                if let Some(on) = crate::cat::native::kenwood::codec::parse_split_resp_for_model(
                    self.family(),
                    &frame.raw,
                ) {
                    // `TB` podaje split wprost, a `FT` (TS-590S/SG) samo VFO nadawcze.
                    let split = if self.family().uses_om() {
                        on
                    } else {
                        on != self.state.on_vfo_b()
                    };
                    self.state.note_split(split);
                }
            }
            "PC" => {
                if let Some(w) = KenwoodCat::parse_power_resp(&frame.raw) {
                    self.state.rf_power_watts = w;
                }
            }
            "IF" => {
                // `IF` jest udokumentowany wyłącznie w dokumencie TS-590S/TS-590SG; dla pozostałych
                // modeli ramka nie jest interpretowana (brak dokumentu = brak zgadywania).
                if self.documents_status_read()
                    && let Some(info) = KenwoodIfInfo::parse(&frame.raw)
                {
                    self.vfos.set(info.vfo_b, info.frequency_hz);
                    self.state.mode = info.mode.to_string();
                    self.ptt_frame_seen = true;
                    self.state.ptt = info.tx;
                    self.confirmed_ptt = info.tx;
                    if !info.tx {
                        self.ptt_commanded = false;
                    }
                    self.state.note_vfo(info.vfo_b);
                    self.state.note_split(info.split);
                    self.state.rit_hz = if info.rit_on { info.rit_offset_hz } else { 0 };
                    self.state.xit_hz = if info.xit_on { info.rit_offset_hz } else { 0 };
                }
            }
            _ => {}
        }
        self.state.show_vfos(self.vfos);
    }

    /// Emisja jest podawana dla VFO odbiorczego, więc po jego zmianie trzeba ją przeczytać.
    fn note_vfo(&mut self, vfo_b: bool) {
        if !self.state.vfo.is_empty() && vfo_b != self.state.on_vfo_b() {
            self.state.mode.clear();
        }
        self.state.note_vfo(vfo_b);
    }

    /// Czy emisję wskazanego VFO niesie `OM1` (TS-990S: pasmo SUB), a nie `OM0`.
    fn mode_side(&self, vfo_b: bool) -> bool {
        vfo_b && self.family() == KenwoodFamily::Ts990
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
        let cmd = KenwoodCat::set_freq_cmd(vfo_b, hz);
        let prefix = if vfo_b { "FB" } else { "FA" };
        self.set_and_confirm(&cmd, prefix, |answer| {
            KenwoodCat::parse_freq_resp(answer).is_some_and(|(_, read)| same_frequency(read, hz))
        })
        .await
    }

    /// Ustawia emisję: na TS-990S wskazanego pasma, w pozostałych modelach bieżącego VFO.
    async fn set_vfo_mode(&mut self, vfo_b: bool, mode: &str) -> Result<(), RigError> {
        let family = self.family();
        let Some(cmd) = crate::cat::native::kenwood::codec::set_mode_cmd_for_model(family, mode)
        else {
            return Err(RigError::Protocol {
                detail: format!("unsupported mode: {mode}"),
            });
        };
        let (cmd, expected) = if self.mode_side(vfo_b) {
            (cmd.replacen("OM0", "OM1", 1), "OM1")
        } else if family.uses_om() {
            (cmd, "OM")
        } else {
            (cmd, "MD")
        };
        self.set_and_confirm(&cmd, expected, |answer| answer == cmd)
            .await
    }

    async fn select_vfo(&mut self, vfo_b: bool) -> Result<(), RigError> {
        let (cmd, prefix) = match (self.family(), vfo_b) {
            (KenwoodFamily::Ts990, true) => ("CB1;", "CB"),
            (KenwoodFamily::Ts990, false) => ("CB0;", "CB"),
            (_, true) => ("FR1;", "FR"),
            (_, false) => ("FR0;", "FR"),
        };
        self.set_and_confirm(cmd, prefix, |answer| answer == cmd)
            .await
    }

    async fn switch_split(&mut self, enabled: bool) -> Result<(), RigError> {
        let family = self.family();
        let on_b = self.receiving_on_b().await?;
        let cmd =
            crate::cat::native::kenwood::codec::set_split_cmd_for_model(family, enabled, !on_b);
        let expected = if family.uses_om() { "TB" } else { "FT" };
        self.set_and_confirm(cmd, expected, |answer| answer == cmd)
            .await
    }

    /// Przed włączeniem splitu VFO nadawcze dostaje emisję odbiorczego (`v1.6.0` 7A). TS-590 i
    /// TS-890S ustawiają emisję tylko bieżącego VFO, więc radio przechodzi na chwilę na drugie,
    /// przy wyłączonym splicie.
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
        let on_b = self.state.on_vfo_b();
        if self.family() == KenwoodFamily::Ts990 {
            self.set_vfo_mode(!on_b, &mode).await?;
        } else {
            if self.state.split_enabled {
                self.switch_split(false).await?;
            }
            self.select_vfo(!on_b).await?;
            // Na nowym VFO `FT` zostaje przy starym: wyłącz split także tam.
            self.switch_split(false).await?;
            let set = self.set_vfo_mode(!on_b, &mode).await;
            self.select_vfo(on_b).await?;
            self.state.mode.clone_from(&mode);
            self.switch_split(false).await?;
            set?;
        }
        self.switch_split(true).await
    }

    /// W splicie emisja trafia najpierw na VFO nadawcze.
    async fn set_mode(&mut self, mode: &str) -> Result<(), RigError> {
        let on_b = self.receiving_on_b().await?;
        if !self.state.split_enabled {
            return self.set_vfo_mode(on_b, mode).await;
        }
        if self.family() == KenwoodFamily::Ts990 {
            let (read, prefix) = if on_b {
                ("OM0;", "OM0")
            } else {
                ("OM1;", "OM1")
            };
            let before = self.roundtrip_command(read, prefix).await?.raw;
            self.set_vfo_mode(!on_b, mode).await?;
            let Err(error) = self.set_vfo_mode(on_b, mode).await else {
                return Ok(());
            };
            // Odbiór został przy starej emisji, więc nadawanie też do niej wraca.
            let back = self.set_and_confirm(&before, prefix, |answer| answer == before);
            if back.await.is_ok() {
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

    /// Czyta to, czego radio jeszcze nie podało w tej sesji: Auto Information mówi tylko o
    /// zmianach (`v1.6.0` 7A). Odmowa zostawia wartość nieznaną do następnego cyklu.
    async fn read_unknown(&mut self) -> Result<(), RigError> {
        let family = self.family();
        if self.documents_status_read() && self.state.mode.is_empty() {
            let status = self.roundtrip_command("IF;", "IF").await;
            self.health.optional(status)?;
        }
        let vfo = if family == KenwoodFamily::Ts990 {
            ("CB;", "CB")
        } else {
            ("FR;", "FR")
        };
        let split = if family.uses_om() {
            ("TB;", "TB")
        } else {
            ("FT;", "FT")
        };
        // Najpierw VFO: od niego zależy, czego dotyczą pozostałe pytania, a na TS-590S/SG split
        // to różnica między `FR` a `FT`.
        if self.state.vfo.is_empty() {
            let reply = self.ask(vfo.0, vfo.1, OPTIONAL_READ_TIMEOUT).await;
            let refused = matches!(reply, Err(RigError::Protocol { .. }));
            self.health.optional(reply)?;
            if refused && self.profile.model_id == CUSTOM_KENWOOD_PROFILE {
                // Model spoza listy może nie mieć wyboru VFO.
                self.state.note_vfo(false);
                self.state.show_vfos(self.vfos);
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
            if self.mode_side(on_b) {
                self.read_optional("OM1;", "OM1").await?;
            } else {
                let read = crate::cat::native::kenwood::codec::read_mode_cmd_for_model(family);
                self.read_optional(read, read.get(..2).unwrap_or(read))
                    .await?;
            }
        }
        if !self.state.split_known() && !self.state.vfo.is_empty() {
            self.read_optional(split.0, split.1).await?;
        }
        if self.state.split_enabled && self.vfos.get(!on_b) == 0 {
            self.read_vfo_frequency(!on_b).await?;
        }
        Ok(())
    }

    async fn read_vfo_frequency(&mut self, vfo_b: bool) -> Result<(), RigError> {
        let prefix = if vfo_b { "FB" } else { "FA" };
        self.read_optional(KenwoodCat::read_freq_cmd(vfo_b), prefix)
            .await
    }

    async fn read_optional(&mut self, read: &str, prefix: &str) -> Result<(), RigError> {
        let reply = self.ask(read, prefix, OPTIONAL_READ_TIMEOUT).await;
        self.health.optional(reply).map(|_| ())
    }

    /// Ustawia wartość i sprawdza ją w odpowiedzi radia: stan programu pochodzi z radia, a nie
    /// z żądania. Odmowa i stara wartość to błąd.
    async fn set_and_confirm(
        &mut self,
        command: &str,
        prefix: &str,
        holds: impl Fn(&str) -> bool,
    ) -> Result<(), RigError> {
        let mut answer = self.roundtrip_command(command, prefix).await?.raw;
        for _ in 1..READ_BACK_TRIES {
            if holds(&answer) {
                return Ok(());
            }
            tokio::time::sleep(READ_BACK_PAUSE).await;
            let read = getter(prefix).unwrap_or(command);
            answer = self.roundtrip_command(read, prefix).await?.raw;
        }
        if holds(&answer) {
            return Ok(());
        }
        Err(RigError::Protocol {
            detail: format!("Kenwood radio did not follow '{command}': it reports '{answer}'"),
        })
    }

    /// RIT (`RT`) albo XIT (`XT`). Przełącznik jest sprawdzany odczytem; przesunięcie tylko tam,
    /// gdzie model ma `IF;`.
    async fn set_clarifier(&mut self, switch: &str, hz: i32) -> Result<(), RigError> {
        let hz = hz.clamp(-9999, 9999);
        let command = format!("{switch}{};", u8::from(hz != 0));
        self.set_and_confirm(&command, switch, |answer| answer == command)
            .await?;
        let endpoint = self.endpoint_name();
        let utf16 = lan_is_utf16(self.lan_config.as_ref());
        for offset in KenwoodCat::set_rit_offset_cmds(hz) {
            let transport = self.transport.as_mut().ok_or(RigError::NotConnected)?;
            transport
                .write_command(&encode_wire(utf16, &offset))
                .await
                .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &endpoint))?;
        }
        if self.documents_status_read() {
            return self
                .set_and_confirm("IF;", "IF", |answer| {
                    KenwoodIfInfo::parse(answer).is_some_and(|info| {
                        let on = if switch == "RT" {
                            info.rit_on
                        } else {
                            info.xit_on
                        };
                        on == (hz != 0) && (hz == 0 || info.rit_offset_hz == hz)
                    })
                })
                .await;
        }
        // Odmowa przychodzi zaraz po poleceniu.
        self.drain_incoming().await?;
        if switch == "RT" {
            self.state.rit_hz = hz;
        } else {
            self.state.xit_hz = hz;
        }
        Ok(())
    }

    /// Odbiera oczekujące w buforze lub na łączu ramki (nieblokująco lub z krótkim timeoutem).
    async fn drain_incoming(&mut self) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        let mut frames = Vec::new();

        if let Some(transport) = self.transport.as_mut() {
            // 1. Zdekoduj wszystkie kompletne ramki już obecne w buforze transportu
            loop {
                match decode_wire(
                    &self.codec,
                    lan_is_utf16(self.lan_config.as_ref()),
                    transport.buffer(),
                ) {
                    Ok(Some((frame, consumed))) => {
                        transport.consume(consumed);
                        if !frame.command.is_empty()
                            && !is_late_reply(
                                transport,
                                lan_is_utf16(self.lan_config.as_ref()),
                                &frame,
                            )
                        {
                            frames.push(frame);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        transport.clear_buffer();
                        return Err(RigError::Protocol {
                            detail: format!("Kenwood decode error: {e}"),
                        });
                    }
                }
            }

            // 2. Spróbuj pobrać kolejny pakiet z krótkim timeoutem (50 ms)
            let read_future = transport.read_chunk();
            if let Ok(res) = tokio::time::timeout(Duration::from_millis(50), read_future).await {
                match res {
                    Ok(_) => {
                        while let Ok(Some((frame, consumed))) = decode_wire(
                            &self.codec,
                            lan_is_utf16(self.lan_config.as_ref()),
                            transport.buffer(),
                        ) {
                            transport.consume(consumed);
                            if !frame.command.is_empty()
                                && !is_late_reply(
                                    transport,
                                    lan_is_utf16(self.lan_config.as_ref()),
                                    &frame,
                                )
                            {
                                frames.push(frame);
                            }
                        }
                    }
                    Err(crate::cat::native::transport::TransportError::Closed) => {
                        return Err(RigError::NotConnected);
                    }
                    Err(e) => {
                        return Err(e.to_rig_error(CatBackendKind::Kenwood, &endpoint));
                    }
                }
            }
        } else {
            return Err(RigError::NotConnected);
        }

        for frame in frames {
            if let Some(error) = Self::documented_error(&frame) {
                return Err(error);
            }
            self.handle_incoming_frame(&frame);
        }

        Ok(())
    }

    /// Wysyła komendę i oczekuje na odpowiedź o zadanym prefiksie (np. "FA", "MD", "TX", "IF").
    async fn roundtrip_command(
        &mut self,
        cmd: &str,
        expected_cmd: &str,
    ) -> Result<KenwoodFrame, RigError> {
        self.ask(cmd, expected_cmd, Duration::from_millis(1500))
            .await
    }

    async fn ask(
        &mut self,
        cmd: &str,
        expected_cmd: &str,
        timeout_duration: Duration,
    ) -> Result<KenwoodFrame, RigError> {
        let endpoint = self.endpoint_name();
        let encoded = encode_wire(lan_is_utf16(self.lan_config.as_ref()), cmd);

        let Some(transport) = self.transport.as_mut() else {
            return Err(RigError::NotConnected);
        };

        transport
            .write_question(expected_cmd, &encoded)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &endpoint))?;

        let start = tokio::time::Instant::now();
        let mut verification_sent = false;

        loop {
            if start.elapsed() >= timeout_duration {
                return Err(RigError::Timeout {
                    endpoint,
                    operation: "command_roundtrip",
                });
            }

            // Jeśli minęło 150 ms i nie ma jeszcze odpowiedzi (np. brak echa AI2 przy setterze),
            // wyślij zapytanie weryfikujące, aby nie blokować kolejki na pełne 1500 ms.
            let repeat = self
                .transport
                .as_mut()
                .is_some_and(|transport| transport.replies.take_repeat());
            if repeat || (!verification_sent && start.elapsed() >= Duration::from_millis(150)) {
                let query = match expected_cmd {
                    // Same odczyty: powtórka tylko po pominięciu spóźnionej odpowiedzi.
                    "IF" | "SM" | "ID" => repeat.then_some(cmd),
                    prefix => getter(prefix),
                };
                if let Some(query) = query
                    && let Some(transport) = self.transport.as_mut()
                {
                    let bytes = encode_wire(lan_is_utf16(self.lan_config.as_ref()), query);
                    let _ = transport.write_all(&bytes).await;
                }
                verification_sent = true;
            }

            let mut matched_frame = None;
            let mut frames_to_apply = Vec::new();

            {
                let Some(transport) = self.transport.as_mut() else {
                    return Err(RigError::NotConnected);
                };

                match decode_wire(
                    &self.codec,
                    lan_is_utf16(self.lan_config.as_ref()),
                    transport.buffer(),
                ) {
                    Ok(Some((frame, consumed))) => {
                        transport.consume(consumed);
                        if !frame.command.is_empty()
                            && !is_late_reply(
                                transport,
                                lan_is_utf16(self.lan_config.as_ref()),
                                &frame,
                            )
                        {
                            // Udokumentowany komunikat błędu (`?;`, `E;`, `O;`) przerywa operację
                            // natychmiast — bez retry i bez fałszywego sukcesu.
                            if let Some(error) = Self::documented_error(&frame) {
                                return Err(error);
                            }
                            if frame.command == expected_cmd
                                || (matches!(expected_cmd, "OM0" | "OM1")
                                    && frame.raw.starts_with(expected_cmd))
                            {
                                matched_frame = Some(frame.clone());
                            }
                            frames_to_apply.push(frame);
                        }
                    }
                    Ok(None) => {
                        let remaining = timeout_duration.saturating_sub(start.elapsed());
                        let wait_for = if verification_sent {
                            remaining
                        } else {
                            Duration::from_millis(150)
                                .saturating_sub(start.elapsed())
                                .min(remaining)
                        };
                        let repeat_at = transport.replies.repeat_at();
                        let wait_for = repeat_at.map_or(wait_for, |at| {
                            wait_for.min(at.saturating_duration_since(tokio::time::Instant::now()))
                        });
                        let read_fut = transport.read_chunk();
                        match tokio::time::timeout(wait_for, read_fut).await {
                            Ok(Ok(_)) => {}
                            Ok(Err(e)) => {
                                return Err(e.to_rig_error(CatBackendKind::Kenwood, &endpoint));
                            }
                            Err(_) if repeat_at.is_some() && start.elapsed() < timeout_duration => {
                                // Następna iteracja powtórzy odczyt.
                            }
                            Err(_) if !verification_sent && start.elapsed() < timeout_duration => {
                                // Okno 150 ms na echo AI2 minęło; następna iteracja wyśle zapytanie weryfikujące.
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
                            detail: format!("Kenwood codec error during roundtrip: {e}"),
                        });
                    }
                }
            }

            for frame in frames_to_apply {
                self.handle_incoming_frame(&frame);
            }

            if let Some(frame) = matched_frame {
                return Ok(frame);
            }
        }
    }

    /// Wysyła **udokumentowaną** komendę PTT (`TX;` / `RX;`) i próbuje potwierdzić stan wyłącznie
    /// kanałem, który dokumentuje dany model.
    ///
    /// * Modele z udokumentowanym `IF;` (TS-590S/TS-590SG): po 150 ms wysyłany jest `IF;`, a wynik
    ///   jest potwierdzony tylko wtedy, gdy `P8` odpowiada żądanemu stanowi. Brak odpowiedzi =
    ///   `Timeout` (fail-closed).
    /// * Modele bez `IF;` (TS-890S/TS-990S): jedynym udokumentowanym kanałem jest odpowiedź Auto
    ///   Information (`TX P1;` / `RX;`). Po jej otrzymaniu stan jest potwierdzony; po upływie okna
    ///   komenda jest uznana za **wysłaną**, ale stan pozostaje **niepotwierdzony** (`Ok(false)`).
    ///
    /// Zwraca `Ok(true)` tylko dla potwierdzonego stanu. Nigdy nie ponawia komendy PTT.
    async fn write_ptt_command(
        &mut self,
        command: &str,
        status_read: Option<&'static str>,
        requested: bool,
    ) -> Result<bool, RigError> {
        let endpoint = self.endpoint_name();
        let encoded = encode_wire(lan_is_utf16(self.lan_config.as_ref()), command);
        let status_command = status_read.map(|wire| wire.trim_end_matches(';'));

        let Some(transport) = self.transport.as_mut() else {
            return Err(RigError::NotConnected);
        };
        // Ramka PTT odebrana przed tym poleceniem nie jest jego potwierdzeniem.
        self.ptt_frame_seen = false;
        transport
            .write_command(&encoded)
            .await
            .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &endpoint))?;

        let window = if status_command.is_some() {
            PTT_STATUS_TIMEOUT
        } else {
            PTT_AI_ANSWER_WINDOW
        };
        let start = tokio::time::Instant::now();
        let mut status_query_sent = false;

        loop {
            // 1. Przetwórz wszystkie kompletne ramki obecne w buforze.
            let mut frames = Vec::new();
            {
                let Some(transport) = self.transport.as_mut() else {
                    return Err(RigError::NotConnected);
                };
                loop {
                    match decode_wire(
                        &self.codec,
                        lan_is_utf16(self.lan_config.as_ref()),
                        transport.buffer(),
                    ) {
                        Ok(Some((frame, consumed))) => {
                            transport.consume(consumed);
                            if !frame.command.is_empty()
                                && !is_late_reply(
                                    transport,
                                    lan_is_utf16(self.lan_config.as_ref()),
                                    &frame,
                                )
                            {
                                frames.push(frame);
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            transport.clear_buffer();
                            return Err(RigError::Protocol {
                                detail: format!("Kenwood decode error during PTT: {e}"),
                            });
                        }
                    }
                }
            }

            for frame in frames {
                if let Some(error) = Self::documented_error(&frame) {
                    // Udokumentowane odrzucenie komendy — natychmiastowy błąd, bez retry.
                    self.handle_incoming_frame(&frame);
                    return Err(error);
                }
                // Potwierdza tylko odczytana wartość, nigdy sama nazwa ramki (CAT-018).
                if KenwoodCat::parse_ptt_resp(&frame.raw) == Some(requested) {
                    self.handle_incoming_frame(&frame);
                    return Ok(true);
                }
                if status_command.is_some_and(|command| frame.command == command)
                    && let Some(info) = KenwoodIfInfo::parse(&frame.raw)
                {
                    if info.tx == requested {
                        self.handle_incoming_frame(&frame);
                        return Ok(true);
                    }
                    // Niezgodny odczyt statusu nie jest potwierdzeniem — kontynuuj do deadline.
                    continue;
                }
                self.handle_incoming_frame(&frame);
            }

            // 2. Po 150 ms wyślij udokumentowany odczyt statusu (tylko gdy model go definiuje).
            // Po pominięciu spóźnionej odpowiedzi odczyt jest powtarzany.
            if let (Some(read), Some(transport)) = (status_read, self.transport.as_mut()) {
                let query = encode_wire(lan_is_utf16(self.lan_config.as_ref()), read);
                if !status_query_sent && start.elapsed() >= PTT_STATUS_QUERY_DELAY {
                    let prefix = read.trim_end_matches(';');
                    let _ = transport.write_question(prefix, &query).await;
                    status_query_sent = true;
                } else if transport.replies.take_repeat() {
                    let _ = transport.write_all(&query).await;
                }
            }

            // 3. Upłynął limit czasu.
            if start.elapsed() >= window {
                if status_command.is_some() {
                    return Err(RigError::Timeout {
                        endpoint,
                        operation: "ptt_status_read",
                    });
                }
                // Komenda została zapisana; stan pozostaje niepotwierdzony.
                return Ok(false);
            }

            // 4. Czekaj na kolejne bajty z łącza.
            //
            // Gdy model dokumentuje odczyt statusu i nie został on jeszcze wysłany, oczekiwanie
            // jest skrócone do chwili `PTT_STATUS_QUERY_DELAY`, aby odczyt statusu został wysłany
            // mimo braku jakiejkolwiek ramki z transceivera.
            let remaining = window.saturating_sub(start.elapsed());
            let slice = if !status_query_sent && status_command.is_some() {
                let until_query = PTT_STATUS_QUERY_DELAY.saturating_sub(start.elapsed());
                remaining.min(until_query.max(Duration::from_millis(1)))
            } else {
                remaining
            };
            let Some(transport) = self.transport.as_mut() else {
                return Err(RigError::NotConnected);
            };
            let slice = transport.replies.repeat_at().map_or(slice, |at| {
                slice.min(at.saturating_duration_since(tokio::time::Instant::now()))
            });
            // Trzy warianty "brak nowych danych" (poprawny odczyt, limit transportu, wycinek czasu)
            // mają świadomie identyczne zachowanie: pętla sprawdza własny limit `window`.
            #[allow(clippy::match_same_arms)]
            match tokio::time::timeout(slice, transport.read_chunk()).await {
                Ok(Ok(_)) => {}
                Ok(Err(TransportError::Closed)) => return Err(RigError::NotConnected),
                Ok(Err(e)) => {
                    if !matches!(e, TransportError::Timeout { .. }) {
                        return Err(e.to_rig_error(CatBackendKind::Kenwood, &endpoint));
                    }
                }
                Err(_) => {}
            }
        }
    }

    /// Wykonuje `SetPtt` zgodnie z udokumentowanym kontraktem modelu.
    ///
    /// Kontrakt bezpieczeństwa:
    /// - komenda jest wysyłana dokładnie raz (brak retry PTT ON),
    /// - `state.ptt`/`confirmed_ptt` ustawiane są **wyłącznie** po udokumentowanym potwierdzeniu,
    /// - samo powodzenie zapisu nigdy nie jest raportowane jako potwierdzony TX,
    /// - po przyjętej komendzie `TX;` obowiązek bezpiecznego `RX;` przy rozłączeniu pozostaje
    ///   (`ptt_commanded`), nawet gdy stan jest niepotwierdzony,
    /// - `RX;` bez potwierdzenia (albo z błędem) nie kasuje ani stanu, ani tego obowiązku
    ///   (`10B.1g`, `F-HIGH-04`).
    async fn execute_set_ptt(&mut self, ptt: bool) -> Result<(), RigError> {
        // Model bez oficjalnego dokumentu jest odrzucany **przed** jakimkolwiek zapisem.
        let contract = self.ptt_contract()?;
        if self.transport.is_none() {
            return Err(RigError::NotConnected);
        }
        let command = if ptt {
            // Emisje danych wymagają `TX1;` (nadawanie z wejścia DATA), nie `TX;` z mikrofonu.
            let mode = self.state.mode.to_ascii_uppercase();
            if mode.starts_with("DATA")
                || mode.contains("PSK")
                || mode.contains("RTTY")
                || mode.contains("FT8")
                || mode.contains("FT4")
                || mode.contains("JS8")
                || mode.contains("DIGI")
                || mode.contains("FSK")
            {
                "TX1;"
            } else {
                contract.ptt_on
            }
        } else {
            contract.ptt_off
        };

        // Zamiar nadawania jest rejestrowany **przed** zapisem komendy: nawet przerwanie
        // (cancellation) w połowie zapisu pozostawia obowiązek bezpiecznego `RX;` przy rozłączeniu.
        if ptt {
            self.ptt_commanded = true;
        }

        let outcome = self
            .write_ptt_command(command, contract.status_read, ptt)
            .await;

        match outcome {
            Ok(confirmed) => {
                if ptt {
                    // Komenda `TX;` została wysłana; bezpieczne RX; pozostaje obowiązkiem.
                    self.ptt_commanded = true;
                    if confirmed {
                        self.confirmed_ptt = true;
                        self.state.ptt = true;
                    }
                } else if confirmed {
                    self.ptt_commanded = false;
                    self.confirmed_ptt = false;
                    self.state.ptt = false;
                }
                Ok(())
            }
            Err(error) => {
                if ptt {
                    // Zapis mógł częściowo dotrzeć do transceivera — utrzymaj obowiązek RX;.
                    self.ptt_commanded = true;
                }
                Err(error)
            }
        }
    }

    /// Otwiera łącze i sprawdza, że radio odpowiada.
    async fn open_session(&mut self) -> Result<(), RigError> {
        let endpoint = self.endpoint_name();
        self.state.forget_readings();
        self.vfos = VfoPair::default();

        // 1. Inicjalizacja warstwy I/O
        if let Some(mock) = self.mock_stream.take() {
            if let Some(ref lan_cfg) = self.lan_config {
                let lan =
                    KenwoodLanTransport::from_stream_tapped(mock, lan_cfg, self.frame_tap.clone())
                        .await?;
                self.transport = Some(lan.into_framed());
            } else {
                let framed = AsyncFramedTransport::from_stream(
                    mock,
                    1024,
                    Duration::from_millis(1000),
                    Duration::from_millis(1000),
                );
                self.transport = Some((framed).with_frame_tap(self.frame_tap.clone()));
            }
        } else if let Some(ref lan_cfg) = self.lan_config {
            let lan = KenwoodLanTransport::connect_tapped(lan_cfg, self.frame_tap.clone()).await?;
            self.transport = Some(lan.into_framed());
        } else if let Some(ref serial_cfg) = self.serial_config {
            let stream = open_serial_stream(serial_cfg)
                .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &endpoint))?;
            let framed = AsyncFramedTransport::from_stream(
                Box::new(stream) as Box<dyn AsyncReaderWriter>,
                serial_cfg.max_buffer_size,
                serial_cfg.read_timeout,
                serial_cfg.write_timeout,
            );
            self.transport = Some((framed).with_frame_tap(self.frame_tap.clone()));
        } else {
            return Err(RigError::Connect {
                endpoint,
                detail: "missing transport configuration".to_string(),
            });
        }

        // 2. Rygorystyczny test obecności radia (Probe) — wyłącznie komendy bezpieczne READ-ONLY!
        // Zakaz jakiegokolwiek załączania PTT podczas connect/probe!
        // `IF;` jest udokumentowany tylko dla TS-590S/TS-590SG; fallback używa `ID;`
        // (udokumentowany dla wszystkich czterech obsługiwanych modeli).
        let probe_res = self
            .roundtrip_command(KenwoodCat::read_freq_cmd(false), "FA")
            .await;
        if probe_res.is_err() {
            let _ = self
                .roundtrip_command(KenwoodCat::read_id_cmd(), "ID")
                .await?;
        }

        // 3. Włączenie Auto Information (AI2) jeśli profil wspiera transceive_broadcast
        if self.profile.extended_capabilities.transceive_broadcast {
            let ai_cmd = KenwoodCat::set_ai_cmd(2);
            let reply = self.roundtrip_command(&ai_cmd, "AI").await;
            self.ai_active = reply.is_ok_and(|frame| frame.raw == ai_cmd);
        }

        self.confirmed_ptt = false;
        self.ptt_commanded = false;
        self.ptt_frame_seen = false;
        self.ptt_read_in_poll = false;
        self.state.ptt = false;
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

impl RigBackend for KenwoodBackend {
    fn attach_frame_tap(&mut self, tap: FrameTap) {
        let tap = tap.with_encoding(FrameEncoding::Text);
        if let Some(transport) = self.transport.as_mut() {
            transport.set_frame_tap(Some(tap.clone()));
        }
        self.frame_tap = Some(tap);
    }

    fn kind(&self) -> CatBackendKind {
        CatBackendKind::Kenwood
    }

    fn capabilities(&self) -> RigCapabilities {
        self.profile.capabilities
    }

    fn max_power_watts(&self) -> Option<f32> {
        self.profile
            .capabilities
            .power
            .then(|| f32::from(self.family().max_power_watts()))
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
        Box::pin(async move {
            if self.transport.is_some() && self.state.connected {
                return Ok(());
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
            self.ptt_read_in_poll = false;
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            // Odbierz wszelkie asynchroniczne powiadomienia AI obecne w buforze. Zerwane łącze jest
            // błędem odczytu: przy włączonym AI albo modelu bez `IF;` nic innego go nie zauważy.
            match self.drain_incoming().await {
                Ok(()) => {}
                // Zaległa odmowa nie dotyczy tego odczytu.
                Err(RigError::Protocol { detail }) => log::debug!("CAT Kenwood: {detail}"),
                Err(error) => {
                    self.state.connected = false;
                    return Err(error);
                }
            }
            self.health.start();

            let contract = KenwoodPttContract::for_model(self.profile.model_id);

            // `IF;` wolno wysłać wyłącznie modelom, których dokument go definiuje.
            if !self.ai_active
                && let Some(status_read) = contract.and_then(|contract| contract.status_read)
            {
                let status_cmd = status_read.trim_end_matches(';');
                let _ = self.roundtrip_command(status_read, status_cmd).await?;
            } else if !self.ai_active {
                // Bez powiadomień i bez `IF;` każda wartość ma własny odczyt.
                self.roundtrip_command("FA;", "FA").await?;
                self.state.mode.clear();
                self.state.vfo.clear();
                self.state.tx_vfo.clear();
            }
            if !self.ai_active {
                // `IF;` i `FA;` podają jedno VFO; drugie mogło się zmienić między cyklami.
                self.vfos.set(!self.state.on_vfo_b(), 0);
            }
            self.read_unknown().await?;

            // S-Meter jest miernikiem analogowym i nie jest rozsyłany samorzutnie przez AI.
            // Formularz parametru jest modelowy (`SM0;` dla TS-590S/SG/990S, `SM;` dla TS-890S).
            let mut metered = false;
            if self.profile.capabilities.s_meter
                && let Some(smeter_read) = contract.and_then(|contract| contract.smeter_read)
            {
                let meter = self.roundtrip_command(smeter_read, "SM").await;
                metered = if self.ai_active {
                    // Jedyne pytanie cyklu: bez odpowiedzi nie wiadomo, czy radio jeszcze jest.
                    self.health.required(meter)?.is_some()
                } else {
                    self.health.optional(meter)?.is_some()
                };
            }
            // Radio, które odmawia miernika, jest zdrowe, jeżeli podaje częstotliwość.
            if self.ai_active && !metered {
                let alive = self.roundtrip_command("FA;", "FA").await;
                self.health.required(alive)?;
            }
            self.health.finish()?;

            self.state.connected = true;
            self.ptt_read_in_poll = std::mem::take(&mut self.ptt_frame_seen);
            Ok(self.state.clone())
        })
    }

    fn ptt_reading_fresh(&self) -> bool {
        self.ptt_read_in_poll
    }

    /// Samo PTT: ramka odebrana po ostatnim `TX;`/`RX;` albo `IF;` (TS-590S/SG). Modele bez
    /// udokumentowanego odczytu zostają przy ramkach Auto Information.
    fn verify_ptt(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
        Box::pin(async move {
            self.ptt_read_in_poll = false;
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }
            if !self.ptt_frame_seen {
                let contract = KenwoodPttContract::for_model(self.profile.model_id);
                if let Some(read) = contract.and_then(|contract| contract.status_read) {
                    self.roundtrip_command(read, read.trim_end_matches(';'))
                        .await?;
                } else {
                    self.drain_incoming().await?;
                }
            }
            self.ptt_read_in_poll = std::mem::take(&mut self.ptt_frame_seen);
            Ok(self.state.clone())
        })
    }

    fn execute<'a>(&'a mut self, command: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
        Box::pin(async move {
            if self.transport.is_none() {
                return Err(RigError::NotConnected);
            }

            match command {
                RigCommand::ShowSpot(_) | RigCommand::ClearSpots => Err(RigError::Unsupported {
                    backend: CatBackendKind::Kenwood,
                    command: "ShowSpot",
                }),
                RigCommand::SendCw(_) | RigCommand::StopCw | RigCommand::SetCwSpeed(_) => {
                    Err(RigError::Unsupported {
                        backend: CatBackendKind::Kenwood,
                        command: "SendCw",
                    })
                }
                RigCommand::SetFrequency(hz) => {
                    let on_b = self.receiving_on_b().await?;
                    self.set_vfo_frequency(on_b, *hz).await
                }
                RigCommand::SetMode {
                    mode,
                    passband_hz: _,
                } => self.set_mode(mode).await,
                RigCommand::SetPtt(ptt) => {
                    // BEZPIECZEŃSTWO PTT:
                    // SetPtt(true) NIE MOŻE być ponawiane w przypadku błędu/timeoutu!
                    // Komenda i kanał potwierdzenia pochodzą z udokumentowanego kontraktu modelu.
                    self.execute_set_ptt(*ptt).await
                }
                RigCommand::SetSplit { enabled, .. } => self.set_split(*enabled).await,
                RigCommand::SetSplitFrequency(hz) => {
                    let on_b = self.receiving_on_b().await?;
                    self.set_vfo_frequency(!on_b, *hz).await
                }
                RigCommand::SwapVfo => Err(RigError::Unsupported {
                    backend: CatBackendKind::Kenwood,
                    command: "SwapVfo",
                }),
                RigCommand::SetVfo(vfo) => {
                    let vfo_b = vfo_choice(vfo).ok_or(RigError::Unsupported {
                        backend: CatBackendKind::Kenwood,
                        command: "SetVfo",
                    })?;
                    self.select_vfo(vfo_b).await?;
                    // Wybór VFO może zmienić także VFO nadawcze.
                    self.state.tx_vfo.clear();
                    self.read_unknown().await
                }
                RigCommand::SetPower(watts) => {
                    let family = self.family();
                    let is_am = self.state.mode.to_ascii_uppercase().starts_with("AM");
                    let max = if is_am {
                        family.max_am_power_watts()
                    } else {
                        family.max_power_watts()
                    };
                    let requested = watts.round() as i32;
                    if requested < 5 {
                        return Err(RigError::Protocol {
                            detail: format!(
                                "power {requested} W is below the documented minimum of 5 W"
                            ),
                        });
                    }
                    let limited = requested.min(max as i32) as f32;
                    let cmd = KenwoodCat::set_power_cmd(limited);
                    self.set_and_confirm(&cmd, "PC", |answer| {
                        KenwoodCat::parse_power_resp(answer) == Some(limited)
                    })
                    .await
                }
                RigCommand::SetRit(hz) => self.set_clarifier("RT", *hz).await,
                RigCommand::SetXit(hz) => self.set_clarifier("XT", *hz).await,
                RigCommand::SetPassband(_) => {
                    // Szerokość filtru w Kenwood zależy od trybu i ustawień DSP (FW/SH/SL);
                    // backend jej nie ustawia, więc nie udaje sukcesu.
                    Err(RigError::Unsupported {
                        backend: CatBackendKind::Kenwood,
                        command: "SetPassband",
                    })
                }
            }
        })
    }

    fn disconnect(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // BEZPIECZEŃSTWO PTT:
            // Jeśli radio było w stanie nadawania **lub** przyjęło udokumentowaną komendę `TX;`
            // (stan niepotwierdzony), wykonaj jedną bezpieczną próbę przejścia na odbiór (`RX;`).
            // `RX;` jest udokumentowaną, idempotentną komendą; próba jest pojedyncza i ograniczona
            // czasowo, a jej wynik nie jest raportowany jako potwierdzenie fizycznego RX.
            if self.confirmed_ptt || self.ptt_commanded {
                if let Some(transport) = self.transport.as_mut() {
                    let rx_bytes = KenwoodCat::set_ptt_cmd(false);
                    let _ = tokio::time::timeout(
                        Duration::from_millis(200),
                        transport.write_command(&encode_wire(
                            lan_is_utf16(self.lan_config.as_ref()),
                            rx_bytes,
                        )),
                    )
                    .await;
                }
                self.confirmed_ptt = false;
                self.ptt_commanded = false;
                self.state.ptt = false;
            }

            // Zamknięcie transportu KNS LAN lub portu szeregowego. KNS nie dokumentuje
            // komendy rozłączenia, więc zamykamy samo gniazdo.
            if let Some(mut transport) = self.transport.take() {
                transport.close().await;
            }

            self.ai_active = false;
            self.state.connected = false;
        })
    }

    fn probe(&mut self) -> BoxFuture<'_, Result<RigProbeResult, RigError>> {
        Box::pin(async move {
            let was_connected = self.transport.is_some();
            if !was_connected {
                let endpoint = self.endpoint_name();
                if let Some(mock) = self.mock_stream.take() {
                    let framed = AsyncFramedTransport::from_stream(
                        mock,
                        1024,
                        Duration::from_millis(1000),
                        Duration::from_millis(1000),
                    );
                    self.transport = Some((framed).with_frame_tap(self.frame_tap.clone()));
                } else if let Some(ref lan_cfg) = self.lan_config {
                    let lan = KenwoodLanTransport::connect_tapped(lan_cfg, self.frame_tap.clone())
                        .await?;
                    self.transport = Some(lan.into_framed());
                } else if let Some(ref serial_cfg) = self.serial_config {
                    let stream = open_serial_stream(serial_cfg)
                        .map_err(|e| e.to_rig_error(CatBackendKind::Kenwood, &endpoint))?;
                    let framed = AsyncFramedTransport::from_stream(
                        Box::new(stream) as Box<dyn AsyncReaderWriter>,
                        serial_cfg.max_buffer_size,
                        serial_cfg.read_timeout,
                        serial_cfg.write_timeout,
                    );
                    self.transport = Some((framed).with_frame_tap(self.frame_tap.clone()));
                } else {
                    return Err(RigError::Connect {
                        endpoint,
                        detail: "missing transport configuration".to_string(),
                    });
                }
            }

            // Bezpieczny odczyt `FA;` lub `ID;` — bez AI2! Bez PTT!
            // `IF;` nie jest używany: jest udokumentowany wyłącznie dla TS-590S/TS-590SG,
            // a `ID;` jest udokumentowany dla wszystkich czterech obsługiwanych modeli.
            let probe_res = self
                .roundtrip_command(KenwoodCat::read_freq_cmd(false), "FA")
                .await;
            if probe_res.is_err() {
                let _ = self
                    .roundtrip_command(KenwoodCat::read_id_cmd(), "ID")
                    .await?;
            }

            let mut state = self.state.clone();
            state.connected = true;
            state.ptt = false;
            if state.vfo.is_empty() {
                // Próba połączenia pyta tylko o `FA` i jej wynik nie trafia do QSO.
                state.frequency_hz = self.vfos.get(false);
            }

            if !was_connected {
                self.disconnect().await;
            }

            Ok(RigProbeResult {
                reachable: true,
                identity: Some(format!("Kenwood ({})", self.profile.name)),
                model: Some(self.profile.name.to_string()),
                firmware: None,
                capabilities: self.capabilities(),
                state: Some(state),
                safe_diagnostic: format!(
                    "Połączenie z Kenwood ({}) powiodło się",
                    self.profile.name
                ),
            })
        })
    }
}

/// Odczyt wartości o podanym przedrostku.
fn getter(prefix: &str) -> Option<&'static str> {
    Some(match prefix {
        "FA" => "FA;",
        "FB" => "FB;",
        "MD" => "MD;",
        "OM" | "OM0" => "OM0;",
        "OM1" => "OM1;",
        "PC" => "PC;",
        "RT" => "RT;",
        "XT" => "XT;",
        "FR" => "FR;",
        "FT" => "FT;",
        "TB" => "TB;",
        "CB" => "CB;",
        "AI" => "AI;",
        "IF" => "IF;",
        _ => return None,
    })
}

/// Czy ramka odpowiada na pytanie, na które nikt już nie czeka.
fn is_late_reply(
    transport: &mut AsyncFramedTransport<Box<dyn AsyncReaderWriter>>,
    utf16: bool,
    frame: &KenwoodFrame,
) -> bool {
    if transport.is_own_echo(&encode_wire(utf16, &frame.raw)) {
        return true;
    }
    if KenwoodBackend::documented_error(frame).is_some() {
        return transport.replies.refusal_is_late();
    }
    transport.replies.is_late(|prefix| frame.command == prefix)
}

/// Czy modelem łącza LAN jest TS-990S (UTF-16LE na całej sesji).
fn lan_is_utf16(config: Option<&KenwoodLanConfig>) -> bool {
    config
        .and_then(|cfg| cfg.model_id.as_deref())
        .is_some_and(|model| model.to_ascii_uppercase().contains("990"))
}

/// Koduje tekst komendy do postaci wymaganej przez łącze: UTF-16LE lub ASCII/UTF-8.
fn encode_wire(utf16: bool, text: &str) -> Vec<u8> {
    if utf16 {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    } else {
        text.as_bytes().to_vec()
    }
}

/// Dekoduje ramkę z bufora, czytając pary UTF-16LE dla TS-990S.
///
/// Nieparzysty bajt na końcu bufora jest cząstkowym znakiem TCP i pozostaje w buforze.
/// Zwrócona liczba bajtów do zużycia dotyczy surowego bufora.
fn decode_wire(
    codec: &KenwoodCodec,
    utf16: bool,
    buffer: &[u8],
) -> Result<Option<(KenwoodFrame, usize)>, KenwoodCodecError> {
    if !utf16 {
        return codec.decode_frame(buffer);
    }
    codec.decode_utf16le_frame(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::native::text_radio::{TextRadio, attach, lock};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    use crate::cat::native::registry::{KENWOOD_TS590S, KENWOOD_TS890S};

    #[tokio::test]
    async fn kenwood_backend_read_only_probe_no_ptt() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // 1. Probe: FA;
            let n = radio_io.read(&mut buf).await.unwrap();
            let query = std::str::from_utf8(&buf[..n]).unwrap();
            assert_eq!(query, "FA;");
            // Odpowiedź na probe
            radio_io.write_all(b"FA00014074000;").await.unwrap();

            // 2. Włączenie AI: AI2;
            let n = radio_io.read(&mut buf).await.unwrap();
            let query = std::str::from_utf8(&buf[..n]).unwrap();
            assert_eq!(query, "AI2;");
            radio_io.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.expect("connect");
        assert_eq!(backend.vfos.get(false), 14_074_000);
        // Radio nie powiedziało jeszcze, na którym VFO odbiera (`v1.6.0` 7C).
        assert_eq!(backend.current_state().frequency_hz, 0);
        assert!(!backend.current_state().ptt);
        assert!(backend.is_ai_active());
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_poll_reads_state() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 14_074_000);
        assert_eq!(state.s_meter_unit, "S9");

        // Gdy radio samo podaje zmiany, następny cykl pyta tylko o miernik.
        lock(&radio).forget_frames();
        backend.poll().await.expect("poll");
        assert_eq!(lock(&radio).asked, ["SM0;"]);
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_execute_set_frequency() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        lock(&radio).forget_frames();
        backend
            .execute(&RigCommand::SetFrequency(7_030_000))
            .await
            .expect("set freq");

        assert_eq!(backend.current_state().frequency_hz, 7_030_000);
        assert_eq!(lock(&radio).set, ["FA00007030000;"]);
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_execute_set_mode() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        lock(&radio).forget_frames();
        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 500,
            })
            .await
            .expect("set mode");

        assert_eq!(backend.current_state().mode, "CW");
        assert_eq!(lock(&radio).set, ["MD3;"]);
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_execute_set_ptt() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // Connect
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"FA00014074000;").await.unwrap();
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"AI2;").await.unwrap();

            // TX;
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(std::str::from_utf8(&buf[..n]).unwrap(), "TX;");
            radio_io.write_all(b"TX1;").await.unwrap();

            // RX;
            let n = radio_io.read(&mut buf).await.unwrap();
            assert_eq!(std::str::from_utf8(&buf[..n]).unwrap(), "RX;");
            radio_io.write_all(b"RX;").await.unwrap();
        });

        backend.connect().await.expect("connect");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("tx");
        assert!(backend.current_state().ptt);

        backend
            .execute(&RigCommand::SetPtt(false))
            .await
            .expect("rx");
        assert!(!backend.current_state().ptt);
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_timeout_handling() {
        let (client_io, _radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        // Brak odpowiedzi z radia symuluje timeout
        let res = backend.connect().await;
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn kenwood_backend_disconnect_idempotent() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"FA00014074000;").await.unwrap();
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.expect("connect");
        backend.disconnect().await;
        backend.disconnect().await; // Idempotentne
    }

    #[tokio::test]
    async fn kenwood_backend_no_ptt_during_probe() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(10);
        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let n = radio_io.read(&mut buf).await.unwrap();
            tx.send(buf[..n].to_vec()).await.unwrap();
            radio_io.write_all(b"FA00014074000;").await.unwrap();

            let n = radio_io.read(&mut buf).await.unwrap();
            tx.send(buf[..n].to_vec()).await.unwrap();
            radio_io.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.expect("connect");
        let chunk1 = rx.recv().await.unwrap();
        let chunk2 = rx.recv().await.unwrap();
        let s1 = std::str::from_utf8(&chunk1).unwrap();
        let s2 = std::str::from_utf8(&chunk2).unwrap();
        assert!(!s1.contains("TX"));
        assert!(!s2.contains("TX"));
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_ptt_true_not_retried_on_error() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // Connect
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"FA00014074000;").await.unwrap();
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"AI2;").await.unwrap();

            // Radio odbiera TX;, ale nie odpowiada (lub odpowiada błędem)
            let _ = radio_io.read(&mut buf).await.unwrap();
            // Brak odpowiedzi
        });

        backend.connect().await.expect("connect");
        let res = backend.execute(&RigCommand::SetPtt(true)).await;
        // Musi zgłosić natychmiastowy błąd, brak retry
        assert!(res.is_err());
        assert!(!backend.current_state().ptt);
    }

    #[tokio::test]
    async fn kenwood_backend_ai_updates_reduce_polling() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        backend.poll().await.expect("poll");

        // Operator kręci gałką: radio samo podaje częstotliwość, program o nią nie pyta.
        lock(&radio).forget_frames();
        lock(&radio).value("SM0", "FA00021074000;SM00015;");
        let state = backend.poll().await.expect("poll");
        assert_eq!(state.frequency_hz, 21_074_000);
        assert_eq!(state.s_meter_unit, "S9");
        assert_eq!(lock(&radio).asked, ["SM0;"]);
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_interleaved_ai_and_response() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        lock(&radio).forget_frames();
        // Radio wysyła spontaniczny pakiet AI (zmianę S-metra) tuż przed odpowiedzią `MD3;`.
        lock(&radio).after = vec![("MD3;", "MD", "SM00015;MD3;")];
        lock(&radio).echoes = false;
        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 500,
            })
            .await
            .expect("set mode");

        assert_eq!(backend.current_state().mode, "CW");
        assert_eq!(backend.current_state().s_meter_unit, "S9");
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_partial_reads_over_stream() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // Connect
            let _ = radio_io.read(&mut buf).await.unwrap();
            // Wysyłaj odpowiedź FA po 1 bajcie
            for b in b"FA00014074000;" {
                radio_io.write_all(&[*b]).await.unwrap();
            }
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"AI2;").await.unwrap();
        });

        backend.connect().await.expect("connect");
        assert_eq!(backend.vfos.get(false), 14_074_000);
        // Radio nie powiedziało jeszcze, na którym VFO odbiera (`v1.6.0` 7C).
        assert_eq!(backend.current_state().frequency_hz, 0);
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn kenwood_backend_disconnect_with_confirmed_ptt_sends_rx() {
        let (client_io, mut radio_io) = duplex(512);
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());

        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(10);
        tokio::spawn(async move {
            let mut buf = [0u8; 128];
            // Connect
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"FA00014074000;").await.unwrap();
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"AI2;").await.unwrap();

            // SetPtt(true)
            let _ = radio_io.read(&mut buf).await.unwrap();
            radio_io.write_all(b"TX1;").await.unwrap();

            // Disconnect musi wysłać RX;
            let n = radio_io.read(&mut buf).await.unwrap();
            tx.send(buf[..n].to_vec()).await.unwrap();
        });

        backend.connect().await.expect("connect");
        backend
            .execute(&RigCommand::SetPtt(true))
            .await
            .expect("tx");
        assert!(backend.current_state().ptt);

        backend.disconnect().await;
        let rx_bytes = rx.recv().await.unwrap();
        assert_eq!(std::str::from_utf8(&rx_bytes).unwrap(), "RX;");
        assert!(!backend.current_state().ptt);
    }

    #[test]
    fn kenwood_backend_capabilities_match_profile() {
        let backend =
            KenwoodBackend::new_serial(SerialConfig::new("COM1", 115_200), KENWOOD_TS890S.clone());

        let caps = backend.capabilities();
        assert!(caps.frequency);
        assert!(caps.mode);
        assert!(caps.ptt);
        assert!(caps.split);
        assert!(caps.s_meter);
        assert_eq!(backend.kind(), CatBackendKind::Kenwood);
    }

    #[tokio::test]
    async fn kenwood_execute_setter_supports_power_rit_xit() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        lock(&radio).forget_frames();
        lock(&radio).after = vec![
            ("RU00120;", "IF", "IF00014074000     +012010000020000000;"),
            ("RD00150;", "IF", "IF00014074000     -015011000020000000;"),
        ];

        backend
            .execute(&RigCommand::SetPower(50.0))
            .await
            .expect("SetPower");
        assert_eq!(backend.current_state().rf_power_watts, 50.0);

        backend
            .execute(&RigCommand::SetRit(120))
            .await
            .expect("SetRit");
        assert_eq!(backend.current_state().rit_hz, 120);

        backend
            .execute(&RigCommand::SetXit(-150))
            .await
            .expect("SetXit");
        assert_eq!(backend.current_state().xit_hz, -150);

        // SetPassband: nieobsługiwane, nic nie trafia do radia.
        assert_eq!(
            backend.execute(&RigCommand::SetPassband(2400)).await,
            Err(RigError::Unsupported {
                backend: CatBackendKind::Kenwood,
                command: "SetPassband",
            })
        );
        assert!(!backend.capabilities().passband);
        assert_eq!(
            lock(&radio).set,
            [
                "PC050;", "RT1;", "RC;", "RU00120;", "XT1;", "RC;", "RD00150;"
            ]
        );
        backend.disconnect().await;
    }

    #[tokio::test]
    async fn ts590_split_off_moves_tx_back_to_the_receive_vfo() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts590());
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        lock(&radio).forget_frames();
        for enabled in [true, false] {
            backend
                .execute(&RigCommand::SetSplit {
                    enabled,
                    tx_vfo: "VFOB".to_string(),
                })
                .await
                .expect("SetSplit");
            assert_eq!(backend.current_state().split_enabled, enabled);
        }
        // TS-590 ustawia emisję tylko na VFO w użyciu, więc program przechodzi na B, daje mu
        // emisję z A i wraca. Dopiero potem split ON = TX na B, a split OFF = TX z powrotem na A.
        assert_eq!(
            lock(&radio).set,
            ["FR1;", "FT1;", "MD2;", "FR0;", "FT0;", "FT1;", "FT0;"]
        );
        backend.disconnect().await;
    }

    #[test]
    fn ts990s_wire_codec_uses_utf16le() {
        assert_eq!(
            encode_wire(true, "FA;"),
            vec![b'F', 0x00, b'A', 0x00, b';', 0x00]
        );
        assert_eq!(encode_wire(false, "FA;"), b"FA;".to_vec());

        let codec = KenwoodCodec::new();
        let bytes: Vec<u8> = "FA;".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let (frame, consumed) = decode_wire(&codec, true, &bytes)
            .expect("decode")
            .expect("complete frame");
        assert_eq!(frame.raw, "FA;");
        assert_eq!(consumed, 6);

        let ts990 = KenwoodLanConfig::new("host").with_model("TS-990S");
        let ts890 = KenwoodLanConfig::new("host").with_model("TS-890S");
        assert!(lan_is_utf16(Some(&ts990)));
        assert!(!lan_is_utf16(Some(&ts890)));
    }

    #[test]
    fn ts990s_if_frame_never_changes_the_transmitter_state() {
        let config = KenwoodLanConfig::new("localhost").with_model("TS-990S");
        let mut backend =
            KenwoodBackend::new_lan(config, crate::cat::native::registry::KENWOOD_TS990S.clone());
        backend.confirmed_ptt = true;
        backend.ptt_commanded = true;
        backend.state.ptt = true;

        // P8 = 0 w IF jest udokumentowane jako "Always 0" i nie niesie stanu TX/RX.
        let frame = KenwoodFrame::parse("IF000014074000+0000000000000;").expect("IF frame");
        backend.handle_incoming_frame(&frame);

        assert!(backend.confirmed_ptt);
        assert!(backend.ptt_commanded);
        assert!(backend.state.ptt);
        assert!(!backend.documents_status_read());
    }

    #[test]
    fn ts890s_incoming_tb_updates_split_state() {
        let config = KenwoodLanConfig::new("localhost").with_model("TS-890S");
        let mut backend =
            KenwoodBackend::new_lan(config, crate::cat::native::registry::KENWOOD_TS890S.clone());

        let tb1 = KenwoodFrame::parse("TB1;").expect("TB1");
        backend.handle_incoming_frame(&tb1);
        assert!(backend.state.split_enabled);

        let tb0 = KenwoodFrame::parse("TB0;").expect("TB0");
        backend.handle_incoming_frame(&tb0);
        assert!(!backend.state.split_enabled);
    }

    #[tokio::test]
    async fn ts890s_roundtrip_verifies_om_and_tb_without_ai2_echo() {
        let (client_io, radio_io) = duplex(512);
        let radio = attach(radio_io, TextRadio::kenwood_ts890());
        let mut backend = KenwoodBackend::with_stream(
            client_io,
            crate::cat::native::registry::KENWOOD_TS890S.clone(),
        );
        backend.connect().await.expect("connect");
        lock(&radio).forget_frames();

        backend
            .execute(&RigCommand::SetMode {
                mode: "CW".to_string(),
                passband_hz: 0,
            })
            .await
            .unwrap();
        assert_eq!(backend.state.mode, "CW");

        backend
            .execute(&RigCommand::SetSplit {
                enabled: true,
                tx_vfo: "VFOB".to_string(),
            })
            .await
            .unwrap();
        assert!(backend.state.split_enabled);

        // Bez echa AI2: po 150 ms sterownik musi sam zapytać o ustawioną wartość.
        // `FR1;`…`FR0;`: emisja VFO B przy wyłączonym splicie, zanim `TB1;` go włączy.
        assert_eq!(
            lock(&radio).set,
            ["OM03;", "FR1;", "TB0;", "OM03;", "FR0;", "TB0;", "TB1;"]
        );
        let asked = lock(&radio).asked.clone();
        for read in ["OM0;", "TB;"] {
            assert!(asked.iter().any(|frame| frame == read), "{asked:?}");
        }
    }

    // ---- `10B.1g` (`F-HIGH-04`).

    /// Atrapa radia: odpowiada na każdą ramkę według `reply` i zapisuje odebrane ramki.
    fn spawn_radio(
        mut io: tokio::io::DuplexStream,
        reply: impl Fn(&str) -> &'static str + Send + 'static,
    ) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let shared = std::sync::Arc::clone(&log);
        tokio::spawn(async move {
            let mut frame = String::new();
            while let Ok(byte) = io.read_u8().await {
                frame.push(char::from(byte));
                if byte == b';' {
                    shared.lock().unwrap().push(frame.clone());
                    let _ = io.write_all(reply(&frame).as_bytes()).await;
                    frame.clear();
                }
            }
        });
        log
    }

    /// PTT OFF bez potwierdzenia (TS-890S: brak odpowiedzi AI, TS-590S: brak `IF;`) nie kasuje
    /// stanu TX ani obowiązku `RX;` przy rozłączeniu.
    #[tokio::test]
    async fn f_high_04_unconfirmed_ptt_off_keeps_the_duty_to_release() {
        for (profile, confirmed_by_error) in [
            (crate::cat::native::registry::KENWOOD_TS890S.clone(), false),
            (KENWOOD_TS590S.clone(), true),
        ] {
            let (client_io, radio_io) = duplex(512);
            let log = spawn_radio(radio_io, |frame| match frame {
                "FA;" => "FA00014074000;",
                "AI2;" => "AI2;",
                "SM;" => "SM0015;",
                "SM0;" => "SM00015;",
                "TX0;" | "TX;" => "TX0;",
                _ => "",
            });
            let mut backend = KenwoodBackend::with_stream(client_io, profile);
            backend.connect().await.expect("connect");
            backend.execute(&RigCommand::SetPtt(true)).await.unwrap();
            assert!(backend.poll().await.unwrap().ptt);
            assert!(backend.ptt_reading_fresh(), "the confirmation frame");

            let off = backend.execute(&RigCommand::SetPtt(false)).await;
            assert_eq!(off.is_err(), confirmed_by_error, "{off:?}");
            assert!(backend.poll().await.unwrap().ptt, "not a confirmed RX");
            assert!(!backend.ptt_reading_fresh());

            backend.disconnect().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            let releases = log.lock().unwrap().iter().filter(|f| *f == "RX;").count();
            assert_eq!(releases, 2, "the disconnect repeats RX;");
        }
    }

    /// Świeży odczyt PTT dają tylko ramki `TX` / `RX` / `IF`, a nie sam udany odczyt miernika.
    #[tokio::test]
    async fn f_high_04_only_a_ptt_frame_is_a_fresh_reading() {
        let (client_io, radio_io) = duplex(512);
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        spawn_radio(radio_io, move |frame| match frame {
            "FA;" => "FA00014074000;",
            "AI2;" => "AI2;",
            // Operator naciska i puszcza PTT na mikrofonie (zdarzenia AI).
            "SM0;" => match polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                1 => "TX0;SM00015;",
                3 => "RX;SM00015;",
                _ => "SM00015;",
            },
            _ => "",
        });
        let mut backend = KenwoodBackend::with_stream(client_io, KENWOOD_TS590S.clone());
        backend.connect().await.expect("connect");
        for (fresh, ptt) in [
            (false, false),
            (true, true),
            (false, true),
            (true, false),
            (false, false),
        ] {
            assert_eq!(backend.poll().await.unwrap().ptt, ptt);
            assert_eq!(backend.ptt_reading_fresh(), fresh);
        }
    }
}
