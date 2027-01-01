use super::SpLogApp;
use crate::core::i18n::{Msg, key, tr};
use crate::core::profile_links::CatSettings;
use crate::core::station::{AppConfig, EquipmentItem};

impl SpLogApp {
    /// Cyklicznie przełącza motyw kolorystyczny (Dark -> Daylight -> High-Contrast).
    pub fn cycle_theme(&mut self) {
        let all = crate::gui::theme::ThemePreset::ALL;
        let idx = all
            .iter()
            .position(|t| t.id() == self.gui.appearance.theme_preset.id())
            .unwrap_or(0);
        self.gui.appearance.theme_preset = all[(idx + 1) % all.len()];
        self.save_station_config();
        let lang = self.gui.appearance.language;
        let text = crate::core::i18n::Msg::new(crate::core::i18n::key::THEME_CHANGED_TOAST)
            .arg("theme", self.gui.appearance.theme_preset.label(lang))
            .text(lang);
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Info, text);
    }

    /// Tworzy zaktualizowaną strukturę [`AppConfig`] odzwierciedlającą bieżący stan aplikacji.
    pub fn snapshot_config(&self) -> AppConfig {
        let is_configured = if self.gui.chrome.show_welcome_wizard {
            false
        } else {
            !self.config.station.callsign.is_empty() && self.config.station.callsign != "N0CALL"
        };
        let mut cfg = self.config.clone();
        cfg.schema_version = crate::core::station::CURRENT_CONFIG_SCHEMA_VERSION;
        cfg.secret_store_id.clone_from(&self.paths.secret_store_id);
        cfg.is_configured = is_configured;
        cfg.dark_theme = self.gui.appearance.theme_preset.is_dark();
        cfg.theme_preset = self.gui.appearance.theme_preset.id().to_string();
        cfg.rest_api_enabled = self.runtime.rest_api_enabled;
        cfg.operator_assistant_enabled =
            self.views.panel(crate::gui::state::Tile::Assistant).visible;
        cfg.propagation_history
            .clone_from(&self.solar.propagation_history);

        cfg.wol_mac
            .clone_from(&self.gui.dialogs.wol_dialog.mac_address);
        cfg.wol_ip
            .clone_from(&self.gui.dialogs.wol_dialog.broadcast_ip);
        cfg.wol_port = self.gui.dialogs.wol_dialog.port;

        cfg.js8call_enabled = self.digital.js8call_enabled;
        cfg.js8call_host.clone_from(&self.digital.js8call_host);
        cfg.js8call_port = self.digital.js8call_port;

        cfg.current_language = self.gui.appearance.language.code().to_string();
        cfg.dock_layout = self.serialize_dock_layout();

        cfg.panel_vfo = self.views.panel_vfo.clone();
        cfg.panel_qso = self.views.panel_qso.clone();
        cfg.panel_log = self.views.panel_log.clone();
        cfg.panel_cluster = self.views.panel_cluster.clone();
        cfg.panel_solar = self.views.panel_solar.clone();
        cfg.panel_bandmap = self.views.panel_bandmap.clone();
        cfg.panel_satellites = self.views.panel_satellites.clone();
        cfg.panel_world_map = self.views.panel_world_map.clone();
        cfg.panel_waterfall = self.views.panel_waterfall.clone();
        cfg.module_panels = self.views.module_panels();
        cfg.ui_state = self.ui_state_snapshot();
        cfg.cw.macros.clone_from(&self.cw.macros);
        cfg
    }

    /// Stan interfejsu do zapisania w konfiguracji (STAGE-V140-S5).
    pub fn ui_state_snapshot(&self) -> crate::core::station::UiStateConfig {
        crate::core::station::UiStateConfig {
            log_page_size: self.log_view.page_size,
            cluster_band: self.cluster.filter_band_selection.clone(),
            cluster_mode: self.cluster.filter_mode_selection.clone(),
            cluster_status: self.cluster.filter_status.clone(),
            cluster_contest: self.cluster.filter_contest.clone(),
            cluster_source: self.cluster.filter_source.clone(),
            cluster_pota_sota_only: self.cluster.filter_pota_sota_only,
            waterfall: self.gui.dialogs.waterfall_panel.settings(),
            duplicates_match_date: self.duplicates.match_date,
            contest_name: self.contest.name.clone(),
            contest_next_serial: self.contest.stx,
            contest_session: self.contest.session.clone(),
        }
    }

    /// Przywraca zapisany stan interfejsu; niepoprawne wartości wracają do domyślnych.
    pub fn apply_ui_state(&mut self, state: &crate::core::station::UiStateConfig) {
        let defaults = crate::core::station::UiStateConfig::default();
        let or_default = |value: &str, default: &str| {
            if value.trim().is_empty() {
                default.to_string()
            } else {
                value.to_string()
            }
        };
        self.log_view.page_size =
            if crate::gui::state::log_view::LOG_PAGE_SIZES.contains(&state.log_page_size) {
                state.log_page_size
            } else {
                defaults.log_page_size
            };
        self.cluster.filter_band_selection =
            or_default(&state.cluster_band, &defaults.cluster_band);
        self.cluster.filter_mode_selection =
            or_default(&state.cluster_mode, &defaults.cluster_mode);
        self.cluster.filter_status = or_default(&state.cluster_status, &defaults.cluster_status);
        self.cluster.filter_contest = or_default(&state.cluster_contest, &defaults.cluster_contest);
        self.cluster.filter_source = or_default(&state.cluster_source, &defaults.cluster_source);
        self.cluster.filter_pota_sota_only = state.cluster_pota_sota_only;
        self.gui
            .dialogs
            .waterfall_panel
            .apply_settings(&state.waterfall);
        self.duplicates.match_date = state.duplicates_match_date;
        self.contest.name = or_default(&state.contest_name, &defaults.contest_name);
        self.contest.stx = state.contest_next_serial.max(1);
        self.contest.session = state
            .contest_session
            .clone()
            .filter(|s| !s.contest_id.is_empty());
        let session = self.contest.session.as_ref();
        let per_band = session.map(crate::core::contest_session::ContestSession::numbers_per_band);
        self.contest.numbered_per_band = per_band;
        // Sesja z `1.5.0` nie ma liczników pasm, a wspólny mówi, że numery już były.
        let counted = self.contest.session.as_ref();
        self.contest.serials_from_log = per_band == Some(true)
            && self.contest.stx > 1
            && counted.is_some_and(|s| s.band_serials.is_empty());
    }

    /// Przeładowuje lokalny callbook z bieżącymi ustawieniami pamięci podręcznej.
    pub fn reload_local_callbook(&mut self) {
        let cache_path = if self.config.callbook_cache_enabled {
            self.paths
                .active_db_path
                .parent()
                .map(|p| p.join("callbook_cache.db"))
        } else {
            None
        };
        self.services.local_callbook = std::sync::Arc::new(
            crate::core::callbook::LocalCallbook::new()
                .with_cache(cache_path, self.config.callbook_cache_ttl_days),
        );
    }

    /// Tworzy zaktualizowaną strukturę [`AppConfig`] odzwierciedlającą bieżący stan aplikacji.
    pub fn build_app_config(&self) -> AppConfig {
        self.snapshot_config()
    }

    /// Jawny zapis ustawień (Ctrl+S, pasek trybu awaryjnego, koniec kreatora). W trybie
    /// awaryjnym konfiguracji najpierw pyta, czy nadpisać plik (H-07).
    pub fn save_station_config_explicitly(&mut self) {
        if !self.paths.config_auto_save_disabled {
            self.save_station_config();
        } else if self.confirm_config_overwrite() {
            self.save_station_config_after_recovery();
        }
    }

    /// Kończy tryb awaryjny konfiguracji po zgodzie operatora i zapisuje ustawienia.
    pub fn save_station_config_after_recovery(&mut self) {
        self.paths.config_auto_save_disabled = false;
        self.save_station_config();
    }

    fn confirm_config_overwrite(&self) -> bool {
        let lang = self.gui.appearance.language;
        let answer = rfd::MessageDialog::new()
            .set_title(tr(key::CONFIG_RECOVERY_CONFIRM_TITLE, lang))
            .set_description(
                Msg::new(key::CONFIG_RECOVERY_CONFIRM_BODY)
                    .arg("path", self.paths.config_file_path.display())
                    .text(lang),
            )
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        matches!(answer, rfd::MessageDialogResult::Yes)
    }

    /// Ustawienia radia edytowane w otwartym oknie są jeszcze niesprawdzone, a w czasie jego
    /// rysowania niepełne: do pliku idą te sprzed otwarcia okna. Zwraca edytowane.
    fn put_aside_edited_radio(&self, cfg: &mut AppConfig) -> Option<CatSettings> {
        let saved = self.cat.saved_settings.as_ref()?;
        let edited = CatSettings::of(cfg);
        saved.clone().write_to(cfg);
        Some(edited)
    }

    pub fn save_station_config(&mut self) {
        let mut cfg = self.snapshot_config();
        let edited = self.put_aside_edited_radio(&mut cfg);
        // H-07: w trybie awaryjnym plik czeka na jawny zapis operatora; zmiany są w pamięci.
        let to_file = !self.paths.config_auto_save_disabled;
        if to_file {
            if let Err(e) = cfg.save_to_file(&self.paths.config_file_path) {
                self.report_error(
                    Msg::new(key::CONFIG_SAVE_ERROR)
                        .arg("err", &e)
                        .text(self.gui.appearance.language),
                );
                return;
            }
            self.paths.secret_store_id.clone_from(&cfg.secret_store_id);
        }
        if let Some(edited) = edited {
            edited.write_to(&mut cfg);
        }
        self.config = cfg;
        self.apply_upload_settings();
        if to_file {
            self.runtime.request_repaint();
        }
    }

    /// Scentralizowane zgłaszanie błędów: log + pływające powiadomienie w UI.
    pub fn report_error(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        log::error!("{msg}");
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Error, msg);
    }

    /// Mówi, które ustawienia wróciły do domyślnych i gdzie jest kopia poprzedniego pliku.
    pub(crate) fn tell_about_repair(&mut self) {
        let Some(repair) = self.config.repair.take() else {
            return;
        };
        let lang = self.gui.appearance.language;
        let lost = repair.lost.join(", ");
        let text = match &repair.copy {
            Some(copy) => Msg::new(key::STARTUP_SETTINGS_REPAIRED).arg("path", copy.display()),
            None => Msg::new(key::STARTUP_SETTINGS_REPAIRED_NO_COPY)
                .arg("path", self.paths.config_file_path.display()),
        };
        let text = text.arg("list", lost).text(lang);
        self.report_error(text);
    }

    /// Scentralizowane zgłaszanie ostrzeżeń (log warning + pływające powiadomienie).
    pub fn report_warning(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        log::warn!("{msg}");
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Warning, msg);
    }

    /// Zlokalizowane zgłoszenie informacji/statusu (UI toast + log info).
    pub fn say(&mut self, msg: Msg) {
        let text = msg.text(self.gui.appearance.language);
        drop(msg);
        log::info!("{text}");
        self.gui.chrome.status_message = Some(text.clone());
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Info, text);
    }

    /// Zlokalizowane zgłoszenie ostrzeżenia (UI toast + log warn).
    pub fn warn(&mut self, msg: Msg) {
        let text = msg.text(self.gui.appearance.language);
        drop(msg);
        log::warn!("{text}");
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Warning, text);
    }

    /// Zlokalizowane zgłoszenie błędu (UI toast + log error).
    pub fn fail(&mut self, msg: Msg) {
        let text = msg.text(self.gui.appearance.language);
        drop(msg);
        log::error!("{text}");
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Error, text);
    }

    pub fn add_new_equipment(&mut self) {
        let next_num = self
            .config
            .equipment
            .iter()
            .filter_map(|e| {
                e.id.strip_prefix("eq-")
                    .and_then(|s| s.parse::<usize>().ok())
            })
            .max()
            .unwrap_or(self.config.equipment.len())
            + 1;
        let item = EquipmentItem {
            id: format!("eq-{next_num}"),
            category: self.ledger.new_cat,
            manufacturer: self.ledger.new_mfr.trim().to_string(),
            model: self.ledger.new_model.trim().to_string(),
            serial_number: if self.ledger.new_sn.trim().is_empty() {
                None
            } else {
                Some(self.ledger.new_sn.trim().to_string())
            },
            purchase_date: Some(jiff::Timestamp::now().strftime("%Y-%m-%d").to_string()),
            notes: if self.ledger.new_notes.trim().is_empty() {
                None
            } else {
                Some(self.ledger.new_notes.trim().to_string())
            },
        };
        self.config.equipment.push(item);
        self.ledger.new_model.clear();
        self.ledger.new_sn.clear();
        self.ledger.new_notes.clear();
        self.save_station_config();
        self.gui.chrome.status_message =
            Some(tr(key::EQ_ADDED, self.gui.appearance.language).to_string());
    }

    pub fn save_edited_equipment(&mut self, id: &str) {
        if let Some(item) = self.config.equipment.iter_mut().find(|i| i.id == id) {
            item.category = self.ledger.edit_cat;
            item.manufacturer = self.ledger.edit_mfr.trim().to_string();
            item.model = self.ledger.edit_model.trim().to_string();
            item.serial_number = if self.ledger.edit_sn.trim().is_empty() {
                None
            } else {
                Some(self.ledger.edit_sn.trim().to_string())
            };
            item.purchase_date = if self.ledger.edit_date.trim().is_empty() {
                None
            } else {
                Some(self.ledger.edit_date.trim().to_string())
            };
            item.notes = if self.ledger.edit_notes.trim().is_empty() {
                None
            } else {
                Some(self.ledger.edit_notes.trim().to_string())
            };
        }
        self.ledger.editing_id = None;
        self.save_station_config();
        self.gui.chrome.status_message =
            Some(tr(key::EQ_UPDATED, self.gui.appearance.language).to_string());
    }

    pub fn delete_equipment_item(&mut self, id: &str) {
        self.config.equipment.retain(|i| i.id != id);
        if self.ledger.editing_id.as_deref() == Some(id) {
            self.ledger.editing_id = None;
        }
        self.save_station_config();
        self.gui.chrome.status_message =
            Some(tr(key::EQ_DELETED, self.gui.appearance.language).to_string());
    }

    /// Przenosi bieżące dane stacji do aktywnego profilu. Wołają to tylko przyciski, które mówią
    /// operatorowi, że zapisują profil: dane z dziennika nie mogą go po cichu zmienić.
    pub(crate) fn store_station_in_profile(&mut self) {
        let config = &mut self.config;
        let active = &config.active_profile_id;
        if let Some(profile) = (config.station_profiles.iter_mut()).find(|p| p.id == *active) {
            let (id, name) = (profile.id.clone(), profile.name.clone());
            *profile = crate::core::station::StationProfile {
                id,
                name,
                ..config.station.clone()
            };
        }
    }

    pub fn activate_station_profile(&mut self, profile_id: &str) {
        if let Some(prof) = self
            .config
            .station_profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
        {
            self.config.active_profile_id.clone_from(&prof.id);
            self.config.station = prof.clone();
            // F-19: profil stacji opisuje stację lokalną, więc jego referencje
            // trafiają wyłącznie na stronę lokalną formularza. Zaległe QSO (`2C`) mają własne
            // referencje, więc profil zmienia wtedy tylko te do pracy na żywo.
            if let Some(manual) = &mut self.entry.manual {
                manual.live.my_refs.pota = prof.pota_ref.clone().unwrap_or_default();
                manual.live.my_refs.sota = prof.sota_ref.clone().unwrap_or_default();
                manual.live.my_refs.wwff = prof.wwff_ref.clone().unwrap_or_default();
            } else {
                self.entry.my_refs.pota = prof.pota_ref.clone().unwrap_or_default();
                self.entry.my_refs.sota = prof.sota_ref.clone().unwrap_or_default();
                self.entry.my_refs.wwff = prof.wwff_ref.clone().unwrap_or_default();
            }
            self.log_view.bump_revision();
            self.contest.invalidate_score();
            crate::gui::statistics::invalidate_stats_cache();
            self.save_station_config();
            let prof_name = if prof.name.is_empty() {
                &prof.callsign
            } else {
                &prof.name
            };
            self.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Info,
                Msg::new(key::PROFILE_SWITCHED_STATION)
                    .arg("name", prof_name)
                    .text(self.gui.appearance.language),
            );
        }
    }

    /// Stan okien, dialogów i wyglądu GUI wyprowadzony z konfiguracji przy starcie.
    pub(super) fn gui_state_from_config(config: &AppConfig) -> crate::gui::state::GuiState {
        let appearance = crate::gui::state::AppearanceState::from_config(config);
        let mut chrome = crate::gui::state::ChromeState::default();
        chrome.show_welcome_wizard = !config.is_configured && config.station.callsign.is_empty();
        let mut dialogs = crate::gui::state::DialogState::default();
        dialogs.wol_dialog = crate::gui::wol_dialog::WolDialog::from_config(
            config.wol_mac.clone(),
            config.wol_ip.clone(),
            config.wol_port,
        );
        let mut gui = crate::gui::state::GuiState {
            chrome,
            appearance,
            dialogs,
            workspace: crate::gui::state::DockWorkspace::default(),
            windows: crate::gui::state::WindowState::default(),
            shortcuts: super::app_shortcuts::load_shortcuts(&config.shortcuts),
            palette: crate::gui::state::palette::PaletteState::default(),
            profiles: crate::gui::state::profiles::ProfilesState::default(),
        };
        let rejected = gui.shortcuts.rejected.len();
        if rejected > 0 {
            let text = Msg::new(key::KEYS_REJECTED_TOAST)
                .arg("count", rejected)
                .text(gui.appearance.language);
            log::warn!("{text}");
            gui.chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Warning, text);
        }
        gui
    }

    /// Początkowy stan CAT (radio, rotor, VFO) przed pierwszym odczytem z radia.
    pub(super) fn initial_cat_state() -> crate::gui::state::CatState {
        let rig_state = crate::cat::hamlib::RigState {
            frequency_hz: 14_025_000,
            s_meter_dbm: -127.0,
            ..Default::default()
        };
        crate::gui::state::CatState {
            rig_state,
            mfg_selected: String::new(),
            vfo: crate::gui::state::VfoState {
                split_offset_khz: 1.0,
                filter_preset: String::new(),
                filter_mode: String::new(),
                preamp_att: "OFF".to_string(),
                nb_nr: false,
                agc_speed: "MID".to_string(),
                frequency_known: false,
                frequency_from_operator: false,
            },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::database::LogDatabase;
    use crate::core::i18n::Language;
    use crate::core::prefix::PrefixMatcher;
    use crate::core::scp::ScpEngine;
    use crate::gui::app::{AppDeps, AppInit, ShutdownPolicy, SpLogApp};
    use crate::gui::theme::ThemePreset;
    use std::sync::{Arc, Mutex};

    fn build_test_app(config_file: std::path::PathBuf) -> SpLogApp {
        let deps = AppDeps {
            log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
            prefix_matcher: Arc::new(PrefixMatcher::empty()),
            scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
        };
        let init = AppInit {
            config: AppConfig::default(),
            config_file_path: config_file,
            active_db_path: std::path::PathBuf::from(":memory:"),
            shutdown_policy: ShutdownPolicy::None,
        };
        SpLogApp::for_tests(init, deps)
    }

    #[test]
    fn snapshot_config_roundtrips_through_file() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("station_config.json");
        let mut app = build_test_app(cfg_path.clone());

        app.config.station.callsign = "SP6TEST".to_string();
        app.config.font_scale = 1.15;
        app.config.distance_unit = "nmi".to_string();
        app.save_station_config();

        let loaded = AppConfig::load_from_file(&cfg_path).unwrap();
        let snapshot = app.snapshot_config();

        assert_eq!(loaded.station.callsign, "SP6TEST");
        assert_eq!(loaded.font_scale, snapshot.font_scale);
        assert_eq!(loaded.distance_unit, snapshot.distance_unit);
        assert_eq!(loaded.station.callsign, snapshot.station.callsign);
    }

    #[test]
    fn snapshot_config_overrides_derived_fields() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("station_config.json");
        let mut app = build_test_app(cfg_path);

        // is_configured derived field
        app.gui.chrome.show_welcome_wizard = false;
        app.config.station.callsign = "SP6TEST".to_string();
        assert!(app.snapshot_config().is_configured);

        app.gui.chrome.show_welcome_wizard = true;
        assert!(!app.snapshot_config().is_configured);

        app.gui.chrome.show_welcome_wizard = false;
        app.config.station.callsign = "N0CALL".to_string();
        assert!(!app.snapshot_config().is_configured);

        // theme & dark_theme derived fields
        app.gui.appearance.theme_preset = ThemePreset::Daylight;
        let snap_daylight = app.snapshot_config();
        assert_eq!(snap_daylight.theme_preset, "daylight");
        assert!(!snap_daylight.dark_theme);

        app.gui.appearance.theme_preset = ThemePreset::OperatorDark;
        let snap_dark = app.snapshot_config();
        assert_eq!(snap_dark.theme_preset, "operator_dark");
        assert!(snap_dark.dark_theme);

        // language derived field
        app.gui.appearance.language = Language::En;
        assert_eq!(app.snapshot_config().current_language, "en");

        // CAT enabled is the will of the operator, not the state of the link
        for (wanted, connected) in [(true, false), (false, true)] {
            app.config.cat_enabled = wanted;
            app.cat.connected = connected;
            assert_eq!(app.snapshot_config().cat_enabled, wanted);
        }

        // WOL derived fields
        app.gui.dialogs.wol_dialog.mac_address = "AA:BB:CC:DD:EE:FF".to_string();
        app.gui.dialogs.wol_dialog.broadcast_ip = "192.168.1.255".to_string();
        app.gui.dialogs.wol_dialog.port = 9;
        let snap_wol = app.snapshot_config();
        assert_eq!(snap_wol.wol_mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(snap_wol.wol_ip, "192.168.1.255");
        assert_eq!(snap_wol.wol_port, 9);

        // secret_store_id derived field
        app.paths.secret_store_id = "test-store-123".to_string();
        assert_eq!(app.snapshot_config().secret_store_id, "test-store-123");
    }

    #[test]
    fn legacy_config_file_loads() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("legacy_station_config.json");
        let legacy_json = r#"{
            "station": {
                "id": "default",
                "name": "Main",
                "callsign": "SP1LEGACY",
                "operator": "Jan",
                "gridsquare": "JO73GO",
                "city": "Szczecin",
                "country": "Poland",
                "itu_zone": 28,
                "cq_zone": 14,
                "power_watts": 100
            },
            "font_scale": 1.2,
            "lan_sync_auto_start": true
        }"#;
        std::fs::write(&cfg_path, legacy_json).unwrap();

        let loaded = AppConfig::load_without_secrets(&cfg_path).unwrap();
        assert_eq!(loaded.station.callsign, "SP1LEGACY");
        assert_eq!(loaded.station.operator, "Jan");
        assert_eq!(loaded.station.gridsquare, "JO73GO");
        assert!((loaded.font_scale - 1.2).abs() < 1e-4);
    }

    #[test]
    fn snapshot_config_preserves_operator_assistant_and_cat_station() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("station_config.json");
        let mut app = build_test_app(cfg_path);

        app.open_tile(crate::gui::state::Tile::Assistant);
        let mut cat_st = crate::cat::config::CatStationConfig::default();
        cat_st.rigs.push(crate::cat::config::RigConfig {
            id: crate::cat::routing::RigId::new("rig-1").unwrap(),
            enabled: true,
            display_name: "Rig 1".to_string(),
            poll_interval_ms: 250,
            command_timeout_ms: 1500,
            backend: crate::cat::config::RigBackendConfig::Hamlib(
                crate::cat::config::HamlibConfig::default(),
            ),
        });
        cat_st.active_rx = Some(crate::cat::config::RigTargetConfig::rig_only(
            crate::cat::routing::RigId::new("rig-1").unwrap(),
        ));
        cat_st.active_tx = Some(crate::cat::config::RigTargetConfig::rig_only(
            crate::cat::routing::RigId::new("rig-1").unwrap(),
        ));
        app.config.cat_station = Some(cat_st);

        let snap = app.snapshot_config();
        assert!(
            snap.operator_assistant_enabled,
            "operator_assistant_enabled must be true"
        );
        assert!(snap.cat_station.is_some(), "cat_station must be preserved");
        assert_eq!(snap.cat_station.as_ref().unwrap().rigs.len(), 1);
    }

    #[test]
    fn config_save_is_not_called_every_frame() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("station_config.json");
        let mut app = build_test_app(cfg_path.clone());
        app.config.station.callsign = "SP6IDLE".to_string();
        app.save_station_config();

        let initial_mtime = std::fs::metadata(&cfg_path).unwrap().modified().unwrap();

        // Render 5 idle frames
        let ctx = eframe::egui::Context::default();
        for _ in 0..5 {
            let mut output = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
                crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
            });
            output.textures_delta.clear();
        }

        let after_mtime = std::fs::metadata(&cfg_path).unwrap().modified().unwrap();
        assert_eq!(
            initial_mtime, after_mtime,
            "Config file must not be saved on every idle frame"
        );
    }

    #[test]
    fn wol_and_js8call_config_round_trip_through_build() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("station_config.json");
        let db_path = temp.path().join("logbook.db");
        let mut cfg = AppConfig::default();
        cfg.wol_mac = "11:22:33:44:55:66".to_string();
        cfg.wol_ip = "192.168.10.255".to_string();
        cfg.wol_port = 7;
        cfg.js8call_enabled = true;
        cfg.js8call_host = "127.0.0.2".to_string();
        cfg.js8call_port = 2443;

        let deps = AppDeps {
            log_db: Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())),
            prefix_matcher: Arc::new(PrefixMatcher::empty()),
            scp_engine: Arc::new(Mutex::new(ScpEngine::new())),
        };
        let init = AppInit {
            config: cfg,
            config_file_path: cfg_path,
            active_db_path: db_path,
            shutdown_policy: ShutdownPolicy::None,
        };
        let app = SpLogApp::build(init, deps);
        assert_eq!(app.gui.dialogs.wol_dialog.mac_address, "11:22:33:44:55:66");
        assert_eq!(app.gui.dialogs.wol_dialog.broadcast_ip, "192.168.10.255");
        assert_eq!(app.gui.dialogs.wol_dialog.port, 7);
        assert!(app.digital.js8call_enabled);
        assert_eq!(app.digital.js8call_host, "127.0.0.2");
        assert_eq!(app.digital.js8call_port, 2443);

        let snap = app.snapshot_config();
        assert_eq!(snap.wol_mac, "11:22:33:44:55:66");
        assert_eq!(snap.wol_ip, "192.168.10.255");
        assert_eq!(snap.wol_port, 7);
        assert!(snap.js8call_enabled);
        assert_eq!(snap.js8call_host, "127.0.0.2");
        assert_eq!(snap.js8call_port, 2443);
    }

    #[test]
    fn legacy_config_with_removed_fields_deserializes() {
        let temp = tempfile::tempdir().unwrap();
        let cfg_path = temp.path().join("legacy_removed.json");
        let json = r#"{
            "tabbed_columns": true,
            "fldigi_enabled": true
        }"#;
        std::fs::write(&cfg_path, json).unwrap();
        let loaded = AppConfig::load_without_secrets(&cfg_path).unwrap();
        assert!(!loaded.js8call_enabled);
        assert_eq!(loaded.js8call_host, "127.0.0.1");
        assert_eq!(loaded.js8call_port, 2442);
    }
}
