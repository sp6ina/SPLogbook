// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

pub mod a11y;
pub mod advanced_filter;
pub mod antenna_compare_view;
pub mod app;
pub mod astronomy_dialog;
pub mod awards_matrix;
pub mod bandmap;
pub mod bandmap_spots;
pub mod bandplan_editor;
pub mod bulk_window;
pub mod calendar_view;
pub mod call_advice_view;
pub mod callers_panel;
pub mod cat_diagnostics;
pub mod cat_settings;
pub mod changelog;
pub mod clublog_view;
pub mod clubs_editor;
pub mod cluster_panel;
pub mod command_palette;
pub mod contest;
mod contest_spot_view;
pub mod csv_export_dialog;
pub mod cw_macros;
pub mod cw_terminal;
pub mod data_sources_view;
pub mod drill_filter;
pub(crate) mod programme_fields;
pub mod queue_panel;
mod spot_color_editor;
pub use app::{SpLogApp, compute_observed_repaint_delay, duration_until_next_second};
pub use drill_filter::{DrillFilter, QslDrillStatus};
pub mod find_duplicates;
pub mod fldigi_panel;
pub mod foreign_qso_window;
#[cfg(test)]
mod glyph_tests;
pub mod hearing_view;
pub mod history_window;
pub mod icons;
pub mod iota_browser;
pub mod journal_manager;
pub mod js8_panel;
pub mod log_check_window;
pub mod log_compare_view;
pub mod log_grid;
pub mod logbook_table;
pub mod manual_time_view;
pub mod map_card;
pub mod map_data;
pub mod map_layers;
pub mod map_squares;
pub mod map_view;
pub mod marketplace;
pub mod menu;
pub mod mini_hud;
mod multi_op_differences;
pub mod multi_op_window;
pub mod net_label;
pub mod open_call_window;
pub use multi_op_window::SyncUiState;
pub mod confirm_fetch_view;
pub mod online_sync;
pub mod online_sync_upload;
pub mod operator_assistant;
pub mod pagination;
pub mod palette_items;
pub mod photo_viewer;
pub mod plugin_manager;
pub mod prefix_manager;
pub mod profile_links_ui;
pub mod psk_send_view;
pub mod ptt_input;
pub mod qsl_designer;
pub mod qsl_manager;
pub mod qso_entry;
pub(crate) mod reference_fields;
pub(crate) mod removal;
pub mod satellites;
pub mod secret_field;
pub mod send_spot;
pub mod services_view;
pub mod shortcut_map;
pub mod shortcuts;
pub mod shortcuts_window;
pub use ptt_input::{
    PttActionSource, PttDispatchOutcome, PttFocusReleaseGuard, PttImeTracker, PttInputSnapshot,
    PttIntent, PttPortError, PttTransmitPort, PttTransmitState, dispatch as dispatch_ptt_intent,
};
pub use shortcuts::{
    ActiveFocusContext, AppAction, ConflictPolicy, ModalPolicy, ModifierPolicy, RepeatPolicy,
    ShortcutBinding, ShortcutContext, ShortcutGates, ShortcutRegistry, is_ctrl_modifier,
};
pub mod solar_panel;
pub mod sota_dialog;
pub(crate) mod spot_refs;
pub(crate) mod spot_status;
pub mod startup_window;
pub mod state;
pub mod states_browser;
pub use state::*;
pub mod spot_alert_editor;
pub mod spot_alert_preview;
pub mod spot_alert_window;
pub mod station_ledger;
pub mod station_profiles;
pub mod statistics;
#[cfg(test)]
pub(crate) mod text_fit;
pub(crate) mod text_room;
pub mod theme;
pub mod theme_customizer;
pub mod translation_report;
pub(crate) mod tx_status;
pub(crate) mod tx_status_window;
pub(crate) mod tx_stop_watch;
pub(crate) mod upload_queue_view;
pub mod user_manual;
pub mod vfo_panel;
pub mod voice_keyer;
pub mod waterfall_panel;
pub mod wavelog_view;
pub mod welcome_wizard;
pub mod wheel;
pub(crate) mod window_footer;
pub mod wol_dialog;
pub(crate) mod work_windows;
pub mod workspace_pages;
pub mod workspace_profiles;
pub mod world_map;
pub mod wsjtx_window;
pub mod wspr_panel;

/// Pomocnik rysujący mały przycisk "↗" (Odepnij do osobnego okna OS) bezpośrednio na pasku tytułowym okna egui.
/// Wersja warunkowa — rejestruje przycisk jako `sublayer` okna w pamięci egui.
/// Dzięki temu przycisk ZAWSZE pozostaje na wierzchu paska tytułowego swojego okna rodzica,
/// ale gdy inne okno przykryje to okno, przycisk prawidłowo chowa się pod oknem wierzchnim.
pub fn render_titlebar_popout_button_if(
    ctx: &eframe::egui::Context,
    id_str: &str,
    parent_layer: eframe::egui::LayerId,
    window_rect: eframe::egui::Rect,
    popout_target: &mut bool,
    show: bool,
    lang: crate::core::i18n::Language,
) {
    if !show {
        return;
    }
    let btn_pos = window_rect.min + eframe::egui::vec2(22.0, 2.0);
    let area_id = eframe::egui::Id::new(id_str);
    let child_layer = eframe::egui::LayerId::new(eframe::egui::Order::Middle, area_id);

    // Rejestracja jako sublayer okna rodzica w egui:
    ctx.memory_mut(|mem| {
        mem.areas_mut().set_sublayer(parent_layer, child_layer);
    });

    eframe::egui::Area::new(area_id)
        .fixed_pos(btn_pos)
        .order(eframe::egui::Order::Middle)
        .interactable(true)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = eframe::egui::vec2(0.0, 0.0);
            let palette = crate::gui::theme::ThemeExt::palette(ui);
            if crate::gui::theme::undock_button(
                ui,
                &palette,
                crate::core::i18n::tr(crate::core::i18n::key::GUI_POPOUT_TOOLTIP, lang),
            )
            .clicked()
            {
                *popout_target = true;
            }
        });
}

/// Buduje tekstowy sparkline (▁▂▃▄▅▆▇█) z listy wartości liczbowych.
pub fn text_sparkline(values: &[f64], min: f64, max: f64) -> String {
    const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let range = (max - min).max(1e-9);
    values
        .iter()
        .map(|v| {
            let idx = (((v - min) / range) * 7.0).round().clamp(0.0, 7.0) as usize;
            BLOCKS[idx]
        })
        .collect()
}
