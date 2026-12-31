// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Znak dziennika, którego program nie jest pewny ([`crate::core::open_calls`]): kiedy powstaje
//! taki stan, policzenie QSO w tle, pytanie do operatora i skutek odpowiedzi.

use super::*;
use crate::core::database::journal_change::BlankCalls;
use crate::core::database::{DbHandle, DbResult, Journal, LogDatabase};
use crate::core::i18n::{Msg, key};
use crate::core::open_calls::{OpenCall, found_after_swap, found_at_start};
use crate::core::own_station::own_call;
use crate::gui::open_call_window::{Answer, Question, render};
use crate::gui::state::ToastSeverity;
use crate::gui::state::runtime::NoticeSender;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// Dziennik i jego QSO bez własnego znaku; `None`, gdy dziennika już nie ma.
type Counted = Option<(Journal, BlankCalls)>;

/// Pytania o znak w tej sesji.
#[derive(Default)]
pub struct OpenCallWork {
    counting: Option<Receiver<(String, DbResult<Counted>)>>,
    counted: BTreeMap<String, (Journal, BlankCalls)>,
    /// „Zdecyduję później”: pytanie samo wróci dopiero po ponownym uruchomieniu.
    later: BTreeSet<String>,
    /// Dziennik, o który program teraz pyta.
    asked: Option<String>,
    focus: bool,
    /// Praca się nie udała: ponowi ją operator albo następny start.
    failed: bool,
    /// Dzienniki sprzed podmiany bazy, dopóki nowa nie jest otwarta.
    before_swap: Option<Vec<Journal>>,
}

impl OpenCallWork {
    /// Czy pytanie jest na ekranie.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.asked
            .as_ref()
            .is_some_and(|id| self.counted.contains_key(id))
    }

    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        self.counting.is_none()
    }
}

/// Ostrzega po eksporcie, że w pliku są QSO bez znaku, bo operator jeszcze nie odpowiedział.
pub(crate) fn warn_after_export(notice: &NoticeSender, db: &DbHandle, journal: &str) {
    if !db.open_calls().contains(journal) {
        return;
    }
    let journal = journal.to_string();
    match db.read_blocking(move |db| db.blank_calls(&journal)) {
        Ok(blank) if blank.count > 0 => notice.send(
            ToastSeverity::Warning,
            Msg::new(key::OPEN_CALL_EXPORT).arg("count", blank.count),
        ),
        Ok(_) => {}
        Err(e) => log::warn!("own calls after an export: {e}"),
    }
}

impl SpLogApp {
    fn open_calls(&self) -> &[OpenCall] {
        self.config.open_calls.as_deref().unwrap_or_default()
    }

    fn open_call(&self, journal: &str) -> Option<&OpenCall> {
        self.open_calls()
            .iter()
            .find(|call| call.journal_id == journal)
    }

    pub(super) fn call_is_open(&self, journal: &str) -> bool {
        self.open_call(journal).is_some()
    }

    /// Znak dla nowych QSO dziennika, który czeka na odpowiedź, o ile jest znany.
    pub(super) fn current_open_call(&self, journal: &str) -> Option<&str> {
        self.open_call(journal)
            .map(|call| call.current_call.as_str())
            .filter(|call| !call.is_empty())
    }

    fn set_open_calls(&mut self, open: Vec<OpenCall>) {
        self.services.db.open_calls().set(&open);
        self.config.open_calls = Some(open);
    }

    /// Start programu, zanim ruszy wysyłka: różnica zastana w tej chwili nie jest nową zmianą.
    /// `settings` jest puste, gdy konfigurację wczytano awaryjnie, bo wtedy nie jest wolą
    /// operatora.
    pub(super) fn find_open_calls(&mut self, settings: &str) {
        let journals = self
            .services
            .db
            .read_blocking(LogDatabase::get_all_journals);
        let saved = self.config.open_calls.as_deref();
        match journals {
            Ok(journals) => {
                let open = found_at_start(saved, &journals, settings);
                self.set_open_calls(open);
            }
            Err(e) => {
                log::error!("own calls of the journals: {e}");
                self.services.db.open_calls().set(saved.unwrap_or_default());
            }
        }
    }

    /// Przed podmianą pliku bazy.
    pub(super) fn journals_before_swap(work: &mut OpenCallWork, db: &LogDatabase) {
        if work.before_swap.is_none() && db.file_path().is_some() {
            work.before_swap = db.get_all_journals().ok();
        }
    }

    /// Dzienniki podmienionej bazy; `None` dla bazy zastępczej, która nic nie zmienia.
    pub(super) fn journals_of_swapped(db: &LogDatabase) -> Option<Result<Vec<Journal>, String>> {
        db.file_path()
            .is_some()
            .then(|| db.get_all_journals().map_err(|e| e.to_string()))
    }

    /// Po podmianie, zanim wysyłka ruszy na nowym pliku.
    pub(super) fn journals_after_swap(&mut self, journals: Option<Result<Vec<Journal>, String>>) {
        let Some(journals) = journals else {
            return;
        };
        let before = self
            .gui
            .dialogs
            .open_calls
            .before_swap
            .take()
            .unwrap_or_default();
        match journals {
            Ok(journals) => {
                let settings = if self.paths.config_auto_save_disabled {
                    ""
                } else {
                    &self.config.station.callsign
                };
                let open = found_after_swap(self.open_calls(), &before, &journals, settings);
                self.gui.dialogs.open_calls = OpenCallWork::default();
                self.set_open_calls(open);
            }
            Err(e) => log::error!("own calls after the log was replaced: {e}"),
        }
    }

    /// Znak z ustawień dotyczy teraz aktywnego dziennika. Ustawienia, które przy starcie nie
    /// miały znaku, dopiero teraz mówią, czy jest różnica.
    pub(super) fn note_open_call(&mut self) {
        let active = &self.active_journal.id;
        if self.paths.config_auto_save_disabled || !self.call_is_open(active) {
            return;
        }
        let settings = own_call(&self.config.station.callsign).unwrap_or_default();
        let in_log = own_call(&self.active_journal.station_callsign).unwrap_or_default();
        let mut open = self.open_calls().to_vec();
        let Some(n) = open.iter().position(|call| call.journal_id == *active) else {
            return;
        };
        let call = &mut open[n];
        if call.settings_call.is_empty() && !settings.is_empty() {
            if settings == in_log {
                open.remove(n);
                self.set_open_calls(open);
                return;
            }
            call.settings_call.clone_from(&settings);
        }
        if call.current_call != settings {
            call.current_call = settings;
        }
        if open != self.open_calls() {
            self.set_open_calls(open);
        }
    }

    /// Raz na klatkę: liczy QSO w tle, zamyka sprawy, w których nie ma o co pytać, i pyta.
    pub(crate) fn poll_open_calls(&mut self, ctx: &egui::Context) {
        if self.open_calls().is_empty() {
            return;
        }
        self.take_open_call_count();
        let busy = !self.gui.dialogs.journal_work.is_free();
        let work = &self.gui.dialogs.open_calls;
        if busy || work.failed || work.counting.is_some() || self.storage_decision_pending() {
            return;
        }
        // Pierwsza klatka nie czeka na dziennik.
        if ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT) == 0 {
            ctx.request_repaint();
            return;
        }
        let active = &self.active_journal.id;
        let mut ids: Vec<String> = self
            .open_calls()
            .iter()
            .map(|call| call.journal_id.clone())
            .collect();
        ids.sort_by_key(|id| id != active);
        for id in &ids {
            let Some((journal, blank)) = self.gui.dialogs.open_calls.counted.get(id) else {
                self.count_blank_calls(id.clone());
                return;
            };
            if blank.count == 0 && !self.paths.config_auto_save_disabled {
                let journal = journal.clone();
                self.settle_open_call(journal, None, 0);
                return;
            }
        }
        if self.gui.dialogs.open_calls.asked.is_none() && self.may_ask() {
            let work = &self.gui.dialogs.open_calls;
            let ask = |id: &String| {
                !work.later.contains(id)
                    && work.counted.get(id).is_some_and(|(_, b)| b.count > 0)
                    && self
                        .open_call(id)
                        .is_some_and(|call| !call.settings_call.is_empty())
            };
            if let Some(id) = ids.into_iter().find(ask) {
                self.show_open_call(id);
            }
        }
    }

    /// Czy program może teraz sam pokazać pytanie: nie nad innym oknem, nie w trakcie nadawania i
    /// nie w połowie wpisywania QSO.
    fn may_ask(&self) -> bool {
        !self.any_modal_open()
            && !self.paths.config_auto_save_disabled
            && !self.cat.ptt_active
            && !self.cat.rig_state.ptt
            && !self.is_transmitting()
            && self.entry.callsign.trim().is_empty()
    }

    fn show_open_call(&mut self, journal: String) {
        let work = &mut self.gui.dialogs.open_calls;
        work.asked = Some(journal);
        work.focus = true;
        self.runtime.request_repaint();
    }

    /// Pyta na polecenie operatora: o ten dziennik albo o pierwszy z listy.
    pub(crate) fn ask_about_open_call(&mut self, journal: Option<&str>) {
        let wanted = journal.unwrap_or(&self.active_journal.id);
        let id = match self.open_call(wanted) {
            Some(call) => call.journal_id.clone(),
            None if journal.is_some() => return,
            None => match self.open_calls().first() {
                Some(call) => call.journal_id.clone(),
                None => return,
            },
        };
        let work = &mut self.gui.dialogs.open_calls;
        work.later.remove(&id);
        work.failed = false;
        work.counted.remove(&id);
        self.show_open_call(id);
    }

    /// QSO w dziennikach się zmieniły: liczby w pytaniach są nieaktualne.
    pub(super) fn recount_blank_calls(&mut self) {
        self.gui.dialogs.open_calls.counted.clear();
    }

    /// Ile QSO tego dziennika czeka na odpowiedź; `None`, gdy dziennik nie czeka.
    pub(super) fn undecided_calls(&self, journal: &str) -> Option<usize> {
        self.open_call(journal)?;
        let (_, blank) = self.gui.dialogs.open_calls.counted.get(journal)?;
        (blank.count > 0).then_some(blank.count)
    }

    fn count_blank_calls(&mut self, id: String) {
        let (sender, receiver) = sync_channel(1);
        let (db, wake) = (self.services.db.clone(), self.repaint_waker());
        let spawned = std::thread::Builder::new()
            .name("own-calls".to_string())
            .spawn(move || {
                let of = id.clone();
                let counted = db.read_blocking(move |db| {
                    let journal = db.get_journal(&of)?;
                    let blank = db.blank_calls(&of)?;
                    Ok(journal.map(|journal| (journal, blank)))
                });
                if sender.send((id, counted)).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => self.gui.dialogs.open_calls.counting = Some(receiver),
            Err(e) => self.open_call_failed(&e),
        }
    }

    fn take_open_call_count(&mut self) {
        let Some(counting) = &self.gui.dialogs.open_calls.counting else {
            return;
        };
        let counted = match counting.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
            Ok(counted) => Some(counted),
        };
        self.gui.dialogs.open_calls.counting = None;
        match counted {
            Some((id, Ok(Some(found)))) => {
                self.gui.dialogs.open_calls.counted.insert(id, found);
            }
            Some((id, Ok(None))) => self.close_open_call(&id),
            Some((_, Err(e))) => self.open_call_failed(&e),
            None => self.open_call_failed(&"the worker stopped"),
        }
    }

    fn open_call_failed(&mut self, error: &dyn std::fmt::Display) {
        self.gui.dialogs.open_calls.failed = true;
        self.gui.dialogs.open_calls.asked = None;
        self.fail(Msg::new(key::JOURNAL_DATABASE_ERROR).arg("detail", error));
    }

    /// Zapisuje odpowiedź. Znak w wierszu dziennika to odtąd ustawienia, z którymi pracuje, a dla
    /// dziennika bez takich ustawień znak wybrany przez operatora.
    fn settle_open_call(&mut self, journal: Journal, call: Option<String>, upto: i64) -> bool {
        let active = journal.id == self.active_journal.id;
        let journal = if active && self.paths.config_auto_save_disabled {
            // Ustawienia wczytane awaryjnie nie zmieniają dziennika.
            journal
        } else if active {
            self.current_station_journal()
        } else {
            let current = self.current_open_call(&journal.id).map(str::to_string);
            let kept = journal.station_callsign.clone();
            Journal {
                station_callsign: current.or_else(|| call.clone()).unwrap_or(kept),
                ..journal
            }
        };
        self.settle_journal(journal, call, upto)
    }

    /// Po zapisie: dziennik ma znak, którego program jest pewny.
    pub(super) fn open_call_settled(&mut self, journal: Journal, call: Option<&str>) {
        let id = journal.id.clone();
        if id == self.active_journal.id {
            self.active_journal = journal;
        }
        if let Some(call) = call {
            let work = &self.gui.dialogs.open_calls;
            let count = work.counted.get(&id).map_or(0, |(_, blank)| blank.count);
            self.say(
                Msg::new(key::OPEN_CALL_DONE)
                    .arg("count", count)
                    .arg("call", call),
            );
        }
        self.close_open_call(&id);
        self.recheck_log(&id);
    }

    fn close_open_call(&mut self, id: &str) {
        let work = &mut self.gui.dialogs.open_calls;
        work.counted.remove(id);
        work.later.remove(id);
        work.asked = work.asked.take().filter(|asked| asked != id);
        let mut open = self.open_calls().to_vec();
        open.retain(|call| call.journal_id != id);
        self.set_open_calls(open);
        self.save_station_config();
    }

    /// Odpowiedzi nie zapisano: albo przybyły QSO, których operator nie widział, albo baza
    /// odmówiła (`error`).
    pub(super) fn open_call_not_settled(&mut self, id: &str, error: Option<Msg>) {
        match error {
            None => self.ask_about_open_call(Some(id)),
            Some(error) => {
                self.gui.dialogs.open_calls.failed = true;
                self.gui.dialogs.open_calls.asked = None;
                self.fail(error);
            }
        }
    }

    /// Pytanie z danymi dla okna.
    pub(crate) fn open_question(&self) -> Option<(String, Question)> {
        let work = &self.gui.dialogs.open_calls;
        let id = work.asked.as_ref()?;
        let (journal, blank) = work.counted.get(id)?;
        let call = self.open_call(id)?;
        let lang = self.gui.appearance.language;
        let question = Question {
            journal: format!("{} ({id})", journal.shown_name(lang)),
            count: blank.count,
            first: blank.first.clone(),
            last: blank.last.clone(),
            journal_call: own_call(&journal.station_callsign).unwrap_or_default(),
            settings_call: call.settings_call.clone(),
        };
        Some((id.clone(), question))
    }

    pub(crate) fn render_open_call(&mut self, ctx: &egui::Context) {
        let Some((id, question)) = self.open_question() else {
            return;
        };
        let lang = self.gui.appearance.language;
        let focus = &mut self.gui.dialogs.open_calls.focus;
        if let Some(answer) = render(ctx, lang, &question, focus) {
            self.answer_open_call(&id, answer);
        }
    }

    pub(crate) fn answer_open_call(&mut self, id: &str, answer: Answer) {
        let work = &mut self.gui.dialogs.open_calls;
        match answer {
            Answer::All(call) => {
                let Some((journal, blank)) = work.counted.get(id).cloned() else {
                    return;
                };
                // Trwa inna praca na dziennikach i następna już czeka: pytanie zostaje.
                if self.settle_open_call(journal, Some(call), blank.upto) {
                    self.gui.dialogs.open_calls.asked = None;
                }
            }
            Answer::Later | Answer::Look => {
                work.asked = None;
                work.later.insert(id.to_string());
                if answer == Answer::Look {
                    self.look_at_open_call(id);
                }
            }
        }
    }

    /// `Esc` w pytaniu działa jak „Zdecyduję później”.
    pub(super) fn postpone_open_call(&mut self) -> bool {
        let Some((id, _)) = self.open_question() else {
            return false;
        };
        self.answer_open_call(&id, Answer::Later);
        true
    }
}
