// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Terminal telegraficzny CW: wybór klucza, makra F1..F8, bufor nadawania i podgląd postępu.

use crate::cat::cw_keyer::{CwKeyerHandle, CwKeyerKind, CwKeyerSettings};
use crate::cat::winkeyer::CwTerminalBuffer;
use crate::core::i18n::{Language, key, tr};
use crate::gui::a11y;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Działanie wybrane w terminalu; wykonuje je aplikacja.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwTerminalAction {
    Connect,
    Disconnect,
    Send(String),
    /// Makro F1..F8 (indeks od zera).
    Macro(usize),
    Abort,
    SetSpeed(u8),
    /// Zmieniono ustawienia klucza (do zapisania w konfiguracji).
    SettingsChanged,
}

pub struct CwTerminalDialog {
    pub is_open: bool,
    pub buffer: CwTerminalBuffer,
    pub input_text: String,
    pub status_text: String,
    /// Działający klucz; `None`, gdy klucz nie jest podłączony.
    pub keyer: Option<CwKeyerHandle>,
    /// Klucz potwierdził gotowość.
    pub ready: bool,
    /// Radio, dla którego trwa dzierżawa CW w arbitrze TX; `None`, gdy brak.
    pub cw_lease_rig: Option<crate::cat::routing::RigId>,
    /// Numer ostatniego tekstu, na który arbiter dał tę dzierżawę.
    pub cw_lease_text: u64,
    /// Najwolniejsze tempo, według którego liczona jest ta dzierżawa.
    pub cw_lease_wpm: u8,
    /// Radio, przez które nadaje klucz działający na radiu ze stacji (Hamlib, TCI, SmartSDR);
    /// `None` dla klucza podłączonego do komputera.
    pub keyer_rig: Option<(CwKeyerKind, crate::cat::routing::RigId)>,
    /// Otwarte ostrzeżenie przed włączeniem trybu „klucz samodzielny” (D-02).
    pub standalone_confirm_open: bool,
}

impl Default for CwTerminalDialog {
    fn default() -> Self {
        Self {
            is_open: false,
            buffer: CwTerminalBuffer::new(24),
            input_text: String::new(),
            status_text: String::new(),
            keyer: None,
            ready: false,
            cw_lease_rig: None,
            cw_lease_text: 0,
            cw_lease_wpm: 0,
            keyer_rig: None,
            standalone_confirm_open: false,
        }
    }
}

/// Stałe id okna terminala CW (AccessKit: nazwa paska tytułu, `v1.5.0` #8).
const CW_TERMINAL_WINDOW_ID: &str = "cw_terminal_window";

pub fn keyer_kind_label(kind: CwKeyerKind, lang: Language) -> &'static str {
    match kind {
        CwKeyerKind::WinKeyer => "WinKeyer (K1EL)",
        CwKeyerKind::SerialDtr => tr(key::CW_TERM_KIND_DTR, lang),
        CwKeyerKind::SerialRts => tr(key::CW_TERM_KIND_RTS, lang),
        CwKeyerKind::Hamlib => tr(key::CW_TERM_KIND_HAMLIB, lang),
        CwKeyerKind::Tci => tr(key::CW_TERM_KIND_TCI, lang),
        CwKeyerKind::FlexCwx => tr(key::CW_TERM_KIND_FLEX_CWX, lang),
    }
}

/// Etykieta przycisku makra: numer klawisza i początek treści.
fn macro_button_label(index: usize, text: &str) -> String {
    let preview: String = text.chars().take(14).collect();
    let ellipsis = if text.chars().count() > 14 { "…" } else { "" };
    format!("F{}: {preview}{ellipsis}", index + 1)
}

impl CwTerminalDialog {
    pub fn is_connected(&self) -> bool {
        self.keyer.is_some()
    }

    pub fn render(
        &mut self,
        ctx: &egui::Context,
        settings: &mut CwKeyerSettings,
        macros: &[String],
        lang: Language,
        modal_open: bool,
    ) -> Vec<CwTerminalAction> {
        let mut actions = Vec::new();
        if !self.is_open {
            // Ostrzeżenie D-02 istnieje tylko przy otwartym terminalu: ukryte nie może
            // trzymać bramki modalnej.
            self.standalone_confirm_open = false;
            return actions;
        }

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            actions.push(CwTerminalAction::Abort);
        }

        let mut open = self.is_open;
        let mut close_requested = false;
        let window_id = egui::Id::new(CW_TERMINAL_WINDOW_ID);
        egui::Window::new(tr(key::CW_TERM_WINDOW_TITLE, lang))
            .id(window_id)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(620.0)
            .show(ctx, |ui| {
                a11y::name_window_title_bar(
                    ui.ctx(),
                    window_id,
                    tr(key::CW_TERM_WINDOW_TITLE, lang),
                );
                let palette = ui.palette();
                let connected = self.is_connected();

                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!connected, |ui| {
                        a11y::named(
                            egui::ComboBox::from_id_salt("cw_keyer_kind")
                                .selected_text(keyer_kind_label(settings.kind, lang))
                                .show_ui(ui, |ui| {
                                    for kind in CwKeyerKind::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut settings.kind,
                                                kind,
                                                keyer_kind_label(kind, lang),
                                            )
                                            .changed()
                                        {
                                            actions.push(CwTerminalAction::SettingsChanged);
                                        }
                                    }
                                })
                                .response,
                            tr(key::A11Y_CW_KEYER_KIND, lang),
                        );
                        if settings.kind.needs_port() {
                            ui.label(tr(key::CW_TERM_KEY_PORT, lang));
                            if a11y::named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut settings.port)
                                        .desired_width(crate::gui::text_room::field(
                                            ui,
                                            "COM3, /dev/ttyUSB0",
                                            110.0,
                                        ))
                                        .hint_text("COM3, /dev/ttyUSB0"),
                                ),
                                tr(key::CW_TERM_KEY_PORT, lang),
                            )
                            .lost_focus()
                            {
                                actions.push(CwTerminalAction::SettingsChanged);
                            }
                        }
                    });

                    let label = if connected {
                        tr(key::CW_TERM_DISCONNECT, lang)
                    } else {
                        tr(key::CW_TERM_CONNECT, lang)
                    };
                    if ui.button(label).clicked() {
                        actions.push(if connected {
                            CwTerminalAction::Disconnect
                        } else {
                            CwTerminalAction::Connect
                        });
                    }
                    let (dot, color) = match (connected, self.ready) {
                        (true, true) => ("●", palette.success),
                        (true, false) => ("◐", palette.warning),
                        _ => ("○", palette.text_muted),
                    };
                    ui.colored_label(color, dot);
                });

                // D-02: stały wskaźnik trybu „klucz samodzielny” (ikona + tekst).
                if settings.standalone_key {
                    let indicator = ui.label(
                        egui::RichText::new(format!(
                            "⚠ {}",
                            tr(key::CW_TERM_STANDALONE_ACTIVE, lang)
                        ))
                        .color(palette.warning)
                        .strong(),
                    );
                    a11y::live_text(
                        &indicator,
                        egui::accesskit::Live::Assertive,
                        tr(key::CW_TERM_STANDALONE_ACTIVE, lang),
                    );
                }

                ui.horizontal(|ui| {
                    ui.label(tr(key::CW_TERM_SPEED, lang));
                    let mut wpm = settings.wpm;
                    let response = a11y::named(
                        ui.add(egui::Slider::new(&mut wpm, 5..=60).text("WPM")),
                        tr(key::CW_TERM_SPEED, lang),
                    );
                    if response.changed() {
                        settings.wpm = wpm;
                        actions.push(CwTerminalAction::SetSpeed(wpm));
                    }
                    if response.drag_stopped() || (response.changed() && !response.dragged()) {
                        actions.push(CwTerminalAction::SettingsChanged);
                    }
                });

                egui::CollapsingHeader::new(tr(key::CW_TERM_OPTIONS, lang))
                    .id_salt("cw_keyer_options")
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!connected, |ui| {
                            let mut changed = false;
                            match settings.kind {
                                CwKeyerKind::WinKeyer => {
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::CW_TERM_SIDETONE, lang));
                                        changed |= a11y::named(
                                            ui.add(
                                                egui::DragValue::new(&mut settings.sidetone_hz)
                                                    .range(400..=4000)
                                                    .suffix(" Hz"),
                                            ),
                                            tr(key::CW_TERM_SIDETONE, lang),
                                        )
                                        .changed();
                                    });
                                    changed |= ui
                                        .checkbox(
                                            &mut settings.line_ptt,
                                            tr(key::CW_TERM_LINE_PTT, lang),
                                        )
                                        .changed();
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::CW_TERM_PTT_LEAD, lang));
                                        changed |= a11y::named(
                                            ui.add(
                                                egui::DragValue::new(&mut settings.ptt_lead_ms)
                                                    .range(0..=500)
                                                    .suffix(" ms"),
                                            ),
                                            tr(key::CW_TERM_PTT_LEAD, lang),
                                        )
                                        .changed();
                                        ui.label(tr(key::CW_TERM_PTT_TAIL, lang));
                                        changed |= a11y::named(
                                            ui.add(
                                                egui::DragValue::new(&mut settings.ptt_tail_ms)
                                                    .range(0..=2000)
                                                    .suffix(" ms"),
                                            ),
                                            tr(key::CW_TERM_PTT_TAIL, lang),
                                        )
                                        .changed();
                                    });
                                }
                                CwKeyerKind::SerialDtr | CwKeyerKind::SerialRts => {
                                    changed |= ui
                                        .checkbox(
                                            &mut settings.line_ptt,
                                            tr(key::CW_TERM_LINE_PTT, lang),
                                        )
                                        .changed();
                                    ui.horizontal(|ui| {
                                        ui.label(tr(key::CW_TERM_PTT_LEAD, lang));
                                        changed |= a11y::named(
                                            ui.add(
                                                egui::DragValue::new(&mut settings.ptt_lead_ms)
                                                    .range(0..=500)
                                                    .suffix(" ms"),
                                            ),
                                            tr(key::CW_TERM_PTT_LEAD, lang),
                                        )
                                        .changed();
                                        ui.label(tr(key::CW_TERM_PTT_TAIL, lang));
                                        changed |= a11y::named(
                                            ui.add(
                                                egui::DragValue::new(&mut settings.ptt_tail_ms)
                                                    .range(0..=2000)
                                                    .suffix(" ms"),
                                            ),
                                            tr(key::CW_TERM_PTT_TAIL, lang),
                                        )
                                        .changed();
                                    });
                                }
                                CwKeyerKind::Hamlib => {
                                    ui.label(
                                        egui::RichText::new(tr(key::CW_TERM_HAMLIB_HINT, lang))
                                            .small()
                                            .color(palette.text_muted),
                                    );
                                }
                                CwKeyerKind::Tci | CwKeyerKind::FlexCwx => {
                                    ui.label(
                                        egui::RichText::new(tr(key::CW_TERM_CAT_HINT, lang))
                                            .small()
                                            .color(palette.text_muted),
                                    );
                                }
                            }
                            if changed {
                                actions.push(CwTerminalAction::SettingsChanged);
                            }
                        });
                        // D-02: włączenie wymaga potwierdzenia ostrzeżenia; wyłączenie działa
                        // od razu, także przy podłączonym kluczu.
                        let mut standalone = settings.standalone_key;
                        if ui
                            .checkbox(&mut standalone, tr(key::CW_TERM_STANDALONE, lang))
                            .on_hover_text(tr(key::CW_TERM_STANDALONE_HINT, lang))
                            .changed()
                            && self.request_standalone(settings, standalone)
                        {
                            actions.push(CwTerminalAction::SettingsChanged);
                        }
                    });

                ui.separator();

                ui.horizontal_wrapped(|ui| {
                    for (index, text) in macros.iter().enumerate() {
                        if ui
                            .button(macro_button_label(index, text))
                            .on_hover_text(text)
                            .clicked()
                        {
                            actions.push(CwTerminalAction::Macro(index));
                        }
                    }
                    if ui
                        .button(
                            egui::RichText::new(format!("⛔ {}", tr(key::CW_TERM_ABORT, lang)))
                                .color(palette.danger),
                        )
                        .clicked()
                    {
                        actions.push(CwTerminalAction::Abort);
                    }
                });

                ui.separator();

                ui.label(egui::RichText::new(tr(key::CW_TERM_BUFFER_PREVIEW, lang)).strong());
                ui.group(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        if !self.buffer.sent_text.is_empty() {
                            ui.label(
                                egui::RichText::new(&self.buffer.sent_text).color(palette.success),
                            );
                        }
                        if !self.buffer.queued_text.is_empty() {
                            ui.label(
                                egui::RichText::new(&self.buffer.queued_text)
                                    .color(palette.warning)
                                    .strong(),
                            );
                        }
                        if self.buffer.sent_text.is_empty() && self.buffer.queued_text.is_empty() {
                            ui.label(
                                egui::RichText::new(tr(key::CW_TERM_BUFFER_EMPTY, lang))
                                    .color(palette.text_muted)
                                    .italics(),
                            );
                        }
                    });
                });

                ui.add_space(6.0);
                ui.label(tr(key::CW_TERM_INPUT_PROMPT, lang));
                let response = a11y::named(
                    ui.add(
                        egui::TextEdit::singleline(&mut self.input_text)
                            .id(egui::Id::new("cw_text_input")),
                    ),
                    tr(key::CW_TERM_INPUT_PROMPT, lang),
                );
                if response.lost_focus()
                    && ctx.input(|i| i.key_pressed(egui::Key::Enter))
                    && !modal_open
                    && !self.input_text.trim().is_empty()
                {
                    let text = format!("{} ", self.input_text.trim().to_uppercase());
                    actions.push(CwTerminalAction::Send(text));
                    self.input_text.clear();
                    response.request_focus();
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&self.status_text).small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(key::CW_TERM_CLEAR_HISTORY, lang)).clicked() {
                            self.buffer.sent_text.clear();
                        }
                        if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                            close_requested = true;
                        }
                    });
                });
            });

        if close_requested {
            open = false;
        }
        self.is_open = open;
        if !open {
            self.standalone_confirm_open = false;
        }
        if self.standalone_confirm_open
            && let Some(confirmed) = Self::render_standalone_confirm(ctx, lang)
            && self.resolve_standalone_confirm(settings, confirmed)
        {
            actions.push(CwTerminalAction::SettingsChanged);
        }
        actions
    }

    /// Przełącznik trybu „klucz samodzielny” (D-02). Włączenie tylko otwiera ostrzeżenie —
    /// ustawienie zmienia dopiero [`Self::resolve_standalone_confirm`]; wyłączenie działa od
    /// razu. Zwraca `true`, gdy ustawienie się zmieniło.
    pub fn request_standalone(&mut self, settings: &mut CwKeyerSettings, enable: bool) -> bool {
        if enable {
            self.standalone_confirm_open = !settings.standalone_key;
            false
        } else {
            self.standalone_confirm_open = false;
            std::mem::replace(&mut settings.standalone_key, false)
        }
    }

    /// Odpowiedź operatora na ostrzeżenie: `true` (potwierdzenie) włącza tryb. Bez otwartego
    /// ostrzeżenia nic się nie zmienia. Zwraca `true`, gdy ustawienie się zmieniło.
    pub fn resolve_standalone_confirm(
        &mut self,
        settings: &mut CwKeyerSettings,
        confirmed: bool,
    ) -> bool {
        if !std::mem::take(&mut self.standalone_confirm_open) || !confirmed {
            return false;
        }
        !std::mem::replace(&mut settings.standalone_key, true)
    }

    /// Ostrzeżenie przed trybem „klucz samodzielny”: `Some(true)` po potwierdzeniu,
    /// `Some(false)` po rezygnacji, `None`, gdy okno jest nadal otwarte.
    fn render_standalone_confirm(ctx: &egui::Context, lang: Language) -> Option<bool> {
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::new("cw_standalone_confirm")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            let warning = ui.palette().warning;
            ui.heading(
                egui::RichText::new(format!("⚠ {}", tr(key::CW_TERM_STANDALONE_TITLE, lang)))
                    .color(warning),
            );
            ui.add_space(6.0);
            let warning_text = ui.label(tr(key::CW_TERM_STANDALONE_WARNING, lang));
            a11y::live_text(
                &warning_text,
                egui::accesskit::Live::Assertive,
                tr(key::CW_TERM_STANDALONE_WARNING, lang),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .button(tr(key::CW_TERM_STANDALONE_CONFIRM, lang))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                    choice = Some(false);
                }
            });
        });
        if choice.is_none() && modal.should_close() {
            choice = Some(false);
        }
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-02: zamknięty terminal nie zostawia ukrytego ostrzeżenia, które trzymałoby
    /// bramkę modalną (PTT, CW, makra) bez widocznego okna.
    #[test]
    fn v141_closed_terminal_drops_a_pending_standalone_warning() {
        let mut dialog = CwTerminalDialog::default();
        let mut settings = CwKeyerSettings::default();
        dialog.is_open = true;
        assert!(!dialog.request_standalone(&mut settings, true));
        assert!(dialog.standalone_confirm_open);
        dialog.is_open = false;
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let actions = dialog.render(ui.ctx(), &mut settings, &[], Language::En, false);
            assert_eq!(actions, []);
        });
        output.textures_delta.clear();
        assert!(!dialog.standalone_confirm_open);
        assert!(!settings.standalone_key);
    }

    #[test]
    fn macro_labels_show_the_key_and_a_short_preview() {
        assert_eq!(macro_button_label(0, "CQ TEST"), "F1: CQ TEST");
        assert_eq!(
            macro_button_label(7, "QTH WROCLAW LOC JO81LC"),
            "F8: QTH WROCLAW LO…"
        );
    }
}
