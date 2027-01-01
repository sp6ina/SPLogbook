// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Różnice między stacjami Multi-Op: usunięte i poprawione QSO oraz inne dzienniki. O każdej
//! decyduje operator (`v1.6.0` 7B).

use super::a11y;
use super::app::SpLogApp;
use super::app::app_history::{field_name, shown_value};
use super::theme::ThemeExt;
use crate::core::database::ChangeOrigin;
use crate::core::database::departed::Departed;
use crate::core::database::history::RecordChange;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::qso::{QsoIdentity, QsoRecord};
use crate::core::qso_change::{FieldChange, OnConflict};
use crate::gui::state::history::LogChange;
use crate::gui::state::{Difference, DifferenceRow, ToastSeverity};
use crate::sync::{HeldQso, JournalTag, ProposedChange, proposed_fields};
use eframe::egui;

/// Decyzja z okna Multi-Op.
enum Decision {
    Leave(usize),
    /// Pobiera QSO, przyjmuje poprawkę albo usunięcie.
    Accept(usize),
    LeaveAll,
    FetchAll,
    Join(JournalTag),
}

fn contact(identity: &QsoIdentity) -> String {
    let (date, time) = (&identity.date, &identity.time);
    let part = |text: &str, from: usize, to: usize| text.get(from..to).unwrap_or("").to_string();
    format!(
        "{} {} {} {}-{}-{} {}:{}",
        identity.callsign,
        identity.band.to_lowercase(),
        identity.submode.as_deref().unwrap_or(&identity.mode),
        part(date, 0, 4),
        part(date, 4, 6),
        part(date, 6, 8),
        part(time, 0, 2),
        part(time, 2, 4),
    )
}

fn fields_text(fields: &[FieldChange], lang: Language) -> String {
    let one = |field: &FieldChange| {
        format!(
            "{} {} → {}",
            field_name(&field.field, lang),
            shown_value(&field.before, lang),
            shown_value(&field.after, lang)
        )
    };
    fields.iter().map(one).collect::<Vec<_>>().join(", ")
}

impl DifferenceRow {
    /// Co się różni, pełnym zdaniem.
    fn text(&self, lang: Language) -> String {
        let say = |text, qso: String| Msg::new(text).arg("station", &self.station).arg("qso", qso);
        let changed = |text, before: &QsoRecord, after: &QsoRecord| {
            say(text, contact(&before.identity())).arg(
                "changes",
                fields_text(&proposed_fields(before, after), lang),
            )
        };
        let msg = match &self.what {
            Difference::Held(HeldQso { identity, why }) => match why {
                Departed::Deleted { .. } => say(key::MULTIOP_DIFF_DELETED, contact(identity)),
                Departed::Changed { before, now } => {
                    changed(key::MULTIOP_DIFF_CHANGED, before, now)
                }
                Departed::Unknown => say(key::MULTIOP_DIFF_UNKNOWN, contact(identity)),
            },
            Difference::Proposed { change, .. } => match &change.after {
                Some(after) => changed(key::MULTIOP_DIFF_THEIR_CHANGE, &change.before, after),
                None => say(
                    key::MULTIOP_DIFF_THEIR_DELETE,
                    contact(&change.before.identity()),
                ),
            },
        };
        msg.text(lang)
    }

    fn accept_label(&self) -> Key {
        match &self.what {
            Difference::Held(_) => key::MULTIOP_DIFF_FETCH,
            Difference::Proposed { change, .. } if change.after.is_some() => {
                key::MULTIOP_DIFF_ACCEPT_CHANGE
            }
            Difference::Proposed { .. } => key::MULTIOP_DIFF_ACCEPT_DELETE,
        }
    }
}

/// Dzienniki stacji i lista różnic w oknie Multi-Op.
pub fn render(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let mut decision = None;
    if let Some(service) = &app.sync_ui.service {
        let now = Msg::new(key::MULTIOP_JOURNAL_NOW).arg("name", service.journal().name);
        ui.label(now.text(lang));
    }
    let warning = ui.palette().warning;
    for (station, theirs) in &app.sync_ui.other_journals {
        ui.separator();
        let ours = app.active_journal.shown_name(lang);
        let text = Msg::new(key::MULTIOP_JOURNALS)
            .arg("station", station)
            .arg("theirs", &theirs.name)
            .arg("ours", ours);
        ui.colored_label(warning, format!("⚠ {}", text.text(lang)));
        let join = Msg::new(key::MULTIOP_JOURNALS_JOIN).arg("ours", ours);
        if ui.button(join.text(lang)).clicked() {
            decision = Some(Decision::Join(theirs.clone()));
        }
    }
    if !app.sync_ui.differences.is_empty() {
        decision = render_list(&app.sync_ui.differences, ui, lang).or(decision);
    }
    match decision {
        Some(Decision::Leave(row)) => app.sync_ui.leave(&app.active_journal.id, &[row]),
        Some(Decision::LeaveAll) => {
            let all: Vec<usize> = (0..app.sync_ui.differences.len()).collect();
            app.sync_ui.leave(&app.active_journal.id, &all);
        }
        Some(Decision::Accept(row)) => app.accept_difference(row),
        Some(Decision::FetchAll) => app.fetch_held(),
        Some(Decision::Join(theirs)) => app.join_other_journal(&theirs),
        None => {}
    }
}

fn render_list(rows: &[DifferenceRow], ui: &mut egui::Ui, lang: Language) -> Option<Decision> {
    let mut decision = None;
    ui.separator();
    let title = Msg::new(key::MULTIOP_DIFF_TITLE).arg("count", rows.len());
    ui.strong(title.text(lang));
    ui.label(tr(key::MULTIOP_DIFF_EXPLAIN, lang));
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr(key::MULTIOP_DIFF_LEAVE_ALL, lang)).clicked() {
            decision = Some(Decision::LeaveAll);
        }
        let held = rows
            .iter()
            .any(|row| matches!(row.what, Difference::Held(_)));
        let fetch = egui::Button::new(tr(key::MULTIOP_DIFF_FETCH_ALL, lang));
        if ui.add_enabled(held, fetch).clicked() {
            decision = Some(Decision::FetchAll);
        }
    });
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("multi_op_differences")
        .max_height(180.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, rows.len(), |ui, shown| {
            for index in shown {
                let row = &rows[index];
                let text = row.text(lang);
                ui.horizontal(|ui| {
                    for (label, chosen) in [
                        (key::MULTIOP_DIFF_LEAVE, Decision::Leave(index)),
                        (row.accept_label(), Decision::Accept(index)),
                    ] {
                        let label = tr(label, lang);
                        let button = ui.button(label);
                        if a11y::named(button, &format!("{label}: {text}")).clicked() {
                            decision = Some(chosen);
                        }
                    }
                    ui.add(egui::Label::new(text.as_str()).truncate())
                        .on_hover_text(&text);
                });
            }
        });
    decision
}

impl SpLogApp {
    /// Aktywny dziennik pod nazwą, którą widzi operator.
    pub(crate) fn sync_journal(&self) -> JournalTag {
        JournalTag {
            id: self.active_journal.id.clone(),
            name: self
                .active_journal
                .shown_name(self.gui.appearance.language)
                .to_string(),
        }
    }

    /// Stacja pracuje w innym dzienniku. Powtórzone połączenie nie mówi o tym drugi raz.
    pub(crate) fn note_other_journal(&mut self, station: String, theirs: JournalTag) {
        let known = &mut self.sync_ui.other_journals;
        if known.contains(&(station.clone(), theirs.clone())) {
            return;
        }
        known.retain(|(other, _)| *other != station);
        let lang = self.gui.appearance.language;
        let text = Msg::new(key::MULTIOP_JOURNALS)
            .arg("station", &station)
            .arg("theirs", &theirs.name)
            .arg("ours", self.active_journal.shown_name(lang))
            .text(lang);
        known.push((station, theirs));
        self.warn_multi_op(text);
    }

    /// Nowe różnice do decyzji; pozostawione wcześniej nie wracają.
    pub(crate) fn note_differences(&mut self, station: &str, found: Vec<Difference>) {
        let journal = self.active_journal.id.clone();
        let added = self.sync_ui.add_differences(&journal, station, found);
        if added == 0 {
            return;
        }
        let text = Msg::new(key::MULTIOP_DIFF_FOUND)
            .arg("station", station)
            .arg("count", added)
            .text(self.gui.appearance.language);
        self.warn_multi_op(text);
    }

    /// Ostrzeżenie w dzienniku zdarzeń okna, w powiadomieniu i w pasku stanu.
    pub(crate) fn warn_multi_op(&mut self, text: String) {
        self.sync_ui.push_log(text.clone());
        self.gui
            .chrome
            .push_status_toast(ToastSeverity::Warning, format!("⚠ {text}"));
        self.gui.chrome.status_message = Some(text);
    }

    /// Wykonane działanie operatora jako propozycja dla innych stacji. Potwierdzenia i duże
    /// usunięcia, których wersji historia nie ma, zostają u siebie.
    pub(crate) fn propose_to_stations(&self, changes: &[crate::core::database::QsoChange]) {
        use crate::core::database::QsoChange;
        let Some(service) = &self.sync_ui.service else {
            return;
        };
        let journal = &self.active_journal.id;
        let proposal = |before: &QsoRecord, after: Option<&QsoRecord>| ProposedChange {
            journal: journal.clone(),
            before: Box::new(before.clone()),
            after: after.cloned().map(Box::new),
        };
        let proposals: Vec<ProposedChange> = changes
            .iter()
            .filter_map(|change| match change {
                QsoChange::Updated { before, after } => {
                    let differs = !proposed_fields(before, after).is_empty();
                    differs.then(|| proposal(before, Some(after)))
                }
                QsoChange::Deleted(before) => Some(proposal(before, None)),
                QsoChange::Inserted(qso) => Some(ProposedChange::restored(journal, qso)),
            })
            .collect();
        if !proposals.is_empty() {
            service.propose(proposals);
        }
    }

    fn join_other_journal(&mut self, theirs: &JournalTag) {
        if let Some(service) = &self.sync_ui.service {
            service.join_journal(&theirs.id);
        }
        self.sync_ui
            .other_journals
            .retain(|(_, known)| known.id != theirs.id);
    }

    fn fetch_held(&mut self) {
        let mut wanted: std::collections::BTreeMap<String, Vec<QsoIdentity>> =
            std::collections::BTreeMap::new();
        self.sync_ui.differences.retain(|row| match &row.what {
            Difference::Held(held) => {
                let station = wanted.entry(row.station.clone()).or_default();
                station.push(held.identity.clone());
                false
            }
            Difference::Proposed { .. } => true,
        });
        if let Some(service) = &self.sync_ui.service {
            for (station, identities) in &wanted {
                service.fetch(station, identities);
            }
        }
    }

    pub(crate) fn accept_difference(&mut self, row: usize) {
        let Some(DifferenceRow { station, what }) = self.sync_ui.differences.get(row).cloned()
        else {
            return;
        };
        let done = match what {
            Difference::Held(held) => {
                if let Some(service) = &self.sync_ui.service {
                    service.fetch(&station, &[held.identity]);
                }
                true
            }
            Difference::Proposed { id, change } => self.accept_proposal(id, &change),
        };
        if done {
            self.sync_ui.differences.remove(row);
        }
    }

    /// `true`: propozycja jest załatwiona. Odmowa zapisu zostawia ją na liście.
    fn accept_proposal(&mut self, id: i64, change: &ProposedChange) -> bool {
        // QSO mogło się od tego czasu zmienić albo zniknąć.
        let journal = self.active_journal.id.clone();
        let stored = self
            .services
            .db
            .read_blocking(move |db| db.get_qso_by_id_scoped(id, &journal));
        let current = match stored {
            Ok(current) => current,
            Err(e) => {
                self.report_error(e.to_string());
                return false;
            }
        };
        if current.is_none_or(|qso| qso.identity() != change.before.identity()) {
            self.say(Msg::new(key::MULTIOP_DIFF_GONE));
            return true;
        }
        if let Some(after) = &change.after {
            let records = vec![RecordChange {
                id,
                changes: proposed_fields(&change.before, after),
            }];
            let edit = LogChange::Edit {
                records,
                origin: ChangeOrigin::Edit,
            };
            return self.run_change(edit, OnConflict::Ask);
        }
        match self.delete_qsos(&[id]) {
            Ok(_) => {
                self.say(Msg::new(key::MSG_QSO_DELETED_MULTIPLE).arg("count", 1));
                true
            }
            Err(e) => {
                self.report_error(e.to_string());
                false
            }
        }
    }
}
