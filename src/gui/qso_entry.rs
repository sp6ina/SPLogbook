// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::manual_time_view;
use crate::gui::reference_fields;
use crate::gui::theme::{
    SPACE_MD, SPACE_SM, TEXT_BODY, ThemeExt, callsign_font, primary_button, secondary_button,
};
use eframe::egui;

/// Identyfikator stałego regionu `live` z ostrzeżeniem o duplikacie (AccessKit, D-07).
pub(crate) const QSO_DUPE_STATUS_ID: &str = "qso_entry_dupe_status";

/// Szerokość zarezerwowana obok pola komentarza na przycisk ● REC / ⏹ STOP (z odstępem).
const COMMENT_BUTTON_RESERVE: f32 = 100.0;

/// Zapas szerokości przy pomiarze etykiet przycisków (ramka, zaokrąglenia).
const BUTTON_WIDTH_MARGIN: f32 = 6.0;

/// Standardowe pasma formularza QSO i dialogu edycji.
pub const STANDARD_BANDS: [&str; 15] = [
    "160m", "80m", "60m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "4m", "2m",
    "70cm", "23cm",
];

/// Standardowe tryby formularza QSO i dialogu edycji.
pub const STANDARD_MODES: [&str; 8] = ["CW", "SSB", "FT8", "FT4", "RTTY", "PSK31", "AM", "FM"];

pub fn render_qso_entry_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_qso.visible {
        return;
    }

    let lang = app.gui.appearance.language;

    if app.views.panel_qso.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("qso_entry_viewport"),
            format!("📝 {} - SPLogbook", tr(key::TAB_NEW_QSO, lang)),
            [480.0, 460.0],
            [360.0, 360.0],
            app.views.panel_qso.saved_pos,
            app.views.panel_qso.saved_size,
            |app, ui| {
                egui::Panel::top("qso_vp_bar").show(ui, |ui| {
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
                    render_qso_entry_body(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_qso.saved_pos != Some(pos)
                || app.views.panel_qso.saved_size != Some(size))
        {
            app.views.panel_qso.saved_pos = Some(pos);
            app.views.panel_qso.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("qso");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_qso.visible = false;
            app.views.panel_qso.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut open = app.views.panel_qso.visible;
    let screen = ctx.content_rect();
    let default_pos = [screen.min.x + 8.0, screen.min.y + 265.0];
    let default_size = [470.0, (screen.height() - 275.0).max(420.0)];

    let mut win = egui::Window::new(
        egui::RichText::new(format!("   📝 {}", tr(key::TAB_NEW_QSO, lang)))
            .size(12.0)
            .strong(),
    )
    .open(&mut open)
    .min_size([340.0, 380.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_qso.saved_pos {
        let sz = app.views.panel_qso.saved_size.unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }

    let win_res = win.show(ctx, |ui| {
        render_qso_entry_body(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "qso_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_qso.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_qso.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            if app.views.panel_qso.saved_pos != Some(new_pos)
                || app.views.panel_qso.saved_size != Some(new_size)
            {
                app.views.panel_qso.saved_pos = Some(new_pos);
                app.views.panel_qso.saved_size = Some(new_size);
            }
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !open {
        app.views.panel_qso.visible = false;
        app.save_station_config();
    }
}

pub fn render_qso_entry_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    // Odpowiedzi jednowierszowych pól tego panelu. Enter=Zapisz / Esc=Wyczyść działają
    // wyłącznie, gdy fokus klawiatury był faktycznie w tym panelu: jednowierszowe
    // `TextEdit` oddaje fokus przy Enter/Esc, więc wzorzec to `lost_focus() && key_pressed`.
    let mut field_responses: Vec<egui::Response> = Vec::new();
    // Stan popupów (np. rozwinięty `ComboBox`) z początku klatki: Esc zamykający popup
    // nie może przy okazji wyczyścić formularza.
    let popup_open_at_start = egui::Popup::is_any_open(ui.ctx());

    manual_time_view::render_switch(app, ui);
    let mut moment_fields = Vec::new();
    manual_time_view::render_moment(app, ui, &mut moment_fields);
    // W trwającej sesji zawodów duplikat wyznaczają reguły zawodów i QSO tej sesji.
    let is_dupe = !app.entry.callsign.is_empty()
        && app.contest_entry_dupe().unwrap_or_else(|| {
            let entry = &app.entry;
            // Przy zaległych QSO ta sama stacja wraca wiele razy; ostrzega tylko to samo QSO.
            if let Some(manual) = &entry.manual {
                return manual.twin.is_some();
            }
            let mut past = entry.past_qsos_for_active_call.iter();
            past.any(|q| entry.is_same_slot(q))
        });

    // Znak korespondenta & natychmiastowe wykrywanie duplikatów
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(tr(key::QSO_CALLSIGN, lang))
                .strong()
                .size(TEXT_BODY),
        );
        if is_dupe {
            let dupe = ui.colored_label(palette.dupe, egui::RichText::new("⚠ DUPE!").strong());
            a11y::live_text(
                &dupe,
                egui::accesskit::Live::Assertive,
                tr(key::QSO_DUPE_LIVE, lang),
            );
        }
    });
    // Stały region `live` (także pusty): czytnik ekranu ogłasza pojawienie się duplikatu.
    a11y::status_region(
        ui.ctx(),
        egui::Id::new(QSO_DUPE_STATUS_ID),
        egui::accesskit::Live::Assertive,
        if is_dupe {
            tr(key::QSO_DUPE_LIVE, lang)
        } else {
            ""
        },
    );
    ui.horizontal(|ui| {
        let call_response = a11y::named(
            ui.add(
                egui::TextEdit::singleline(&mut app.entry.callsign)
                    .id(egui::Id::new("qso_entry_callsign"))
                    .font(callsign_font())
                    .hint_text("W1AW, SP6INA, DL1ABC")
                    .desired_width(ui.available_width()),
            ),
            tr(key::QSO_CALLSIGN, lang),
        );

        if app.entry.focus_callsign_requested {
            call_response.request_focus();
            app.entry.focus_callsign_requested = false;
        }

        if call_response.changed() {
            app.entry.callsign = app.entry.callsign.to_uppercase();
            app.on_callsign_changed();
        }
        app.render_entry_preview(ui, &call_response);

        field_responses.push(call_response.clone());
    });
    // Pole znaku musi być pierwsze: `Enter` wykonuje w nim polecenia.
    field_responses.append(&mut moment_fields);
    ui.add_space(4.0);

    // 2. Pasmo i Emisja — dwie kolumny „etykieta nad polem” (jak RST).
    let band_before = app.entry.manual.is_some().then(|| app.entry.band.clone());
    let columns = if band_before.is_some() { 3 } else { 2 };
    ui.columns(columns, |cols| {
        let band_label = cols[0].label(tr(key::QSO_BAND, lang));
        let band_width = cols[0].available_width();
        let band_combo = egui::ComboBox::from_id_salt("qso_band")
            .selected_text(&app.entry.band)
            .width(band_width)
            .show_ui(&mut cols[0], |ui| {
                for band in &STANDARD_BANDS {
                    ui.selectable_value(&mut app.entry.band, band.to_string(), *band);
                }
            });
        a11y::link_label(&band_combo.response, &band_label);

        let mode_label = cols[1].label(tr(key::QSO_MODE, lang));
        let mode_width = cols[1].available_width();
        let mode_combo = egui::ComboBox::from_id_salt("qso_mode")
            .selected_text(&app.entry.mode)
            .width(mode_width)
            .show_ui(&mut cols[1], |ui| {
                for mode in &STANDARD_MODES {
                    ui.selectable_value(&mut app.entry.mode, mode.to_string(), *mode);
                }
            });
        a11y::link_label(&mode_combo.response, &mode_label);
        if band_before.is_some_and(|band| band != app.entry.band) {
            app.drop_frequency_of_other_band();
        }
        if let Some(col) = cols.get_mut(2) {
            field_responses.extend(manual_time_view::render_frequency(app, col));
        }
    });
    // 3. Raporty RST — dwie kolumny „etykieta nad polem”, aby długie etykiety
    // (np. PL „Raport odebrany (RST)”) nie były przycinane w wąskim panelu (~340 px).
    ui.columns(2, |cols| {
        let rst_sent_label = cols[0].label(tr(key::QSO_RST_SENT, lang));
        let rst_sent_resp = a11y::labelled(
            cols[0].add(
                egui::TextEdit::singleline(&mut app.entry.rst_sent)
                    .id(egui::Id::new("qso_entry_rst_sent"))
                    .desired_width(f32::INFINITY),
            ),
            &rst_sent_label,
        );
        let rst_rcvd_label = cols[1].label(tr(key::QSO_RST_RCVD, lang));
        let rst_rcvd_resp = a11y::labelled(
            cols[1].add(
                egui::TextEdit::singleline(&mut app.entry.rst_rcvd)
                    .id(egui::Id::new("qso_entry_rst_rcvd"))
                    .desired_width(f32::INFINITY),
            ),
            &rst_rcvd_label,
        );
        field_responses.push(rst_sent_resp.clone());
        field_responses.push(rst_rcvd_resp.clone());
    });
    // 4. Imię operatora & Lokator, 5. Miejscowość (QTH) & Gmina PGA — dwie kolumny
    // „etykieta nad polem” (jak RST), więc długie etykiety nie przekraczają szerokości panelu.
    ui.columns(2, |cols| {
        let name_label = cols[0].label(tr(key::QSO_NAME, lang));
        let name_resp = a11y::labelled(
            cols[0].add(
                egui::TextEdit::singleline(&mut app.entry.name)
                    .id(egui::Id::new("qso_entry_name"))
                    .desired_width(f32::INFINITY),
            ),
            &name_label,
        );
        field_responses.push(name_resp.clone());

        let loc_label = cols[1].label(tr(key::QSO_LOCATOR, lang));
        let loc_resp = a11y::labelled(
            cols[1].add(
                egui::TextEdit::singleline(&mut app.entry.grid)
                    .id(egui::Id::new("qso_entry_grid"))
                    .desired_width(f32::INFINITY),
            ),
            &loc_label,
        );
        if loc_resp.changed() {
            app.entry.grid = app.entry.grid.to_uppercase();
            app.entry.note_typed_locator();
            app.recalculate_distance_from_grid();
        }
        field_responses.push(loc_resp.clone());
    });
    let pga_shown = reference_fields::is_shown(
        ui,
        app.config.entry_fields.pga,
        &app.entry.pga,
        egui::Id::new("qso_entry_pga"),
    );
    ui.columns(if pga_shown { 2 } else { 1 }, |cols| {
        let qth_label = cols[0].label(tr(key::QSO_QTH, lang));
        let qth_resp = a11y::labelled(
            cols[0].add(
                egui::TextEdit::singleline(&mut app.entry.qth)
                    .id(egui::Id::new("qso_entry_qth"))
                    .desired_width(f32::INFINITY),
            ),
            &qth_label,
        );
        if qth_resp.changed()
            && (app.entry.pga.is_empty() || app.entry.pga == app.entry.lookup.pga_suggested)
        {
            let gmina = crate::core::pga::suggest_pga_for_qth(&app.entry.qth);
            app.entry.pga = gmina.map(|g| g.code.to_string()).unwrap_or_default();
            app.entry.lookup.pga_suggested.clone_from(&app.entry.pga);
        }
        field_responses.push(qth_resp);
        let Some(col) = cols.get_mut(1) else {
            return;
        };

        let pga_label = col.label(tr(key::QSO_PGA, lang));
        let pga_resp = a11y::labelled(
            col.add(
                egui::TextEdit::singleline(&mut app.entry.pga)
                    .id(egui::Id::new("qso_entry_pga"))
                    .desired_width(f32::INFINITY),
            ),
            &pga_label,
        );
        if pga_resp.changed() {
            app.entry.pga = app.entry.pga.to_uppercase();
        }
        field_responses.push(pga_resp);
    });
    if pga_shown {
        render_pga_choice(app, ui);
    }
    // Referencje obu stron: korespondent i własna stacja (`my_*`) to osobne kolumny, wartości
    // nigdy nie przechodzą między nimi (F-19).
    reference_fields::render_entry_references(app, ui, &mut field_responses);
    crate::gui::programme_fields::render_entry(app, ui, &mut field_responses);
    manual_time_view::render_station(app, ui, &mut field_responses);
    // IOTA, stan i QSL via w siatce „etykieta | pole”: długie etykiety DE/IT („Bundesstaat /
    // Provinz”) nie wypychają pól poza szerokość panelu.
    egui::Grid::new("qso_refs_grid")
        .num_columns(2)
        .spacing([SPACE_MD, SPACE_SM])
        .show(ui, |ui| {
            let visible = app.config.entry_fields;
            let shown = |ui: &egui::Ui, enabled, value: &str, id: &str| {
                reference_fields::is_shown(ui, enabled, value, egui::Id::new(id))
            };
            if shown(ui, visible.iota, &app.entry.iota, "qso_entry_iota") {
                ui.label(format!("🌴 {}:", tr(key::QSO_IOTA, lang)));
                ui.horizontal(|ui| {
                    let iota_resp = a11y::named(
                        ui.add(
                            egui::TextEdit::singleline(&mut app.entry.iota)
                                .id(egui::Id::new("qso_entry_iota"))
                                .desired_width(110.0)
                                .hint_text("EU-001"),
                        ),
                        tr(key::QSO_IOTA, lang),
                    );
                    if iota_resp.changed() {
                        app.entry.iota = app.entry.iota.to_uppercase();
                    }
                    if a11y::named(
                        side_button(ui, "🔍"),
                        tr(key::QSO_BROWSE_IOTA_TOOLTIP, lang),
                    )
                    .on_hover_text(tr(key::QSO_BROWSE_IOTA_TOOLTIP, lang))
                    .clicked()
                    {
                        app.gui.dialogs.iota_dialog.open();
                    }
                    field_responses.push(iota_resp.clone());
                });
                ui.end_row();
            }

            if shown(ui, visible.state, &app.entry.state, "qso_entry_state") {
                ui.label(format!("🗺 {}:", tr(key::QSO_STATE, lang)));
                ui.horizontal(|ui| {
                    let st_resp = a11y::named(
                        ui.add(
                            egui::TextEdit::singleline(&mut app.entry.state)
                                .id(egui::Id::new("qso_entry_state"))
                                .desired_width(110.0)
                                .hint_text("CA"),
                        ),
                        tr(key::QSO_STATE, lang),
                    );
                    if st_resp.changed() {
                        app.entry.state = app.entry.state.to_uppercase();
                    }
                    if a11y::named(
                        side_button(ui, "🔍"),
                        tr(key::QSO_BROWSE_STATES_TOOLTIP, lang),
                    )
                    .on_hover_text(tr(key::QSO_BROWSE_STATES_TOOLTIP, lang))
                    .clicked()
                    {
                        app.gui.dialogs.states_dialog.open();
                    }
                    field_responses.push(st_resp.clone());
                });
                ui.end_row();
            }

            ui.label(format!("📋 {}:", tr(key::QSO_QSL_VIA, lang)));
            ui.horizontal(|ui| {
                let mgr_resp = a11y::named(
                    ui.add(
                        egui::TextEdit::singleline(&mut app.entry.qsl_manager)
                            .id(egui::Id::new("qso_entry_qsl_via"))
                            .desired_width(110.0)
                            .hint_text(tr(key::QSO_QSL_MANAGER_HINT, lang)),
                    ),
                    tr(key::QSO_QSL_VIA, lang),
                );
                if mgr_resp.changed() {
                    app.entry.qsl_manager = app.entry.qsl_manager.to_uppercase();
                }
                if a11y::named(
                    side_button(ui, "🔍"),
                    tr(key::QSO_SEARCH_MANAGER_TOOLTIP, lang),
                )
                .on_hover_text(tr(key::QSO_SEARCH_MANAGER_TOOLTIP, lang))
                .clicked()
                {
                    let call = app.entry.callsign.clone();
                    app.gui.dialogs.qsl_manager_dialog.open_for_call(&call);
                }
                field_responses.push(mgr_resp.clone());
            });
            ui.end_row();

            // Podgląd managera i zdjęcie w osobnym wierszu siatki (nie wypychają pola QSL).
            ui.label("");
            ui.horizontal(|ui| {
                if let Some(ref mgr_rec) = app.entry.lookup.qsl_manager_record {
                    ui.colored_label(palette.success, format!("✔ Mgr: {}", mgr_rec.manager));
                }
                if side_button(ui, tr(key::QSO_BTN_PHOTO, lang))
                    .on_hover_text(tr(key::QSO_SHOW_PHOTO_TOOLTIP, lang))
                    .clicked()
                {
                    let call = app.entry.callsign.clone();
                    let photo_url = app.gui.dialogs.photo_viewer_dialog.photo_url.clone();
                    app.gui.dialogs.photo_viewer_dialog.open(&call, photo_url);
                }
                let fields = format!("⚙ {}", tr(key::QSO_FIELDS_BUTTON, lang));
                if a11y::named(side_button(ui, fields), tr(key::QSO_FIELDS_TITLE, lang))
                    .on_hover_text(tr(key::QSO_FIELDS_HINT, lang))
                    .clicked()
                {
                    app.gui.windows.show_entry_fields = true;
                }
            });
            ui.end_row();
        });

    // 6. Komentarz i nagrywanie audio łączności
    ui.horizontal(|ui| {
        let comment_label = ui.label(tr(key::QSO_COMMENT, lang));
        let comment_resp = a11y::labelled(
            ui.add(
                egui::TextEdit::singleline(&mut app.entry.comment)
                    .id(egui::Id::new("qso_entry_comment"))
                    .desired_width((ui.available_width() - COMMENT_BUTTON_RESERVE).max(60.0)),
            ),
            &comment_label,
        );

        let is_rec = crate::media::audio_recorder::AudioRecorder::is_recording();
        if is_rec {
            if side_button(
                ui,
                egui::RichText::new(format!("⏹ {}", tr(key::QSO_REC_STOP, lang)))
                    .color(palette.text_primary)
                    .strong(),
            )
            .on_hover_text(tr(key::QSO_STOP_RECORDING_TOOLTIP, lang))
            .clicked()
                && let Err(e) = crate::media::audio_recorder::AudioRecorder::stop_recording()
            {
                log::warn!("Failed to stop audio recording: {e}");
                app.gui
                    .chrome
                    .push_status_toast(crate::gui::state::ToastSeverity::Error, e.to_string());
            }
        } else if a11y::named(
            side_button(
                ui,
                egui::RichText::new("● REC").color(palette.danger).strong(),
            ),
            tr(key::QSO_START_RECORDING_TOOLTIP, lang),
        )
        .on_hover_text(tr(key::QSO_START_RECORDING_TOOLTIP, lang))
        .clicked()
            && let Err(e) =
                crate::media::audio_recorder::AudioRecorder::start_recording(&app.recordings_dir())
        {
            log::warn!("Failed to start audio recording: {e}");
            app.gui
                .chrome
                .push_status_toast(crate::gui::state::ToastSeverity::Error, e.to_string());
        }
        field_responses.push(comment_resp.clone());
    });

    ui.add_space(SPACE_MD);

    manual_time_view::render_bar(app, ui);

    // 7. Przyciski Zapisz / Wyczyść (Enter=Zapisz, Esc=Wyczyść z pól formularza).
    // Równe połowy szerokości: długie etykiety PL/FR nie są ucinane.
    let avail = ui.available_width();
    let half = ((avail - ui.spacing().item_spacing.x) / 2.0).max(90.0);
    let save_text = format!("💾 {}", tr(key::QSO_SAVE, lang));
    let clear_text = tr(key::QSO_CLEAR, lang);
    let text_width = |ui: &egui::Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(
                text.to_owned(),
                egui::TextStyle::Button.resolve(ui.style()),
                palette.text_primary,
            )
            .size()
            .x
            + ui.spacing().button_padding.x * 2.0
            + BUTTON_WIDTH_MARGIN
    };
    // Gdy któraś etykieta nie mieści się w połowie szerokości, przyciski układają się
    // jeden pod drugim (pełna szerokość) zamiast wychodzić poza panel.
    let stacked = text_width(ui, &save_text) > half || text_width(ui, clear_text) > half;
    let (save_clicked, clear_clicked) = if stacked {
        ui.vertical(|ui| {
            let save = ui
                .add_sized([avail, 30.0], primary_button(&palette, save_text))
                .clicked();
            let clear = ui
                .add_sized([avail, 30.0], secondary_button(&palette, clear_text))
                .clicked();
            (save, clear)
        })
        .inner
    } else {
        ui.horizontal(|ui| {
            let save = ui
                .add_sized([half, 30.0], primary_button(&palette, save_text))
                .clicked();
            let clear = ui
                .add_sized([half, 30.0], secondary_button(&palette, clear_text))
                .clicked();
            (save, clear)
        })
        .inner
    };
    if save_clicked {
        app.save_qso();
    }
    if clear_clicked {
        app.clear_qso_form();
    }

    handle_form_keys(app, ui, &field_responses, popup_open_at_start);

    // ── Strefa dynamiczna ──────────────────────────────────────────────────────────
    // Wszystko poniżej może zmieniać wysokość (podpowiedzi, odznaki, propagacja), ale
    // leży pod polami wpisu, więc nie przesuwa ich pod kursorem ani nie wstrzykuje
    // dodatkowych stopów `Tab` między Znak a RST.
    ui.add_space(SPACE_MD);
    ui.horizontal(|ui| {
        if side_button(ui, egui::RichText::new("🔍 QRZ").strong())
            .on_hover_text(tr(key::QSO_FETCH_QRZ_TOOLTIP, lang))
            .clicked()
        {
            app.lookup_active_callsign_online();
        }
        if app.digital.fldigi.reading.connected {
            crate::gui::fldigi_panel::fetch_button(app, ui);
        }
    });

    app.render_call_suggestions(ui, usize::MAX);
    app.render_worked_panel(ui);
    // Badges informacji o kraju DXCC, prefiksie WPX i dyplomach
    ui.horizontal_wrapped(|ui| {
        if let Some(ref info) = app.entry.active_prefix_info {
            ui.colored_label(
                palette.accent,
                format!("📍 {} ({})", info.country, info.wpx_prefix),
            );
            ui.colored_label(
                palette.accent_alt,
                Msg::new(key::QSO_ZONES_CQ_ITU)
                    .arg("cqz", info.cqz)
                    .arg("ituz", info.ituz)
                    .text(lang),
            );

            if let Some(ref dist) = app.entry.lookup.polish_district {
                ui.colored_label(
                    palette.success,
                    Msg::new(key::QSO_PZK_DISTRICT_LABEL)
                        .arg("district", dist.district)
                        .text(lang),
                );
            }
            if app.entry.active_distance_km > 0.0 {
                ui.colored_label(
                    palette.text_primary,
                    format!(
                        "⌖ {} | {:.0}°",
                        app.active_distance_display(),
                        app.entry.active_bearing_deg
                    ),
                );
                if side_small_button(
                    ui,
                    Msg::new(key::QSO_ROTATE_BEARING)
                        .arg("bearing", format!("{:.0}", app.entry.active_bearing_deg))
                        .text(lang),
                )
                .on_hover_text(tr(key::QSO_ROTOR_TOOLTIP, lang))
                .clicked()
                {
                    app.rotate_antenna_to(app.entry.active_bearing_deg as f32);
                }
            }
        }
    });
    // Kluby krótkofalarskie (SP-OTC, PGA, SKCC, CWOPS, FOC)
    if !app.entry.lookup.clubs.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for club in &app.entry.lookup.clubs {
                let col = match club.code.as_ref() {
                    "SP-OTC" => palette.danger,
                    "SPCWC" => palette.accent,
                    "CWOPS" => palette.warning,
                    "FOC" => palette.accent_alt,
                    _ => palette.info,
                };
                let text = match club.number.as_deref() {
                    Some(num) => format!("🎖 {} {}", club.code, num),
                    None => format!("🎖 {}", club.code),
                };
                ui.colored_label(col, egui::RichText::new(text).strong())
                    .on_hover_text(&*club.name);
            }
        });
    }

    // Prognoza propagacji HF w czasie rzeczywistym; zaległego QSO nie dotyczy.
    if app.entry.manual.is_none()
        && let Some(ref prop) = app.entry.active_propagation
    {
        ui.horizontal_wrapped(|ui| {
            let prop_color = match prop.status {
                crate::core::propagation::BandOpeningStatus::Open => palette.success,
                crate::core::propagation::BandOpeningStatus::Marginal => palette.warning,
                crate::core::propagation::BandOpeningStatus::Closed => palette.danger,
            };
            let text = Msg::new(key::QSO_PROPAGATION_SUMMARY)
                .arg("rel", prop.reliability_pct)
                .arg("signal", &prop.signal_s_units)
                .arg(
                    "layer",
                    crate::gui::operator_assistant::layer_label(&prop.layer, lang),
                )
                .arg("muf", format!("{:.1}", prop.muf_mhz))
                .text(lang);
            ui.colored_label(prop_color, egui::RichText::new(text).strong())
                .on_hover_text(format!(
                    "HF VOACAP-lite:\nREL: {}%\nS-Meter: {}\n{}: {}\nMUF: {:.1} MHz\nLUF: {:.1} MHz\nFOT/OWF: {:.1} MHz\n{}: {}",
                    prop.reliability_pct,
                    prop.signal_s_units,
                    tr(key::PROP_LAYER, lang),
                    crate::gui::operator_assistant::layer_label(&prop.layer, lang),
                    prop.muf_mhz,
                    prop.luf_mhz,
                    prop.fot_mhz,
                    tr(key::ASSISTANT_COL_STATUS, lang),
                    crate::gui::operator_assistant::band_status_label(prop.status, lang)
                ));
        });
    }
    // Status dyplomowy (ATNO / New Band / Worked B4 / WAZ / WAS / WAC / IOTA / PGA)
    if let Some(ref award_st) = app.entry.active_award_status {
        ui.horizontal_wrapped(|ui| {
            if award_st.is_worked_b4 {
                ui.label(
                    egui::RichText::new(format!("⚠ {}", tr(key::QSO_BADGE_WORKED_BEFORE, lang)))
                        .color(palette.warning)
                        .strong(),
                );
            } else {
                if award_st.is_new_dxcc {
                    ui.label(
                        egui::RichText::new(format!("⭐ {}", tr(key::QSO_BADGE_NEW_DXCC, lang)))
                            .color(palette.multiplier)
                            .strong(),
                    );
                }
                if award_st.is_new_band {
                    ui.label(
                        egui::RichText::new(format!("✨ {}", tr(key::QSO_BADGE_NEW_BAND, lang)))
                            .color(palette.success)
                            .strong(),
                    );
                }
                if award_st.is_new_mode {
                    ui.label(
                        egui::RichText::new(format!("🔹 {}", tr(key::QSO_BADGE_NEW_MODE, lang)))
                            .color(palette.accent)
                            .strong(),
                    );
                }
                if award_st.is_new_waz {
                    ui.label(
                        egui::RichText::new(format!("🌐 {}", tr(key::QSO_BADGE_NEW_WAZ, lang)))
                            .color(palette.accent_alt)
                            .strong(),
                    );
                }
                if award_st.is_new_was {
                    ui.label(
                        egui::RichText::new(format!("📍 {}", tr(key::QSO_BADGE_NEW_WAS, lang)))
                            .color(palette.series(4))
                            .strong(),
                    );
                }
                if award_st.is_new_wac {
                    ui.label(
                        egui::RichText::new(format!("🌍 {}", tr(key::QSO_BADGE_NEW_WAC, lang)))
                            .color(palette.warning)
                            .strong(),
                    );
                }
                if award_st.is_new_iota {
                    ui.label(
                        egui::RichText::new(format!("🌴 {}", tr(key::QSO_BADGE_NEW_IOTA, lang)))
                            .color(palette.series(5))
                            .strong(),
                    );
                }
                if award_st.is_new_pga {
                    ui.label(
                        egui::RichText::new(tr(key::QSO_NEW_PGA_GMINA, lang))
                            .color(palette.success)
                            .strong(),
                    );
                }
            }
        });
    }
    // Podgląd nazwy gminy PGA jeśli kod jest wpisany
    if !app.entry.pga.is_empty()
        && let Some(gmina) = crate::core::pga::find_by_code(&app.entry.pga)
    {
        ui.label(
            egui::RichText::new(
                Msg::new(key::QSO_GMINA_PREVIEW)
                    .arg("name", gmina.name)
                    .arg("powiat", gmina.powiat)
                    .text(lang),
            )
            .small()
            .color(palette.success),
        );
    }

    // Szybkie sterowanie rotatorem antenowym (SP / LP)
    if app.entry.active_bearing_deg >= 0.0 && app.entry.active_distance_km > 0.0 {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("{}:", tr(key::GEO_AZIMUTH, lang)))
                    .small()
                    .color(palette.text_muted),
            );
            if side_button(
                ui,
                egui::RichText::new(format!("⌖ SP ({:.0}°)", app.entry.active_bearing_deg))
                    .small()
                    .strong(),
            )
            .clicked()
            {
                app.turn_rotor_short_path();
            }
            if side_button(
                ui,
                egui::RichText::new(format!(
                    "🔄 LP ({:.0}°)",
                    (app.entry.active_bearing_deg + 180.0) % 360.0
                ))
                .small(),
            )
            .clicked()
            {
                app.turn_rotor_long_path();
            }
        });
    }

    // 8. Sekcja Poprzednich Łączności (Worked Before / B4) z wpisywaną stacją
    if !app.entry.past_qsos_for_active_call.is_empty() {
        ui.add_space(8.0);
        ui.separator();
        ui.label(
            egui::RichText::new(format!(
                "📜 {} ({})",
                tr(key::QSO_WORKED_BEFORE, lang),
                app.entry.past_qsos_for_active_call.len()
            ))
            .strong()
            .size(12.0)
            .color(palette.warning),
        );

        egui::ScrollArea::vertical()
            .max_height(80.0)
            .show(ui, |ui| {
                egui::Grid::new("b4_grid")
                    .striped(true)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        for prev in &app.entry.past_qsos_for_active_call {
                            let is_dupe = app.entry.is_same_slot(prev);
                            let color = if is_dupe {
                                palette.dupe
                            } else {
                                palette.text_muted
                            };

                            ui.label(egui::RichText::new(&prev.qso_date).color(color).size(11.0));
                            ui.label(
                                egui::RichText::new(&prev.band)
                                    .strong()
                                    .color(color)
                                    .size(11.0),
                            );
                            ui.label(egui::RichText::new(&prev.mode).color(color).size(11.0));
                            ui.label(
                                egui::RichText::new(format!("{}/{}", prev.rst_sent, prev.rst_rcvd))
                                    .size(11.0),
                            );
                            if is_dupe {
                                ui.colored_label(palette.dupe, "DUPE!");
                            } else {
                                ui.label("");
                            }
                            ui.end_row();
                        }
                    });
            });
    }
}

/// Przycisk poboczny formularza: klikalny myszą, ale poza ścieżką `Tab`.
/// W egui 0.36.2 `Sense::click()` = `CLICK | FOCUSABLE`; samo `Sense::CLICK` nie
/// rejestruje widgetu jako fokusowalnego, więc `Tab` omija przycisk.
fn side_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Button::new(text).sense(egui::Sense::CLICK))
}

/// Mały przycisk poboczny (jak [`side_button`], ale w rozmiarze `small`).
fn side_small_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Button::new(text).small().sense(egui::Sense::CLICK))
}

/// `Enter` w jednowierszowym polu formularza zapisuje QSO; `Esc` czyści formularz.
///
/// Jednowierszowe `TextEdit` oddaje fokus przy `Enter` oraz przy `Esc` (egui czyści
/// fokus na początku klatki), dlatego sprawdzamy `lost_focus()`, nie `has_focus()`.
///
/// `Enter` ma te same bramki co `Esc` (audyt HIGH-03): otwarta lista podpowiedzi, okno
/// modalne albo widoczne okno zawodów (które ma własny `Enter`/ESM) blokują zapis.
///
/// Pierwsze pole `fields` to pole znaku: `Enter` w nim wykonuje polecenie, jeśli wpis nim jest.
pub(crate) fn handle_form_keys(
    app: &mut SpLogApp,
    ui: &egui::Ui,
    fields: &[egui::Response],
    popup_open_at_start: bool,
) {
    let (enter, esc) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });

    // Enter zapisuje, gdy nie ma popupu ani okna modalnego, a fokus nie jest w oknie Contest.
    // Sama widoczność kafelka Contest nie blokuje zapisu (re-audyt NEW-MED-01): kafelek bywa
    // nieaktywną kartą, leży w innym splicie, a w Mini HUD nie jest w ogóle rysowany.
    let form_keys_allowed = !popup_open_at_start
        && !app.is_modal_context_open(ui.ctx())
        && app.determine_active_focus_context(ui.ctx())
            != crate::gui::shortcuts::ActiveFocusContext::ContestQsoEntry;

    if enter
        && form_keys_allowed
        && let Some((index, field)) = fields.iter().enumerate().find(|(_, r)| r.lost_focus())
    {
        if app.entry_enter(index == 0) {
            field.request_focus();
            return;
        }
        app.save_qso();
        // Udany zapis sam prosi o fokus na znaku; przy błędzie walidacji formularz
        // zostaje nienaruszony, a fokus wraca do pola, w którym wciśnięto Enter.
        if !app.entry.focus_callsign_requested {
            field.request_focus();
        }
        return;
    }

    if esc
        && !popup_open_at_start
        && fields.iter().any(|r| r.has_focus() || r.lost_focus())
        && app.main_qso_escape_allowed(ui.ctx())
    {
        app.entry.clear();
    }
}

/// Lista gmin, gdy wpisany fragment kodu albo nazwa QTH pasuje do kilku.
fn render_pga_choice(app: &mut SpLogApp, ui: &mut egui::Ui) {
    const SHOWN: usize = 40;
    let typed = app.entry.pga.trim();
    let query = if typed.is_empty() {
        app.entry.qth.trim()
    } else {
        typed
    };
    if query.chars().count() < 2 || crate::core::pga::find_by_code(typed).is_some() {
        return;
    }
    let found = crate::core::pga::search_pga(query);
    if found.is_empty() {
        return;
    }
    let lang = app.gui.appearance.language;
    let title = Msg::new(key::QSO_PGA_CHOOSE)
        .arg("count", found.len())
        .text(lang);
    let mut chosen = None;
    let list = egui::ComboBox::from_id_salt("qso_entry_pga_choice")
        .selected_text(title.as_str())
        .show_ui(ui, |ui| {
            for gmina in found.iter().take(SHOWN) {
                let label = format!("{} {} ({})", gmina.code, gmina.name, gmina.powiat);
                if ui.selectable_label(false, label).clicked() {
                    chosen = Some(gmina.code);
                }
            }
        });
    a11y::named(list.response, &title);
    if let Some(code) = chosen {
        app.entry.pga = code.to_string();
        app.entry.lookup.pga_suggested.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_buttons_are_clickable_but_outside_tab_order() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let normal = ui.button("normal");
            assert!(
                normal.sense.is_focusable(),
                "zwykły przycisk jest na ścieżce Tab"
            );

            for response in [side_button(ui, "side"), side_small_button(ui, "small")] {
                assert!(
                    response.sense.senses_click(),
                    "przycisk nadal reaguje na klik"
                );
                assert!(
                    !response.sense.is_focusable(),
                    "przycisk poboczny nie może być fokusowalny (Tab)"
                );
            }
        });
        output.textures_delta.clear();
    }
}
