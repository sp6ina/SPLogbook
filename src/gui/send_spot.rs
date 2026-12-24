// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Okno wysyłania własnego spotu do DX Clustera (Send Telnet Spot)

use crate::gui::theme::ThemeExt;
use eframe::egui;

#[derive(Debug, Clone)]
pub struct SpotSubmission {
    pub dx_call: String,
    pub freq_khz: f64,
    pub comment: String,
}

pub struct SendSpotDialog {
    pub is_open: bool,
    pub dx_call: String,
    pub freq_khz: f64,
    pub comment: String,
    pub status_message: Option<String>,
}

impl Default for SendSpotDialog {
    fn default() -> Self {
        Self {
            is_open: false,
            dx_call: String::new(),
            freq_khz: 14025.0,
            comment: "TNX for QSO! 73!".to_string(),
            status_message: None,
        }
    }
}

pub static QUICK_SPOT_COMMENTS: &[&str] = &[
    "TNX for QSO! 73!",
    "CQ DX UP 2 kHz",
    "599 in JO81 (Poland)",
    "SPLIT 1.5 kHz UP",
    "Loud signal 59+ in Europe",
    "NEW ONE! TNX fer new slot!",
    "Listening UP 1",
    "Strong signal on dipol",
];

impl SendSpotDialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.status_message = None;
    }

    pub fn open_with(&mut self, call: &str, freq_khz: f64) {
        self.dx_call = call.trim().to_uppercase();
        self.freq_khz = freq_khz;
        self.is_open = true;
        self.status_message = None;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        _my_call: &str,
        lang: crate::core::i18n::Language,
    ) -> Option<SpotSubmission> {
        use crate::core::i18n::{key, tr};
        if !self.is_open {
            return None;
        }

        let mut open = self.is_open;
        let mut close_requested = false;
        let mut submission = None;

        egui::Window::new(tr(key::CLUSTER_SEND_SPOT_TITLE, lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.heading(tr(key::CLUSTER_SPOT_DIALOG_SUB, lang));
                ui.separator();

                egui::Grid::new("send_spot_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(tr(key::CLUSTER_SPOT_DX_CALL, lang));
                        ui.add(egui::TextEdit::singleline(&mut self.dx_call).desired_width(160.0));
                        ui.end_row();

                        ui.label(tr(key::CLUSTER_SPOT_FREQ, lang));
                        ui.add(
                            egui::DragValue::new(&mut self.freq_khz)
                                .speed(0.5)
                                .suffix(" kHz"),
                        );
                        ui.end_row();

                        ui.label(tr(key::CLUSTER_SPOT_COMMENT, lang));
                        ui.add(egui::TextEdit::singleline(&mut self.comment).desired_width(260.0));
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.label(tr(key::CLUSTER_QUICK_TEMPLATES, lang));
                ui.horizontal_wrapped(|ui| {
                    for &tmpl in QUICK_SPOT_COMMENTS {
                        if ui.button(tmpl).clicked() {
                            self.comment = tmpl.to_string();
                        }
                    }
                });

                if let Some(ref msg) = self.status_message {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(msg).small().color(palette.success));
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(
                        egui::RichText::new(tr(key::CLUSTER_SEND_BTN, lang))
                            .strong()
                            .color(palette.selection_text),
                    )
                    .fill(palette.accent);

                    // Bez znanej częstotliwości pole ma 0 i spotu nie da się wysłać.
                    if ui.add_enabled(self.freq_khz > 0.0, btn).clicked()
                        && !self.dx_call.trim().is_empty()
                    {
                        submission = Some(SpotSubmission {
                            dx_call: self.dx_call.clone(),
                            freq_khz: self.freq_khz,
                            comment: self.comment.clone(),
                        });
                        self.status_message = Some(
                            crate::core::i18n::Msg::new(crate::core::i18n::key::CLUSTER_SPOT_SENT)
                                .arg("call", &self.dx_call)
                                .arg("freq", format!("{:.1}", self.freq_khz))
                                .text(lang),
                        );
                        close_requested = true;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                            close_requested = true;
                        }
                    });
                });
            });

        if close_requested || !open {
            self.is_open = false;
        }

        submission
    }
}
