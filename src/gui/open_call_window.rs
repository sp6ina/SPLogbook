// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pytanie, jakim znakiem zrobiono QSO bez własnego znaku. Samo niczego nie zapisuje: oddaje
//! [`Answer`], a pracę wykonuje `app_open_calls.rs`.

use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::gui::theme::{ThemeExt, secondary_button};
use crate::gui::{a11y, window_footer};
use eframe::egui;

pub const WINDOW_ID: &str = "open_call_question";
const WIDTH: f32 = 520.0;

/// Co wiadomo o QSO bez znaku w jednym dzienniku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub journal: String,
    pub count: usize,
    pub first: String,
    pub last: String,
    pub journal_call: String,
    /// Pusty, gdy w ustawieniach nie było znaku.
    pub settings_call: String,
}

/// Odpowiedź operatora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Wszystkie te QSO zrobiono tym znakiem.
    All(String),
    /// Niczego nie zmienia; pytanie wróci przy następnym starcie.
    Later,
    /// To samo, a QSO można najpierw obejrzeć w oknie „Kontrola dziennika”.
    Look,
}

/// Data QSO (`RRRRMMDD`) do czytania; inny zapis zostaje bez zmian.
fn day(date: &str) -> String {
    if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..])
    } else {
        date.to_string()
    }
}

/// Rysuje pytanie. `focus`: okno właśnie się pojawiło, więc fokus dostaje przycisk, który niczego
/// nie zmienia.
pub fn render(
    ctx: &egui::Context,
    lang: Language,
    question: &Question,
    focus: &mut bool,
) -> Option<Answer> {
    let mut answer = None;
    let mut open = true;
    let title = tr(key::OPEN_CALL_TITLE, lang);
    let screen = ctx.content_rect();
    egui::Window::new(title)
        .id(egui::Id::new(WINDOW_ID))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(screen.center())
        .show(ctx, |ui| {
            ui.set_width(WIDTH.min(screen.width() - 48.0));
            let palette = ui.palette();
            egui::ScrollArea::vertical()
                .max_height(window_footer::room_on_screen(ui))
                .show(ui, |ui| {
                    let body = Msg::new(key::OPEN_CALL_BODY)
                        .arg("count", question.count)
                        .arg("journal", &question.journal)
                        .arg("first", day(&question.first))
                        .arg("last", day(&question.last))
                        .text(lang);
                    let shown = ui.label(egui::RichText::new(&body).strong());
                    a11y::live_text(&shown, egui::accesskit::Live::Assertive, &body);
                    ui.add_space(6.0);
                    let known = |ui: &mut egui::Ui, text: Key, call: &str| {
                        ui.label(Msg::new(text).arg("call", call).text(lang));
                    };
                    known(ui, key::OPEN_CALL_IN_LOG, &question.journal_call);
                    if question.settings_call.is_empty() {
                        ui.label(tr(key::OPEN_CALL_NO_SETTINGS, lang));
                    } else {
                        known(ui, key::OPEN_CALL_IN_SETTINGS, &question.settings_call);
                    }
                    ui.add_space(6.0);
                    ui.label(tr(key::OPEN_CALL_WHY, lang));
                });
            window_footer::show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let later = secondary_button(&palette, tr(key::OPEN_CALL_LATER, lang));
                    let later = ui.add(later);
                    if std::mem::take(focus) {
                        later.request_focus();
                    }
                    if later.clicked() {
                        answer = Some(Answer::Later);
                    }
                    if ui.button(tr(key::OPEN_CALL_LOOK, lang)).clicked() {
                        answer = Some(Answer::Look);
                    }
                    for call in [&question.journal_call, &question.settings_call] {
                        let all = Msg::new(key::OPEN_CALL_ALL).arg("call", call).text(lang);
                        if !call.is_empty() && ui.button(all).clicked() {
                            answer = Some(Answer::All(call.clone()));
                        }
                    }
                });
            });
        });
    a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
    if !open {
        answer = Some(Answer::Later);
    }
    answer
}
