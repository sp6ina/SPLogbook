// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Raporty awarii w GUI (D-36, STAGE-V141 #8): nieblokujący pasek przy starcie po awarii,
//! podgląd zredagowanego raportu, eksport do wybranego pliku i oznaczenie jako przeczytane.
//! Raporty są tylko lokalne — nic nie jest wysyłane.

use super::SpLogApp;
use crate::core::crash_report::{self, PendingReport};
use crate::core::i18n::{Msg, key, tr};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::path::{Path, PathBuf};

/// Stan raportów awarii w interfejsie.
#[derive(Debug, Default)]
pub struct CrashReportsUi {
    /// Katalog raportów (`<dane>/crashes`).
    pub dir: Option<PathBuf>,
    /// Raporty czekające na decyzję (od najnowszego).
    pub pending: Vec<PendingReport>,
    /// Otwarte okno podglądu.
    pub show_window: bool,
    /// Wybrany raport i jego treść (wczytana raz, przy wyborze — nie w każdej klatce).
    pub selected: usize,
    pub preview: Option<String>,
}

/// Stałe id niemodalnego okna raportów awarii (zamykanie klawiszem `Esc`, `10B.1h`).
pub(crate) const CRASH_WINDOW_ID: &str = "crash_reports_window";

impl SpLogApp {
    /// Wczytuje raporty czekające na decyzję (raz, przy starcie).
    pub fn load_crash_reports(&mut self, dir: PathBuf) {
        let ui = &mut self.gui.chrome.crash_reports;
        ui.pending = crash_report::pending_reports(&dir);
        ui.dir = Some(dir);
        ui.selected = 0;
        ui.preview = None;
    }

    /// Otwiera okno podglądu wybranego raportu (treść czytana z pliku jeden raz).
    pub fn open_crash_report(&mut self, index: usize) {
        let ui = &mut self.gui.chrome.crash_reports;
        let Some(report) = ui.pending.get(index) else {
            return;
        };
        ui.selected = index;
        ui.preview = Some(std::fs::read_to_string(&report.path).unwrap_or_default());
        ui.show_window = true;
    }

    /// Zapisuje kopię wybranego raportu pod wskazaną ścieżką (np. do zgłoszenia na GitHubie).
    pub fn export_crash_report(&mut self, index: usize, destination: &Path) -> std::io::Result<()> {
        let Some(report) = self.gui.chrome.crash_reports.pending.get(index) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such crash report",
            ));
        };
        std::fs::copy(&report.path, destination).map(|_| ())
    }

    /// Oznacza wszystkie raporty jako przeczytane: pasek znika i nie wraca przy kolejnym
    /// starcie (pliki zostają w katalogu, pod retencją).
    pub fn dismiss_crash_reports(&mut self) {
        let ui = &mut self.gui.chrome.crash_reports;
        let mut failed = Vec::new();
        for report in ui.pending.drain(..) {
            if let Err(error) = crash_report::acknowledge(&report) {
                log::warn!(
                    "cannot mark crash report {} as read: {error}",
                    report.file_name
                );
                failed.push(report);
            }
        }
        ui.pending = failed;
        ui.show_window = false;
        ui.preview = None;
    }

    fn trigger_crash_report_export(&mut self, index: usize) {
        let Some(name) = self
            .gui
            .chrome
            .crash_reports
            .pending
            .get(index)
            .map(|r| r.file_name.clone())
        else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Log (*.log, *.txt)", &["log", "txt"])
            .set_file_name(&name)
            .save_file()
        else {
            return;
        };
        match self.export_crash_report(index, &path) {
            Ok(()) => self.say(Msg::new(key::CRASH_EXPORT_DONE).arg("path", path.display())),
            Err(error) => self.fail(Msg::new(key::CRASH_EXPORT_FAILED).arg("err", error)),
        }
    }

    /// Nieblokujący pasek: poprzednia sesja zakończyła się awarią.
    pub(super) fn render_crash_banner(&mut self, ui: &mut egui::Ui) {
        let count = self.gui.chrome.crash_reports.pending.len();
        if count == 0 {
            return;
        }
        let lang = self.gui.appearance.language;
        let mut open = false;
        let mut dismiss = false;
        egui::Panel::top("crash_report_banner").show(ui, |ui| {
            let palette = ui.palette();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "⚠ {}",
                        Msg::new(key::CRASH_BANNER).arg("count", count).text(lang)
                    ))
                    .color(palette.warning),
                );
                if ui.button(tr(key::CRASH_SHOW, lang)).clicked() {
                    open = true;
                }
                if ui.button(tr(key::CRASH_DISMISS, lang)).clicked() {
                    dismiss = true;
                }
            });
        });
        if open {
            self.open_crash_report(0);
        }
        if dismiss {
            self.dismiss_crash_reports();
        }
    }

    /// Okno podglądu: lista raportów, zredagowana treść, eksport i odrzucenie.
    pub fn render_crash_window(&mut self, ctx: &egui::Context) {
        if !self.gui.chrome.crash_reports.show_window {
            return;
        }
        let lang = self.gui.appearance.language;
        let mut open = true;
        let mut select = None;
        let mut export = None;
        let mut dismiss = false;
        let state = &self.gui.chrome.crash_reports;
        let names: Vec<(String, bool)> = state
            .pending
            .iter()
            .map(|r| (r.file_name.clone(), r.unclean))
            .collect();
        let selected = state.selected;
        let preview = state.preview.clone().unwrap_or_default();
        egui::Window::new(tr(key::CRASH_WINDOW_TITLE, lang))
            .id(egui::Id::new(CRASH_WINDOW_ID))
            .open(&mut open)
            .default_size([640.0, 420.0])
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.label(
                    egui::RichText::new(tr(key::CRASH_PRIVACY_NOTE, lang))
                        .small()
                        .color(palette.text_muted),
                );
                ui.horizontal_wrapped(|ui| {
                    for (index, (name, unclean)) in names.iter().enumerate() {
                        let label = if *unclean {
                            format!("{} · {}", tr(key::CRASH_KIND_UNCLEAN, lang), name)
                        } else {
                            name.clone()
                        };
                        if ui.selectable_label(index == selected, label).clicked() {
                            select = Some(index);
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        let mut text = preview.as_str();
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tr(key::CRASH_EXPORT, lang)).clicked() {
                        export = Some(selected);
                    }
                    if ui.button(tr(key::CRASH_DISMISS, lang)).clicked() {
                        dismiss = true;
                    }
                });
            });
        if let Some(index) = select {
            self.open_crash_report(index);
        }
        if let Some(index) = export {
            self.trigger_crash_report_export(index);
        }
        if dismiss {
            self.dismiss_crash_reports();
        } else if !open {
            self.gui.chrome.crash_reports.show_window = false;
        }
    }
}
