// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pola referencji POTA, WWFF i SOTA obu stron (`v1.6.0` `2C`), wspólne dla formularza i okna
//! edycji QSO: korespondent po lewej, własna stacja po prawej. Wartości stron nigdy się nie
//! mieszają (F-19).

use crate::cluster::award_spots::AwardProgram;
use crate::core::award_refs::{StationSide, forget_wwff_sig, normalize_pota_list};
use crate::core::i18n::{Key, Language, key, tr};
use crate::core::qso::{QsoRecord, QsoWarning, reference_warning};
use crate::core::station::EntryFieldSettings;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::state::entry::QsoEntryState;
use crate::gui::theme::{SPACE_SM, ThemeExt};
use eframe::egui;

/// Stały region `live` z uwagami o referencjach formularza.
pub(crate) const REFS_STATUS_ID: &str = "qso_entry_refs_status";

/// Dwa pola i nazwa programu mieszczą się w panelu 340 px w każdym języku.
const FIELD_WIDTH: f32 = 92.0;
const MARK_WIDTH: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefField {
    Pota,
    Wwff,
    Sota,
    MyPota,
    MyWwff,
    MySota,
}

/// Wiersze siatki: program, pole korespondenta, pole własnej stacji.
pub(crate) const ROWS: [(&str, RefField, RefField); 3] = [
    ("🌲 POTA", RefField::Pota, RefField::MyPota),
    ("🌿 WWFF", RefField::Wwff, RefField::MyWwff),
    ("🗻 SOTA", RefField::Sota, RefField::MySota),
];

impl RefField {
    pub(crate) const fn name(self) -> Key {
        match self {
            Self::Pota => key::QSO_POTA,
            Self::Wwff => key::QSO_WWFF,
            Self::Sota => key::QSO_SOTA,
            Self::MyPota => key::QSO_MY_POTA,
            Self::MyWwff => key::QSO_MY_WWFF,
            Self::MySota => key::QSO_MY_SOTA,
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Pota => "pota",
            Self::Wwff => "wwff",
            Self::Sota => "sota",
            Self::MyPota => "my_pota",
            Self::MyWwff => "my_wwff",
            Self::MySota => "my_sota",
        }
    }

    /// Identyfikator pola w oknie o podanym przedrostku.
    pub(crate) fn id(self, window: &str) -> egui::Id {
        egui::Id::new(format!("{window}_{}", self.suffix()))
    }

    pub(crate) const fn program(self) -> AwardProgram {
        match self {
            Self::Pota | Self::MyPota => AwardProgram::Pota,
            Self::Wwff | Self::MyWwff => AwardProgram::Wwff,
            Self::Sota | Self::MySota => AwardProgram::Sota,
        }
    }

    const fn side(self) -> StationSide {
        match self {
            Self::Pota | Self::Wwff | Self::Sota => StationSide::Remote,
            Self::MyPota | Self::MyWwff | Self::MySota => StationSide::Local,
        }
    }

    const fn example(self) -> &'static str {
        match self {
            Self::Pota => "US-0001",
            Self::MyPota => "SP-0123",
            Self::Wwff | Self::MyWwff => crate::core::awards::WWFF_REF_EXAMPLE,
            Self::Sota | Self::MySota => "SP/BZ-001",
        }
    }

    const fn hint(self) -> Option<Key> {
        match self.program() {
            AwardProgram::Pota => Some(key::QSO_POTA_HINT),
            AwardProgram::Wwff => Some(key::QSO_WWFF_HINT),
            AwardProgram::Sota => None,
        }
    }

    const fn enabled(self, fields: &EntryFieldSettings) -> bool {
        match self {
            Self::Pota => fields.pota,
            Self::Wwff => fields.wwff,
            Self::Sota => fields.sota,
            Self::MyPota => fields.my_pota,
            Self::MyWwff => fields.my_wwff,
            Self::MySota => fields.my_sota,
        }
    }

    pub(crate) fn of_entry(self, entry: &mut QsoEntryState) -> &mut String {
        match self {
            Self::Pota => &mut entry.pota,
            Self::Wwff => &mut entry.wwff,
            Self::Sota => &mut entry.sota,
            Self::MyPota => &mut entry.my_refs.pota,
            Self::MyWwff => &mut entry.my_refs.wwff,
            Self::MySota => &mut entry.my_refs.sota,
        }
    }

    fn of_qso(self, qso: &mut QsoRecord) -> &mut Option<String> {
        match self {
            Self::Pota => &mut qso.pota_ref,
            Self::Wwff => &mut qso.wwff_ref,
            Self::Sota => &mut qso.sota_ref,
            Self::MyPota => &mut qso.my_pota_ref,
            Self::MyWwff => &mut qso.my_wwff_ref,
            Self::MySota => &mut qso.my_sota_ref,
        }
    }

    fn warning(self, value: &str) -> Option<QsoWarning> {
        reference_warning(self.program(), value)
    }
}

/// Pole wyłączone w ustawieniach i tak widać, gdy ma wartość albo operator właśnie w nim pisze:
/// zapisane QSO nie może mieć referencji, której nie widać.
pub(crate) fn is_shown(ui: &egui::Ui, enabled: bool, value: &str, id: egui::Id) -> bool {
    enabled || !value.trim().is_empty() || ui.memory(|m| m.has_focus(id))
}

fn header(ui: &mut egui::Ui, lang: Language) {
    let muted = ui.palette().text_muted;
    ui.label("");
    for side in [key::QSO_SIDE_THEIRS, key::QSO_SIDE_MINE] {
        ui.label(egui::RichText::new(tr(side, lang)).small().color(muted));
    }
    ui.end_row();
}

/// Jedno pole i miejsce na znak: `⚠` zły format, `✨` nowa do dyplomu. Miejsce jest zawsze
/// zajęte, więc znak niczego nie przesuwa; treść jest w podpowiedzi i w linii pod polami.
fn input(
    ui: &mut egui::Ui,
    field: RefField,
    id: egui::Id,
    value: &mut String,
    note: Option<&str>,
    lang: Language,
) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let edit = egui::TextEdit::singleline(value)
            .id(id)
            .desired_width(FIELD_WIDTH)
            .hint_text(field.example());
        let mut response = a11y::named(ui.add(edit), tr(field.name(), lang));
        if let Some(hint) = field.hint() {
            response = response.on_hover_text(tr(hint, lang));
        }
        if response.changed() {
            *value = value.to_uppercase();
        }
        if response.lost_focus() {
            *value = clean(field, value);
        }
        let mark = if field.warning(value).is_some() {
            "⚠"
        } else if note.is_some() {
            "✨"
        } else {
            ""
        };
        let height = ui.spacing().interact_size.y;
        let size = egui::vec2(MARK_WIDTH, height);
        if mark.is_empty() {
            ui.allocate_space(size);
        } else {
            let mark = ui.add_sized(size, egui::Label::new(mark));
            mark.on_hover_text(note.unwrap_or_default());
        }
        response
    })
    .inner
}

/// Wartość do zapisu: lista parków z przecinkami, a obszar i szczyt bez spacji na brzegach.
pub(crate) fn clean(field: RefField, value: &str) -> String {
    match field.program() {
        AwardProgram::Pota => normalize_pota_list(value),
        AwardProgram::Wwff | AwardProgram::Sota => value.trim().to_uppercase(),
    }
}

/// Uwagi o jednym polu: zły format albo referencje nowe do dyplomu.
fn note_of(app: &SpLogApp, field: RefField, value: &str, lang: Language) -> Option<String> {
    if value.trim().is_empty() {
        return None;
    }
    if let Some(warning) = field.warning(value) {
        let name = tr(field.name(), lang);
        return Some(format!("⚠ {name}: {}", warning.msg().text(lang)));
    }
    if field.side() == StationSide::Local {
        return None;
    }
    let new = app.entry.lookup.new_references.iter();
    let lines: Vec<String> = new
        .filter(|award| award.program == field.program())
        .map(|award| crate::gui::spot_refs::reference_line(award, true, lang))
        .collect();
    (!lines.is_empty()).then(|| format!("✨ {}", lines.join(" · ")))
}

/// Referencje obu stron w formularzu. Zwraca odpowiedzi pól dla `Enter` i `Esc`.
pub(crate) fn render_entry_references(
    app: &mut SpLogApp,
    ui: &mut egui::Ui,
    responses: &mut Vec<egui::Response>,
) {
    const WINDOW: &str = "qso_entry";
    let lang = app.gui.appearance.language;
    let settings = app.config.entry_fields;
    let shown = |app: &mut SpLogApp, ui: &egui::Ui, field: RefField| {
        let value = field.of_entry(&mut app.entry);
        is_shown(ui, field.enabled(&settings), value, field.id(WINDOW))
    };
    let rows = ROWS.map(|(_, theirs, mine)| [shown(app, ui, theirs), shown(app, ui, mine)]);
    if rows.iter().flatten().all(|shown| !shown) {
        return;
    }
    let mut notes: Vec<String> = Vec::new();
    egui::Grid::new("qso_sides_grid")
        .num_columns(3)
        .spacing([SPACE_SM, SPACE_SM])
        .show(ui, |ui| {
            header(ui, lang);
            for ((program, theirs, mine), visible) in ROWS.into_iter().zip(rows) {
                if visible == [false, false] {
                    continue;
                }
                ui.label(program);
                for (field, visible) in [theirs, mine].into_iter().zip(visible) {
                    if !visible {
                        ui.label("");
                        continue;
                    }
                    let value = field.of_entry(&mut app.entry).clone();
                    let note = note_of(app, field, &value, lang);
                    let value = field.of_entry(&mut app.entry);
                    let id = field.id(WINDOW);
                    let response = input(ui, field, id, value, note.as_deref(), lang);
                    if response.changed() || response.lost_focus() {
                        app.refresh_new_references();
                    }
                    responses.push(response);
                    notes.extend(note);
                }
                ui.end_row();
            }
        });
    // Jedna linia jest zajęta zawsze, żeby pierwsza uwaga nie przesuwała pól poniżej.
    let text = notes.join("\n");
    ui.label(egui::RichText::new(text.as_str()).small());
    // Czytnik ekranu dostaje uwagę po wyjściu z pola, a nie po każdym znaku.
    let typing = ROWS.iter().any(|(_, theirs, mine)| {
        ui.memory(|m| m.has_focus(theirs.id(WINDOW)) || m.has_focus(mine.id(WINDOW)))
    });
    let spoken = if typing { "" } else { text.as_str() };
    a11y::status_region(
        ui.ctx(),
        egui::Id::new(REFS_STATUS_ID),
        egui::accesskit::Live::Polite,
        spoken,
    );
}

/// Mini HUD nie ma wszystkich pól formularza, więc pokazuje to, co i tak zapisze się w QSO.
pub(crate) fn render_summary(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mut parts = Vec::new();
    for field in ROWS.map(|(_, theirs, mine)| [theirs, mine]).as_flattened() {
        let value = field.of_entry(&mut app.entry).trim();
        if !value.is_empty() {
            parts.push(format!("{}: {value}", tr(field.name(), lang)));
        }
    }
    let entry = &app.entry;
    // Imię, QTH i lokator ma okno Mini HUD, ale nie ma ich pasek.
    let bar = app.config.hud_operating_bar;
    for (name, value, missing) in [
        (key::QSO_NAME, &entry.name, bar),
        (key::QSO_QTH, &entry.qth, bar),
        (key::GEO_LOCATOR, &entry.grid, bar),
        (key::QSO_IOTA, &entry.iota, true),
        (key::QSO_STATE, &entry.state, true),
        (key::QSO_PGA, &entry.pga, true),
        (key::QSO_RDA, &entry.programmes.rda, true),
        (key::QSO_DOK, &entry.programmes.dok, true),
        (key::QSO_PROGRAMME, &entry.programmes.sig, true),
        (key::QSO_PROGRAMME_NUMBER, &entry.programmes.sig_info, true),
        (key::QSO_QSL_MANAGER_HINT, &entry.qsl_manager, true),
        (key::QSO_COMMENT, &entry.comment, true),
    ] {
        let value = value.trim();
        if missing && !value.is_empty() {
            parts.push(format!("{}: {value}", tr(name, lang)));
        }
    }
    if !parts.is_empty() {
        ui.label(egui::RichText::new(parts.join(" · ")).small());
    }
}

/// Referencje obu stron w oknie edycji QSO.
pub(crate) fn render_qso_references(ui: &mut egui::Ui, qso: &mut QsoRecord, lang: Language) {
    let mut notes: Vec<String> = Vec::new();
    egui::Grid::new("edit_qso_sides_grid")
        .num_columns(3)
        .spacing([SPACE_SM, SPACE_SM])
        .show(ui, |ui| {
            header(ui, lang);
            for (program, theirs, mine) in ROWS {
                ui.label(program);
                for field in [theirs, mine] {
                    let stored = field.of_qso(qso).clone().unwrap_or_default();
                    let mut value = stored.clone();
                    let note = field.warning(&value).map(|warning| {
                        let name = tr(field.name(), lang);
                        format!("⚠ {name}: {}", warning.msg().text(lang))
                    });
                    let id = field.id("edit_qso");
                    let response = input(ui, field, id, &mut value, note.as_deref(), lang);
                    // Samo wejście w pole i wyjście z niego nie zmienia zapisanego QSO.
                    if response.changed() || (response.lost_focus() && value != stored) {
                        *field.of_qso(qso) = (!value.trim().is_empty()).then_some(value);
                        if field.program() == AwardProgram::Wwff {
                            forget_wwff_sig(qso, field.side());
                        }
                    }
                    notes.extend(note);
                }
                ui.end_row();
            }
        });
    if !notes.is_empty() {
        ui.label(egui::RichText::new(notes.join("\n")).small());
    }
}

/// Okno wyboru widocznych pól formularza.
pub(crate) fn render_entry_fields_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.gui.windows.show_entry_fields {
        return;
    }
    let lang = app.gui.appearance.language;
    let mut open = true;
    let mut fields = app.config.entry_fields;
    egui::Window::new(format!("⚙ {}", tr(key::QSO_FIELDS_TITLE, lang)))
        .id(egui::Id::new("entry_fields_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_max_width(340.0);
            ui.label(tr(key::QSO_FIELDS_HINT, lang));
            for (side, list) in [
                (
                    key::QSO_SIDE_THEIRS,
                    &mut [
                        (key::QSO_POTA, &mut fields.pota),
                        (key::QSO_WWFF, &mut fields.wwff),
                        (key::QSO_SOTA, &mut fields.sota),
                        (key::QSO_IOTA, &mut fields.iota),
                        (key::QSO_STATE, &mut fields.state),
                        (key::QSO_PGA, &mut fields.pga),
                        (key::QSO_PROGRAMME, &mut fields.programme),
                    ][..],
                ),
                (
                    key::QSO_SIDE_MINE,
                    &mut [
                        (key::QSO_MY_POTA, &mut fields.my_pota),
                        (key::QSO_MY_WWFF, &mut fields.my_wwff),
                        (key::QSO_MY_SOTA, &mut fields.my_sota),
                    ][..],
                ),
            ] {
                ui.add_space(SPACE_SM);
                ui.label(egui::RichText::new(tr(side, lang)).strong());
                for (name, enabled) in list {
                    ui.checkbox(enabled, tr(*name, lang));
                }
            }
            crate::gui::programme_fields::render_visibility(ui, &mut fields, lang);
        });
    if fields != app.config.entry_fields {
        app.config.entry_fields = fields;
        app.save_station_config();
    }
    app.gui.windows.show_entry_fields = open;
}
