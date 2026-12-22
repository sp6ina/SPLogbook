// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::contest_rules::{RULES, detect_duplicate, find_rule};
use crate::core::contest_stats::{
    MultKind, MultMatrix, RateStats, compute_mult_matrix, compute_rate,
};
use crate::core::exchange::{
    ExchangeField, ExchangeIssue, ParsedExchange, apply_to_qso, fields_from_format_string,
    parse_exchange,
};
use crate::core::i18n::{Msg, key, tr};
use crate::core::ingest::{IngestError, QsoOrigin};
use crate::core::qso::QsoRecord;
use crate::core::station::CustomContest;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::state::Tile;
use crate::gui::theme::{ThemeExt, primary_button};

use eframe::egui;

pub fn render_custom_contest_editor(app: &mut SpLogApp, ctx: &egui::Context) {
    let mut open = app.contest.show_custom_editor;
    if !open {
        return;
    }
    let lang = app.gui.appearance.language;

    egui::Window::new(tr(key::CONTEST_CUSTOM_EDITOR_TITLE, lang))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.heading(tr(key::CONTEST_YOUR_CONTESTS, lang));
                    let mut to_delete = None;
                    for (i, contest) in app.config.custom_contests.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(&contest.name);
                            if ui.button(tr(key::BTN_EDIT, lang)).clicked() {
                                app.contest.custom_edit_idx = Some(i);
                                app.contest.custom_draft = contest.clone();
                            }
                            if ui.button(tr(key::BTN_DELETE, lang)).clicked() {
                                to_delete = Some(i);
                            }
                        });
                    }
                    if let Some(i) = to_delete {
                        let edited_removed = app.contest.custom_edit_idx == Some(i);
                        app.contest.custom_edit_idx = remove_custom_contest(
                            &mut app.config.custom_contests,
                            app.contest.custom_edit_idx,
                            i,
                        );
                        if edited_removed {
                            app.contest.custom_draft = CustomContest::default();
                        }
                        app.save_station_config();
                    }
                    if ui
                        .button(tr(key::CONTEST_NEW_CUSTOM_CONTEST, lang))
                        .clicked()
                    {
                        app.contest.custom_edit_idx = None;
                        app.contest.custom_draft = CustomContest::default();
                    }
                });

                ui.separator();

                ui.vertical(|ui| {
                    ui.heading(if app.contest.custom_edit_idx.is_some() {
                        tr(key::CONTEST_EDITING, lang)
                    } else {
                        tr(key::CONTEST_NEW, lang)
                    });

                    ui.horizontal(|ui| {
                        ui.label(tr(key::CONTEST_NAME_LABEL, lang));
                        a11y::named(
                            ui.text_edit_singleline(&mut app.contest.custom_draft.name),
                            tr(key::CONTEST_NAME_LABEL, lang),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(key::CONTEST_EXCHANGE_LABEL, lang));
                        a11y::named(
                            ui.text_edit_singleline(&mut app.contest.custom_draft.exchange_format),
                            tr(key::CONTEST_EXCHANGE_LABEL, lang),
                        );
                    });

                    // Etykieta jako tekst suwaka: egui wiąże ją wtedy także z polem wartości
                    // (AccessKit, `v1.5.0` #8) — jak suwak WPM w terminalu CW.
                    ui.add(
                        egui::Slider::new(&mut app.contest.custom_draft.points_per_qso, 1..=20)
                            .text(tr(key::CONTEST_POINTS_PER_QSO_LABEL, lang)),
                    );

                    ui.label(tr(key::CONTEST_BANDS_LABEL, lang));
                    let all_bands = [
                        "160m", "80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "2m",
                        "70cm",
                    ];
                    ui.horizontal_wrapped(|ui| {
                        for band in all_bands {
                            let mut has_band =
                                app.contest.custom_draft.bands.contains(&band.to_string());
                            if ui.checkbox(&mut has_band, band).changed() {
                                if has_band {
                                    app.contest.custom_draft.bands.push(band.to_string());
                                } else {
                                    app.contest.custom_draft.bands.retain(|x| x != band);
                                }
                            }
                        }
                    });

                    ui.label(tr(key::CONTEST_DESCRIPTION_LABEL, lang));
                    a11y::named(
                        ui.text_edit_multiline(&mut app.contest.custom_draft.description),
                        tr(key::CONTEST_DESCRIPTION_LABEL, lang),
                    );

                    if ui.button(tr(key::BTN_SAVE, lang)).clicked()
                        && !app.contest.custom_draft.name.is_empty()
                    {
                        save_custom_contest_draft(
                            &mut app.config.custom_contests,
                            app.contest.custom_edit_idx,
                            app.contest.custom_draft.clone(),
                        );
                        app.contest.custom_edit_idx = None;
                        app.contest.custom_draft = CustomContest::default();
                        app.save_station_config();
                    }
                });
            });
        });

    app.contest.show_custom_editor = open;
}

/// Usuwa własne zawody `index` i zwraca skorygowany indeks edycji (H-08): edycja usuniętego
/// wpisu się kończy, a wpis za nim przesuwa się o jedno miejsce w górę razem z edycją.
/// Indeks spoza listy niczego nie usuwa.
pub fn remove_custom_contest(
    contests: &mut Vec<CustomContest>,
    edit_idx: Option<usize>,
    index: usize,
) -> Option<usize> {
    if index >= contests.len() {
        return edit_idx;
    }
    contests.remove(index);
    match edit_idx {
        Some(edited) if edited == index => None,
        Some(edited) if edited > index => Some(edited - 1),
        other => other,
    }
}

/// Zapisuje szkic: nadpisuje edytowany wpis, a gdy go już nie ma — dodaje nowy (H-08).
pub fn save_custom_contest_draft(
    contests: &mut Vec<CustomContest>,
    edit_idx: Option<usize>,
    draft: CustomContest,
) {
    match edit_idx.and_then(|index| contests.get_mut(index)) {
        Some(slot) => *slot = draft,
        None => contests.push(draft),
    }
}

pub fn render_contest_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let lang = app.gui.appearance.language;
    let window = egui::Window::new(tr(key::CONTEST_WINDOW_TITLE, lang))
        .id(egui::Id::new("splogbook_contest_window"))
        .default_size([800.0, 600.0]);
    app.show_module_window(ctx, Tile::Contest, window, render_contest_body);
}

/// Treść modułu kontestu: okno albo kafelek pulpitu.
pub fn render_contest_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mut close_req = false;
    let mut export_clicked = false;
    let mut reset_clicked = false;
    let mut save_clicked = false;
    let mut session_action = SessionAction::None;
    let mut macro_clicked: Option<usize> = None;
    let mut spot_fill_target: Option<crate::cluster::telnet::DxSpot> = None;

    // Is it a custom contest?
    let mut is_custom = false;
    let mut custom_idx = None;
    if let Some(idx) = app
        .config
        .custom_contests
        .iter()
        .position(|c| c.name == app.contest.name)
    {
        is_custom = true;
        custom_idx = Some(idx);
    }

    // Uporządkowane pola wymiany dla aktualnie wybranego kontestu.
    let exchange_fields: Option<Vec<ExchangeField>> = if let Some(idx) = custom_idx {
        Some(fields_from_format_string(
            &app.config.custom_contests[idx].exchange_format,
        ))
    } else {
        // D4: w SP DX wymiana odbierana zależy od kraju operatora (SP odbiera numer, DX województwo).
        let own_is_sp = crate::core::contest_rules::own_station_is_sp(
            &app.config.station.callsign,
            app.services
                .prefix_matcher
                .lookup(&app.config.station.callsign)
                .map(|m| m.dxcc),
        );
        find_rule(&app.contest.name)
            .map(|rule| crate::core::contest_rules::received_exchange_fields(rule, own_is_sp))
    };
    let exchange_hint = exchange_fields
        .as_ref()
        .map(|f| {
            f.iter()
                .map(|e| exchange_field_label(*e, lang).to_string())
                .collect::<Vec<_>>()
                .join(" + ")
        })
        .unwrap_or_default();

    let my_dxcc: u32 = app
        .services
        .prefix_matcher
        .lookup(&app.config.station.callsign)
        .and_then(|m| if m.dxcc > 0 { Some(m.dxcc) } else { None })
        .unwrap_or(269);
    let my_cqzone = app.config.station.cq_zone as u8;

    // Rodzaj mnożnika i pasma dla macierzy mnożników.
    let (mult_kind, rule_bands): (MultKind, Vec<String>) = if let Some(idx) = custom_idx {
        (
            MultKind::Dxcc,
            app.config.custom_contests[idx].bands.clone(),
        )
    } else if let Some(rule) = find_rule(&app.contest.name) {
        (
            rule.mult_kind,
            rule.bands
                .iter()
                .map(std::string::ToString::to_string)
                .collect(),
        )
    } else {
        (MultKind::None, vec![])
    };

    let current_key = crate::gui::state::contest::ContestCacheKey {
        profile_id: app.config.active_profile_id.clone(),
        log_identity: app.active_journal.id.clone(),
        log_revision: app.log_view.log_revision,
        journal_qso_count: app.journal_len(),
        contest_name: app.contest.name.clone(),
        custom_contests_len: app.config.custom_contests.len(),
        my_dxcc,
        my_cqzone,
        my_itu_zone: app.config.station.itu_zone,
        session: app
            .contest
            .session
            .as_ref()
            .map(|s| (s.contest_id.clone(), s.started_at, s.ended_at)),
    };

    let cache_hit = app.contest.cache.key.as_ref() == Some(&current_key);
    if !cache_hit {
        // Wynik obejmuje wyłącznie QSO sesji zawodów, nie cały dziennik: kandydaci z okna
        // `chrono_utc` sesji przez pulę RO (`v1.5.0` #5), potem dokładny filtr sesji.
        let mut session_qsos = match app.contest.session.as_ref() {
            Some(session) => {
                let (from, to) = session.chrono_window();
                let journal = app.active_journal.id.clone();
                let candidates = app
                    .services
                    .db
                    .read_blocking(move |db| db.qsos_in_chrono_window(&journal, from, to))
                    .unwrap_or_else(|e| {
                        log::warn!("contest session QSOs could not be read: {e}");
                        Vec::new()
                    });
                session.qsos(&candidates)
            }
            None => Vec::new(),
        };
        // Tempo i kontrola duplikatów zakładają kolejność od najnowszego QSO.
        session_qsos
            .sort_by_key(|q| std::cmp::Reverse(crate::core::database::schema::chrono_key(q)));

        let scoreboard = app.contest_score(&session_qsos, my_dxcc, my_cqzone);

        let mult_matrix = if mult_kind != MultKind::None && !rule_bands.is_empty() {
            let band_refs: Vec<&str> = rule_bands.iter().map(std::string::String::as_str).collect();
            compute_mult_matrix(mult_kind, &band_refs, &session_qsos)
        } else {
            MultMatrix::default()
        };

        let mut bands = std::collections::HashMap::new();
        for qso in &session_qsos {
            *bands.entry(qso.band.clone()).or_insert(0) += 1;
        }
        let mut band_vec: Vec<_> = bands.into_iter().collect();
        band_vec.sort_by_key(|a| std::cmp::Reverse(a.1));

        app.contest.cache.scoreboard = scoreboard;
        app.contest.cache.mult_matrix = mult_matrix;
        app.contest.cache.band_breakdown = band_vec;
        app.contest.cache.session_qsos = session_qsos;
        app.contest.cache.key = Some(current_key);
    }

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    if !cache_hit || app.contest.cache.rate_cached_at_sec != now_secs {
        let rows = &app.contest.cache.session_qsos;
        let window = crate::core::contest_stats::rate_window_len(rows, now_secs);
        app.contest.cache.rate = compute_rate(rows.get(..window).unwrap_or(rows), now_secs);
        app.contest.cache.rate_cached_at_sec = now_secs;
    }

    let scoreboard = app.contest.cache.scoreboard;
    let rate = app.contest.cache.rate.clone();
    let pts = scoreboard.points;
    let mults = scoreboard.mults;
    let total = scoreboard.total;
    let unknown_contest_rule = !is_custom && find_rule(&app.contest.name).is_none();
    let unverified_contest_rule = !is_custom
        && !unknown_contest_rule
        && !crate::core::contest_rules::score_rule_verified(&app.contest.name);

    // Prognoza wyniku: obecny wynik + tempo z ostatniej godziny × średnia punktów × mnożniki.
    let avg_points_per_qso = if scoreboard.qsos > 0 {
        pts as f64 / scoreboard.qsos as f64
    } else {
        0.0
    };
    let projected_1h =
        total as f64 + rate.rate_60m() as f64 * avg_points_per_qso * mults.max(1) as f64;

    let palette = ui.palette();
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(tr(key::CONTEST_SELECT, lang));
            a11y::named(
                egui::ComboBox::from_id_salt("contest_type")
                    .selected_text(&app.contest.name)
                    .show_ui(ui, |ui| {
                        for rule in RULES {
                            ui.selectable_value(
                                &mut app.contest.name,
                                rule.name.to_string(),
                                rule.name,
                            );
                        }
                        if !app.config.custom_contests.is_empty() {
                            ui.separator();
                            for contest in &app.config.custom_contests {
                                ui.selectable_value(
                                    &mut app.contest.name,
                                    contest.name.clone(),
                                    contest.name.clone(),
                                );
                            }
                        }
                    })
                    .response,
                tr(key::CONTEST_SELECT, lang),
            );

            if ui.button(tr(key::CONTEST_ADD_CUSTOM, lang)).clicked() {
                app.contest.show_custom_editor = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::gui::user_manual::help_button(app, ui, "contest");
            });
        });

        if unknown_contest_rule {
            ui.colored_label(palette.danger, tr(key::CONTEST_UNKNOWN_RULES_WARNING, lang));
        } else if unverified_contest_rule {
            ui.colored_label(
                palette.warning,
                tr(key::CONTEST_UNVERIFIED_RULES_WARNING, lang),
            );
        }

        session_action = render_session_bar(app, ui, lang);

        ui.separator();

        ui.columns(3, |cols| {
            cols[0].group(|ui| {
                ui.label(
                    egui::RichText::new(tr(key::CONTEST_CURRENT_RESULTS, lang))
                        .strong()
                        .color(palette.warning),
                );
                ui.label(format!(
                    "{} {}",
                    tr(key::CONTEST_QSO_COUNT, lang),
                    scoreboard.qsos
                ));
                ui.label(format!(
                    "{} {}",
                    tr(key::CONTEST_QSO_POINTS, lang),
                    scoreboard.points
                ));
                ui.label(format!(
                    "{} {}",
                    tr(key::CONTEST_MULTIPLIERS, lang),
                    scoreboard.mults
                ));
                ui.separator();
                if unverified_contest_rule {
                    ui.label(
                        egui::RichText::new(format!("{}: —", tr(key::CONTEST_FINAL_SCORE, lang)))
                            .size(16.0)
                            .strong()
                            .color(palette.text_muted),
                    );
                } else {
                    ui.label(
                        egui::RichText::new(format!(
                            "{}: {}",
                            tr(key::CONTEST_FINAL_SCORE, lang),
                            scoreboard.total
                        ))
                        .size(16.0)
                        .strong()
                        .color(palette.success),
                    );
                }
            });

            cols[1].group(|ui| {
                ui.label(
                    egui::RichText::new(tr(key::CONTEST_BAND_STATS, lang))
                        .strong()
                        .color(palette.accent),
                );
                egui::ScrollArea::vertical()
                    .id_salt("band_stats")
                    .max_height(80.0)
                    .show(ui, |ui| {
                        for (band, count) in &app.contest.cache.band_breakdown {
                            ui.label(format!(
                                "{} {}: {} QSOs",
                                tr(key::CONTEST_BAND_HEADER, lang),
                                band,
                                count
                            ));
                        }
                    });
            });

            cols[2].group(|ui| {
                ui.label(
                    egui::RichText::new(tr(key::CONTEST_RATE, lang))
                        .strong()
                        .color(palette.accent),
                );
                ui.label(format!("1m:  {} QSO/h", rate.rate_1m()));
                ui.label(format!("5m:  {} QSO/h", rate.rate_5m()));
                ui.label(format!("10m: {} QSO/h", rate.rate_10m()));
                ui.label(format!("60m: {} QSO/h", rate.rate_60m()));
                ui.label(
                    egui::RichText::new(format!(
                        "{}: {:.0}",
                        tr(key::CONTEST_PROJECTED_1H, lang),
                        projected_1h
                    ))
                    .color(palette.success),
                );
                ui.label(format!(
                    "{} {:03}",
                    tr(key::CONTEST_STX_NR, lang),
                    app.contest.stx
                ));
            });
        });

        ui.add_space(8.0);
        ui.separator();

        // Wykres tempa (ostatnie 60 minut) + macierz mnożników.
        egui::CollapsingHeader::new(tr(key::CONTEST_RATE_CHART, lang))
            .default_open(false)
            .show(ui, |ui| {
                render_rate_chart(ui, &rate);
            });

        if mult_kind != MultKind::None && !rule_bands.is_empty() {
            egui::CollapsingHeader::new(format!(
                "{} ({})",
                tr(key::CONTEST_MULT_MATRIX, lang),
                mult_kind.as_str()
            ))
            .default_open(false)
            .show(ui, |ui| {
                render_mult_matrix(ui, &app.contest.cache.mult_matrix, lang);
            });
        }

        // QSO ENTRY FORM
        ui.group(|ui| {
            ui.label(egui::RichText::new(tr(key::CONTEST_ENTRY_HEADER, lang)).strong());
            // Siatka „etykieta | pole”: długie etykiety (np. DE „Empfangener Rapport /
            // Austausch:”) nie wylewają się w jednym wierszu poziomym.
            egui::Grid::new("contest_entry_grid")
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.label(format!("{}:", tr(key::QSO_CALLSIGN, lang)));

                    let dummy_qso = QsoRecord {
                        callsign: app.entry.callsign.clone(),
                        band: app.entry.band.clone(),
                        mode: app.entry.mode.clone(),
                        ..Default::default()
                    };

                    // Duplikat liczy się tylko w obrębie sesji zawodów: stacja zrobiona
                    // rok temu na tym paśmie nie jest duplikatem w nowych zawodach.
                    let session_qsos = &app.contest.cache.session_qsos;
                    let is_dupe = if is_custom {
                        session_qsos.iter().any(|q| {
                            q.callsign.eq_ignore_ascii_case(&dummy_qso.callsign)
                                && q.band.eq_ignore_ascii_case(&dummy_qso.band)
                        })
                    } else if let Some(rule) = find_rule(&app.contest.name) {
                        detect_duplicate(rule, &dummy_qso, session_qsos)
                    } else {
                        // Nieznane reguły kontestu: prosta kontrola duplikatu wg znaku+pasma
                        // zamiast cichego zastosowania reguł innego (pierwszego) kontestu.
                        session_qsos.iter().any(|q| {
                            q.callsign.eq_ignore_ascii_case(&dummy_qso.callsign)
                                && q.band.eq_ignore_ascii_case(&dummy_qso.band)
                        })
                    };

                    if is_dupe && !app.entry.callsign.is_empty() {
                        ui.visuals_mut().widgets.inactive.bg_stroke =
                            egui::Stroke::new(2.0_f32, palette.dupe);
                    }

                    let call_resp = ui
                        .horizontal(|ui| {
                            let call_resp = a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.entry.callsign)
                                        .id(egui::Id::new("contest_entry_callsign"))
                                        .desired_width(140.0),
                                ),
                                tr(key::QSO_CALLSIGN, lang),
                            );
                            if app.entry.focus_callsign_requested {
                                call_resp.request_focus();
                                app.entry.focus_callsign_requested = false;
                            }
                            // D-14: wielkie litery i SCP/DXCC jak w głównym formularzu —
                            // przeliczane tylko przy zmianie pola, nie w każdej klatce.
                            if call_resp.changed() {
                                app.entry.callsign = app.entry.callsign.to_uppercase();
                                app.on_callsign_changed();
                            }
                            if is_dupe && !app.entry.callsign.is_empty() {
                                ui.label(egui::RichText::new("DUPE!").color(palette.dupe).strong());
                            }
                            call_resp
                        })
                        .inner;
                    ui.end_row();

                    // D-14: podpowiedzi Super Check Partial z `ScpEngine` (wynik z ostatniej zmiany
                    // znaku). Przyciski są poza kolejnością `Tab`, żeby Call → Exch działało dalej.
                    if !app.entry.scp_suggestions.is_empty() {
                        ui.label(
                            egui::RichText::new("SCP:")
                                .small()
                                .color(palette.text_muted),
                        );
                        let mut picked = None;
                        ui.horizontal_wrapped(|ui| {
                            for (index, call) in app.entry.scp_suggestions.iter().enumerate() {
                                let chip = egui::Button::new(
                                    egui::RichText::new(call)
                                        .color(palette.accent)
                                        .small()
                                        .monospace(),
                                )
                                .small()
                                .sense(egui::Sense::CLICK);
                                if ui.add(chip).clicked() {
                                    picked = Some(index);
                                }
                            }
                        });
                        if let Some(index) = picked {
                            app.entry
                                .callsign
                                .clone_from(&app.entry.scp_suggestions[index]);
                            app.on_callsign_changed();
                            app.entry.focus_callsign_requested = true;
                        }
                        ui.end_row();
                    }

                    ui.label(tr(key::CONTEST_RCVD_REPORT_EXCHANGE, lang));
                    let exch_resp = a11y::named(
                        ui.add(
                            egui::TextEdit::singleline(&mut app.entry.exchange)
                                .id(egui::Id::new("contest_entry_exchange"))
                                .desired_width(ui.available_width().clamp(120.0, 240.0)),
                        ),
                        tr(key::CONTEST_RCVD_REPORT_EXCHANGE, lang),
                    );
                    if std::mem::take(&mut app.contest.focus_exchange_requested) {
                        exch_resp.request_focus();
                    }
                    ui.end_row();

                    // `Enter` zwykle trafia tu przez `AppAction::ContestSaveQso`; jednowierszowe
                    // `TextEdit` oddaje fokus przy Enter, więc zapasowo sprawdzamy `lost_focus()`.
                    // `10B.1j` (`R3-MED-03`): zapasowy `Enter` nie działa za oknem modalnym (jak
                    // w formularzu QSO), także gdy okno nie przejęło fokusu z pola zawodów.
                    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && !app.is_modal_context_open(ui.ctx());
                    let enter = std::mem::take(&mut app.contest.save_requested)
                        || ((call_resp.lost_focus() || exch_resp.lost_focus()) && enter_pressed);
                    if enter && app.contest_enter() {
                        save_clicked = true;
                    }

                    ui.label("");
                    if ui
                        .add(primary_button(&palette, tr(key::CONTEST_SAVE_QSO, lang)))
                        .clicked()
                    {
                        save_clicked = true;
                    }
                    ui.end_row();
                });

            if !exchange_hint.is_empty() {
                ui.label(
                    egui::RichText::new(
                        Msg::new(key::CONTEST_EXCHANGE_FORMAT)
                            .arg("format", &exchange_hint)
                            .text(lang),
                    )
                    .italics()
                    .weak(),
                );
            }
            ui.horizontal_wrapped(|ui| {
                for (index, text) in app.cw.macros.iter().enumerate() {
                    if ui
                        .small_button(format!("F{}", index + 1))
                        .on_hover_text(text)
                        .clicked()
                    {
                        macro_clicked = Some(index);
                    }
                }
            });
            // Podgląd / walidacja parsowania na żywo.
            if !app.entry.exchange.trim().is_empty()
                && let Some(fields) = &exchange_fields
            {
                match parse_exchange(fields, &app.entry.exchange) {
                    Ok(parsed) => {
                        ui.label(
                            egui::RichText::new(format!("✓ {}", exchange_summary(&parsed, lang)))
                                .color(palette.success),
                        );
                    }
                    Err(e) => {
                        ui.label(
                            egui::RichText::new(format!(
                                "⚠ {}",
                                exchange_issue_text(&e.issue, lang)
                            ))
                            .color(palette.danger),
                        );
                    }
                }
            }
        });

        // DX Cluster / Bandmap wbudowany w okno kontestu: spot -> wpis jednym klikiem.
        egui::CollapsingHeader::new(tr(key::CONTEST_SPOT_LIST, lang))
            .default_open(false)
            .show(ui, |ui| {
                let mut tune: Option<crate::cluster::telnet::DxSpot> = None;
                egui::ScrollArea::vertical()
                    .max_height(180.0)
                    .show(ui, |ui| {
                        egui::Grid::new("contest_spot_grid")
                            .striped(true)
                            .num_columns(5)
                            .spacing([10.0, 3.0])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(tr(key::CLUSTER_DX, lang)).strong());
                                ui.label(egui::RichText::new(tr(key::CLUSTER_FREQ, lang)).strong());
                                ui.label(egui::RichText::new(tr(key::QSO_BAND, lang)).strong());
                                ui.label(
                                    egui::RichText::new(tr(key::CLUSTER_COMMENT, lang)).strong(),
                                );
                                ui.label("");
                                ui.end_row();

                                for spot in &app.cluster.spots {
                                    let worked =
                                        app.is_worked_call(&spot.dx_call.to_ascii_uppercase());
                                    let call_color = if worked {
                                        palette.qsl_rcvd
                                    } else {
                                        palette.accent
                                    };
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}{}",
                                            spot.dx_call,
                                            if worked { " ✓" } else { "" }
                                        ))
                                        .strong()
                                        .color(call_color),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{:.1} kHz",
                                            spot.frequency_khz
                                        ))
                                        .monospace(),
                                    );
                                    ui.label(
                                        egui::RichText::new(&spot.band).color(palette.warning),
                                    );
                                    ui.label(egui::RichText::new(&spot.comment).size(11.0).weak());
                                    if ui
                                        .button(
                                            egui::RichText::new(tr(
                                                key::CONTEST_SPOT_FILL_ENTRY,
                                                lang,
                                            ))
                                            .color(palette.success),
                                        )
                                        .clicked()
                                    {
                                        tune = Some(spot.clone());
                                    }
                                    ui.end_row();
                                }
                            });
                    });

                if tune.is_some() {
                    spot_fill_target = tune;
                }
            });

        ui.add_space(8.0);
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button(tr(key::CONTEST_EXPORT_CABRILLO, lang)).clicked() {
                export_clicked = true;
            }
            if ui.button(tr(key::CONTEST_RESET_NUMBERING, lang)).clicked() {
                reset_clicked = true;
            }
            if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                close_req = true;
            }
        });
    });

    if let Some(spot) = spot_fill_target {
        app.tune_to_cluster_spot(&spot);
        let call = spot.dx_call;
        // Uzupełnij wymianę z wcześniejszego QSO z tą stacją (jeśli istnieje).
        if let Some(prev) = app.oldest_qso_with(&call) {
            if let Some(srx) = &prev.srx_string {
                app.entry.exchange.clone_from(srx);
            } else if !prev.rst_rcvd.is_empty() {
                app.entry.exchange.clone_from(&prev.rst_rcvd);
            }
            app.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                format!(
                    "{}: {}",
                    tr(key::CONTEST_WORKED_BEFORE, app.gui.appearance.language),
                    call
                ),
            );
        }
    }

    if save_clicked {
        if app.entry.callsign.trim().is_empty() {
            app.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Error,
                Msg::new(key::CONTEST_VALIDATION_ERROR)
                    .arg("err", Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN).text(lang))
                    .text(lang),
            );
        } else {
            if app.active_contest_session().is_none() {
                app.start_contest_session();
            }
            let mut new_qso = QsoRecord::new(&app.entry.callsign, &app.entry.band, &app.entry.mode);
            let uses_serial = app.tag_contest_qso(&mut new_qso);
            new_qso.journal_id = Some(app.active_journal.id.clone());
            if !app.config.station.gridsquare.trim().is_empty() {
                new_qso.my_gridsquare = Some(app.config.station.gridsquare.clone());
            }
            new_qso.freq = app.cat.qso_frequency_mhz(&app.entry.band);
            // Parsuj wymianę, jeśli kontest ma zdefiniowane pola; w przeciwnym razie
            // zachowaj dawny tryb "sam RST" w polu `entry_rst_rcvd`.
            let mut exchange_ok = true;
            if let Some(fields) = &exchange_fields {
                let exchange_text = if app.entry.exchange.trim().is_empty() {
                    app.entry.rst_rcvd.clone()
                } else {
                    app.entry.exchange.clone()
                };
                match parse_exchange(fields, &exchange_text) {
                    Ok(parsed) => apply_to_qso(&parsed, &mut new_qso),
                    Err(e) => {
                        exchange_ok = false;
                        app.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::CONTEST_EXCHANGE_ERROR)
                                .arg("err", exchange_issue_text(&e.issue, lang))
                                .text(lang),
                        );
                    }
                }
            } else {
                new_qso.rst_rcvd.clone_from(&app.entry.rst_rcvd);
            }

            if exchange_ok {
                match app.services.ingestor.ingest(new_qso, QsoOrigin::Contest) {
                    Ok(outcome) => {
                        if !outcome.warnings.is_empty() {
                            let warning_texts: Vec<String> = outcome
                                .warnings
                                .iter()
                                .map(|w| w.msg().text(app.gui.appearance.language))
                                .collect();
                            app.report_warning(
                                Msg::new(key::CONTEST_WARNINGS)
                                    .arg("warnings", warning_texts.join("; "))
                                    .text(lang),
                            );
                        }
                        app.invalidate_cluster_badges();
                        app.apply_post_effects(&outcome);
                        if uses_serial {
                            app.contest.stx += 1;
                        }
                        app.services.plugin_engine.run_on_contest_qso(
                            &crate::plugins::ContestQsoHookContext {
                                callsign: outcome.qso.callsign.clone(),
                                band: outcome.qso.band.clone(),
                                mode: outcome.qso.mode.clone(),
                                sent: outcome.qso.stx_string.clone().unwrap_or_default(),
                                received: outcome.qso.srx_string.clone().unwrap_or_default(),
                                contest: app.contest.name.clone(),
                            },
                        );
                        app.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::CONTEST_QSO_SAVED)
                                .arg("call", &outcome.qso.callsign)
                                .arg("rst", &outcome.qso.rst_rcvd)
                                .arg("exch", outcome.qso.srx_string.as_deref().unwrap_or(""))
                                .text(lang),
                        );
                        app.entry.callsign.clear();
                        app.entry.rst_rcvd.clear();
                        app.entry.exchange.clear();
                        app.entry.focus_callsign_requested = true;
                        app.apply_stored_qso(&outcome.qso);
                    }
                    Err(IngestError::Invalid(reason)) => {
                        app.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::CONTEST_VALIDATION_ERROR)
                                .arg("err", reason.msg().text(lang))
                                .text(lang),
                        );
                    }
                    Err(IngestError::Duplicate) => {
                        app.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Warning,
                            Msg::new(key::MSG_QSO_DUPLICATE).text(lang),
                        );
                    }
                    Err(IngestError::EmptyCallsign) => {
                        app.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::CONTEST_VALIDATION_ERROR)
                                .arg("err", Msg::new(key::QSO_ISSUE_EMPTY_CALLSIGN).text(lang))
                                .text(lang),
                        );
                    }
                    Err(IngestError::Storage(error)) => {
                        app.gui.chrome.push_status_toast(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::CONTEST_SAVE_ERROR)
                                .arg("err", error)
                                .text(lang),
                        );
                    }
                }
            }
        }
    }

    if close_req {
        app.close_tile(Tile::Contest.id());
    }

    if export_clicked {
        app.export_cabrillo();
    }
    if reset_clicked {
        app.contest.stx = 1;
    }
    if let Some(index) = macro_clicked {
        app.contest_macro(index);
    }
    match session_action {
        SessionAction::None => {}
        SessionAction::Start => app.start_contest_session(),
        SessionAction::End => app.end_contest_session(),
        SessionAction::Resume => app.resume_contest_session(),
        SessionAction::Changed => app.save_station_config(),
    }
}

/// Działanie z paska sesji zawodów (wykonywane po narysowaniu okna).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionAction {
    None,
    Start,
    End,
    Resume,
    Changed,
}

/// Pasek sesji: start/koniec, tryb Run/S&P, ESM, wymiana nadawana i kategorie Cabrillo.
fn render_session_bar(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    lang: crate::core::i18n::Language,
) -> SessionAction {
    use crate::core::contest_session::{OperatingMode, allowed};
    let palette = ui.palette();
    let mut action = SessionAction::None;
    let selected = app.contest.name.clone();
    let journal_id = app.active_journal.id.clone();
    let Some(session) = app
        .contest
        .session
        .as_mut()
        .filter(|s| s.contest_name == selected && s.belongs_to(&journal_id))
    else {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(tr(key::CONTEST_SESSION_NONE, lang))
                    .italics()
                    .color(palette.text_muted),
            );
            if ui.button(tr(key::CONTEST_SESSION_START, lang)).clicked() {
                action = SessionAction::Start;
            }
        });
        return action;
    };

    let started = jiff::Timestamp::from_second(session.started_at)
        .map(|t| t.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        if session.is_active() {
            ui.label(
                egui::RichText::new(
                    Msg::new(key::CONTEST_SESSION_ACTIVE)
                        .arg("id", &session.contest_id)
                        .arg("since", &started)
                        .text(lang),
                )
                .color(palette.success)
                .strong(),
            );
            if ui.button(tr(key::CONTEST_SESSION_END, lang)).clicked() {
                action = SessionAction::End;
            }
        } else {
            ui.label(
                egui::RichText::new(
                    Msg::new(key::CONTEST_SESSION_ENDED)
                        .arg("id", &session.contest_id)
                        .arg("since", &started)
                        .text(lang),
                )
                .color(palette.warning),
            );
            if ui.button(tr(key::CONTEST_SESSION_RESUME, lang)).clicked() {
                action = SessionAction::Resume;
            }
            if ui.button(tr(key::CONTEST_SESSION_NEW, lang)).clicked() {
                action = SessionAction::Start;
            }
        }
    });

    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        changed |= ui
            .selectable_value(&mut session.mode, OperatingMode::Run, "RUN")
            .on_hover_text(tr(key::CONTEST_MODE_RUN_HINT, lang))
            .changed();
        changed |= ui
            .selectable_value(&mut session.mode, OperatingMode::SearchAndPounce, "S&P")
            .on_hover_text(tr(key::CONTEST_MODE_SP_HINT, lang))
            .changed();
        changed |= ui
            .checkbox(&mut session.esm, tr(key::CONTEST_ESM, lang))
            .on_hover_text(tr(key::CONTEST_ESM_HINT, lang))
            .changed();
        ui.label(tr(key::CONTEST_SENT_EXCHANGE, lang));
        changed |= a11y::named(
            ui.add(egui::TextEdit::singleline(&mut session.sent_exchange).desired_width(70.0)),
            tr(key::CONTEST_SENT_EXCHANGE, lang),
        )
        .on_hover_text(tr(key::CONTEST_SENT_EXCHANGE_HINT, lang))
        .lost_focus();
        // `v1.5.0` #7: identyfikator nadajnika stanowiska (kolumna `t`) — tylko M/2 i CQWW M/S.
        if session.uses_transmitter_id() {
            ui.label(tr(key::CONTEST_TX_ID, lang));
            let shown = session
                .tx_id
                .map_or_else(|| "—".to_string(), |id| id.to_string());
            a11y::named(
                egui::ComboBox::from_id_salt("contest_tx_id")
                    .selected_text(shown)
                    .width(40.0)
                    .show_ui(ui, |ui| {
                        for (value, label) in [(None, "—"), (Some(0), "0"), (Some(1), "1")] {
                            changed |= ui
                                .selectable_value(&mut session.tx_id, value, label)
                                .changed();
                        }
                    })
                    .response,
                tr(key::CONTEST_TX_ID, lang),
            )
            .on_hover_text(tr(key::CONTEST_TX_ID_HINT, lang));
        }
    });

    egui::CollapsingHeader::new(tr(key::CONTEST_CABRILLO_CATEGORIES, lang))
        .id_salt("contest_cabrillo_categories")
        .show(ui, |ui| {
            egui::Grid::new("contest_categories_grid")
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    let c = &mut session.categories;
                    let rows: [(&str, &mut String, &[&str]); 8] = [
                        ("CATEGORY-OPERATOR", &mut c.operator, allowed::OPERATOR),
                        (
                            "CATEGORY-TRANSMITTER",
                            &mut c.transmitter,
                            allowed::TRANSMITTER,
                        ),
                        ("CATEGORY-POWER", &mut c.power, allowed::POWER),
                        ("CATEGORY-BAND", &mut c.band, allowed::BAND),
                        ("CATEGORY-MODE", &mut c.mode, allowed::MODE),
                        ("CATEGORY-STATION", &mut c.station, allowed::STATION),
                        ("CATEGORY-ASSISTED", &mut c.assisted, allowed::ASSISTED),
                        ("CATEGORY-OVERLAY", &mut c.overlay, allowed::OVERLAY),
                    ];
                    for (tag, value, options) in rows {
                        ui.label(tag);
                        a11y::named(
                            egui::ComboBox::from_id_salt(tag)
                                .selected_text(value.as_str())
                                .show_ui(ui, |ui| {
                                    for option in options {
                                        changed |= ui
                                            .selectable_value(value, (*option).to_string(), *option)
                                            .changed();
                                    }
                                })
                                .response,
                            tag,
                        );
                        ui.end_row();
                    }
                    for (tag, value) in [
                        ("CONTEST", &mut session.contest_id),
                        ("LOCATION", &mut session.categories.location),
                        ("CLUB", &mut session.categories.club),
                        ("OPERATORS", &mut session.categories.operators),
                        ("SOAPBOX", &mut session.categories.soapbox),
                    ] {
                        ui.label(tag);
                        changed |= a11y::named(ui.text_edit_singleline(value), tag).lost_focus();
                        ui.end_row();
                    }
                });
            ui.label(
                egui::RichText::new(tr(key::CONTEST_CATEGORIES_HINT, lang))
                    .small()
                    .color(palette.text_muted),
            );
        });

    if changed && action == SessionAction::None {
        action = SessionAction::Changed;
    }
    action
}

// Re-eksport okna Multi-Op przeniesionego do multi_op_window.rs (SYNC-6)
pub use super::multi_op_window::render_multi_op_window;

/// Rysuje mini-wykres słupkowy tempa QSO na minutę (ostatnie 60 minut).
fn render_rate_chart(ui: &mut egui::Ui, rate: &RateStats) {
    let palette = ui.palette();
    let chart_h = 60.0f32;
    let chart_w = ui.available_width();
    let (resp, painter) =
        ui.allocate_painter(egui::vec2(chart_w, chart_h + 14.0), egui::Sense::hover());
    let origin = resp.rect.min;
    let max_val = rate.per_minute.iter().copied().max().unwrap_or(1).max(1) as f32;
    let count = rate.per_minute.len();
    if count == 0 {
        return;
    }
    let bar_w = chart_w / count as f32;
    for (i, value) in rate.per_minute.iter().enumerate() {
        let bar_h = (*value as f32 / max_val) * chart_h;
        let x_pos = origin.x + i as f32 * bar_w;
        let rect = egui::Rect::from_min_size(
            egui::pos2(x_pos + 0.5, origin.y + chart_h - bar_h),
            egui::vec2((bar_w - 1.0).max(0.5), bar_h),
        );
        painter.rect_filled(rect, 0.0, palette.accent);
    }
    // Linia bazowa i etykiety osi.
    painter.line_segment(
        [
            egui::pos2(origin.x, origin.y + chart_h),
            egui::pos2(origin.x + chart_w, origin.y + chart_h),
        ],
        egui::Stroke::new(1.0_f32, palette.border),
    );
    painter.text(
        egui::pos2(origin.x, origin.y + chart_h + 4.0),
        egui::Align2::LEFT_TOP,
        "-60 min",
        egui::FontId::proportional(9.0),
        palette.text_muted,
    );
    painter.text(
        egui::pos2(origin.x + chart_w, origin.y + chart_h + 4.0),
        egui::Align2::RIGHT_TOP,
        "now",
        egui::FontId::proportional(9.0),
        palette.text_muted,
    );
}

/// Rysuje macierz mnożników: wiersze = pasma, kolumny = mnożniki.
/// Zielony = zaliczony na paśmie, żółty = zaliczony gdzie indziej, szary = potrzebny.
fn render_mult_matrix(ui: &mut egui::Ui, matrix: &MultMatrix, lang: crate::core::i18n::Language) {
    if matrix.bands.is_empty() {
        ui.label(tr(key::LOG_NO_RESULTS, lang));
        return;
    }

    let palette = ui.palette();

    // Legenda.
    ui.horizontal(|ui| {
        ui.colored_label(palette.success, "●");
        ui.label(tr(key::CONTEST_MULT_WORKED_HERE, lang));
        ui.colored_label(palette.multiplier, "◐");
        ui.label(tr(key::CONTEST_MULT_WORKED_OTHER, lang));
        ui.colored_label(palette.text_subtle, "·");
        ui.label(tr(key::CONTEST_MULT_NEEDED, lang));
        ui.label(
            egui::RichText::new(format!(
                "({}: {})",
                tr(key::CONTEST_MULT_NEEDED_COUNT, lang),
                matrix.needed_count()
            ))
            .weak(),
        );
    });

    egui::ScrollArea::horizontal().show(ui, |ui| {
        egui::Grid::new("contest_mult_matrix")
            .spacing([2.0, 2.0])
            .show(ui, |ui| {
                // Nagłówek z etykietami mnożników.
                ui.label("");
                for col in &matrix.columns {
                    ui.label(egui::RichText::new(col).size(8.0).color(palette.text_muted));
                }
                ui.end_row();

                for (r, band) in matrix.bands.iter().enumerate() {
                    ui.label(egui::RichText::new(band).strong().size(10.0));
                    for (c, col) in matrix.columns.iter().enumerate() {
                        let value = matrix.worked[r][c];
                        let (color, glyph) = match value {
                            2 => (palette.success, "●"),
                            1 => (palette.multiplier, "◐"),
                            _ => (palette.text_subtle, "·"),
                        };
                        ui.colored_label(color, glyph)
                            .on_hover_text(format!("{band} × {col}"));
                    }
                    ui.end_row();
                }
            });
    });
}

/// Nazwa pola wymiany w języku interfejsu.
fn exchange_field_label(field: ExchangeField, lang: crate::core::i18n::Language) -> &'static str {
    let k = match field {
        ExchangeField::Rst => return "RST",
        ExchangeField::Serial => key::EXCHANGE_FIELD_SERIAL,
        ExchangeField::Zone => key::EXCHANGE_FIELD_ZONE,
        ExchangeField::ZoneOrHq => key::EXCHANGE_FIELD_ZONE_OR_HQ,
        ExchangeField::StateOrPower => key::EXCHANGE_FIELD_STATE_OR_POWER,
        ExchangeField::ItuZone => key::EXCHANGE_FIELD_ITU_ZONE,
        ExchangeField::Grid => key::EXCHANGE_FIELD_GRID,
        ExchangeField::State | ExchangeField::OptionalState | ExchangeField::StateOrZone => {
            key::EXCHANGE_FIELD_STATE
        }
        ExchangeField::EaProvinceOrSerial | ExchangeField::CantonOrSerial => {
            key::EXCHANGE_FIELD_DISTRICT
        }
        ExchangeField::Power => key::EXCHANGE_FIELD_POWER,
        ExchangeField::Age => key::EXCHANGE_FIELD_AGE,
        ExchangeField::Year => key::EXCHANGE_FIELD_YEAR,
        ExchangeField::Iota => key::EXCHANGE_FIELD_IOTA,
        ExchangeField::Name => key::EXCHANGE_FIELD_NAME,
        ExchangeField::Qth => key::EXCHANGE_FIELD_QTH,
        ExchangeField::Time => key::EXCHANGE_FIELD_TIME,
        ExchangeField::Hq => key::EXCHANGE_FIELD_HQ,
        ExchangeField::Category => key::EXCHANGE_FIELD_CATEGORY,
        ExchangeField::District => key::EXCHANGE_FIELD_DISTRICT,
        ExchangeField::Voivodeship => key::EXCHANGE_FIELD_VOIVODESHIP,
        ExchangeField::SerialOrVoivodeship => key::EXCHANGE_FIELD_SERIAL_OR_VOIVODESHIP,
        ExchangeField::Section => key::EXCHANGE_FIELD_SECTION,
    };
    tr(k, lang)
}

/// Komunikat o błędnej wymianie w języku interfejsu.
fn exchange_issue_text(issue: &ExchangeIssue, lang: crate::core::i18n::Language) -> String {
    match issue {
        ExchangeIssue::Empty => tr(key::EXCHANGE_ISSUE_EMPTY, lang).to_string(),
        ExchangeIssue::Missing(field) => Msg::new(key::EXCHANGE_ISSUE_MISSING)
            .arg("field", exchange_field_label(*field, lang))
            .text(lang),
        ExchangeIssue::Invalid { token, field } => Msg::new(key::EXCHANGE_ISSUE_INVALID)
            .arg("token", token)
            .arg("field", exchange_field_label(*field, lang))
            .text(lang),
        ExchangeIssue::Extra(extra) => Msg::new(key::EXCHANGE_ISSUE_EXTRA)
            .arg("extra", extra)
            .text(lang),
    }
}

/// Podgląd odebranej wymiany w języku interfejsu.
fn exchange_summary(parsed: &ParsedExchange, lang: crate::core::i18n::Language) -> String {
    let part = |k, value: String| Msg::new(k).arg("v", value).text(lang);
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = &parsed.rst {
        parts.push(format!("RST {v}"));
    }
    if let Some(v) = parsed.serial {
        parts.push(part(key::EXCHANGE_SUM_SERIAL, format!("{v:03}")));
    }
    if let Some(v) = parsed.zone {
        parts.push(part(key::EXCHANGE_SUM_ZONE, v.to_string()));
    }
    if let Some(v) = parsed.ituz {
        parts.push(format!("ITU {v}"));
    }
    if let Some(v) = &parsed.grid {
        parts.push(part(key::EXCHANGE_SUM_GRID, v.clone()));
    }
    if let Some(v) = &parsed.state {
        parts.push(part(key::EXCHANGE_SUM_STATE, v.clone()));
    }
    if let Some(v) = &parsed.power {
        parts.push(part(key::EXCHANGE_SUM_POWER, v.clone()));
    }
    if let Some(v) = parsed.age {
        parts.push(part(key::EXCHANGE_SUM_AGE, v.to_string()));
    }
    if let Some(v) = parsed.year {
        parts.push(part(key::EXCHANGE_SUM_YEAR, v.to_string()));
    }
    if let Some(v) = &parsed.iota {
        parts.push(format!("IOTA {v}"));
    }
    if let Some(v) = &parsed.name {
        parts.push(part(key::EXCHANGE_SUM_NAME, v.clone()));
    }
    if let Some(v) = &parsed.qth {
        parts.push(format!("QTH {v}"));
    }
    if let Some(v) = &parsed.time {
        parts.push(part(key::EXCHANGE_SUM_TIME, v.clone()));
    }
    if let Some(v) = &parsed.hq {
        parts.push(format!("HQ {v}"));
    }
    if let Some(v) = &parsed.category {
        parts.push(part(key::EXCHANGE_SUM_CATEGORY, v.clone()));
    }
    if let Some(v) = &parsed.district {
        parts.push(part(key::EXCHANGE_SUM_DISTRICT, v.clone()));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::i18n::Language;

    #[test]
    fn exchange_preview_and_errors_follow_the_interface_language() {
        let fields = [
            ExchangeField::Rst,
            ExchangeField::Serial,
            ExchangeField::Zone,
        ];
        let parsed = parse_exchange(&fields, "599 7 15").unwrap();
        assert_eq!(
            exchange_summary(&parsed, Language::En),
            "RST 599 · No. 007 · CQ zone 15"
        );
        assert_eq!(
            exchange_summary(&parsed, Language::Pl),
            "RST 599 · Numer 007 · Strefa 15"
        );

        let missing = parse_exchange(&fields, "599 7").unwrap_err();
        assert_eq!(
            exchange_issue_text(&missing.issue, Language::En),
            "Missing exchange element: CQ zone"
        );
        let invalid = parse_exchange(&fields, "599 ABC 15").unwrap_err();
        assert_eq!(
            exchange_issue_text(&invalid.issue, Language::De),
            "Ungültiger Wert „ABC“ für: Seriennummer"
        );
        // Polski komunikat interfejsu jest taki sam jak opis w dzienniku.
        assert_eq!(
            exchange_issue_text(&invalid.issue, Language::Pl),
            invalid.message
        );
    }
}
