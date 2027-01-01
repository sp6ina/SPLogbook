// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Praca okna „Kontrola dziennika” w tle: odczyt, kopia bazy, naprawa porcjami i cofnięcie.
//! Każda porcja to osobne zadanie pisarza, więc nowe QSO zapisuje się w tym czasie normalnie.

use super::app_backup::backup_dir_for;
use super::*;
use crate::core::backup::BackupManager;
use crate::core::csv_export::{CsvDelimiter, escape_field};
use crate::core::database::log_repair::{Fix, Progress, REPAIR_CHUNK, RepairRun};
use crate::core::database::{DbHandle, DbResult, Journal, LogDatabase};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::log_check::{Fault, LogCheck, OwnValues};
use crate::gui::log_check_window::{CheckRequest, LogCheckDialog, Report, Work, fault_keys};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// Wynik pracy w tle.
enum Answer {
    /// `None`: operator przerwał.
    Checked(Box<DbResult<(Option<LogCheck>, Vec<RepairRun>)>>),
    Written {
        report: Report,
        runs: Vec<RepairRun>,
    },
}

/// Oczekiwany wynik i czy po nim zapytać o cofnięcie naprawy.
#[derive(Default)]
pub struct LogCheckWork(Option<Receiver<Answer>>, bool);

impl std::fmt::Debug for LogCheckWork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LogCheckWork(running: {})", self.0.is_some())
    }
}

#[cfg(test)]
impl LogCheckWork {
    pub(crate) fn is_idle(&self) -> bool {
        self.0.is_none()
    }
}

/// Naprawia porcjami do końca albo do przerwania.
fn repair(
    db: &DbHandle,
    journal: &str,
    fixes: &[Fix],
    own: &OwnValues,
    progress: &Progress,
) -> Report {
    let mut report = Report::default();
    let mut run = None;
    let mut tried = 0;
    for chunk in fixes.chunks(REPAIR_CHUNK) {
        if progress.stopped() {
            break;
        }
        let (journal, chunk, own) = (journal.to_string(), chunk.to_vec(), own.clone());
        let size = chunk.len();
        let done = db.write_blocking(move |db| db.repair_qsos(&journal, run, &chunk, &own));
        match done {
            Ok(done) => {
                run = run.or(done.run);
                report.changed += done.changed;
                report.skipped.extend(done.skipped);
            }
            Err(e) => {
                report.error = Some(failed(e));
                break;
            }
        }
        tried += size;
        progress.done.store(tried, Ordering::Relaxed);
    }
    report.left = fixes.len() - tried;
    report
}

/// Cofa naprawę od ostatniej porcji; przerwane cofanie można dokończyć.
fn undo(db: &DbHandle, journal: &str, run: &RepairRun, progress: &Progress) -> Report {
    let mut report = Report {
        undo: true,
        ..Report::default()
    };
    let size = |action: &crate::core::database::history::ActionSpan| {
        usize::try_from(action.last_seq - action.first_seq + 1).unwrap_or_default()
    };
    let mut tried = 0;
    for (n, action) in run.actions.iter().enumerate().rev() {
        if progress.stopped() {
            break;
        }
        let (journal, action, run) = (journal.to_string(), *action, run.run);
        match db.write_blocking(move |db| db.undo_repair(&journal, run, action, n == 0)) {
            Ok(done) => {
                report.changed += done.changed;
                report.skipped.extend(done.skipped);
            }
            Err(e) => {
                report.error = Some(failed(e));
                break;
            }
        }
        tried += size(&action);
        progress.done.store(tried, Ordering::Relaxed);
    }
    report.left = run.actions.iter().map(size).sum::<usize>() - tried;
    report
}

fn failed(e: impl std::fmt::Display) -> Msg {
    Msg::new(key::LOG_CHECK_ERROR).arg("err", e)
}

fn runs_of(db: &DbHandle, journal: &str) -> Vec<RepairRun> {
    let journal = journal.to_string();
    db.read_blocking(move |db| db.repair_runs(&journal))
        .inspect_err(|e| log::warn!("log check: {e}"))
        .unwrap_or_default()
}

/// Lista kontroli jako CSV; `picked` mówi, czy QSO jest zaznaczone do naprawy.
pub(crate) fn check_csv(
    check: &LogCheck,
    lang: Language,
    set_band: bool,
    picked: &dyn Fn(Fault, usize) -> bool,
) -> String {
    let mut out = String::from('\u{feff}');
    let mut line = |cells: &[&str]| {
        let cells: Vec<String> = cells
            .iter()
            .map(|cell| escape_field(cell, CsvDelimiter::Semicolon.as_byte()))
            .collect();
        out.push_str(&cells.join(";"));
        out.push_str("\r\n");
    };
    let head = [
        key::LOG_CHECK_COL_FAULT,
        key::QSO_CALLSIGN,
        key::QSO_DATE,
        key::QSO_TIME,
        key::QSO_BAND,
        key::QSO_MODE,
        key::LOG_CHECK_COL_NOW,
        key::LOG_CHECK_COL_THEN,
        key::LOG_CHECK_COL_PICKED,
    ];
    line(&head.map(|name| tr(name, lang)));
    for fault in Fault::ALL {
        for (n, found) in check.group(fault).iter().enumerate() {
            let row = &check.rows[found.row as usize];
            let change = check.change(fault, found, set_band);
            let ticked = change.is_some() && picked(fault, n);
            let freq = || row.freq.map(|mhz| format!("{mhz} MHz")).unwrap_or_default();
            let (now, then) = change.unwrap_or_else(|| (freq(), String::new()));
            line(&[
                tr(fault_keys(fault).0, lang),
                &row.call,
                &row.date,
                &row.time,
                &row.band,
                &row.mode,
                &now,
                &then,
                if ticked { "X" } else { "" },
            ]);
        }
    }
    out
}

impl SpLogApp {
    /// Otwiera okno i sprawdza aktywny dziennik.
    pub(crate) fn open_log_check(&mut self) {
        self.open_check_window();
        if self.gui.dialogs.log_check.check.is_none() && self.gui.dialogs.log_check.work.is_none() {
            self.start_check();
        }
    }

    /// `Ctrl+Z` po naprawie: ostatnim działaniem jest cała naprawa, więc pyta okno kontroli.
    pub(super) fn ask_to_undo_repair(&mut self) {
        self.open_check_window();
        let journal = self.active_journal.id.clone();
        if self.gui.dialogs.log_check.work.is_some() {
            // Ponowna kontrola po naprawie jeszcze trwa: pytanie pojawi się, gdy się skończy.
            self.gui.dialogs.log_check_work.1 = true;
            return;
        }
        let runs = runs_of(&self.services.db, &journal);
        let dialog = &mut self.gui.dialogs.log_check;
        if dialog.journal != journal {
            dialog.forget_check();
            dialog.journal = journal;
        }
        dialog.runs = runs;
        if dialog.runs.first().is_some_and(|run| run.whole) {
            dialog.ask(crate::gui::log_check_window::Question::Undo);
        }
    }

    /// Pokazuje w oknie kontroli QSO, o których znak program pyta.
    pub(super) fn look_at_open_call(&mut self, journal: &str) {
        self.open_check_window();
        let dialog = &mut self.gui.dialogs.log_check;
        if dialog.work.is_none() {
            if dialog.journal != journal {
                // Naprawy poprzedniego dziennika nie da się cofnąć w tym.
                dialog.runs.clear();
            }
            dialog.journal = journal.to_string();
            dialog.report = None;
            dialog.wanted = Some(Fault::NoOwnCall);
            self.start_check();
        }
    }

    /// Po odpowiedzi o znak podgląd otwartego okna jest nieaktualny.
    pub(super) fn recheck_log(&mut self, journal: &str) {
        let dialog = &self.gui.dialogs.log_check;
        if dialog.is_open && dialog.journal == journal && dialog.check.is_some() {
            self.start_check();
        }
    }

    fn open_check_window(&mut self) {
        let journals = self
            .services
            .db
            .read_blocking(LogDatabase::get_all_journals);
        let active = self.active_journal.id.clone();
        let dialog = &mut self.gui.dialogs.log_check;
        dialog.is_open = true;
        dialog.notice = None;
        match journals {
            Ok(journals) => {
                dialog.journals = journals.into_iter().map(|j| (j.id, j.name)).collect();
            }
            Err(e) => dialog.notice = Some(failed(e)),
        }
        let known = |id: &str| dialog.journals.iter().any(|(known, _)| known == id);
        if !known(&dialog.journal) {
            dialog.forget_check();
            dialog.journal = active;
        }
    }

    pub(crate) fn render_log_check(&mut self, ctx: &egui::Context) {
        let lang = self.gui.appearance.language;
        let undecided = self.undecided_calls(&self.gui.dialogs.log_check.journal);
        self.gui.dialogs.log_check.undecided = undecided;
        let active = &self.active_journal.id;
        if let Some(request) = self.gui.dialogs.log_check.render(ctx, lang, active) {
            self.run_check_request(request);
        }
    }

    pub(crate) fn run_check_request(&mut self, request: CheckRequest) {
        match request {
            CheckRequest::Check(journal) => {
                self.gui.dialogs.log_check.journal = journal;
                self.gui.dialogs.log_check.report = None;
                self.start_check();
            }
            CheckRequest::Stop => {
                if let Some(work) = &self.gui.dialogs.log_check.work {
                    work.progress.stop.store(true, Ordering::Relaxed);
                }
            }
            CheckRequest::Repair => self.start_repair(),
            CheckRequest::Undo => self.start_repair_undo(),
            CheckRequest::Decide => {
                let journal = self.gui.dialogs.log_check.journal.clone();
                self.ask_about_open_call(Some(&journal));
            }
            CheckRequest::SaveCsv => self.save_check_list(),
            CheckRequest::Edit(id) => self.open_qso_editor(id),
            CheckRequest::Show { id, call } => {
                self.log_view.search_query = call;
                self.log_view.drill_filter = None;
                self.log_view.selected_qso_ids = [id].into();
                self.log_view.bump_revision();
                self.open_tile(crate::gui::state::Tile::Log);
            }
        }
    }

    /// Uruchamia pracę w wątku; `job` dostaje postęp i oddaje wynik.
    fn start_check_work(
        &mut self,
        label: crate::core::i18n::Key,
        job: impl FnOnce(&Arc<Progress>) -> Answer + Send + 'static,
    ) {
        if self.gui.dialogs.log_check_work.0.is_some() {
            return;
        }
        let progress = Arc::new(Progress::default());
        let (sender, receiver) = sync_channel(1);
        let (shared, wake) = (Arc::clone(&progress), self.repaint_waker());
        let spawned = std::thread::Builder::new()
            .name("log-check".to_string())
            .spawn(move || {
                if sender.send(job(&shared)).is_ok() {
                    wake();
                }
            });
        let dialog = &mut self.gui.dialogs.log_check;
        dialog.notice = None;
        match spawned {
            Ok(_) => {
                dialog.work = Some(Work { label, progress });
                self.gui.dialogs.log_check_work.0 = Some(receiver);
            }
            Err(e) => dialog.notice = Some(failed(e)),
        }
    }

    fn start_check(&mut self) {
        let id = self.gui.dialogs.log_check.journal.clone();
        // Dane aktywnego dziennika to bieżące dane stacji, także jeszcze niezapisane.
        let current: Option<Journal> =
            (id == self.active_journal.id).then(|| self.current_station_journal());
        let db = self.services.db.clone();
        let countries = Arc::clone(&self.services.prefix_matcher);
        self.gui.dialogs.log_check.forget_check();
        self.start_check_work(key::LOG_CHECK_WORK_CHECK, move |progress| {
            let progress = Arc::clone(progress);
            Answer::Checked(Box::new(db.read_blocking(move |db| {
                let journal = match current {
                    Some(journal) => Some(journal),
                    None => db.get_journal(&id)?,
                };
                let check = match journal {
                    Some(journal) => db.check_journal(&journal, &countries, &progress)?,
                    None => None,
                };
                Ok((check, db.repair_runs(&id)?))
            })))
        });
    }

    fn start_repair(&mut self) {
        let dialog = &self.gui.dialogs.log_check;
        let Some(check) = dialog.check.clone() else {
            return;
        };
        let fixes = dialog.fixes();
        // Podgląd obiecał inne dane stacji, niż są teraz: najpierw nowy podgląd.
        let current = if check.journal_id == self.active_journal.id {
            Ok(Some(self.current_station_journal()))
        } else {
            let id = check.journal_id.clone();
            self.services
                .db
                .read_blocking(move |db| db.get_journal(&id))
        };
        match current {
            Ok(Some(journal)) if OwnValues::of(&journal) == check.own => {}
            Ok(_) => {
                self.start_check();
                self.gui.dialogs.log_check.notice = Some(Msg::new(key::LOG_CHECK_OWN_CHANGED));
                return;
            }
            Err(e) => {
                self.gui.dialogs.log_check.notice = Some(failed(e));
                return;
            }
        }
        let db = self.services.db.clone();
        let in_file = self.runtime.backup.storage.is_file();
        let path = self.paths.active_db_path.clone();
        let keep = self.config.backup.keep_count();
        self.gui.dialogs.log_check.report = None;
        self.start_check_work(key::LOG_CHECK_WORK_REPAIR, move |progress| {
            progress.total.store(fixes.len(), Ordering::Relaxed);
            let copy = if in_file {
                save_copy(&path, keep)
            } else {
                Err("the log is not working on its database file".to_string())
            };
            let backup = match copy {
                Ok(name) => Some(name),
                Err(e) => {
                    return Answer::Written {
                        report: Report {
                            left: fixes.len(),
                            error: Some(Msg::new(key::LOG_CHECK_BACKUP_FAILED).arg("err", e)),
                            ..Report::default()
                        },
                        runs: runs_of(&db, &check.journal_id),
                    };
                }
            };
            let report = repair(&db, &check.journal_id, &fixes, &check.own, progress);
            Answer::Written {
                report: Report { backup, ..report },
                runs: runs_of(&db, &check.journal_id),
            }
        });
    }

    fn start_repair_undo(&mut self) {
        let dialog = &self.gui.dialogs.log_check;
        let Some(run) = dialog.runs.first().filter(|run| run.whole).cloned() else {
            return;
        };
        let (db, journal) = (self.services.db.clone(), dialog.journal.clone());
        self.gui.dialogs.log_check.report = None;
        self.start_check_work(key::LOG_CHECK_WORK_UNDO, move |progress| {
            progress.total.store(run.count, Ordering::Relaxed);
            Answer::Written {
                report: undo(&db, &journal, &run, progress),
                runs: runs_of(&db, &journal),
            }
        });
    }

    /// Raz na klatkę: odbiera wynik. Po zapisie sprawdza dziennik jeszcze raz, bo podgląd jest już
    /// nieaktualny.
    pub(crate) fn poll_log_check(&mut self) {
        let Some(running) = &self.gui.dialogs.log_check_work.0 else {
            return;
        };
        let answer = match running.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
            Ok(answer) => Some(answer),
        };
        self.gui.dialogs.log_check_work.0 = None;
        let dialog = &mut self.gui.dialogs.log_check;
        dialog.work = None;
        match answer {
            None => {
                let stopped = "the worker stopped";
                dialog.notice = Some(failed(stopped));
            }
            Some(Answer::Checked(checked)) => match *checked {
                Err(e) => dialog.notice = Some(failed(e)),
                Ok((check, runs)) => {
                    dialog.runs = runs;
                    match check {
                        Some(check) => dialog.set_check(check),
                        None => dialog.notice = Some(Msg::new(key::LOG_CHECK_STOPPED)),
                    }
                }
            },
            Some(Answer::Written { report, runs }) => {
                dialog.report = Some(report);
                dialog.runs = runs;
                // Stos cofania liczy się od nowa razem z naprawą.
                self.log_view.history.loaded = None;
                self.log_view.history.pending = None;
                self.recount_blank_calls();
                self.start_check();
            }
        }
        if self.gui.dialogs.log_check.work.is_none()
            && std::mem::take(&mut self.gui.dialogs.log_check_work.1)
        {
            self.ask_to_undo_repair();
        }
    }

    fn save_check_list(&mut self) {
        let lang = self.gui.appearance.language;
        let Some(path) = rfd::FileDialog::new()
            .add_filter(tr(key::FILE_FILTER_CSV, lang), &["csv"])
            .set_file_name("SPLogbook_log_check.csv")
            .set_title(tr(key::FILE_SAVE_CSV_EXPORT, lang))
            .save_file()
        else {
            return;
        };
        let dialog: &LogCheckDialog = &self.gui.dialogs.log_check;
        let Some(check) = &dialog.check else {
            return;
        };
        let text = check_csv(check, lang, dialog.set_band, &|fault, n| {
            dialog.pick(fault).has(n)
        });
        let shown = path.display().to_string();
        let saved = crate::gui::app::app_files::write_file_atomic_if(
            &path,
            |w| Ok(std::io::Write::write_all(w, text.as_bytes())?),
            |()| true,
        );
        self.gui.dialogs.log_check.notice = Some(match saved {
            Ok(_) => Msg::new(key::LOG_CHECK_CSV_SAVED).arg("path", shown),
            Err(e) => Msg::new(key::FILE_WRITE_ERROR)
                .arg("path", shown)
                .arg("err", e),
        });
    }
}

fn save_copy(path: &Path, keep: usize) -> Result<String, String> {
    let copy = BackupManager::backup_database_keeping(path, &backup_dir_for(path), keep);
    copy.map(|copy| {
        let name = copy.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    })
    .map_err(|e| e.to_string())
}
