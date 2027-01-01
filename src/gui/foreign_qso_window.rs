// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pytanie o QSO, które przysłał program z innego komputera.

use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
use crate::gui::state::foreign_qso::{ForeignQsos, ForeignSource};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::net::IpAddr;

/// Ile znaków pokazuje pytanie; resztę mówi liczba.
const SHOWN_CALLS: usize = 12;

/// Odpowiedź operatora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Source {
        address: IpAddr,
        accept: bool,
    },
    /// Program ma jednak działać dalej.
    Stay,
}

/// Okno zostaje, dopóki operator nie odpowie.
pub fn show(ctx: &egui::Context, state: &ForeignQsos, lang: Language) -> Option<Answer> {
    let source = state.sources.iter().find(|s| !s.waiting.is_empty())?;
    let mut answer = None;
    egui::Window::new(tr(key::FOREIGN_QSO_TITLE, lang))
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| answer = question(ui, source, state.closing, lang));
    answer
}

fn question(
    ui: &mut egui::Ui,
    source: &ForeignSource,
    closing: bool,
    lang: Language,
) -> Option<Answer> {
    let text = Msg::new(key::FOREIGN_QSO_QUESTION)
        .arg("program", &source.name)
        .arg("address", source.address)
        .arg("count", source.waiting.len());
    ui.label(text.text(lang));
    let calls = source.waiting.iter().map(|(_, qso)| qso.callsign.as_str());
    let mut calls: Vec<&str> = calls.take(SHOWN_CALLS).collect();
    if source.waiting.len() > SHOWN_CALLS {
        calls.push("…");
    }
    ui.strong(calls.join(", "));
    if source.lost > 0 {
        let lost = Msg::new(key::FOREIGN_QSO_LOST).arg("count", source.lost);
        ui.colored_label(ui.palette().warning, lost.text(lang));
    }
    ui.label(tr(key::FOREIGN_QSO_HINT, lang));
    if closing {
        ui.colored_label(ui.palette().warning, tr(key::FOREIGN_QSO_CLOSING, lang));
    }
    ui.horizontal_wrapped(|ui| {
        let mut answer = None;
        for (label, accept) in [
            (key::FOREIGN_QSO_ACCEPT, true),
            (key::FOREIGN_QSO_REFUSE, false),
        ] {
            let label = tr(label, lang);
            let button =
                a11y::named_with(ui.button(label), || format!("{label}, {}", source.address));
            if button.clicked() {
                let address = source.address;
                answer = Some(Answer::Source { address, accept });
            }
        }
        if closing && ui.button(tr(key::FOREIGN_QSO_STAY, lang)).clicked() {
            answer = Some(Answer::Stay);
        }
        answer
    })
    .inner
}
