use super::SpLogApp;
use crate::core::i18n::{Msg, key};
use crate::media::sounds::{self, Chime};

/// Odpowiedzi aplikacji dla funkcji pluginów `worked_before` i `dxcc_of`. `10B.1b` (`C-07`):
/// zapytanie idzie przez pulę czytelników `DbHandle` — baza plikowa odpowiada bez czekania na
/// połączenie piszące, a baza niedostępna (podmiana pliku, wstrzymanie, zamknięcie) daje od
/// razu odpowiedź „nie wiadomo”; interfejs nie zatrzymuje się na zapytaniu pluginu.
pub(crate) struct AppPluginQueries {
    pub db: crate::core::database::DbHandle,
    pub prefix_matcher: std::sync::Arc<crate::core::prefix::PrefixMatcher>,
}

impl crate::plugins::api::PluginQueries for AppPluginQueries {
    fn worked_before(
        &self,
        callsign: &str,
        band: Option<&str>,
        mode: Option<&str>,
    ) -> Option<bool> {
        let (callsign, band, mode) = (
            callsign.to_string(),
            band.map(str::to_string),
            mode.map(str::to_string),
        );
        self.db
            .read_blocking(move |db| db.worked_before(&callsign, band.as_deref(), mode.as_deref()))
            .ok()
    }

    fn dxcc_of(&self, callsign: &str) -> Option<crate::plugins::api::DxccInfo> {
        let info = self.prefix_matcher.lookup(callsign)?;
        Some(crate::plugins::api::DxccInfo {
            country: info.country,
            dxcc: i64::from(info.dxcc),
            continent: info.continent,
            cq_zone: i64::from(info.cqz),
            itu_zone: i64::from(info.ituz),
        })
    }
}

impl SpLogApp {
    /// Wczytanie pluginów użytkownika (Rhai) z katalogu i uruchomienie `on_startup()`.
    pub(super) fn start_plugins(&mut self) {
        let dir = self.plugins_directory();
        if let Ok(started_in) = std::env::current_dir() {
            self.look_for_left_behind_plugins(&started_in, &dir);
        }
        self.services
            .plugin_engine
            .set_enabled(self.config.plugins_enabled);
        self.apply_disabled_plugins();
        self.services.plugin_engine.load_dir(&dir);
        self.connect_plugin_api();
        let total = self.journal_len() as i64;
        self.services.plugin_engine.set_qso_count(total);
        self.services.plugin_engine.run_startup();
    }

    /// Katalog, z którego wczytywane są wtyczki.
    pub(crate) fn plugins_directory(&self) -> std::path::PathBuf {
        crate::plugins::plugins_directory(&self.config.plugins_dir, &self.paths.config_file_path)
    }

    /// Starsze wersje czytały wtyczki z katalogu, z którego uruchomiono program. Takich
    /// skryptów program już nie wykonuje, ale mówi, gdzie leżą i dokąd je przenieść.
    pub(crate) fn look_for_left_behind_plugins(
        &mut self,
        started_in: &std::path::Path,
        dir: &std::path::Path,
    ) {
        let configured = std::path::Path::new(self.config.plugins_dir.trim());
        let old = started_in.join(configured);
        self.plugins_ui.left_behind = Some(old).filter(|old| {
            configured.is_relative()
                && !configured.as_os_str().is_empty()
                && old.canonicalize().ok() != dir.canonicalize().ok()
                && crate::plugins::has_scripts(old)
        });
        if !dir.exists()
            && let Some(text) = self.left_behind_text()
        {
            self.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Warning, text);
        }
    }

    pub(crate) fn left_behind_text(&self) -> Option<String> {
        let old = self.plugins_ui.left_behind.as_ref()?;
        let text = Msg::new(key::PLUGINS_LEFT_BEHIND)
            .arg("old", old.display())
            .arg("new", self.plugins_directory().display())
            .text(self.gui.appearance.language);
        Some(text)
    }

    /// Podłącza do silnika pluginów odpowiedzi aplikacji, plan pasm i język.
    pub fn connect_plugin_api(&self) {
        let engine = &self.services.plugin_engine;
        engine.set_queries(std::sync::Arc::new(AppPluginQueries {
            db: self.services.db.clone(),
            prefix_matcher: std::sync::Arc::clone(&self.services.prefix_matcher),
        }));
        engine.set_bandplan(self.config.active_bandplan().clone());
        engine.set_language(self.gui.appearance.language.code());
    }

    /// Refreshes the read-only state that plugins see. STAGE-V141 #2 (P-11): the snapshot is
    /// rebuilt (string copies + write lock) only when its inputs change; an unchanged frame
    /// costs one hash of borrowed fields.
    pub fn refresh_plugin_snapshot(&mut self) {
        let awards = {
            let guard = self
                .services
                .awards_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            [
                guard.worked_dxcc_all().len() as i64,
                guard.confirmed_dxcc().len() as i64,
                guard.worked_waz().len() as i64,
                guard.worked_was().len() as i64,
                guard.worked_wac().len() as i64,
                guard.worked_iota().len() as i64,
                guard.worked_pota().len() as i64,
                guard.worked_sota().len() as i64,
                guard.worked_wwff().len() as i64,
                guard.worked_pga().len() as i64,
            ]
        };
        let award = self.entry.active_award_status.as_ref();
        let prefix = self.entry.active_prefix_info.as_ref();
        let inputs = PluginSnapshotInputs {
            rig_frequency_hz: self.cat.rig_state.frequency_hz,
            rig_mode: &self.cat.rig_state.mode,
            rig_connected: self.cat.rig_state.connected,
            rotor_azimuth_bits: self.cat.rotor_state.azimuth_deg.to_bits(),
            rotor_elevation_bits: self.cat.rotor_state.elevation_deg.to_bits(),
            my_call: &self.config.station.callsign,
            qso_count: self.journal_len(),
            awards,
            callsign: &self.entry.callsign,
            band: &self.entry.band,
            mode: &self.entry.mode,
            name: &self.entry.name,
            qth: &self.entry.qth,
            gridsquare: &self.entry.grid,
            country: prefix.map_or("", |i| i.country.as_str()),
            dxcc: prefix.map(|i| i.dxcc),
            sota_ref: &self.entry.sota,
            pota_ref: &self.entry.pota,
            wwff_ref: &self.entry.wwff,
            my_sota_ref: &self.entry.my_refs.sota,
            my_pota_ref: &self.entry.my_refs.pota,
            my_wwff_ref: &self.entry.my_refs.wwff,
            pga_ref: &self.entry.pga,
            iota: &self.entry.iota,
            state: &self.entry.state,
            rst_sent: &self.entry.rst_sent,
            rst_rcvd: &self.entry.rst_rcvd,
            comment: &self.entry.comment,
            award_flags: [
                award.is_some_and(|s| s.is_new_dxcc),
                award.is_some_and(|s| s.is_new_band),
                award.is_some_and(|s| s.is_new_mode),
                award.is_some_and(|s| s.is_new_iota),
                award.is_some_and(|s| s.is_new_waz),
                award.is_some_and(|s| s.is_new_was),
                award.is_some_and(|s| s.is_new_wac),
                award.is_some_and(|s| s.is_new_pga),
            ],
        };
        let signature = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            inputs.hash(&mut hasher);
            hasher.finish()
        };
        if self.plugins_ui.snapshot_signature == Some(signature) {
            return;
        }
        let snapshot = inputs.to_snapshot();
        self.services.plugin_engine.set_snapshot(snapshot);
        self.plugins_ui.snapshot_signature = Some(signature);
    }

    /// Dane dla haka `on_qso_logged`: zapisane QSO zamiast formularza, w którym może już być
    /// inna stacja. Następna klatka znów pokazuje wtyczkom formularz.
    pub(crate) fn show_saved_qso_to_plugins(
        &mut self,
        outcome: &crate::core::ingest::IngestOutcome,
    ) {
        self.refresh_plugin_snapshot();
        let mut snapshot = self.services.plugin_engine.snapshot();
        snapshot.last_qso = saved_qso_snapshot(&outcome.qso, &outcome.award_status);
        self.services.plugin_engine.set_snapshot(snapshot);
        self.plugins_ui.snapshot_signature = None;
    }

    /// Odpytuje kanał wyników zapytań POTA/SOTA z akcji pluginów i uruchamia
    /// odpowiadające haki (`on_pota_info` / `on_sota_info`).
    pub fn poll_plugin_lookup(&mut self) {
        let mut result = None;
        if let Some(rx) = &self.plugins_ui.lookup_rx {
            match rx.try_recv() {
                Ok(r) => result = Some(r),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
            self.plugins_ui.lookup_rx = None;
        }
        self.start_next_pota_lookup();
        if let Some(r) = result {
            match r {
                crate::plugins::bridge::PluginLookupResult::Pota {
                    reference,
                    name,
                    active,
                } => {
                    self.services
                        .plugin_engine
                        .run_on_pota_info(&reference, &name, active);
                }
                crate::plugins::bridge::PluginLookupResult::Sota {
                    reference,
                    name,
                    points,
                } => {
                    self.services
                        .plugin_engine
                        .run_on_sota_info(&reference, &name, points);
                }
                crate::plugins::bridge::PluginLookupResult::Error(msg) => {
                    self.show_lookup_error(&msg);
                }
            }
        }
    }

    /// Powód, dla którego zapytanie wtyczki nie ma odpowiedzi.
    pub(crate) fn show_lookup_error(&mut self, reason: &str) {
        self.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Error,
            Msg::new(key::PLUGINS_LOOKUP_ERROR)
                .arg("err", reason)
                .text(self.gui.appearance.language),
        );
    }

    /// Mówi operatorowi, że wtyczka próbowała zrobić coś bez zgody.
    fn show_plugin_refusal(&mut self, message: crate::core::i18n::Key) {
        self.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Warning,
            crate::core::i18n::tr(message, self.gui.appearance.language),
        );
    }

    /// Bramka nadawania z wtyczki (D1): te same bramki F-17 co interakcja operatora
    /// (fokus okna, IME, modal, edycja tekstu), stan `TxArbiter` i upoważnienie F-15.
    /// Odmowa jest pokazywana operatorowi; nic nie jest wysyłane do radia.
    fn plugin_transmit_allowed(&mut self) -> bool {
        use crate::gui::ptt_input::{PttActionSource, PttDispatchOutcome, PttIntent};
        let snapshot =
            self.ptt_input_snapshot(PttActionSource::PluginAutomation, PttIntent::RequestOn);
        let mut probe = PluginGateProbe::default();
        let outcome = self.dispatch_ptt_with_port(snapshot, &mut probe);
        probe.allowed && outcome == PttDispatchOutcome::RequestedOn
    }

    /// Komunikat głosowy z wtyczki (B-10): wyłącznie plik z katalogu nagrań, bramka
    /// operatora, odczyt pliku przed PTT, odtwarzanie poza wątkami tokio z limitem czasu.
    fn transmit_plugin_voice(&mut self, name: &str) {
        let lang = self.gui.appearance.language;
        let path = match crate::media::voice_keyer::plugin_recording_path(
            &self.voice_keyer_recordings_dir(),
            name,
        ) {
            Ok(path) => path,
            Err(e) => {
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Warning,
                    Msg::new(key::PLUGIN_VOICE_REFUSED)
                        .arg("err", e.to_string())
                        .text(lang),
                );
                return;
            }
        };
        if !self.plugin_transmit_allowed() {
            return;
        }
        let snap = self.cat.runtime.snapshot();
        let Some(rig_id) = snap
            .active_tx
            .as_ref()
            .map(|t| t.rig_id.clone())
            .or_else(|| snap.active_rx.as_ref().map(|r| r.rig_id.clone()))
        else {
            self.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                Msg::new(key::PLUGIN_VOICE_REFUSED)
                    .arg(
                        "err",
                        crate::cat::rig::RigError::NotConnected.msg().text(lang),
                    )
                    .text(lang),
            );
            return;
        };
        let rt = self.cat.runtime.clone();
        let notices = self.runtime.notice_sender();
        tokio::spawn(async move {
            if let Err(err) = play_plugin_voice(rt, rig_id, path).await {
                notices.send(
                    crate::gui::state::ToastSeverity::Warning,
                    Msg::new(key::PLUGIN_VOICE_REFUSED).arg("err", err),
                );
            }
        });
    }

    /// Wykonuje polecenia zakolejkowane przez pluginy Rhai i pobiera powiadomienia `notify(...)`.
    pub fn process_plugin_commands(&mut self) {
        for message in self.services.plugin_engine.drain_notifications() {
            self.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Info, message);
        }

        let commands = self.services.plugin_engine.drain_commands();
        // Skrypt może zlecić wiele obrotów naraz; antena dostaje tylko ostatni.
        let mut turn_to = None;
        for cmd in commands {
            match cmd {
                crate::plugins::bridge::PluginCommand::SendCw { text } => {
                    // D1: CW z wtyczki przechodzi przez bramkę operatora F-17/F-15 i stan
                    // arbitra TX, zanim trafi do klucza.
                    if self.plugin_transmit_allowed() {
                        self.transmit_cw_macro(&text);
                    }
                }
                crate::plugins::bridge::PluginCommand::SendVoice { text } => {
                    if text.trim().to_lowercase().ends_with(".wav") {
                        self.transmit_plugin_voice(&text);
                    } else {
                        self.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Info,
                            Msg::new(key::PLUGIN_VOICE_ANNOUNCEMENT)
                                .arg("text", &text)
                                .text(self.gui.appearance.language),
                        );
                    }
                }
                crate::plugins::bridge::PluginCommand::Rotate {
                    azimuth_deg,
                    elevation_deg,
                } => {
                    turn_to = Some((azimuth_deg, elevation_deg));
                }
                crate::plugins::bridge::PluginCommand::Spot {
                    dx_call,
                    freq_khz,
                    comment,
                } => {
                    self.publish_local_spot(&dx_call, freq_khz, &comment);
                }
                crate::plugins::bridge::PluginCommand::SetQsoField { field, value } => {
                    if self.config.plugins_may_edit_qso {
                        self.apply_qso_field(&field, &value);
                    } else {
                        self.show_plugin_refusal(key::PLUGINS_FIELDS_REFUSED);
                    }
                }
                crate::plugins::bridge::PluginCommand::PlaySound { name } => {
                    self.play_plugin_sound(&name);
                }
                crate::plugins::bridge::PluginCommand::PotaLookup { reference } => {
                    self.trigger_pota_lookup(&reference);
                }
                crate::plugins::bridge::PluginCommand::SotaLookup { reference } => {
                    self.trigger_sota_lookup(&reference);
                }
                crate::plugins::bridge::PluginCommand::Notify { message } => {
                    self.gui
                        .chrome
                        .push_status_toast(crate::gui::state::ToastSeverity::Info, message);
                }
                crate::plugins::bridge::PluginCommand::SwitchPage { name } => {
                    let wanted = name.trim().to_lowercase();
                    if let Some(index) = self
                        .workspace_pages()
                        .iter()
                        .position(|page| page.name.to_lowercase() == wanted)
                    {
                        self.switch_workspace_page(index);
                    }
                }
            }
        }
        if let Some((azimuth_deg, elevation_deg)) = turn_to {
            if self.config.plugins_may_rotate {
                self.rotate_antenna_to_el(azimuth_deg, elevation_deg);
            } else {
                self.show_plugin_refusal(key::PLUGINS_ROTOR_REFUSED);
            }
        }
    }

    /// Wstawia lokalny spot DX (akcja `spot`). Kanał wysyłki telnetowej klastra
    /// nie jest dostępny dla pluginów, więc spot pojawia się w panelu klastra.
    ///
    /// Spot przechodzi przez agregator spotów (`F-LOW-10`): częstotliwość `NaN` /
    /// `INFINITY` / spoza zakresu jest odrzucana, tekst traci ANSI i znaki sterujące,
    /// a spoty lokalne mają własny limit, więc wtyczka nie powiększa listy bez końca.
    pub(crate) fn publish_local_spot(&mut self, dx_call: &str, freq_khz: f64, comment: &str) {
        let band_str = crate::core::bandplan::get_band_by_freq((freq_khz * 1000.0) as u64)
            .map_or_else(|| "HF".to_string(), |b| b.name.to_string());
        let is_ft8 = comment.to_uppercase().contains("FT8");
        let spot = crate::cluster::telnet::DxSpot {
            frequency_khz: freq_khz,
            dx_call: dx_call.to_string(),
            spotter: self.config.station.callsign.clone(),
            comment: comment.to_string(),
            time_utc: jiff::Timestamp::now().strftime("%H%M").to_string(),
            band: band_str,
            is_ft8,
            is_skimmer: false,
            received_at: jiff::Timestamp::now().as_second(),
            coords: None,
            awards: crate::cluster::spot_awards::SpotAwards::default(),
            origin: crate::cluster::aggregator::SpotOrigin::new(
                crate::cluster::aggregator::SpotSource::Local,
            ),
            rbn: None,
        };
        if !self.ingest_spot(spot).is_accepted() {
            return;
        }
        let spot = &self.cluster.spots[0];
        let (dx_call, freq_khz) = (spot.dx_call.clone(), spot.frequency_khz);
        self.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Info,
            crate::core::i18n::Msg::new(crate::core::i18n::key::PLUGINS_LOCAL_SPOT)
                .arg("call", &dx_call)
                .arg("freq", format!("{freq_khz:.1}"))
                .text(self.gui.appearance.language),
        );
    }

    /// Odtwarza dźwięk powiadomienia o zadanej nazwie (akcja `play_sound`).
    pub(crate) fn play_plugin_sound(&mut self, name: &str) {
        match name.trim().to_lowercase().as_str() {
            // `alert`: nazwa z wbudowanej wtyczki o nowym kraju w WSJT-X.
            "new_dxcc" | "atno" | "alert" => sounds::play(Chime::NewDxcc),
            "duplicate" | "dupe" => sounds::play(Chime::Duplicate),
            "new_iota" | "iota" => sounds::play(Chime::NewIota),
            "qso_saved" | "saved" => sounds::play(Chime::QsoSaved),
            "band_opened" | "band" => sounds::play(Chime::BandOpened),
            _ => {
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Warning,
                    Msg::new(key::PLUGIN_UNKNOWN_SOUND)
                        .arg("name", name)
                        .text(self.gui.appearance.language),
                );
            }
        }
    }
}

/// Kanał próbny bramki wtyczek: rejestruje, że dispatcher F-17 zezwoliłby na PTT ON,
/// i niczego nie wysyła. Właściwe żądanie TX wykonuje dopiero ścieżka wtyczki.
#[derive(Debug, Default)]
struct PluginGateProbe {
    allowed: bool,
}

impl crate::gui::ptt_input::PttTransmitPort for PluginGateProbe {
    fn request_on(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        self.allowed = true;
        Ok(())
    }

    fn request_off(&mut self) -> Result<(), crate::gui::ptt_input::PttPortError> {
        Ok(())
    }
}

/// Powód, dla którego komunikat głosowy wtyczki nie został nadany do końca.
#[derive(Debug)]
pub(super) enum PluginVoiceError {
    /// Nagranie nie dało się otworzyć, zdekodować albo odtworzyć.
    Recording(crate::media::voice_keyer::VoiceKeyerError),
    /// `TxArbiter` nie potwierdził załączenia albo zwolnienia PTT.
    Transmit(crate::cat::runtime::CatRuntimeError),
    /// Zadanie odtwarzania zakończyło się nieoczekiwanie.
    Interrupted,
    /// Odtwarzanie przekroczyło limit i zostało przerwane.
    TimedOut(std::time::Duration),
}

impl std::fmt::Display for PluginVoiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Recording(e) => write!(f, "{e}"),
            Self::Transmit(e) => write!(f, "{e}"),
            Self::Interrupted => write!(f, "playback task ended unexpectedly"),
            Self::TimedOut(limit) => write!(f, "playback exceeded {limit:?}"),
        }
    }
}

/// Odtwarza nagranie wtyczki z kluczowaniem przez `TxArbiter` (B-10).
///
/// Kolejność: odczyt i dekodowanie pliku, dopiero potem PTT; odtwarzanie w puli wątków
/// blokujących (nie blokuje wątków tokio, w tym awaryjnego zwolnienia PTT) z limitem
/// [`crate::media::voice_keyer::MAX_PLUGIN_VOICE_DURATION`]; PTT jest zwalniane zawsze.
pub(super) async fn play_plugin_voice(
    rt: crate::cat::runtime::CatRuntime,
    rig_id: crate::cat::routing::RigId,
    path: std::path::PathBuf,
) -> Result<(), PluginVoiceError> {
    use crate::media::voice_keyer::{
        MAX_PLUGIN_VOICE_DURATION, play_wav_file, probe_wav_file, request_stop,
    };
    const PTT_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);

    let probe_path = path.clone();
    let duration = tokio::task::spawn_blocking(move || probe_wav_file(&probe_path))
        .await
        .map_err(|_| PluginVoiceError::Interrupted)?
        .map_err(PluginVoiceError::Recording)?;

    rt.request_tx_confirmed(rig_id.clone(), PTT_TIMEOUT)
        .await
        .map_err(PluginVoiceError::Transmit)?;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let limit = duration.map_or(MAX_PLUGIN_VOICE_DURATION, |d| {
        (d + std::time::Duration::from_secs(5)).min(MAX_PLUGIN_VOICE_DURATION)
    });
    let play_path = path.to_string_lossy().into_owned();
    let mut playback = tokio::task::spawn_blocking(move || play_wav_file(&play_path));
    let played = if let Ok(joined) = tokio::time::timeout(limit, &mut playback).await {
        joined
            .map_err(|_| PluginVoiceError::Interrupted)
            .and_then(|r| r.map_err(PluginVoiceError::Recording))
    } else {
        request_stop();
        let _ = playback.await;
        Err(PluginVoiceError::TimedOut(limit))
    };

    let released = rt
        .release_tx_confirmed(rig_id, PTT_TIMEOUT)
        .await
        .map_err(PluginVoiceError::Transmit);
    played.and(released)
}

/// Pola zapisanego QSO dla funkcji wtyczek `qso_field` i `is_new`.
fn saved_qso_snapshot(
    qso: &crate::core::qso::QsoRecord,
    award: &crate::core::awards::QsoAwardStatus,
) -> crate::plugins::bridge::QsoSnapshot {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    crate::plugins::bridge::QsoSnapshot {
        callsign: qso.callsign.clone(),
        band: qso.band.clone(),
        mode: qso.mode.clone(),
        freq_mhz: qso.freq.unwrap_or(0.0),
        name: text(&qso.name),
        qth: text(&qso.qth),
        gridsquare: text(&qso.gridsquare),
        country: text(&qso.country),
        dxcc: qso.dxcc.map(|d| d.to_string()).unwrap_or_default(),
        sota_ref: text(&qso.sota_ref),
        pota_ref: text(&qso.pota_ref),
        wwff_ref: text(&qso.wwff_ref),
        my_sota_ref: text(&qso.my_sota_ref),
        my_pota_ref: text(&qso.my_pota_ref),
        my_wwff_ref: text(&qso.my_wwff_ref),
        pga_ref: text(&qso.pga_ref),
        iota: text(&qso.iota),
        state: text(&qso.state),
        rst_sent: qso.rst_sent.clone(),
        rst_rcvd: qso.rst_rcvd.clone(),
        comment: text(&qso.comment),
        is_atno: award.is_new_dxcc,
        is_new_band: award.is_new_band,
        is_new_mode: award.is_new_mode,
        is_new_iota: award.is_new_iota,
        is_new_waz: award.is_new_waz,
        is_new_was: award.is_new_was,
        is_new_wac: award.is_new_wac,
        is_new_pga: award.is_new_pga,
    }
}

/// Borrowed inputs of the plugin snapshot (STAGE-V141 #2, P-11). The snapshot is built only
/// from these fields and their hash decides whether it is rebuilt, so an input cannot be left
/// out of the change check. Floats are kept as bit patterns so the struct can be hashed.
#[derive(Hash)]
struct PluginSnapshotInputs<'a> {
    rig_frequency_hz: u64,
    rig_mode: &'a str,
    rig_connected: bool,
    rotor_azimuth_bits: u32,
    rotor_elevation_bits: u32,
    my_call: &'a str,
    qso_count: usize,
    /// DXCC worked/confirmed, WAZ, WAS, WAC, IOTA, POTA, SOTA, WWFF, PGA.
    awards: [i64; 10],
    callsign: &'a str,
    band: &'a str,
    mode: &'a str,
    name: &'a str,
    qth: &'a str,
    gridsquare: &'a str,
    country: &'a str,
    dxcc: Option<u32>,
    sota_ref: &'a str,
    pota_ref: &'a str,
    wwff_ref: &'a str,
    my_sota_ref: &'a str,
    my_pota_ref: &'a str,
    my_wwff_ref: &'a str,
    pga_ref: &'a str,
    iota: &'a str,
    state: &'a str,
    rst_sent: &'a str,
    rst_rcvd: &'a str,
    comment: &'a str,
    /// ATNO, new band, new mode, new IOTA, new WAZ, new WAS, new WAC, new PGA.
    award_flags: [bool; 8],
}

impl PluginSnapshotInputs<'_> {
    fn to_snapshot(&self) -> crate::plugins::bridge::PluginSnapshot {
        let freq_mhz = self.rig_frequency_hz as f64 / 1_000_000.0;
        let [
            dxcc_worked,
            dxcc_confirmed,
            waz_worked,
            was_worked,
            wac_worked,
            iota_worked,
            pota_parks_worked,
            sota_summits_worked,
            wwff_areas_worked,
            pga_gminas_worked,
        ] = self.awards;
        let [
            is_atno,
            is_new_band,
            is_new_mode,
            is_new_iota,
            is_new_waz,
            is_new_was,
            is_new_wac,
            is_new_pga,
        ] = self.award_flags;
        crate::plugins::bridge::PluginSnapshot {
            rig_freq_mhz: freq_mhz,
            rig_mode: self.rig_mode.to_string(),
            rig_band: self.band.to_string(),
            rig_connected: self.rig_connected,
            rotor_azimuth_deg: f32::from_bits(self.rotor_azimuth_bits),
            rotor_elevation_deg: f32::from_bits(self.rotor_elevation_bits),
            my_call: self.my_call.to_string(),
            qso_count: self.qso_count as i64,
            awards: crate::plugins::bridge::AwardSnapshot {
                dxcc_worked,
                dxcc_confirmed,
                waz_worked,
                was_worked,
                wac_worked,
                iota_worked,
                pota_parks_worked,
                sota_summits_worked,
                wwff_areas_worked,
                pga_gminas_worked,
            },
            last_qso: crate::plugins::bridge::QsoSnapshot {
                callsign: self.callsign.to_string(),
                band: self.band.to_string(),
                mode: self.mode.to_string(),
                freq_mhz,
                name: self.name.to_string(),
                qth: self.qth.to_string(),
                gridsquare: self.gridsquare.to_string(),
                country: self.country.to_string(),
                dxcc: self.dxcc.map(|d| d.to_string()).unwrap_or_default(),
                sota_ref: self.sota_ref.to_string(),
                pota_ref: self.pota_ref.to_string(),
                wwff_ref: self.wwff_ref.to_string(),
                my_sota_ref: self.my_sota_ref.to_string(),
                my_pota_ref: self.my_pota_ref.to_string(),
                my_wwff_ref: self.my_wwff_ref.to_string(),
                pga_ref: self.pga_ref.to_string(),
                iota: self.iota.to_string(),
                state: self.state.to_string(),
                rst_sent: self.rst_sent.to_string(),
                rst_rcvd: self.rst_rcvd.to_string(),
                comment: self.comment.to_string(),
                is_atno,
                is_new_band,
                is_new_mode,
                is_new_iota,
                is_new_waz,
                is_new_was,
                is_new_wac,
                is_new_pga,
            },
        }
    }
}
