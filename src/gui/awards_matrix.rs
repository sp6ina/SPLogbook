// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::awards::US_STATES;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::app::SpLogApp;
use crate::gui::state::Tile;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Okno matrycy dyplomowej (DXCC, WAZ, WAS, WAC, WPX, VUCC, IOTA, SOTA, POTA, PGA)
pub fn render_awards_matrix_window(app: &mut SpLogApp, ctx: &egui::Context) {
    let lang = app.gui.appearance.language;
    let window = egui::Window::new(
        egui::RichText::new(format!("🏆 {}", tr(key::AWARDS_MATRIX_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .default_size([720.0, 560.0])
    .min_size([500.0, 360.0])
    .resizable(true);
    app.show_module_window(ctx, Tile::Awards, window, render_awards_matrix_body);
}

/// Treść modułu dyplomów: okno albo kafelek pulpitu.
pub fn render_awards_matrix_body(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mut close_req = false;

    let palette = ui.palette();
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.heading(
                egui::RichText::new(tr(key::AWARDS_ACHIEVEMENT_CENTER, lang))
                    .size(15.0)
                    .color(palette.accent),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::gui::user_manual::help_button(app, ui, "awards");
            });
        });

        ui.add_space(2.0);

        // Zakładki dyplomów
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                0,
                tr(key::AWARDS_TAB_DXCC, lang),
            );
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                1,
                tr(key::AWARDS_TAB_WAZ, lang),
            );
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                2,
                tr(key::AWARDS_TAB_WAS, lang),
            );
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                3,
                tr(key::AWARDS_TAB_WAC, lang),
            );
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                4,
                tr(key::AWARDS_TAB_OTHER, lang),
            );
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                5,
                tr(key::AWARDS_TAB_SP_DX, lang),
            );
            ui.selectable_value(
                &mut app.gui.windows.awards_matrix_tab,
                6,
                tr(key::AWARDS_TAB_WAE, lang),
            );
        });

        ui.separator();

        if app.gui.windows.awards_matrix_tab == 4 {
            // Zakładka „Inne” sama bierze krótką blokadę dyplomów i czyta wiersze bez niej.
            render_tab_other(app, ui, lang);
        } else {
            let awards = app
                .services
                .awards_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match app.gui.windows.awards_matrix_tab {
                0 => render_tab_dxcc(app, ui, &awards, lang),
                1 => render_tab_waz(ui, &awards, lang),
                2 => render_tab_was(ui, &awards, lang),
                3 => render_tab_wac(ui, &awards, lang),
                5 => render_tab_sp_dx(ui, &awards, lang),
                _ => render_tab_wae(ui, &awards, lang),
            }
        }

        ui.separator();
        ui.horizontal(|ui| {
            if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                close_req = true;
            }
        });
    });

    if close_req {
        app.close_tile(Tile::Awards.id());
    }
}

fn render_legend(ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    ui.horizontal(|ui| {
        ui.colored_label(palette.success, tr(key::AWARDS_LEGEND_CONFIRMED_QSL, lang));
        ui.colored_label(palette.warning, tr(key::AWARDS_LEGEND_WORKED, lang));
        ui.colored_label(palette.text_muted, tr(key::AWARDS_LEGEND_NEEDED, lang));
    });
}

fn render_tab_dxcc(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    awards: &crate::core::awards::AwardsEngine,
    lang: Language,
) {
    let palette = ui.palette();
    let worked_dxcc = awards.worked_dxcc_all().len();
    let conf_dxcc = awards.confirmed_dxcc().len();
    // H-17: statystyki dyplomów zawsze z pełnego dziennika, także przy aktywnym filtrze.
    let total_qsos = app.journal_len();

    ui.horizontal(|ui| {
        ui.group(|ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_DXCC_ALL_ENTITIES, lang))
                    .strong()
                    .size(12.0)
                    .color(palette.warning),
            );
            ui.label(
                Msg::new(key::AWARDS_DXCC_SUMMARY)
                    .arg("worked", worked_dxcc)
                    .arg("confirmed", conf_dxcc)
                    .text(lang),
            );
        });

        ui.group(|ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_BAND_COUNTRIES, lang))
                    .strong()
                    .size(12.0)
                    .color(palette.accent),
            );
            ui.label(format!(
                "{}: {}",
                tr(key::AWARDS_SLOTS_LABEL, lang),
                Msg::new(key::AWARDS_BAND_SLOTS_COUNT)
                    .arg("count", awards.worked_dxcc_band().len())
                    .text(lang)
            ));
        });

        ui.group(|ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_TOTAL_IN_LOG, lang))
                    .strong()
                    .size(12.0)
                    .color(palette.accent),
            );
            ui.label(
                Msg::new(key::AWARDS_TOTAL_QSOS_COUNT)
                    .arg("count", total_qsos)
                    .text(lang),
            );
        });
    });

    ui.add_space(4.0);
    render_legend(ui, lang);
    ui.add_space(4.0);

    let bands = MATRIX_BANDS;
    let modes = MATRIX_MODES;
    let matrix = band_mode_matrix(
        &app.active_journal.id,
        app.log_view.log_revision,
        app.log.index.as_ref(),
    );

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("awards_dxcc_grid")
            .striped(true)
            .spacing([18.0, 6.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new(tr(key::AWARDS_COL_BAND, lang)).strong());
                for mode in modes {
                    ui.label(egui::RichText::new(*mode).strong());
                }
                ui.label(egui::RichText::new(tr(key::AWARDS_COL_QSOS, lang)).strong());
                ui.end_row();

                for (bi, band) in bands.iter().enumerate() {
                    ui.label(egui::RichText::new(*band).strong().color(palette.accent));

                    for mi in 0..modes.len() {
                        let worked = matrix.worked.get(bi).is_some_and(|row| row[mi]);
                        let confirmed = matrix.confirmed.get(bi).is_some_and(|row| row[mi]);

                        if confirmed {
                            ui.label(egui::RichText::new("✓ C").color(palette.success).strong());
                        } else if worked {
                            ui.label(egui::RichText::new("● W").color(palette.warning));
                        } else {
                            ui.label(egui::RichText::new("-").color(palette.text_muted));
                        }
                    }

                    let band_qsos = matrix.band_counts.get(bi).copied().unwrap_or(0);
                    ui.label(
                        egui::RichText::new(format!("{band_qsos} QSO"))
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                    ui.end_row();
                }
            });
    });
}

fn render_tab_waz(ui: &mut egui::Ui, awards: &crate::core::awards::AwardsEngine, lang: Language) {
    let palette = ui.palette();
    let worked_count = awards.worked_waz().len();
    let conf_count = awards.confirmed_waz().len();

    ui.horizontal(|ui| {
        ui.group(|ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_WAZ_TITLE, lang))
                    .strong()
                    .size(13.0)
                    .color(palette.accent),
            );
            ui.label(
                Msg::new(key::AWARDS_WAZ_SUMMARY)
                    .arg("worked", worked_count)
                    .arg("confirmed", conf_count)
                    .arg("needed", 40 - worked_count)
                    .text(lang),
            );
        });
    });

    ui.add_space(4.0);
    render_legend(ui, lang);
    ui.add_space(6.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("awards_waz_grid")
            .striped(true)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                for zone in 1..=40 {
                    let is_conf = awards.confirmed_waz().contains(&zone);
                    let is_wrk = awards.worked_waz().contains(&zone);

                    let (color, mark) = if is_conf {
                        (palette.success, "✓")
                    } else if is_wrk {
                        (palette.warning, "●")
                    } else {
                        (palette.text_muted, "-")
                    };

                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("Z{zone:02}"))
                                    .strong()
                                    .size(11.0),
                            );
                            ui.colored_label(color, mark);
                        });
                    });

                    if zone % 8 == 0 {
                        ui.end_row();
                    }
                }
            });
    });
}

fn render_tab_was(ui: &mut egui::Ui, awards: &crate::core::awards::AwardsEngine, lang: Language) {
    let palette = ui.palette();
    let worked_count = awards.worked_was().len();
    let conf_count = awards.confirmed_was().len();

    ui.horizontal(|ui| {
        ui.group(|ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_WAS_TITLE, lang))
                    .strong()
                    .size(13.0)
                    .color(palette.danger),
            );
            ui.label(
                Msg::new(key::AWARDS_WAS_SUMMARY)
                    .arg("worked", worked_count)
                    .arg("confirmed", conf_count)
                    .arg("needed", 50 - worked_count)
                    .text(lang),
            );
        });
    });

    ui.add_space(4.0);
    render_legend(ui, lang);
    ui.add_space(6.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("awards_was_grid")
            .striped(true)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                for (idx, st) in US_STATES.iter().enumerate() {
                    let is_conf = awards.confirmed_was().contains(*st);
                    let is_wrk = awards.worked_was().contains(*st);

                    let (color, mark) = if is_conf {
                        (palette.success, "✓")
                    } else if is_wrk {
                        (palette.warning, "●")
                    } else {
                        (palette.text_muted, "-")
                    };

                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(*st).strong().size(11.0));
                            ui.colored_label(color, mark);
                        });
                    });

                    if (idx + 1) % 10 == 0 {
                        ui.end_row();
                    }
                }
            });
    });
}

fn render_tab_wac(ui: &mut egui::Ui, awards: &crate::core::awards::AwardsEngine, lang: Language) {
    let palette = ui.palette();
    let worked_count = awards.worked_wac().len();
    let conf_count = awards.confirmed_wac().len();

    ui.horizontal(|ui| {
        ui.group(|ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_WAC_TITLE, lang))
                    .strong()
                    .size(13.0)
                    .color(palette.warning),
            );
            ui.label(
                Msg::new(key::AWARDS_WAC_SUMMARY)
                    .arg("worked", worked_count)
                    .arg("confirmed", conf_count)
                    .text(lang),
            );
        });
    });

    ui.add_space(4.0);
    render_legend(ui, lang);
    ui.add_space(8.0);

    let names = [
        ("AF", tr(key::AWARDS_CONTINENT_AF, lang)),
        ("AN", tr(key::AWARDS_CONTINENT_AN, lang)),
        ("AS", tr(key::AWARDS_CONTINENT_AS, lang)),
        ("EU", tr(key::AWARDS_CONTINENT_EU, lang)),
        ("NA", tr(key::AWARDS_CONTINENT_NA, lang)),
        ("OC", tr(key::AWARDS_CONTINENT_OC, lang)),
        ("SA", tr(key::AWARDS_CONTINENT_SA, lang)),
    ];

    ui.vertical(|ui| {
        for (code, name) in names {
            let is_conf = awards.confirmed_wac().contains(code);
            let is_wrk = awards.worked_wac().contains(code);

            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(code)
                            .strong()
                            .size(13.0)
                            .color(palette.accent),
                    );
                    ui.label(name);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if is_conf {
                            ui.colored_label(
                                palette.success,
                                tr(key::AWARDS_BADGE_CONFIRMED, lang),
                            );
                        } else if is_wrk {
                            ui.colored_label(palette.warning, tr(key::AWARDS_BADGE_WORKED, lang));
                        } else {
                            ui.colored_label(
                                palette.text_muted,
                                tr(key::AWARDS_BADGE_NEEDED, lang),
                            );
                        }
                    });
                });
            });
        }
    });
}

/// Wiersz zakładki „Inne”: klucz, liczba QSO, potwierdzenie (polityka programu), najnowsze
/// QSO i `id` wszystkich QSO klucza (wyszukiwanie po polach QSO).
#[derive(Clone)]
struct OtherRow {
    key: String,
    qsos: u32,
    confirmed: bool,
    newest: Option<i64>,
    ids: Vec<i64>,
}

/// Migawka zakładki „Inne” dla (dziennik, rewizja, program): kopiowana raz spod blokady
/// dyplomów, potem rysowana bez niej (`v1.5.0` #6, zabezpieczenie 2).
#[derive(Clone, Default)]
struct OtherSnapshot {
    counts: [usize; 8],
    rows: Vec<OtherRow>,
    confirmed: usize,
    qsos: usize,
}

type OtherKey = (u64, usize);

thread_local! {
    /// Cache zakładki „Inne” (wyłącznie wątek UI — bez muteksu).
    static OTHER_CACHE: std::cell::RefCell<Option<(OtherKey, OtherSnapshot)>> =
        const { std::cell::RefCell::new(None) };
    /// `id` QSO z `LogIndex`, których znak, pasmo, emisja albo data zawiera zapytanie.
    static OTHER_SEARCH: std::cell::RefCell<
        Option<((u64, String), std::collections::HashSet<i64>)>,
    > = const { std::cell::RefCell::new(None) };
    /// Zakres widocznych wierszy tabeli w poprzedniej klatce (doczytywanie najnowszych QSO).
    static OTHER_VISIBLE: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 64)) };
}

fn other_snapshot(app: &SpLogApp, subtab: usize) -> OtherSnapshot {
    let awards = app
        .services
        .awards_engine
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Wersja stanu silnika (unikalna w procesie) — każda delta i przebudowa ją zmienia.
    let key = (awards.version, subtab);
    let cached = OTHER_CACHE.with_borrow(|cache| {
        cache
            .as_ref()
            .filter(|(cached, _)| *cached == key)
            .map(|(_, snapshot)| snapshot.clone())
    });
    if let Some(snapshot) = cached {
        return snapshot;
    }
    let maps = [
        &awards.wpx,
        &awards.iota,
        &awards.vucc,
        &awards.sota,
        &awards.pota,
        &awards.pga,
        &awards.wwff,
        &awards.rda,
    ];
    let counts = [
        awards.worked_wpx().len(),
        awards.worked_iota().len(),
        awards.worked_vucc().len(),
        awards.worked_sota().len(),
        awards.worked_pota().len(),
        awards.worked_pga().len(),
        awards.worked_wwff().len(),
        awards.worked_rda().len(),
    ];
    let map = maps[subtab.min(7)];
    let sponsor = crate::core::awards::AwardsEngine::DETAILS_SPONSORS[subtab.min(7)];
    let mut rows: Vec<OtherRow> = map
        .iter()
        .map(|(k, m)| OtherRow {
            key: k.clone(),
            qsos: m.counters.worked,
            confirmed: m.counters.confirmed(sponsor),
            newest: m.newest().map(|(_, id)| id),
            ids: m.qsos.iter().map(|(_, id)| *id).collect(),
        })
        .collect();
    drop(awards);
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    let snapshot = OtherSnapshot {
        counts,
        confirmed: rows.iter().filter(|r| r.confirmed).count(),
        qsos: rows.iter().map(|r| r.qsos as usize).sum(),
        rows,
    };
    OTHER_CACHE.set(Some((key, snapshot.clone())));
    snapshot
}

/// `id` QSO pasujących do zapytania po znaku, paśmie, emisji albo dacie (cyfry daty i postać
/// `RRRR-MM-DD`), liczone na `LogIndex` raz na (rewizja indeksu, zapytanie).
fn other_search_ids(app: &SpLogApp, query: &str) -> std::collections::HashSet<i64> {
    let Some(index) = app.log_index() else {
        return std::collections::HashSet::new();
    };
    let key = (app.log.index_stamp, query.to_string());
    let cached = OTHER_SEARCH.with_borrow(|cache| {
        cache
            .as_ref()
            .filter(|(cached, _)| *cached == key)
            .map(|(_, ids)| ids.clone())
    });
    if let Some(ids) = cached {
        return ids;
    }
    let i = index.interners();
    let calls = i.call.matching(|c| c.to_uppercase().contains(query));
    let bands = i.band.matching(|b| b.to_uppercase().contains(query));
    let modes = i.mode.matching(|m| m.to_uppercase().contains(query));
    let ids: std::collections::HashSet<i64> = index
        .entries()
        .filter(|e| {
            calls.get(e.call as usize).copied().unwrap_or(false)
                || bands.get(usize::from(e.band)).copied().unwrap_or(false)
                || modes.get(usize::from(e.mode)).copied().unwrap_or(false)
                || {
                    let date = crate::core::log_index::query::entry_date(index, e);
                    let dashed = if date.len() == 8 {
                        format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..])
                    } else {
                        date.clone()
                    };
                    date.contains(query) || dashed.contains(query)
                }
        })
        .map(|e| e.id)
        .collect();
    OTHER_SEARCH.set(Some((key, ids.clone())));
    ids
}

fn render_tab_other(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    let subtab = app.gui.windows.awards_other_subtab.min(7);
    let snapshot = other_snapshot(app, subtab);
    ui.vertical(|ui| {
        // Podmenu programów dyplomowych
        ui.horizontal_wrapped(|ui| {
            let names = [
                "🏷 WPX",
                "🏝 IOTA",
                "📡 VUCC",
                "⛰ SOTA",
                "🌲 POTA",
                "🇵🇱 PGA",
                "🌍 WWFF",
                "🇷🇺 RDA",
            ];
            for (idx, name) in names.iter().enumerate() {
                let title = format!("{name} ({})", snapshot.counts[idx]);
                if ui.selectable_label(subtab == idx, title).clicked() {
                    app.gui.windows.awards_other_subtab = idx;
                }
            }
        });

        ui.separator();

        let (title, color) = match subtab {
            0 => (tr(key::AWARDS_OTHER_WPX, lang), palette.accent),
            1 => (tr(key::AWARDS_OTHER_IOTA, lang), palette.success),
            2 => (tr(key::AWARDS_OTHER_VUCC, lang), palette.series(2)),
            3 => (tr(key::AWARDS_OTHER_SOTA, lang), palette.warning),
            4 => (tr(key::AWARDS_OTHER_POTA, lang), palette.series(1)),
            6 => (tr(key::AWARDS_OTHER_WWFF, lang), palette.series(5)),
            7 => (tr(key::AWARDS_OTHER_RDA, lang), palette.series(4)),
            _ => (tr(key::AWARDS_OTHER_PGA, lang), palette.danger),
        };

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(title).strong().size(13.0).color(color));
            ui.separator();
            ui.label(
                Msg::new(key::AWARDS_OTHER_SUMMARY)
                    .arg("worked", snapshot.rows.len())
                    .arg("confirmed", snapshot.confirmed)
                    .arg("total", snapshot.qsos)
                    .text(lang),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.gui.windows.awards_other_search)
                        .hint_text(tr(key::AWARDS_SEARCH_HINT, lang))
                        .desired_width(180.0),
                );
            });
        });

        ui.add_space(4.0);

        let query = app.gui.windows.awards_other_search.trim().to_uppercase();
        let matching = if query.is_empty() {
            None
        } else {
            Some(other_search_ids(app, &query))
        };
        let rows: Vec<&OtherRow> = snapshot
            .rows
            .iter()
            .filter(|r| match &matching {
                None => true,
                Some(ids) => {
                    r.key.to_uppercase().contains(&query) || r.ids.iter().any(|id| ids.contains(id))
                }
            })
            .collect();

        if rows.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                if snapshot.rows.is_empty() {
                    ui.label(
                        egui::RichText::new(tr(key::AWARDS_EMPTY_AWARD_QSOS, lang))
                            .size(12.0)
                            .color(palette.text_muted),
                    );
                    ui.label(tr(key::AWARDS_EMPTY_AWARD_HINT, lang));
                } else {
                    ui.label(
                        egui::RichText::new(tr(key::AWARDS_NO_SEARCH_RESULTS, lang))
                            .size(12.0)
                            .color(palette.warning),
                    );
                }
            });
            return;
        }

        // Najnowsze QSO widocznych wierszy (cache stron, pula RO) — bez blokady dyplomów.
        let (first, last) = OTHER_VISIBLE.get();
        let lo = first.saturating_sub(32).min(rows.len());
        let hi = last.saturating_add(32).min(rows.len()).max(lo);
        let wanted: Vec<i64> = rows[lo..hi].iter().filter_map(|r| r.newest).collect();
        let newest = app.log_rows_by_id(&wanted);
        let mut seen: Option<(usize, usize)> = None;
        let mut missing = false;

        let header = |ui: &mut egui::Ui, text: &str| {
            ui.label(egui::RichText::new(text).strong().color(palette.text_muted));
        };
        egui_extras::TableBuilder::new(ui)
            .striped(true)
            .max_scroll_height(360.0)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .columns(egui_extras::Column::auto().at_least(70.0), 7)
            .header(20.0, |mut h| {
                for k in [
                    key::AWARDS_COL_CODE,
                    key::AWARDS_COL_QSOS,
                    key::AWARDS_COL_LAST_CALLSIGN,
                    key::AWARDS_COL_BAND,
                    key::AWARDS_COL_MODE,
                    key::AWARDS_COL_QSO_DATE,
                    key::AWARDS_COL_STATUS,
                ] {
                    h.col(|ui| header(ui, tr(k, lang)));
                }
            })
            .body(|body| {
                body.rows(22.0, rows.len(), |mut row| {
                    let position = row.index();
                    seen = Some(seen.map_or((position, position + 1), |(a, b)| {
                        (a.min(position), b.max(position + 1))
                    }));
                    let Some(item) = rows.get(position) else {
                        return;
                    };
                    let last_qso = item.newest.and_then(|id| newest.get(&id));
                    if item.newest.is_some() && last_qso.is_none() {
                        missing = true;
                    }
                    let text = |value: Option<&str>| value.unwrap_or("…").to_string();
                    row.col(|ui| {
                        ui.label(
                            egui::RichText::new(item.key.as_str())
                                .monospace()
                                .strong()
                                .color(color),
                        );
                    });
                    row.col(|ui| {
                        ui.label(format!("{} QSO", item.qsos));
                    });
                    row.col(|ui| {
                        ui.label(
                            egui::RichText::new(text(last_qso.map(|q| q.callsign.as_str())))
                                .monospace()
                                .strong(),
                        );
                    });
                    row.col(|ui| {
                        ui.label(text(last_qso.map(|q| q.band.as_str())));
                    });
                    row.col(|ui| {
                        ui.label(text(last_qso.map(|q| q.mode.as_str())));
                    });
                    row.col(|ui| {
                        ui.label(text(last_qso.map(|q| q.qso_date.as_str())));
                    });
                    row.col(|ui| {
                        if item.confirmed {
                            ui.colored_label(
                                palette.success,
                                tr(key::AWARDS_STATUS_CONFIRMED, lang),
                            );
                        } else {
                            ui.colored_label(palette.warning, tr(key::AWARDS_STATUS_WORKED, lang));
                        }
                    });
                });
            });
        if let Some(range) = seen {
            OTHER_VISIBLE.set(range);
        }
        if missing {
            ui.ctx().request_repaint();
        }
    });
}

fn render_tab_sp_dx(ui: &mut egui::Ui, awards: &crate::core::awards::AwardsEngine, lang: Language) {
    let palette = ui.palette();
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.heading(
                egui::RichText::new(tr(key::AWARDS_SP_DX_TITLE, lang))
                    .size(14.0)
                    .color(palette.danger),
            );
        });

        let worked = awards.worked_sp_districts().len();
        let confirmed = awards.confirmed_sp_districts().len();
        let total = 9; // SP1-SP9 districts

        ui.horizontal(|ui| {
            ui.colored_label(
                palette.warning,
                Msg::new(key::AWARDS_SP_DX_DISTRICT_WORKED)
                    .arg("worked", worked)
                    .arg("total", total)
                    .text(lang),
            );
            ui.separator();
            ui.colored_label(
                palette.success,
                Msg::new(key::AWARDS_SP_DX_DISTRICT_CONFIRMED)
                    .arg("confirmed", confirmed)
                    .arg("total", total)
                    .text(lang),
            );
        });

        ui.add_space(4.0);

        // Siatka okręgów SP1-SP9
        let districts = [
            "SP1", "SP2", "SP3", "SP4", "SP5", "SP6", "SP7", "SP8", "SP9",
        ];
        let district_names = [
            tr(key::AWARDS_DISTRICT_SP1, lang),
            tr(key::AWARDS_DISTRICT_SP2, lang),
            tr(key::AWARDS_DISTRICT_SP3, lang),
            tr(key::AWARDS_DISTRICT_SP4, lang),
            tr(key::AWARDS_DISTRICT_SP5, lang),
            tr(key::AWARDS_DISTRICT_SP6, lang),
            tr(key::AWARDS_DISTRICT_SP7, lang),
            tr(key::AWARDS_DISTRICT_SP8, lang),
            tr(key::AWARDS_DISTRICT_SP9, lang),
        ];

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("sp_districts_grid")
                .num_columns(3)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    for (i, district) in districts.iter().enumerate() {
                        let confirmed = awards.confirmed_sp_districts().contains(*district);
                        let worked = awards.worked_sp_districts().contains(*district);

                        let color = if confirmed {
                            palette.success
                        } else if worked {
                            palette.warning
                        } else {
                            palette.text_muted
                        };

                        ui.colored_label(color, format!("■ {district}"));
                        ui.label(district_names[i]);
                        if confirmed {
                            ui.label(tr(key::AWARDS_SP_DX_CONFIRMED_ICON, lang));
                        } else if worked {
                            ui.label(tr(key::AWARDS_SP_DX_WORKED_ICON, lang));
                        } else {
                            ui.label(tr(key::AWARDS_SP_DX_NEEDED_ICON, lang));
                        }
                        ui.end_row();
                    }
                });
        });
    });
}

fn render_tab_wae(ui: &mut egui::Ui, awards: &crate::core::awards::AwardsEngine, lang: Language) {
    let palette = ui.palette();
    ui.vertical(|ui| {
        ui.heading(
            egui::RichText::new(tr(key::AWARDS_WAE_TITLE, lang))
                .size(14.0)
                .color(palette.accent),
        );

        let worked = awards.wae_worked_count();
        let confirmed = awards.wae_confirmed_count();
        let total = crate::core::awards::WAE_EUROPEAN_ENTITIES.len()
            + crate::core::awards::WAE_EUROPEAN_EXTRA_ENTITIES.len();

        ui.horizontal(|ui| {
            ui.colored_label(
                palette.warning,
                Msg::new(key::AWARDS_WAE_STATUS_WORKED)
                    .arg("worked", worked)
                    .arg("total", total)
                    .text(lang),
            );
            ui.separator();
            ui.colored_label(
                palette.success,
                Msg::new(key::AWARDS_WAE_STATUS_CONFIRMED)
                    .arg("confirmed", confirmed)
                    .arg("total", total)
                    .text(lang),
            );
        });

        let progress = worked as f32 / total.max(1) as f32;
        ui.add(
            egui::ProgressBar::new(progress)
                .text(format!("{:.0}%", progress * 100.0))
                .fill(palette.accent),
        );

        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(tr(key::AWARDS_WAE_DESCRIPTION, lang))
                .weak()
                .size(11.0),
        );

        ui.separator();
        ui.horizontal(|ui| {
            ui.colored_label(palette.success, tr(key::AWARDS_WAE_LEGEND_CONFIRMED, lang));
            ui.colored_label(palette.warning, tr(key::AWARDS_WAE_LEGEND_WORKED, lang));
            ui.colored_label(palette.text_muted, tr(key::AWARDS_WAE_LEGEND_NEEDED, lang));
        });
        ui.label(
            Msg::new(key::AWARDS_WAE_REMAINING_NEEDED)
                .arg("remaining", total.saturating_sub(worked))
                .text(lang),
        );
    });
}

const MATRIX_BANDS: &[&str] = &[
    "160m", "80m", "60m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "4m", "2m", "70cm",
];
const MATRIX_MODES: &[&str] = &["CW", "SSB", "DIGI", "MIXED"];

/// Worked and confirmed cells of the DXCC band/mode matrix plus QSOs per band.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BandModeMatrix {
    worked: Vec<[bool; 4]>,
    confirmed: Vec<[bool; 4]>,
    band_counts: Vec<usize>,
}

/// Matrix column for a mode: 0 CW, 1 phone, 2 data.
fn mode_column(mode: &str) -> usize {
    match mode.trim().to_ascii_uppercase().as_str() {
        "CW" | "CW-R" | "PCW" => 0,
        "SSB" | "USB" | "LSB" | "AM" | "FM" | "DV" | "DIGITALVOICE" | "C4FM" | "DMR" | "DSTAR"
        | "FREEDV" => 1,
        _ => 2,
    }
}

impl BandModeMatrix {
    fn empty() -> Self {
        Self {
            worked: vec![[false; 4]; MATRIX_BANDS.len()],
            confirmed: vec![[false; 4]; MATRIX_BANDS.len()],
            band_counts: vec![0; MATRIX_BANDS.len()],
        }
    }

    /// Jedno QSO: wiersz pasma `band_row` (pozycja w `MATRIX_BANDS`) i kolumna emisji.
    fn add(&mut self, band_row: usize, mode_col: usize, is_confirmed: bool) {
        if let (Some(count), Some(worked), Some(confirmed)) = (
            self.band_counts.get_mut(band_row),
            self.worked.get_mut(band_row),
            self.confirmed.get_mut(band_row),
        ) {
            *count += 1;
            for column in [mode_col, 3] {
                worked[column] = true;
                confirmed[column] |= is_confirmed;
            }
        }
    }
}

fn matrix_band_row(band: &str) -> Option<usize> {
    MATRIX_BANDS
        .iter()
        .position(|b| b.eq_ignore_ascii_case(band.trim()))
}

#[cfg(test)]
fn compute_band_mode_matrix(rows: &[crate::core::qso::QsoRecord]) -> BandModeMatrix {
    let mut matrix = BandModeMatrix::empty();
    for q in rows {
        let Some(bi) = matrix_band_row(&q.band) else {
            continue;
        };
        let is_confirmed = q.lotw_qsl_rcvd == "Y" || q.qsl_rcvd == "Y" || q.eqsl_qsl_rcvd == "Y";
        matrix.add(bi, mode_column(&q.mode), is_confirmed);
    }
    matrix
}

/// Macierz z `LogIndex` (`v1.5.0` #5): pasmo i emisja z internerów (każda wartość liczona
/// raz), potwierdzenie z flag `QSL`/`LoTW`/`eQSL` = `Y` — ten sam wynik co z pełnych rekordów.
fn compute_band_mode_matrix_from_index(index: &crate::core::log_index::LogIndex) -> BandModeMatrix {
    use crate::core::log_index::flags;
    let interners = index.interners();
    let bands: Vec<Option<usize>> = (0..interners.band.len())
        .map(|id| matrix_band_row(&interners.band.value(id as u32)))
        .collect();
    let modes: Vec<usize> = (0..interners.mode.len())
        .map(|id| mode_column(&interners.mode.value(id as u32)))
        .collect();
    let mut matrix = BandModeMatrix::empty();
    for entry in index.entries() {
        let Some(Some(bi)) = bands.get(usize::from(entry.band)) else {
            continue;
        };
        let column = modes.get(usize::from(entry.mode)).copied().unwrap_or(2);
        let is_confirmed = entry.flags & (flags::LOTW_Y | flags::QSL_Y | flags::EQSL_Y) != 0;
        matrix.add(*bi, column, is_confirmed);
    }
    matrix
}

static MATRIX_CACHE: std::sync::Mutex<Option<((String, u64), BandModeMatrix)>> =
    std::sync::Mutex::new(None);

/// The matrix for the journal, recomputed only when the log revision changes.
fn band_mode_matrix(
    journal_id: &str,
    revision: u64,
    index: Option<&crate::core::log_index::LogIndex>,
) -> BandModeMatrix {
    let Some(index) = index else {
        return BandModeMatrix::empty();
    };
    let mut cache = MATRIX_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(((cached_journal, cached_revision), matrix)) = cache.as_ref()
        && cached_journal == journal_id
        && *cached_revision == revision
    {
        return matrix.clone();
    }
    let matrix = compute_band_mode_matrix_from_index(index);
    *cache = Some(((journal_id.to_string(), revision), matrix.clone()));
    matrix
}

#[cfg(test)]
mod matrix_tests {
    use super::*;
    use crate::core::qso::QsoRecord;

    fn qso(band: &str, mode: &str, confirmed: bool) -> QsoRecord {
        let mut q = QsoRecord::new("SP6INA", band, mode);
        q.lotw_qsl_rcvd = if confirmed { "Y" } else { "N" }.to_string();
        q
    }

    #[test]
    fn matrix_groups_phone_and_data_modes() {
        let matrix = compute_band_mode_matrix(&[
            qso("20m", "USB", false),
            qso("20m", "PSK", true),
            qso("40M", "CW", false),
            qso("23cm", "CW", true),
        ]);
        let twenty = MATRIX_BANDS.iter().position(|b| *b == "20m").unwrap();
        let forty = MATRIX_BANDS.iter().position(|b| *b == "40m").unwrap();
        assert_eq!(matrix.worked[twenty], [false, true, true, true]);
        assert_eq!(matrix.confirmed[twenty], [false, false, true, true]);
        assert_eq!(matrix.worked[forty], [true, false, false, true]);
        assert_eq!(matrix.band_counts[twenty], 2);
        assert_eq!(
            matrix.band_counts.iter().sum::<usize>(),
            3,
            "23cm is not in the matrix"
        );
    }
}
