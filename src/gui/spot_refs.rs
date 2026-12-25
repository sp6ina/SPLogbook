// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Referencje aktywacji (POTA, SOTA, WWFF) na liście spotów i w podpowiedziach.

use crate::cluster::award_spots::AwardProgram;
use crate::cluster::spot_awards::SpotAward;
use crate::core::i18n::{Language, Msg, key};
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Program i referencja, np. „WWFF SPFF-0001 — nowa do dyplomu”.
pub(crate) fn reference_line(award: &SpotAward, new: bool, lang: Language) -> String {
    let (program, reference) = (award.program.label(), &award.reference);
    if !new {
        return format!("{program} {reference}");
    }
    Msg::new(key::CLUSTER_REFERENCE_NEW)
        .arg("program", program)
        .arg("reference", reference)
        .text(lang)
}

/// Kolumna referencji: wszystkie programy spotu; `✨` i podpowiedź oznaczają nową do dyplomu.
pub(crate) fn reference_cell(
    ui: &mut egui::Ui,
    refs: &[(SpotAward, bool)],
    lang: Language,
) -> egui::Response {
    let palette = ui.palette();
    if refs.is_empty() {
        return ui.label("-");
    }
    let mut text = egui::text::LayoutJob::default();
    for (award, new) in refs {
        let (icon, color) = match award.program {
            AwardProgram::Pota => ("🌲", palette.success),
            AwardProgram::Sota => ("⛰️", palette.warning),
            AwardProgram::Wwff => ("🌿", palette.success),
        };
        let gap = if text.is_empty() { "" } else { "  " };
        let mark = if *new { " ✨" } else { "" };
        egui::RichText::new(format!("{gap}{icon} {}{mark}", award.reference))
            .color(color)
            .strong()
            .size(11.0)
            .append_to(
                &mut text,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
    }
    let names = || {
        let lines = refs
            .iter()
            .map(|(award, new)| reference_line(award, *new, lang));
        lines.collect::<Vec<_>>().join("\n")
    };
    crate::gui::a11y::named_with(ui.label(text), names).on_hover_ui(|ui| {
        ui.label(names());
    })
}
