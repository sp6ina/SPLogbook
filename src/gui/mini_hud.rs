// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Ergonomiczny, kompaktowy pasek/okno operacyjne (Mini HUD) dla stacji SPLogbook

use crate::core::i18n::{key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HUD_GEO_EPSILON_PX: f32 = 1.0;
const HUD_SAVE_DEBOUNCE: Duration = Duration::from_secs(1);

static LAST_HUD_GEO_SAVE: Mutex<Option<Instant>> = Mutex::new(None);

fn geo_changed(saved: Option<[f32; 2]>, current: [f32; 2]) -> bool {
    match saved {
        Some([sx, sy]) => {
            (sx - current[0]).abs() > HUD_GEO_EPSILON_PX
                || (sy - current[1]).abs() > HUD_GEO_EPSILON_PX
        }
        None => true,
    }
}

fn should_persist_hud_geo(pointer_down: bool) -> bool {
    if pointer_down {
        return false;
    }
    let mut guard = LAST_HUD_GEO_SAVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = Instant::now();
    if guard.is_some_and(|prev| now.duration_since(prev) < HUD_SAVE_DEBOUNCE) {
        return false;
    }
    *guard = Some(now);
    true
}

/// Klucz w pamięci egui: Mini HUD był widoczny w poprzedniej klatce.
const HUD_SHOWN_ID: &str = "mini_hud_shown_last_frame";

/// Pola Mini HUD używają identyfikatorów głównego formularza QSO (w trybie kompaktowym
/// formularz pulpitu nie jest rysowany), więc kontekst fokusu to `MainQsoEntry`: `Enter`/`Esc`
/// formularza i bramki modala/fokusu oraz F-14/F-15/F-17 działają tak samo jak w pełnym
/// pulpicie (STAGE-V141 #6). Wariant „zawsze na wierzchu” (`hud_always_on_top`, osobne okno
/// systemowe) używa tego samego rejestru skrótów, z wyjątkiem PTT, makr CW i Voice Keyera
/// (`SpLogApp::handle_hud_shortcuts`, `v1.6.0` `4.2`).
const HUD_CALLSIGN_ID: &str = "qso_entry_callsign";

/// Klatka bez Mini HUD: następne wejście znów ustawi kursor w polu znaku (`F-LOW-13`).
pub fn note_hidden(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(egui::Id::new(HUD_SHOWN_ID)));
}

pub fn render_mini_hud_bar(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let shown_id = egui::Id::new(HUD_SHOWN_ID);
    if !app.config.compact_hud_mode {
        note_hidden(&ctx);
        return;
    }
    // Wejście w tryb kompaktowy: fokus od razu w polu znaku.
    if !ctx.data(|d| d.get_temp::<bool>(shown_id).unwrap_or(false)) {
        ctx.data_mut(|d| d.insert_temp(shown_id, true));
        app.entry.focus_callsign_requested = true;
    }
    let lang = app.gui.appearance.language;

    // Wariant "pasek operacyjny" dokowany do dolnej krawędzi okna.
    if app.config.hud_operating_bar {
        render_operating_bar(app, ui);
        return;
    }

    // Wariant "zawsze na wierzchu" — osobny, niezależny viewport systemowy.
    if app.config.hud_always_on_top {
        let mut still_open = true;
        let mut exit_compact = false;
        let mut captured_geo: Option<([f32; 2], [f32; 2])> = None;
        let mut builder = egui::ViewportBuilder::default()
            .with_title(tr(key::HUD_WINDOW_TITLE, lang))
            .with_decorations(false)
            .with_always_on_top()
            .with_inner_size(app.config.hud_saved_size.unwrap_or([460.0, 260.0]));
        if let Some([x, y]) = app.config.hud_saved_pos {
            builder = builder.with_position(egui::pos2(x, y));
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("mini_hud_aot_viewport"),
            builder,
            |ui, _class| {
                app.handle_hud_shortcuts(ui.ctx());
                egui::CentralPanel::default().show(ui, |ui| {
                    render_hud_body(app, ui, &mut exit_compact);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
                captured_geo = ui.ctx().input(|i| {
                    i.viewport()
                        .outer_rect
                        .map(|r| ([r.min.x, r.min.y], [r.width(), r.height()]))
                });
            },
        );
        let mut should_save = false;
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        if let Some((pos, size)) = captured_geo
            && (geo_changed(app.config.hud_saved_pos, pos)
                || geo_changed(app.config.hud_saved_size, size))
        {
            app.config.hud_saved_pos = Some(pos);
            app.config.hud_saved_size = Some(size);
            if should_persist_hud_geo(pointer_down) {
                should_save = true;
            }
        }
        if exit_compact {
            app.config.compact_hud_mode = false;
            app.config.hud_always_on_top = false;
            should_save = true;
        }
        if !still_open {
            app.config.hud_always_on_top = false;
            should_save = true;
        }
        if should_save {
            app.save_station_config();
        }
        return;
    }

    // Domyślny wariant: swobodne, skalowalne okno wewnątrz pulpitu.
    let mut exit_compact = false;
    let mut win = egui::Window::new(
        egui::RichText::new(tr(key::HUD_WINDOW_TITLE, lang))
            .strong()
            .size(12.0),
    )
    .collapsible(false)
    .resizable(true)
    .default_width(app.config.hud_saved_size.map_or(460.0, |s| s[0]))
    .default_height(app.config.hud_saved_size.map_or(260.0, |s| s[1]));
    if let Some(pos) = app.config.hud_saved_pos {
        win = win.default_pos(pos);
    }

    let resp = win.show(&ctx, |ui| {
        render_hud_body(app, ui, &mut exit_compact);
    });

    if let Some(inner) = resp {
        let rect = inner.response.rect;
        let pos = [rect.min.x, rect.min.y];
        let size = [rect.width(), rect.height()];
        if geo_changed(app.config.hud_saved_pos, pos) {
            app.config.hud_saved_pos = Some(pos);
        }
        if geo_changed(app.config.hud_saved_size, size) {
            app.config.hud_saved_size = Some(size);
        }
    }

    if exit_compact {
        app.config.compact_hud_mode = false;
        app.save_station_config();
    }
}

/// Pole znaku Mini HUD: identyfikator formularza, wielkie litery, fokus po zapisie QSO
/// i przy wejściu w tryb kompaktowy.
fn hud_callsign_field(app: &mut SpLogApp, ui: &mut egui::Ui, width: f32) -> egui::Response {
    let lang = app.gui.appearance.language;
    let call_edit = a11y::named(
        ui.add(
            egui::TextEdit::singleline(&mut app.entry.callsign)
                .id(egui::Id::new(HUD_CALLSIGN_ID))
                .font(egui::TextStyle::Heading)
                .desired_width(width)
                .hint_text(tr(key::HUD_DX_CALL_HINT, lang)),
        ),
        tr(key::QSO_CALLSIGN, lang),
    );
    if app.entry.focus_callsign_requested {
        call_edit.request_focus();
        app.entry.focus_callsign_requested = false;
    }
    if call_edit.changed() {
        app.entry.callsign = app.entry.callsign.to_uppercase();
        app.on_callsign_changed();
    }
    app.render_entry_preview(ui, &call_edit);
    call_edit
}

/// Pola RST (nadany/odebrany) z identyfikatorami głównego formularza.
fn hud_rst_fields(app: &mut SpLogApp, ui: &mut egui::Ui, width: f32) -> [egui::Response; 2] {
    let lang = app.gui.appearance.language;
    ui.label("RST:");
    let sent = a11y::named(
        ui.add(
            egui::TextEdit::singleline(&mut app.entry.rst_sent)
                .id(egui::Id::new("qso_entry_rst_sent"))
                .desired_width(width),
        ),
        tr(key::QSO_RST_SENT, lang),
    );
    let rcvd = a11y::named(
        ui.add(
            egui::TextEdit::singleline(&mut app.entry.rst_rcvd)
                .id(egui::Id::new("qso_entry_rst_rcvd"))
                .desired_width(width),
        ),
        tr(key::QSO_RST_RCVD, lang),
    );
    [sent, rcvd]
}

/// Lista pasma i emisji Mini HUD (okno i pasek) z nazwami dostępności.
fn hud_band_mode(app: &mut SpLogApp, ui: &mut egui::Ui, ids: [&str; 2], widths: [f32; 2]) {
    let lang = app.gui.appearance.language;
    let band_before = app.entry.manual.is_some().then(|| app.entry.band.clone());
    let band = egui::ComboBox::from_id_salt(ids[0])
        .selected_text(&app.entry.band)
        .width(widths[0])
        .show_ui(ui, |ui| {
            for band in &[
                "160m", "80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "2m", "70cm",
            ] {
                ui.selectable_value(&mut app.entry.band, band.to_string(), *band);
            }
        });
    let _ = a11y::named(band.response, tr(key::QSO_BAND, lang));
    if band_before.is_some_and(|band| band != app.entry.band) {
        app.drop_frequency_of_other_band();
    }

    let mode = egui::ComboBox::from_id_salt(ids[1])
        .selected_text(&app.entry.mode)
        .width(widths[1])
        .show_ui(ui, |ui| {
            for mode in &["CW", "SSB", "FT8", "FT4", "RTTY", "AM", "FM"] {
                ui.selectable_value(&mut app.entry.mode, mode.to_string(), *mode);
            }
        });
    let _ = a11y::named(mode.response, tr(key::QSO_MODE, lang));
}

/// Wspólna treść okna Mini HUD (używana przez wariant okna oraz viewport always-on-top).
fn render_hud_body(app: &mut SpLogApp, ui: &mut egui::Ui, exit_compact: &mut bool) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    // Stan popupów (lista pasma/emisji) z początku klatki: Esc zamykający popup nie czyści
    // formularza — jak w głównym formularzu QSO.
    let popup_open_at_start = egui::Popup::is_any_open(ui.ctx());
    let mut fields: Vec<egui::Response> = Vec::new();
    ui.vertical(|ui| {
        // 1. Pasek VFO i Strojenia
        ui.horizontal(|ui| {
            hud_frequency(app, ui, 20.0);

            let known = app.cat.vfo.frequency_known;
            let step = |ui: &mut egui::Ui, text| ui.add_enabled(known, egui::Button::new(text));
            if a11y::named(step(ui, "◀ -1k"), tr(key::HUD_TUNE_DOWN_HINT, lang))
                .on_hover_text(tr(key::HUD_TUNE_DOWN_HINT, lang))
                .clicked()
            {
                let new_freq = app.cat.rig_state.frequency_hz.saturating_sub(1000);
                app.set_vfo_frequency(new_freq);
            }
            if a11y::named(step(ui, "▶ +1k"), tr(key::HUD_TUNE_UP_HINT, lang))
                .on_hover_text(tr(key::HUD_TUNE_UP_HINT, lang))
                .clicked()
            {
                let new_freq = app.cat.rig_state.frequency_hz.saturating_add(1000);
                app.set_vfo_frequency(new_freq);
            }

            hud_band_mode(app, ui, ["hud_band", "hud_mode"], [55.0, 50.0]);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(egui::RichText::new(tr(key::HUD_FULL_DESKTOP, lang)).strong())
                    .on_hover_text(tr(key::HUD_FULL_DESKTOP_HINT, lang))
                    .clicked()
                {
                    *exit_compact = true;
                }
            });
        });

        ui.separator();

        // 2. Wprowadzanie QSO: Znak + RST
        ui.horizontal(|ui| {
            fields.push(hud_callsign_field(app, ui, 130.0));

            if a11y::named(
                ui.button(egui::RichText::new("🔍").strong()),
                tr(key::HUD_LOOKUP_HINT, lang),
            )
            .on_hover_text(tr(key::HUD_LOOKUP_HINT, lang))
            .clicked()
            {
                app.lookup_active_callsign_online();
            }

            fields.extend(hud_rst_fields(app, ui, 38.0));

            if ui
                .button(
                    egui::RichText::new(tr(key::HUD_SAVE_QSO, lang))
                        .strong()
                        .color(palette.success),
                )
                .clicked()
            {
                app.save_qso();
            }
        });

        // 3. Dodatkowe dane korespondenta: Imię, QTH, Grid
        ui.horizontal(|ui| {
            ui.label(tr(key::HUD_NAME_LABEL, lang));
            fields.push(a11y::named(
                ui.add(
                    egui::TextEdit::singleline(&mut app.entry.name)
                        .id(egui::Id::new("qso_entry_name"))
                        .desired_width(85.0),
                ),
                tr(key::QSO_NAME, lang),
            ));

            ui.label("QTH:");
            fields.push(a11y::named(
                ui.add(
                    egui::TextEdit::singleline(&mut app.entry.qth)
                        .id(egui::Id::new("qso_entry_qth"))
                        .desired_width(90.0),
                ),
                tr(key::QSO_QTH, lang),
            ));

            ui.label(format!("{}:", tr(key::GEO_LOCATOR, lang)));
            let grid_edit = a11y::named(
                ui.add(
                    egui::TextEdit::singleline(&mut app.entry.grid)
                        .id(egui::Id::new("qso_entry_grid"))
                        .desired_width(60.0),
                ),
                tr(key::QSO_LOCATOR, lang),
            );
            if grid_edit.changed() {
                app.entry.grid = app.entry.grid.to_uppercase();
                app.entry.note_typed_locator();
                app.recalculate_distance_from_grid();
            }
            fields.push(grid_edit);
        });

        // 4. Etykiety DXCC i azymutu
        if let Some(ref info) = app.entry.active_prefix_info {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    palette.accent,
                    format!("📍 {} ({})", info.country, info.wpx_prefix),
                );
                if app.entry.active_distance_km > 0.0 {
                    ui.colored_label(
                        palette.warning,
                        format!(
                            "⌖ {} | {:.0}°",
                            app.active_distance_display(),
                            app.entry.active_bearing_deg
                        ),
                    );
                }
            });
        }

        app.render_call_suggestions(ui, 4);
        crate::gui::reference_fields::render_summary(app, ui);
        crate::gui::manual_time_view::render_hud(app, ui, &mut fields);

        ui.separator();

        // 5. Ustawienia widoku Mini HUD
        ui.horizontal(|ui| {
            let mut changed = false;
            if ui
                .checkbox(
                    &mut app.config.hud_operating_bar,
                    tr(key::HUD_OPERATING_BAR, lang),
                )
                .changed()
            {
                changed = true;
            }
            if ui
                .checkbox(
                    &mut app.config.hud_always_on_top,
                    tr(key::HUD_ALWAYS_ON_TOP, lang),
                )
                .on_hover_text(tr(key::HUD_ALWAYS_ON_TOP_HINT, lang))
                .changed()
            {
                changed = true;
            }
            if changed {
                app.save_station_config();
            }
        });
    });
    // Enter w polu zapisuje QSO, Esc czyści formularz (te same reguły i bramki co w głównym
    // formularzu: popup, okno modalne, otwarte okno zawodów).
    crate::gui::qso_entry::handle_form_keys(app, ui, &fields, popup_open_at_start);
}

/// Częstotliwość radia; nieznana jest „—” z wyjaśnieniem.
fn hud_frequency(app: &SpLogApp, ui: &mut egui::Ui, size: f32) {
    let text = egui::RichText::new(app.cat.shown_mhz()).strong().size(size);
    let label = ui.label(text.monospace().color(ui.palette().rx));
    if !app.cat.vfo.frequency_known {
        let unknown = tr(key::VFO_FREQUENCY_UNKNOWN, app.gui.appearance.language);
        a11y::named(label, unknown).on_hover_text(unknown);
    }
}

/// Smukły, dokowany pasek operacyjny u dołu okna (wariant "operating bar").
fn render_operating_bar(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let mut exit_compact = false;
    let popup_open_at_start = egui::Popup::is_any_open(ui.ctx());
    egui::Panel::bottom("mini_hud_operating_bar").show(ui, |ui| {
        let mut fields: Vec<egui::Response> = Vec::new();
        ui.horizontal(|ui| {
            hud_frequency(app, ui, 16.0);

            ui.separator();

            hud_band_mode(app, ui, ["opbar_band", "opbar_mode"], [52.0, 48.0]);

            ui.separator();

            fields.push(hud_callsign_field(app, ui, 120.0));
            fields.extend(hud_rst_fields(app, ui, 34.0));

            if ui
                .button(
                    egui::RichText::new(tr(key::HUD_SAVE_QSO, lang))
                        .strong()
                        .color(palette.success),
                )
                .clicked()
            {
                app.save_qso();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(tr(key::HUD_FULL_DESKTOP, lang))
                    .on_hover_text(tr(key::HUD_FULL_DESKTOP_HINT, lang))
                    .clicked()
                {
                    exit_compact = true;
                }
                if ui
                    .button(tr(key::HUD_WINDOW_MODE, lang))
                    .on_hover_text(tr(key::HUD_WINDOW_MODE_HINT, lang))
                    .clicked()
                {
                    app.config.hud_operating_bar = false;
                    app.save_station_config();
                }
            });
        });
        crate::gui::reference_fields::render_summary(app, ui);
        crate::gui::manual_time_view::render_hud(app, ui, &mut fields);
        crate::gui::qso_entry::handle_form_keys(app, ui, &fields, popup_open_at_start);
    });

    if exit_compact {
        app.config.compact_hud_mode = false;
        app.save_station_config();
    }
}
