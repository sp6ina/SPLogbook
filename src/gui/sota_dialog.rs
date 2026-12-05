// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Okno eksportu łączności do oficjalnego formatu SOTA CSV V2

use crate::core::i18n::{key, tr};
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Żądanie eksportu SOTA CSV V2 wyzwalane jednorazowo przyciskiem w oknie.
#[derive(Debug, Clone)]
pub struct SotaExportRequest {
    pub activator_call: String,
    pub summit_ref: String,
    pub filter_today_only: bool,
}

pub struct SotaDialog {
    pub is_open: bool,
    pub activator_call: String,
    pub summit_ref: String,
    pub filter_today_only: bool,
    pub status: Option<String>,
}

impl Default for SotaDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl SotaDialog {
    pub fn new() -> Self {
        Self {
            is_open: false,
            activator_call: String::new(),
            summit_ref: "SP/BZ-001".to_string(),
            filter_today_only: false,
            status: None,
        }
    }

    pub fn open(&mut self, default_call: &str) {
        if self.activator_call.is_empty() {
            self.activator_call = default_call.to_uppercase();
        }
        self.is_open = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        lang: crate::core::i18n::Language,
    ) -> Option<SotaExportRequest> {
        if !self.is_open {
            return None;
        }

        let mut open = self.is_open;
        let mut close_requested = false;
        let mut export_request = None;

        egui::Window::new(tr(key::SOTA_WINDOW_TITLE, lang))
            .open(&mut open)
            .default_width(480.0)
            .default_height(260.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.label(tr(key::SOTA_DESCRIPTION, lang));
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label(tr(key::SOTA_ACTIVATOR_CALLSIGN, lang));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.activator_call).desired_width(120.0),
                    );
                });

                ui.horizontal(|ui| {
                    ui.label(tr(key::SOTA_SUMMIT_REF, lang));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.summit_ref)
                            .hint_text(crate::core::i18n::example("SP/BZ-001, OE/TI-001", lang))
                            .desired_width(140.0),
                    );
                });

                ui.checkbox(
                    &mut self.filter_today_only,
                    tr(key::SOTA_FILTER_TODAY_ONLY, lang),
                );

                if let Some(ref st) = self.status {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(st).color(palette.accent).strong());
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(
                            egui::RichText::new(format!(
                                "💾 {}",
                                crate::core::i18n::tr(
                                    crate::core::i18n::key::SOTA_EXPORT_CSV,
                                    lang
                                )
                            ))
                            .strong(),
                        )
                        .clicked()
                    {
                        export_request = Some(SotaExportRequest {
                            activator_call: self.activator_call.clone(),
                            summit_ref: self.summit_ref.clone(),
                            filter_today_only: self.filter_today_only,
                        });
                    }

                    if ui
                        .button(crate::core::i18n::tr(
                            crate::core::i18n::key::BTN_CLOSE,
                            lang,
                        ))
                        .clicked()
                    {
                        close_requested = true;
                    }
                });
            });

        if close_requested || !open {
            self.is_open = false;
        }
        export_request
    }
}
