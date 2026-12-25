// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::awards::AwardsEngine;
use crate::core::database::Journal;
use crate::core::i18n::{Msg, key, tr};
use crate::core::ingest::{IngestError, IngestOutcome, QsoOrigin};
use crate::core::qso::QsoRecord;
use crate::core::station::{AppConfig, ViewPanelConfig};
use crate::gui::awards_matrix::render_awards_matrix_window;
use crate::gui::bandmap::render_bandmap_window;
use crate::gui::cat_settings::render_cat_settings_window;
use crate::gui::cluster_panel::render_cluster_window;
use crate::gui::contest::{render_contest_window, render_custom_contest_editor};
use crate::gui::cw_macros::render_cw_macros_window;
use crate::gui::icons;
use crate::gui::logbook_table::{
    render_column_settings, render_edit_qso_dialog, render_logbook_window,
};
use crate::gui::menu::{render_main_toolbar, render_menu_bar};
use crate::gui::online_sync::render_online_sync_window;
use crate::gui::qso_entry::render_qso_entry_window;
use crate::gui::satellites::render_satellites_window;
use crate::gui::solar_panel::render_solar_window;
use crate::gui::station_ledger::render_station_ledger_window;
use crate::gui::statistics::render_statistics_window;
use crate::gui::theme::{ThemeExt, undock_button};
use crate::gui::vfo_panel::render_vfo_window;
use crate::gui::voice_keyer::render_voice_keyer_window;
use crate::gui::welcome_wizard::render_welcome_wizard;
use crate::gui::world_map::render_world_map_window;
use eframe::egui;
use egui_dock::{DockArea, DockState, NodePath, Style, TabViewer, tab_viewer::OnCloseResponse};
use std::sync::{Arc, Mutex};

pub use crate::gui::drill_filter::{DrillFilter, QslDrillStatus};

/// Główny stan aplikacji natywnego pulpitu SPLogbook
pub use crate::gui::state::ShutdownPolicy;

pub struct AppInit {
    pub config: AppConfig,
    pub config_file_path: std::path::PathBuf,
    pub active_db_path: std::path::PathBuf,
    pub shutdown_policy: ShutdownPolicy,
}

pub struct AppDeps {
    pub log_db: std::sync::Arc<std::sync::Mutex<crate::core::database::LogDatabase>>,
    pub prefix_matcher: std::sync::Arc<crate::core::prefix::PrefixMatcher>,
    pub scp_engine: std::sync::Arc<std::sync::Mutex<crate::core::scp::ScpEngine>>,
}

pub use crate::gui::state::{
    CatConnection, CatState, ClusterState, ContestState, SpotBadgeKind, VfoState,
};

pub struct SpLogApp {
    pub config: AppConfig,
    pub paths: crate::gui::state::AppPaths,
    pub services: crate::gui::state::AppServices,
    pub runtime: crate::gui::state::AppRuntime,
    pub digital: crate::gui::state::DigitalModesState,
    pub entry: crate::gui::state::QsoEntryState,
    pub log_view: crate::gui::state::LogViewState,
    /// `v1.5.0` #5: `LogIndex`, workery `log-load`/`log-view` i cache stron dziennika.
    pub log: crate::gui::state::LogPipeline,

    // Stan transceivera CAT, S-Metra, rotora i VFO
    pub cat: crate::gui::state::CatState,

    // DX Cluster Telnet i filtry
    pub cluster: crate::gui::state::ClusterState,
    // WSPR Monitor
    pub wspr: crate::gui::state::WsprState,

    // Moduł Satelitów
    pub satellites: crate::gui::state::SatelliteState,

    // Moduł Pogody Kosmicznej i Propagacji Słonecznej
    pub solar: crate::gui::state::SolarState,
    /// `v1.6.0` `3A`: wspólny ogranicznik zapytań w tle; w testach bez sieci.
    pub feeds: crate::gui::state::FeedsState,
    /// Kto słyszy stację operatora: PSK Reporter i skimmery RBN.
    pub hearing: crate::gui::state::HearingState,
    pub calendar: crate::gui::state::CalendarState,

    // Moduł Zawodów
    pub contest: crate::gui::state::ContestState,

    // Makra Telegraficzne CW
    pub cw: crate::gui::state::CwMacroState,

    // Księga sprzętowa i CRUD
    pub ledger: crate::gui::state::EquipmentLedgerState,

    // Okna dialogowe / aktualizacje
    pub updates: crate::gui::state::UpdateState,

    // Voice keyer (SSB)
    pub voice_keyer: crate::gui::state::VoiceKeyerState,

    // Multi-Op LAN (SYNC-6)
    pub sync_ui: crate::gui::SyncUiState,

    pub online: crate::gui::state::OnlineSyncUiState,

    // Okna modułów
    pub world_map: crate::gui::state::WorldMapState,

    // Stan GUI (dialogi, chrome, widoki, okna)
    pub gui: crate::gui::state::GuiState,
    pub active_journal: crate::core::database::Journal,
    pub active_focus_context_override: Option<crate::gui::shortcuts::ActiveFocusContext>,
    pub mock_subsec_millis: Option<u32>,

    // Stan interakcji PTT (F-17): bramki wejściowe, detektor IME, strażnik zwolnienia po
    // utracie fokusu i ostatni wynik centralnego dispatchera.
    pub ptt: crate::gui::state::PttUiState,

    // Modułowy układ kafelków i okien pływających
    pub views: crate::gui::state::ViewsState,

    // System pluginów użytkownika (Rhai)
    pub plugins_ui: crate::gui::state::PluginUiState,

    // Marketplace pluginów (katalog + instalacja jednym kliknięciem)
    pub marketplace: crate::gui::state::MarketplaceState,

    // Wyszukiwanie i usuwanie duplikatów w logu
    pub duplicates: crate::gui::state::DuplicatesState,
}

/// Zwraca ścieżkę do pliku czcionki dla wybranej rodziny (o ile istnieje w systemie).
fn resolve_font_path(family: &str) -> Option<std::path::PathBuf> {
    let win_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let win_fonts = std::path::Path::new(&win_dir).join("Fonts");
    let candidates: Vec<std::path::PathBuf> = match family {
        "Segoe UI" => vec![win_fonts.join("segoeui.ttf")],
        "Arial" => vec![win_fonts.join("arial.ttf")],
        "Consolas" => vec![win_fonts.join("consola.ttf")],
        "DejaVu Sans" => vec![
            std::path::PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/TTF/DejaVuSans.ttf"),
        ],
        "Noto Sans" => vec![
            std::path::PathBuf::from("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/noto/NotoSans-Regular.ttf"),
        ],
        _ => return None,
    };
    candidates.into_iter().find(|p| p.exists())
}

/// Active journal only. The rows and their numbers come from the single full load in
/// `rebuild_awards_full` at the end of `build` (STAGE-V141 #2, P-03): the former preload of
/// 100 rows and a separate numbering query over the whole journal were always discarded.
///
/// `v1.5.0` #6 (O13): czytane przez `DbHandle` (pula RO dla bazy plikowej) zaraz po jego
/// utworzeniu, bez blokady połączenia piszącego.
fn fetch_initial_journal(db: &crate::core::database::DbHandle) -> Journal {
    match db.read_blocking(crate::core::database::LogDatabase::get_active_journal) {
        Ok(journal) => journal,
        Err(e) => {
            log::error!("Failed to fetch active logbook: {e}");
            Journal::default()
        }
    }
}

impl SpLogApp {
    /// `config_auto_save_disabled`: konfigurację wczytano w trybie awaryjnym (H-07), więc
    /// `station_config.json` czeka na jawny zapis operatora. Flaga obowiązuje, zanim ruszą
    /// usługi w tle, bo i one mogą zapisywać konfigurację.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        log_db: std::sync::Arc<std::sync::Mutex<crate::core::database::LogDatabase>>,
        prefix_matcher: std::sync::Arc<crate::core::prefix::PrefixMatcher>,
        scp_engine: std::sync::Arc<std::sync::Mutex<crate::core::scp::ScpEngine>>,
        app_config: AppConfig,
        config_file_path: std::path::PathBuf,
        active_db_path: std::path::PathBuf,
        config_auto_save_disabled: bool,
    ) -> Self {
        let init = AppInit {
            config: app_config,
            config_file_path,
            active_db_path,
            shutdown_policy: ShutdownPolicy::Backup,
        };
        let deps = AppDeps {
            log_db,
            prefix_matcher,
            scp_engine,
        };
        let mut app = Self::build(init, deps);
        app.paths.config_auto_save_disabled = config_auto_save_disabled;
        app.start_session_guard();
        app.set_egui_ctx(cc.egui_ctx.clone());
        app.configure_egui(&cc.egui_ctx);
        app.start_background();
        app
    }

    pub fn for_tests(init: AppInit, deps: AppDeps) -> Self {
        Self::build(init, deps)
    }

    pub fn build(mut init: AppInit, deps: AppDeps) -> Self {
        if crate::cluster::telnet::is_dead_legacy_cluster_host(&init.config.cluster_host) {
            init.config.cluster_host = "dxcluster.pl".to_string();
            init.config.cluster_port = 8000;
        }

        // Cache offline wyników callbook — obok bazy dziennika (katalog zapisywalny).
        let callbook_cache_path = if init.config.callbook_cache_enabled {
            init.active_db_path
                .parent()
                .map(|p| p.join("callbook_cache.db"))
        } else {
            None
        };
        let callbook_cache_ttl_days = init.config.callbook_cache_ttl_days;

        let local_callbook = std::sync::Arc::new(
            crate::core::callbook::LocalCallbook::new()
                .with_cache(callbook_cache_path, callbook_cache_ttl_days),
        );

        let awards_engine = Arc::new(Mutex::new(AwardsEngine::new()));
        let event_bus = crate::core::events::EventBus::default();
        let event_bus_rx = event_bus.subscribe();
        // `v1.5.0` #3: jedyny pisarz SQLite w procesie — połączenie z `main` za `DbHandle`.
        let db = crate::core::database::DbHandle::new(deps.log_db.clone());
        let active_journal = fetch_initial_journal(&db);
        let qso_ingestor = crate::core::ingest::QsoIngestor::new(
            db.clone(),
            awards_engine.clone(),
            deps.scp_engine.clone(),
            deps.prefix_matcher.clone(),
            event_bus.clone(),
        );

        let gui = Self::gui_state_from_config(&init.config);
        let lang = gui.appearance.language;

        let views = crate::gui::state::ViewsState::from_config(&init.config);
        let online = crate::gui::state::OnlineSyncUiState::new();
        let paths = crate::gui::state::AppPaths::new(
            init.config_file_path,
            init.active_db_path,
            init.config.secret_store_id.clone(),
        );
        let services = crate::gui::state::AppServices::new(
            db,
            deps.prefix_matcher,
            deps.scp_engine,
            awards_engine,
            local_callbook,
            Arc::new(Mutex::new(
                crate::cloud::scheduler::UploadScheduler::load_from_disk(),
            )),
            event_bus,
            crate::plugins::worker::PluginHost::new(),
            qso_ingestor,
        );
        let runtime = crate::gui::state::AppRuntime::new(
            init.shutdown_policy,
            init.config.cat_enabled,
            event_bus_rx,
        );
        let digital = crate::gui::state::DigitalModesState::from_config(&init.config);
        if init.config.station_profiles.is_empty() {
            let mut def = init.config.station.clone();
            if def.id.is_empty() {
                def.id = "default".to_string();
            }
            if def.name.is_empty() {
                def.name = "Main (Home QTH)".to_string();
            }
            init.config.station_profiles = vec![def];
        }
        let config = init.config.clone();
        let mut app = Self {
            config,
            paths,
            services,
            runtime,
            digital,
            entry: crate::gui::state::QsoEntryState::new(&init.config),
            log_view: crate::gui::state::LogViewState::default(),
            log: crate::gui::state::LogPipeline::default(),

            cat: Self::initial_cat_state(&init.config),

            cluster: crate::gui::state::ClusterState {
                status_text: tr(key::CLUSTER_DISCONNECTED, lang).to_string(),
                ..Default::default()
            },
            wspr: crate::gui::state::WsprState::default(),

            satellites: crate::gui::state::SatelliteState::default(),

            solar: crate::gui::state::SolarState::with_propagation_history(
                init.config.propagation_history,
            ),

            feeds: crate::gui::state::FeedsState::default(),
            hearing: crate::gui::state::HearingState::default(),
            calendar: crate::gui::state::CalendarState::default(),

            contest: crate::gui::state::ContestState::default(),

            cw: crate::gui::state::CwMacroState::from_config(&init.config.cw),

            ledger: crate::gui::state::EquipmentLedgerState::default(),

            updates: crate::gui::state::UpdateState::default(),

            voice_keyer: crate::gui::state::VoiceKeyerState::default(),

            sync_ui: crate::gui::SyncUiState::new(),

            online,

            world_map: crate::gui::state::WorldMapState::default(),

            gui,
            active_journal,

            views,

            // System pluginów użytkownika (Rhai)
            plugins_ui: crate::gui::state::PluginUiState::default(),

            marketplace: crate::gui::state::MarketplaceState::default(),

            // Wyszukiwanie duplikatów
            duplicates: crate::gui::state::DuplicatesState::default(),
            active_focus_context_override: None,
            mock_subsec_millis: None,
            ptt: crate::gui::state::PttUiState::default(),
        };

        // F-20R: lokalne recovery przerwanego uploadu (bez sieci, bez ponowienia); plany
        // przerwane przed końcem trafiają na listę wznowień (F-07).
        app.online.interrupted_plans =
            crate::gui::online_sync_upload::recover_upload_checkpoints_after_restart(
                &app.services.db,
                &mut app.online.online_sync_logs,
                app.gui.appearance.language,
            );

        // O10 („okno najpierw”): dziennik, SCP i dyplomy ładuje worker `log-load` w tle;
        // `build` niczego z nich nie czyta, więc pierwsza klatka nie czeka na dziennik.
        app.request_log_load(crate::core::log_index::loader::steps::ALL);

        app.apply_ui_state(&init.config.ui_state);

        // Zbuduj (lub wczytaj z konfiguracji) układ dokowania paneli.
        app.build_dock_state(init.config.dock_layout.as_ref());
        app
    }

    pub fn configure_egui(&self, ctx: &egui::Context) {
        // Rejestracja czcionki symboli systemowych (seguisym na Windows, DejaVu/Noto na Linux)
        // dla pełnej obsługi znaków Unicode, symboli radiowych, strzałek ▲/▼, planet, satelitów i statusów
        let mut font_defs = egui::FontDefinitions::default();
        let win_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
        let font_candidates = [
            std::path::Path::new(&win_dir)
                .join("Fonts")
                .join("seguisym.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/TTF/DejaVuSans.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/dejavu/DejaVuSans.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf"),
            std::path::PathBuf::from("/usr/share/fonts/truetype/freefont/FreeSans.ttf"),
        ];

        for path in &font_candidates {
            if let Ok(bytes) = std::fs::read(path) {
                font_defs.font_data.insert(
                    "symbol_font".to_owned(),
                    egui::FontData::from_owned(bytes).into(),
                );
                if let Some(prop) = font_defs.families.get_mut(&egui::FontFamily::Proportional) {
                    prop.push("symbol_font".to_owned());
                }
                if let Some(mono) = font_defs.families.get_mut(&egui::FontFamily::Monospace) {
                    mono.push("symbol_font".to_owned());
                }
                break;
            }
        }

        // Wybrana przez użytkownika rodzina czcionek (zmiana wymaga ponownego uruchomienia).
        if !self.config.font_family.is_empty()
            && let Some(path) = resolve_font_path(&self.config.font_family)
            && let Ok(bytes) = std::fs::read(&path)
        {
            font_defs.font_data.insert(
                "custom_ui_font".to_owned(),
                egui::FontData::from_owned(bytes).into(),
            );
            if let Some(prop) = font_defs.families.get_mut(&egui::FontFamily::Proportional) {
                prop.insert(0, "custom_ui_font".to_owned());
            }
            let mono_family = self.config.font_family == "Consolas";
            if mono_family
                && let Some(mono) = font_defs.families.get_mut(&egui::FontFamily::Monospace)
            {
                mono.insert(0, "custom_ui_font".to_owned());
            }
        }

        ctx.set_fonts(font_defs);
    }

    /// Rejestruje kontekst egui oraz instaluje sygnały wybudzania w EventBus i CatRuntime.
    pub fn set_egui_ctx(&mut self, ctx: egui::Context) {
        self.runtime.set_egui_ctx(ctx.clone());
        let ctx_clone = ctx.clone();
        self.services.event_bus.set_wake_signal(move || {
            ctx_clone.request_repaint();
        });
        let ctx_clone2 = ctx.clone();
        self.cat.runtime.set_wake_signal(move || {
            ctx_clone2.request_repaint();
        });
        // The plugin worker repaints only when a script left something to show.
        self.services.plugin_engine.set_wake_signal(move || {
            ctx.request_repaint();
        });
    }

    pub fn start_background(&mut self) {
        self.start_wsjtx_link();
        if let Some(data_dir) = self.paths.active_db_path.parent() {
            self.feeds = crate::gui::state::FeedsState::online(&data_dir.join("online_data"));
        }
        // Wczytanie pluginów użytkownika (Rhai) z katalogu i uruchomienie on_startup().
        {
            let dir = std::path::PathBuf::from(&self.config.plugins_dir);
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

        if self.runtime.initial_cat_enabled {
            self.start_cat_service();
        }

        if self.config.cat_sharing_enabled {
            self.toggle_cat_proxy_server();
        }

        self.runtime.rest_api_enabled = self.config.rest_api_enabled;
        if self.runtime.rest_api_enabled {
            self.start_rest_api_server();
        }

        if self.config.cluster_auto_connect {
            self.connect_dx_cluster();
        }

        if self.digital.js8call_enabled {
            self.start_js8call_listener();
        }
    }

    /// Główna metoda renderowania i przepływu klatki GUI aplikacji SPLogbook.
    pub fn render_main_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.runtime.egui_ctx.lock().map_or(true, |g| g.is_none()) {
            self.set_egui_ctx(ctx.clone());
        }
        let ctx = &ctx;

        // `v1.5.0` #5: zdarzenia workerów `log-load`/`log-view` (indeks, SCP, dyplomy, widok).
        self.poll_log_pipeline();

        // Śledzenie geometrii okna głównego (zapisywane przy wyjściu — obsługa multi-monitor)
        self.track_window_geometry(ctx);

        // Wczesna faza asynchroniczna: wtyczki, WSPR, API, upload scheduler, satelity i solar
        self.poll_early_async_events();

        // Faza obsługi skrótów klawiaturowych, palety poleceń i wejść globalnych
        self.handle_input_and_shortcuts(ctx);

        // Debounced lookup Callbook/QRZ po wpisaniu znaku
        self.process_debounced_lookup();

        // Główna faza asynchroniczna: aktualizacje, CAT, REST API, proxy, klaster, callbook, sync, WSJT-X, JS8Call, Multi-Op
        self.poll_main_async_events(ctx);

        // Zastosowanie wybranego motywu, stylów i skali UI (apply-on-change przez ensure_applied).
        crate::gui::theme::ensure_applied_custom(
            ctx,
            self.gui.appearance.theme_preset,
            self.config.font_scale,
            &self.config.theme_custom,
            &self.spot_palette(),
        );

        // Faza Chrome: paski menu i statusu stacji
        self.render_chrome_bars(ui);

        // Główny obszar roboczy - swobodny pulpit stacji SPLogbook (MDI Desktop)
        self.render_central_workspace(ui);

        // W zależności od trybu: Mini HUD (tryb kompaktowy) lub pełny pulpit roboczy
        if self.config.compact_hud_mode {
            crate::gui::mini_hud::render_mini_hud_bar(self, ui);
        } else {
            self.render_floating_module_windows(ctx);
        }

        // Pozostałe okna modułów zaawansowanych
        self.render_advanced_module_windows(ctx);

        // Okna dialogowe i narzędzia pomocnicze
        self.render_dialogs(ctx);

        // Faza Chrome: toasty, okno o programie, paleta, manual, skróty, legenda
        self.render_chrome_overlays(ctx);

        // Blokujący modal po nieudanym ponownym otwarciu bazy dziennika (B-05)
        self.render_log_reopen_failure(ctx);
        // Blokujący modal po powrocie bazy do schematu poprzedniej wersji (D-10)
        self.render_schema_rollback_done(ctx);

        // Resetowanie flagi po narysowaniu i spzycjonowaniu okien w danej klatce
        self.gui.workspace.reset_layout_requested = false;

        // Zdarzeniowe odświeżanie interfejsu (event-driven GUI) zamiast ciągłego odpytywania (250 ms).
        // Wybudzenia następują natychmiast przez EventBus / CatRuntime / tokio workers.
        // Jedyny cykliczny timer to precyzyjne odświeżanie zegara UTC na przełomie sekund,
        // lub 100 ms w przypadku aktywnych animacji/spinnerów sieciowych.
        let has_active_spinner = self.cluster.connecting
            || self.cat.probe_running
            || self.wspr.loading
            || self.updates.update_check_rx.is_some()
            || self.updates.update_install_rx.is_some();

        if has_active_spinner {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            let subsec_millis = self
                .mock_subsec_millis
                .unwrap_or_else(|| jiff::Timestamp::now().subsec_millisecond() as u32);
            let until_next_second = duration_until_next_second(subsec_millis);
            ctx.request_repaint_after(until_next_second);
        }
    }
}

/// Oblicza żądane przez aplikację opóźnienie odświeżania (`APPLICATION_REQUESTED_DELAY`)
/// do najbliższej granicy sekundy UTC z gwarancją dolnego ograniczenia (minimum 50 ms) (PERF-002).
#[must_use]
pub fn duration_until_next_second(subsec_millis: u32) -> std::time::Duration {
    let millis = u64::from(subsec_millis % 1000);
    let millis_to_next_sec = 1000 - millis;
    std::time::Duration::from_millis(millis_to_next_sec.max(50))
}

/// Oblicza opóźnienie zaobserwowane w egui po odliczeniu kompensacji przewidywanej klatki
/// (`EGUI_OBSERVED_DELAY_AFTER_PREDICTED_FRAME_COMPENSATION`) (PERF-002).
#[must_use]
pub fn compute_observed_repaint_delay(
    requested: std::time::Duration,
    predicted_dt_seconds: f32,
) -> std::time::Duration {
    let predicted = std::time::Duration::from_secs_f32(predicted_dt_seconds.max(0.0));
    requested.saturating_sub(predicted)
}

impl TabViewer for SpLogApp {
    type Tab = String;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::new(tab.as_str())
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        self.tile_title(tab).into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        let tile_id = tab.clone();
        let mut action_popout = false;

        // `egui_dock` 0.21.1 nie ma haka na własny przycisk w pasku zakładki (są tylko ✕ oraz
        // `+`), więc KAŻDY kafelek dostaje w pierwszym wierszu wektorowy przycisk odpinania
        // w prawym górnym rogu — wkomponowany w wiersz z własnymi widżetami (CAT, SPLIT,
        // Szukaj, Spot) albo w kompaktowy wiersz bez ramek. ✕ zostaje natywnym przyciskiem zakładki.
        let palette = ui.palette();
        // Mapa świata wkomponowuje przycisk odpinania w swój pasek narzędzi (bez osobnego wiersza).
        if tile_id != "world_map" && tile_id != "waterfall" {
            ui.horizontal(|ui| {
                self.render_tile_header_custom(&tile_id, ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let lang = self.gui.appearance.language;
                    if !self.layout_locked()
                        && undock_button(ui, &palette, tr(key::WINDOW_POPOUT_TOOLTIP, lang))
                            .clicked()
                    {
                        action_popout = true;
                    }
                });
            });
        }
        self.render_tile_body(&tile_id, ui);

        if action_popout {
            self.popout_tile(&tile_id);
        }
    }

    fn on_close(&mut self, tab: &mut Self::Tab) -> OnCloseResponse {
        // Kafelek jest ukrywany przez konfigurację paneli; `sync_dock_state` usuwa kartę.
        if !self.layout_locked() {
            self.close_tile(tab);
        }
        OnCloseResponse::Ignore
    }

    fn is_closeable(&self, _tab: &Self::Tab) -> bool {
        !self.layout_locked()
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab, _path: NodePath) {
        let lang = self.gui.appearance.language;
        if ui
            .button(format!("🗗 {}", tr(key::WINDOW_POPOUT_TOOLTIP, lang)))
            .clicked()
        {
            self.popout_tile(tab);
            ui.close();
        }
        if ui
            .button(format!("✕ {}", tr(key::WINDOW_HIDE_TOOLTIP, lang)))
            .clicked()
        {
            self.close_tile(tab);
            ui.close();
        }
    }

    fn clear_background(&self, _tab: &Self::Tab) -> bool {
        true
    }
}

impl eframe::App for SpLogApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render_main_ui(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Zatrzymaj pętlę voice keyera oraz klucz CW przed zwolnieniem zasobów.
        self.stop_voice_keyer();
        // `10B.1j` (`R3-MED-05`): nagrywanie i odtwarzanie kończą się z programem — bez
        // osieroconych `arecord`/`pw-record`/`aplay` i niedokończonych plików `.unfinished`.
        let _ = crate::media::audio_recorder::AudioRecorder::stop_recording();
        let _ = crate::media::audio_recorder::AudioRecorder::stop_audio();
        self.shutdown_cw_keyer(std::time::Duration::from_millis(500));
        drop(self.stop_wsjtx_link());
        // STAGE-V141 #6: wątek JS8Call zatrzymany i dołączony (bez wątku w tle po wyjściu).
        self.stop_js8call_listener();
        // Rhai worker: queued hooks are dropped, the running one ends within its budget.
        self.services.plugin_engine.shutdown();
        self.cat
            .runtime
            .shutdown_blocking(std::time::Duration::from_millis(1500));
        if let Some(mut sup) = self.cat.hamlib.rigctld_supervisor.take() {
            sup.stop();
        }
        // `v1.5.0` #5: najpierw workery dziennika (anulowanie + `join`) — wychodzą z zapytań
        // do puli, zanim zamkną się REST API, synchronizacja i uchwyt bazy.
        self.shutdown_log_workers();
        // `10B.1b` (`B-05`, `B-06`): przerwij statystyki i widoki dyplomów, zanim uchwyt bazy
        // zacznie czekać na zadania w toku.
        crate::gui::statistics::invalidate_stats_cache();
        crate::gui::awards_matrix::reset_award_views();
        // `v1.5.0` #3 (O9): najpierw klienci bazy (REST API, synchronizacja LAN), potem uchwyt
        // bazy — kolejki odrzucają nowe zadania, a wątki `db-*` są dołączane. Kopia przy
        // zamknięciu (`Drop`) korzysta z połączenia piszącego i własnego połączenia kopii.
        if let Some(server) = self.runtime.rest_api_server.take() {
            server.shutdown_now();
        }
        if let Some(mut sync) = self.sync_ui.service.take() {
            sync.stop();
        }
        if !self
            .services
            .db
            .shutdown(crate::core::database::handle::DB_SHUTDOWN_TIMEOUT)
        {
            log::warn!("the log database handle did not shut down cleanly");
        }
        // `10B.1b` (`B-05`, `B-06`): wątki `stats` i `award-views` kończą się po zamknięciu
        // uchwytu (zapytania dostają `Closed`) i są dołączane, a ich wyniki odrzucane.
        crate::gui::statistics::shutdown_stats_worker(std::time::Duration::from_secs(1));
        crate::gui::awards_matrix::shutdown_award_views_worker(std::time::Duration::from_secs(1));
        // Zapisanie geometrii okna głównego (i pozostałej konfiguracji) przy zamknięciu aplikacji.
        self.save_station_config();
    }
}

impl Drop for SpLogApp {
    fn drop(&mut self) {
        // Workery dziennika są dołączane zawsze i przed kopią przy zamknięciu.
        self.shutdown_log_workers();
        if self.runtime.shutdown_policy == ShutdownPolicy::None {
            return;
        }
        self.backup_on_exit();
    }
}

#[path = "app_async.rs"]
mod app_async;
#[path = "app_backup.rs"]
mod app_backup;
#[path = "app_call_history.rs"]
mod app_call_history;
#[path = "app_call_panel.rs"]
mod app_call_panel;
#[path = "app_cat.rs"]
mod app_cat;
#[path = "app_config.rs"]
mod app_config;
#[path = "app_contest.rs"]
mod app_contest;
#[path = "app_cw.rs"]
mod app_cw;
#[path = "app_entry_command.rs"]
pub(crate) mod app_entry_command;
#[path = "app_files.rs"]
pub(crate) mod app_files;
#[path = "app_hearing.rs"]
mod app_hearing;
#[path = "app_history.rs"]
pub mod app_history;
#[path = "app_log.rs"]
pub mod app_log;
#[path = "app_log_grid.rs"]
pub mod app_log_grid;
#[path = "app_lookup.rs"]
mod app_lookup;
#[path = "app_needed.rs"]
pub(crate) mod app_needed;
#[path = "app_plugins.rs"]
mod app_plugins;
#[path = "app_profiles.rs"]
pub(crate) mod app_profiles;
#[path = "app_qso.rs"]
mod app_qso;
#[path = "app_reference.rs"]
pub mod app_reference;
#[path = "app_schema_rollback.rs"]
mod app_schema_rollback;
#[path = "app_services.rs"]
mod app_services;
#[path = "app_shortcuts.rs"]
pub mod app_shortcuts;
#[path = "app_solar.rs"]
mod app_solar;
#[path = "app_spot_alerts.rs"]
mod app_spot_alerts;
pub(crate) use app_spot_alerts::record_mark;
#[path = "app_wsjtx.rs"]
pub(crate) mod app_wsjtx;

#[path = "app_chrome.rs"]
pub(crate) mod app_chrome;
#[path = "app_crash.rs"]
pub mod app_crash;
#[path = "app_input.rs"]
mod app_input;

#[path = "app_export.rs"]
pub mod app_export;

#[path = "app_large_delete.rs"]
pub(crate) mod app_large_delete;
#[path = "app_layout.rs"]
mod app_layout;
#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
