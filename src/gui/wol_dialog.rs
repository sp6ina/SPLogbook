// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Okno zdalnego włączania komputera stacji (Wake-on-LAN)

use crate::core::i18n::{Language, key, tr};
use crate::gui::theme::ThemeExt;
use crate::network::wol::WolClient;
use eframe::egui;

pub struct WolDialog {
    pub is_open: bool,
    pub mac_address: String,
    pub broadcast_ip: String,
    pub port: u16,
    pub status: Option<String>,
    pub status_is_error: bool,
}

impl Default for WolDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl WolDialog {
    pub fn new() -> Self {
        Self {
            is_open: false,
            mac_address: String::new(),
            broadcast_ip: "255.255.255.255".to_string(),
            port: 9,
            status: None,
            status_is_error: false,
        }
    }

    pub fn from_config(mac_address: String, broadcast_ip: String, port: u16) -> Self {
        Self {
            is_open: false,
            mac_address,
            broadcast_ip: if broadcast_ip.trim().is_empty() {
                "255.255.255.255".to_string()
            } else {
                broadcast_ip
            },
            port: if port == 0 { 9 } else { port },
            status: None,
            status_is_error: false,
        }
    }

    pub fn open(&mut self) {
        self.is_open = true;
    }

    /// Wyświetla okno Wake-on-LAN. Zwraca `true`, jeśli użytkownik zatwierdził
    /// wysłanie pakietu lub zmienił parametry i należy zapisać konfigurację.
    pub fn show(&mut self, ctx: &egui::Context, lang: Language) -> bool {
        if !self.is_open {
            return false;
        }

        let mut open = self.is_open;
        let mut close_requested = false;
        let mut should_save = false;

        egui::Window::new(tr(key::WOL_WINDOW_TITLE, lang))
            .open(&mut open)
            .default_width(450.0)
            .default_height(240.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                crate::gui::text_room::title(ui, tr(key::WOL_WINDOW_TITLE, lang));
                ui.label(tr(key::WOL_DESCRIPTION, lang));
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label(tr(key::WOL_MAC_LABEL, lang));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mac_address)
                            .hint_text(tr(key::WOL_MAC_HINT, lang))
                            .desired_width(crate::gui::text_room::field(
                                ui,
                                tr(key::WOL_MAC_HINT, lang),
                                180.0,
                            )),
                    );
                });

                ui.horizontal(|ui| {
                    ui.label(tr(key::WOL_BROADCAST_LABEL, lang));
                    ui.add(egui::TextEdit::singleline(&mut self.broadcast_ip).desired_width(140.0));
                    ui.label(tr(key::WOL_PORT_LABEL, lang));
                    ui.add(egui::DragValue::new(&mut self.port));
                });

                if let Some(ref st) = self.status {
                    ui.add_space(4.0);
                    let status_color = if self.status_is_error {
                        palette.danger
                    } else {
                        palette.success
                    };
                    ui.label(egui::RichText::new(st).color(status_color).strong());
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(
                        egui::RichText::new(tr(key::WOL_SEND_BTN, lang))
                            .strong()
                            .color(palette.selection_text),
                    )
                    .fill(palette.accent);

                    if ui.add(btn).clicked() {
                        should_save = true;
                        let target = WolClient::target(&self.broadcast_ip, self.port);
                        match WolClient::send_wol(&self.mac_address, Some(&target)) {
                            Ok(()) => {
                                self.status_is_error = false;
                                self.status = Some(format!(
                                    "{} -> {}",
                                    tr(key::WOL_SUCCESS, lang),
                                    self.mac_address
                                ));
                            }
                            Err(e) => {
                                self.status_is_error = true;
                                self.status = Some(format!("{} {}", tr(key::WOL_ERROR, lang), e));
                            }
                        }
                    }

                    if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                        close_requested = true;
                    }
                });
            });

        if close_requested || !open {
            self.is_open = false;
        }
        should_save
    }
}
