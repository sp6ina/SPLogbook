// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Status spotu w tekstach interfejsu (`v1.6.0` #1, `1C.2`): legenda i podpowiedź „dlaczego
//! potrzebna”, wspólne dla tabeli klastra i panoramy pasma. Symbole i nazwy pochodzą z jednej
//! tabeli ([`SpotBadgeKind`]).

use crate::cluster::spot_info::SpotMode;
use crate::cluster::telnet::DxSpot;
use crate::core::awards::views::{SlotStatus, mode_class};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::spot_need::{NeedReason, SpotAssessment, known_band};
use crate::gui::app::SpLogApp;
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::spot_mark::SpotMark;
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Legenda wszystkich statusów, które mają symbol: do dyplomów albo — `contest` — zawodów. W
/// zawodach nowy kraj (ATNO) ma swój symbol obok statusu.
pub(crate) fn legend_text(contest: bool, lang: Language) -> String {
    let items: Vec<String> = SpotMark::all()
        .filter(|mark| match mark {
            SpotMark::Award(SpotBadgeKind::NewDxcc) => true,
            SpotMark::Award(kind) => !contest && !kind.symbol().is_empty(),
            SpotMark::Contest { .. } => contest,
        })
        .map(|mark| mark.label(lang))
        .collect();
    Msg::new(key::CLUSTER_BADGE_LEGEND)
        .arg("items", items.join(" · "))
        .text(lang)
}

/// Legenda, w której każdy status ma kolor używany na listach i panoramie.
pub(crate) fn legend(ui: &mut egui::Ui, contest: bool, lang: Language, size: f32) {
    let palette = ui.palette();
    let text = legend_text(contest, lang);
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: &str, color| {
        let format = egui::TextFormat::simple(egui::FontId::proportional(size), color);
        job.append(text, 0.0, format);
    };
    let mut rest = text.as_str();
    for mark in SpotMark::all() {
        if let Some((before, after)) = rest.split_once(&mark.label(lang)) {
            add(before, palette.text_muted);
            add(&mark.label(lang), mark.color(&palette));
            rest = after;
        }
    }
    add(rest, palette.text_muted);
    ui.label(job);
}

fn state_key(status: SlotStatus) -> Key {
    match status {
        SlotStatus::Needed => key::CLUSTER_WHY_MISSING,
        SlotStatus::Worked => key::CLUSTER_WHY_UNCONFIRMED,
        SlotStatus::Confirmed => key::CLUSTER_WHY_CONFIRMED,
    }
}

/// Klasa emisji, którą liczy się w ocenie: CW, fonia albo emisje cyfrowe.
fn mode_class_name(mode: &str, lang: Language) -> &'static str {
    class_name(mode_class(mode), lang)
}

/// Nazwa klasy emisji ([`mode_class`]).
pub(crate) fn class_name(class: usize, lang: Language) -> &'static str {
    match class {
        0 => "CW",
        1 => tr(key::CLUSTER_WHY_PHONE, lang),
        _ => tr(key::CLUSTER_WHY_DIGITAL, lang),
    }
}

/// Podpowiedź „dlaczego potrzebna”: status, kraj i stan kraju, pasma, emisji i slotu.
/// Składana tylko przy najechaniu.
pub(crate) fn reason_lines(
    app: &SpLogApp,
    spot: &DxSpot,
    assessment: SpotAssessment,
) -> Vec<String> {
    let lang = app.gui.appearance.language;
    let journal = &app.active_journal.id;
    if app.cluster.needed.snapshot(journal).is_none() {
        return vec![tr(key::CLUSTER_WHY_LOADING, lang).to_string()];
    }
    let mut lines = vec![SpotBadgeKind::from(assessment.need).label(lang)];
    let Some(reason) = assessment.reason else {
        lines.push(tr(key::CLUSTER_WHY_NO_COUNTRY, lang).to_string());
        return lines;
    };
    if let Some(info) = app.services.prefix_matcher.lookup(&spot.dx_call) {
        lines.push(info.country);
    }
    let mode = app.spot_mode(spot);
    lines.extend(state_lines(
        reason,
        known_band(&spot.band),
        mode.as_ref().map(SpotMode::log_mode),
        lang,
    ));
    if reason.station_worked {
        lines.push(tr(key::CLUSTER_WHY_STATION_WORKED, lang).to_string());
    }
    lines
}

/// Wiersze „kraj / pasmo / emisja / slot” ze stanem każdego składnika.
fn state_lines(
    reason: NeedReason,
    band: Option<&str>,
    mode: Option<&str>,
    lang: Language,
) -> [String; 4] {
    let with_band = |status: Option<SlotStatus>| {
        tr(
            match status {
                Some(status) => state_key(status),
                None if reason.band_ignored => key::CLUSTER_WHY_NOT_COUNTED,
                None => key::CLUSTER_WHY_UNKNOWN,
            },
            lang,
        )
    };
    let named = |label: Key, value: Option<&str>| match value {
        Some(value) => format!("{} {value}", tr(label, lang)),
        None => tr(label, lang).to_string(),
    };
    let mode_state = reason.mode.map_or(key::CLUSTER_WHY_UNKNOWN, state_key);
    let class = mode.map(|mode| mode_class_name(mode, lang));
    [
        format!(
            "{}: {}",
            tr(key::STATES_COL_COUNTRY, lang),
            tr(state_key(reason.entity), lang)
        ),
        format!("{}: {}", named(key::QSO_BAND, band), with_band(reason.band)),
        format!("{}: {}", named(key::QSO_MODE, class), tr(mode_state, lang)),
        format!(
            "{}: {}",
            tr(key::CLUSTER_WHY_SLOT, lang),
            with_band(reason.slot)
        ),
    ]
}
