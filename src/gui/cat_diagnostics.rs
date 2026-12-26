// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno „Diagnostyka CAT” (D-17/D-18, `v1.5.0` #9, O3/O5/O11/O12).
//!
//! * **Niemodalne:** w trakcie rejestracji można testować połączenie, stroić VFO i logować;
//!   okno nie należy do bramki [`SpLogApp::any_modal_open`].
//! * Migawka buforów jest kopiowana tylko przy otwartym oknie, po zmianie licznika
//!   generacji i najwyżej [`REFRESH_HZ`] razy na sekundę; cała synchronizacja jest w
//!   `src/cat/**` (zero blokad w GUI).
//! * Filtry `TX`/`RX`/`ERR`/`EVENT` dotyczą wyłącznie widoku — raport zawsze zawiera pełny
//!   bufor wszystkich radiów.
//! * Podgląd raportu, „Kopiuj” i „Zapisz raport…” używają **tego samego** ciągu (O11); zapis
//!   następuje wyłącznie po kliknięciu.

use crate::cat::diagnostics_report::{ReportInput, build_report, os_description, report_file_name};
use crate::cat::frame_log::{FrameDirection, FrameEntry, FrameLogSnapshot};
use crate::core::i18n::{Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::time::{Duration, Instant};

/// Najwyżej tyle odświeżeń migawki na sekundę (O3).
pub const REFRESH_HZ: u32 = 4;
const REFRESH_INTERVAL: Duration = Duration::from_millis(1000 / REFRESH_HZ as u64);
/// Stały region `live` ze stanem rejestracji.
pub(crate) const STATUS_ID: &str = "cat_diagnostics_status";
const WINDOW_ID: &str = "cat_diagnostics_window";

/// Stan okna (tylko GUI; bufory żyją w `src/cat/**`).
#[derive(Debug)]
pub struct CatDiagnosticsUi {
    /// Bufory diagnostyki CAT (D-17/D-18): rejestracja wyłączona przy starcie, bez zapisu
    /// między uruchomieniami; ten sam rejestr dla każdego uruchomienia `CatRuntime` (O4).
    pub frame_logs: crate::cat::frame_log::FrameLogRegistry,
    pub is_open: bool,
    /// Widoczność kierunków w kolejności [`FrameDirection::ALL`] (tylko widok).
    pub show: [bool; 4],
    cached: FrameLogSnapshot,
    cached_generation: Option<u64>,
    last_refresh: Option<Instant>,
    /// Wiersze widoku po filtrze: (indeks radia, indeks wpisu).
    rows: Vec<(usize, usize)>,
    rows_filter: Option<[bool; 4]>,
    /// Ostatnio przygotowany, zredagowany raport (podgląd = schowek = plik).
    pub report: Option<String>,
}

impl Default for CatDiagnosticsUi {
    fn default() -> Self {
        Self {
            frame_logs: crate::cat::frame_log::FrameLogRegistry::default(),
            is_open: false,
            show: [true; 4],
            cached: FrameLogSnapshot::default(),
            cached_generation: None,
            last_refresh: None,
            rows: Vec::new(),
            rows_filter: None,
            report: None,
        }
    }
}

impl CatDiagnosticsUi {
    /// Kopiuje migawkę, gdy zmienił się licznik generacji i minął interwał odświeżania.
    pub fn refresh(&mut self, registry: &crate::cat::frame_log::FrameLogRegistry, now: Instant) {
        let generation = registry.generation();
        if self.cached_generation == Some(generation) {
            return;
        }
        if self
            .last_refresh
            .is_some_and(|last| now.duration_since(last) < REFRESH_INTERVAL)
        {
            return;
        }
        self.cached = registry.snapshot();
        self.cached_generation = Some(generation);
        self.last_refresh = Some(now);
        self.rows_filter = None;
    }

    fn visible(&self, direction: FrameDirection) -> bool {
        let index = FrameDirection::ALL
            .iter()
            .position(|d| *d == direction)
            .unwrap_or(0);
        self.show[index]
    }

    /// Wiersze po filtrze widoku (przeliczane po zmianie migawki lub filtra).
    fn filtered_rows(&mut self) -> &[(usize, usize)] {
        if self.rows_filter != Some(self.show) {
            let mut rows = Vec::new();
            for (rig, frames) in self.cached.rigs.iter().enumerate() {
                for (index, entry) in frames.entries.iter().enumerate() {
                    if self.visible(entry.direction) {
                        rows.push((rig, index));
                    }
                }
            }
            rows.sort_by_key(|&(rig, index)| self.cached.rigs[rig].entries[index].since_start);
            self.rows = rows;
            self.rows_filter = Some(self.show);
        }
        &self.rows
    }

    /// Liczba wpisów w migawce (wszystkie radia, bez filtra).
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.cached.rigs.iter().map(|r| r.entries.len()).sum()
    }

    /// Liczba wierszy widocznych po filtrze.
    pub fn visible_count(&mut self) -> usize {
        self.filtered_rows().len()
    }
}

/// Składa zredagowany raport z bieżących migawek (wywoływane po kliknięciu).
#[must_use]
pub fn prepare_report(app: &SpLogApp) -> String {
    let rigs = app
        .config
        .cat_station
        .as_ref()
        .map_or(&[][..], |station| station.rigs.as_slice());
    let hub = app.cat.runtime.snapshot();
    let frames = app.gui.dialogs.cat_diagnostics.frame_logs.snapshot();
    let input = ReportInput {
        identity: crate::core::build_info::BuildIdentity::current(),
        os: os_description(),
        generated_utc: jiff::Timestamp::now(),
        rigs,
        hub: &hub,
        frames: &frames,
    };
    build_report(
        &input,
        &crate::core::crash_report::Redactor::from_environment(),
    )
}

/// Zapis raportu: dokładnie te bajty, które pokazuje podgląd (O11).
pub fn save_report(path: &std::path::Path, report: &str) -> std::io::Result<()> {
    std::fs::write(path, report.as_bytes())
}

fn row_text(entry: &FrameEntry, rig: &str) -> String {
    format!(
        "{} +{:>9.3}s {:<5} {:<12} {:>5} B  {}",
        entry.utc.strftime("%H:%M:%S%.3f"),
        entry.since_start.as_secs_f64(),
        entry.direction.tag(),
        rig,
        entry.len,
        entry.text
    )
}

/// Niemodalne okno „Diagnostyka CAT”.
pub fn render_cat_diagnostics_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.gui.dialogs.cat_diagnostics.is_open {
        return;
    }
    let lang = app.gui.appearance.language;
    let registry = app.gui.dialogs.cat_diagnostics.frame_logs.clone();
    app.gui
        .dialogs
        .cat_diagnostics
        .refresh(&registry, Instant::now());
    if registry.is_enabled() {
        ctx.request_repaint_after(REFRESH_INTERVAL);
    }

    let hub = app.cat.runtime.snapshot();
    let mut open = true;
    let mut prepare = false;
    let mut copy = false;
    let mut save = false;
    let window_id = egui::Id::new(WINDOW_ID);
    egui::Window::new(tr(key::CAT_DIAG_TITLE, lang))
        .id(window_id)
        .open(&mut open)
        .resizable(true)
        .default_size([780.0, 560.0])
        .show(ctx, |ui| {
            a11y::name_window_title_bar(ui.ctx(), window_id, tr(key::CAT_DIAG_TITLE, lang));
            let state = &mut app.gui.dialogs.cat_diagnostics;
            let recording = registry.is_enabled();
            ui.horizontal(|ui| {
                let toggle = if recording {
                    tr(key::CAT_DIAG_PAUSE, lang)
                } else {
                    tr(key::CAT_DIAG_START, lang)
                };
                if ui.button(toggle).clicked() {
                    registry.set_enabled(!recording);
                }
                if ui.button(tr(key::CAT_DIAG_CLEAR, lang)).clicked() {
                    registry.clear();
                    state.report = None;
                }
                ui.separator();
                ui.label(tr(key::CAT_DIAG_FILTERS, lang));
                for (index, direction) in FrameDirection::ALL.iter().enumerate() {
                    ui.checkbox(&mut state.show[index], direction.tag());
                }
            });
            let count = state.entry_count();
            let status = Msg::new(if registry.is_enabled() {
                key::CAT_DIAG_STATUS_RECORDING
            } else {
                key::CAT_DIAG_STATUS_PAUSED
            })
            .arg("count", count)
            .text(lang);
            let status_label = ui.label(&status);
            a11y::live_text(&status_label, egui::accesskit::Live::Polite, &status);
            a11y::status_region(
                ui.ctx(),
                egui::Id::new(STATUS_ID),
                egui::accesskit::Live::Polite,
                &status,
            );
            egui::CollapsingHeader::new(tr(key::CAT_DIAG_TX, lang))
                .id_salt("cat_diagnostics_tx")
                .default_open(!hub.tx.journal.is_empty() || hub.tx.unknown.is_some())
                .show(ui, |ui| {
                    let state = format!("TX arbiter: {}", hub.tx_state);
                    for line in std::iter::once(state).chain(hub.tx.report_lines()) {
                        ui.label(egui::RichText::new(line).monospace());
                    }
                });
            ui.separator();

            let rows_height = (ui.available_height() * 0.5).max(120.0);
            let visible = state.visible_count();
            if visible == 0 {
                ui.label(tr(key::CAT_DIAG_EMPTY, lang));
            } else {
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::vertical()
                    .id_salt("cat_diagnostics_frames")
                    .max_height(rows_height)
                    .stick_to_bottom(true)
                    .auto_shrink([false, true])
                    .show_rows(ui, row_height, visible, |ui, range| {
                        let rows = state.filtered_rows().to_vec();
                        for &(rig, index) in &rows[range] {
                            let frames = &state.cached.rigs[rig];
                            let text = row_text(&frames.entries[index], frames.rig_id.as_str());
                            ui.label(egui::RichText::new(text).monospace());
                        }
                    });
            }
            ui.separator();

            ui.horizontal(|ui| {
                prepare = ui.button(tr(key::CAT_DIAG_PREPARE_REPORT, lang)).clicked();
                if state.report.is_some() {
                    copy = ui.button(tr(key::CAT_DIAG_COPY, lang)).clicked();
                    save = ui.button(tr(key::CAT_DIAG_SAVE, lang)).clicked();
                }
            });
            let muted = ui.palette().text_muted;
            ui.label(
                egui::RichText::new(tr(key::CAT_DIAG_PRIVACY, lang))
                    .small()
                    .color(muted),
            );
            if let Some(report) = &state.report {
                ui.label(egui::RichText::new(tr(key::CAT_DIAG_PREVIEW, lang)).strong());
                egui::ScrollArea::vertical()
                    .id_salt("cat_diagnostics_report")
                    .show(ui, |ui| {
                        let mut text = report.as_str();
                        a11y::named(
                            ui.add(
                                egui::TextEdit::multiline(&mut text)
                                    .id(egui::Id::new("cat_diagnostics_preview"))
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY),
                            ),
                            tr(key::CAT_DIAG_PREVIEW, lang),
                        );
                    });
            }
        });

    if prepare {
        let report = prepare_report(app);
        app.gui.dialogs.cat_diagnostics.report = Some(report);
    }
    if copy && let Some(report) = app.gui.dialogs.cat_diagnostics.report.clone() {
        ctx.copy_text(report);
        app.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Success,
            tr(key::CAT_DIAG_COPIED, lang),
        );
    }
    if save && let Some(report) = app.gui.dialogs.cat_diagnostics.report.clone() {
        let name = report_file_name(jiff::Timestamp::now());
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&name)
            .add_filter("TXT", &["txt"])
            .save_file()
        {
            match save_report(&path, &report) {
                Ok(()) => app.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Success,
                    Msg::new(key::CAT_DIAG_SAVED)
                        .arg("path", path.display())
                        .text(lang),
                ),
                Err(e) => app.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Error,
                    Msg::new(key::CAT_DIAG_SAVE_FAILED).arg("err", e).text(lang),
                ),
            }
        }
    }
    if !open {
        app.gui.dialogs.cat_diagnostics.is_open = false;
    }
}
