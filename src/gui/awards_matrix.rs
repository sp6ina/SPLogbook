// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::awards::views::{
    self, AwardCell, AwardEntity, AwardViews, BandGrid, SPONSORS, SlotStatus,
};
use crate::core::awards::{CONTINENTS, Sponsor, US_STATES};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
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
        let previous_tab = app.gui.windows.awards_matrix_tab;
        ui.horizontal_wrapped(|ui| {
            for (index, label) in [
                (0, key::AWARDS_TAB_DXCC),
                (1, key::AWARDS_TAB_WAZ),
                (2, key::AWARDS_TAB_WAS),
                (3, key::AWARDS_TAB_WAC),
                (4, key::AWARDS_TAB_OTHER),
                (5, key::AWARDS_TAB_SP_DX),
                (6, key::AWARDS_TAB_WAE),
                (7, key::AWARDS_TAB_CHALLENGE),
                (8, key::AWARDS_TAB_5BDXCC),
                (9, key::AWARDS_TAB_5BWAZ),
                (10, key::AWARDS_TAB_MARATHON),
                (11, key::AWARDS_TAB_ENTITY_MATRIX),
            ] {
                ui.selectable_value(
                    &mut app.gui.windows.awards_matrix_tab,
                    index,
                    tr(label, lang),
                );
            }
        });
        if app.gui.windows.awards_matrix_tab != previous_tab {
            app.gui.windows.awards_detail = None;
        }

        ui.separator();

        let tab = app.gui.windows.awards_matrix_tab;
        match tab {
            // „Inne” i widoki 6B.2 nie trzymają blokady silnika dyplomów podczas rysowania.
            4 => render_tab_other(app, ui, lang),
            7 => render_tab_challenge(app, ui, lang),
            8 => render_tab_five_band_dxcc(app, ui, lang),
            9 => render_tab_five_band_waz(app, ui, lang),
            10 => render_tab_marathon(app, ui, lang),
            11 => render_tab_entity_matrix(app, ui, lang),
            _ => {
                let awards = app
                    .services
                    .awards_engine
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match tab {
                    0 => render_tab_dxcc(app, ui, &awards, lang),
                    1 => render_tab_waz(ui, &awards, lang),
                    2 => render_tab_was(ui, &awards, lang),
                    3 => render_tab_wac(ui, &awards, lang),
                    5 => render_tab_sp_dx(ui, &awards, lang),
                    _ => render_tab_wae(ui, &awards, lang),
                }
            }
        }
        if matches!(tab, 4 | 7..=11) {
            render_award_detail(app, ui, lang);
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
                            ui.label(egui::RichText::new("✔ C").color(palette.success).strong());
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
                        (palette.success, "✔")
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
                        (palette.success, "✔")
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
                    .arg("total", CONTINENTS.len())
                    .text(lang),
            );
        });
    });
    ui.label(tr(key::AWARDS_WAC_DESCRIPTION, lang));

    ui.add_space(4.0);
    render_legend(ui, lang);
    ui.add_space(8.0);

    ui.vertical(|ui| {
        for code in CONTINENTS {
            let state = [
                awards.worked_wac().contains(code),
                awards.confirmed_wac().contains(code),
            ];
            continent_row(ui, code, state, lang);
        }
        ui.add_space(8.0);
        ui.label(tr(key::AWARDS_WAC_ANTARCTICA, lang));
        let state = [
            awards.antarctica.worked().contains(&()),
            awards.antarctica.confirmed(Sponsor::ArrlCq).contains(&()),
        ];
        continent_row(ui, "AN", state, lang);
    });
}

/// Wiersz kontynentu: kod, nazwa i stan `[zrobiony, potwierdzony]`.
fn continent_row(ui: &mut egui::Ui, code: &str, state: [bool; 2], lang: Language) {
    let palette = ui.palette();
    let name = match code {
        "AF" => key::AWARDS_CONTINENT_AF,
        "AN" => key::AWARDS_CONTINENT_AN,
        "AS" => key::AWARDS_CONTINENT_AS,
        "EU" => key::AWARDS_CONTINENT_EU,
        "NA" => key::AWARDS_CONTINENT_NA,
        "OC" => key::AWARDS_CONTINENT_OC,
        _ => key::AWARDS_CONTINENT_SA,
    };
    let (color, badge) = match state {
        [_, true] => (palette.success, key::AWARDS_BADGE_CONFIRMED),
        [true, false] => (palette.warning, key::AWARDS_BADGE_WORKED),
        [false, false] => (palette.text_muted, key::AWARDS_BADGE_NEEDED),
    };
    ui.group(|ui| {
        ui.horizontal(|ui| {
            let code = egui::RichText::new(code).strong().size(13.0);
            ui.label(code.color(palette.accent));
            ui.label(tr(name, lang));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.colored_label(color, tr(badge, lang));
            });
        });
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
    /// `(chrono, id)` wszystkich QSO klucza (wyszukiwanie i leniwe szczegóły).
    members: Vec<(i64, i64)>,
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
            members: m.qsos.clone(),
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
pub(super) fn other_search_ids(app: &SpLogApp, query: &str) -> std::collections::HashSet<i64> {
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
                    // Uszkodzona data może mieć 8 bajtów i znaki wielobajtowe (`F-HIGH-06`).
                    let dashed = if date.len() == 8 && date.is_ascii() {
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

/// Zakładka DOK w „Innych”: liczona w tle, bo DOK jest polem dodatkowym.
const DOK_SUBTAB: usize = 8;

fn render_doks(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let Some(views) = views_or_loading(app, ui, lang) else {
        return;
    };
    let sponsor = crate::core::awards::Sponsor::Any;
    ui.label(egui::RichText::new(tr(key::AWARDS_DOK_TITLE, lang)).strong());
    ui.label(tr(key::AWARDS_DOK_DCL_DECIDES, lang));
    if views.doks.contacts.is_empty() {
        ui.add_space(12.0);
        ui.label(tr(key::AWARDS_DOK_EMPTY, lang));
        return;
    }
    let mut clicked: Clicked = None;
    for (title, grid, salt) in [
        (
            key::AWARDS_DOK_REGULAR,
            &views.doks.regular,
            "awards_dok_regular",
        ),
        (
            key::AWARDS_DOK_SPECIAL,
            &views.doks.special,
            "awards_dok_special",
        ),
    ] {
        let confirmed = grid
            .rows
            .iter()
            .filter(|row| row.total().confirmed(sponsor));
        let summary = Msg::new(title)
            .arg("worked", grid.rows.len())
            .arg("confirmed", confirmed.count());
        ui.add_space(6.0);
        ui.label(egui::RichText::new(summary.text(lang)).strong());
        if grid.rows.is_empty() {
            continue;
        }
        render_band_totals(ui, grid, sponsor, lang, None);
        let names = std::collections::HashMap::new();
        clicked =
            render_band_grid(ui, grid, GridKind::Dok, sponsor, &names, lang, salt).or(clicked);
    }
    if let Some((cell, title)) = clicked {
        let dok = title.split(" · ").next().unwrap_or_default();
        let own = views.doks.contacts.get(dok);
        let on_band = |band: &str| {
            cell.bands
                .iter()
                .any(|b| b.eq_ignore_ascii_case(band.trim()))
        };
        let ids = own.into_iter().flatten().filter(|(band, _)| on_band(band));
        app.gui.windows.awards_detail = Some(crate::gui::state::windows::AwardDetail {
            journal_id: app.active_journal.id.clone(),
            title: format!("DOK {title}"),
            ids: ids.map(|(_, id)| *id).collect(),
            page: 0,
            sponsor,
        });
    }
}

fn render_tab_other(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    let subtab = app.gui.windows.awards_other_subtab.min(DOK_SUBTAB);
    let snapshot = other_snapshot(app, subtab);
    ui.vertical(|ui| {
        // Podmenu programów dyplomowych
        ui.horizontal_wrapped(|ui| {
            let names = [
                "🏷 WPX",
                "🌴 IOTA",
                "📡 VUCC",
                "🗻 SOTA",
                "🌲 POTA",
                "📍 PGA",
                "🌍 WWFF",
                "📍 RDA",
            ];
            for (idx, name) in names.iter().enumerate() {
                let title = format!("{name} ({})", snapshot.counts[idx]);
                if ui.selectable_label(subtab == idx, title).clicked() {
                    app.gui.windows.awards_other_subtab = idx;
                }
            }
            if ui
                .selectable_label(subtab == DOK_SUBTAB, "📍 DOK")
                .clicked()
            {
                app.gui.windows.awards_other_subtab = DOK_SUBTAB;
            }
        });

        ui.separator();
        if subtab == DOK_SUBTAB {
            render_doks(app, ui, lang);
            return;
        }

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
                a11y::named(
                    ui.add(
                        egui::TextEdit::singleline(&mut app.gui.windows.awards_other_search)
                            .hint_text(tr(key::AWARDS_SEARCH_HINT, lang))
                            .desired_width(180.0),
                    ),
                    tr(key::AWARDS_SEARCH_HINT, lang),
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
                    r.key.to_uppercase().contains(&query)
                        || r.members.iter().any(|(_, id)| ids.contains(id))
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
        let mut clicked_row: Option<usize> = None;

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
                    // Wiersz, o który już pytano, nie pojawi się od samego rysowania.
                    if item.newest.is_some() && !(lo..hi).contains(&position) {
                        missing = true;
                    }
                    let text = |value: Option<&str>| value.unwrap_or("…").to_string();
                    row.col(|ui| {
                        let key_label = egui::Label::new(
                            egui::RichText::new(item.key.as_str())
                                .monospace()
                                .strong()
                                .color(color),
                        )
                        .sense(egui::Sense::click());
                        if ui.add(key_label).clicked() {
                            clicked_row = Some(position);
                        }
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
        // Kliknięty kod: leniwe szczegóły z listy członków `(chrono, id)` silnika dyplomów.
        if let Some(item) = clicked_row.and_then(|position| rows.get(position)) {
            app.gui.windows.awards_detail = Some(crate::gui::state::windows::AwardDetail {
                journal_id: app.active_journal.id.clone(),
                title: format!("{title} · {}", item.key),
                ids: views::members_newest_first(&item.members),
                page: 0,
                sponsor: crate::core::awards::AwardsEngine::DETAILS_SPONSORS[subtab],
            });
        }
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

// ---------------------------------------------------------------------------------------------
// `v1.5.0` #6 (6B.2, O10–O12): DXCC Challenge, 5BDXCC, 5BWAZ, CQ DX Marathon, macierz
// encja × pasmo × emisja, rozdział per sponsor i leniwe szczegóły (2.4). Liczniki
// `agg_journal_slot` czyta pula RO `DbHandle` w wątku tła (cache po dzienniku i rewizji); wynik
// wraca kanałem do wątku UI — bez blokady silnika dyplomów i bez muteksu.
// ---------------------------------------------------------------------------------------------

/// Klucz widoków: dziennik i rewizja widoku dziennika (każda mutacja i delta ją zmienia).
type ViewsKey = (String, u64);

type ViewsResult = crate::core::database::DbResult<AwardViews>;

struct ViewsSlot {
    ready: Option<(ViewsKey, std::sync::Arc<AwardViews>)>,
    pending: Option<(ViewsKey, std::sync::mpsc::Receiver<ViewsResult>)>,
    /// Klucz, dla którego odczyt się nie udał (bez ponawiania w każdej klatce) i treść błędu
    /// do pokazania przy „Ponów” (`10B.1b`, `B-06`).
    failed: Option<(ViewsKey, String)>,
    /// Wątek `award-views` w toku (dołączany przy zamknięciu programu, `B-06`).
    worker: Option<std::thread::JoinHandle<()>>,
    /// Anulowanie odczytu w toku (podmiana pliku, zamknięcie): zadanie czekające w kolejce
    /// puli kończy się bez zapytań.
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// Nazwy encji DXCC z `LogIndex` (kraj pierwszego QSO encji) dla znacznika indeksu.
type EntityNames = std::rc::Rc<std::collections::HashMap<u16, String>>;

thread_local! {
    static VIEWS: std::cell::RefCell<ViewsSlot> = const {
        std::cell::RefCell::new(ViewsSlot {
            ready: None,
            pending: None,
            failed: None,
            worker: None,
            cancel: None,
        })
    };
    static ENTITY_NAMES: std::cell::RefCell<Option<(u64, EntityNames)>> =
        const { std::cell::RefCell::new(None) };
}

/// Widoki dla (dziennik, rewizja); do czasu nowego wyniku — poprzedni wynik tego dziennika.
fn award_views(app: &mut SpLogApp, ctx: &egui::Context) -> Option<std::sync::Arc<AwardViews>> {
    let key: ViewsKey = (app.active_journal.id.clone(), app.log_view.log_revision);
    let mut error = None;
    let views = VIEWS.with_borrow_mut(|slot| {
        if let Some((pending_key, rx)) = slot.pending.as_ref() {
            match rx.try_recv() {
                Ok(result) => {
                    let done = pending_key.clone();
                    slot.pending = None;
                    match result {
                        Ok(views) => slot.ready = Some((done, std::sync::Arc::new(views))),
                        Err(e) => {
                            slot.failed = Some((done, e.to_string()));
                            error = Some(e);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => slot.pending = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let fresh = slot.ready.as_ref().is_some_and(|(k, _)| *k == key);
        let in_flight = slot.pending.as_ref().is_some_and(|(k, _)| *k == key);
        let failed = slot.failed.as_ref().is_some_and(|(k, _)| *k == key);
        if !fresh && !in_flight && !failed {
            let (tx, rx) = std::sync::mpsc::channel();
            let db = app.services.db.clone();
            let journal = key.0.clone();
            let wake = ctx.clone();
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let cancelled = std::sync::Arc::clone(&cancel);
            let spawned = std::thread::Builder::new()
                .name("award-views".to_string())
                .spawn(move || {
                    let result = db.read_blocking(move |db| {
                        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                            return crate::core::database::cancelled_read();
                        }
                        AwardViews::load(db, &journal)
                    });
                    let _ = tx.send(result);
                    wake.request_repaint();
                });
            match spawned {
                Ok(worker) => {
                    slot.pending = Some((key.clone(), rx));
                    slot.worker = Some(worker);
                    slot.cancel = Some(cancel);
                }
                Err(e) => {
                    log::error!("the award views worker could not start: {e}");
                    slot.failed = Some((key.clone(), e.to_string()));
                }
            }
        }
        slot.ready
            .as_ref()
            .filter(|(k, _)| k.0 == key.0)
            .map(|(_, views)| std::sync::Arc::clone(views))
    });
    if let Some(e) = error {
        let lang = app.gui.appearance.language;
        app.gui.chrome.status_message =
            Some(Msg::new(key::AWARDS_VIEWS_ERROR).arg("err", e).text(lang));
    }
    views
}

/// Widoki albo komunikat o liczeniu w tle; `10B.1b` (`B-06`): po błędzie odczytu — komunikat
/// i „Ponów” zamiast wiecznego „Ładowanie…”.
fn views_or_loading(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    lang: Language,
) -> Option<std::sync::Arc<AwardViews>> {
    let views = award_views(app, ui.ctx());
    if views.is_none() {
        let key: ViewsKey = (app.active_journal.id.clone(), app.log_view.log_revision);
        let failure = VIEWS.with_borrow(|slot| {
            slot.failed
                .as_ref()
                .filter(|(k, _)| *k == key)
                .map(|(_, error)| error.clone())
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if let Some(error) = failure {
                ui.colored_label(
                    ui.palette().danger,
                    Msg::new(key::AWARDS_VIEWS_ERROR)
                        .arg("err", error)
                        .text(lang),
                );
                if ui.button(tr(key::COMMON_RETRY, lang)).clicked() {
                    VIEWS.with_borrow_mut(|slot| slot.failed = None);
                    ui.ctx().request_repaint();
                }
            } else {
                ui.spinner();
                ui.label(tr(key::AWARDS_VIEWS_LOADING, lang));
            }
        });
    }
    views
}

/// Widoki dyplomów starej bazy są nieaktualne po podmianie pliku (`10B.1b`, `B-06`): wynik,
/// odczyt w toku i błąd znikają (spóźniony wynik trafia do zerwanego kanału). Wątek w toku
/// zostaje do [`shutdown_award_views_worker`]. Wyłącznie wątek UI (stan `thread_local`).
pub(crate) fn reset_award_views() {
    VIEWS.with_borrow_mut(|slot| {
        if let Some(cancel) = slot.cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        slot.ready = None;
        slot.pending = None;
        slot.failed = None;
    });
}

/// Zamknięcie programu (`B-06`): reset widoków i dołączenie wątku `award-views` w czasie
/// `timeout` (po zamknięciu `DbHandle` jego odczyt kończy się od razu). `true` — brak wątku
/// albo dołączony.
pub(crate) fn shutdown_award_views_worker(timeout: std::time::Duration) -> bool {
    reset_award_views();
    let Some(worker) = VIEWS.with_borrow_mut(|slot| slot.worker.take()) else {
        return true;
    };
    let deadline = std::time::Instant::now() + timeout;
    while !worker.is_finished() {
        if std::time::Instant::now() >= deadline {
            log::warn!("the award views worker is still running at exit; detached");
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = worker.join();
    true
}

fn entity_names(app: &SpLogApp) -> EntityNames {
    let Some(index) = app.log_index() else {
        return EntityNames::default();
    };
    let stamp = app.log.index_stamp;
    if let Some(names) = ENTITY_NAMES.with_borrow(|cache| {
        cache
            .as_ref()
            .filter(|(cached, _)| *cached == stamp)
            .map(|(_, names)| std::rc::Rc::clone(names))
    }) {
        return names;
    }
    let countries = &index.interners().country;
    let mut names = std::collections::HashMap::new();
    for entry in index.entries() {
        if entry.dxcc != crate::core::log_index::NO_DXCC {
            names
                .entry(entry.dxcc)
                .or_insert_with(|| countries.value(u32::from(entry.country)));
        }
    }
    let names = std::rc::Rc::new(names);
    ENTITY_NAMES.set(Some((stamp, std::rc::Rc::clone(&names))));
    names
}

/// Etykieta encji: numer DXCC i nazwa kraju (strefa CQ — sam numer).
fn entity_label(names: &std::collections::HashMap<u16, String>, entity: &str) -> String {
    let extra = match entity {
        "4U1V" => "Vienna Intl Ctr",
        "GM/S" => "Shetland Islands",
        "IG9" => "African Italy",
        "IT9" => "Sicily",
        "JW/B" => "Bear Island",
        "TA1" => "European Turkey",
        _ => "",
    };
    if !extra.is_empty() {
        return format!("{entity} {extra}");
    }
    match entity.parse::<u16>().ok().and_then(|code| names.get(&code)) {
        Some(name) if !name.is_empty() => format!("{entity} {name}"),
        _ => entity.to_string(),
    }
}

fn sponsor_names(lang: Language) -> [&'static str; 5] {
    [
        tr(key::AWARDS_SPONSOR_PAPER, lang),
        tr(key::AWARDS_SPONSOR_LOTW, lang),
        tr(key::AWARDS_SPONSOR_EQSL, lang),
        tr(key::AWARDS_SPONSOR_ARRL_CQ, lang),
        tr(key::AWARDS_SPONSOR_ANY, lang),
    ]
}

fn selected_sponsor(app: &SpLogApp) -> crate::core::awards::Sponsor {
    SPONSORS[app.gui.windows.awards_sponsor.min(SPONSORS.len() - 1)]
}

/// Przełącznik sponsora i rozdział potwierdzeń per sponsor (encje DXCC i strefy CQ).
fn render_sponsor_bar(app: &mut SpLogApp, ui: &mut egui::Ui, views: &AwardViews, lang: Language) {
    let palette = ui.palette();
    let names = sponsor_names(lang);
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(tr(key::AWARDS_SPONSOR_LABEL, lang)).strong());
        for (i, name) in names.iter().enumerate() {
            ui.selectable_value(&mut app.gui.windows.awards_sponsor, i, *name);
        }
    });
    let selected = app.gui.windows.awards_sponsor.min(SPONSORS.len() - 1);
    egui::Grid::new("awards_sponsor_breakdown")
        .striped(true)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(tr(key::AWARDS_BREAKDOWN_TITLE, lang))
                    .strong()
                    .color(palette.accent),
            );
            ui.label(tr(key::AWARDS_STATUS_WORKED, lang));
            for name in names {
                ui.label(name);
            }
            ui.end_row();
            for (label, breakdown) in [
                (tr(key::AWARDS_TAB_DXCC, lang), &views.dxcc_breakdown),
                (tr(key::AWARDS_TAB_WAZ, lang), &views.waz_breakdown),
            ] {
                ui.label(label);
                ui.label(breakdown.worked.to_string());
                for (i, confirmed) in breakdown.confirmed.iter().enumerate() {
                    let text = egui::RichText::new(confirmed.to_string());
                    ui.label(if i == selected {
                        text.strong().color(palette.success)
                    } else {
                        text
                    });
                }
                ui.end_row();
            }
        });
    ui.add_space(4.0);
}

/// Komórka statusu (klikalna).
fn status_cell(ui: &mut egui::Ui, status: SlotStatus) -> egui::Response {
    let palette = ui.palette();
    let text = match status {
        SlotStatus::Confirmed => egui::RichText::new("✔").color(palette.success).strong(),
        SlotStatus::Worked => egui::RichText::new("●").color(palette.warning),
        SlotStatus::Needed => egui::RichText::new("-").color(palette.text_muted),
    };
    ui.add(egui::Label::new(text).sense(egui::Sense::click()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GridKind {
    Dxcc,
    /// Kraje CQ DX Marathon.
    Marathon,
    Zone,
    Dok,
}

fn award_entity(kind: GridKind, entity: &str) -> Option<AwardEntity> {
    match kind {
        GridKind::Dxcc => entity.parse().ok().map(AwardEntity::Dxcc),
        GridKind::Marathon => AwardEntity::of_marathon(entity),
        GridKind::Zone => entity.parse().ok().map(AwardEntity::Zone),
        // Szczegóły DOK-u biorą QSO z samego widoku.
        GridKind::Dok => Some(AwardEntity::Dxcc(230)),
    }
}

/// Kliknięta komórka widoku: filtr szczegółów i tytuł.
pub(crate) type Clicked = Option<(AwardCell, String)>;

/// Encje (zrobione / potwierdzone) na każdym paśmie siatki.
fn render_band_totals(
    ui: &mut egui::Ui,
    grid: &BandGrid,
    sponsor: crate::core::awards::Sponsor,
    lang: Language,
    target: Option<usize>,
) {
    let palette = ui.palette();
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(tr(key::AWARDS_CONFIRMED_PER_BAND, lang)).strong());
        for (band, (worked, confirmed)) in grid.bands.iter().zip(grid.band_totals(sponsor)) {
            match target {
                Some(target) => {
                    ui.label(egui::RichText::new(*band).strong().color(palette.accent));
                    let progress = (confirmed as f32 / target as f32).min(1.0);
                    ui.add(
                        egui::ProgressBar::new(progress)
                            .desired_width(90.0)
                            .text(format!("{confirmed} / {target}")),
                    );
                }
                None => {
                    ui.label(
                        egui::RichText::new(format!("{band} {confirmed}/{worked}"))
                            .color(palette.text_muted),
                    );
                }
            }
        }
    });
}

/// Siatka encja × pasmo (wirtualizowana); zwraca klikniętą komórkę albo wiersz.
fn render_band_grid(
    ui: &mut egui::Ui,
    grid: &BandGrid,
    kind: GridKind,
    sponsor: crate::core::awards::Sponsor,
    names: &std::collections::HashMap<u16, String>,
    lang: Language,
    salt: &str,
) -> Clicked {
    let palette = ui.palette();
    let mut clicked: Clicked = None;
    let entity_header = match kind {
        GridKind::Dxcc | GridKind::Marathon => tr(key::AWARDS_COL_ENTITY, lang),
        GridKind::Zone => tr(key::AWARDS_COL_ZONE, lang),
        GridKind::Dok => tr(key::QSO_DOK, lang),
    };
    let label_of = |entity: &str| match kind {
        GridKind::Dxcc | GridKind::Marathon => entity_label(names, entity),
        GridKind::Zone => format!("Z{entity:0>2}"),
        GridKind::Dok => entity.to_string(),
    };
    let all_bands: Vec<String> = grid.bands.iter().map(ToString::to_string).collect();
    ui.push_id(salt, |ui| {
        egui_extras::TableBuilder::new(ui)
            .striped(true)
            .max_scroll_height(300.0)
            .cell_layout(egui::Layout::centered_and_justified(
                egui::Direction::LeftToRight,
            ))
            .column(egui_extras::Column::auto().at_least(160.0))
            .columns(egui_extras::Column::exact(40.0), grid.bands.len())
            .column(egui_extras::Column::exact(56.0))
            .header(20.0, |mut header| {
                header.col(|ui| {
                    ui.label(egui::RichText::new(entity_header).strong());
                });
                for band in &grid.bands {
                    header.col(|ui| {
                        ui.label(egui::RichText::new(*band).strong().color(palette.accent));
                    });
                }
                header.col(|ui| {
                    ui.label(egui::RichText::new(tr(key::AWARDS_COL_TOTAL, lang)).strong());
                });
            })
            .body(|body| {
                body.rows(20.0, grid.rows.len(), |mut row| {
                    let index = row.index();
                    let Some(item) = grid.rows.get(index) else {
                        return;
                    };
                    let label = label_of(&item.entity);
                    let entity = award_entity(kind, &item.entity);
                    row.col(|ui| {
                        let response = ui.add(
                            egui::Label::new(egui::RichText::new(label.as_str()).monospace())
                                .truncate()
                                .sense(egui::Sense::click()),
                        );
                        if response.clicked()
                            && let Some(entity) = entity
                        {
                            clicked = Some((
                                AwardCell {
                                    entity,
                                    bands: all_bands.clone(),
                                    mode_class: None,
                                    year: None,
                                },
                                label.clone(),
                            ));
                        }
                    });
                    for (column, band) in grid.bands.iter().enumerate() {
                        row.col(|ui| {
                            if status_cell(ui, grid.status(index, column, sponsor)).clicked()
                                && let Some(entity) = entity
                            {
                                clicked = Some((
                                    AwardCell {
                                        entity,
                                        bands: vec![(*band).to_string()],
                                        mode_class: None,
                                        year: None,
                                    },
                                    format!("{label} · {band}"),
                                ));
                            }
                        });
                    }
                    row.col(|ui| {
                        let total = item.total();
                        ui.label(
                            egui::RichText::new(format!("{} QSO", total.worked))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                });
            });
    });
    clicked
}

/// Otwiera leniwe szczegóły klikniętej komórki: filtr `LogIndex` w RAM (bez SQL).
pub(crate) fn open_detail(app: &mut SpLogApp, clicked: Clicked) {
    let Some((cell, title)) = clicked else {
        return;
    };
    let ids = app
        .log_index()
        .map(|index| views::award_cell_ids(index, &cell))
        .unwrap_or_default();
    let sponsor = selected_sponsor(app);
    app.gui.windows.awards_detail = Some(crate::gui::state::windows::AwardDetail {
        journal_id: app.active_journal.id.clone(),
        title,
        ids,
        page: 0,
        sponsor,
    });
}

fn render_tab_challenge(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let Some(views) = views_or_loading(app, ui, lang) else {
        return;
    };
    render_sponsor_bar(app, ui, &views, lang);
    let sponsor = selected_sponsor(app);
    let (worked, confirmed) = views.challenge.slot_totals(sponsor);
    ui.label(
        Msg::new(key::AWARDS_BAND_SLOTS_SUMMARY)
            .arg("worked", worked)
            .arg("confirmed", confirmed)
            .text(lang),
    );
    render_band_totals(ui, &views.challenge, sponsor, lang, None);
    let names = entity_names(app);
    let clicked = render_band_grid(
        ui,
        &views.challenge,
        GridKind::Dxcc,
        sponsor,
        &names,
        lang,
        "awards_challenge",
    );
    open_detail(app, clicked);
}

fn render_tab_five_band_dxcc(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let Some(views) = views_or_loading(app, ui, lang) else {
        return;
    };
    render_sponsor_bar(app, ui, &views, lang);
    let sponsor = selected_sponsor(app);
    let grid = &views.five_band_dxcc;
    let done = grid
        .band_totals(sponsor)
        .iter()
        .filter(|(_, confirmed)| *confirmed >= views::FIVE_BAND_DXCC_TARGET)
        .count();
    ui.label(
        Msg::new(key::AWARDS_FIVE_DXCC_SUMMARY)
            .arg("target", views::FIVE_BAND_DXCC_TARGET)
            .arg("done", done)
            .text(lang),
    );
    render_band_totals(ui, grid, sponsor, lang, Some(views::FIVE_BAND_DXCC_TARGET));
    let names = entity_names(app);
    let clicked = render_band_grid(
        ui,
        grid,
        GridKind::Dxcc,
        sponsor,
        &names,
        lang,
        "awards_five_band_dxcc",
    );
    open_detail(app, clicked);
}

fn render_tab_five_band_waz(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let Some(views) = views_or_loading(app, ui, lang) else {
        return;
    };
    render_sponsor_bar(app, ui, &views, lang);
    let sponsor = selected_sponsor(app);
    let grid = &views.five_band_waz;
    let (worked, confirmed) = grid.slot_totals(sponsor);
    ui.label(
        Msg::new(key::AWARDS_FIVE_WAZ_SUMMARY)
            .arg("confirmed", confirmed)
            .arg("total", views::FIVE_BAND_WAZ_SLOTS)
            .arg("worked", worked)
            .text(lang),
    );
    render_band_totals(ui, grid, sponsor, lang, Some(40));
    let clicked = render_band_grid(
        ui,
        grid,
        GridKind::Zone,
        sponsor,
        &std::collections::HashMap::new(),
        lang,
        "awards_five_band_waz",
    );
    open_detail(app, clicked);
}

fn render_tab_marathon(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    let Some(views) = views_or_loading(app, ui, lang) else {
        return;
    };
    let Some(newest) = views.marathon.first().map(|m| m.year) else {
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new(tr(key::AWARDS_MARATHON_EMPTY, lang)).color(palette.text_muted),
        );
        return;
    };
    let mut year = app
        .gui
        .windows
        .awards_marathon_year
        .filter(|y| views.marathon.iter().any(|m| m.year == *y))
        .unwrap_or(newest);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(key::AWARDS_MARATHON_YEAR, lang)).strong());
        a11y::named(
            egui::ComboBox::from_id_salt("awards_marathon_year")
                .selected_text(year.to_string())
                .show_ui(ui, |ui| {
                    for m in &views.marathon {
                        ui.selectable_value(&mut year, m.year, m.year.to_string());
                    }
                })
                .response,
            tr(key::AWARDS_MARATHON_YEAR, lang),
        );
    });
    app.gui.windows.awards_marathon_year = Some(year);
    let Some(result) = views.marathon.iter().find(|m| m.year == year) else {
        return;
    };
    ui.label(
        egui::RichText::new(
            Msg::new(key::AWARDS_MARATHON_SUMMARY)
                .arg("dxcc", result.dxcc)
                .arg("waz", result.waz)
                .arg("score", result.score())
                .text(lang),
        )
        .strong()
        .size(13.0)
        .color(palette.accent),
    );
    ui.add_space(4.0);
    let names = entity_names(app);
    let lists = views
        .marathon_entities
        .get(&year)
        .cloned()
        .unwrap_or_default();
    let mut clicked: Clicked = None;
    ui.columns(2, |columns| {
        for (side, (column, (heading, entities, kind))) in columns
            .iter_mut()
            .zip([
                (
                    key::AWARDS_MARATHON_ENTITIES,
                    &lists.dxcc,
                    GridKind::Marathon,
                ),
                (key::AWARDS_MARATHON_ZONES, &lists.waz, GridKind::Zone),
            ])
            .enumerate()
        {
            column.label(
                egui::RichText::new(Msg::new(heading).arg("year", year).text(lang)).strong(),
            );
            egui::ScrollArea::vertical()
                .id_salt(("awards_marathon_list", side))
                .max_height(260.0)
                .show(column, |ui| {
                    for entity in entities {
                        let label = match kind {
                            GridKind::Dxcc | GridKind::Marathon => entity_label(&names, entity),
                            GridKind::Zone => format!("Z{entity:0>2}"),
                            GridKind::Dok => entity.clone(),
                        };
                        let response = ui.add(
                            egui::Label::new(egui::RichText::new(label.as_str()).monospace())
                                .sense(egui::Sense::click()),
                        );
                        if response.clicked()
                            && let Some(entity) = award_entity(kind, entity)
                        {
                            clicked = Some((
                                AwardCell {
                                    entity,
                                    bands: Vec::new(),
                                    mode_class: None,
                                    year: Some(year),
                                },
                                format!("{label} · {year}"),
                            ));
                        }
                    }
                });
        }
    });
    open_detail(app, clicked);
}

fn render_tab_entity_matrix(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    let Some(views) = views_or_loading(app, ui, lang) else {
        return;
    };
    render_sponsor_bar(app, ui, &views, lang);
    let Some(first) = views.entity_modes.first() else {
        ui.label(egui::RichText::new(tr(key::AWARDS_MATRIX_EMPTY, lang)).color(palette.text_muted));
        return;
    };
    let sponsor = selected_sponsor(app);
    let names = entity_names(app);
    let mut selected = app
        .gui
        .windows
        .awards_matrix_entity
        .clone()
        .filter(|e| views.entity_modes.iter().any(|row| row.entity == *e))
        .unwrap_or_else(|| first.entity.clone());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(key::AWARDS_MATRIX_ENTITY, lang)).strong());
        a11y::named(
            egui::ComboBox::from_id_salt("awards_matrix_entity")
                .selected_text(entity_label(&names, &selected))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for row in &views.entity_modes {
                        ui.selectable_value(
                            &mut selected,
                            row.entity.clone(),
                            entity_label(&names, &row.entity),
                        );
                    }
                })
                .response,
            tr(key::AWARDS_MATRIX_ENTITY, lang),
        );
    });
    app.gui.windows.awards_matrix_entity = Some(selected.clone());
    let Some(row) = views.entity_modes.iter().find(|r| r.entity == selected) else {
        return;
    };
    let label = entity_label(&names, &selected);
    let entity = award_entity(GridKind::Dxcc, &selected);
    let mut clicked: Clicked = None;
    egui::Grid::new("awards_entity_matrix")
        .striped(true)
        .spacing([18.0, 4.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new(tr(key::AWARDS_COL_BAND, lang)).strong());
            for mode in &MATRIX_MODES[..views::MODE_CLASSES] {
                ui.label(egui::RichText::new(*mode).strong());
            }
            ui.end_row();
            for (band_row, band) in views::MATRIX_BANDS.iter().enumerate() {
                ui.label(egui::RichText::new(*band).strong().color(palette.accent));
                for (class, mode) in MATRIX_MODES[..views::MODE_CLASSES].iter().enumerate() {
                    let counters = row
                        .cells
                        .get(band_row)
                        .map(|c| c[class])
                        .unwrap_or_default();
                    if status_cell(ui, SlotStatus::of(&counters, sponsor)).clicked()
                        && let Some(entity) = entity
                    {
                        clicked = Some((
                            AwardCell {
                                entity,
                                bands: vec![(*band).to_string()],
                                mode_class: Some(class),
                                year: None,
                            },
                            format!("{label} · {band} · {mode}"),
                        ));
                    }
                }
                ui.end_row();
            }
        });
    open_detail(app, clicked);
}

/// Panel leniwych szczegółów: strona `id` (od najnowszego) czytana przez cache stron i pulę RO
/// (`qsos_by_ids`, porcje `IN ≤ 200`).
fn render_award_detail(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let palette = ui.palette();
    let journal = app.active_journal.id.clone();
    if app
        .gui
        .windows
        .awards_detail
        .as_ref()
        .is_some_and(|d| d.journal_id != journal)
    {
        app.gui.windows.awards_detail = None;
    }
    ui.separator();
    let Some(detail) = app.gui.windows.awards_detail.clone() else {
        ui.label(egui::RichText::new(tr(key::AWARDS_DETAIL_HINT, lang)).color(palette.text_muted));
        return;
    };
    let pages = views::detail_pages(detail.ids.len());
    let mut page = detail.page.min(pages - 1);
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(
                Msg::new(key::AWARDS_DETAIL_TITLE)
                    .arg("title", &detail.title)
                    .arg("count", detail.ids.len())
                    .text(lang),
            )
            .strong()
            .color(palette.accent),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(tr(key::BTN_CLOSE, lang)).clicked() {
                close = true;
            }
            if ui
                .add_enabled(
                    page + 1 < pages,
                    egui::Button::new(tr(key::AWARDS_DETAIL_NEXT, lang)),
                )
                .clicked()
            {
                page += 1;
            }
            ui.label(
                Msg::new(key::AWARDS_DETAIL_PAGE)
                    .arg("page", page + 1)
                    .arg("pages", pages)
                    .text(lang),
            );
            if ui
                .add_enabled(
                    page > 0,
                    egui::Button::new(tr(key::AWARDS_DETAIL_PREV, lang)),
                )
                .clicked()
            {
                page -= 1;
            }
        });
    });
    let mut ids = views::detail_page(&detail.ids, page).to_vec();
    let rows = app.log_rows_by_id(&ids);
    let gone: Vec<i64> = if app.log.page_error.is_some() {
        Vec::new()
    } else {
        ids.extract_if(.., |id| !rows.contains_key(id)).collect()
    };
    crate::gui::logbook_table::render_page_error(app, ui);
    // `B-07`: sponsor z chwili otwarcia, nie bieżący przełącznik (ukryty na zakładce „Inne”).
    let sponsor = detail.sponsor;
    egui::ScrollArea::vertical()
        .id_salt("awards_detail_scroll")
        .max_height(200.0)
        .show(ui, |ui| {
            egui::Grid::new("awards_detail_grid")
                .striped(true)
                .spacing([14.0, 2.0])
                .show(ui, |ui| {
                    for k in [
                        key::AWARDS_COL_CALLSIGN,
                        key::AWARDS_COL_QSO_DATE,
                        key::AWARDS_COL_BAND,
                        key::AWARDS_COL_MODE,
                        key::AWARDS_COL_STATUS,
                    ] {
                        ui.label(
                            egui::RichText::new(tr(k, lang))
                                .strong()
                                .color(palette.text_muted),
                        );
                    }
                    ui.end_row();
                    for id in &ids {
                        let Some(q) = rows.get(id) else {
                            ui.label("…");
                            ui.end_row();
                            continue;
                        };
                        let c = crate::core::awards::Confirmations::of(q);
                        let counters = crate::core::awards::Counters {
                            worked: 1,
                            paper: u32::from(c.paper),
                            lotw: u32::from(c.lotw),
                            eqsl: u32::from(c.eqsl),
                        };
                        ui.label(
                            egui::RichText::new(q.callsign.as_str())
                                .monospace()
                                .strong(),
                        );
                        ui.label(q.qso_date.as_str());
                        ui.label(q.band.as_str());
                        ui.label(q.mode.as_str());
                        if counters.confirmed(sponsor) {
                            ui.colored_label(
                                palette.success,
                                tr(key::AWARDS_STATUS_CONFIRMED, lang),
                            );
                        } else {
                            ui.colored_label(palette.warning, tr(key::AWARDS_STATUS_WORKED, lang));
                        }
                        ui.end_row();
                    }
                });
        });
    if let Some(detail) = app.gui.windows.awards_detail.as_mut() {
        detail.page = page;
        // QSO usunięte z dziennika znika też z otwartych szczegółów.
        detail.ids.retain(|id| !gone.contains(id));
        if close || detail.ids.is_empty() {
            app.gui.windows.awards_detail = None;
        }
    }
}

const MATRIX_BANDS: &[&str] = &views::MATRIX_BANDS;
const MATRIX_MODES: &[&str] = &["CW", "SSB", "DIGI", "MIXED"];

/// Worked and confirmed cells of the DXCC band/mode matrix plus QSOs per band.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BandModeMatrix {
    worked: Vec<[bool; 4]>,
    confirmed: Vec<[bool; 4]>,
    band_counts: Vec<usize>,
}

/// Matrix column for a mode: 0 CW, 1 phone, 2 data (`core::awards::views::mode_class`).
fn mode_column(mode: &str) -> usize {
    views::mode_class(mode)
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
    /// QSO bez kraju liczy się tylko do liczby QSO pasma.
    fn add(&mut self, band_row: usize, mode_col: usize, has_country: bool, is_confirmed: bool) {
        if let (Some(count), Some(worked), Some(confirmed)) = (
            self.band_counts.get_mut(band_row),
            self.worked.get_mut(band_row),
            self.confirmed.get_mut(band_row),
        ) {
            *count += 1;
            for column in [mode_col, 3] {
                worked[column] |= has_country;
                confirmed[column] |= has_country && is_confirmed;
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
        let is_confirmed = q.lotw_qsl_rcvd == "Y" || q.qsl_rcvd == "Y";
        let has_country = q.dxcc.is_some_and(|dxcc| dxcc > 0);
        matrix.add(bi, mode_column(&q.mode), has_country, is_confirmed);
    }
    matrix
}

/// Macierz z `LogIndex` (`v1.5.0` #5): pasmo i emisja z internerów (każda wartość liczona
/// raz). Jak licznik DXCC: tylko QSO z krajem, potwierdzenie kartą albo w LoTW.
fn compute_band_mode_matrix_from_index(index: &crate::core::log_index::LogIndex) -> BandModeMatrix {
    use crate::core::log_index::{NO_DXCC, flags};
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
        let is_confirmed = entry.flags & (flags::LOTW_Y | flags::QSL_Y) != 0;
        let has_country = !matches!(entry.dxcc, 0 | NO_DXCC);
        matrix.add(*bi, column, has_country, is_confirmed);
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
        q.dxcc = Some(269);
        q
    }

    /// `D-12-MED-05`: macierz pokazuje to, co liczy licznik DXCC — tylko QSO z krajem i bez
    /// potwierdzeń z eQSL.
    #[test]
    fn v160_7b_the_matrix_counts_like_the_dxcc_counter() {
        let mut card = qso("20m", "CW", false);
        card.eqsl_qsl_rcvd = "Y".to_string();
        let mut nowhere = qso("40m", "CW", true);
        nowhere.dxcc = None;
        let mut sea = qso("15m", "CW", true);
        sea.dxcc = Some(0);
        let matrix = compute_band_mode_matrix(&[card, nowhere, sea]);
        let row = |band: &str| matrix_band_row(band).unwrap();
        assert_eq!(matrix.worked[row("20m")], [true, false, false, true]);
        assert_eq!(matrix.confirmed[row("20m")], [false; 4]);
        for band in ["40m", "15m"] {
            assert_eq!(matrix.worked[row(band)], [false; 4], "{band}");
        }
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
