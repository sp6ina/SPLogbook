// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Praca na dziennikach w tle: dane stacji zapisywane w aktywnym dzienniku, polecenia okna
//! dzienników i przełączanie.
//!
//! Aktywny dziennik i bieżąca stacja to jedno. Zmiana znaku dziennika daje najpierw dotychczasowy
//! znak wszystkim QSO, które go nie mają, więc w dużym dzienniku trwa; nowe QSO zapisują się w
//! tym czasie normalnie.

use super::*;
use crate::core::database::journal_change::JournalRemoval;
use crate::core::database::journals::{Journal, JournalError};
use crate::core::database::{DbHandle, DbResult};
use crate::core::i18n::{Key, Language, Msg, key};
use crate::core::own_station::{fill_own_call, own_call};
use crate::gui::journal_manager::JournalRequest;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// Polecenie wykonywane w tle.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    /// Bieżące dane stacji do aktywnego dziennika.
    Station(Journal),
    Create(Journal),
    Save(Journal),
    /// Odpowiedź, jakim znakiem zrobiono QSO bez własnego (`upto`: ostatnie policzone); `None`,
    /// gdy dziennik ich nie ma. `journal` to jego nowe dane.
    Settle {
        journal: Journal,
        call: Option<String>,
        upto: i64,
    },
    Check {
        id: String,
        target: String,
    },
    Delete {
        id: String,
        target: String,
    },
}

/// Co zrobiono.
#[derive(Debug)]
enum Done {
    /// Dane dziennika zapisane; `former`: jego znak sprzed zmiany.
    Saved {
        former: Option<String>,
    },
    Checked(JournalRemoval),
    Moved(usize),
    /// `false`: przybyły QSO, których operator nie widział, więc nic nie zapisano.
    Settled(bool),
}

type Answer = (Task, DbResult<Result<Done, JournalError>>);

/// Praca na dziennikach: najwyżej jedno polecenie naraz.
#[derive(Default)]
pub struct JournalWork {
    running: Option<Receiver<Answer>>,
    /// Dziennik do przełączenia, gdy tylko dane opuszczanego będą zapisane.
    switch_to: Option<Journal>,
    /// Dane stacji, których nie udało się zapisać: bez powtarzania w każdej klatce.
    failed: Option<Journal>,
    /// Polecenie okna, które czeka na koniec bieżącej pracy.
    next: Option<Task>,
}

impl JournalWork {
    /// Czy nic nie trwa i nic nie czeka.
    pub(super) fn is_free(&self) -> bool {
        self.running.is_none() && self.next.is_none() && self.switch_to.is_none()
    }
}

#[cfg(test)]
impl JournalWork {
    pub(crate) fn is_idle(&self) -> bool {
        self.running.is_none() && self.next.is_none() && self.switch_to.is_none()
    }
}

fn carry_out(db: &DbHandle, task: &Task) -> DbResult<Result<Done, JournalError>> {
    match task.clone() {
        Task::Station(journal) | Task::Save(journal) => {
            let id = journal.id.clone();
            let former = db.write_blocking(move |db| db.journal_own_call(&id))?;
            if former.is_some() && former != own_call(&journal.station_callsign) {
                let mut after = Some(0);
                while let Some(last) = after {
                    let id = journal.id.clone();
                    after = db.write_blocking(move |db| db.keep_own_call_ahead(&id, last))?;
                }
            }
            let station_only = matches!(task, Task::Station(_));
            db.write_blocking(move |db| {
                if station_only {
                    db.update_journal_station(&journal)?;
                    return Ok(Ok(Done::Saved { former }));
                }
                Ok(db.save_journal(&journal).map(|_| Done::Saved { former }))
            })
        }
        Task::Create(journal) => db.write_blocking(move |db| {
            db.create_journal(&journal)?;
            Ok(Ok(Done::Saved { former: None }))
        }),
        Task::Settle {
            journal,
            call,
            upto,
        } => {
            let mut after = call.as_ref().map(|_| 0);
            while let Some(last) = after {
                let (id, call) = (journal.id.clone(), call.clone().unwrap_or_default());
                after =
                    db.write_blocking(move |db| db.give_own_call_ahead(&id, &call, last, upto))?;
            }
            db.write_blocking(move |db| db.settle_own_call(&journal, call.as_deref(), upto))
                .map(|settled| Ok(Done::Settled(settled)))
        }
        Task::Check { id, target } => db
            .read_blocking(move |db| db.journal_removal(&id, &target))
            .map(|found| Ok(Done::Checked(found))),
        Task::Delete { id, target } => {
            db.write_blocking(move |db| Ok(db.delete_journal_into(&id, &target).map(Done::Moved)))
        }
    }
}

impl SpLogApp {
    /// Dane stacji do zapisania w aktywnym dzienniku. Znak, o który program dopiero pyta, zostaje
    /// w nim bez zmian.
    pub(super) fn journal_with_station(&self) -> Journal {
        let mut journal = self.current_station_journal();
        if self.call_is_open(&journal.id) {
            let kept = &self.active_journal.station_callsign;
            journal.station_callsign.clone_from(kept);
        }
        journal
    }

    /// Aktywny dziennik z bieżącymi danymi stacji. Stacja bez znaku nie kasuje danych dziennika.
    pub(super) fn current_station_journal(&self) -> Journal {
        let station = &self.config.station;
        let mut journal = self.active_journal.clone();
        if !station.callsign.trim().is_empty() {
            journal.station_callsign.clone_from(&station.callsign);
            journal.operator.clone_from(&station.operator);
            journal.my_gridsquare.clone_from(&station.gridsquare);
            journal.my_pga = station.pga_gmina.clone().unwrap_or_default();
        }
        journal
    }

    /// Raz na klatkę: odbiera wynik i zaczyna to, co na niego czekało.
    pub(crate) fn poll_journals(&mut self) {
        let work = &mut self.gui.dialogs.journal_work;
        if let Some(running) = &work.running {
            match running.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    log::error!("journals: the worker stopped");
                    *work = JournalWork::default();
                    self.gui.dialogs.journal_dialog.busy = false;
                    self.gui.dialogs.journal_dialog.removal = None;
                }
                Ok((task, result)) => {
                    work.running = None;
                    self.gui.dialogs.journal_dialog.busy = false;
                    self.finish_journal_task(task, result);
                }
            }
        }
        if let Some(task) = self.gui.dialogs.journal_work.next.take() {
            self.start_journal_task(task);
        }
        if self.gui.dialogs.journal_work.running.is_none()
            && let Some(journal) = self.gui.dialogs.journal_work.switch_to.take()
        {
            self.switch_active_journal(journal);
            let db = self.services.db.clone();
            self.gui.dialogs.journal_dialog.follow_active(&db);
        }
    }

    /// Zapisuje w tle dane stacji, które różnią się od danych aktywnego dziennika. Konfiguracja
    /// wczytana awaryjnie nie jest wolą operatora, więc nie zmienia dziennika.
    pub(super) fn store_station(&mut self) {
        let work = &self.gui.dialogs.journal_work;
        let busy = work.running.is_some() || work.next.is_some();
        if busy || self.paths.config_auto_save_disabled {
            return;
        }
        let journal = self.journal_with_station();
        if journal != self.active_journal
            && self.gui.dialogs.journal_work.failed.as_ref() != Some(&journal)
        {
            self.start_journal_task(Task::Station(journal));
        }
    }

    /// Czy przełączenie dziennika musi poczekać na zapis danych opuszczanego; wtedy wykona się
    /// samo, gdy tylko będzie po nim.
    pub(super) fn switch_waits(&mut self, journal: &Journal) -> bool {
        let leaving = self.journal_with_station();
        let former = own_call(&self.active_journal.station_callsign);
        let new_call = former.is_some() && former != own_call(&leaving.station_callsign);
        let failed = self.gui.dialogs.journal_work.failed.as_ref() == Some(&leaving);
        if self.gui.dialogs.journal_work.running.is_none() && (!new_call || failed) {
            return false;
        }
        self.gui.dialogs.journal_work.switch_to = Some(journal.clone());
        self.store_station();
        let waits = self.gui.dialogs.journal_work.running.is_some();
        if !waits {
            self.gui.dialogs.journal_work.switch_to = None;
        }
        waits
    }

    fn start_journal_task(&mut self, task: Task) {
        let (sender, receiver) = sync_channel(1);
        let (db, wake) = (self.services.db.clone(), self.repaint_waker());
        // Zapis danych stacji idzie w tle bez zajmowania okna dzienników.
        self.gui.dialogs.journal_dialog.busy = !matches!(task, Task::Station(_));
        let worker = std::thread::Builder::new().name("journals".to_string());
        let spawned = worker.spawn(move || {
            let result = carry_out(&db, &task);
            if sender.send((task, result)).is_ok() {
                wake();
            }
        });
        match spawned {
            Ok(_) => self.gui.dialogs.journal_work.running = Some(receiver),
            Err(e) => {
                self.gui.dialogs.journal_dialog.busy = false;
                self.gui.dialogs.journal_dialog.removal = None;
                self.fail(Msg::new(key::JOURNAL_DATABASE_ERROR).arg("detail", e));
            }
        }
    }

    fn finish_journal_task(&mut self, task: Task, result: DbResult<Result<Done, JournalError>>) {
        let problem = match result {
            Ok(Ok(done)) => {
                self.journal_task_done(task, done);
                return;
            }
            Ok(Err(e)) => {
                if let JournalError::OpenCall(id) = &e {
                    self.ask_about_open_call(Some(id));
                }
                e.msg()
            }
            Err(e) => Msg::new(key::JOURNAL_DATABASE_ERROR).arg("detail", e),
        };
        log::warn!("journals: {task:?}: {}", problem.text(Language::En));
        if let Task::Station(journal) = task {
            self.gui.dialogs.journal_work.failed = Some(journal);
            self.fail(problem);
        } else if let Task::Settle { journal, .. } = task {
            self.open_call_not_settled(&journal.id, Some(problem));
        } else {
            let dialog = &mut self.gui.dialogs.journal_dialog;
            if !matches!(task, Task::Create(_) | Task::Save(_)) {
                dialog.removal = None;
            }
            dialog.status_message = Some(problem);
        }
    }

    fn journal_task_done(&mut self, task: Task, done: Done) {
        match (task, done) {
            (Task::Station(journal), Done::Saved { former }) => {
                self.gui.dialogs.journal_work.failed = None;
                self.keep_call_in_copies(&journal, former.as_deref());
                if journal.id == self.active_journal.id {
                    self.active_journal = journal;
                }
            }
            (Task::Save(journal), Done::Saved { former }) => {
                self.keep_call_in_copies(&journal, former.as_deref());
                if journal.id == self.active_journal.id {
                    self.take_station_from(&journal);
                    self.active_journal = journal;
                    self.save_station_config();
                }
                self.journal_form_saved(key::JOURNAL_SAVED);
            }
            (Task::Settle { journal, call, .. }, Done::Settled(true)) => {
                self.fill_call_in_copies(&journal.id, call.as_deref());
                self.open_call_settled(journal, call.as_deref());
            }
            (Task::Settle { journal, .. }, Done::Settled(false)) => {
                self.open_call_not_settled(&journal.id, None);
            }
            (Task::Create(_), Done::Saved { .. }) => self.journal_form_saved(key::JOURNAL_CREATED),
            (Task::Check { target, .. }, Done::Checked(found)) => {
                let question = &mut self.gui.dialogs.journal_dialog.removal;
                if let Some(question) = question
                    && question.journal.id == found.id
                    && question.target == target
                {
                    question.found = Some(found);
                }
            }
            (Task::Delete { target, .. }, Done::Moved(count)) => {
                self.gui.dialogs.journal_dialog.removal = None;
                self.gui.dialogs.journal_dialog.status_message = None;
                let db = self.services.db.clone();
                self.gui.dialogs.journal_dialog.reload_from(&db);
                self.recount_blank_calls();
                self.say(
                    Msg::new(key::JOURNAL_DELETED)
                        .arg("count", count)
                        .arg("target", target),
                );
            }
            (task, done) => log::error!("journals: {task:?} ended with {done:?}"),
        }
    }

    /// Kopie dużych usunięć są w pamięci, więc zapis w bazie ich nie obejmuje: QSO, które wróci
    /// po zmianie znaku, ma mieć znak, którym je zrobiono.
    fn keep_call_in_copies(&mut self, journal: &Journal, former: Option<&str>) {
        if former.is_none() || former == own_call(&journal.station_callsign).as_deref() {
            return;
        }
        self.fill_call_in_copies(&journal.id, former);
    }

    fn fill_call_in_copies(&mut self, journal_id: &str, call: Option<&str>) {
        for copy in &mut self.log_view.history.copies {
            if copy.journal_id == journal_id {
                for qso in &mut copy.records {
                    fill_own_call(qso, call);
                }
            }
        }
    }

    /// Dane aktywnego dziennika zmienione w oknie są od tej chwili danymi stacji.
    fn take_station_from(&mut self, journal: &Journal) {
        let station = &mut self.config.station;
        station.callsign.clone_from(&journal.station_callsign);
        station.operator.clone_from(&journal.operator);
        station.gridsquare.clone_from(&journal.my_gridsquare);
        station.pga_gmina = (!journal.my_pga.is_empty()).then(|| journal.my_pga.clone());
    }

    fn journal_form_saved(&mut self, message: Key) {
        let dialog = &mut self.gui.dialogs.journal_dialog;
        dialog.form = None;
        dialog.status_message = None;
        dialog.reload_from(&self.services.db);
        self.say(Msg::new(message));
    }

    /// Rysuje okno dzienników i zleca to, o co poprosił operator.
    pub(crate) fn render_journal_manager(&mut self, ctx: &egui::Context) {
        let lang = self.gui.appearance.language;
        let Some(request) = self.gui.dialogs.journal_dialog.render(ctx, lang) else {
            return;
        };
        self.run_journal_request(request);
    }

    pub(crate) fn run_journal_request(&mut self, request: JournalRequest) {
        let task = match request {
            JournalRequest::Activate(journal) => {
                self.switch_active_journal(journal);
                let db = self.services.db.clone();
                self.gui.dialogs.journal_dialog.reload_from(&db);
                return;
            }
            JournalRequest::Create(journal) => Task::Create(journal),
            JournalRequest::Save(journal) => Task::Save(journal),
            JournalRequest::Check { id, target } => Task::Check { id, target },
            JournalRequest::Delete { id, target } => Task::Delete { id, target },
        };
        self.queue_journal_task(task);
    }

    /// Trwa zapis danych stacji: polecenie okna czeka na niego.
    fn queue_journal_task(&mut self, task: Task) {
        if self.gui.dialogs.journal_work.running.is_some() {
            self.gui.dialogs.journal_work.next = Some(task);
            self.gui.dialogs.journal_dialog.busy = true;
        } else {
            self.start_journal_task(task);
        }
    }

    /// Zapisuje odpowiedź na pytanie o znak; `false`, gdy trzeba spróbować później.
    pub(super) fn settle_journal(
        &mut self,
        journal: Journal,
        call: Option<String>,
        upto: i64,
    ) -> bool {
        let work = &self.gui.dialogs.journal_work;
        if work.next.is_some() || work.switch_to.is_some() {
            return false;
        }
        self.queue_journal_task(Task::Settle {
            journal,
            call,
            upto,
        });
        true
    }
}
