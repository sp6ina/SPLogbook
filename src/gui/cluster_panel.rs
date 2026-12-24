// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cluster::skimmer_node::{NodeSoftware, SkimmerCommandStyle};
use crate::cluster::spot_info::SpotCategory;
use crate::cluster::telnet::{CLUSTER_PRESETS, DxSpot};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::spot_need::{NeedRules, SpotConfirmation};
use crate::core::station::ClusterSpotSettings;
use crate::gui::app::SpLogApp;
use crate::gui::contest_spot_view::status_lines;
use crate::gui::spot_status::legend;
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::spot_filter::{ContestFilter, StatusFilter};
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Wyodrębnia referencję POTA (np. SP-0123) oraz SOTA (np. SP/BZ-001) z komentarza spotu
pub fn extract_pota_sota(comment: &str) -> (Option<String>, Option<String>) {
    let mut pota = None;
    let mut sota = None;
    let upper = comment.to_uppercase();

    for word in upper.split_whitespace() {
        let clean = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '/');
        // POTA: [1-2 litery]-[3-5 cyfr] (z pominięciem prefiksów modeli transceiverów np. IC-7300, FT-891)
        if let Some(dash_pos) = clean.find('-') {
            let prefix = &clean[..dash_pos];
            let suffix = &clean[dash_pos + 1..];
            if !prefix.is_empty()
                && prefix.len() <= 2
                && prefix.chars().all(|c| c.is_ascii_alphabetic())
                && !matches!(prefix, "IC" | "FT" | "TS" | "KX" | "TM")
                && suffix.len() >= 3
                && suffix.len() <= 5
                && suffix.chars().all(|c| c.is_ascii_digit())
            {
                pota = Some(clean.to_string());
            }
        }
        // SOTA: [1-3 znaki]/[2 znaki]-[3-4 cyfry]
        if clean.contains('/') && clean.contains('-') {
            let parts: Vec<&str> = clean.split('/').collect();
            if parts.len() == 2
                && let Some(dash) = parts[1].find('-')
            {
                let reg = &parts[1][..dash];
                let num = &parts[1][dash + 1..];
                if reg.len() == 2 && num.len() >= 3 && num.chars().all(|c| c.is_ascii_digit()) {
                    sota = Some(clean.to_string());
                }
            }
        }
    }
    (pota, sota)
}

/// Referencje POTA i SOTA spotu (F-08): tag z API POTA/SOTA ma pierwszeństwo, a drugi
/// program (podwójna aktywacja) i spoty z Telnetu biorą referencję z komentarza.
pub fn spot_award_refs(spot: &DxSpot) -> (Option<String>, Option<String>) {
    use crate::cluster::award_spots::AwardProgram;
    let (pota, sota) = extract_pota_sota(&spot.comment);
    match &spot.award {
        Some(award) if award.program == AwardProgram::Pota => (Some(award.reference.clone()), sota),
        Some(award) if award.program == AwardProgram::Sota => (pota, Some(award.reference.clone())),
        _ => (pota, sota),
    }
}

pub fn render_cluster_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_cluster.visible {
        return;
    }

    let lang = app.gui.appearance.language;

    // Obsługa okna w trybie Multi-Viewport (niezależne okno OS dla wielu monitorów)
    if app.views.panel_cluster.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("cluster_viewport"),
            format!("📡 {} - SPLogbook", tr(key::CLUSTER_TITLE, lang)),
            [720.0, 520.0],
            [420.0, 280.0],
            app.views.panel_cluster.saved_pos,
            app.views.panel_cluster.saved_size,
            |app, ui| {
                egui::Panel::top("cluster_vp_bar").show(ui, |ui| {
                    let palette = ui.palette();
                    ui.horizontal(|ui| {
                        if crate::gui::theme::dock_button(
                            ui,
                            &palette,
                            tr(key::WINDOW_DOCK, lang),
                            tr(key::WINDOW_DOCK_TOOLTIP, lang),
                        )
                        .clicked()
                        {
                            dock_back = true;
                        }
                        ui.separator();
                        if ui
                            .button(
                                egui::RichText::new("📢 Spot DX")
                                    .strong()
                                    .color(palette.accent),
                            )
                            .clicked()
                        {
                            let freq_khz = app.cat.rig_state.frequency_hz as f64 / 1000.0;
                            app.gui
                                .dialogs
                                .send_spot_dialog
                                .open_with(&app.entry.callsign, freq_khz);
                        }
                        if app.cluster.connected {
                            ui.label(
                                egui::RichText::new(tr(key::CLUSTER_STATUS_ONLINE, lang))
                                    .color(palette.success)
                                    .size(11.0)
                                    .strong(),
                            );
                        } else if app.cluster.connecting {
                            ui.label(
                                egui::RichText::new(tr(key::CLUSTER_STATUS_CONNECTING, lang))
                                    .color(palette.warning)
                                    .size(11.0)
                                    .strong(),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new(tr(key::CLUSTER_STATUS_OFFLINE, lang))
                                    .color(palette.text_muted)
                                    .size(11.0),
                            );
                        }
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_cluster_body(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_cluster.saved_pos != Some(pos)
                || app.views.panel_cluster.saved_size != Some(size))
        {
            app.views.panel_cluster.saved_pos = Some(pos);
            app.views.panel_cluster.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("cluster");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_cluster.visible = false;
            app.views.panel_cluster.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut open = app.views.panel_cluster.visible;
    let screen = ctx.content_rect();
    let right_w = 360.0_f32.min((screen.width() - 500.0).max(200.0));
    let mid_w = (screen.width() - 488.0 - right_w - 20.0).max(380.0);
    let mid_h = (screen.height() * 0.56).max(340.0);
    let cluster_y = screen.min.y + 8.0 + mid_h + 10.0;
    let cluster_h = (screen.height() - (cluster_y - screen.min.y) - 10.0).max(220.0);

    let default_pos = [screen.min.x + 488.0, cluster_y];
    let default_size = [mid_w, cluster_h];

    // Minimalistyczny pasek górny okna
    let mut win = egui::Window::new(
        egui::RichText::new(format!("   📡 {}", tr(key::CLUSTER_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .open(&mut open)
    .min_size([400.0, 200.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_cluster.saved_pos {
        let sz = app.views.panel_cluster.saved_size.unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }

    let win_res = win.show(ctx, |ui| {
        let palette = ui.palette();
        ui.horizontal(|ui| {
            if ui
                .button(
                    egui::RichText::new("📢 Spot DX")
                        .strong()
                        .color(palette.accent),
                )
                .clicked()
            {
                let freq_khz = app.cat.rig_state.frequency_hz as f64 / 1000.0;
                app.gui
                    .dialogs
                    .send_spot_dialog
                    .open_with(&app.entry.callsign, freq_khz);
            }
            if app.cluster.connected {
                ui.label(
                    egui::RichText::new(tr(key::CLUSTER_STATUS_ONLINE, lang))
                        .color(palette.success)
                        .size(11.0)
                        .strong(),
                );
            } else if app.cluster.connecting {
                ui.label(
                    egui::RichText::new(tr(key::CLUSTER_STATUS_CONNECTING, lang))
                        .color(palette.warning)
                        .size(11.0)
                        .strong(),
                );
            } else {
                ui.label(
                    egui::RichText::new(tr(key::CLUSTER_STATUS_OFFLINE, lang))
                        .color(palette.text_muted)
                        .size(11.0),
                );
            }
        });
        ui.separator();
        render_cluster_body(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "cluster_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_cluster.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_cluster.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            app.views.panel_cluster.saved_pos = Some(new_pos);
            app.views.panel_cluster.saved_size = Some(new_size);
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !open {
        app.views.panel_cluster.visible = false;
        app.save_station_config();
    }
}

/// Kolumny tabeli spotów klastra; ostatnia (LoTW) jest rysowana tylko z listą użytkowników.
const SPOT_COLUMNS: usize = 8;

/// Komórki zwirtualizowanej tabeli spotów (`10B.1b`, pkt 14): siatka zna tylko widoczne wiersze,
/// więc pierwszy narysowany wiersz rezerwuje największe dotychczasowe szerokości — kolumny nie
/// skaczą przy przewijaniu.
pub(crate) struct SpotCells<const N: usize> {
    id: egui::Id,
    widths: [f32; N],
    reserve: bool,
}

impl<const N: usize> SpotCells<N> {
    /// Szerokości zapamiętane pod `id` w poprzedniej klatce.
    pub(crate) fn load(ui: &egui::Ui, id: egui::Id) -> Self {
        Self {
            id,
            widths: ui.data(|d| d.get_temp::<[f32; N]>(id)).unwrap_or([0.0; N]),
            reserve: true,
        }
    }

    pub(crate) fn store(self, ui: &egui::Ui) {
        ui.data_mut(|d| d.insert_temp(self.id, self.widths));
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        column: usize,
        add: impl FnOnce(&mut egui::Ui) -> egui::Response,
    ) -> egui::Response {
        let width = &mut self.widths[column];
        let response = if self.reserve {
            ui.scope(|ui| {
                ui.set_min_width(*width);
                add(ui)
            })
            .inner
        } else {
            add(ui)
        };
        *width = width.max(response.rect.width());
        response
    }

    pub(crate) fn end_row(&mut self, ui: &mut egui::Ui) {
        self.reserve = false;
        ui.end_row();
    }
}

/// Wiersze dymka z danymi skimmerów RBN; nieznane pola są pomijane.
fn rbn_tooltip_lines(
    rbn: &crate::cluster::rbn::RbnInfo,
    distance_unit: &str,
    lang: crate::core::i18n::Language,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(snr) = rbn.snr_db {
        lines.push(
            Msg::new(key::CLUSTER_RBN_TIP_SNR)
                .arg("snr", snr)
                .arg("skimmer", &rbn.skimmer)
                .text(lang),
        );
    }
    if let Some((speed, unit)) = rbn.speed {
        lines.push(
            Msg::new(key::CLUSTER_RBN_TIP_SPEED)
                .arg("speed", format!("{speed} {}", unit.label()))
                .text(lang),
        );
    }
    lines.push(
        Msg::new(key::CLUSTER_RBN_TIP_SKIMMERS)
            .arg("count", rbn.skimmers)
            .text(lang),
    );
    if let Some(km) = rbn.distance_km {
        lines.push(
            Msg::new(key::CLUSTER_RBN_TIP_DISTANCE)
                .arg("skimmer", &rbn.skimmer)
                .arg(
                    "distance",
                    crate::core::geo::distance_text(f64::from(km), distance_unit),
                )
                .text(lang),
        );
    }
    lines
}

pub fn render_cluster_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let palette = ui.palette();
    let lang = app.gui.appearance.language;
    // 1. Sekcja połączenia: Presety, Serwery użytkownika, Adres, Port i Znak logowania
    ui.horizontal(|ui| {
        ui.label(tr(key::CLUSTER_SERVER_LABEL, lang));
        let mut selected_preset_name = tr(key::CLUSTER_SELECT_SERVER, lang).to_string();
        let mut is_custom = false;
        let mut custom_idx = None;

        for (name, host, port) in CLUSTER_PRESETS {
            if app.config.cluster_host == *host && app.config.cluster_port == *port {
                selected_preset_name = name.to_string();
                break;
            }
        }
        for (i, cluster) in app.config.custom_clusters.iter().enumerate() {
            if app.config.cluster_host == cluster.host && app.config.cluster_port == cluster.port {
                selected_preset_name = format!("⭐ {}", cluster.name);
                is_custom = true;
                custom_idx = Some(i);
                break;
            }
        }

        let mut open_add_dialog = false;

        egui::ComboBox::from_id_salt("cluster_preset_combo")
            .selected_text(&selected_preset_name)
            .width(170.0)
            .show_ui(ui, |ui| {
                ui.label(
                    egui::RichText::new(tr(key::CLUSTER_STD_SERVERS, lang))
                        .size(10.0)
                        .color(palette.text_muted),
                );
                for (name, host, port) in CLUSTER_PRESETS {
                    let is_sel =
                        app.config.cluster_host == *host && app.config.cluster_port == *port;
                    if ui.selectable_label(is_sel, *name).clicked() {
                        app.config.cluster_host = host.to_string();
                        app.config.cluster_port = *port;
                        app.save_station_config();
                    }
                }

                let mut sel_custom = None;
                if !app.config.custom_clusters.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(tr(key::CLUSTER_USER_SERVERS, lang))
                            .size(10.0)
                            .color(palette.warning),
                    );
                    for cluster in &app.config.custom_clusters {
                        let is_sel = app.config.cluster_host == cluster.host
                            && app.config.cluster_port == cluster.port;
                        if ui
                            .selectable_label(is_sel, format!("⭐ {}", cluster.name))
                            .clicked()
                        {
                            sel_custom = Some((cluster.host.clone(), cluster.port));
                        }
                    }
                }

                if let Some((h, p)) = sel_custom {
                    app.config.cluster_host = h;
                    app.config.cluster_port = p;
                    app.save_station_config();
                }

                ui.separator();
                if ui
                    .selectable_label(false, tr(key::CLUSTER_ADD_NEW_SERVER, lang))
                    .clicked()
                {
                    open_add_dialog = true;
                }
            });

        if open_add_dialog {
            app.cluster.show_add_cluster_dialog = true;
        }

        if ui
            .button("➕")
            .on_hover_text(tr(key::CLUSTER_ADD_SERVER_TOOLTIP, lang))
            .clicked()
        {
            app.cluster.show_add_cluster_dialog = true;
        }

        if is_custom
            && let Some(idx) = custom_idx
            && ui
                .button("🗑")
                .on_hover_text(tr(key::CLUSTER_DELETE_SERVER_TOOLTIP, lang))
                .clicked()
        {
            app.config.custom_clusters.remove(idx);
            app.save_station_config();
        }

        if app.cluster.connected {
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(tr(key::CLUSTER_DISCONNECT, lang))
                            .color(palette.selection_text),
                    )
                    .fill(palette.danger),
                )
                .clicked()
            {
                app.disconnect_dx_cluster();
            }
        } else {
            let conn_text = if app.cluster.connecting {
                tr(key::TOOLBAR_CLUSTER_CONNECTING, lang)
            } else {
                tr(key::CLUSTER_CONNECT, lang)
            };
            if ui
                .add(
                    egui::Button::new(egui::RichText::new(conn_text).color(palette.selection_text))
                        .fill(palette.success),
                )
                .clicked()
            {
                app.connect_dx_cluster();
            }
        }
    });

    // Wiersz parametrów: Host, Port, Login
    ui.horizontal(|ui| {
        ui.label("Host:");
        let h_resp = ui.add(
            egui::TextEdit::singleline(&mut app.config.cluster_host)
                .id(egui::Id::new("settings_text_edit"))
                .desired_width(120.0),
        );
        ui.label("Port:");
        let p_resp = ui.add(egui::DragValue::new(&mut app.config.cluster_port).range(1..=65535));
        ui.label(format!("{}:", tr(key::QSO_CALLSIGN, lang)));
        let c_resp = ui.add(
            egui::TextEdit::singleline(&mut app.config.cluster_callsign)
                .hint_text(&app.config.station.callsign)
                .desired_width(70.0),
        );

        if h_resp.changed() || p_resp.changed() || c_resp.changed() {
            app.save_station_config();
        }
    });

    // Pasek statusu klastra
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(&app.cluster.status_text)
                .size(10.0)
                .color(palette.text_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .checkbox(
                    &mut app.config.cluster_auto_connect,
                    tr(key::CLUSTER_AUTO_CONNECT_STARTUP, lang),
                )
                .on_hover_text(tr(key::CLUSTER_AUTO_CONNECT_TOOLTIP, lang))
                .changed()
            {
                app.save_station_config();
            }
        });
    });

    ui.separator();

    // Pasek narzędziowy: Przełącznik bocznego panelu filtrów, Alerty, Czyszczenie
    ui.horizontal(|ui| {
        let filter_btn_text = if app.cluster.show_filter_sidebar {
            tr(key::CLUSTER_HIDE_FILTERS, lang)
        } else {
            tr(key::CLUSTER_SHOW_FILTERS, lang)
        };
        if ui
            .selectable_label(app.cluster.show_filter_sidebar, filter_btn_text)
            .clicked()
        {
            app.cluster.show_filter_sidebar = !app.cluster.show_filter_sidebar;
            app.save_station_config();
        }

        // Alerty spotów
        ui.separator();
        if ui
            .button(if app.config.notifications.spot_alerts {
                format!("🔔 {}", tr(key::CLUSTER_ALERT_ON, lang))
            } else {
                format!("🔕 {}", tr(key::CLUSTER_ALERT_OFF, lang))
            })
            .on_hover_text(tr(key::CLUSTER_ALERT_TOOLTIP, lang))
            .clicked()
        {
            app.config.notifications.spot_alerts = !app.config.notifications.spot_alerts;
            app.save_station_config();
        }
        crate::gui::spot_alert_window::render_open_button(app, ui);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(format!("🗑 {}", tr(key::CLUSTER_CLEAR_SPOTS, lang)))
                .on_hover_text(tr(key::CLUSTER_CLEAR_SPOTS_TOOLTIP, lang))
                .clicked()
            {
                app.cluster.spots.clear();
                app.clear_sdr_spots();
            }
        });
    });

    ui.separator();

    let current_band = app.entry.band.clone();
    let search_q = app.cluster.search_query.trim().to_uppercase();
    let filter_band_sel = app.cluster.filter_band_selection.clone();
    let filter_mode_sel = app.cluster.filter_mode_selection.clone();
    let filter_source_sel = app.cluster.filter_source.clone();
    let filter_pota_only = app.cluster.filter_pota_sota_only;
    let cfg_filter_current_band = app.config.cluster_filter_current_band;
    let cfg_hide_ft8 = app.config.cluster_hide_ft8;
    let cfg_hide_skimmers = app.config.cluster_hide_skimmers;
    // Filtr statusu wymaga oceny całej listy, więc jest liczona tylko wtedy, gdy coś ukrywa.
    let status_filter = app.active_status_filter();
    if !status_filter.is_all() {
        app.refresh_spot_statuses();
    }
    let mut hidden_by_status = 0usize;
    let mut hidden_by_lotw = 0usize;

    // Pojedynczy przebieg: tanie filtry najpierw, parsowanie POTA/SOTA tylko raz na spot.
    // `10B.1b` (pkt 14): pozycje w `cluster.spots` zamiast klonów 500 spotów w każdej klatce.
    let mut filtered_spots: Vec<(usize, Option<String>, Option<String>)> =
        Vec::with_capacity(app.cluster.spots.len());
    for (position, spot) in app.cluster.spots.iter().enumerate() {
        if !spot_passes_config_filters(
            spot,
            &current_band,
            cfg_filter_current_band,
            cfg_hide_ft8,
            cfg_hide_skimmers,
        ) {
            continue;
        }
        if filter_band_sel == "VFO" {
            if spot.band != current_band {
                continue;
            }
        } else if filter_band_sel != "ALL" && spot.band != filter_band_sel {
            continue;
        }

        let category = crate::cluster::spot_info::category_of(spot, app.config.active_bandplan());
        let mode_skip = match filter_mode_sel.as_str() {
            "CW" => category != Some(SpotCategory::Cw),
            "SSB" => category != Some(SpotCategory::Phone),
            "DIGI" => category != Some(SpotCategory::Digital),
            _ => false,
        };
        if mode_skip {
            continue;
        }

        let source_skip = match filter_source_sel.as_str() {
            "HUMAN" => spot.is_skimmer,
            "RBN" => !spot.is_skimmer,
            _ => false,
        };
        if source_skip {
            continue;
        }

        let (pota, sota) = spot_award_refs(spot);

        if filter_pota_only && pota.is_none() && sota.is_none() {
            continue;
        }

        if !search_q.is_empty() {
            let match_call = spot.dx_call.to_uppercase().contains(&search_q);
            let match_comment = spot.comment.to_uppercase().contains(&search_q);
            let match_spotter = spot.spotter.to_uppercase().contains(&search_q);
            if !match_call && !match_comment && !match_spotter {
                continue;
            }
        }

        // Na końcu: licznik podaje tylko spoty, które przeszły pozostałe filtry.
        if !status_filter.is_all()
            && let Some(rating) = app.cluster.statuses.list.get(position)
            && !status_filter.shows(rating.mark())
        {
            hidden_by_status += 1;
            continue;
        }
        if app.hides_without_lotw(&spot.dx_call) {
            hidden_by_lotw += 1;
            continue;
        }

        filtered_spots.push((position, pota, sota));
    }

    let total_spots = app.cluster.spots.len();
    let shown_spots = filtered_spots.len();
    let mut tune_target: Option<DxSpot> = None;
    let mut save_settings = false;
    let mut save_filter = false;
    let shows_lotw = app.cluster.alerts.lotw.users().is_some();

    // Nad tabelą, żeby ukryte spoty było widać także przy zamkniętym panelu filtrów.
    if hidden_by_status > 0 {
        ui.label(
            egui::RichText::new(
                Msg::new(key::CLUSTER_FILTER_STATUS_HIDDEN)
                    .arg("count", hidden_by_status)
                    .text(lang),
            )
            .size(11.0)
            .color(palette.warning),
        );
    }

    crate::gui::spot_alert_window::lotw_hidden_label(ui, hidden_by_lotw, lang);

    // `10B.1i`: filtry i tabela w wierszu o pełnej pozostałej wysokości panelu. `ui.horizontal`
    // zaczyna od wysokości jednego wiersza, więc `ScrollArea` dostawała minimalne 64 px
    // (ok. 2,5 wiersza spotów), niezależnie od rozmiaru panelu czy okna.
    let body_size = ui.available_size();
    ui.allocate_ui_with_layout(
        body_size,
        egui::Layout::left_to_right(egui::Align::Min),
        |ui| {
            // Boczny panel filtrów. `10B.1i`: przewijany w granicach wysokości panelu, żeby
            // wysoki panel filtrów nie powiększał okna klastra ani nie ucinał tabeli.
            if app.cluster.show_filter_sidebar {
                let sidebar_height = ui.available_height();
                egui::ScrollArea::vertical()
                    .id_salt("cluster_filter_sidebar")
                    .auto_shrink([true, true])
                    .max_height(sidebar_height)
                    .show(ui, |ui| {
                        ui.group(|ui| {
                            ui.set_width(170.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(tr(key::CLUSTER_FILTER_TITLE, lang))
                                        .strong()
                                        .color(palette.accent),
                                );
                                ui.add_space(2.0);

                                ui.label(
                                    egui::RichText::new(tr(key::CLUSTER_FILTER_SEARCH, lang))
                                        .size(10.0)
                                        .color(palette.text_muted),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.cluster.search_query)
                                        .id(egui::Id::new("filter_text_edit"))
                                        .hint_text("SP, W1, POTA")
                                        .desired_width(155.0),
                                );

                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(format!("{}:", tr(key::QSO_BAND, lang)))
                                        .size(10.0)
                                        .color(palette.text_muted),
                                );
                                egui::ComboBox::from_id_salt("sidebar_band_combo")
                                    .selected_text(&app.cluster.filter_band_selection)
                                    .width(155.0)
                                    .show_ui(ui, |ui| {
                                        for band in &[
                                            "ALL", "VFO", "160m", "80m", "40m", "30m", "20m",
                                            "17m", "15m", "12m", "10m", "6m", "2m", "70cm",
                                        ] {
                                            ui.selectable_value(
                                                &mut app.cluster.filter_band_selection,
                                                band.to_string(),
                                                *band,
                                            );
                                        }
                                    });

                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(format!("{}:", tr(key::QSO_MODE, lang)))
                                        .size(10.0)
                                        .color(palette.text_muted),
                                );
                                egui::ComboBox::from_id_salt("sidebar_mode_combo")
                                    .selected_text(&app.cluster.filter_mode_selection)
                                    .width(155.0)
                                    .show_ui(ui, |ui| {
                                        for mode in &["ALL", "CW", "SSB", "DIGI"] {
                                            ui.selectable_value(
                                                &mut app.cluster.filter_mode_selection,
                                                mode.to_string(),
                                                *mode,
                                            );
                                        }
                                    });

                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(tr(key::CLUSTER_FILTER_SOURCE, lang))
                                        .size(10.0)
                                        .color(palette.text_muted),
                                );
                                egui::ComboBox::from_id_salt("sidebar_source_combo")
                                    .selected_text(&app.cluster.filter_source)
                                    .width(155.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut app.cluster.filter_source,
                                            "ALL".to_string(),
                                            tr(key::CLUSTER_FILTER_SOURCE_ALL, lang),
                                        );
                                        ui.selectable_value(
                                            &mut app.cluster.filter_source,
                                            "HUMAN".to_string(),
                                            tr(key::CLUSTER_FILTER_SOURCE_HUMAN, lang),
                                        );
                                        ui.selectable_value(
                                            &mut app.cluster.filter_source,
                                            "RBN".to_string(),
                                            tr(key::CLUSTER_FILTER_SOURCE_SKIMMER, lang),
                                        );
                                    });

                                ui.add_space(4.0);
                                if app.shows_contest_statuses() {
                                    render_contest_filter(
                                        ui,
                                        &mut app.cluster.filter_contest,
                                        lang,
                                    );
                                } else {
                                    render_status_filter(ui, &mut app.cluster.filter_status, lang);
                                }

                                ui.add_space(6.0);
                                ui.separator();
                                ui.checkbox(
                                    &mut app.cluster.filter_pota_sota_only,
                                    tr(key::CLUSTER_FILTER_POTA_SOTA_ONLY, lang),
                                );
                                save_filter |=
                                    crate::gui::spot_alert_window::render_lotw_filter(app, ui);

                                ui.add_space(8.0);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}\n{}/{}",
                                        tr(key::CLUSTER_FILTER_SHOWN_LABEL, lang),
                                        shown_spots,
                                        total_spots
                                    ))
                                    .size(10.0)
                                    .color(palette.text_muted),
                                );

                                if ui.button(tr(key::CLUSTER_FILTER_CLEAR_BTN, lang)).clicked() {
                                    app.cluster.search_query.clear();
                                    app.cluster.filter_band_selection = "ALL".to_string();
                                    app.cluster.filter_mode_selection = "ALL".to_string();
                                    app.cluster.filter_source = "ALL".to_string();
                                    // Filtr, którego teraz nie widać, zostaje bez zmian.
                                    if app.shows_contest_statuses() {
                                        app.cluster.filter_contest =
                                            ContestFilter::All.id().to_string();
                                    } else {
                                        app.cluster.filter_status = StatusFilter::All.to_text();
                                    }
                                    app.cluster.filter_pota_sota_only = false;
                                    app.config.cluster_spots.lotw_only = false;
                                    save_filter = true;
                                }

                                ui.add_space(6.0);
                                egui::CollapsingHeader::new(tr(key::CLUSTER_SPOT_SETTINGS, lang))
                                    .id_salt("cluster_spot_settings")
                                    .show(ui, |ui| {
                                        let in_contest = app.contest_spots().is_some();
                                        save_settings |= render_spot_settings(
                                            ui,
                                            in_contest,
                                            &mut app.config.cluster_spots,
                                            app.cluster.award_last_error.as_ref(),
                                            &app.gui.shortcuts.registry,
                                            lang,
                                        );
                                    });
                            });
                        });
                    });
                ui.separator();
            }

            // Tabela spotów klastra. `10B.1b` (pkt 14): wirtualizacja `ScrollArea::show_rows` —
            // rysowane (i oceniane odznaką `cluster_spot_badge`) są wyłącznie widoczne wiersze, a
            // nie 500 wierszy × 7 kolumn po każdym zapisie QSO. Wiersz 0 to nagłówek (przewija się
            // z listą, jak dotąd).
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let row_height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, row_height, filtered_spots.len() + 1, |ui, rows| {
                        let widths_id = egui::Id::new("cluster_spots_widths");
                        let mut cells = SpotCells::<SPOT_COLUMNS>::load(ui, widths_id);
                        // Układ od góry: `ui.horizontal` środkowałby widoczne wiersze w pionie.
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            egui::Grid::new("cluster_spots_grid")
                                .striped(true)
                                .start_row(rows.start)
                                .spacing([8.0, 4.0])
                                .min_row_height(row_height)
                                .show(ui, |ui| {
                                    if rows.start == 0 {
                                        for (column, title) in [
                                            key::CLUSTER_DX,
                                            key::CLUSTER_FREQ,
                                            key::QSO_BAND,
                                            key::CLUSTER_COL_PROGRAM_REF,
                                            key::CLUSTER_SPOTTER,
                                            key::CLUSTER_COMMENT,
                                            key::CLUSTER_TIME,
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        {
                                            cells.show(ui, column, |ui| {
                                                ui.label(
                                                    egui::RichText::new(tr(title, lang)).strong(),
                                                )
                                            });
                                        }
                                        if shows_lotw {
                                            let title = tr(key::ALERTS_LOTW_COLUMN, lang);
                                            let title = egui::RichText::new(title).strong();
                                            cells.show(ui, SPOT_COLUMNS - 1, |ui| ui.label(title));
                                        }
                                        cells.end_row(ui);
                                    }
                                    for row in rows.start.max(1)..rows.end {
                                        let Some((position, pota_ref, sota_ref)) =
                                            filtered_spots.get(row - 1)
                                        else {
                                            continue;
                                        };
                                        let Some(spot) = app.cluster.spots.get(*position).cloned()
                                        else {
                                            continue;
                                        };
                                        let rating = app.spot_rating(&spot);
                                        let mark = rating.mark();
                                        let palette = ui.palette();
                                        // Dane skimmerów RBN w dymku każdej komórki wiersza
                                        // (składane dopiero przy najechaniu).
                                        let rbn_lines = |ui: &mut egui::Ui| {
                                            if let Some(rbn) = &spot.rbn {
                                                let unit = &app.config.distance_unit;
                                                for line in rbn_tooltip_lines(rbn, unit, lang) {
                                                    ui.label(line);
                                                }
                                            }
                                        };
                                        let with_rbn = |response: egui::Response| {
                                            if spot.rbn.is_some() {
                                                response.on_hover_ui(rbn_lines)
                                            } else {
                                                response
                                            }
                                        };
                                        let call = egui::RichText::new(format!(
                                            "{}{}",
                                            spot.dx_call,
                                            mark.suffix()
                                        ))
                                        .strong()
                                        .color(mark.color(&palette));
                                        let call = cells.show(ui, 0, |ui| ui.button(call));
                                        let call = crate::gui::a11y::named_with(call, || {
                                            format!("{}, {}", spot.dx_call, mark.name(lang))
                                        });
                                        if call
                                            .on_hover_ui(|ui| {
                                                ui.label(tr(key::CLUSTER_TUNE_TOOLTIP, lang));
                                                for line in status_lines(app, &spot, rating) {
                                                    ui.label(line);
                                                }
                                                rbn_lines(ui);
                                            })
                                            .clicked()
                                        {
                                            tune_target = Some(spot.clone());
                                        }

                                        with_rbn(cells.show(ui, 1, |ui| {
                                            ui.label(format!("{:.1} kHz", spot.frequency_khz))
                                        }));
                                        with_rbn(cells.show(ui, 2, |ui| {
                                            ui.label(
                                                egui::RichText::new(&spot.band)
                                                    .color(palette.warning),
                                            )
                                        }));

                                        // Kolumna referencji POTA / SOTA
                                        let reference = match (pota_ref, sota_ref) {
                                            (Some(p), _) => egui::RichText::new(format!("🌲 {p}"))
                                                .color(palette.success)
                                                .strong()
                                                .size(11.0),
                                            (None, Some(s)) => {
                                                egui::RichText::new(format!("⛰️ {s}"))
                                                    .color(palette.warning)
                                                    .strong()
                                                    .size(11.0)
                                            }
                                            (None, None) => egui::RichText::new("-"),
                                        };
                                        with_rbn(cells.show(ui, 3, |ui| ui.label(reference)));

                                        with_rbn(cells.show(ui, 4, |ui| {
                                            ui.label(
                                                egui::RichText::new(&spot.spotter)
                                                    .color(palette.text_muted),
                                            )
                                        }));
                                        with_rbn(cells.show(ui, 5, |ui| {
                                            ui.label(egui::RichText::new(&spot.comment).size(11.0))
                                        }));

                                        // Czas spotu + wiek (minuty/godziny od odebrania)
                                        let age_secs = (jiff::Timestamp::now().as_second()
                                            - spot.received_at)
                                            .max(0);
                                        let age_text = if age_secs < 60 {
                                            format!("{age_secs}s")
                                        } else if age_secs < 3600 {
                                            format!("{}m", age_secs / 60)
                                        } else {
                                            format!("{}h", age_secs / 3600)
                                        };
                                        with_rbn(cells.show(ui, 6, |ui| {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} ({})",
                                                    spot.time_utc, age_text
                                                ))
                                                .size(10.0)
                                                .color(palette.text_muted),
                                            )
                                        }));
                                        if shows_lotw {
                                            let text = app.lotw_upload_text(&spot.dx_call);
                                            let text = egui::RichText::new(text)
                                                .size(10.0)
                                                .color(palette.text_muted);
                                            cells.show(ui, SPOT_COLUMNS - 1, |ui| ui.label(text));
                                        }
                                        cells.end_row(ui);
                                    }
                                });
                        });
                        cells.store(ui);
                    });
            });
        },
    );

    if save_filter && !save_settings {
        app.save_station_config();
    }
    if save_settings {
        app.apply_cluster_spot_settings(jiff::Timestamp::now().as_second());
        app.save_station_config();
    }
    if let Some(spot) = tune_target {
        app.tune_to_cluster_spot(&spot);
    }
}

pub fn render_add_cluster_dialog(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.cluster.show_add_cluster_dialog {
        return;
    }

    let lang = app.gui.appearance.language;
    let mut is_open = app.cluster.show_add_cluster_dialog;
    let mut close_requested = false;
    egui::Window::new(
        egui::RichText::new(tr(key::CLUSTER_ADD_DIALOG_TITLE, lang))
            .size(12.0)
            .strong(),
    )
    .open(&mut is_open)
    .default_size([340.0, 160.0])
    .resizable(false)
    .show(ctx, |ui| {
        let palette = ui.palette();
        ui.vertical(|ui| {
            ui.label(tr(key::CLUSTER_ADD_DIALOG_DESC, lang));
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label(tr(key::CLUSTER_ADD_NAME, lang));
                ui.add(
                    egui::TextEdit::singleline(&mut app.cluster.new_cluster_name)
                        .hint_text(crate::core::i18n::example("SP7PKI DX Spider", lang)),
                );
            });
            ui.horizontal(|ui| {
                ui.label(tr(key::CLUSTER_ADD_HOST, lang));
                ui.add(
                    egui::TextEdit::singleline(&mut app.cluster.new_cluster_host)
                        .hint_text(crate::core::i18n::example("dxc.sp7pki.pl", lang)),
                );
            });
            ui.horizontal(|ui| {
                ui.label(tr(key::CLUSTER_ADD_PORT, lang));
                ui.add(egui::DragValue::new(&mut app.cluster.new_cluster_port).range(1..=65535));
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .button(
                        egui::RichText::new(tr(key::CLUSTER_ADD_AND_CONNECT, lang))
                            .strong()
                            .color(palette.success),
                    )
                    .clicked()
                    && add_cluster_from_dialog(app)
                {
                    app.connect_dx_cluster();
                    close_requested = true;
                }

                if ui.button(tr(key::BTN_ADD, lang)).clicked() && add_cluster_from_dialog(app) {
                    close_requested = true;
                }

                if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    close_requested = true;
                }
            });
        });
    });

    // H-09: zamknięcie przyciskiem zmienia wynik, który jest zapisywany na końcu (wcześniej
    // `show_add_cluster_dialog = is_open` przywracało otwarte okno i ponowne „Dodaj” dublowało
    // serwer).
    app.cluster.show_add_cluster_dialog = is_open && !close_requested;
}

/// Dodaje serwer z formularza do własnej listy i ustawia go jako bieżący; `false`, gdy brak
/// adresu hosta.
fn add_cluster_from_dialog(app: &mut SpLogApp) -> bool {
    let host = app.cluster.new_cluster_host.trim().to_string();
    if host.is_empty() {
        return false;
    }
    let name = if app.cluster.new_cluster_name.trim().is_empty() {
        app.cluster.new_cluster_host.clone()
    } else {
        app.cluster.new_cluster_name.clone()
    };
    let port = app.cluster.new_cluster_port;
    app.config
        .custom_clusters
        .push(crate::core::station::CustomClusterServer {
            name,
            host: host.clone(),
            port,
        });
    app.config.cluster_host = host;
    app.config.cluster_port = port;
    app.save_station_config();
    true
}

/// Wybór statusów pokazywanych na liście i panoramie; własny zestaw ma przełącznik każdego
/// statusu.
fn render_status_filter(ui: &mut egui::Ui, saved: &mut String, lang: Language) {
    let current = StatusFilter::parse(saved);
    let mut chosen = current;
    let label = ui.label(
        egui::RichText::new(tr(key::CLUSTER_FILTER_STATUS, lang))
            .size(10.0)
            .color(ui.palette().text_muted),
    );
    let combo = egui::ComboBox::from_id_salt("sidebar_status_combo")
        .selected_text(current.name(lang))
        .width(155.0)
        .show_ui(ui, |ui| {
            for option in [
                StatusFilter::All,
                StatusFilter::Needed,
                StatusFilter::NeededOrUnconfirmed,
                StatusFilter::HideWorked,
                current.to_custom(),
            ] {
                ui.selectable_value(&mut chosen, option, option.name(lang));
            }
        });
    crate::gui::a11y::link_label(&combo.response, &label);
    if let StatusFilter::Custom(set) = &mut chosen {
        for kind in SpotBadgeKind::ALL {
            let mut shown = set.contains(kind);
            if ui.checkbox(&mut shown, kind.label(lang)).changed() {
                set.set(kind, shown);
            }
        }
    }
    if chosen != current {
        *saved = chosen.to_text();
    }
}

/// Wybór filtra statusu w trwających zawodach (`saved` — [`ContestFilter::id`]). Filtr do
/// dyplomów czeka w tym czasie bez zmian.
fn render_contest_filter(ui: &mut egui::Ui, saved: &mut String, lang: Language) {
    let label = ui.label(
        egui::RichText::new(tr(key::CLUSTER_FILTER_STATUS, lang))
            .size(10.0)
            .color(ui.palette().text_muted),
    );
    let current = ContestFilter::parse(saved);
    let combo = egui::ComboBox::from_id_salt("sidebar_contest_status_combo")
        .selected_text(current.name(lang))
        .width(155.0)
        .show_ui(ui, |ui| {
            for option in ContestFilter::ALL {
                let chosen = option == current;
                if ui.selectable_label(chosen, option.name(lang)).clicked() {
                    *saved = option.id().to_string();
                }
            }
        });
    crate::gui::a11y::link_label(&combo.response, &label);
}

/// Zasady oceny spotów: potwierdzenie, pokazywane statusy i liczone pasma. Zwraca `true`, gdy
/// coś się zmieniło.
fn render_need_rules(ui: &mut egui::Ui, rules: &mut NeedRules, lang: Language) -> bool {
    let mut changed = false;
    let hint = |ui: &mut egui::Ui, text: Key| {
        ui.label(
            egui::RichText::new(tr(text, lang))
                .size(10.0)
                .color(ui.palette().text_muted),
        );
    };
    ui.label(egui::RichText::new(tr(key::CLUSTER_NEED_HEADING, lang)).strong());
    let confirmation_name = |confirmation: SpotConfirmation| {
        tr(
            match confirmation {
                SpotConfirmation::CardOrLotw => key::CLUSTER_NEED_CARD_OR_LOTW,
                SpotConfirmation::Lotw => key::CLUSTER_NEED_LOTW,
                SpotConfirmation::Card => key::CLUSTER_NEED_CARD,
                SpotConfirmation::Any => key::CLUSTER_NEED_ANY,
            },
            lang,
        )
    };
    let label = ui.label(tr(key::CLUSTER_NEED_CONFIRMATION, lang));
    let combo = egui::ComboBox::from_id_salt("cluster_need_confirmation")
        .selected_text(confirmation_name(rules.confirmation))
        .width(155.0)
        .show_ui(ui, |ui| {
            for option in SpotConfirmation::ALL {
                changed |= ui
                    .selectable_value(&mut rules.confirmation, option, confirmation_name(option))
                    .changed();
            }
        });
    crate::gui::a11y::link_label(&combo.response, &label);

    ui.label(tr(key::CLUSTER_NEED_MARKS, lang));
    for (kind, shown) in [
        (SpotBadgeKind::NewBand, &mut rules.show_new_band),
        (SpotBadgeKind::NewMode, &mut rules.show_new_mode),
        (SpotBadgeKind::NewSlot, &mut rules.show_new_slot),
        (SpotBadgeKind::Unconfirmed, &mut rules.show_unconfirmed),
        (SpotBadgeKind::Worked, &mut rules.show_worked),
    ] {
        changed |= ui.checkbox(shown, kind.label(lang)).changed();
    }
    hint(ui, key::CLUSTER_NEED_MARKS_HINT);

    ui.label(tr(key::CLUSTER_NEED_BANDS, lang));
    ui.horizontal_wrapped(|ui| {
        for band in crate::core::bandplan::AMATEUR_BANDS {
            let mut counted = rules.counts_band(band.name);
            if ui.checkbox(&mut counted, band.name).changed() {
                rules.set_band(band.name, counted);
                changed = true;
            }
        }
    });
    hint(ui, key::CLUSTER_NEED_BANDS_HINT);
    changed
}

/// Ustawienia spotów; zwraca `true`, gdy coś się zmieniło. `in_contest` — spoty pokazują teraz
/// statusy zawodów.
pub(crate) fn render_spot_settings(
    ui: &mut egui::Ui,
    in_contest: bool,
    settings: &mut ClusterSpotSettings,
    award_error: Option<&(crate::cluster::award_spots::AwardProgram, String)>,
    shortcuts: &crate::gui::shortcuts::ShortcutRegistry,
    lang: crate::core::i18n::Language,
) -> bool {
    let mut changed = false;
    ui.label(tr(key::CLUSTER_MAX_AGE, lang));
    changed |= ui
        .add(
            egui::DragValue::new(&mut settings.max_age_minutes)
                .range(ClusterSpotSettings::AGE_RANGE),
        )
        .changed();
    ui.label(tr(key::CLUSTER_MAX_SPOTS, lang));
    changed |= ui
        .add(egui::DragValue::new(&mut settings.max_spots).range(ClusterSpotSettings::COUNT_RANGE))
        .changed();
    changed |= ui
        .checkbox(
            &mut settings.tune_sets_mode,
            tr(key::CLUSTER_TUNE_SETS_MODE, lang),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut settings.tune_sets_split,
            tr(key::CLUSTER_TUNE_SETS_SPLIT, lang),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut settings.show_on_sdr,
            tr(key::CLUSTER_SHOW_ON_SDR, lang),
        )
        .on_hover_text(tr(key::CLUSTER_SHOW_ON_SDR_HINT, lang))
        .changed();
    changed |= ui
        .checkbox(
            &mut settings.rotor_follows_spot,
            tr(key::CLUSTER_ROTOR_FOLLOWS, lang),
        )
        .on_hover_text(tr(key::CLUSTER_ROTOR_FOLLOWS_HINT, lang))
        .changed();
    legend(ui, in_contest, lang, 10.0);
    changed |= ui
        .checkbox(
            &mut settings.contest_status,
            tr(key::CONTEST_SPOTS_SHOW_STATUS, lang),
        )
        .on_hover_text(tr(key::CONTEST_SPOTS_SHOW_STATUS_HINT, lang))
        .changed();
    changed |= ui
        .checkbox(
            &mut settings.contest_jump_all,
            tr(key::CONTEST_SPOTS_JUMP_ALL, lang),
        )
        .on_hover_ui(|ui| {
            use crate::gui::shortcuts::AppAction::{NextNeededSpot, PreviousNeededSpot};
            let text = Msg::new(key::CONTEST_SPOTS_JUMP_ALL_HINT)
                .arg("next", shortcuts.key_text(NextNeededSpot, lang))
                .arg("previous", shortcuts.key_text(PreviousNeededSpot, lang));
            ui.label(text.text(lang));
        })
        .changed();
    ui.separator();
    changed |= render_need_rules(ui, &mut settings.need, lang);
    ui.separator();
    changed |= ui
        .checkbox(
            &mut settings.wsjtx_cq_spots,
            tr(key::CLUSTER_WSJTX_CQ_SPOTS, lang),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut settings.rbn_skimmer_spots,
            tr(key::CLUSTER_RBN_SKIMMER_SPOTS, lang),
        )
        .on_hover_text(tr(key::CLUSTER_RBN_SKIMMER_SPOTS_HINT, lang))
        .changed();
    let software_label = ui.label(tr(key::CLUSTER_RBN_NODE_SOFTWARE, lang));
    let software_name = |style: SkimmerCommandStyle| {
        style.software().map_or_else(
            || tr(key::CLUSTER_RBN_NODE_SOFTWARE_AUTO, lang),
            NodeSoftware::label,
        )
    };
    let software_combo = egui::ComboBox::from_id_salt("cluster_rbn_node_software")
        .selected_text(software_name(settings.rbn_node_software))
        .width(155.0)
        .show_ui(ui, |ui| {
            for style in SkimmerCommandStyle::ALL {
                changed |= ui
                    .selectable_value(&mut settings.rbn_node_software, style, software_name(style))
                    .changed();
            }
        });
    crate::gui::a11y::link_label(&software_combo.response, &software_label);
    ui.separator();
    ui.label(egui::RichText::new(tr(key::CLUSTER_AWARD_SPOTS_HEADING, lang)).strong());
    changed |= ui
        .checkbox(&mut settings.pota_spots, tr(key::CLUSTER_AWARD_POTA, lang))
        .changed();
    ui.add_enabled(
        false,
        egui::Checkbox::new(&mut settings.sota_spots, tr(key::CLUSTER_AWARD_SOTA, lang)),
    )
    .on_disabled_hover_text(tr(key::CLUSTER_AWARD_SOTA_RETIRED, lang));
    ui.colored_label(
        ui.palette().warning,
        tr(key::CLUSTER_AWARD_SOTA_RETIRED, lang),
    );
    ui.label(tr(key::CLUSTER_AWARD_INTERVAL, lang));
    changed |= ui
        .add(
            egui::DragValue::new(&mut settings.award_poll_secs)
                .range(ClusterSpotSettings::AWARD_POLL_RANGE),
        )
        .changed();
    ui.label(
        egui::RichText::new(
            Msg::new(key::CLUSTER_AWARD_HINT)
                .arg("min", crate::cluster::award_spots::MIN_POLL_INTERVAL_SECS)
                .arg("timeout", crate::cluster::award_spots::REQUEST_TIMEOUT_SECS)
                .text(lang),
        )
        .size(10.0)
        .color(ui.palette().text_muted),
    );
    if let Some((program, error)) = award_error {
        ui.colored_label(
            ui.palette().warning,
            Msg::new(key::CLUSTER_AWARD_FAILED)
                .arg("service", program.label())
                .arg("err", error)
                .text(lang),
        );
    }
    changed
}

pub(crate) fn spot_passes_config_filters(
    spot: &DxSpot,
    current_band: &str,
    filter_current_band: bool,
    hide_ft8: bool,
    hide_skimmers: bool,
) -> bool {
    if filter_current_band && !current_band.is_empty() && spot.band != current_band {
        return false;
    }
    if hide_ft8 && spot.is_ft8 {
        return false;
    }
    if hide_skimmers && spot.is_skimmer {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged_spot(
        comment: &str,
        award: Option<(crate::cluster::award_spots::AwardProgram, &str)>,
    ) -> DxSpot {
        DxSpot {
            spotter: "N0TST".to_string(),
            frequency_khz: 14_062.0,
            dx_call: "K0TST".to_string(),
            comment: comment.to_string(),
            time_utc: "1421".to_string(),
            band: "20m".to_string(),
            is_ft8: false,
            is_skimmer: false,
            received_at: 0,
            coords: None,
            origin: crate::cluster::aggregator::SpotOrigin::default(),
            award: award.map(
                |(program, reference)| crate::cluster::award_spots::SpotAward {
                    program,
                    reference: reference.to_string(),
                },
            ),
            rbn: None,
        }
    }

    #[test]
    fn award_tag_wins_over_the_comment_and_dual_activations_keep_both() {
        use crate::cluster::award_spots::AwardProgram;
        // Tag z API POTA ma pierwszeństwo przed komentarzem.
        let spot = tagged_spot("POTA US-9999 typo", Some((AwardProgram::Pota, "US-0001")));
        assert_eq!(spot_award_refs(&spot), (Some("US-0001".to_string()), None));
        // Podwójna aktywacja: SOTA z tagu, POTA z komentarza.
        let dual = tagged_spot("also POTA K-1234", Some((AwardProgram::Sota, "W7O/CN-001")));
        assert_eq!(
            spot_award_refs(&dual),
            (Some("K-1234".to_string()), Some("W7O/CN-001".to_string()))
        );
        // Spot z Telnetu: wyłącznie komentarz.
        let plain = tagged_spot("CQ POTA SP-0123", None);
        assert_eq!(spot_award_refs(&plain), (Some("SP-0123".to_string()), None));
        assert_eq!(spot_award_refs(&tagged_spot("599 tu", None)), (None, None));
    }

    #[test]
    fn test_extract_pota_sota() {
        let (pota, sota) = extract_pota_sota("CQ POTA SP-0123 from park");
        assert_eq!(pota, Some("SP-0123".to_string()));
        assert_eq!(sota, None);

        let (pota, sota) = extract_pota_sota("QRV SOTA SP/BZ-001 atop peak");
        assert_eq!(pota, None);
        assert_eq!(sota, Some("SP/BZ-001".to_string()));

        let (pota, sota) = extract_pota_sota("Dual act: POTA K-1234 & SOTA W6/NC-421 good sig");
        assert_eq!(pota, Some("K-1234".to_string()));
        assert_eq!(sota, Some("W6/NC-421".to_string()));

        let (pota, sota) = extract_pota_sota("Just regular 599 tu 73");
        assert_eq!(pota, None);
        assert_eq!(sota, None);

        // Rig model names must not be misidentified as POTA references
        let (pota, sota) = extract_pota_sota("RIG IC-7300 FT-891 TS-590 100W");
        assert_eq!(pota, None);
        assert_eq!(sota, None);
    }

    #[test]
    fn config_cluster_filters_apply_band_ft8_and_skimmer_flags() {
        let mut spot = tagged_spot("CQ DX", None);
        spot.band = "40m".to_string();
        spot.is_ft8 = false;
        spot.is_skimmer = false;

        assert!(spot_passes_config_filters(
            &spot, "20m", false, false, false
        ));
        assert!(!spot_passes_config_filters(
            &spot, "20m", true, false, false
        ));
        assert!(spot_passes_config_filters(&spot, "40m", true, false, false));

        spot.is_ft8 = true;
        assert!(!spot_passes_config_filters(
            &spot, "40m", false, true, false
        ));
        spot.is_ft8 = false;

        spot.is_skimmer = true;
        assert!(!spot_passes_config_filters(
            &spot, "40m", false, false, true
        ));
    }
}
