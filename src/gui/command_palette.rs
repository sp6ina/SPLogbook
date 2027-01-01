// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Wyszukiwarka poleceń (Command Palette) — szybkie uruchamianie akcji i okien
// przez Ctrl+Shift+P, na wzór edytorów kodu i nowoczesnych aplikacji.

use crate::core::confirm_sync::ConfirmService;
use crate::core::i18n::{Key, Language, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::bandmap_spots::JumpDirection;
use crate::gui::palette_items::{PaletteItem, unavailable_text};
use crate::gui::removal::Removal;
use crate::gui::shortcuts::AppAction;
use crate::gui::state::palette::{PaletteRow, PaletteState};
use crate::gui::theme::{Palette, ThemeExt};
use eframe::egui;

/// Pojedyncza akcja dostępna w palecie poleceń.
pub(crate) struct Command {
    pub(crate) label_key: Key,
    /// Menu, w którym jest to polecenie.
    pub(crate) group: Key,
    /// Akcja z rejestru skrótów, jeśli polecenie ma skrót.
    pub(crate) action: Option<AppAction>,
    pub(crate) keywords: &'static str,
    pub(crate) run: fn(&mut SpLogApp),
}

pub(crate) const COMMANDS: &[Command] = &[
    Command {
        label_key: key::CMD_NEW_QSO,
        group: key::MENU_LOG,
        action: Some(AppAction::NewQso),
        keywords: "new qso clear form",
        run: |app| {
            app.wipe_qso_form();
        },
    },
    Command {
        label_key: key::CMD_WIPE_QSO,
        group: key::MENU_LOG,
        action: Some(AppAction::WipeQso),
        keywords: "wipe clear form qso",
        run: |app| {
            app.wipe_qso_form();
        },
    },
    Command {
        label_key: key::CMD_SAVE_QSO,
        group: key::MENU_LOG,
        action: Some(AppAction::SaveQso),
        keywords: "save qso log",
        run: |app| {
            app.save_qso();
        },
    },
    Command {
        label_key: key::CMD_PTT_ON,
        group: key::MENU_RADIO,
        action: Some(AppAction::PttOn),
        keywords: "ptt tx on transmit nadawanie",
        run: |app| {
            let _ = app.dispatch_ptt(
                crate::gui::ptt_input::PttActionSource::CommandPalette,
                crate::gui::ptt_input::PttIntent::RequestOn,
            );
        },
    },
    Command {
        label_key: key::CMD_PTT_OFF,
        group: key::MENU_RADIO,
        action: Some(AppAction::PttOff),
        keywords: "ptt rx off receive odbior",
        run: |app| {
            let _ = app.dispatch_ptt(
                crate::gui::ptt_input::PttActionSource::CommandPalette,
                crate::gui::ptt_input::PttIntent::RequestOff,
            );
        },
    },
    Command {
        label_key: key::CMD_TX_STOP,
        group: key::MENU_RADIO,
        action: None,
        keywords: "stop tx halt abort emergency ptt off cw voice wsjt-x nadawanie zatrzymaj",
        run: |app| {
            app.stop_transmission(crate::gui::ptt_input::PttActionSource::CommandPalette);
        },
    },
    Command {
        label_key: key::CMD_TX_STATUS,
        group: key::MENU_RADIO,
        action: None,
        keywords: "tx unknown reset lock state stan nieznany blokada reset",
        run: |app| {
            app.cat.tx_window.open();
        },
    },
    Command {
        label_key: key::CMD_REFRESH_LOG,
        group: key::MENU_LOG,
        action: Some(AppAction::RefreshLog),
        keywords: "refresh reload log",
        run: |app| {
            app.reload_qsos();
        },
    },
    Command {
        label_key: key::SHORTCUTS_MANUAL_TIME,
        group: key::MENU_LOG,
        action: Some(AppAction::ToggleManualTime),
        keywords: "manual time live date utc paper log old qso past backlog",
        run: |app| app.toggle_manual_time(),
    },
    Command {
        label_key: key::CMD_SEND_SPOT,
        group: key::MENU_SPOTS,
        action: Some(AppAction::SendSpot),
        keywords: "spot send dx cluster",
        run: |app| app.open_send_spot(),
    },
    Command {
        label_key: key::CMD_CAT_DIAGNOSTICS,
        group: key::MENU_RADIO,
        action: None,
        keywords: "cat diagnostics frames trace debug diagnostyka ramki rig radio",
        run: |app| {
            app.gui.dialogs.cat_diagnostics.is_open = true;
        },
    },
    Command {
        label_key: key::CMD_VOICE_KEYER,
        group: key::MENU_RADIO,
        action: Some(AppAction::ToggleVoiceKeyer),
        keywords: "voice keyer ssb cq audio",
        run: |app| {
            app.voice_keyer.show_window = true;
        },
    },
    Command {
        label_key: key::CMD_MANUAL,
        group: key::MENU_HELP,
        action: Some(AppAction::OpenManual),
        keywords: "help manual docs instrukcja",
        run: |app| {
            app.gui.chrome.show_user_manual = true;
            app.gui.chrome.manual_section = None;
        },
    },
    Command {
        label_key: key::CMD_CONNECT_CLUSTER,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "connect dx cluster telnet",
        run: |app| {
            app.connect_dx_cluster();
        },
    },
    Command {
        label_key: key::CMD_DISCONNECT_CLUSTER,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "disconnect dx cluster",
        run: |app| {
            app.disconnect_dx_cluster();
        },
    },
    Command {
        label_key: key::SHORTCUTS_NEXT_NEEDED_SPOT,
        group: key::MENU_SPOTS,
        action: Some(AppAction::NextNeededSpot),
        keywords: "next needed spot atno jump band map qsy",
        run: |app| {
            app.jump_to_needed_spot(JumpDirection::Next);
        },
    },
    Command {
        label_key: key::SHORTCUTS_PREVIOUS_NEEDED_SPOT,
        group: key::MENU_SPOTS,
        action: Some(AppAction::PreviousNeededSpot),
        keywords: "previous needed spot atno jump band map qsy",
        run: |app| {
            app.jump_to_needed_spot(JumpDirection::Previous);
        },
    },
    Command {
        label_key: key::CMD_AWARDS_MATRIX,
        group: key::MENU_LOG,
        action: None,
        keywords: "awards dxcc waz was matrix",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Awards);
        },
    },
    Command {
        label_key: key::CMD_STATISTICS,
        group: key::MENU_LOG,
        action: Some(AppAction::OpenStats),
        keywords: "statistics stats charts",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Statistics);
        },
    },
    Command {
        label_key: key::CMD_WORLD_MAP,
        group: key::MENU_SPOTS,
        action: Some(AppAction::ToggleWorldMap),
        keywords: "world map",
        run: |app| {
            app.views.panel_world_map.visible = true;
            app.world_map.show_window = true;
        },
    },
    Command {
        label_key: key::CMD_MAP_VIEW,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "world map azimuthal great circle projection",
        run: |app| {
            use crate::core::station::MapKind;
            app.open_tile(crate::gui::state::Tile::WorldMap);
            app.config.world_map.view = match app.config.world_map.view {
                MapKind::World => MapKind::Azimuthal,
                MapKind::Azimuthal => MapKind::World,
            };
            app.save_station_config();
        },
    },
    Command {
        label_key: key::CMD_MAP_CARD,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "world map point locator country bearing distance",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::WorldMap);
            app.open_map_card_from_keyboard();
        },
    },
    Command {
        label_key: key::CMD_WATERFALL,
        group: key::MENU_RADIO,
        action: None,
        keywords: "waterfall spectrum sdr fft",
        run: |app| {
            app.views.panel_waterfall.visible = true;
        },
    },
    Command {
        label_key: key::CMD_SATELLITES,
        group: key::MENU_RADIO,
        action: None,
        keywords: "satellite pass",
        run: |app| {
            app.views.panel_satellites.visible = true;
            app.satellites.show_window = true;
        },
    },
    Command {
        label_key: key::CMD_SOLAR_PANEL,
        group: key::MENU_VIEW,
        action: None,
        keywords: "solar propagation sfi",
        run: |app| {
            app.views.panel_solar.visible = true;
            app.solar.show_panel = true;
        },
    },
    Command {
        label_key: key::CMD_BANDMAP,
        group: key::MENU_SPOTS,
        action: Some(AppAction::ToggleBandmap),
        keywords: "bandmap spots",
        run: |app| {
            app.views.panel_bandmap.visible = true;
            app.gui.windows.show_bandmap_window = true;
        },
    },
    Command {
        label_key: key::CMD_CLUSTER,
        group: key::MENU_SPOTS,
        action: Some(AppAction::ToggleCluster),
        keywords: "cluster dx spots",
        run: |app| {
            app.views.panel_cluster.visible = true;
            app.gui.windows.show_cluster_panel = true;
        },
    },
    Command {
        label_key: key::ALERTS_WINDOW_TITLE,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "spot alerts rules atno lotw mute history sound alarm",
        run: |app| {
            app.open_spot_alerts();
        },
    },
    Command {
        label_key: key::CALENDAR_TITLE,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "calendar contests dxpeditions agenda wwff ics reminder",
        run: |app| app.calendar.open = true,
    },
    Command {
        label_key: key::CMD_VFO,
        group: key::MENU_RADIO,
        action: None,
        keywords: "vfo radio cat",
        run: |app| {
            app.views.panel_vfo.visible = true;
            app.gui.windows.show_vfo_panel = true;
        },
    },
    Command {
        label_key: key::CMD_QSO_ENTRY,
        group: key::MENU_LOG,
        action: None,
        keywords: "qso entry form",
        run: |app| {
            app.views.panel_qso.visible = true;
        },
    },
    Command {
        label_key: key::CMD_LOGBOOK,
        group: key::MENU_LOG,
        action: Some(AppAction::FocusLog),
        keywords: "logbook table log",
        run: SpLogApp::focus_log_table,
    },
    Command {
        label_key: key::CMD_CONTEST_MODULE,
        group: key::MENU_CONTEST,
        action: None,
        keywords: "contest cabrillo",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Contest);
        },
    },
    Command {
        label_key: key::CMD_CW_TERMINAL,
        group: key::MENU_RADIO,
        action: None,
        keywords: "cw terminal macros keyer",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::CwMacros);
        },
    },
    Command {
        label_key: key::CMD_ONLINE_SYNC,
        group: key::MENU_LOG,
        action: None,
        keywords: "online sync lotw eqsl clublog",
        run: |app| {
            app.online.show_online_sync_window = true;
        },
    },
    Command {
        label_key: key::CMD_QSL_DESIGNER,
        group: key::MENU_LOG,
        action: None,
        keywords: "qsl label designer print",
        run: |app| {
            app.gui.dialogs.qsl_designer_dialog.is_open = true;
        },
    },
    Command {
        label_key: key::CMD_FIND_DUPLICATES,
        group: key::MENU_LOG,
        action: None,
        keywords: "duplicates find",
        run: |app| {
            app.duplicates.show_window = true;
        },
    },
    Command {
        label_key: key::LOG_CHECK_TITLE,
        group: key::MENU_LOG,
        action: None,
        keywords: "check repair fix log frequency callsign confirmation 14.025 kontrola napraw",
        run: SpLogApp::open_log_check,
    },
    Command {
        label_key: key::CMD_STATION_PROFILES,
        group: key::MENU_RADIO,
        action: Some(AppAction::OpenProfiles),
        keywords: "station profiles",
        run: |app| {
            app.gui.windows.show_station_profiles_window = true;
        },
    },
    Command {
        label_key: key::QSO_FIELDS_TITLE,
        group: key::MENU_LOG,
        action: None,
        keywords: "fields form pota wwff sota iota pga state",
        run: |app| {
            app.gui.windows.show_entry_fields = true;
        },
    },
    Command {
        label_key: key::CMD_COLUMN_SETTINGS,
        group: key::MENU_LOG,
        action: None,
        keywords: "columns logbook",
        run: |app| {
            app.gui.windows.show_column_settings = true;
        },
    },
    Command {
        label_key: key::CMD_ADVANCED_FILTER,
        group: key::MENU_LOG,
        action: Some(AppAction::FocusFilter),
        keywords: "advanced filter",
        run: |app| {
            app.gui.dialogs.advanced_filter_dialog.is_open = true;
        },
    },
    Command {
        label_key: key::CMD_MULTI_OP,
        group: key::MENU_CONTEST,
        action: None,
        keywords: "multi op network",
        run: |app| {
            app.gui.windows.show_multi_op_window = true;
        },
    },
    Command {
        label_key: key::DATA_SOURCES_TITLE,
        group: key::MENU_SETTINGS,
        action: None,
        keywords: "data sources privacy network online noaa wwff pota rbn sota psk reporter",
        run: |app| app.feeds.window = true,
    },
    Command {
        label_key: key::COMPARE_TITLE,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "antenna comparison compare power dipole snr rbn psk reporter my_antenna",
        run: |app| app.hearing.compare.window = true,
    },
    Command {
        label_key: key::SHORTCUTS_TOGGLE_TX_STATE,
        group: key::MENU_SPOTS,
        action: Some(AppAction::ToggleTxState),
        keywords: "antenna comparison toggle switch state a b power",
        run: |app| app.toggle_tx_state(),
    },
    Command {
        label_key: key::CMD_SERVICES,
        group: key::MENU_LOG,
        action: None,
        keywords: "confirmations services overview status lotw eqsl qrz club log wavelog",
        run: |app| {
            app.online.show_online_sync_window = true;
            app.online.active_tab = crate::gui::state::SyncTab::Services;
        },
    },
    Command {
        label_key: key::CMD_FETCH_ALL_SERVICES,
        group: key::MENU_LOG,
        action: None,
        keywords: "confirmations download all services",
        run: SpLogApp::fetch_all_services,
    },
    Command {
        label_key: key::CMD_CONFIRM_GAPS,
        group: key::MENU_LOG,
        action: None,
        keywords: "unconfirmed dxcc country band missing qsl request",
        run: |app| {
            app.online.show_online_sync_window = true;
            app.find_confirm_gaps();
        },
    },
    Command {
        label_key: key::CMD_FETCH_LOTW,
        group: key::MENU_LOG,
        action: None,
        keywords: "lotw confirmations download qsl",
        run: |app| app.start_confirm_fetch(ConfirmService::Lotw, false),
    },
    Command {
        label_key: key::CMD_FETCH_EQSL,
        group: key::MENU_LOG,
        action: None,
        keywords: "eqsl confirmations download inbox qsl",
        run: |app| app.start_confirm_fetch(ConfirmService::Eqsl, false),
    },
    Command {
        label_key: key::CMD_FETCH_QRZ,
        group: key::MENU_LOG,
        action: None,
        keywords: "qrz confirmations download qsl logbook",
        run: |app| app.start_confirm_fetch(ConfirmService::Qrz, true),
    },
    Command {
        label_key: key::CMD_COMPARE_QRZ,
        group: key::MENU_LOG,
        action: None,
        keywords: "qrz compare logbook missing difference",
        run: SpLogApp::start_qrz_compare,
    },
    Command {
        label_key: key::CMD_FETCH_CLUBLOG,
        group: key::MENU_LOG,
        action: None,
        keywords: "club log matches other station",
        run: |app| app.start_confirm_fetch(ConfirmService::ClubLog, true),
    },
    Command {
        label_key: key::CMD_CLUBLOG_CARDS,
        group: key::MENU_LOG,
        action: None,
        keywords: "club log oqrs card request qsl direct",
        run: SpLogApp::fetch_clublog_cards,
    },
    Command {
        label_key: key::CMD_WAVELOG_NEW,
        group: key::MENU_LOG,
        action: None,
        keywords: "wavelog download new qso import server",
        run: SpLogApp::fetch_wavelog_qsos,
    },
    Command {
        label_key: key::CMD_WAVELOG_CONFIRMATIONS,
        group: key::MENU_LOG,
        action: None,
        keywords: "wavelog download confirmations qsl lotw eqsl server",
        run: |app| app.start_confirm_fetch(ConfirmService::Wavelog, true),
    },
    Command {
        label_key: key::CMD_PSK_REPORTER,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "psk reporter spots",
        run: |app| {
            app.online.show_online_sync_window = true;
            app.online.active_tab = crate::gui::state::SyncTab::PskReporter;
        },
    },
    Command {
        label_key: key::CMD_WSPR_MONITOR,
        group: key::MENU_DIGITAL,
        action: None,
        keywords: "wspr monitor",
        run: |app| {
            app.wspr.show_window = true;
        },
    },
    Command {
        label_key: key::CMD_ABOUT,
        group: key::MENU_HELP,
        action: None,
        keywords: "about",
        run: |app| {
            app.gui.chrome.show_about_window = true;
        },
    },
    Command {
        label_key: key::CMD_SHORTCUTS,
        group: key::MENU_HELP,
        action: Some(AppAction::ToggleShortcutsHelp),
        keywords: "shortcuts keyboard",
        run: |app| {
            app.gui.chrome.show_shortcuts_window = true;
        },
    },
    Command {
        label_key: key::CMD_COLOR_LEGEND,
        group: key::MENU_HELP,
        action: None,
        keywords: "legend colors",
        run: |app| {
            app.gui.chrome.show_legend_window = true;
        },
    },
    Command {
        label_key: key::THEME_CUSTOM_MENU,
        group: key::MENU_SETTINGS,
        action: None,
        keywords: "theme accent colour color density personalize",
        run: |app| {
            let accent = app.gui.appearance.theme_preset.palette().accent;
            app.open_theme_customizer([accent.r(), accent.g(), accent.b()]);
        },
    },
    Command {
        label_key: key::STATUSBAR_CUSTOMIZE_MENU,
        group: key::MENU_SETTINGS,
        action: None,
        keywords: "status bar items order",
        run: |app| {
            app.gui.windows.show_status_bar_settings = true;
        },
    },
    Command {
        label_key: key::WORKSPACE_LOCK,
        group: key::MENU_WORKSPACE,
        action: None,
        keywords: "lock layout workspace unlock",
        run: |app| {
            let locked = app.layout_locked();
            app.set_layout_locked(!locked);
        },
    },
    Command {
        label_key: key::BANDPLAN_MENU,
        group: key::MENU_SETTINGS,
        action: None,
        keywords: "band plan segments bandplan",
        run: |app| {
            app.open_bandplan_editor();
        },
    },
    Command {
        label_key: key::CMD_WIZARD,
        group: key::MENU_SETTINGS,
        action: None,
        keywords: "wizard setup",
        run: |app| {
            app.gui.chrome.show_welcome_wizard = true;
            app.gui.chrome.wizard_tab = 0;
        },
    },
    Command {
        label_key: key::CMD_TOGGLE_THEME,
        group: key::MENU_SETTINGS,
        action: Some(AppAction::CycleTheme),
        keywords: "theme cycle colors",
        run: |app| {
            app.cycle_theme();
        },
    },
    Command {
        label_key: key::QSO_CLEAR,
        group: key::MENU_LOG,
        action: None,
        keywords: "clear qso form wipe",
        run: |app| {
            app.clear_qso_form();
        },
    },
    Command {
        label_key: key::QSO_DELETE,
        group: key::MENU_LOG,
        action: None,
        keywords: "delete qso remove",
        run: |app| {
            app.ask_to_delete_selected();
        },
    },
    Command {
        label_key: key::MENU_JOURNAL_MGMT,
        group: key::MENU_LOG,
        action: None,
        keywords: "journal logbook manage",
        run: |app| {
            app.open_journal_manager();
        },
    },
    Command {
        label_key: key::MENU_IMPORT_ADIF,
        group: key::MENU_LOG,
        action: Some(AppAction::ImportAdif),
        keywords: "import adif adi",
        run: |app| {
            app.trigger_import_adif();
        },
    },
    Command {
        label_key: key::MENU_EXPORT_ADIF,
        group: key::MENU_LOG,
        action: None,
        keywords: "export adif adi",
        run: |app| {
            app.trigger_export_adif();
        },
    },
    Command {
        label_key: key::MENU_EXPORT_ADX,
        group: key::MENU_LOG,
        action: None,
        keywords: "export adx xml",
        run: |app| {
            app.trigger_export_adx();
        },
    },
    Command {
        label_key: key::MENU_EXPORT_CSV,
        group: key::MENU_LOG,
        action: Some(AppAction::ExportCsv),
        keywords: "export csv spreadsheet",
        run: |app| {
            app.gui.dialogs.csv_export_dialog.open();
        },
    },
    Command {
        label_key: key::MENU_EXPORT_SOTA,
        group: key::MENU_LOG,
        action: None,
        keywords: "export sota summit csv",
        run: |app| {
            let call = app.config.station.callsign.clone();
            app.gui.dialogs.sota_dialog.open(&call);
        },
    },
    Command {
        label_key: key::MENU_EXPORT_PDF,
        group: key::MENU_LOG,
        action: None,
        keywords: "export pdf print",
        run: |app| {
            app.export_pdf_log();
        },
    },
    Command {
        label_key: key::MENU_EXPORT_GPX,
        group: key::MENU_LOG,
        action: None,
        keywords: "export gpx track map",
        run: |app| {
            app.export_gpx_log();
        },
    },
    Command {
        label_key: key::MENU_BACKUP,
        group: key::MENU_LOG,
        action: None,
        keywords: "backup copy save",
        run: |app| {
            app.run_manual_backup();
        },
    },
    Command {
        label_key: key::TOOLS_CAT_CONNECTION,
        group: key::MENU_RADIO,
        action: None,
        keywords: "cat hamlib rig radio connection",
        run: |app| {
            app.gui.windows.show_cat_settings_window = true;
        },
    },
    Command {
        label_key: key::TOOLS_CW_TERMINAL,
        group: key::MENU_RADIO,
        action: Some(AppAction::ToggleCwTerminal),
        keywords: "cw terminal keyer morse",
        run: |app| {
            app.gui.dialogs.cw_terminal_dialog.is_open = true;
        },
    },
    Command {
        label_key: key::REF_WOL,
        group: key::MENU_RADIO,
        action: None,
        keywords: "wake on lan wol power",
        run: |app| {
            app.gui.dialogs.wol_dialog.open();
        },
    },
    Command {
        label_key: key::REF_IOTA_DB,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "iota islands",
        run: |app| {
            app.gui.dialogs.iota_dialog.open();
        },
    },
    Command {
        label_key: key::REF_STATES_DB,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "states provinces",
        run: |app| {
            app.gui.dialogs.states_dialog.open();
        },
    },
    Command {
        label_key: key::REF_QSL_MANAGERS,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "qsl managers via",
        run: |app| {
            app.gui.dialogs.qsl_manager_dialog.open();
        },
    },
    Command {
        label_key: key::REF_PREFIX_MANAGER,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "prefix dxcc",
        run: |app| {
            app.gui.dialogs.prefix_manager_dialog.open();
        },
    },
    Command {
        label_key: key::REF_CLUBS_EDITOR,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "clubs membership",
        run: |app| {
            app.open_clubs_editor();
        },
    },
    Command {
        label_key: key::REF_UPDATE_ONLINE_DBS,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "update databases online",
        run: |app| {
            app.trigger_database_update();
        },
    },
    Command {
        label_key: key::REF_CF_INSTALL,
        group: key::MENU_REFERENCES,
        action: None,
        keywords: "country files cty download",
        run: |app| {
            app.trigger_country_files_download();
        },
    },
    Command {
        label_key: key::REF_MOON_SUN,
        group: key::MENU_TOOLS,
        action: None,
        keywords: "moon sun astronomy eme",
        run: |app| {
            app.gui.dialogs.astronomy_dialog.open();
        },
    },
    Command {
        label_key: key::MENU_OPERATOR_ASSISTANT,
        group: key::MENU_TOOLS,
        action: None,
        keywords: "assistant operator call now needed dx advice",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Assistant);
        },
    },
    Command {
        label_key: key::MENU_PLUGIN_MANAGER,
        group: key::MENU_TOOLS,
        action: None,
        keywords: "plugins rhai scripts",
        run: |app| {
            app.plugins_ui.show_manager = true;
        },
    },
    Command {
        label_key: key::MENU_PLUGIN_MARKETPLACE,
        group: key::MENU_TOOLS,
        action: None,
        keywords: "plugins marketplace store",
        run: |app| {
            app.marketplace.show_window = true;
        },
    },
    Command {
        label_key: key::CONTEST_CUSTOM_EDITOR_TITLE,
        group: key::MENU_CONTEST,
        action: None,
        keywords: "contest custom editor",
        run: |app| {
            app.contest.show_custom_editor = true;
        },
    },
    Command {
        label_key: key::CONTEST_EXPORT_CABRILLO,
        group: key::MENU_CONTEST,
        action: None,
        keywords: "cabrillo contest export",
        run: |app| {
            app.export_cabrillo();
        },
    },
    Command {
        label_key: key::WORKSPACE_MANAGE_PROFILES,
        group: key::MENU_WORKSPACE,
        action: None,
        keywords: "workspace layout profiles",
        run: |app| {
            app.gui.windows.show_workspace_profiles_window = true;
        },
    },
    Command {
        label_key: key::HELP_CHANGELOG,
        group: key::MENU_HELP,
        action: None,
        keywords: "changelog changes news",
        run: |app| {
            app.updates.show_changelog_window = true;
        },
    },
    Command {
        label_key: key::HELP_CHECK_UPDATES,
        group: key::MENU_HELP,
        action: None,
        keywords: "update check version",
        run: |app| {
            app.updates.show_update_window = true;
        },
    },
    Command {
        label_key: key::HISTORY_MENU,
        group: key::MENU_LOG,
        action: None,
        keywords: "history changes undo versions",
        run: |app| {
            app.log_view.history.window.open(None);
        },
    },
    Command {
        label_key: key::MENU_RESTORE_BACKUP,
        group: key::MENU_LOG,
        action: None,
        keywords: "restore backup copy",
        run: |app| {
            app.restore_from_backup_dialog();
        },
    },
    Command {
        label_key: key::STATION_EQUIPMENT,
        group: key::MENU_RADIO,
        action: None,
        keywords: "equipment ledger antenna",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Ledger);
        },
    },
    Command {
        label_key: key::WSJTX_OPEN_WINDOW,
        group: key::MENU_DIGITAL,
        action: None,
        keywords: "wsjtx wsjt-x ft8 digital",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Wsjtx);
        },
    },
    Command {
        label_key: key::JS8_OPEN_WINDOW,
        group: key::MENU_DIGITAL,
        action: None,
        keywords: "js8call js8 messages digital",
        run: |app| {
            app.open_tile(crate::gui::state::Tile::Js8Call);
        },
    },
    Command {
        label_key: key::KEYS_OPEN,
        group: key::MENU_HELP,
        action: None,
        keywords: "keyboard shortcuts keys change n1mm",
        run: |app| {
            app.open_shortcut_editor();
        },
    },
    Command {
        label_key: key::ENTRY_CMD_HELP_TITLE,
        group: key::MENU_HELP,
        action: None,
        keywords: "callsign field commands help",
        run: |app| {
            app.gui.windows.show_entry_commands = true;
        },
    },
    Command {
        label_key: key::HELP_TROUBLESHOOTING,
        group: key::MENU_HELP,
        action: None,
        keywords: "troubleshooting problems help",
        run: |app| {
            app.gui.chrome.show_user_manual = true;
            app.gui.chrome.manual_section = Some("troubleshooting".to_string());
        },
    },
    Command {
        label_key: key::VIEW_RESET_LAYOUT,
        group: key::MENU_WORKSPACE,
        action: None,
        keywords: "reset layout panels default",
        run: |app| {
            app.ask_removal(Removal::ResetLayout, "");
        },
    },
    Command {
        label_key: key::VIEW_COMPACT_HUD,
        group: key::MENU_VIEW,
        action: None,
        keywords: "compact mini hud",
        run: |app| {
            app.config.compact_hud_mode = !app.config.compact_hud_mode;
            app.save_station_config();
        },
    },
    Command {
        label_key: key::WORKSPACE_PAGE_ADD,
        group: key::MENU_WORKSPACE,
        action: None,
        keywords: "add page tab workspace",
        run: |app| {
            app.add_workspace_page();
        },
    },
    Command {
        label_key: key::CLUSTER_CLEAR_SPOTS,
        group: key::MENU_SPOTS,
        action: None,
        keywords: "clear spots cluster",
        run: |app| {
            app.cluster.spots.clear();
            app.clear_sdr_spots();
        },
    },
];

/// Wysokość wiersza listy.
const ROW_HEIGHT: f32 = 26.0;

/// Renderuje okno palety poleceń. Wywoływane co klatkę z `app.update()`.
pub fn render_command_palette(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.gui.chrome.show_command_palette {
        if app.gui.palette.shown_for.is_some() {
            app.gui.palette = PaletteState::default();
        }
        return;
    }

    let lang = app.gui.appearance.language;
    let mut open = true;
    let mut chosen: Option<usize> = None;
    let mut remember = None;

    egui::Window::new(egui::RichText::new(format!("🔎 {}", tr(key::PALETTE_TITLE, lang))).strong())
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 90.0])
        .default_width(680.0)
        .show(ctx, |ui| {
            let field = egui::TextEdit::singleline(&mut app.gui.chrome.command_palette_query)
                .id(egui::Id::new("modal_dialog_focus"))
                .hint_text(tr(key::PALETTE_SEARCH_HINT, lang))
                .desired_width(ui.available_width());
            let resp = a11y::named(ui.add(field), tr(key::PALETTE_TITLE, lang));
            // F-02: fokus w pierwszej klatce po otwarciu — pisanie bez sięgania po mysz.
            if std::mem::take(&mut app.gui.chrome.command_palette_focus_pending) {
                resp.request_focus();
            }
            if resp.changed() {
                app.gui.chrome.command_palette_selected = 0;
                app.gui.palette.moved = false;
            }
            app.refresh_palette(ctx);

            // Nawigacja strzałkami i zatwierdzenie Enterem. Gdy fokus jest na przełączniku albo
            // przycisku okna, klawisze należą do niego i nie wykonują polecenia z listy.
            let elsewhere = ui.memory(|m| m.focused().is_some_and(|id| id != resp.id));
            let pressed = |wanted| !elsewhere && ui.input(|i| i.key_pressed(wanted));
            if pressed(egui::Key::ArrowDown) {
                app.move_palette_selection(true);
            }
            if pressed(egui::Key::ArrowUp) {
                app.move_palette_selection(false);
            }
            if pressed(egui::Key::Enter) {
                chosen = app.selected_palette_row();
                // Pole jednowierszowe oddaje fokus po `Enter`. Gdy polecenie się nie wykona,
                // paleta zostaje otwarta i można pisać dalej, a strzałki zostają w polu.
                resp.request_focus();
                let keep = egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                };
                ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, keep));
            }

            ui.separator();
            if let Some(row) = render_rows(app, ui, lang) {
                chosen = Some(row);
            }
            ui.separator();
            remember = render_recent_settings(app, ui, lang);
        });

    if let Some(remember) = remember {
        app.set_palette_recent(remember);
    }
    // Pozycja niedostępna zostawia paletę otwartą: powód jest w jej wierszu.
    let chosen = chosen.and_then(|row| {
        let palette = &app.gui.palette;
        let item = &palette.items[palette.rows.get(row)?.item];
        item.unavailable.is_none().then(|| item.clone())
    });
    // H-09: polecenie zamyka paletę. `10B.1g` (`F-HIGH-08`): zamyka ją przed wykonaniem i
    // odświeża bramki, bo polecenia PTT odrzucałaby bramka modalna samej palety. Każde inne
    // otwarte okno modalne nadal je blokuje.
    app.gui.chrome.show_command_palette = open && chosen.is_none();
    if let Some(item) = chosen {
        app.gui.chrome.command_palette_query.clear();
        app.gui.palette = PaletteState::default();
        ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("modal_dialog_focus")));
        app.refresh_focus_gates(ctx);
        app.run_palette_item(ctx, &item);
        app.refresh_focus_gates(ctx);
    }
}

/// Lista wyników. Rysowane są tylko widoczne wiersze; zwraca numer klikniętego.
fn render_rows(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) -> Option<usize> {
    let palette = ui.palette();
    let selected = app.selected_palette_row();
    let scroll = std::mem::take(&mut app.gui.palette.scroll_to_selected);
    let state = &app.gui.palette;
    let spoken = match selected {
        Some(row) => state.items[state.rows[row].item].spoken(lang),
        None if state.rows.is_empty() => tr(key::PALETTE_NO_RESULTS, lang).to_string(),
        None => tr(key::PALETTE_TRANSMIT_HINT, lang).to_string(),
    };
    a11y::status_region(
        ui.ctx(),
        egui::Id::new("command_palette_status"),
        egui::accesskit::Live::Polite,
        &spoken,
    );
    if selected.is_none() {
        // Brak wyników albo pierwsze jest polecenie, które nadaje.
        ui.label(egui::RichText::new(spoken).color(palette.text_muted));
    }
    let mut clicked = None;
    let spacing = ui.spacing().item_spacing.y;
    egui::ScrollArea::vertical()
        .max_height(364.0)
        .auto_shrink([false, true])
        .show_rows(ui, ROW_HEIGHT, state.rows.len(), |ui, range| {
            if scroll && let Some(row) = selected {
                let top = ui.max_rect().top();
                let offset = (row as f32 - range.start as f32) * (ROW_HEIGHT + spacing);
                let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
                let at = egui::pos2(ui.max_rect().left(), top + offset);
                ui.scroll_to_rect(egui::Rect::from_min_size(at, size), None);
            }
            for index in range {
                let row = &state.rows[index];
                let item = &state.items[row.item];
                let is_selected = selected == Some(index);
                let text = row_text(ui, item, row, is_selected, &palette, lang);
                let mut right = tr(item.group, lang).to_string();
                if !item.shortcut.is_empty() {
                    right = format!("{right}   {}", item.shortcut);
                }
                let button = egui::Button::selectable(is_selected, text)
                    .shortcut_text(right)
                    .truncate()
                    .sense(egui::Sense::CLICK);
                let size = [ui.available_width(), ROW_HEIGHT];
                let button = a11y::named_with(ui.add_sized(size, button), || item.spoken(lang));
                if button.clicked() {
                    clicked = Some(index);
                }
            }
        });
    clicked
}

/// Nazwa z podkreślonym dopasowaniem i skutek albo powód niedostępności.
fn row_text(
    ui: &egui::Ui,
    item: &PaletteItem,
    row: &PaletteRow,
    selected: bool,
    palette: &Palette,
    lang: Language,
) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let color = match (&item.unavailable, selected) {
        (Some(_), _) => palette.text_muted,
        (None, true) => palette.accent,
        (None, false) => palette.text_primary,
    };
    let plain = egui::TextFormat::simple(font.clone(), color);
    let muted = egui::TextFormat::simple(small, palette.text_muted);
    let found = egui::TextFormat {
        underline: egui::Stroke::new(1.5, palette.accent),
        ..egui::TextFormat::simple(font, palette.accent)
    };
    let mut job = egui::text::LayoutJob::default();
    if selected {
        job.append("▶ ", 0.0, plain.clone());
    }
    if row.recent {
        job.append("🕘 ", 0.0, muted.clone());
    }
    if item.transmits {
        let text = format!("📡 {}: ", tr(key::PALETTE_TRANSMITS, lang));
        job.append(&text, 0.0, plain.clone());
    }
    let mut marked = row.marked.iter().peekable();
    let mut run = String::new();
    let mut run_found = false;
    for (index, c) in item.label.chars().enumerate() {
        let is_found = marked.next_if(|at| **at == index).is_some();
        if is_found != run_found {
            let format = if run_found { &found } else { &plain };
            job.append(&run, 0.0, format.clone());
            run.clear();
            run_found = is_found;
        }
        run.push(c);
    }
    job.append(&run, 0.0, if run_found { found } else { plain });
    let detail = match &item.unavailable {
        Some(reason) => unavailable_text(reason, lang),
        None => item.detail.clone(),
    };
    job.append(&detail, 12.0, muted);
    job
}

/// Pamiętanie ostatnio używanych i czyszczenie listy; `Some` to nowe ustawienie.
fn render_recent_settings(app: &SpLogApp, ui: &mut egui::Ui, lang: Language) -> Option<bool> {
    let settings = &app.config.palette;
    let mut remember = settings.remember_recent;
    let mut changed = None;
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut remember, tr(key::PALETTE_REMEMBER, lang))
            .changed()
        {
            changed = Some(remember);
        }
        let clear = egui::Button::new(tr(key::PALETTE_CLEAR_RECENT, lang));
        if ui.add_enabled(!settings.recent.is_empty(), clear).clicked() {
            changed = Some(remember);
        }
    });
    changed
}
