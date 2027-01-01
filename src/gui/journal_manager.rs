// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Wielodziennikowość - Okno zarządzania profilami dzienników łączności

//! Okno dzienników. Samo niczego nie zapisuje: oddaje [`JournalRequest`], a program wykonuje go
//! w tle (`app_journals.rs`), więc dziennik ze 200 tys. QSO nie zatrzymuje okna.

use crate::core::database::journal_change::JournalRemoval;
use crate::core::database::{Journal, LogDatabase};
use crate::core::geo::locator_to_coordinates;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::own_station::own_call;
use crate::core::upload_plan::JournalId;
use crate::gui::a11y;
use crate::gui::theme::{Palette, ThemeExt, primary_button, secondary_button};
use eframe::egui;
use egui::accesskit::Live;

const WINDOW_ID: &str = "journal_manager_window";

/// Dane dziennika wpisywane w oknie: nowego (`existing` = `false`) albo zmienianego.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalForm {
    pub existing: bool,
    /// Dziennik jest aktywny, więc jego dane są bieżącymi danymi stacji.
    pub active: bool,
    pub id: String,
    pub name: String,
    pub callsign: String,
    pub operator: String,
    pub grid: String,
    pub pga: String,
    pub description: String,
    /// Nazwa pokazana przy otwarciu i nazwa z bazy: niezmieniona wraca do bazy taka, jaka była.
    name_at_start: (String, String),
    focus: bool,
}

impl JournalForm {
    #[must_use]
    pub fn new() -> Self {
        Self {
            focus: true,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn edit(journal: &Journal, lang: Language) -> Self {
        let shown = journal.shown_name(lang).to_string();
        Self {
            name_at_start: (shown.clone(), journal.name.clone()),
            existing: true,
            active: journal.is_default,
            id: journal.id.clone(),
            name: shown,
            callsign: journal.station_callsign.clone(),
            operator: journal.operator.clone(),
            grid: journal.my_gridsquare.clone(),
            pga: journal.my_pga.clone(),
            description: journal.description.clone(),
            focus: true,
        }
    }

    /// Dziennik do zapisania albo powód, dla którego dane są złe. `known` to identyfikatory,
    /// które już są zajęte.
    pub fn journal(&self, known: &[String]) -> Result<Journal, Msg> {
        let id = if self.existing {
            self.id.clone()
        } else {
            self.id.trim().to_uppercase()
        };
        if id.is_empty() {
            return Err(Msg::new(key::JOURNAL_ID_REQUIRED));
        }
        // Tyle przyjmują kolejka wysyłki i zapis planów; dłuższy kod zatrzymałby wysyłanie.
        if !self.existing && JournalId::new(&id).is_err() {
            return Err(Msg::new(key::JOURNAL_ID_BAD).arg("max", JournalId::MAX_LEN));
        }
        if !self.existing && known.iter().any(|known| known.eq_ignore_ascii_case(&id)) {
            return Err(Msg::new(key::JOURNAL_ID_TAKEN).arg("id", id));
        }
        let mut name = self.name.trim().to_string();
        if name.is_empty() {
            return Err(Msg::new(key::JOURNAL_NAME_REQUIRED));
        }
        let (shown, stored) = &self.name_at_start;
        if self.existing && name == shown.trim() {
            name.clone_from(stored);
        }
        let callsign = self.callsign.trim().to_uppercase();
        if own_call(&callsign).is_none() && (self.active || !callsign.is_empty()) {
            return Err(Msg::new(key::JOURNAL_BAD_CALL).arg("call", callsign));
        }
        let grid = self.grid.trim().to_uppercase();
        if !grid.is_empty() && locator_to_coordinates(&grid).is_err() {
            return Err(Msg::new(key::JOURNAL_BAD_GRID).arg("grid", grid));
        }
        Ok(Journal {
            id,
            name,
            station_callsign: callsign,
            operator: self.operator.trim().to_string(),
            my_gridsquare: grid,
            my_pga: self.pga.trim().to_uppercase(),
            description: self.description.trim().to_string(),
            is_default: self.active,
        })
    }
}

/// Pytanie o usunięcie dziennika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalQuestion {
    pub journal: Journal,
    /// Dziennik, do którego przejdą QSO.
    pub target: String,
    /// Co się stanie; `None`, dopóki program liczy.
    pub found: Option<JournalRemoval>,
    /// Usuwanie już zlecono. Nie da się go przerwać, więc okno nie udaje, że można.
    pub running: bool,
    focus: bool,
}

/// Polecenie z okna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalRequest {
    Create(Journal),
    Save(Journal),
    Activate(Journal),
    /// Policz, co zmieni usunięcie.
    Check {
        id: String,
        target: String,
    },
    Delete {
        id: String,
        target: String,
    },
}

#[derive(Default)]
pub struct JournalManagerDialog {
    pub is_open: bool,
    pub journals: Vec<Journal>,
    pub form: Option<JournalForm>,
    pub removal: Option<RemovalQuestion>,
    /// Program wykonuje poprzednie polecenie.
    pub busy: bool,
    pub status_message: Option<Msg>,
}

impl JournalManagerDialog {
    /// Lista dzienników z puli RO `DbHandle` (`v1.5.0` #6, O13) — bez blokady pisarza.
    pub fn reload_from(&mut self, db: &crate::core::database::DbHandle) {
        match db.read_blocking(LogDatabase::get_all_journals) {
            Ok(list) => self.journals = list,
            Err(e) => log::warn!("the journal list could not be read: {e}"),
        }
    }

    /// Pyta o usunięcie dziennika; QSO przejdą do `DEFAULT`, dopóki operator nie wybierze innego.
    pub fn ask_to_delete(&mut self, journal: Journal) -> JournalRequest {
        let target = "DEFAULT".to_string();
        let request = JournalRequest::Check {
            id: journal.id.clone(),
            target: target.clone(),
        };
        self.form = None;
        self.removal = Some(RemovalQuestion {
            journal,
            target,
            found: None,
            running: false,
            focus: true,
        });
        request
    }

    /// `Esc`: najpierw zamyka pytanie albo formularz. `true`, gdy było co zamknąć.
    pub fn step_back(&mut self) -> bool {
        if self
            .removal
            .as_ref()
            .is_some_and(|question| question.running)
        {
            return true;
        }
        self.removal.take().is_some() || self.form.take().is_some()
    }

    /// Lista i otwarty formularz po zmianie aktywnego dziennika.
    pub fn follow_active(&mut self, db: &crate::core::database::DbHandle) {
        if !self.is_open {
            return;
        }
        self.reload_from(db);
        if let Some(form) = &mut self.form {
            let edited = self.journals.iter().find(|journal| journal.id == form.id);
            form.active = edited.is_some_and(|journal| journal.is_default);
        }
    }

    /// Rysuje okno i oddaje polecenie operatora.
    pub fn render(&mut self, ctx: &egui::Context, lang: Language) -> Option<JournalRequest> {
        if !self.is_open {
            return None;
        }
        let title = tr(key::JOURNAL_TITLE, lang);
        let mut open = true;
        let mut close = false;
        let mut request = None;
        egui::Window::new(title)
            .id(egui::Id::new(WINDOW_ID))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                if self.removal.is_some() {
                    request = self.render_removal(ui, &palette, lang);
                } else if self.form.is_some() {
                    request = self.render_form(ui, &palette, lang);
                } else {
                    ui.horizontal(|ui| {
                        ui.heading(tr(key::JOURNAL_DEFINED_PROFILES, lang));
                        let button = secondary_button(&palette, tr(key::JOURNAL_NEW_PROFILE, lang));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(!self.busy, button).clicked() {
                                self.status_message = None;
                                self.form = Some(JournalForm::new());
                            }
                        });
                    });
                    ui.separator();
                    request = self.render_list(ui, &palette, lang);
                }
                if self.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let running = self.removal.as_ref().is_some_and(|q| q.running);
                        let text = if running {
                            key::JOURNAL_DELETE_RUNNING
                        } else {
                            key::JOURNAL_WORKING
                        };
                        let text = tr(text, lang);
                        let label = ui.label(text);
                        a11y::live_text(&label, Live::Polite, text);
                    });
                }
                if let Some(msg) = &self.status_message {
                    let text = format!("⚠ {}", msg.text(lang));
                    let label = ui.colored_label(palette.danger, &text);
                    a11y::live_text(&label, Live::Assertive, &text);
                }
                ui.separator();
                close = ui.button(tr(key::BTN_CLOSE, lang)).clicked();
            });
        a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
        if close || !open {
            self.is_open = false;
            self.form = None;
            // Trwające usuwanie kończy się w tle; o wyniku powie komunikat.
            self.removal = self.removal.take().filter(|question| question.running);
        }
        request
    }

    fn render_list(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        lang: Language,
    ) -> Option<JournalRequest> {
        let (mut request, mut edit, mut delete) = (None, None, None);
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for journal in &self.journals {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let (badge, color) = if journal.is_default {
                                (tr(key::JOURNAL_ACTIVE_BADGE, lang), palette.success)
                            } else {
                                ("", palette.text_primary)
                            };
                            let call = &journal.station_callsign;
                            let gap = if call.is_empty() { "" } else { ": " };
                            let header = format!("{badge}{call}{gap}{}", journal.shown_name(lang));
                            ui.label(egui::RichText::new(header).strong().color(color));
                        });
                        ui.label(format!(
                            "{}: {} | {}: {} | {}: {}",
                            tr(key::STATION_OPERATOR, lang),
                            journal.operator,
                            tr(key::GEO_LOCATOR, lang),
                            journal.my_gridsquare,
                            tr(key::QSO_PGA, lang),
                            journal.my_pga
                        ));
                        if !journal.description.is_empty() {
                            ui.label(egui::RichText::new(&journal.description).italics().small());
                        }
                        ui.add_enabled_ui(!self.busy, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let named = |ui: &mut egui::Ui, text: &str| {
                                    let name = format!("{text}: {}", journal.shown_name(lang));
                                    a11y::named(ui.button(text), &name).clicked()
                                };
                                if !journal.is_default && named(ui, tr(key::JOURNAL_ACTIVATE, lang))
                                {
                                    request = Some(JournalRequest::Activate(journal.clone()));
                                }
                                if named(ui, tr(key::JOURNAL_EDIT, lang)) {
                                    edit = Some(journal.clone());
                                }
                                if !journal.is_default
                                    && journal.id != "DEFAULT"
                                    && named(ui, tr(key::JOURNAL_DELETE, lang))
                                {
                                    delete = Some(journal.clone());
                                }
                            });
                        });
                    });
                }
            });
        if let Some(journal) = edit {
            self.status_message = None;
            self.form = Some(JournalForm::edit(&journal, lang));
        }
        if let Some(journal) = delete {
            self.status_message = None;
            request = Some(self.ask_to_delete(journal));
        }
        request
    }

    fn render_form(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        lang: Language,
    ) -> Option<JournalRequest> {
        let known: Vec<String> = self.journals.iter().map(|j| j.id.clone()).collect();
        let form = self.form.as_mut()?;
        let heading = if form.existing {
            Msg::new(key::JOURNAL_EDIT_TITLE)
                .arg("name", &form.name)
                .text(lang)
        } else {
            tr(key::JOURNAL_CREATE_TITLE, lang).to_string()
        };
        ui.label(egui::RichText::new(heading).strong());
        let mut entered = false;
        let first = std::mem::take(&mut form.focus);
        egui::Grid::new("journal_form")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                let mut row = |ui: &mut egui::Ui, label: &str, text: &mut String, focus: bool| {
                    let label = ui.label(label);
                    let field = egui::TextEdit::singleline(text)
                        .char_limit(200)
                        .desired_width(300.0);
                    let field = a11y::labelled(ui.add(field), &label);
                    if focus {
                        field.request_focus();
                    }
                    entered |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                };
                let with_colon = |key| format!("{}:", tr(key, lang));
                if !form.existing {
                    row(ui, tr(key::JOURNAL_ID_CODE, lang), &mut form.id, first);
                }
                let first = first && form.existing;
                row(
                    ui,
                    tr(key::JOURNAL_PROFILE_NAME, lang),
                    &mut form.name,
                    first,
                );
                row(
                    ui,
                    &with_colon(key::STATION_CALLSIGN),
                    &mut form.callsign,
                    false,
                );
                row(
                    ui,
                    &with_colon(key::STATION_OPERATOR),
                    &mut form.operator,
                    false,
                );
                row(ui, &with_colon(key::GEO_LOCATOR), &mut form.grid, false);
                row(ui, &with_colon(key::QSO_PGA), &mut form.pga, false);
                row(
                    ui,
                    &with_colon(key::JOURNAL_DESCRIPTION),
                    &mut form.description,
                    false,
                );
            });
        if form.active {
            ui.label(tr(key::JOURNAL_ACTIVE_IS_STATION, lang));
        }
        if form.existing {
            ui.label(tr(key::JOURNAL_CHANGE_ONLY_NEW, lang));
        }
        let (mut save, mut cancel) = (entered, false);
        ui.horizontal(|ui| {
            let button = primary_button(palette, tr(key::BTN_SAVE_ITEM, lang));
            save |= ui.add_enabled(!self.busy, button).clicked();
            let button = secondary_button(palette, tr(key::BTN_CANCEL, lang));
            cancel = ui.add(button).clicked();
        });
        if cancel {
            self.form = None;
            self.status_message = None;
            return None;
        }
        if !save || self.busy {
            return None;
        }
        match form.journal(&known) {
            Ok(journal) if form.existing => Some(JournalRequest::Save(journal)),
            Ok(journal) => Some(JournalRequest::Create(journal)),
            Err(why) => {
                self.status_message = Some(why);
                None
            }
        }
    }

    fn render_removal(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        lang: Language,
    ) -> Option<JournalRequest> {
        let question = self.removal.as_mut()?;
        let mut request = None;
        let heading =
            Msg::new(key::JOURNAL_DELETE_TITLE).arg("name", question.journal.shown_name(lang));
        ui.label(egui::RichText::new(heading.text(lang)).strong());
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(tr(key::JOURNAL_MOVE_TO, lang));
            let name = |id: &str| {
                let known = self.journals.iter().find(|journal| journal.id == id);
                known.map_or_else(|| id.to_string(), |journal| journal.shown_name(lang).into())
            };
            let before = question.target.clone();
            let choices = |ui: &mut egui::Ui, target: &mut String| {
                for journal in &self.journals {
                    if journal.id != question.journal.id {
                        let id = journal.id.clone();
                        ui.selectable_value(target, id, journal.shown_name(lang));
                    }
                }
            };
            ui.add_enabled_ui(!question.running, |ui| {
                let combo = egui::ComboBox::from_id_salt("journal_move_to")
                    .selected_text(name(&question.target))
                    .show_ui(ui, |ui| choices(ui, &mut question.target));
                a11y::link_label(&combo.response, &label);
            });
            if question.target != before {
                question.found = None;
                request = Some(JournalRequest::Check {
                    id: question.journal.id.clone(),
                    target: question.target.clone(),
                });
            }
        });
        let mut ready = false;
        if let Some(found) = &question.found {
            ready = found.duplicates == 0 && !self.busy;
            render_found(ui, found, palette, lang);
        }
        let (mut delete, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            // Domyślny przycisk niczego nie usuwa.
            let button = primary_button(palette, tr(key::BTN_CANCEL, lang));
            let button = ui.add_enabled(!question.running, button);
            if std::mem::take(&mut question.focus) {
                button.request_focus();
            }
            cancel = button.clicked();
            let button = secondary_button(palette, tr(key::JOURNAL_DELETE_CONFIRM, lang));
            delete = ui.add_enabled(ready, button).clicked();
        });
        if delete {
            question.running = true;
            return Some(JournalRequest::Delete {
                id: question.journal.id.clone(),
                target: question.target.clone(),
            });
        }
        if cancel {
            self.removal = None;
            self.status_message = None;
        }
        request
    }
}

fn render_found(ui: &mut egui::Ui, found: &JournalRemoval, palette: &Palette, lang: Language) {
    let counts = Msg::new(key::JOURNAL_DELETE_COUNTS)
        .arg("count", found.qsos)
        .arg("queued", found.queued)
        .text(lang);
    let label = ui.label(&counts);
    a11y::live_text(&label, Live::Polite, &counts);
    if found.without_call > 0 {
        let text = Msg::new(key::JOURNAL_DELETE_WITHOUT_CALL).arg("count", found.without_call);
        ui.colored_label(palette.warning, format!("⚠ {}", text.text(lang)));
    }
    if found.duplicates == 0 {
        return;
    }
    let text = Msg::new(key::JOURNAL_DELETE_DUPLICATES)
        .arg("count", found.duplicates)
        .text(lang);
    let label = ui.colored_label(palette.danger, format!("⚠ {text}"));
    a11y::live_text(&label, Live::Assertive, &text);
    egui::ScrollArea::vertical()
        .id_salt("journal_duplicates")
        .max_height(140.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for qso in &found.examples {
                ui.label(format!(
                    "{} · {} {} · {} {}",
                    qso.callsign, qso.qso_date, qso.time_on, qso.band, qso.mode
                ));
            }
            let more = found.duplicates.saturating_sub(found.examples.len());
            if more > 0 {
                let more = Msg::new(key::HISTORY_MORE_ROWS).arg("count", more);
                ui.label(more.text(lang));
            }
        });
}
