// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cat::rig::VfoButton;
use crate::core::i18n::{Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::{ColorExt, ThemeExt};
use eframe::egui;

pub fn render_vfo_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_vfo.visible {
        return;
    }

    if app.views.panel_vfo.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("vfo_viewport"),
            format!(
                "📻 {} - SPLogbook",
                tr(key::VIEW_PANEL_VFO, app.gui.appearance.language)
            ),
            [520.0, 320.0],
            [400.0, 240.0],
            app.views.panel_vfo.saved_pos,
            app.views.panel_vfo.saved_size,
            |app, ui| {
                egui::Panel::top("vfo_vp_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let lang = app.gui.appearance.language;
                        let palette = ui.palette();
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
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_vfo_body(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_vfo.saved_pos != Some(pos)
                || app.views.panel_vfo.saved_size != Some(size))
        {
            app.views.panel_vfo.saved_pos = Some(pos);
            app.views.panel_vfo.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("vfo");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_vfo.visible = false;
            app.views.panel_vfo.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut open = app.views.panel_vfo.visible;
    let screen = ctx.content_rect();
    let default_pos = [screen.min.x + 8.0, screen.min.y + 8.0];
    let default_size = [510.0, 310.0];

    let mut win = egui::Window::new(
        egui::RichText::new(format!(
            "   📻 {}",
            tr(key::VIEW_PANEL_VFO, app.gui.appearance.language)
        ))
        .size(12.0)
        .strong(),
    )
    .open(&mut open)
    .min_size([400.0, 240.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_vfo.saved_pos {
        let sz = app.views.panel_vfo.saved_size.unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }

    let win_res = win.show(ctx, |ui| {
        render_vfo_body(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "vfo_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_vfo.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_vfo.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            if app.views.panel_vfo.saved_pos != Some(new_pos)
                || app.views.panel_vfo.saved_size != Some(new_size)
            {
                app.views.panel_vfo.saved_pos = Some(new_pos);
                app.views.panel_vfo.saved_size = Some(new_size);
            }
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !open {
        app.views.panel_vfo.visible = false;
        app.save_station_config();
    }
}

fn render_tuning_digit(
    ui: &mut egui::Ui,
    digit: u64,
    weight_hz: i64,
    dim: bool,
    unit_label: &str,
    app: &mut SpLogApp,
) {
    let palette = ui.palette();
    let lang = app.gui.appearance.language;
    let text = format!("{digit}");
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(17.0, 36.0), egui::Sense::click());
    let hovered = resp.hovered();

    let color = if hovered {
        palette.warning
    } else if dim {
        palette.text_subtle
    } else {
        palette.accent
    };

    if hovered {
        let underline_y = rect.bottom() - 1.0;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left(), underline_y),
                egui::pos2(rect.right(), underline_y),
            ],
            egui::Stroke::new(2.5_f32, palette.warning),
        );
        ui.painter()
            .rect_filled(rect, 2.0, palette.warning.alpha(35));
    }

    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        &text,
        egui::FontId::monospace(28.0),
        color,
    );

    let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
    resp.clone().on_hover_text(
        Msg::new(key::VFO_TUNING_STEP_TOOLTIP)
            .arg("unit_label", unit_label)
            .text(lang),
    );

    let wheel_id = ui.id().with(("vfo_digit", weight_hz));
    let steps = crate::gui::wheel::steps(ui, wheel_id, &resp);
    if steps != 0 {
        app.step_vfo(steps.saturating_mul(weight_hz));
    } else if hovered && resp.clicked() {
        app.step_vfo(weight_hz);
    } else if hovered && resp.secondary_clicked() {
        app.step_vfo(-weight_hz);
    }
}

fn render_tuning_dot(ui: &mut egui::Ui) {
    let palette = ui.palette();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, 36.0), egui::Sense::hover());
    let dot_pos = egui::pos2(rect.center().x, rect.bottom() - 8.0);
    ui.painter().circle_filled(dot_pos, 2.2, palette.accent);
}

fn active_rig_badge(
    config: &crate::core::station::AppConfig,
    lang: crate::core::i18n::Language,
) -> String {
    if let Some(ref station) = config.cat_station {
        let preferred_id = station
            .active_rx
            .as_ref()
            .or(station.active_tx.as_ref())
            .map(|t| &t.rig_id);
        let rig = preferred_id
            .and_then(|id| station.rigs.iter().find(|r| &r.id == id))
            .or_else(|| station.rigs.iter().find(|r| r.enabled))
            .or_else(|| station.rigs.first());
        if let Some(rig) = rig {
            use crate::cat::config::RigBackendConfig;
            let model_label = match &rig.backend {
                RigBackendConfig::Icom(c) => {
                    if c.model.trim().is_empty() {
                        "Icom CI-V".to_string()
                    } else {
                        format!("Icom {}", c.model.trim())
                    }
                }
                RigBackendConfig::Yaesu(c) => {
                    if c.model.trim().is_empty() {
                        "Yaesu CAT".to_string()
                    } else {
                        format!("Yaesu {}", c.model.trim())
                    }
                }
                RigBackendConfig::Kenwood(c) => {
                    if c.model.trim().is_empty() {
                        "Kenwood CAT".to_string()
                    } else {
                        format!("Kenwood {}", c.model.trim())
                    }
                }
                RigBackendConfig::Elecraft(c) => {
                    if c.model.trim().is_empty() {
                        "Elecraft CAT".to_string()
                    } else {
                        format!("Elecraft {}", c.model.trim())
                    }
                }
                RigBackendConfig::FlexRadio(c) => c
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map_or_else(
                        || "FlexRadio SmartSDR".to_string(),
                        |m| format!("FlexRadio {m}"),
                    ),
                RigBackendConfig::Flrig(_) => "FLRig".to_string(),
                RigBackendConfig::Tci(_) => "TCI".to_string(),
                RigBackendConfig::Hamlib(c) => {
                    if let Some(model) = crate::gui::cat_settings::hamlib_model_name(&c.rig_model) {
                        model
                    } else if !config.cat_rig_model.trim().is_empty() {
                        config.cat_rig_model.trim().to_string()
                    } else if !c.rig_model.trim().is_empty() {
                        format!("Hamlib ({})", c.rig_model.trim())
                    } else {
                        "Hamlib".to_string()
                    }
                }
            };
            return model_label;
        }
    }
    if config.cat_rig_model.trim().is_empty() {
        tr(key::VFO_MANUAL_TRANSCEIVER, lang).to_string()
    } else {
        config.cat_rig_model.clone()
    }
}

/// Częstotliwość (Hz) z pola w kHz: liczba skończona od 1 kHz do 300 GHz, kropka lub przecinek.
fn parse_vfo_khz(text: &str) -> Option<u64> {
    let khz = text.trim().replace(',', ".").parse::<f64>().ok()?;
    (khz.is_finite() && (1.0..=300_000_000.0).contains(&khz))
        .then_some((khz * 1000.0).round() as u64)
}

/// Miejsce na przycisk „⚙” w prawym górnym rogu panelu.
const SETTINGS_BUTTON_WIDTH: f32 = 32.0;

/// Wartość z radia albo „—”, gdy radio jej nie podało.
pub(crate) fn or_dash(value: &str) -> &str {
    if value.is_empty() { "—" } else { value }
}

/// Emisja nazwana tak, jak podaje ją radio (`CW-U`, `DATA-U`); do QSO idzie emisja z ADIF.
fn radio_mode_label(app: &SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mode = &app.cat.rig_state.mode;
    let description = if mode.is_empty() {
        tr(key::VFO_RADIO_MODE_UNKNOWN, lang).to_string()
    } else {
        Msg::new(key::VFO_RADIO_MODE).arg("mode", mode).text(lang)
    };
    let label = ui.label(egui::RichText::new(or_dash(mode)).strong());
    a11y::named(label, &description).on_hover_text(description);
}

pub fn render_vfo_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let palette = ui.palette();
    let lang = app.gui.appearance.language;
    let frequency_hz = app.cat.rig_state.frequency_hz;

    // Nagłówek konsoli radiowej: Model rzeczywiście aktywnego radia + PTT + Ustawienia.
    // Wiersz zawija się, a „⚙” ma własne miejsce, więc nie zasłania „TX OFF”.
    let header = egui::vec2(
        ui.available_width() - SETTINGS_BUTTON_WIDTH,
        ui.spacing().interact_size.y,
    );
    let wrapped = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
    let row = ui.allocate_ui_with_layout(header, wrapped, |ui| {
        let rig_badge = active_rig_badge(&app.config, lang);

        if app.cat.connected {
            ui.label(
                egui::RichText::new(format!("📻 {rig_badge}"))
                    .color(palette.accent)
                    .strong()
                    .size(12.0),
            );
            ui.label(
                egui::RichText::new("● ONLINE")
                    .color(palette.success)
                    .size(10.0),
            );
        } else {
            ui.label(
                egui::RichText::new(format!("📻 {rig_badge}"))
                    .color(palette.text_muted)
                    .size(12.0),
            );
            ui.label(
                egui::RichText::new("○ OFFLINE")
                    .color(palette.danger)
                    .size(10.0),
            );
        }

        ui.separator();

        let hub_snap = app.cat.runtime.snapshot();
        let ptt_rig_id = hub_snap
            .active_tx
            .as_ref()
            .or(hub_snap.active_rx.as_ref())
            .map(|t| &t.rig_id);
        let active_rig_ptt_supported = ptt_rig_id
            .and_then(|id| hub_snap.rigs.get(id))
            .is_none_or(|rig_snap| rig_snap.capabilities.ptt);

        // OFF dotyczy radia, które nadaje, także wtedy, gdy aktywne radio jest samym odbiornikiem.
        let off_available = active_rig_ptt_supported
            || app.ptt_transmit_state() != crate::gui::ptt_input::PttTransmitState::Idle;

        // Dwie rozłączne, jawne akcje (F-17) — brak niejawnego przełącznika.
        // Dla odbiorników RX-only (capabilities.ptt == false) przyciski pozostają nieaktywne.
        if ui
            .add_enabled(
                active_rig_ptt_supported,
                egui::Button::new(egui::RichText::new("TX ON").strong()),
            )
            .on_hover_text(tr(key::VFO_PTT_TOOLTIP, lang))
            .on_disabled_hover_text(tr(key::VFO_PTT_RX_ONLY_TOOLTIP, lang))
            .clicked()
        {
            let _ = app.dispatch_ptt(
                crate::gui::ptt_input::PttActionSource::ScreenButton,
                crate::gui::ptt_input::PttIntent::RequestOn,
            );
        }
        if ui
            .add_enabled(
                off_available,
                egui::Button::new(egui::RichText::new("TX OFF").strong()),
            )
            .on_hover_text(tr(key::VFO_PTT_TOOLTIP, lang))
            .on_disabled_hover_text(tr(key::VFO_PTT_RX_ONLY_TOOLTIP, lang))
            .clicked()
        {
            let _ = app.dispatch_ptt(
                crate::gui::ptt_input::PttActionSource::ScreenButton,
                crate::gui::ptt_input::PttIntent::RequestOff,
            );
        }

        // Stan PTT: wyłącznie pochodna telemetrii i stanu TxArbiter — nigdy optymistyczny.
        // Sygnalizacja jest tekstowa (nie tylko kolorystyczna), zgodnie z wymaganiami dostępności.
        // Stoi za przyciskami: długość opisu nie może ich przesuwać pod kursorem.
        let receiving = format!("{} · RX", tr(key::TX_STATE_RECEIVE, lang));
        app.tx_state_indicator(ui, &receiving, crate::gui::theme::TEXT_BODY);
    });
    let corner = egui::Rect::from_min_max(
        egui::pos2(
            ui.max_rect().right() - SETTINGS_BUTTON_WIDTH,
            row.response.rect.top(),
        ),
        egui::pos2(ui.max_rect().right(), row.response.rect.top() + header.y),
    );
    let place = egui::UiBuilder::new()
        .max_rect(corner)
        .layout(egui::Layout::right_to_left(egui::Align::Center));
    let mut place = ui.new_child(place);
    if a11y::named(place.button("⚙"), tr(key::CAT_SETTINGS_TOOLTIP, lang))
        .on_hover_text(tr(key::CAT_SETTINGS_TOOLTIP, lang))
        .clicked()
    {
        app.gui.windows.show_cat_settings_window = true;
    }

    ui.separator();

    // Twin VFO / Split Status
    ui.horizontal(|ui| {
        let shown = shown_vfos(&app.cat.rig_state);
        let receive = format!("{} (RX):", shown.receive);
        ui.label(egui::RichText::new(receive).strong().color(palette.vfo_a));
        ui.label(egui::RichText::new(app.cat.shown_mhz()).strong());
        radio_mode_label(app, ui);

        ui.separator();
        let color_tx = if app.cat.vfo_split {
            palette.split
        } else {
            palette.text_muted
        };
        let transmit = format!("{} (TX):", shown.transmit);
        ui.label(egui::RichText::new(transmit).strong().color(color_tx));
        let transmit_hz = shown.transmit_hz.map_or_else(
            || "—".to_string(),
            |hz| format!("{:.3} MHz", (hz as f64) / 1_000_000.0),
        );
        ui.label(egui::RichText::new(transmit_hz).strong());

        if ui.selectable_label(app.cat.vfo_split, "SPLIT").clicked() {
            let enabled = !app.cat.vfo_split;
            app.set_vfo_split(enabled);
        }

        if app.cat.vfo_split {
            let known = app.cat.vfo.frequency_known;
            if ui.add_enabled(known, egui::Button::new("+1k")).clicked() {
                app.cat.vfo.split_offset_khz = 1.0;
                let target_split = frequency_hz.saturating_add(1000);
                app.cat
                    .runtime
                    .execute_cmd(crate::cat::rig::RigCommand::SetSplitFrequency(target_split));
            }
            if ui.add_enabled(known, egui::Button::new("+5k")).clicked() {
                app.cat.vfo.split_offset_khz = 5.0;
                let target_split = frequency_hz.saturating_add(5000);
                app.cat
                    .runtime
                    .execute_cmd(crate::cat::rig::RigCommand::SetSplitFrequency(target_split));
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let does = app.vfo_button();
            let about = tr(
                match does {
                    VfoButton::Select => key::VFO_SELECT_TOOLTIP,
                    VfoButton::Swap => key::VFO_SWAP_TOOLTIP,
                    VfoButton::Unavailable => key::VFO_SWAP_UNAVAILABLE,
                },
                lang,
            );
            let button = egui::Button::new("⇄ A/B");
            let button = ui.add_enabled(does != VfoButton::Unavailable, button);
            if a11y::named(button, about)
                .on_hover_text(about)
                .on_disabled_hover_text(about)
                .clicked()
            {
                app.swap_vfo_ab();
            }
        });
    });

    ui.separator();

    // Rozbicie częstotliwości na cyfry z pełną obsługą pasm mikrofalowych (>= 1 GHz, np. IC-9700 / IC-905).
    let digits = decompose_vfo_digits(frequency_hz);

    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 0.0);

            // GHz (widoczne przy >= 1 GHz, np. 1 296.200.000 lub 10 368.100.000)
            if let Some(d_100g) = digits.ghz_100 {
                render_tuning_digit(ui, d_100g, 100_000_000_000, false, "100 GHz", app);
            }
            if let Some(d_10g) = digits.ghz_10 {
                render_tuning_digit(ui, d_10g, 10_000_000_000, false, "10 GHz", app);
            }
            if let Some(d_1g) = digits.ghz_1 {
                render_tuning_digit(ui, d_1g, 1_000_000_000, false, "1 GHz", app);
                ui.add_space(4.0);
            }

            // MHz
            render_tuning_digit(
                ui,
                digits.mhz_100,
                100_000_000,
                digits.dim_100m,
                "100 MHz",
                app,
            );
            render_tuning_digit(ui, digits.mhz_10, 10_000_000, digits.dim_10m, "10 MHz", app);
            render_tuning_digit(ui, digits.mhz_1, 1_000_000, false, "1 MHz", app);

            render_tuning_dot(ui);

            // kHz
            render_tuning_digit(ui, digits.khz_100, 100_000, false, "100 kHz", app);
            render_tuning_digit(ui, digits.khz_10, 10_000, false, "10 kHz", app);
            render_tuning_digit(ui, digits.khz_1, 1_000, false, "1 kHz", app);

            render_tuning_dot(ui);

            // Hz
            render_tuning_digit(ui, digits.hz_100, 100, false, "100 Hz", app);
            render_tuning_digit(ui, digits.hz_10, 10, false, "10 Hz", app);
            render_tuning_digit(ui, digits.hz_1, 1, false, "1 Hz", app);

            ui.add_space(4.0);
            let known = app.cat.vfo.frequency_known;
            let unit = if known { "MHz" } else { "MHz ?" };
            let unit = ui.label(
                egui::RichText::new(unit)
                    .size(15.0)
                    .monospace()
                    .color(palette.text_muted),
            );
            if !known {
                let unknown = tr(key::VFO_FREQUENCY_UNKNOWN, lang);
                a11y::named(unit, unknown).on_hover_text(unknown);
            }

            ui.add_space(8.0);

            // Bezpośrednie wpisanie częstotliwości (kHz) z zachowaniem bufora edycji podczas fokusu
            ui.label(
                egui::RichText::new("kHz:")
                    .size(11.0)
                    .color(palette.text_muted),
            );
            let edit_id = egui::Id::new("vfo_freq_khz_input");
            let is_focused = ui.ctx().memory(|m| m.has_focus(edit_id));
            let mut freq_khz_str = if is_focused {
                ui.ctx()
                    .data_mut(|d| d.get_temp::<String>(edit_id))
                    .unwrap_or_else(|| format!("{:.3}", (frequency_hz as f64) / 1000.0))
            } else {
                format!("{:.3}", (frequency_hz as f64) / 1000.0)
            };
            let resp_txt = a11y::named(
                ui.add(
                    egui::TextEdit::singleline(&mut freq_khz_str)
                        .id(edit_id)
                        .desired_width(75.0),
                ),
                tr(key::A11Y_VFO_FREQUENCY_KHZ, app.gui.appearance.language),
            );
            if resp_txt.has_focus() {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(edit_id, freq_khz_str.clone()));
            }
            if resp_txt.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !app.is_modal_context_open(ui.ctx())
            {
                if let Some(new_hz) = parse_vfo_khz(&freq_khz_str) {
                    app.set_vfo_frequency(new_hz);
                }
                ui.ctx().data_mut(|d| d.remove::<String>(edit_id));
            }
        });

        // Przyciski krokowe VFO (+/-) i tryby emisji
        ui.horizontal(|ui| {
            if ui.button("-10k").clicked() {
                app.step_vfo(-10_000);
            }
            if ui.button("-1k").clicked() {
                app.step_vfo(-1_000);
            }
            if ui.button("-100").clicked() {
                app.step_vfo(-100);
            }
            if ui.button("+100").clicked() {
                app.step_vfo(100);
            }
            if ui.button("+1k").clicked() {
                app.step_vfo(1_000);
            }
            if ui.button("+10k").clicked() {
                app.step_vfo(10_000);
            }

            ui.separator();
            for mode in &["CW", "LSB", "USB", "FT8", "FT4", "RTTY", "AM", "FM"] {
                let is_sel = app.is_vfo_mode(mode);
                if ui.selectable_label(is_sel, *mode).clicked() {
                    app.press_vfo_mode(mode);
                }
            }
        });

        // Szybki wybór pasm KF/VHF
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(tr(key::VFO_BAND_LABEL, app.gui.appearance.language))
                    .size(11.0)
                    .strong()
                    .color(palette.text_muted),
            );
            for (b_name, b_freq) in crate::core::bandplan::BAND_BUTTONS {
                if ui.button(egui::RichText::new(b_name).size(10.0)).clicked() {
                    app.set_vfo_frequency(b_freq);
                    app.set_vfo_mode(crate::core::bandplan::ssb_sideband(b_freq));
                }
            }
        });

        // Pasek DSP / Filtrów / AGC
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(tr(key::VFO_FILTERS, app.gui.appearance.language))
                    .size(10.0)
                    .strong()
                    .color(palette.text_muted),
            );
            let possible = app.can_set_filter();
            let vfo = &app.cat.vfo;
            let same_mode = vfo.filter_mode == app.cat.rig_state.mode;
            let chosen = if same_mode {
                vfo.filter_preset.clone()
            } else {
                String::new()
            };
            for (preset, text, hz) in [
                ("FIL1", "FIL1 (3k)", 3000),
                ("FIL2", "FIL2 (2.4k)", 2400),
                ("FIL3", "FIL3 (500Hz)", 500),
            ] {
                let button = egui::Button::selectable(chosen == preset, text);
                let button = ui.add_enabled(possible, button);
                let button = button.on_disabled_hover_text(tr(key::VFO_FILTER_UNAVAILABLE, lang));
                if button.clicked() {
                    app.set_vfo_filter(preset, hz);
                }
            }
        });
    });

    ui.add_space(4.0);

    // Klastrowe wskaźniki Mierników (S-Meter + Moc + SWR)
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("S-METER:")
                .size(11.0)
                .strong()
                .color(palette.text_muted),
        );
        let unit = &app.cat.rig_state.s_meter_unit;
        let meter = ui.label(
            egui::RichText::new(or_dash(unit))
                .size(12.0)
                .strong()
                .color(palette.warning),
        );
        if unit.is_empty() {
            let unknown = tr(key::VFO_METER_UNKNOWN, lang);
            a11y::named(meter, unknown).on_hover_text(unknown);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let watts = app.cat.rig_state.rf_power_watts;
            let pwr = if watts > 0.0 {
                format!("{watts:.0} W")
            } else {
                "—".to_string()
            };
            ui.label(
                egui::RichText::new(format!("PWR: {pwr} | SWR: —"))
                    .size(11.0)
                    .monospace()
                    .color(palette.accent),
            );
        });
    });

    // Skala S0 (-127 dBm) .. S9 (-73 dBm) .. S9+60 dB (-13 dBm).
    // Bez odczytu pasek jest pusty, tak jak „—” nad nim.
    let meter_fraction = if app.cat.rig_state.s_meter_unit.is_empty() {
        0.0
    } else {
        s_meter_fraction(app.cat.rig_state.s_meter_dbm)
    };

    let (rect, _response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 12.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, palette.extreme_bg);
        let filled_width = rect.width() * meter_fraction;
        let fill_rect =
            egui::Rect::from_min_size(rect.min, egui::vec2(filled_width, rect.height()));
        let fill_color = if meter_fraction > 0.65 {
            palette.danger // Czerwony dla > S9
        } else {
            palette.success // Zielony dla S1..S9
        };
        painter.rect_filled(fill_rect, 3.0, fill_color);
    }

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("S1     S3     S5     S7     S9    +20   +40   +60dB")
                .size(9.0)
                .monospace()
                .color(palette.text_subtle),
        );
    });

    ui.separator();

    // Sterownik Rotora Anteny
    ui.horizontal(|ui| {
        let azimuth = app.cat.rotor_state.known_azimuth();
        let text = azimuth.map_or_else(|| "—".to_string(), |azimuth| format!("{azimuth:.0}°"));
        let label = ui.label(
            egui::RichText::new(format!("⌖ ROTOR: {text}"))
                .size(13.0)
                .strong()
                .color(palette.warning),
        );
        if azimuth.is_none() {
            let unknown = tr(key::VFO_ROTOR_UNKNOWN, lang);
            crate::gui::a11y::named(label, unknown).on_hover_text(unknown);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(egui::RichText::new("STOP").color(palette.danger).strong())
                .clicked()
            {
                app.stop_rotor();
            }
            if ui.button("LP").clicked() {
                app.turn_rotor_long_path();
            }
            if ui.button("SP").clicked() {
                app.turn_rotor_short_path();
            }
        });
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VfoDisplayDigits {
    pub ghz_100: Option<u64>,
    pub ghz_10: Option<u64>,
    pub ghz_1: Option<u64>,
    pub mhz_100: u64,
    pub mhz_10: u64,
    pub mhz_1: u64,
    pub khz_100: u64,
    pub khz_10: u64,
    pub khz_1: u64,
    pub hz_100: u64,
    pub hz_10: u64,
    pub hz_1: u64,
    pub dim_100m: bool,
    pub dim_10m: bool,
}

impl VfoDisplayDigits {
    #[cfg(test)]
    fn format_display(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        if let Some(d100g) = self.ghz_100 {
            let _ = write!(out, "{d100g}");
        }
        if let Some(d10g) = self.ghz_10 {
            let _ = write!(out, "{d10g}");
        }
        if let Some(d1g) = self.ghz_1 {
            let _ = write!(out, "{d1g} ");
        }
        let _ = write!(
            out,
            "{}{}{}.{}{}{}.{}{}{}",
            self.mhz_100,
            self.mhz_10,
            self.mhz_1,
            self.khz_100,
            self.khz_10,
            self.khz_1,
            self.hz_100,
            self.hz_10,
            self.hz_1
        );
        out
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ShownVfos {
    receive: &'static str,
    transmit: &'static str,
    /// `None`, gdy nie wiadomo, na jakiej częstotliwości radio nada.
    transmit_hz: Option<u64>,
}

/// Na którym VFO radio odbiera, a na którym nadaje. Nieznane VFO nie dostaje litery.
fn shown_vfos(state: &crate::cat::hamlib::RigState) -> ShownVfos {
    let name = |vfo: &str| match vfo.to_ascii_uppercase().as_str() {
        "" | "CURRVFO" | "VFO" => "VFO",
        known if crate::cat::rig::is_vfo_b(known) => "VFO B",
        _ => "VFO A",
    };
    let receive = name(&state.vfo);
    if !state.split_enabled {
        return ShownVfos {
            receive,
            transmit: receive,
            transmit_hz: (state.split_known() && state.frequency_hz > 0)
                .then_some(state.frequency_hz),
        };
    }
    ShownVfos {
        receive,
        transmit: match receive {
            "VFO A" => "VFO B",
            "VFO B" => "VFO A",
            _ => name(&state.tx_vfo),
        },
        transmit_hz: state.tx_frequency_hz.filter(|hz| *hz > 0),
    }
}

pub(crate) fn decompose_vfo_digits(frequency_hz: u64) -> VfoDisplayDigits {
    let ghz_100 =
        (frequency_hz >= 100_000_000_000).then_some((frequency_hz / 100_000_000_000) % 10);
    let ghz_10 = (frequency_hz >= 10_000_000_000).then_some((frequency_hz / 10_000_000_000) % 10);
    let ghz_1 = (frequency_hz >= 1_000_000_000).then_some((frequency_hz / 1_000_000_000) % 10);
    VfoDisplayDigits {
        ghz_100,
        ghz_10,
        ghz_1,
        mhz_100: (frequency_hz / 100_000_000) % 10,
        mhz_10: (frequency_hz / 10_000_000) % 10,
        mhz_1: (frequency_hz / 1_000_000) % 10,
        khz_100: (frequency_hz / 100_000) % 10,
        khz_10: (frequency_hz / 10_000) % 10,
        khz_1: (frequency_hz / 1_000) % 10,
        hz_100: (frequency_hz / 100) % 10,
        hz_10: (frequency_hz / 10) % 10,
        hz_1: frequency_hz % 10,
        dim_100m: frequency_hz < 100_000_000,
        dim_10m: frequency_hz < 10_000_000,
    }
}

/// Wypełnienie wskaźnika S-metra dla poziomu w dBm: S0 = -127 dBm, S9 = -73 dBm,
/// S9+60 dB = -13 dBm (pełna skala).
fn s_meter_fraction(dbm: f32) -> f32 {
    ((dbm + 127.0) / 114.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s_meter_fraction_uses_the_dbm_scale_of_rig_state() {
        assert_eq!(s_meter_fraction(-127.0), 0.0);
        assert!((s_meter_fraction(-73.0) - 54.0 / 114.0).abs() < 1e-6);
        assert_eq!(s_meter_fraction(-13.0), 1.0);
        assert_eq!(s_meter_fraction(0.0), 1.0);
        assert_eq!(s_meter_fraction(-150.0), 0.0);
    }

    #[test]
    fn vfo_display_preserves_ghz_digits_on_microwave_bands() {
        let hf = decompose_vfo_digits(14_074_000);
        assert_eq!(hf.ghz_10, None);
        assert_eq!(hf.ghz_1, None);
        assert_eq!(hf.format_display(), "014.074.000");

        let band_23cm = decompose_vfo_digits(1_296_200_000);
        assert_eq!(band_23cm.ghz_10, None);
        assert_eq!(band_23cm.ghz_1, Some(1));
        assert!(!band_23cm.dim_100m);
        assert_eq!(band_23cm.format_display(), "1 296.200.000");

        let band_3cm = decompose_vfo_digits(10_368_100_000);
        assert_eq!(band_3cm.ghz_10, Some(1));
        assert_eq!(band_3cm.ghz_1, Some(0));
        assert!(!band_3cm.dim_100m);
        assert_eq!(band_3cm.format_display(), "10 368.100.000");
        assert_eq!(band_3cm.ghz_100, None);

        // `R3-LOW-09`: do granicy 300 GHz widać każdą cyfrę.
        let band_1mm = decompose_vfo_digits(241_000_000_000);
        assert_eq!(band_1mm.format_display(), "241 000.000.000");
        let limit = decompose_vfo_digits(300_000_000_000);
        assert_eq!(limit.format_display(), "300 000.000.000");
    }
}
