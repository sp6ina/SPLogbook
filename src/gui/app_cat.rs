use super::SpLogApp;
use crate::cat::rig::VfoButton;
use crate::cat::runtime::RadioNotice;
use crate::core::i18n::{Msg, key, tr};

/// Polecenie dla rotctld wykonywane w tle.
#[derive(Debug, Clone, Copy)]
enum RotorCommand {
    Position {
        azimuth_deg: f32,
        elevation_deg: f32,
    },
    Stop,
}

/// Komunikat dla operatora: dlaczego rotator nie wykonał polecenia.
fn rotor_failure_msg(err: &crate::cat::rotor::RotctldError, host: &str, port: u16) -> Msg {
    use crate::cat::rotor::RotctldError;
    use std::io::ErrorKind;

    let msg = match err {
        RotctldError::Rejected(code) => Msg::new(key::ROTOR_CMD_REJECTED).arg("code", code),
        RotctldError::Io(e) if e.kind() == ErrorKind::TimedOut => Msg::new(key::ROTOR_CMD_TIMEOUT),
        RotctldError::Io(e) if e.kind() == ErrorKind::ConnectionRefused => {
            Msg::new(key::ROTOR_CMD_UNREACHABLE)
        }
        RotctldError::Io(e) => Msg::new(key::ROTOR_CMD_FAILED).arg("err", e),
    };
    msg.arg("host", host).arg("port", port)
}

impl SpLogApp {
    /// Obraca antenę na podany azymut przez protokół rotctld (Hamlib)
    pub fn rotate_antenna_to(&mut self, azimuth_deg: f32) {
        self.rotate_antenna_to_el(azimuth_deg, 0.0);
    }

    /// Obraca antenę na zadany azymut i elewację (także akcja pluginu `rotate`).
    ///
    /// Powiadomienie pojawia się dopiero po odpowiedzi rotctld: potwierdzenie albo
    /// błąd (brak połączenia, przekroczony czas, odrzucenie polecenia).
    pub fn rotate_antenna_to_el(&mut self, azimuth_deg: f32, elevation_deg: f32) {
        let done = if elevation_deg == 0.0 {
            Msg::new(key::ROTOR_CMD_SENT_AZ)
                .arg("az", format!("{azimuth_deg:.0}"))
                .arg("host", &self.config.rotor_host)
                .arg("port", self.config.rotor_port)
        } else {
            Msg::new(key::ROTOR_CMD_SENT_AZ_EL)
                .arg("az", format!("{azimuth_deg:.0}"))
                .arg("el", format!("{elevation_deg:.0}"))
        };
        self.spawn_rotor_command(
            RotorCommand::Position {
                azimuth_deg,
                elevation_deg,
            },
            Some(done),
        );
    }

    fn spawn_rotor_command(&self, command: RotorCommand, done: Option<Msg>) {
        use crate::cat::rotor::RotorClient;
        use crate::gui::state::ToastSeverity;

        let host = self.config.rotor_host.clone();
        let port = self.config.rotor_port;
        let notices = self.runtime.notice_sender();
        let positions = self.cat.rotor_ack_tx.clone();
        let latest = std::sync::Arc::clone(&self.cat.rotor_command);
        let number = latest.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        tokio::spawn(async move {
            let result = match command {
                RotorCommand::Position {
                    azimuth_deg,
                    elevation_deg,
                } => RotorClient::set_position(&host, port, azimuth_deg, elevation_deg).await,
                RotorCommand::Stop => RotorClient::stop(&host, port).await,
            };
            match result {
                Ok(()) => {
                    if let Some(msg) = done {
                        notices.send(ToastSeverity::Info, msg);
                    }
                    // Przyjęte polecenie to cel, a nie położenie: antena dopiero się obraca.
                    RotorClient::follow(&host, port, |state| {
                        latest.load(std::sync::atomic::Ordering::Relaxed) == number
                            && positions.send(state).is_ok()
                    })
                    .await;
                }
                Err(err) => {
                    notices.send(ToastSeverity::Error, rotor_failure_msg(&err, &host, port));
                }
            }
        });
    }

    /// Centralne wejście warstwy GUI do intencji PTT (F-17).
    ///
    /// Jedyne miejsce, w którym interakcja użytkownika (skrót, przycisk ekranowy, paleta
    /// poleceń) może zamienić się w żądanie do `TxArbiter`. Buduje migawkę wejścia z produkcyjnych
    /// bramek egui, uzyskuje wynik bramki F-15 i deleguje decyzję do
    /// [`crate::gui::ptt_input::dispatch`].
    #[must_use]
    pub fn dispatch_ptt(
        &mut self,
        source: crate::gui::ptt_input::PttActionSource,
        intent: crate::gui::ptt_input::PttIntent,
    ) -> crate::gui::ptt_input::PttDispatchOutcome {
        let snapshot = self.ptt_input_snapshot(source, intent);
        let mut port = CatTransmitPort::from_runtime(&self.cat.runtime, self.tx_off_notices());
        self.dispatch_ptt_with_port(snapshot, &mut port)
    }

    /// Rdzeń dispatchera PTT z jawnie wstrzykniętym kanałem nadawczym.
    ///
    /// Kanał jest wstrzykiwany wyłącznie po to, aby testy mogły **policzyć** wywołania kanału
    /// nadawczego. Autoryzacja F-15 nie jest parametrem: pochodzi z produkcyjnej bramki
    /// [`crate::cat::hil::authorization::evaluate_gui_ptt_authorization`], więc warstwa GUI nie
    /// może jej podać ani sfałszować.
    pub(crate) fn dispatch_ptt_with_port(
        &mut self,
        snapshot: crate::gui::ptt_input::PttInputSnapshot,
        port: &mut dyn crate::gui::ptt_input::PttTransmitPort,
    ) -> crate::gui::ptt_input::PttDispatchOutcome {
        let mut tx_state = self.ptt_transmit_state();
        // Stacja już nadaje przez WSJT-X, JTDX albo JS8Call: nadajnik jest zajęty.
        let program = match (snapshot.intent, tx_state) {
            (
                crate::gui::ptt_input::PttIntent::RequestOn,
                crate::gui::ptt_input::PttTransmitState::Idle,
            ) => self.programs_transmit(),
            _ => None,
        };
        if program.is_some() {
            tx_state = crate::gui::ptt_input::PttTransmitState::Requesting;
        }
        let authorization =
            if snapshot.source == crate::gui::ptt_input::PttActionSource::PluginAutomation {
                crate::cat::hil::authorization::HilAuthorizationOutcome::NotEvaluated
            } else {
                crate::cat::hil::authorization::evaluate_gui_ptt_authorization()
            };
        let outcome = crate::gui::ptt_input::dispatch(&snapshot, tx_state, authorization, port);
        match program {
            Some(busy) if outcome == crate::gui::ptt_input::PttDispatchOutcome::RefusedBusy => {
                self.ptt.last_outcome = Some(outcome);
                let reason = busy.text(self.gui.appearance.language);
                self.warn(Msg::new(key::PTT_REFUSED).arg("reason", reason));
            }
            _ => self.record_ptt_outcome(outcome),
        }
        outcome
    }

    /// Buduje migawkę wejścia PTT dla wskazanego źródła i intencji.
    ///
    /// Bramki pochodzą z bramek wyliczonych w bieżącej klatce przez
    /// [`Self::refresh_shortcut_gates`]; gdy nie zostały jeszcze wyliczone, pozostają zamknięte.
    #[must_use]
    pub fn ptt_input_snapshot(
        &self,
        source: crate::gui::ptt_input::PttActionSource,
        intent: crate::gui::ptt_input::PttIntent,
    ) -> crate::gui::ptt_input::PttInputSnapshot {
        use crate::gui::ptt_input::{PttActionSource, PttInputSnapshot, PttIntent};
        let mut gates = self.ptt.gates;
        let by_hand = matches!(
            source,
            PttActionSource::KeyboardShortcut | PttActionSource::ScreenButton
        );
        // Otwarte okno nie może zatrzymać OFF. Okno robocze w użyciu blokuje ON tylko z klawiatury.
        if by_hand && intent == PttIntent::RequestOff {
            gates.modal_open = false;
        } else if source == PttActionSource::KeyboardShortcut && intent == PttIntent::RequestOn {
            gates.modal_open |= self.work_window_in_use().is_some();
        }
        match source {
            // Skrót klawiaturowy: rejestr skrótów wymusił już dokładny kontrakt modyfikatorów.
            PttActionSource::KeyboardShortcut => PttInputSnapshot {
                source,
                intent,
                pressed: true,
                repeat: false,
                modifiers_ok: true,
                gates,
            },
            // Wskaźnik/paleta/zwolnienie po utracie fokusu/wtyczka: brak zdarzenia klawiatury,
            // bramki fokusu, IME, modala i edycji tekstu obowiązują bez zmian.
            PttActionSource::ScreenButton
            | PttActionSource::CommandPalette
            | PttActionSource::FocusLossRelease
            | PttActionSource::PluginAutomation => PttInputSnapshot::pointer(source, intent, gates),
        }
    }

    /// Projekcja stanu `TxArbiter` na stan istotny dla decyzji PTT.
    ///
    /// `10B.1g` (`F-HIGH-07`): w trakcie żądania PTT ON hub jest zablokowany i migawka pokazuje
    /// jeszcze `Idle`; takie żądanie to `Requesting`, więc można je odwołać (PTT OFF, utrata
    /// fokusu), a drugie PTT ON jest odrzucane.
    #[must_use]
    pub fn ptt_transmit_state(&self) -> crate::gui::ptt_input::PttTransmitState {
        use crate::gui::ptt_input::PttTransmitState;
        // Licznik przed migawką: żądanie zakończone pomiędzy odczytami ma już wynik w migawce.
        let pending = self.cat.runtime.tx_request_in_flight();
        match crate::gui::ptt_input::project_tx_state(&self.cat.runtime.snapshot().tx_state) {
            PttTransmitState::Idle if pending => PttTransmitState::Requesting,
            state => state,
        }
    }

    /// Zapisuje jawny wynik dispatchera i sygnalizuje odmowę użytkownikowi.
    ///
    /// Funkcja **nigdy** nie ustawia logicznego stanu TX: `cat.ptt_active` pozostaje wyłącznie
    /// pochodną telemetrii i stanu arbitra.
    fn record_ptt_outcome(&mut self, outcome: crate::gui::ptt_input::PttDispatchOutcome) {
        self.ptt.last_outcome = Some(outcome);
        if !ptt_refusal_is_user_visible(outcome) {
            return;
        }
        let reason = ptt_refusal_reason(outcome);
        let message = Msg::new(key::PTT_REFUSED)
            .arg("reason", reason)
            .text(self.gui.appearance.language);
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Warning, message);
    }

    /// Próbuje wykonać kontrolowane zwolnienie PTT po utracie fokusu okna (F-17).
    ///
    /// Wywoływane raz na klatkę. Emituje **dokładnie jedną** intencję OFF na przejście
    /// „fokus → brak fokusu” i tylko wtedy, gdy nadajnik może być włączony. Zatrzymuje też
    /// nadawanie Voice Keyera, dopóki okno nie ma fokusu albo otwarte jest okno modalne
    /// (`10B.1g`, `F-HIGH-07`).
    pub fn release_ptt_on_focus_loss(&mut self) {
        let focused = self.ptt.gates.window_focused;
        if (!focused || self.ptt.gates.modal_open) && self.voice_keyer.tx.is_gated_active() {
            self.stop_voice_keyer();
        }
        let tx_state = self.ptt_transmit_state();
        if self.ptt.focus_release.observe(focused, tx_state).is_some() {
            let _ = self.dispatch_ptt(
                crate::gui::ptt_input::PttActionSource::FocusLossRelease,
                crate::gui::ptt_input::PttIntent::RequestOff,
            );
        }
    }

    /// Zatrzymuje nadawanie i odtwarzanie Voice Keyera (przycisk STOP, utrata fokusu, modal).
    pub fn stop_voice_keyer(&self) {
        self.voice_keyer.tx.request_stop();
        crate::media::voice_keyer::request_stop();
    }

    /// „STOP nadawania”: jednym poleceniem klucz głosowy, CW, PTT na każdym radiu, które może
    /// nadawać albo samo zgłasza nadawanie, i zatrzymanie w połączonych programach WSJT-X,
    /// JTDX i JS8Call. „Zatrzymano” pokazuje się dopiero po potwierdzeniu wszystkich
    /// ([`crate::gui::tx_stop_watch`]).
    ///
    /// Umie tylko wyłączać, więc działa także przy fokusie w polu tekstu i otwartym oknie.
    pub fn stop_transmission(&mut self, source: crate::gui::ptt_input::PttActionSource) {
        self.stop_voice_keyer();
        self.abort_cw();
        self.begin_stop_watch();
        let _ = self.dispatch_ptt(source, crate::gui::ptt_input::PttIntent::StopTransmission);
        if !self.digital.wsjtx.clients.is_empty() {
            self.halt_wsjtx(None, false);
        }
        if self.digital.js8call_state.connected {
            self.halt_js8();
        }
        self.expect_stop_confirmations();
    }

    pub fn stop_rotor(&mut self) {
        self.spawn_rotor_command(RotorCommand::Stop, None);
    }

    pub fn turn_rotor_short_path(&mut self) {
        if self.entry.active_bearing_deg >= 0.0 {
            self.rotate_antenna_to(self.entry.active_bearing_deg as f32);
        }
    }

    pub fn turn_rotor_long_path(&mut self) {
        if self.entry.active_bearing_deg >= 0.0 {
            let lp = ((self.entry.active_bearing_deg + 180.0) % 360.0) as f32;
            self.rotate_antenna_to(lp);
        }
    }

    pub fn tune_satellite_frequencies(&mut self) {
        let Some(fix) = &self.satellites.fix else {
            return;
        };
        let freq_hz = (fix.downlink_mhz * 1_000_000.0) as u64;
        if freq_hz > 0 {
            self.set_vfo_frequency(freq_hz);
        }
    }

    pub fn point_rotor_to_satellite(&mut self) {
        if let Some(fix) = &self.satellites.fix {
            self.rotate_antenna_to_el(fix.azimuth, fix.elevation);
        }
    }

    pub fn cat_backend_kind(&self) -> crate::cat::backend::CatBackendKind {
        crate::cat::backend::CatBackendKind::from_str(&self.config.cat_backend)
    }

    /// Zatrzymuje `rigctld` uruchomiony przez program, ale dopiero po zamknięciu sesji CAT.
    ///
    /// Zamknięcie sesji wysyła PTT OFF przez `rigctld`. Gdy proces znika wcześniej, radio
    /// kluczowane komendą CAT może zostać na nadawaniu. Oczekiwanie jest ograniczone czasowo,
    /// tak jak w `on_exit`.
    fn stop_rigctld_after_session(&mut self) {
        if let Some(mut sup) = self.cat.hamlib.rigctld_supervisor.take() {
            self.cat
                .runtime
                .shutdown_blocking(std::time::Duration::from_millis(1500));
            sup.stop();
        }
    }

    /// Łączy z radiem. Taka jest wola operatora także na następny start programu, choćby
    /// radio było teraz wyłączone.
    pub fn start_cat_service(&mut self) {
        self.config.cat_enabled = true;
        if let Some(handle) = self.cat.poll_abort.take() {
            handle.abort();
        }
        self.stop_rigctld_after_session();

        // 1. Upewnij się, że stacja CAT jest zainicjalizowana i zsynchronizowana
        if self.config.cat_station.is_none() {
            let mut temp_cfg = self.build_app_config();
            let _ = crate::cat::config::migrate_legacy_cat_config(&mut temp_cfg);
            self.config.cat_station = temp_cfg.cat_station;
        }

        let station_cfg = if let Some(cfg) = self.config.cat_station.clone() {
            cfg
        } else {
            let default_cfg = crate::cat::config::CatStationConfig::default();
            self.config.cat_station = Some(default_cfg.clone());
            default_cfg
        };
        // Bez włączonego radia `CatRuntime` wystartowałby z pustym `RigHub`, a stan
        // „połączono” bez radia okno CAT pokazuje jako wieczne „Rejestrowanie…”.
        if !station_cfg.rigs.iter().any(|rig| rig.enabled) {
            self.halt_cat_service();
            self.cat.test_result =
                Some(tr(key::CAT_NO_ENABLED_RIG, self.gui.appearance.language).to_string());
            return;
        }

        // 2. Auto-start rigctld wynika z profilu stacji (po migracji zawiera też ustawienie
        //    legacy): wyłącznie włączone radio Hamlib z zaznaczonym auto-startem.
        if let Some(h) = rigctld_auto_start_rig(&station_cfg) {
            let port = h.port;
            let rig_id = h.rig_model.parse::<u32>().unwrap_or(self.config.cat_rig_id);
            let serial_port = h.serial_port.clone();
            let baud_rate = h.baud_rate;
            let hamlib_source = h.hamlib_source.clone();
            let custom_path = h.custom_rigctld_path.clone();

            let mut sup = crate::cat::supervisor::RigctldSupervisor::new(
                port,
                rig_id,
                &serial_port,
                baud_rate,
                &hamlib_source,
                &custom_path,
            );
            match sup.start() {
                Ok(()) => {
                    self.cat.hamlib.rigctld_supervisor = Some(sup);
                    self.cat.test_result = Some(
                        crate::core::i18n::Msg::new(crate::core::i18n::key::CAT_RIGCTLD_STARTED)
                            .arg("model", &self.config.cat_rig_model)
                            .text(self.gui.appearance.language),
                    );
                }
                Err(e) => {
                    self.cat.test_result = Some(
                        Msg::new(key::CAT_RIGCTLD_ERROR)
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }

        // 3. Asynchroniczne uruchomienie CatRuntime przez warstwę Tokio
        let mut old_rt = self.cat.runtime.clone();
        // O4: bufory diagnostyki CAT przeżywają restart środowiska (ten sam rejestr).
        let frame_logs = self.gui.dialogs.cat_diagnostics.frame_logs.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.cat.start_rx = Some(rx);
        let logins = self.config.kenwood_lan_logins.clone();

        tokio::spawn(async move {
            let _ = old_rt
                .shutdown(std::time::Duration::from_millis(1500))
                .await;
            let res = crate::cat::runtime::CatRuntime::start_with_logins(
                &station_cfg,
                logins,
                frame_logs,
            )
            .await;
            let _ = tx.send(res);
        });

        self.cat.test_result = Some(
            tr(
                key::CAT_RUNTIME_INIT_IN_PROGRESS,
                self.gui.appearance.language,
            )
            .to_string(),
        );
    }

    /// „Zapisz” przy działającym CAT. Zmiana samego konta albo hasła łączy ponownie tylko to
    /// radio; każda inna uruchamia CAT od nowa.
    pub(crate) fn apply_saved_cat(&mut self) {
        let logins = self.config.kenwood_lan_logins.clone();
        let runtime = self.cat.runtime.clone();
        let (station, known) = runtime.settings();
        let mut changed: Vec<_> = station.rigs.iter().filter(|rig| rig.enabled).collect();
        changed.retain(|rig| known.get(&rig.id) != logins.get(&rig.id));
        let same_station = Some(&station) == self.config.cat_station.as_ref();
        if !self.cat.connected || !same_station || changed.is_empty() {
            self.start_cat_service();
            return;
        }
        let changed: Vec<_> = changed.into_iter().map(|rig| rig.id.clone()).collect();
        tokio::spawn(async move {
            for id in changed {
                if let Err(e) = runtime.reconnect_rig(&id, logins.get(&id)).await {
                    log::error!("[CAT] {id}: {e}");
                }
            }
        });
    }

    /// Rozłącza radio na życzenie operatora: następny start programu też się nie połączy.
    pub fn stop_cat_service(&mut self) {
        self.config.cat_enabled = false;
        self.halt_cat_service();
    }

    fn halt_cat_service(&mut self) {
        if let Some(handle) = self.cat.poll_abort.take() {
            handle.abort();
        }
        self.cat.start_rx = None;
        self.stop_rigctld_after_session();
        let mut rt = self.cat.runtime.clone();
        tokio::spawn(async move {
            let _ = rt.shutdown(std::time::Duration::from_millis(1500)).await;
        });
        self.cat.connected = false;
        self.cat.rig_state.connected = false;
        self.cat.test_result =
            Some(tr(key::CAT_STOPPED_RIGCTLD, self.gui.appearance.language).to_string());
    }

    pub fn set_vfo_frequency(&mut self, freq_hz: u64) {
        let freq_hz = freq_hz.min(MAX_VFO_HZ);
        self.mirror_vfo_frequency(freq_hz);
        self.cat.runtime.set_frequency(freq_hz);
    }

    /// Pokazuje w interfejsie częstotliwość ustawioną już na radiu (np. przez proxy Hamlib),
    /// bez wysyłania jej ponownie.
    pub fn mirror_vfo_frequency(&mut self, freq_hz: u64) {
        self.cat.set_known_frequency(freq_hz);
        if let Some(band_def) = crate::core::bandplan::get_band_by_freq(freq_hz) {
            self.entry.follow_band(band_def.name);
        }
        self.gui.chrome.status_message = Some(
            Msg::new(key::CAT_VFO_TUNED)
                .arg("freq", format!("{:.3}", (freq_hz as f64) / 1000.0))
                .text(self.gui.appearance.language),
        );
    }

    pub fn step_vfo(&mut self, step_hz: i64) {
        let current = self.cat.rig_state.frequency_hz.min(MAX_VFO_HZ);
        // Strojenie w dół staje na 100 kHz. Niższą częstotliwość (radio, pole kHz) krok nadal
        // zmienia o tyle, ile wskazuje cyfra, zamiast podnosić ją do 100 kHz (`R3-LOW-09`).
        let floor = if current < STEP_FLOOR_HZ {
            MIN_VFO_HZ
        } else {
            STEP_FLOOR_HZ
        };
        let next = current.saturating_add_signed(step_hz).max(floor);
        self.set_vfo_frequency(next);
    }

    pub fn set_vfo_mode(&mut self, mode: &str) {
        self.mirror_vfo_mode(mode);
        self.cat
            .runtime
            .set_mode(mode.to_string(), self.cat.rig_state.passband_hz);
    }

    /// Pokazuje w interfejsie emisję ustawioną już na radiu (np. przez proxy Hamlib),
    /// bez wysyłania jej ponownie.
    pub fn mirror_vfo_mode(&mut self, mode: &str) {
        self.cat.rig_state.mode = mode.to_string();
        self.entry.follow_mode(mode);
        self.gui.chrome.status_message = Some(
            Msg::new(key::CAT_MODE_CHANGED)
                .arg("mode", mode)
                .text(self.gui.appearance.language),
        );
    }

    pub fn set_vfo_split(&mut self, enabled: bool) {
        self.cat.set_known_split(enabled);
        self.cat.runtime.set_split(enabled, "VFOB".to_string());
        let split_status = if enabled {
            tr(key::CAT_SPLIT_ENABLED_VFO_B, self.gui.appearance.language)
        } else {
            tr(key::CAT_SPLIT_DISABLED, self.gui.appearance.language)
        };
        self.gui.chrome.status_message = Some(
            Msg::new(key::CAT_SPLIT_MODE_MSG)
                .arg("status", split_status)
                .text(self.gui.appearance.language),
        );
    }

    pub fn swap_vfo_ab(&mut self) {
        match self.vfo_button() {
            VfoButton::Unavailable => {}
            VfoButton::Swap => self.cat.runtime.swap_vfo(),
            VfoButton::Select => {
                let next_vfo = if self.cat.rig_state.vfo == "VFOA" {
                    "VFOB"
                } else {
                    "VFOA"
                };
                self.cat.runtime.set_vfo(next_vfo.to_string());
            }
        }
    }

    /// Co przycisk „⇄ A/B” zrobi w radiu, na którym program teraz odbiera.
    pub(crate) fn vfo_button(&self) -> VfoButton {
        let snapshot = self.cat.runtime.snapshot();
        let active = snapshot.active_rx.as_ref();
        active
            .and_then(|target| snapshot.rigs.get(&target.rig_id))
            .map_or(VfoButton::Unavailable, |rig| rig.capabilities.vfo_button)
    }

    /// Pokazuje, co radio zrobiło z poleceniami. Komunikat o VFO pojawia się dopiero tutaj,
    /// czyli po odpowiedzi radia.
    fn show_radio_notices(&mut self) {
        let lang = self.gui.appearance.language;
        for notice in self.cat.runtime.take_notices() {
            let warning = match notice {
                RadioNotice::Refused(detail) => {
                    Msg::new(key::CAT_COMMAND_REFUSED).arg("error", detail)
                }
                RadioNotice::NoSecondSlice => Msg::new(key::TUNE_NO_SECOND_SLICE),
                RadioNotice::Tune(problem) => problem.msg(),
                RadioNotice::VfoSelected(vfo) => {
                    let done = Msg::new(key::CAT_VFO_SWITCHED).arg("vfo", vfo);
                    self.gui.chrome.status_message = Some(done.text(lang));
                    continue;
                }
                RadioNotice::VfoSwapped => {
                    self.gui.chrome.status_message =
                        Some(tr(key::CAT_VFO_SWAPPED, lang).to_string());
                    continue;
                }
                RadioNotice::FilterSet { preset, hz } => {
                    self.cat.vfo.filter_preset = preset.to_string();
                    let mode = &self.cat.rig_state.mode;
                    self.cat.vfo.filter_mode.clone_from(mode);
                    let done = Msg::new(key::CAT_IF_FILTER_SET);
                    let done = done.arg("preset", preset).arg("hz", hz);
                    self.gui.chrome.status_message = Some(done.text(lang));
                    continue;
                }
            };
            let severity = crate::gui::state::ToastSeverity::Warning;
            let chrome = &mut self.gui.chrome;
            chrome.push_status_toast(severity, warning.text(lang));
        }
    }

    /// Czy program umie zmienić filtr w radiu, na którym teraz odbiera.
    pub(crate) fn can_set_filter(&self) -> bool {
        let snapshot = self.cat.runtime.snapshot();
        let active = snapshot.active_rx.as_ref();
        active
            .and_then(|target| snapshot.rigs.get(&target.rig_id))
            .is_some_and(|rig| rig.capabilities.passband)
    }

    pub fn set_vfo_filter(&mut self, preset: &'static str, passband_hz: u32) {
        if self.cat.rig_state.mode.is_empty() {
            // Szerokość idzie do radia razem z emisją: nieznanej emisji nie wolno ustawić.
            self.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                tr(key::CAT_MODE_UNKNOWN_FILTER, self.gui.appearance.language).to_string(),
            );
            return;
        }
        self.cat.runtime.set_filter(preset, passband_hz);
    }

    /// Przenosi do interfejsu stan radia będącego aktywnym celem odbiorczym.
    ///
    /// Sesja bez pierwszego odczytu (radio wyłączone, trwa łączenie) zmienia tylko stan
    /// połączenia i PTT: VFO zachowuje częstotliwość ustawioną przez operatora (spot,
    /// strojenie, WSJT-X) i nie wraca co klatkę do wartości startowej, która nie jest
    /// odczytem i nie może trafić do QSO.
    pub(crate) fn apply_active_rx_telemetry(&mut self, snapshot: &crate::cat::hub::RigHubSnapshot) {
        let Some(target) = &snapshot.active_rx else {
            return;
        };
        let Some(session) = snapshot.rigs.get(&target.rig_id) else {
            return;
        };
        let connected = matches!(
            session.lifecycle,
            crate::cat::service::RigServiceState::Ready
                | crate::cat::service::RigServiceState::Degraded
        );
        let is_tx = match snapshot.tx_state {
            crate::cat::tx_arbiter::TxArbiterState::Owned { ref rig_id, .. } => {
                rig_id == &target.rig_id
            }
            _ => false,
        };
        // `3.13`: bez odczytu bieżący stan VFO zostaje, a odczyt nie zna częstotliwości.
        let mut st = session
            .state
            .clone()
            .unwrap_or_else(|| crate::cat::hamlib::RigState {
                frequency_hz: 0,
                mode: String::new(),
                ..self.cat.rig_state.clone()
            });
        st.connected = connected;
        self.update_cat_state_from_telemetry(st, is_tx);
        self.show_radio_notices();
    }

    /// Aktualizuje bieżący stan radia i PTT na podstawie telemetrii z warstwy CAT.
    ///
    /// Odczyt z `frequency_hz == 0` (radio nie zna częstotliwości, np. FlexRadio bez slice'a)
    /// nie zmienia pasma ani emisji formularza i nie wymyśla częstotliwości QSO (`3.12`).
    pub fn update_cat_state_from_telemetry(
        &mut self,
        mut st: crate::cat::hamlib::RigState,
        is_tx: bool,
    ) {
        let read_hz = st.frequency_hz;
        st.frequency_hz = self.cat.accept_radio_frequency(read_hz);
        if read_hz == 0 && st.mode.is_empty() {
            st.mode.clone_from(&self.cat.rig_state.mode);
        }
        let s_meter_diff = (st.s_meter_dbm - self.cat.rig_state.s_meter_dbm).abs();
        let s_meter_significant =
            s_meter_diff > 3.0 || st.s_meter_unit != self.cat.rig_state.s_meter_unit;
        let pwr_diff = (st.rf_power_watts - self.cat.rig_state.rf_power_watts).abs();
        let pwr_significant = pwr_diff > 1.0;

        let changed = st.frequency_hz != self.cat.rig_state.frequency_hz
            || st.mode != self.cat.rig_state.mode
            || st.connected != self.cat.connected
            || is_tx != self.cat.ptt_active
            || st.vfo != self.cat.rig_state.vfo
            || st.split_enabled != self.cat.rig_state.split_enabled
            || s_meter_significant
            || pwr_significant;

        self.cat.connected = st.connected;
        self.cat.ptt_active = is_tx;
        // Split zmieniony w radiu (lub przez inny program) ma być widoczny w panelu VFO.
        self.cat.vfo_split = st.split_enabled;

        if changed {
            self.runtime.request_repaint();
            self.services
                .event_bus
                .publish(crate::core::events::AppEvent::RigState {
                    frequency_hz: read_hz,
                    mode: st.mode.clone(),
                    connected: st.connected,
                });
            if read_hz > 0 {
                if let Some(band_def) = crate::core::bandplan::get_band_by_freq(read_hz) {
                    self.entry.follow_band(band_def.name);
                }
                // Radio nie zna emisji cyfrowej, tylko swoje dane albo wstęgę, więc `FT8`
                // z formularza zostaje, dopóki operator nie zmieni emisji radia.
                let same_digital = crate::core::entry_command::radio_keeps_digital_mode(
                    self.entry.live_mode(),
                    &self.cat.rig_state.mode,
                    &st.mode,
                );
                if crate::core::entry_command::follows_radio_mode(
                    &self.cat.rig_state.mode,
                    &st.mode,
                ) && !same_digital
                {
                    self.entry.follow_mode(&st.mode);
                }
            }
            self.services.plugin_engine.run_on_rig_state(
                read_hz as f64 / 1_000_000.0,
                &st.mode,
                st.connected,
            );
        }
        self.cat.rig_state = st;
    }

    pub fn toggle_cat_proxy_server(&mut self) {
        if self.config.cat_sharing_enabled {
            if let Some(srv) = self.cat.proxy_server.take() {
                srv.stop();
            }
            let (mut srv, rx) = crate::cat::server::HamlibProxyServer::new(
                self.config.cat_sharing_port,
                self.cat.shared_state.clone(),
            );
            // Port zajmowany od razu: błąd (np. port zajęty) wyłącza udostępnianie, zamiast
            // pokazywać aktywne proxy, które nie przyjmuje połączeń.
            let listener = match srv.bind_listener() {
                Ok(listener) => listener,
                Err(e) => {
                    log::error!(
                        "Hamlib proxy cannot bind 127.0.0.1:{}: {e}",
                        self.config.cat_sharing_port
                    );
                    self.cat.proxy_rx = None;
                    self.cat.sharing_active = false;
                    self.fail(
                        crate::core::i18n::Msg::new(crate::core::i18n::key::CAT_PROXY_STOPPED)
                            .arg("err", &e),
                    );
                    return;
                }
            };
            // Wspólny slot runtime (H-03): proxy uruchomione przed startem CAT albo po jego
            // restarcie korzysta z bieżącego runtime. Radio sesji ustala się przy pierwszym
            // poleceniu klienta (aktywny cel nadawczy, inaczej odbiorczy).
            self.publish_cat_runtime();
            srv = srv.with_shared_runtime(self.runtime.cat_runtime_slot.clone(), None);
            let srv_arc = std::sync::Arc::new(srv);
            self.cat.proxy_server = Some(srv_arc.clone());
            self.cat.proxy_rx = Some(rx);
            self.cat.sharing_active = true;

            let events = self.services.event_bus.clone();
            let lang = self.gui.appearance.language;
            tokio::spawn(async move {
                if let Err(e) = srv_arc.run_on(listener).await {
                    log::error!("Hamlib proxy server error: {e}");
                    events.publish(crate::core::events::AppEvent::Toast {
                        level: "error".into(),
                        message: crate::core::i18n::Msg::new(
                            crate::core::i18n::key::CAT_PROXY_STOPPED,
                        )
                        .arg("err", &e)
                        .text(lang),
                    });
                }
            });
        } else {
            if let Some(srv) = self.cat.proxy_server.take() {
                srv.stop();
            }
            self.cat.proxy_rx = None;
            self.cat.sharing_active = false;
        }
    }
}

/// Radio Hamlib, dla którego SPLogbook ma sam uruchomić rigctld: pierwsze włączone radio
/// Hamlib z zaznaczonym auto-startem.
fn rigctld_auto_start_rig(
    station: &crate::cat::config::CatStationConfig,
) -> Option<&crate::cat::config::HamlibBackendConfig> {
    station.rigs.iter().find_map(|rig| match &rig.backend {
        crate::cat::config::RigBackendConfig::Hamlib(h) if rig.enabled && h.auto_start_rigctld => {
            Some(h)
        }
        _ => None,
    })
}

/// Najwyższa częstotliwość VFO przyjmowana z interfejsu: 300 GHz (`10B.1g`, `F-MED-09`).
pub(crate) const MAX_VFO_HZ: u64 = 300_000_000_000;

/// Najniższa częstotliwość VFO, ta sama co w polu kHz.
const MIN_VFO_HZ: u64 = 1_000;

/// Dolna granica strojenia krokami z wyższych częstotliwości.
const STEP_FLOOR_HZ: u64 = 100_000;

/// Produkcyjny kanał nadawczy GUI → `TxArbiter` (F-17).
///
/// Implementacja wywołuje wyłącznie `CatRuntime::request_tx` / `CatRuntime::release_tx`, czyli
/// pełną, istniejącą ścieżkę arbitrażu nadawania (`RigHub` → `TxArbiter` → backend CAT).
/// Nie konstruuje `RigCommand::SetPtt`, nie omija arbitra i nie ponawia żądań.
struct CatTransmitPort {
    runtime: crate::cat::runtime::CatRuntime,
    /// Radio aktywne: tylko ono dostaje PTT ON.
    rig_id: Option<crate::cat::routing::RigId>,
    /// Kto mówi operatorowi, że radio nie potwierdziło nadawania albo odbioru.
    notices: crate::gui::tx_status::TxOffNotices,
    shutting_down: bool,
}

impl CatTransmitPort {
    /// Buduje kanał nadawczy z bieżącego stanu CAT (bez otwierania żadnego transportu).
    fn from_runtime(
        runtime: &crate::cat::runtime::CatRuntime,
        notices: crate::gui::tx_status::TxOffNotices,
    ) -> Self {
        let snapshot = runtime.snapshot();
        let rig_id = snapshot
            .active_tx
            .as_ref()
            .map(|target| target.rig_id.clone())
            .or_else(|| {
                snapshot
                    .active_rx
                    .as_ref()
                    .map(|target| target.rig_id.clone())
            });
        Self {
            runtime: runtime.clone(),
            rig_id,
            notices,
            shutting_down: snapshot.shutting_down,
        }
    }

    /// Wspólna walidacja wstępna: aktywne radio i działający kanał wykonawczy.
    fn ensure_ready(
        &self,
    ) -> Result<crate::cat::routing::RigId, crate::gui::ptt_input::PttPortError> {
        if self.shutting_down {
            return Err(crate::gui::ptt_input::PttPortError::RequestChannelClosed);
        }
        self.rig_id
            .clone()
            .ok_or(crate::gui::ptt_input::PttPortError::NoActiveRig)
    }
}

impl crate::gui::ptt_input::PttTransmitPort for CatTransmitPort {
    fn request_on(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        let rig_id = self.ensure_ready()?;
        let result = self
            .runtime
            .request_tx(rig_id.clone(), std::time::Duration::from_millis(1500));
        self.notices.watch_request(rig_id, result);
        Ok(())
    }

    fn request_off(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        if self.shutting_down {
            return Err(crate::gui::ptt_input::PttPortError::RequestChannelClosed);
        }
        // OFF należy do radia, które ma nadawanie, a nie do aktywnej zakładki (`3.14`).
        let mut rigs = self.runtime.keyed_rigs();
        if rigs.is_empty() {
            rigs.push(self.ensure_ready()?);
        }
        for rig_id in rigs {
            let result = self
                .runtime
                .release_tx(rig_id.clone(), crate::gui::tx_status::TX_OFF_TIMEOUT);
            self.notices.watch_release(rig_id, result);
        }
        Ok(())
    }

    fn stop_all(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        if self.shutting_down {
            return Err(crate::gui::ptt_input::PttPortError::RequestChannelClosed);
        }
        let result = self
            .runtime
            .stop_transmission(crate::gui::tx_status::TX_OFF_TIMEOUT);
        self.notices.watch_stop(result);
        Ok(())
    }
}

/// Czy odmowa PTT powinna być pokazana operatorowi jako komunikat statusu.
fn ptt_refusal_is_user_visible(outcome: crate::gui::ptt_input::PttDispatchOutcome) -> bool {
    use crate::gui::ptt_input::PttDispatchOutcome as Outcome;
    matches!(
        outcome,
        Outcome::ShortcutMismatch
            | Outcome::AuthorizationDenied(_)
            | Outcome::RefusedBusy
            | Outcome::RefusedUnknownTxState
            | Outcome::Failed(_)
            | Outcome::IgnoredTextEditing
            | Outcome::IgnoredImeActive
            | Outcome::IgnoredWindowUnfocused
            | Outcome::IgnoredModalOpen
    )
}

/// Czytelny, stabilny powód odmowy PTT (bez sekretów i bez danych uwierzytelniających).
fn ptt_refusal_reason(outcome: crate::gui::ptt_input::PttDispatchOutcome) -> String {
    use crate::gui::ptt_input::PttDispatchOutcome as Outcome;
    match outcome {
        Outcome::AuthorizationDenied(authorization) => {
            format!("{} ({})", outcome.code(), authorization.as_str())
        }
        Outcome::Failed(error) => format!("{} ({})", outcome.code(), error.as_str()),
        other => other.code().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::config::{
        CatStationConfig, HamlibConfig, RigBackendConfig, RigConfig, TciConfig,
    };

    fn rig(id: &str, enabled: bool, backend: RigBackendConfig) -> RigConfig {
        RigConfig {
            id: crate::cat::routing::RigId::new(id).unwrap(),
            enabled,
            display_name: id.to_string(),
            backend,
            poll_interval_ms: 200,
            command_timeout_ms: 1500,
        }
    }

    fn hamlib(auto_start: bool, port: u16) -> RigBackendConfig {
        RigBackendConfig::Hamlib(HamlibConfig {
            auto_start_rigctld: auto_start,
            port,
            ..HamlibConfig::default()
        })
    }

    #[test]
    fn rigctld_auto_start_follows_enabled_hamlib_rigs_of_the_station() {
        let mut station = CatStationConfig {
            rigs: vec![rig(
                "sdr",
                true,
                RigBackendConfig::Tci(TciConfig::default()),
            )],
            ..CatStationConfig::default()
        };
        assert!(rigctld_auto_start_rig(&station).is_none());

        station.rigs.push(rig("off", false, hamlib(true, 4600)));
        station.rigs.push(rig("manual", true, hamlib(false, 4601)));
        assert!(
            rigctld_auto_start_rig(&station).is_none(),
            "disabled or manual Hamlib rigs never start rigctld"
        );

        station.rigs.push(rig("auto", true, hamlib(true, 4602)));
        assert_eq!(rigctld_auto_start_rig(&station).map(|h| h.port), Some(4602));
    }

    #[test]
    fn telemetry_split_state_reaches_the_vfo_panel() {
        let mut app = crate::gui::cat_settings::gui_test_app();
        let st = crate::cat::hamlib::RigState {
            frequency_hz: 14_025_000,
            split_enabled: true,
            connected: true,
            ..Default::default()
        };
        app.update_cat_state_from_telemetry(st.clone(), false);
        assert!(app.cat.vfo_split);

        let st = crate::cat::hamlib::RigState {
            split_enabled: false,
            ..st
        };
        app.update_cat_state_from_telemetry(st, false);
        assert!(!app.cat.vfo_split);
    }

    #[tokio::test]
    async fn occupied_proxy_port_turns_sharing_off() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut app = crate::gui::cat_settings::gui_test_app();
        app.config.cat_sharing_enabled = true;
        app.config.cat_sharing_port = taken.local_addr().unwrap().port();

        app.toggle_cat_proxy_server();
        assert!(
            !app.cat.sharing_active,
            "a proxy that cannot bind is not active"
        );
        assert!(app.cat.proxy_server.is_none());

        // Po zwolnieniu portu ponowne uruchomienie się udaje.
        drop(taken);
        app.toggle_cat_proxy_server();
        assert!(app.cat.sharing_active);
        if let Some(server) = app.cat.proxy_server.take() {
            server.stop();
        }
    }
}
