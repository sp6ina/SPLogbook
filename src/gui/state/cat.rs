// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cat::hamlib::RigState;
use crate::cat::rotor::RotorState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CatConnection {
    #[default]
    Serial,
    Tcp,
}

impl CatConnection {
    pub fn as_str(&self) -> &'static str {
        match self {
            CatConnection::Serial => "serial",
            CatConnection::Tcp => "tcp",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VfoState {
    pub split_offset_khz: f64,
    /// Filtr z przycisku panelu, który przyjęło radio. Pusty, gdy program go nie zna.
    pub filter_preset: String,
    /// Emisja, dla której radio przyjęło ten filtr: inna emisja ma w radiu swój filtr.
    pub filter_mode: String,
    pub preamp_att: String,
    pub nb_nr: bool,
    pub agc_speed: String,
    /// Czy częstotliwość VFO pochodzi z radia, strojenia, spotu, WSJT-X albo JS8Call.
    /// `false` oznacza wartość startową wyświetlacza, która nie może trafić do QSO.
    pub frequency_known: bool,
    /// Znaną częstotliwość ustawił operator (spot, strojenie, WSJT-X, JS8Call), a radio jej
    /// jeszcze nie potwierdziło odczytem. Taka częstotliwość przetrwa brak odczytu z radia.
    pub frequency_from_operator: bool,
}

impl Default for VfoState {
    fn default() -> Self {
        Self {
            split_offset_khz: 1.0,
            filter_preset: String::new(),
            filter_mode: String::new(),
            preamp_att: "OFF".to_string(),
            nb_nr: false,
            agc_speed: "FAST".to_string(),
            frequency_known: false,
            frequency_from_operator: false,
        }
    }
}

/// Lokalne demony Hamlib w GUI.
#[derive(Default)]
pub struct HamlibDaemonState {
    /// `rigctld` uruchomiony przez program (połączenie szeregowe z auto-startem).
    pub rigctld_supervisor: Option<crate::cat::supervisor::RigctldSupervisor>,
    /// Typ połączenia wybrany w ustawieniach, osobno dla każdego radia.
    pub connections: std::collections::HashMap<crate::cat::routing::RigId, CatConnection>,
    /// D-26: wykrywanie `rigctld`/`rotctld` i Flatpaka w tle (panel CAT i rotora).
    pub daemons: crate::cat::hamlib_tools::DaemonProbe,
}

pub struct CatState {
    pub rig_state: RigState,
    pub rotor_state: RotorState,
    pub connected: bool,
    pub vfo_split: bool,
    pub test_result: Option<String>,
    pub rotor_test_result: Option<String>,
    pub tci_test_result: Option<String>,
    pub model_search: String,
    /// Lokalne demony Hamlib: uruchamiany `rigctld` i wykrywanie D-26.
    pub hamlib: HamlibDaemonState,
    /// Położenia odczytane z rotora po poleceniu.
    pub rotor_ack_tx: std::sync::mpsc::Sender<RotorState>,
    pub rotor_ack_rx: std::sync::mpsc::Receiver<RotorState>,
    /// Numer ostatniego polecenia dla rotora: starsze przestają czytać położenie.
    pub(crate) rotor_command: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub ptt_active: bool,
    /// Zatrzymania przez watchdoga TX, o których operator już wie.
    pub(crate) watchdog_notices: crate::gui::tx_status::WatchdogNotices,
    /// Okno stanu TX (`3.14`).
    pub(crate) tx_window: crate::gui::tx_status_window::TxStatusWindow,
    /// „STOP nadawania”, które czeka na potwierdzenia.
    pub(crate) stop_watch: Option<crate::gui::tx_stop_watch::StopWatch>,
    pub mfg_selected: String,
    pub sharing_active: bool,
    pub shared_state: std::sync::Arc<std::sync::RwLock<crate::cat::hamlib::RigState>>,
    pub proxy_server: Option<std::sync::Arc<crate::cat::server::HamlibProxyServer>>,
    pub proxy_rx: Option<tokio::sync::broadcast::Receiver<crate::cat::server::RigServerCommand>>,
    pub poll_abort: Option<tokio::task::AbortHandle>,
    pub runtime: crate::cat::runtime::CatRuntime,
    pub probe_rx: Option<
        std::sync::mpsc::Receiver<(
            u64,
            Result<crate::cat::backend::RigProbeResult, crate::cat::rig::RigError>,
        )>,
    >,
    pub probe_running: bool,
    pub probe_result:
        Option<Result<crate::cat::backend::RigProbeResult, crate::cat::rig::RigError>>,
    /// Radio i ustawienia, których dotyczy wynik testu połączenia.
    pub(crate) probed_rig: Option<crate::cat::config::RigConfig>,
    /// Ustawienia CAT sprzed otwarcia okna: do zamknięcia okna tylko one trafiają do pliku.
    pub(crate) saved_settings: Option<Box<crate::core::profile_links::CatSettings>>,
    /// Radio, o którego usunięcie program właśnie pyta.
    pub(crate) removing_rig: Option<crate::cat::routing::RigId>,
    pub probe_state: crate::cat::probe::ProbeState,
    pub probe_generation: u64,
    pub probe_task: Option<tokio::task::JoinHandle<()>>,
    pub start_rx: Option<
        std::sync::mpsc::Receiver<
            Result<crate::cat::runtime::CatRuntime, crate::cat::runtime::CatRuntimeError>,
        >,
    >,
    pub selected_rig_idx: usize,
    pub form_cache: crate::gui::cat_settings::FormVariantCache,
    pub vfo: VfoState,
}

/// Stan interakcji PTT w warstwie GUI (F-17).
///
/// Domyślnie **wszystkie bramki są zamknięte**, więc PTT nie może zadziałać, dopóki
/// `handle_input_and_shortcuts` nie wyliczy ich z wiarygodnego API egui w bieżącej klatce.
pub struct PttUiState {
    /// Bramki wejściowe wyliczone w bieżącej klatce.
    pub gates: crate::gui::shortcuts::ShortcutGates,
    /// Deterministyczny detektor kompozycji IME.
    pub ime: crate::gui::ptt_input::PttImeTracker,
    /// Strażnik dokładnie jednej próby OFF po utracie fokusu okna.
    pub focus_release: crate::gui::ptt_input::PttFocusReleaseGuard,
    /// Ostatni jawny wynik centralnego dispatchera PTT (diagnostyka i testy).
    pub last_outcome: Option<crate::gui::ptt_input::PttDispatchOutcome>,
}

impl Default for PttUiState {
    fn default() -> Self {
        Self {
            gates: crate::gui::shortcuts::ShortcutGates::fail_closed(),
            ime: crate::gui::ptt_input::PttImeTracker::new(),
            focus_release: crate::gui::ptt_input::PttFocusReleaseGuard::new(),
            last_outcome: None,
        }
    }
}

impl CatState {
    /// Ustawia rzeczywistą częstotliwość pracy (strojenie, spot, program cyfrowy).
    pub fn set_known_frequency(&mut self, freq_hz: u64) {
        self.rig_state.frequency_hz = freq_hz;
        self.vfo.frequency_known = true;
        self.vfo.frequency_from_operator = true;
    }

    /// Ustawia split w stanie lokalnym, do czasu odczytu z radia. Bez splitu nie ma osobnej
    /// częstotliwości nadawania.
    pub fn set_known_split(&mut self, enabled: bool) {
        self.rig_state.split_enabled = enabled;
        self.vfo_split = enabled;
        if !enabled {
            self.rig_state.tx_frequency_hz = None;
        }
    }

    /// Przyjmuje częstotliwość z odczytu radia i zwraca częstotliwość do pokazania w VFO.
    ///
    /// Odczyt `> 0` jest rzeczywistą częstotliwością radia. Odczyt `0` (radio nie zna
    /// częstotliwości, np. FlexRadio bez slice'a) zostawia na wyświetlaczu bieżącą wartość;
    /// pozostaje ona znana tylko wtedy, gdy ustawił ją operator.
    pub fn accept_radio_frequency(&mut self, freq_hz: u64) -> u64 {
        if freq_hz > 0 {
            self.vfo.frequency_known = true;
            self.vfo.frequency_from_operator = false;
            freq_hz
        } else {
            self.forget_unconfirmed_radio_frequency();
            self.rig_state.frequency_hz
        }
    }

    /// Sesja CAT bez odczytu częstotliwości: wcześniejszy odczyt radia nie jest już pewny,
    /// a częstotliwość ustawiona przez operatora zostaje do pierwszego odczytu.
    pub fn forget_unconfirmed_radio_frequency(&mut self) {
        self.vfo.frequency_known &= self.vfo.frequency_from_operator;
    }

    /// Częstotliwość do pokazania: nieznana jest „—”, a nie wartością startową wyświetlacza.
    #[must_use]
    pub fn shown_mhz(&self) -> String {
        if self.vfo.frequency_known {
            format!(
                "{:.3} MHz",
                self.rig_state.frequency_hz as f64 / 1_000_000.0
            )
        } else {
            "— MHz".to_string()
        }
    }

    /// Częstotliwość (MHz) do zapisu w QSO z pasma `band`: tylko znana i leżąca w tym paśmie.
    pub fn qso_frequency_mhz(&self, band: &str) -> Option<f64> {
        if !self.vfo.frequency_known {
            return None;
        }
        crate::core::bandplan::freq_mhz_in_band(self.rig_state.frequency_hz, band)
    }

    pub fn get_cached_rig_state(
        &self,
        rig_id: &crate::cat::routing::RigId,
    ) -> Option<&crate::cat::hamlib::RigState> {
        self.form_cache.rig_cache.get(rig_id)
    }

    pub fn set_cached_rig_state(
        &mut self,
        rig_id: crate::cat::routing::RigId,
        state: crate::cat::hamlib::RigState,
    ) {
        self.form_cache.rig_cache.insert(rig_id, state);
    }
}

impl Default for CatState {
    fn default() -> Self {
        let (rotor_ack_tx, rotor_ack_rx) = std::sync::mpsc::channel();
        Self {
            rig_state: RigState::default(),
            rotor_state: RotorState::default(),
            connected: false,
            vfo_split: false,
            test_result: None,
            rotor_test_result: None,
            tci_test_result: None,
            model_search: String::new(),
            hamlib: HamlibDaemonState::default(),
            rotor_ack_tx,
            rotor_ack_rx,
            rotor_command: std::sync::Arc::default(),
            ptt_active: false,
            watchdog_notices: crate::gui::tx_status::WatchdogNotices::default(),
            tx_window: crate::gui::tx_status_window::TxStatusWindow::default(),
            stop_watch: None,
            mfg_selected: String::new(),
            sharing_active: false,
            shared_state: std::sync::Arc::new(std::sync::RwLock::new(RigState::default())),
            proxy_server: None,
            proxy_rx: None,
            poll_abort: None,
            runtime: crate::cat::runtime::CatRuntime::default(),
            probe_rx: None,
            probe_running: false,
            probe_result: None,
            probed_rig: None,
            saved_settings: None,
            removing_rig: None,
            probe_state: crate::cat::probe::ProbeState::Idle,
            probe_generation: 0,
            probe_task: None,
            start_rx: None,
            selected_rig_idx: 0,
            form_cache: crate::gui::cat_settings::FormVariantCache::default(),
            vfo: VfoState::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cat_state_default_is_disconnected_neutral() {
        let state = CatState::default();
        assert!(!state.connected);
        assert!(!state.ptt_active);
        assert!(!state.vfo_split);
        assert!(state.hamlib.connections.is_empty());
        assert_eq!(state.vfo.filter_preset, "", "nobody chose a filter");
        assert!(state.test_result.is_none());
        assert!(state.rotor_test_result.is_none());
        assert!(state.tci_test_result.is_none());
        assert!(state.proxy_server.is_none());
        assert!(state.poll_abort.is_none());
        assert!(!state.probe_running);
        assert_eq!(state.probe_generation, 0);
        assert_eq!(state.rig_state.frequency_hz, 0);
        assert!(!state.vfo.frequency_known);
        assert_eq!(state.rotor_state.azimuth_deg, 0.0);
        assert_eq!(state.rotor_state.elevation_deg, 0.0);
        assert_eq!(state.vfo.split_offset_khz, 1.0);
        assert!(state.form_cache.rig_cache.is_empty());
    }

    /// `3.12` / `3.13`: odczyt bez częstotliwości nie wymyśla jej i nie kasuje częstotliwości
    /// operatora; pierwszy rzeczywisty odczyt ją zastępuje.
    #[test]
    fn a_reading_without_frequency_keeps_only_the_operator_frequency() {
        let mut state = CatState::default();
        assert_eq!(state.accept_radio_frequency(0), 0);
        assert!(!state.vfo.frequency_known, "the start value stays unknown");
        assert_eq!(state.qso_frequency_mhz("20m"), None);

        state.set_known_frequency(7_025_000);
        assert_eq!(state.accept_radio_frequency(0), 7_025_000);
        state.forget_unconfirmed_radio_frequency();
        assert!(state.vfo.frequency_known, "the spot frequency survives");
        assert_eq!(state.qso_frequency_mhz("40m"), Some(7.025));
        assert_eq!(state.qso_frequency_mhz("20m"), None, "another band");

        assert_eq!(state.accept_radio_frequency(14_074_000), 14_074_000);
        assert!(state.vfo.frequency_known && !state.vfo.frequency_from_operator);
        state.rig_state.frequency_hz = 14_074_000;
        assert_eq!(state.accept_radio_frequency(0), 14_074_000);
        assert!(
            !state.vfo.frequency_known,
            "a lost radio reading is not kept"
        );
        assert_eq!(state.qso_frequency_mhz("20m"), None);
    }
}
