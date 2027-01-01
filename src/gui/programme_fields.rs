// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pola RDA, DOK i „inny program” w formularzu i w edycji QSO oraz „Dodaj pole ADIF”.

use crate::core::awards::{RDA_ENTITIES, normalize_rda_ref};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::qso::{QsoRecord, QsoWarning, dok_warning, programme_warning, rda_warning};
use crate::core::special_fields::{self, DOK_FIELD, GERMANY, OwnField, own_field};
use crate::core::station::{EntryFieldSettings, FieldVisibility};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::reference_fields::is_shown;
use crate::gui::state::entry::ProgrammeFields;
use crate::gui::state::log_view::EditingText;
use crate::gui::theme::SPACE_SM;
use eframe::egui;

const RDA: usize = 0;
const DOK: usize = 1;
const SIG: usize = 2;
const SIG_INFO: usize = 3;

/// Pola formularza, w których działają jego skróty.
pub(crate) const FIELD_IDS: [&str; 4] = [
    "qso_entry_rda",
    "qso_entry_dok",
    "qso_entry_sig",
    "qso_entry_sig_info",
];
const EDIT_IDS: [&str; 4] = [
    "edit_qso_rda",
    "edit_qso_dok",
    "edit_qso_sig",
    "edit_qso_sig_info",
];
/// Stały region `live` z uwagami o polach formularza.
const STATUS_ID: &str = "qso_entry_programmes_status";
const ADD_NAME_ID: &str = "edit_qso_add_name";
const ADD_VALUE_ID: &str = "edit_qso_add_value";
const FIELD_WIDTH: f32 = 92.0;
/// Tyle nazw naraz widać pod polem „Dodaj pole ADIF”.
const NAMES_SHOWN: usize = 6;

/// Rejon do zapisu: `ma 01` i `MA-01` to jeden rejon. Nieznany tekst zostaje.
fn clean_rda(text: &str) -> String {
    let text = text.trim().to_uppercase();
    normalize_rda_ref(&text).unwrap_or(text)
}

/// Pola formularza w QSO; puste niczego nie dopisuje.
pub(crate) fn write(fields: &ProgrammeFields, qso: &mut QsoRecord) {
    let rda = clean_rda(&fields.rda);
    if !rda.is_empty() {
        qso.cnty = Some(rda);
    }
    special_fields::set_extra(qso, DOK_FIELD, &fields.dok.trim().to_uppercase());
    special_fields::set_programme(qso, &fields.sig, &fields.sig_info);
}

/// Jedno pole z nazwą obok.
fn input(
    ui: &mut egui::Ui,
    id: &str,
    name: Key,
    value: &mut String,
    lang: Language,
) -> egui::Response {
    let label = ui.label(tr(name, lang));
    let hint = match name {
        key::QSO_RDA => "MA-01",
        key::QSO_DOK => "A01",
        key::QSO_PROGRAMME => "WCA",
        _ => "",
    };
    let edit = egui::TextEdit::singleline(value)
        .id(egui::Id::new(id))
        .desired_width(FIELD_WIDTH)
        .hint_text(hint);
    let mut response = a11y::labelled(ui.add(edit), &label);
    if name == key::QSO_PROGRAMME {
        response = response.on_hover_text(tr(key::QSO_PROGRAMME_HINT, lang));
    }
    if response.changed() && !matches!(name, key::QSO_PROGRAMME | key::QSO_PROGRAMME_NUMBER) {
        *value = value.to_uppercase();
    }
    response
}

/// Zdanie o programie, który ma własne pole.
fn routed(name: &str, number: &str, lang: Language) -> Option<String> {
    let own = own_field(name).filter(|_| !number.trim().is_empty())?;
    let field = match own {
        OwnField::Pota => key::QSO_POTA,
        OwnField::Sota => key::QSO_SOTA,
        OwnField::Wwff => key::QSO_WWFF,
        OwnField::Iota => key::QSO_IOTA,
    };
    Some(
        Msg::new(key::QSO_PROGRAMME_ROUTED)
            .arg("field", tr(field, lang))
            .text(lang),
    )
}

fn note(warning: Option<QsoWarning>, lang: Language) -> Option<String> {
    warning.map(|warning| format!("⚠ {}", warning.msg().text(lang)))
}

/// RDA, DOK i inny program w formularzu.
pub(crate) fn render_entry(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    responses: &mut Vec<egui::Response>,
) {
    let lang = app.gui.appearance.language;
    let settings = app.config.entry_fields;
    let dxcc = app.entry.active_prefix_info.as_ref().map(|info| info.dxcc);
    let fields = &app.entry.programmes;
    let shown = |ui: &egui::Ui, enabled: bool, value: &str, id: usize| {
        is_shown(ui, enabled, value, egui::Id::new(FIELD_IDS[id]))
    };
    let russian = dxcc.is_some_and(|dxcc| RDA_ENTITIES.contains(&dxcc));
    let rda = shown(ui, settings.rda.shows(russian), &fields.rda, RDA);
    let dok = shown(
        ui,
        settings.dok.shows(dxcc == Some(GERMANY)),
        &fields.dok,
        DOK,
    );
    let programme = shown(ui, settings.programme, &fields.sig, SIG)
        || shown(ui, settings.programme, &fields.sig_info, SIG_INFO);
    if !(rda || dok || programme) {
        return;
    }
    let fields = &mut app.entry.programmes;
    if rda || dok {
        ui.horizontal_wrapped(|ui| {
            if rda {
                let field = input(ui, FIELD_IDS[RDA], key::QSO_RDA, &mut fields.rda, lang);
                if field.lost_focus() {
                    fields.rda = clean_rda(&fields.rda);
                }
                responses.push(field);
            }
            if dok {
                responses.push(input(
                    ui,
                    FIELD_IDS[DOK],
                    key::QSO_DOK,
                    &mut fields.dok,
                    lang,
                ));
            }
        });
    }
    if programme {
        ui.horizontal_wrapped(|ui| {
            let sig = &mut fields.sig;
            responses.push(input(ui, FIELD_IDS[SIG], key::QSO_PROGRAMME, sig, lang));
            let number = &mut fields.sig_info;
            let name = key::QSO_PROGRAMME_NUMBER;
            responses.push(input(ui, FIELD_IDS[SIG_INFO], name, number, lang));
        });
    }
    let notes = [
        note(rda_warning(&fields.rda), lang),
        note(dok_warning(&fields.dok), lang),
        note(programme_warning(&fields.sig, &fields.sig_info), lang),
        routed(&fields.sig, &fields.sig_info, lang),
    ];
    let text = notes.into_iter().flatten().collect::<Vec<_>>().join("\n");
    if !text.is_empty() {
        ui.label(egui::RichText::new(text.as_str()).small());
    }
    // Czytnik ekranu dostaje uwagę po wyjściu z pola, a nie po każdym znaku.
    let typing = ui.memory(|m| FIELD_IDS.iter().any(|id| m.has_focus(egui::Id::new(*id))));
    let spoken = if typing { "" } else { text.as_str() };
    let polite = egui::accesskit::Live::Polite;
    a11y::status_region(ui.ctx(), egui::Id::new(STATUS_ID), polite, spoken);
}

/// Przełączniki „automatycznie, zawsze, nigdy” w oknie pól formularza.
pub(crate) fn render_visibility(
    ui: &mut egui::Ui,
    fields: &mut EntryFieldSettings,
    lang: Language,
) {
    ui.add_space(SPACE_SM);
    for (name, value, hint) in [
        (key::QSO_RDA, &mut fields.rda, key::QSO_RDA_AUTO_HINT),
        (key::QSO_DOK, &mut fields.dok, key::QSO_DOK_AUTO_HINT),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(name, lang));
            for (choice, text) in [
                (FieldVisibility::Auto, key::QSO_FIELD_AUTO),
                (FieldVisibility::Always, key::QSO_FIELD_ALWAYS),
                (FieldVisibility::Never, key::QSO_FIELD_NEVER),
            ] {
                let button = ui.radio_value(value, choice, tr(text, lang));
                let button = button.on_hover_text(tr(hint, lang));
                a11y::named_with(button, || format!("{}: {}", tr(name, lang), tr(text, lang)));
            }
        });
    }
}

/// RDA albo powiat, DOK i inny program w oknie edycji QSO.
pub(crate) fn render_qso(
    ui: &mut egui::Ui,
    qso: &mut QsoRecord,
    settings: &EntryFieldSettings,
    lang: Language,
) {
    let some = |text: String| (!text.trim().is_empty()).then_some(text);
    let shown = |ui: &egui::Ui, enabled: bool, value: &str, id: usize| {
        is_shown(ui, enabled, value, egui::Id::new(EDIT_IDS[id]))
    };
    let mut notes: Vec<Option<String>> = Vec::new();
    ui.horizontal_wrapped(|ui| {
        let russian = qso.dxcc.is_some_and(|dxcc| RDA_ENTITIES.contains(&dxcc));
        let mut county = qso.cnty.clone().unwrap_or_default();
        if shown(ui, settings.rda.shows(russian), &county, RDA) {
            // To samo pole ADIF poza Rosją jest powiatem.
            let is_rda = russian || county.is_empty() || normalize_rda_ref(&county).is_some();
            let name = if is_rda {
                key::QSO_RDA
            } else {
                key::CSV_COL_COUNTY
            };
            let field = input(ui, EDIT_IDS[RDA], name, &mut county, lang);
            if russian {
                notes.push(note(rda_warning(&county), lang));
            }
            let tidy = clean_rda(&county);
            if field.changed() || field.lost_focus() && is_rda && tidy != county {
                qso.cnty = some(if field.lost_focus() { tidy } else { county });
            }
        }
        let mut dok = special_fields::extra(qso, DOK_FIELD)
            .unwrap_or_default()
            .to_string();
        let german = qso.dxcc == Some(GERMANY);
        if shown(ui, settings.dok.shows(german), &dok, DOK) {
            let field = input(ui, EDIT_IDS[DOK], key::QSO_DOK, &mut dok, lang);
            if field.changed() {
                special_fields::set_extra(qso, DOK_FIELD, dok.trim());
            }
            notes.push(note(dok_warning(&dok), lang));
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut name = qso.sig.clone().unwrap_or_default();
        let mut number = qso.sig_info.clone().unwrap_or_default();
        let sig = input(ui, EDIT_IDS[SIG], key::QSO_PROGRAMME, &mut name, lang);
        let info_name = key::QSO_PROGRAMME_NUMBER;
        let info = input(ui, EDIT_IDS[SIG_INFO], info_name, &mut number, lang);
        if sig.changed() || info.changed() {
            (qso.sig, qso.sig_info) = (some(name.clone()), some(number.clone()));
        }
        // Numer znanego programu przechodzi do jego pola dopiero po wyjściu z pary, gdy
        // operator ją zmienił.
        let left = (sig.lost_focus() || info.lost_focus()) && !sig.has_focus() && !info.has_focus();
        let edited = egui::Id::new("edit_qso_sig_edited");
        if sig.changed() || info.changed() {
            ui.data_mut(|data| data.insert_temp(edited, true));
        }
        if left
            && ui
                .data_mut(|data| data.remove_temp::<bool>(edited))
                .is_some()
        {
            special_fields::set_programme(qso, &name, &number);
        }
        notes.push(note(programme_warning(&name, &number), lang));
    });
    let text = notes.into_iter().flatten().collect::<Vec<_>>().join("\n");
    if !text.is_empty() {
        ui.label(egui::RichText::new(text).small());
    }
}

/// Czy operator pisze w polach „Dodaj pole ADIF”.
pub(crate) fn is_adding(ctx: &egui::Context) -> bool {
    ctx.memory(|m| {
        m.has_focus(egui::Id::new(ADD_NAME_ID)) || m.has_focus(egui::Id::new(ADD_VALUE_ID))
    })
}

/// „Dodaj pole ADIF”: nazwa z wyszukiwaniem i wartość. Pole, które QSO już ma, pokazuje swoją
/// wartość do zmiany. Zapis całego QSO można cofnąć w historii.
pub(crate) fn render_add_field(
    ui: &mut egui::Ui,
    qso: &mut QsoRecord,
    texts: &mut EditingText,
    lang: Language,
) {
    let added = &mut texts.added;
    let mut confirmed = false;
    ui.horizontal_wrapped(|ui| {
        let title = ui.label(tr(key::QSO_ADD_FIELD, lang));
        let edit = egui::TextEdit::singleline(&mut added.name)
            .id(egui::Id::new(ADD_NAME_ID))
            .desired_width(150.0)
            .hint_text(tr(key::QSO_ADD_FIELD_NAME_HINT, lang));
        let name = a11y::labelled(ui.add(edit), &title);
        if name.changed() {
            added.name = added.name.to_uppercase();
            added.issue = None;
        }
        let edit = egui::TextEdit::singleline(&mut added.value)
            .id(egui::Id::new(ADD_VALUE_ID))
            .desired_width(150.0);
        let value = a11y::named(ui.add(edit), tr(key::QSO_ADD_FIELD_VALUE_NAME, lang));
        confirmed = value.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        confirmed |= ui.button(tr(key::QSO_ADD_FIELD_BTN, lang)).clicked();
    });
    let known = special_fields::field_name(&added.name).unwrap_or_default();
    if known.is_empty() && !added.name.trim().is_empty() {
        let names = special_fields::matching_names(&added.name);
        ui.horizontal_wrapped(|ui| {
            for name in names.iter().take(NAMES_SHOWN) {
                if ui.small_button(*name).clicked() {
                    added.name = (*name).to_string();
                    ui.memory_mut(|m| m.request_focus(egui::Id::new(ADD_VALUE_ID)));
                }
            }
            if names.len() > NAMES_SHOWN {
                ui.label(format!("+{}", names.len() - NAMES_SHOWN));
            }
        });
    }
    if known != added.opened {
        added.value = special_fields::field_value(qso, &known);
        added.opened.clone_from(&known);
    }
    if confirmed {
        let result = special_fields::add_field(qso, &added.name, &added.value);
        match result {
            Ok(()) => {
                let fresh = EditingText::of(qso);
                (texts.frequency, texts.cq_zone) = (fresh.frequency, fresh.cq_zone);
                texts.added = fresh.added;
                ui.memory_mut(|m| m.request_focus(egui::Id::new(ADD_NAME_ID)));
            }
            Err(issue) => added.issue = Some(issue),
        }
    }
    if let Some(issue) = &texts.added.issue {
        let text = issue.msg().text(lang);
        let label = ui.label(format!("⚠ {text}"));
        a11y::live_text(&label, egui::accesskit::Live::Polite, &text);
    }
}
