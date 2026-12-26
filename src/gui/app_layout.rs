// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

// Układ dokowania i kafelki.
use super::*;
use crate::gui::state::Tile;
use crate::gui::theme::ThemeExt;

impl SpLogApp {
    /// Kolejność paneli (identyfikatorów kafelków) używana przy budowaniu
    /// układu dokowania oraz przy synchronizacji widoczności.
    pub fn all_tile_ids() -> [&'static str; 17] {
        crate::gui::state::DockWorkspace::all_tile_ids()
    }

    pub fn panel_config(&self, id: &str) -> &ViewPanelConfig {
        crate::gui::state::DockWorkspace::panel_config(&self.views, id)
    }

    /// Buduje początkowy `DockState` z konfiguracji. Preferuje zapisany układ
    /// (`dock_layout`); w przeciwnym razie odtwarza układ kolumnowy
    /// na podstawie pól `column`/`order` poszczególnych paneli.
    pub fn build_dock_state(&mut self, dock_layout: Option<&serde_json::Value>) {
        self.gui.workspace.build(dock_layout, &self.views);
    }

    /// Odtwarza dokowany układ z pól `column`/`order` paneli (3 kolumny
    /// ułożone poziomo). Używane przy pierwszym uruchomieniu i po resecie.
    pub fn rebuild_dock_state_from_panels(&mut self) {
        self.gui.workspace.rebuild_from_views(&self.views);
    }

    /// Uzgadnia zawartość `dock_state` ze stanem konfiguracji paneli:
    /// usuwa karty paneli ukrytych/odpiętych i dodaje brakujące karty paneli
    /// widocznych i zadokowanych.
    pub fn sync_dock_state(&mut self) {
        self.gui.workspace.sync_with_views(&self.views);
    }

    /// Serializuje bieżący układ dokowania do surowego JSON (do zapisu w konfiguracji).
    pub fn serialize_dock_layout(&self) -> Option<serde_json::Value> {
        self.gui.workspace.serialize_layout()
    }

    /// Renders a floating panel body inside a native multi-viewport OS window.
    /// Restores the window's saved position/size and captures any user
    /// move/resize so the geometry survives detach/dock cycles and can be
    /// moved to another monitor.
    pub fn show_floating_viewport<T>(
        &mut self,
        ctx: &egui::Context,
        viewport_id: egui::ViewportId,
        title: String,
        default_size: [f32; 2],
        min_size: [f32; 2],
        saved_pos: Option<[f32; 2]>,
        saved_size: Option<[f32; 2]>,
        mut body: impl FnMut(&mut Self, &mut egui::Ui) -> T,
    ) -> (T, Option<([f32; 2], [f32; 2])>) {
        let mut captured_geo: Option<([f32; 2], [f32; 2])> = None;

        let init_cache_id = egui::Id::new(("floating_vp_init_geo", viewport_id));
        let (init_pos, init_size) = ctx.data_mut(|d| {
            *d.get_temp_mut_or_insert_with(init_cache_id, || {
                let sanitized_size = saved_size.map_or(default_size, |[w, h]| {
                    [w.clamp(min_size[0], 1600.0), h.clamp(min_size[1], 1000.0)]
                });
                let sanitized_pos =
                    saved_pos.map(|[x, y]| [x.clamp(-1920.0, 3840.0), y.clamp(0.0, 2000.0)]);
                (sanitized_pos, sanitized_size)
            })
        });

        let mut builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(init_size)
            .with_min_inner_size(min_size);
        if let Some([x, y]) = init_pos {
            builder = builder.with_position(egui::pos2(x, y));
        }

        let result = ctx.show_viewport_immediate(viewport_id, builder, |vp_ui, _class| {
            let out = body(self, vp_ui);
            captured_geo = vp_ui.ctx().input(|i| {
                let vp = i.viewport();
                let pos = vp
                    .outer_rect
                    .or(vp.inner_rect)
                    .map(|r| [r.min.x.clamp(-1920.0, 3840.0), r.min.y.clamp(0.0, 2000.0)]);
                let size = vp.inner_rect.map(|r| {
                    [
                        r.width().clamp(min_size[0], 1600.0),
                        r.height().clamp(min_size[1], 1000.0),
                    ]
                });
                match (pos, size) {
                    (Some(p), Some(s)) => {
                        let pos_changed = saved_pos.is_none_or(|sp| {
                            (sp[0] - p[0]).abs() > 2.0 || (sp[1] - p[1]).abs() > 2.0
                        });
                        let size_changed = saved_size.is_none_or(|ss| {
                            (ss[0] - s[0]).abs() > 2.0 || (ss[1] - s[1]).abs() > 2.0
                        });
                        if (pos_changed || size_changed) && !i.pointer.any_down() {
                            Some((p, s))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            });
            out
        });
        (result, captured_geo)
    }

    pub fn reset_panel_layout(&mut self) {
        // Jedno źródło prawdy: reset buduje dokładnie ten sam układ co pierwsze uruchomienie.
        let defaults = crate::core::station::AppConfig::default();
        self.views = crate::gui::state::views::ViewsState::from_config(&defaults);

        self.gui.windows.show_bandmap_window = false;
        self.satellites.show_window = false;
        self.world_map.show_window = false;
        self.gui.workspace.reset_layout_requested = true;
        // Natychmiast odtwórz dokowany układ z domyślnej konfiguracji paneli.
        self.rebuild_dock_state_from_panels();
        self.gui.workspace.last_saved_dock_layout = self.serialize_dock_layout();
    }

    pub fn layout_locked(&self) -> bool {
        self.config.workspace_locked
    }

    /// Włącza albo wyłącza blokadę układu pulpitu.
    pub fn set_layout_locked(&mut self, locked: bool) {
        if self.config.workspace_locked == locked {
            return;
        }
        self.config.workspace_locked = locked;
        let k = if locked {
            key::WORKSPACE_LOCK_ON
        } else {
            key::WORKSPACE_LOCK_OFF
        };
        let text = tr(k, self.gui.appearance.language);
        self.gui
            .chrome
            .push_status_toast(crate::gui::state::ToastSeverity::Info, text);
        self.save_station_config();
    }

    /// Przy zablokowanym układzie odpinanie i dokowanie tylko przypomina o blokadzie.
    fn refuse_when_locked(&mut self) -> bool {
        if self.layout_locked() {
            let text = tr(key::WORKSPACE_LOCKED_TOAST, self.gui.appearance.language);
            self.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Warning, text);
        }
        self.layout_locked()
    }

    pub fn popout_tile(&mut self, tile_id: &str) {
        if self.refuse_when_locked() {
            return;
        }
        let Some(tile) = Tile::from_id(tile_id) else {
            return;
        };
        self.views.panel_mut(tile).floating = true;
        match tile {
            Tile::Bandmap => self.gui.windows.show_bandmap_window = true,
            Tile::Satellites => self.satellites.show_window = true,
            Tile::WorldMap => self.world_map.show_window = true,
            _ => {}
        }
    }

    /// Zadokowuje odpięty kafelek z powrotem do pulpitu (odwrotność [`Self::popout_tile`]).
    pub fn dock_tile(&mut self, tile_id: &str) {
        if self.refuse_when_locked() {
            return;
        }
        if let Some(tile) = Tile::from_id(tile_id) {
            self.views.panel_mut(tile).floating = false;
        }
    }

    pub fn close_tile(&mut self, tile_id: &str) {
        let Some(tile) = Tile::from_id(tile_id) else {
            return;
        };
        self.views.panel_mut(tile).visible = false;
        match tile {
            Tile::Bandmap => self.gui.windows.show_bandmap_window = false,
            Tile::Satellites => self.satellites.show_window = false,
            Tile::WorldMap => self.world_map.show_window = false,
            Tile::Wsjtx => self.digital.wsjtx.draft = None,
            _ => {}
        }
    }

    /// Otwiera moduł tam, gdzie był ostatnio: zadokowany albo jako okno.
    pub fn open_tile(&mut self, tile: Tile) {
        self.views.panel_mut(tile).visible = true;
    }

    /// Otwiera albo zamyka moduł (menu, skróty klawiszowe).
    pub fn toggle_tile(&mut self, tile: Tile) {
        if self.views.panel(tile).visible {
            self.close_tile(tile.id());
        } else {
            self.open_tile(tile);
        }
    }

    pub fn tile_title(&self, tile_id: &str) -> String {
        let lang = self.gui.appearance.language;
        let Some(tile) = Tile::from_id(tile_id) else {
            return tile_id.to_string();
        };
        match tile {
            Tile::Vfo => icons::RADIO.label("TRANSCEIVER VFO"),
            Tile::Qso => icons::NEW_QSO.label(tr(key::TAB_NEW_QSO, lang)),
            Tile::Log => icons::LOGBOOK.label(tr(key::TAB_LOGBOOK, lang)),
            Tile::Cluster => icons::CLUSTER.label(tr(key::CLUSTER_TITLE, lang)),
            Tile::Bandmap => icons::BANDMAP.label(tr(key::BANDMAP_TITLE, lang)),
            Tile::Solar => icons::SOLAR.label(tr(key::SOLAR_TITLE, lang)),
            Tile::Satellites => icons::SATELLITE.label(tr(key::SAT_TITLE, lang)),
            Tile::WorldMap => icons::WORLD_MAP.label(tr(key::MAP_WORLD_TITLE, lang)),
            Tile::Waterfall => icons::SIGNAL_UP.label(tr(key::VIEW_PANEL_WATERFALL, lang)),
            Tile::Contest => icons::MEDAL.label(tr(key::CONTEST_WINDOW_TITLE, lang)),
            Tile::Wsjtx => icons::SIGNAL_DOWN.label(tr(key::WSJTX_WINDOW_TITLE, lang)),
            Tile::Js8Call => {
                let title = icons::SIGNAL_DOWN.label(tr(key::JS8_WINDOW_TITLE, lang));
                match self.digital.js8.inbox.unread() {
                    0 => title,
                    unread => format!("{title} ({unread})"),
                }
            }
            Tile::CwMacros => icons::CW_KEYER.label(tr(key::CW_MACROS_TITLE, lang)),
            Tile::Statistics => icons::STATS.label(tr(key::STATS_WINDOW_TITLE, lang)),
            Tile::Awards => icons::AWARDS.label(tr(key::AWARDS_MATRIX_TITLE, lang)),
            Tile::Ledger => icons::DOCUMENT.label(tr(key::LEDGER_TITLE, lang)),
            Tile::Assistant => icons::AI_ASSISTANT.label(tr(key::MENU_OPERATOR_ASSISTANT, lang)),
        }
    }

    /// Moduł odpięty jako okno wewnątrz okna głównego, z przyciskiem zadokowania.
    pub fn show_module_window(
        &mut self,
        ctx: &egui::Context,
        tile: Tile,
        window: egui::Window<'_>,
        body: fn(&mut Self, &mut egui::Ui),
    ) {
        let panel = self.views.panel(tile);
        if !panel.visible || !panel.floating {
            return;
        }
        let lang = self.gui.appearance.language;
        let locked = self.layout_locked();
        let mut open = true;
        let mut dock = false;
        window.open(&mut open).show(ctx, |ui| {
            let palette = ui.palette();
            if !locked {
                ui.horizontal(|ui| {
                    dock = crate::gui::theme::dock_button(
                        ui,
                        &palette,
                        tr(key::WINDOW_DOCK, lang),
                        tr(key::WINDOW_DOCK_TOOLTIP, lang),
                    )
                    .clicked();
                });
            }
            body(self, ui);
        });
        if dock {
            self.dock_tile(tile.id());
        }
        if !open {
            self.close_tile(tile.id());
        }
    }

    pub fn render_tile_header_custom(&mut self, tile_id: &str, ui: &mut egui::Ui) {
        use crate::gui::theme::ThemeExt;
        let palette = ui.palette();
        let lang = self.gui.appearance.language;
        match tile_id {
            "vfo" => {
                if self.cat.vfo_split {
                    ui.label(
                        egui::RichText::new("SPLIT ON")
                            .color(palette.danger)
                            .strong()
                            .size(11.0),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("SPLIT OFF")
                            .color(palette.text_subtle)
                            .size(11.0),
                    );
                }
            }
            "qso" => {
                if self.cat.connected {
                    if ui
                        .button(
                            egui::RichText::new("● CAT ONLINE")
                                .color(palette.success)
                                .size(11.0)
                                .strong(),
                        )
                        .clicked()
                    {
                        self.gui.windows.show_cat_settings_window = true;
                    }
                } else if ui
                    .button(
                        egui::RichText::new("○ CAT OFFLINE")
                            .color(palette.text_muted)
                            .size(11.0),
                    )
                    .clicked()
                {
                    self.gui.windows.show_cat_settings_window = true;
                }
            }
            "log" => {
                ui.label(
                    egui::RichText::new(format!("({} QSO)", self.journal_len()))
                        .size(11.0)
                        .color(palette.text_muted),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.log_view.search_query)
                        .id(egui::Id::new("log_filter_input"))
                        .hint_text(tr(key::QSO_SEARCH, lang))
                        // Elastycznie: min. 150 px, max. 200 px (miejsce na 🔄 i 🗗 po prawej).
                        .desired_width((ui.available_width() - 90.0).clamp(150.0, 200.0)),
                );
                if ui
                    .button("🔄")
                    .on_hover_text(tr(key::BTN_REFRESH, lang))
                    .clicked()
                {
                    self.reload_qsos();
                }
            }
            "cluster" => {
                use crate::gui::theme::{StatusKind, status_badge};
                if self.cluster.connected {
                    status_badge(ui, &palette, StatusKind::Ok, "ONLINE");
                } else if self.cluster.connecting {
                    status_badge(
                        ui,
                        &palette,
                        StatusKind::Busy,
                        tr(key::CLUSTER_STATUS_CONNECTING, lang),
                    );
                } else {
                    status_badge(ui, &palette, StatusKind::Idle, "OFFLINE");
                }
                if ui
                    .button(
                        egui::RichText::new("📢 Spot")
                            .strong()
                            .color(palette.accent),
                    )
                    .on_hover_text(tr(key::CLUSTER_SEND_SPOT_TOOLTIP, lang))
                    .clicked()
                {
                    let freq_khz = self.cat.rig_state.frequency_hz as f64 / 1000.0;
                    self.gui
                        .dialogs
                        .send_spot_dialog
                        .open_with(&self.entry.callsign, freq_khz);
                }
            }
            _ => {}
        }
    }

    pub fn render_tile_body(&mut self, tile_id: &str, ui: &mut egui::Ui) {
        match tile_id {
            "vfo" => crate::gui::vfo_panel::render_vfo_body(self, ui),
            "qso" => crate::gui::qso_entry::render_qso_entry_body(self, ui),
            "log" => crate::gui::logbook_table::render_logbook_body(self, ui),
            "cluster" => crate::gui::cluster_panel::render_cluster_body(self, ui),
            "bandmap" => crate::gui::bandmap::render_bandmap_content(self, ui),
            "solar" => crate::gui::solar_panel::render_solar_body(self, ui),
            "satellites" => crate::gui::satellites::render_satellites_content(self, ui),
            "world_map" => crate::gui::world_map::render_world_map_content(self, ui),
            "waterfall" => crate::gui::waterfall_panel::render_waterfall_body(self, ui),
            module => {
                let body: fn(&mut Self, &mut egui::Ui) = match Tile::from_id(module) {
                    Some(Tile::Contest) => crate::gui::contest::render_contest_body,
                    Some(Tile::Wsjtx) => crate::gui::wsjtx_window::render_wsjtx_body,
                    Some(Tile::Js8Call) => crate::gui::js8_panel::render_js8_body,
                    Some(Tile::CwMacros) => crate::gui::cw_macros::render_cw_macros_body,
                    Some(Tile::Statistics) => crate::gui::statistics::render_statistics_body,
                    Some(Tile::Awards) => crate::gui::awards_matrix::render_awards_matrix_body,
                    Some(Tile::Ledger) => crate::gui::station_ledger::render_station_ledger_body,
                    Some(Tile::Assistant) => {
                        crate::gui::operator_assistant::render_operator_assistant_body
                    }
                    _ => return,
                };
                egui::ScrollArea::both()
                    .id_salt(("module_tile", module))
                    .auto_shrink(false)
                    .show(ui, |ui| body(self, ui));
            }
        }
    }

    /// Śledzenie geometrii okna głównego (zapisywane przy wyjściu — obsługa multi-monitor)
    pub fn track_window_geometry(&mut self, ctx: &egui::Context) {
        let (win_pos, win_size, win_max) = ctx.input(|i| {
            let vp = i.viewport();
            let (pos, size) = window_geometry_from_rects(vp.outer_rect, vp.inner_rect);
            (pos, size, vp.maximized.unwrap_or(false))
        });
        if let Some(pos) = win_pos {
            self.config.main_window_pos = Some(pos);
        }
        if let Some(size) = win_size {
            self.config.main_window_size = Some(size);
        }
        self.config.main_window_maximized = win_max;
    }

    /// Główny obszar roboczy — swobodny pulpit stacji SPLogbook (MDI Desktop)
    pub fn render_central_workspace(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            let lang = self.gui.appearance.language;
            let palette = ui.palette();
            if self.config.compact_hud_mode {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.heading(
                        egui::RichText::new(tr(key::APP_COMPACT_HUD_HEADING, lang))
                            .size(22.0)
                            .color(palette.accent),
                    );
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(tr(key::APP_COMPACT_HUD_DESC1, lang)).size(14.0));
                    ui.label(
                        egui::RichText::new(tr(key::APP_COMPACT_HUD_DESC2, lang))
                            .color(palette.text_muted),
                    );
                    ui.add_space(16.0);
                    if ui
                        .button(
                            egui::RichText::new(tr(key::APP_COMPACT_HUD_RETURN, lang))
                                .size(14.0)
                                .strong(),
                        )
                        .clicked()
                    {
                        self.config.compact_hud_mode = false;
                        self.save_station_config();
                    }
                });
            } else {
                self.render_workspace_page_bar(ui);
                let total_visible = self.views.visible_count();

                if total_visible == 0 {
                    ui.vertical_centered(|ui| {
                        ui.add_space(80.0);
                        ui.heading(
                            egui::RichText::new(format!(
                                "📻 {}",
                                tr(key::APP_EMPTY_WORKSPACE_HEADING, lang)
                            ))
                            .size(26.0)
                            .color(palette.accent),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(tr(key::APP_EMPTY_TILES_TITLE, lang)).size(14.0),
                        );
                        ui.label(
                            egui::RichText::new(tr(key::APP_EMPTY_TILES_DESC, lang))
                                .color(palette.text_muted),
                        );
                        ui.add_space(16.0);
                        if ui
                            .button(
                                egui::RichText::new(tr(key::APP_EMPTY_TILES_RESTORE_BTN, lang))
                                    .size(15.0)
                                    .strong(),
                            )
                            .clicked()
                        {
                            self.reset_panel_layout();
                            self.save_station_config();
                        }
                    });
                } else {
                    // Uzgodnij `dock_state` z konfiguracją paneli (widoczność/odpięcie).
                    self.sync_dock_state();

                    // Tymczasowo wyjmij `dock_state`, aby uniknąć konfliktu pożyczek:
                    // `DockArea` potrzebuje `&mut dock_state`, a `TabViewer` (self)
                    // potrzebuje `&mut self`. Po renderze przywracamy stan.
                    let mut dock_state = std::mem::replace(
                        &mut self.gui.workspace.dock_state,
                        DockState::new(vec![]),
                    );
                    let locked = self.layout_locked();
                    DockArea::new(&mut dock_state)
                        .style(Style::from_egui(ui.style().as_ref()))
                        .show_add_buttons(false)
                        .show_add_popup(false)
                        .show_close_buttons(!locked)
                        .draggable_tabs(!locked)
                        .tab_context_menus(!locked)
                        .show_leaf_close_all_buttons(!locked)
                        .show_inside(ui, self);
                    self.gui.workspace.dock_state = dock_state;

                    // Zastosuj zmiany widoczności/odpięcia wykonane przyciskami nagłówka.
                    self.sync_dock_state();

                    // Persystuj układ dokowania tylko po puszczeniu przycisku myszy (lub przy pierwszym zapisie),
                    // aby uniknąć alokacji drzewa JSON w każdej klatce (60 FPS).
                    let pointer_released = ui.ctx().input(|i| i.pointer.any_released());
                    if pointer_released || self.gui.workspace.last_saved_dock_layout.is_none() {
                        let current = self.serialize_dock_layout();
                        if current != self.gui.workspace.last_saved_dock_layout {
                            self.gui.workspace.last_saved_dock_layout = current;
                            self.save_station_config();
                        }
                    }

                    // Dyskretny pasek pomocy i szybkiego resetowania układu na dole pulpitu
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::RIGHT), |ui| {
                        ui.add_space(6.0);
                        // `horizontal_wrapped`: długie komunikaty FR/IT i przycisk resetu RU
                        // zawijają się zamiast nachodzić na siebie.
                        ui.horizontal_wrapped(|ui| {
                            if self.layout_locked() {
                                if ui
                                    .button(
                                        egui::RichText::new(tr(key::WORKSPACE_LOCKED_BADGE, lang))
                                            .size(11.0),
                                    )
                                    .on_hover_text(tr(key::WORKSPACE_UNLOCK, lang))
                                    .clicked()
                                {
                                    self.set_layout_locked(false);
                                }
                                return;
                            }
                            if ui
                                .button(
                                    egui::RichText::new(tr(key::APP_RESTORE_LAYOUT_BTN, lang))
                                        .size(11.0),
                                )
                                .on_hover_text(tr(key::APP_RESTORE_LAYOUT_TOOLTIP, lang))
                                .clicked()
                            {
                                self.reset_panel_layout();
                                self.save_station_config();
                            }
                            ui.label(
                                egui::RichText::new(tr(key::APP_DOCK_HINT, lang))
                                    .size(11.0)
                                    .color(palette.text_subtle),
                            );
                        });
                    });
                }
            }
        });
    }

    /// Pływające okna modułów (pop-out windows) — renderowane tylko wtedy,
    /// gdy panel jest „odpięty” (floating).
    pub fn render_floating_module_windows(&mut self, ctx: &egui::Context) {
        if self.views.panel_qso.floating {
            render_qso_entry_window(self, ctx);
        }
        if self.views.panel_vfo.floating {
            render_vfo_window(self, ctx);
        }
        if self.views.panel_log.floating {
            render_logbook_window(self, ctx);
        }
        if self.views.panel_cluster.floating {
            render_cluster_window(self, ctx);
        }
        if self.views.panel_solar.floating {
            render_solar_window(self, ctx);
        }
        if self.views.panel_bandmap.floating {
            render_bandmap_window(self, ctx);
        }
        if self.views.panel_satellites.floating {
            render_satellites_window(self, ctx);
        }
        if self.views.panel_world_map.floating {
            render_world_map_window(self, ctx);
        }
        if self.views.panel_waterfall.floating {
            crate::gui::waterfall_panel::render_waterfall_window(self, ctx);
        }
    }

    /// Pozostałe okna modułów zaawansowanych
    pub fn render_advanced_module_windows(&mut self, ctx: &egui::Context) {
        render_contest_window(self, ctx);
        render_custom_contest_editor(self, ctx);
        render_cw_macros_window(self, ctx);
        crate::gui::wsjtx_window::render_wsjtx_window(self, ctx);
        crate::gui::js8_panel::render_js8_window(self, ctx);
        crate::gui::spot_alert_window::render_spot_alerts_window(self, ctx);
        crate::gui::calendar_view::render_calendar_window(self, ctx);
        crate::gui::data_sources_view::render_data_sources_window(self, ctx);
        crate::gui::antenna_compare_view::render_antenna_compare_window(self, ctx);
        render_station_ledger_window(self, ctx);
        render_welcome_wizard(self, ctx);
        render_cat_settings_window(self, ctx);
        render_online_sync_window(self, ctx);
        render_awards_matrix_window(self, ctx);
        render_edit_qso_dialog(self, ctx);
        crate::gui::history_window::render_history_window(self, ctx);
        crate::gui::fldigi_panel::render_questions(self, ctx);
        crate::gui::bulk_window::render_bulk_edit(self, ctx);
        crate::gui::history_window::render_conflict_window(self, ctx);
        crate::gui::history_window::render_large_question(self, ctx);
        self.render_adif_import(ctx);
        self.poll_return_focus();
        render_column_settings(self, ctx);
        crate::gui::reference_fields::render_entry_fields_window(self, ctx);
        render_statistics_window(self, ctx);
        crate::gui::cluster_panel::render_add_cluster_dialog(self, ctx);
        crate::gui::multi_op_window::render_multi_op_window(self, ctx);
        crate::gui::find_duplicates::render_find_duplicates_window(self, ctx);
        crate::gui::station_profiles::render_station_profiles_window(self, ctx);
        render_voice_keyer_window(self, ctx);
        crate::gui::workspace_profiles::render_workspace_profiles_window(self, ctx);
        crate::gui::profile_links_ui::render_profile_question(self, ctx);
        crate::gui::operator_assistant::render_operator_assistant(self, ctx);
        crate::gui::plugin_manager::render_plugin_manager(self, ctx);
        crate::gui::marketplace::render_marketplace(self, ctx);
    }

    /// Okna dialogowe i narzędzia pomocnicze
    pub fn render_dialogs(&mut self, ctx: &egui::Context) {
        self.render_page_rename_dialog(ctx);
        crate::gui::theme_customizer::render_theme_customizer(self, ctx);
        self.render_status_bar_settings(ctx);
        if self.gui.dialogs.journal_dialog.is_open {
            let mut switched_journal = None;
            let lang = self.gui.appearance.language;
            // H-12: okna dialogowe blokują bazę tylko na czas pojedynczej operacji, nie na
            // całe rysowanie (ani na czas systemowego okna wyboru pliku).
            self.gui
                .dialogs
                .journal_dialog
                .render(ctx, &self.services.db, lang, &mut |j| {
                    switched_journal = Some(j.clone());
                });
            if let Some(j) = switched_journal {
                self.switch_active_journal(j);
            }
        }

        if self.gui.dialogs.advanced_filter_dialog.is_open {
            let mut filter_results = None;
            let mut clear_filter = false;
            let journal_id = self.active_journal.id.clone();
            let notice = self.runtime.notice_sender();
            let lang = self.gui.appearance.language;
            self.gui.dialogs.advanced_filter_dialog.render(
                ctx,
                &self.services.db,
                &notice,
                Some(&journal_id),
                lang,
                &mut |res| filter_results = Some(res),
                &mut || clear_filter = true,
            );
            if let Some(filter) = filter_results {
                let result = self.apply_advanced_filter(filter);
                self.gui
                    .dialogs
                    .advanced_filter_dialog
                    .report_filter_result(&result, lang);
            }
            if clear_filter {
                self.clear_advanced_filter();
            }
        }

        crate::gui::cat_diagnostics::render_cat_diagnostics_window(self, ctx);

        // Zamknięty terminal z otwartym ostrzeżeniem D-02 też trafia do `render`, które zdejmuje
        // jego bramkę modalną (`10B.1g`, `F-MED-07`).
        let terminal = &self.gui.dialogs.cw_terminal_dialog;
        if terminal.is_open || terminal.standalone_confirm_open {
            let macros = self.cw.macros.clone();
            let actions = self.gui.dialogs.cw_terminal_dialog.render(
                ctx,
                &mut self.config.cw.keyer,
                &macros,
                self.gui.appearance.language,
            );
            self.apply_cw_terminal_actions(actions);
        }

        if self.gui.dialogs.qsl_designer_dialog.is_open {
            let my_call = self.config.station.callsign.clone();
            self.gui.dialogs.qsl_designer_dialog.render(
                ctx,
                &self.services.db,
                &my_call,
                self.gui.appearance.language,
                &self.active_journal.id,
            );
        }
        if self.wspr.show_window {
            crate::gui::wspr_panel::render_wspr_window(self, ctx);
        }

        // 1. Zdalne wybudzanie stacji Wake-on-LAN (WOL)
        if self
            .gui
            .dialogs
            .wol_dialog
            .show(ctx, self.gui.appearance.language)
        {
            self.save_station_config();
        }
        let clubs_action = self
            .gui
            .dialogs
            .clubs_editor
            .show(ctx, self.gui.appearance.language);
        self.handle_clubs_action(clubs_action);
        let vfo_hz = (self.cat.connected && self.cat.rig_state.frequency_hz > 0)
            .then_some(self.cat.rig_state.frequency_hz);
        let bandplan_action =
            self.gui
                .dialogs
                .bandplan_editor
                .show(ctx, self.gui.appearance.language, vfo_hz);
        self.handle_bandplan_action(bandplan_action);

        // 2. Położenie Księżyca i Słońca (EME / Kalkulator astronomiczny)
        let my_grid = self.config.station.gridsquare.clone();
        if let Some(cmd) = self.gui.dialogs.astronomy_dialog.show(
            ctx,
            &my_grid,
            &mut self.cat.rotor_state,
            self.gui.appearance.language,
        ) {
            self.rotate_antenna_to_el(cmd.azimuth_deg, cmd.elevation_deg);
        }

        // 3. Moduł SOTA / POTA — pełny dziennik czytany jednorazowo w tle po kliknięciu eksportu.
        if self.gui.dialogs.sota_dialog.is_open
            && let Some(req) = self
                .gui
                .dialogs
                .sota_dialog
                .show(ctx, self.gui.appearance.language)
        {
            self.perform_sota_export(req);
        }

        // 3b. Konfigurowalny eksport CSV
        if self.gui.dialogs.csv_export_dialog.is_open
            && let Some(req) = self
                .gui
                .dialogs
                .csv_export_dialog
                .render(ctx, self.gui.appearance.language)
        {
            self.perform_csv_export(&req);
        }

        // 4. Przeglądarka wysp IOTA
        {
            let awards = self
                .services
                .awards_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(iota) =
                self.gui
                    .dialogs
                    .iota_dialog
                    .show(ctx, &awards, self.gui.appearance.language)
            {
                self.entry.iota = iota;
            }

            // 5. Przeglądarka stanów USA (WAS)
            if let Some(state) =
                self.gui
                    .dialogs
                    .states_dialog
                    .show(ctx, &awards, self.gui.appearance.language)
            {
                self.entry.state = state;
            }
        }

        // 6. Baza menedżerów QSL
        if let Some(qslm) = self
            .gui
            .dialogs
            .qsl_manager_dialog
            .show(ctx, self.gui.appearance.language)
        {
            self.entry.qsl_manager = qslm;
        }

        // 7. Przeglądarka fotografii i kart QSL korespondenta
        self.show_photo_viewer(ctx);

        // 8. Menedżer prefiksów DXCC
        self.gui.dialogs.prefix_manager_dialog.show(
            ctx,
            &self.services.prefix_matcher,
            self.gui.appearance.language,
        );

        // 9. Formularz wysyłania własnego spotu do DX Cluster
        if let Some(sub) = self.gui.dialogs.send_spot_dialog.show(
            ctx,
            &self.config.station.callsign,
            self.gui.appearance.language,
        ) {
            let sent_ok = if let Some(ref tx) = self.cluster.cmd_tx {
                let telnet_cmd = crate::cluster::telnet::telnet_line(&format!(
                    "DX {:.1} {} {}",
                    sub.freq_khz,
                    sub.dx_call.trim().to_uppercase(),
                    sub.comment.trim()
                ));
                tx.send(telnet_cmd).is_ok()
            } else {
                false
            };

            if sent_ok {
                let band_str =
                    crate::core::bandplan::get_band_by_freq((sub.freq_khz * 1000.0) as u64)
                        .map_or_else(|| "HF".to_string(), |b| b.name.to_string());
                let is_ft8 = sub.comment.to_uppercase().contains("FT8");
                let spot = crate::cluster::telnet::DxSpot {
                    frequency_khz: sub.freq_khz,
                    dx_call: sub.dx_call.clone(),
                    spotter: self.config.station.callsign.clone(),
                    comment: sub.comment.clone(),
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
                let _ = self.ingest_spot(spot);
                let toast_msg = Msg::new(key::CLUSTER_SPOT_SENT)
                    .arg("call", &sub.dx_call)
                    .arg("freq", format!("{:.1}", sub.freq_khz))
                    .text(self.gui.appearance.language);
                self.gui
                    .chrome
                    .push_status_toast(crate::gui::state::ToastSeverity::Success, toast_msg);
            } else {
                let err_msg = tr(key::CLUSTER_SPOT_SEND_FAILED, self.gui.appearance.language);
                self.gui
                    .chrome
                    .push_status_toast(crate::gui::state::ToastSeverity::Error, err_msg);
            }
        }
    }
}

/// Geometria okna do zapisu w konfiguracji: pozycja z `outer_rect` (lewy górny róg okna
/// z dekoracjami, tak jak `with_position`), rozmiar z `inner_rect` (obszar roboczy, tak jak
/// `with_inner_size`). Dzięki temu niezmaksymalizowane okno nie rośnie o wysokość paska
/// tytułu przy każdym restarcie. Gdy brak `inner_rect`, rozmiaru nie zapisujemy.
#[must_use]
pub fn window_geometry_from_rects(
    outer: Option<egui::Rect>,
    inner: Option<egui::Rect>,
) -> (Option<[f32; 2]>, Option<[f32; 2]>) {
    let pos = outer.or(inner).map(|r| [r.min.x, r.min.y]);
    let size = inner.map(|r| [r.width(), r.height()]);
    (pos, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_geometry_saves_inner_size_without_decoration_growth() {
        let outer = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(1400.0, 931.0));
        let inner = egui::Rect::from_min_size(egui::pos2(100.0, 81.0), egui::vec2(1400.0, 900.0));

        let (pos, size) = window_geometry_from_rects(Some(outer), Some(inner));
        // Pozycja = zewnętrzny lewy górny róg; rozmiar = wewnętrzny (bez dekoracji).
        assert_eq!(pos, Some([100.0, 50.0]));
        assert_eq!(size, Some([1400.0, 900.0]));

        // Odtworzenie (`with_inner_size(size)`) i ponowny zapis dają identyczny rozmiar.
        let restored_inner = egui::Rect::from_min_size(inner.min, egui::vec2(1400.0, 900.0));
        let (_, size_again) = window_geometry_from_rects(Some(outer), Some(restored_inner));
        assert_eq!(size_again, size, "rozmiar nie rośnie o wysokość dekoracji");
    }

    #[test]
    fn window_geometry_without_inner_rect_keeps_previous_size() {
        let outer = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 600.0));
        let (pos, size) = window_geometry_from_rects(Some(outer), None);
        assert_eq!(pos, Some([10.0, 20.0]));
        assert_eq!(size, None);
    }
}
