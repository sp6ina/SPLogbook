// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pod polem znaku (`v1.6.0`, Bramka `#2`): podpowiedzi stacji i siatka „zrobione”.

use super::SpLogApp;
use crate::core::awards::views::{MODE_CLASSES, SlotStatus};
use crate::core::call_suggestions::{Fit, Known, Source, Suggestion, is_pattern, suggest};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::scp::CallIndex;
use crate::core::worked_grid::{BandRow, Facts, WorkedGrid};
use crate::gui::a11y;
use crate::gui::contest_spot_view::assess_contest;
use crate::gui::drill_filter::{DrillFilter, WorkedSlot};
use crate::gui::spot_status::class_name;
use crate::gui::state::entry::{CallSuggestions, WorkedGridKey, WorkedPanel};
use crate::gui::theme::{Palette, ext::ThemeExt};
use eframe::egui;
use std::collections::HashSet;

/// Najwięcej pasujących stacji i poprawek na liście.
const MATCHES: usize = 6;
const CORRECTIONS: usize = 4;

const fn source_icon(source: Source) -> &'static str {
    match source {
        Source::Spot => "📡",
        Source::CallHistory => "📋",
        Source::OwnLog => "📖",
        Source::MasterScp => "☆",
    }
}

/// Symbol i nazwa stanu komórki: sens nie zależy od koloru.
const fn status_mark(status: SlotStatus) -> (&'static str, Key) {
    match status {
        SlotStatus::Needed => ("·", key::WORKED_GRID_NEEDED),
        SlotStatus::Worked => ("○", key::WORKED_GRID_WORKED),
        SlotStatus::Confirmed => ("●", key::WORKED_GRID_CONFIRMED),
    }
}

const fn status_color(status: SlotStatus, palette: &Palette) -> egui::Color32 {
    match status {
        SlotStatus::Needed => palette.text_muted,
        SlotStatus::Worked => palette.warning,
        SlotStatus::Confirmed => palette.success,
    }
}

/// `YYYYMMDD` jako `YYYY-MM-DD`; inny zapis bez zmian.
fn shown_date(date: &str) -> String {
    match (date.len(), date.is_ascii()) {
        (8, true) => format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]),
        _ => date.to_string(),
    }
}

impl SpLogApp {
    /// Podpowiedzi do wpisu w polu znaku; wołane tylko po zmianie wpisu.
    pub(crate) fn refresh_call_suggestions(&mut self, entry: &str) {
        let now = jiff::Timestamp::now().as_second();
        let oldest = now - self.config.cluster_spots.max_age_secs();
        let band = &self.entry.band;
        let fresh = self
            .cluster
            .spots
            .iter()
            .filter(|spot| spot.received_at >= oldest && spot.band.eq_ignore_ascii_case(band));
        let spots: HashSet<&str> = fresh.map(|spot| spot.dx_call.as_str()).collect();
        let found = {
            let scp = self
                .services
                .scp_engine
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let history = self.contest.history.data.as_deref();
            let no_history = CallIndex::default();
            let known = Known {
                spots,
                history: history.map_or(&no_history, |data| &data.calls),
                in_history: &|call| history.is_some_and(|data| data.contains(call)),
                in_log: &|call| self.is_worked_call(call),
                scp: &scp,
            };
            suggest(entry, &known, MATCHES, CORRECTIONS)
        };
        self.entry.suggestions = CallSuggestions {
            list: found,
            band: self.entry.band.clone(),
        };
    }

    /// Spoty podpowiada się tylko z bieżącego pasma, więc po jego zmianie lista powstaje od nowa.
    pub(crate) fn refresh_suggestions_of_other_band(&mut self) {
        let entry = &self.entry;
        if entry.suggestions.is_empty() || entry.suggestions.band == entry.band {
            return;
        }
        let call = entry.callsign.trim().to_uppercase();
        self.refresh_call_suggestions(&call);
    }

    /// Wpisuje stację w pole znaku i zostawia w nim fokus.
    pub(crate) fn insert_suggestion(&mut self, call: &str) {
        self.entry.callsign = call.to_string();
        self.on_callsign_changed();
        self.entry.focus_callsign_requested = true;
    }

    /// Najlepsza podpowiedź inna niż to, co już jest w polu.
    pub(crate) fn best_suggestion(&self) -> Option<&Suggestion> {
        let entry = self.entry.callsign.trim();
        let mut suggestions = self.entry.suggestions.iter();
        suggestions.find(|s| !s.call.eq_ignore_ascii_case(entry))
    }

    /// `Ctrl+G`: wstawia najlepszą podpowiedź.
    pub(crate) fn insert_best_suggestion(&mut self) {
        if let Some(call) = self.best_suggestion().map(|s| s.call.clone()) {
            self.insert_suggestion(&call);
        }
    }

    fn suggestion_reason(&self, suggestion: &Suggestion, lang: Language) -> String {
        let fit = match suggestion.fit {
            Fit::Start => tr(key::SUGGEST_FIT_START, lang).to_string(),
            Fit::Inside => tr(key::SUGGEST_FIT_INSIDE, lang).to_string(),
            Fit::Near(count) => Msg::new(key::SUGGEST_FIT_NEAR)
                .arg("count", count)
                .text(lang),
        };
        let sources = suggestion.sources.iter().map(|source| {
            let text = match source {
                Source::Spot => Msg::new(key::SUGGEST_FROM_SPOT)
                    .arg("band", &self.entry.suggestions.band)
                    .text(lang),
                Source::CallHistory => tr(key::SUGGEST_FROM_HISTORY, lang).to_string(),
                Source::OwnLog => tr(key::SUGGEST_FROM_LOG, lang).to_string(),
                Source::MasterScp => "MASTER.SCP".to_string(),
            };
            format!("{} {text}", source_icon(*source))
        });
        let mut lines = vec![fit];
        lines.extend(sources);
        lines.join("\n")
    }

    /// Lista podpowiedzi; najwyżej `limit`. Przyciski są poza kolejnością `Tab`: z klawiatury
    /// działa `Ctrl+G`.
    pub(crate) fn render_call_suggestions(&mut self, ui: &mut egui::Ui, limit: usize) {
        self.refresh_suggestions_of_other_band();
        if self.entry.suggestions.is_empty() {
            return;
        }
        let lang = self.gui.appearance.language;
        let palette = ui.palette();
        let best = self.best_suggestion().map(|s| s.call.clone());
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            let title = egui::RichText::new(tr(key::SUGGEST_TITLE, lang));
            ui.label(title.small().color(palette.text_muted));
            for suggestion in self.entry.suggestions.iter().take(limit) {
                let near = matches!(suggestion.fit, Fit::Near(_));
                let icon = suggestion.sources.first().map_or("", |s| source_icon(*s));
                let mark = if near { "≈" } else { "" };
                let text = egui::RichText::new(format!("{icon}{mark}{}", suggestion.call))
                    .small()
                    .monospace()
                    .color(if near {
                        palette.warning
                    } else {
                        palette.accent
                    });
                let chip = ui.add(egui::Button::new(text).small().sense(egui::Sense::CLICK));
                let is_best = best.as_ref() == Some(&suggestion.call);
                let reason = || {
                    let mut reason = self.suggestion_reason(suggestion, lang);
                    if is_best {
                        reason.push('\n');
                        let action = crate::gui::shortcuts::AppAction::BestSuggestion;
                        reason.push_str(&self.with_shortcut(key::SUGGEST_SHORTCUT, action));
                    }
                    reason
                };
                let chip = a11y::named_with(chip, || {
                    format!("{}: {}", suggestion.call, reason().replace('\n', "; "))
                });
                if chip
                    .on_hover_ui(|ui| {
                        ui.label(reason());
                    })
                    .clicked()
                {
                    picked = Some(suggestion.call.clone());
                }
            }
        });
        if let Some(call) = picked {
            self.insert_suggestion(&call);
        }
    }

    /// Odświeża siatkę „zrobione”, gdy zmienił się znak, pasmo, emisja albo dziennik.
    /// `false`: dziennik jeszcze się wczytuje.
    fn refresh_worked_grid(&mut self) -> bool {
        if self.log.index.is_none() {
            return false;
        }
        let contest = self.contest_session_qsos().cloned();
        let journal = &self.active_journal.id;
        let sponsor = self.config.cluster_spots.need.confirmation.sponsor();
        let key = WorkedGridKey {
            call: self.entry.callsign.trim().to_uppercase(),
            band: self.entry.band.clone(),
            mode: self.entry.mode.clone(),
            journal: journal.clone(),
            confirmation: self.config.cluster_spots.need.confirmation,
            journal_version: self.cluster.needed.version(journal),
            contest_version: contest
                .as_ref()
                .map(|_| self.cluster.contest.session.current_version()),
            qsos: self.entry.past_qsos_for_active_call.len(),
            qsos_version: self.log.entry_version,
        };
        if self.entry.worked.key.as_ref() == Some(&key) {
            return true;
        }
        let country = self.entry.active_prefix_info.as_ref();
        let snapshot = self.cluster.needed.snapshot(&key.journal);
        let bands = contest.as_ref().map(|_| self.contest_bands());
        let facts = Facts {
            qsos: &self.entry.past_qsos_for_active_call,
            country: country
                .filter(|country| country.dxcc > 0)
                .zip(snapshot)
                .map(|(country, snapshot)| (country.dxcc, &**snapshot)),
            sponsor,
            band: &key.band,
            mode: &key.mode,
            contest_bands: bands.as_deref().unwrap_or_default(),
        };
        let grid = WorkedGrid::build(&facts, |band| {
            let contest = contest.as_deref()?;
            Some(assess_contest(contest, &key.call, band, Some(&key.mode), country).need)
        });
        self.entry.worked.focused = grid.current.unwrap_or_default();
        self.entry.worked.grid = grid;
        self.entry.worked.key = Some(key);
        true
    }

    /// Panel „zrobione”: pasmo × emisja dla stacji i jej kraju. Kliknięcie komórki pokazuje jej
    /// QSO w dzienniku; `Tab` wchodzi do siatki, a strzałki chodzą po komórkach.
    pub(crate) fn render_worked_panel(&mut self, ui: &mut egui::Ui) {
        let call = self.entry.callsign.trim();
        if call.is_empty()
            || is_pattern(call)
            || crate::core::entry_command::is_not_a_callsign(call)
        {
            return;
        }
        if !self.refresh_worked_grid() {
            return;
        }
        let lang = self.gui.appearance.language;
        let country = self.entry.active_prefix_info.as_ref();
        let country = country.map(|info| (info.dxcc, info.country.clone()));
        let title = Msg::new(key::WORKED_GRID_TITLE)
            .arg("call", self.entry.callsign.trim())
            .text(lang);
        let mut picked = None;
        let header = egui::CollapsingHeader::new(title)
            .id_salt("worked_grid")
            .default_open(true);
        header.show(ui, |ui| {
            let worked = &self.entry.worked;
            let last = worked.grid.last.as_ref().map_or_else(
                || tr(key::WORKED_GRID_NEVER, lang).to_string(),
                |last| {
                    Msg::new(key::WORKED_GRID_LAST)
                        .arg("date", shown_date(&last.date))
                        .arg("band", &last.band)
                        .arg("mode", &last.mode)
                        .text(lang)
                },
            );
            ui.label(egui::RichText::new(last).small());
            let target = Target {
                call: self.entry.callsign.trim(),
                country: country.as_ref().map(|(_, name)| name.as_str()),
                lang,
            };
            picked = grid_table(ui, worked, &target);
            ui.label(
                egui::RichText::new(tr(key::WORKED_GRID_LEGEND, lang))
                    .small()
                    .weak(),
            );
        });
        self.entry.worked.focus_moved = false;
        match picked {
            Some(GridEvent::Focus(cell)) => {
                self.entry.worked.focused = cell;
                self.entry.worked.focus_moved = true;
            }
            Some(GridEvent::Show(row, column)) => {
                let row = &self.entry.worked.grid.rows[row];
                let slot = WorkedSlot {
                    call: (column < MODE_CLASSES)
                        .then(|| self.entry.callsign.trim().to_uppercase()),
                    country: country.unwrap_or_default(),
                    band: row.band.clone(),
                    class: column % MODE_CLASSES,
                };
                self.drill_down(DrillFilter::Worked(slot));
            }
            None => {}
        }
    }
}

/// Kogo opisuje siatka.
struct Target<'a> {
    call: &'a str,
    country: Option<&'a str>,
    lang: Language,
}

/// Co operator zrobił z komórką (wiersz, kolumna `0..2 * MODE_CLASSES`).
enum GridEvent {
    Focus((usize, usize)),
    Show(usize, usize),
}

/// Kolumny komórek: stacja, a po niej kraj, jeśli jest znany.
fn columns(grid: &WorkedGrid) -> usize {
    let country = grid.rows.iter().any(|row| row.country.is_some());
    MODE_CLASSES * (1 + usize::from(country))
}

fn cell_status(row: &BandRow, column: usize) -> SlotStatus {
    match (column.checked_sub(MODE_CLASSES), row.country) {
        (Some(class), Some(country)) => country[class],
        _ => row.station[column % MODE_CLASSES].status,
    }
}

/// Pełny opis komórki, dla podpowiedzi i czytnika ekranu.
fn cell_text(row: &BandRow, column: usize, target: &Target<'_>) -> String {
    let lang = target.lang;
    let who = if column < MODE_CLASSES {
        target.call
    } else {
        target
            .country
            .unwrap_or_else(|| tr(key::WORKED_GRID_COUNTRY, lang))
    };
    let (_, status) = status_mark(cell_status(row, column));
    let mut text = format!(
        "{who} · {} · {}: {}",
        row.band,
        class_name(column % MODE_CLASSES, lang),
        tr(status, lang)
    );
    let last = row.station.get(column).map_or("", |cell| &cell.last);
    if !last.is_empty() {
        text.push_str(", ");
        text.push_str(&shown_date(last));
    }
    text
}

fn grid_table(ui: &mut egui::Ui, worked: &WorkedPanel, target: &Target<'_>) -> Option<GridEvent> {
    let grid = &worked.grid;
    let palette = ui.palette();
    let lang = target.lang;
    let caption = |text: &str| egui::RichText::new(text).small().color(palette.text_muted);
    let mut event = None;
    let columns = columns(grid);
    let contest = grid.rows.iter().any(|row| row.contest.is_some());
    egui::Grid::new("worked_grid_cells")
        .num_columns(columns + 1 + usize::from(contest))
        .min_col_width(16.0)
        .spacing([3.0, 1.0])
        .show(ui, |ui| {
            ui.label("");
            let titles = [key::WORKED_GRID_STATION, key::WORKED_GRID_COUNTRY];
            for title in titles.into_iter().take(columns / MODE_CLASSES) {
                ui.label(caption(tr(title, lang)));
                ui.label("");
                ui.label("");
            }
            ui.end_row();
            ui.label("");
            for column in 0..columns {
                let short = ["CW", "PH", "DG"][column % MODE_CLASSES];
                let class = class_name(column % MODE_CLASSES, lang);
                ui.label(caption(short)).on_hover_text(class);
            }
            ui.end_row();
            for (at, row) in grid.rows.iter().enumerate() {
                ui.label(caption(&row.band));
                for column in 0..columns {
                    let new = cell(ui, worked, (at, column), target, &palette);
                    event = new.or(event.take());
                }
                if let Some(need) = row.contest {
                    let name = need.name(lang);
                    let mark = egui::RichText::new(need.symbol()).color(need.color(&palette));
                    let mark = ui.label(mark).on_hover_text(name);
                    a11y::named(mark, &format!("{}: {name}", row.band));
                }
                ui.end_row();
            }
        });
    event
}

fn cell(
    ui: &mut egui::Ui,
    worked: &WorkedPanel,
    (at, column): (usize, usize),
    target: &Target<'_>,
    palette: &Palette,
) -> Option<GridEvent> {
    let grid = &worked.grid;
    let row = &grid.rows[at];
    let status = cell_status(row, column);
    // Tylko jedna komórka przyjmuje `Tab`; po pozostałych chodzi się strzałkami.
    let is_stop = worked.focused == (at, column);
    let is_current = grid.current == Some((at, column % MODE_CLASSES));
    let (symbol, _) = status_mark(status);
    let text = egui::RichText::new(symbol)
        .monospace()
        .color(status_color(status, palette));
    let sense = if is_stop {
        egui::Sense::click()
    } else {
        egui::Sense::CLICK
    };
    let stroke = if is_current {
        egui::Stroke::new(1.5, palette.accent)
    } else {
        egui::Stroke::NONE
    };
    let button = egui::Button::new(text)
        .min_size(egui::vec2(18.0, 16.0))
        .stroke(stroke)
        .sense(sense);
    let id = |cell: (usize, usize)| egui::Id::new("worked_grid_cell").with(cell);
    let response = ui.push_id(id((at, column)), |ui| ui.add(button)).inner;
    let response = a11y::named_with(response, || {
        let text = cell_text(row, column, target);
        if is_current {
            format!("{text} ({})", tr(key::WORKED_GRID_CURRENT, target.lang))
        } else {
            text
        }
    });
    let response = response.on_hover_ui(|ui| {
        ui.label(cell_text(row, column, target));
    });
    if is_stop && worked.focus_moved {
        response.request_focus();
    }
    let mut event = None;
    if response.has_focus() {
        let id = response.id;
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let step = |key| usize::from(ui.input(|i| i.key_pressed(key)));
        let last = (grid.rows.len() - 1, columns(grid) - 1);
        let to = (
            (at + step(egui::Key::ArrowDown))
                .saturating_sub(step(egui::Key::ArrowUp))
                .min(last.0),
            (column + step(egui::Key::ArrowRight))
                .saturating_sub(step(egui::Key::ArrowLeft))
                .min(last.1),
        );
        if to != (at, column) {
            event = Some(GridEvent::Focus(to));
        }
    }
    if response.clicked() && status != SlotStatus::Needed {
        event = Some(GridEvent::Show(at, column));
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_readable() {
        assert_eq!(shown_date("20260301"), "2026-03-01");
        assert_eq!(shown_date(""), "");
        assert_eq!(shown_date("2026"), "2026");
    }

    #[test]
    fn every_symbol_has_a_glyph() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let sources = [
                Source::Spot,
                Source::CallHistory,
                Source::OwnLog,
                Source::MasterScp,
            ];
            let statuses = [
                SlotStatus::Needed,
                SlotStatus::Worked,
                SlotStatus::Confirmed,
            ];
            let marks = sources.map(source_icon).into_iter();
            let marks = marks.chain(statuses.map(|s| status_mark(s).0)).chain(["≈"]);
            // Brakujący znak wygląda jak każdy inny brakujący. `has_glyphs` nie wystarcza: myli się
            // dla znaków z czcionki, w której jest znak zastępczy.
            let drawn = |text: &str| {
                let font = egui::FontId::monospace(12.0);
                let color = ui.palette().text_muted;
                let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, color));
                galley.rows[0].glyphs[0].uv_rect
            };
            let missing = drawn("\u{E123}");
            assert_eq!(missing, drawn("\u{E124}"));
            for text in marks {
                assert_ne!(drawn(text), missing, "{text}");
            }
        });
        output.textures_delta.clear();
    }
}
