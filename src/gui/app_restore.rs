// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Przywracanie kopii bazy w tle i praca na bazie tymczasowej (`v1.6.0`, `7B`).

use super::SpLogApp;
use super::app_backup::{backup_dir_for, file_name, resume_after_swap};
use crate::core::backup::{BackupError, RestoreOutcome, SessionMarker, SessionStart};
use crate::core::database::replace::{ReplaceError, Replaced, replace_log};
use crate::core::database::{DbError, DbMode, LogDatabase};
use crate::core::i18n::{Msg, key, tr};
use crate::core::ingest::QsoOrigin;
use crate::gui::state::runtime::LogStorage;
use crate::gui::theme::{SPACE_SM, ThemeExt};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// Przywracanie w toku: okno czeka na wynik i nie przyjmuje w tym czasie QSO.
pub struct RestoreTask {
    backup: PathBuf,
    result: Receiver<Replaced>,
}

/// Praca na bazie tymczasowej w pamięci.
#[derive(Debug, Default)]
pub struct TemporaryLog {
    /// Pytanie przed zamknięciem programu.
    asking: bool,
    /// Operator zdecydował: program można zamknąć.
    leave: bool,
    /// Stan dziennika ([`DeltaHub::published`]) w chwili zapisu wszystkich QSO do ADIF.
    saved_at: Option<u64>,
    saving: Option<Receiver<Result<(u64, usize), BackupError>>>,
    /// Ile QSO miał dziennik w danym stanie; liczy się w tle.
    counted: Option<(u64, usize)>,
    counting: Option<Receiver<(u64, usize)>>,
    error: Option<String>,
}

/// Decyzja w pytaniu przed zamknięciem.
enum LeaveChoice {
    Save,
    Leave,
    Stay,
}

impl SpLogApp {
    /// Przywraca bazę z kopii `backup`.
    pub fn restore_from_backup(&mut self, backup: &Path) {
        self.restore_from_backup_with(backup, |path| LogDatabase::open(path));
    }

    /// Przywracanie z funkcją ponownego otwarcia bazy `reopen` (B-04, B-05, H-06). Kolejność
    /// pracy na plikach opisuje [`replace_log`]; tu są odmowy i wątek, a wynik odbiera
    /// [`Self::poll_restore`].
    ///
    /// Nieudane ponowne otwarcie przechodzi w jawny, blokujący stan błędu zamiast cichej
    /// pracy na pustej bazie w RAM.
    pub(crate) fn restore_from_backup_with<E: std::fmt::Display>(
        &mut self,
        backup: &Path,
        reopen: impl FnOnce(&Path) -> Result<LogDatabase, E> + Send + 'static,
    ) {
        if self.runtime.backup.in_flight.load(Ordering::Acquire) {
            self.warn(Msg::new(key::BACKUP_RESTORE_BUSY));
            return;
        }
        if self.runtime.adif_import.is_running() {
            self.warn(Msg::new(key::BACKUP_RESTORE_IMPORT_RUNNING));
            return;
        }
        // Duże cofanie trzyma jedyną kopię usuniętych QSO: trafiłyby do przywróconej bazy.
        if self.log_view.history.moving.is_some() {
            self.warn(Msg::new(key::HISTORY_LARGE_RUNNING));
            return;
        }
        // Naprawa dziennika pisze porcjami: reszta trafiłaby do przywróconej bazy.
        if self.gui.dialogs.log_check.work.is_some() {
            self.warn(Msg::new(key::BACKUP_RESTORE_LOG_CHECK));
            return;
        }
        let nothing_temporary = self.unsaved_temporary_qsos() == Some(0);
        match self.runtime.backup.storage {
            LogStorage::File => {}
            LogStorage::MemoryOnly if nothing_temporary => {}
            LogStorage::MemoryOnly => {
                self.warn(Msg::new(key::TEMPORARY_RESTORE_BLOCKED));
                return;
            }
            _ => {
                self.warn(Msg::new(key::BACKUP_MEMORY_ONLY_BLOCKED));
                return;
            }
        }
        let db = self.services.db.clone();
        let db_path = self.paths.active_db_path.clone();
        let copy = backup.to_path_buf();
        let wake = self.repaint_waker();
        let (sender, result) = sync_channel(1);
        // Na koniec zapytań w toku czeka wątek przywracania, a nie okno.
        self.cancel_log_workers_for_swap();
        let spawned = std::thread::Builder::new()
            .name("log-restore".to_string())
            .spawn(move || {
                let end = replace_log(&db, &copy, &db_path, &backup_dir_for(&db_path), reopen);
                if sender.send(end).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => {
                self.runtime.backup.in_flight.store(true, Ordering::Release);
                self.runtime.backup.restore = Some(RestoreTask {
                    backup: backup.to_path_buf(),
                    result,
                });
            }
            Err(e) => {
                self.resume_log_workers();
                self.fail(Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e));
            }
        }
    }

    /// Czy trwa przywracanie. QSO z innych programów czekają wtedy w kolejkach na nową bazę.
    #[must_use]
    pub(crate) fn is_restoring(&self) -> bool {
        self.runtime.backup.restore.is_some()
    }

    /// Dziennik nie przyjmuje teraz zapisów, ale zaraz może znowu: trwa przywracanie albo operator
    /// decyduje po błędzie otwarcia. QSO z innych programów czekają.
    pub(crate) fn log_is_closed(&self) -> bool {
        self.is_restoring()
            || matches!(self.runtime.backup.storage, LogStorage::ReopenFailed { .. })
    }

    /// Czy program pyta o QSO, które są tylko w pamięci.
    pub(super) fn asks_about_temporary_log(&self) -> bool {
        self.runtime.backup.temporary.asking
    }

    /// Ktoś podmienił plik dziennika (np. starsza wersja programu przywróciła kopię). Ten program
    /// przestaje zapisywać i pyta operatora, zamiast pisać do pliku, którego już nie ma.
    fn notice_replaced_log(&mut self) {
        if self.runtime.backup.storage != LogStorage::File
            || !self.services.db.delta_hub().log_was_replaced()
        {
            return;
        }
        let Ok(placeholder) = LogDatabase::closed_placeholder() else {
            return;
        };
        // Zajęta baza: następna próba w kolejnej klatce.
        let Ok(((), guard)) = self.with_log_slot(|db| drop(std::mem::replace(db, placeholder)))
        else {
            return;
        };
        guard.halt();
        self.services.db.delta_hub().forget_replaced_log();
        let replaced = tr(key::DB_REOPEN_REPLACED, self.gui.appearance.language);
        self.enter_log_reopen_failure(replaced.to_string());
    }

    /// Zapisuje QSO z innych programów, których nie przyjął podmieniony plik.
    pub(super) fn save_refused_qsos(&mut self) {
        for (qso, origin) in std::mem::take(&mut self.runtime.backup.refused) {
            match origin {
                QsoOrigin::WsjtX => self.handle_wsjtx_qso(qso),
                QsoOrigin::Js8Call => self.handle_js8call_qso(qso),
                _ => self.handle_fldigi_qso(qso),
            }
        }
    }

    /// Raz na klatkę: odbiera wynik przywracania.
    pub(super) fn poll_restore(&mut self) {
        self.notice_replaced_log();
        let Some(task) = &self.runtime.backup.restore else {
            return;
        };
        match task.result.try_recv() {
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.finish_restore(None),
            Ok(end) => self.finish_restore(Some(end)),
        }
    }

    /// Zamykany program nie zostawia bazy w połowie zamiany.
    pub(super) fn wait_for_restore(&mut self) {
        if let Some(task) = &self.runtime.backup.restore {
            let end = task.result.recv().ok();
            self.finish_restore(end);
        }
    }

    /// `None`: wątek skończył bez wyniku.
    fn finish_restore(&mut self, end: Option<Replaced>) {
        let Some(task) = self.runtime.backup.restore.take() else {
            return;
        };
        self.runtime
            .backup
            .in_flight
            .store(false, Ordering::Release);
        let failed = |e: ReplaceError| Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e);
        let (before, committed, reopened, guard) = match end {
            Some(Replaced::Done {
                before,
                committed,
                reopened,
                guard,
            }) => (before, committed, reopened, guard),
            Some(Replaced::Kept { error, guard }) => {
                if let Some(guard) = guard {
                    resume_after_swap(guard);
                }
                self.resume_log_workers();
                return self.fail(failed(error));
            }
            None => {
                let error = ReplaceError::Stopped;
                if self.services.db.mode() == DbMode::Running {
                    self.resume_log_workers();
                    return self.fail(failed(error));
                }
                return self.enter_log_reopen_failure(error.to_string());
            }
        };
        let calls = &mut self.gui.dialogs.open_calls;
        calls.before_swap = calls.before_swap.take().or(before);
        let journals = match reopened {
            Ok(journals) => journals,
            Err(error) => {
                // Uchwyt wstrzymany do decyzji operatora (ponowna próba albo praca w RAM).
                guard.halt();
                self.runtime.backup.restored_queue = committed.is_ok();
                let detail = match &committed {
                    Ok(_) => error.to_string(),
                    Err(restore_error) => format!("{restore_error}; {error}"),
                };
                return self.enter_log_reopen_failure(detail);
            }
        };
        self.journals_after_swap(Some(journals));
        resume_after_swap(guard);
        self.leave_temporary_log();
        self.reload_replaced_log();
        let name = file_name(&task.backup);
        match committed {
            Ok(RestoreOutcome::Saved(copy)) => self.say(
                Msg::new(key::BACKUP_RESTORED)
                    .arg("name", name)
                    .arg("safety", file_name(&copy)),
            ),
            Ok(RestoreOutcome::Quarantined(dir)) => self.say(
                Msg::new(key::BACKUP_RESTORED_QUARANTINED)
                    .arg("name", name)
                    .arg("dir", dir.display()),
            ),
            Ok(RestoreOutcome::NoPrevious) => {
                self.say(Msg::new(key::BACKUP_RESTORED_NO_PREVIOUS).arg("name", name));
            }
            Err(e) => self.fail(failed(ReplaceError::Backup(e))),
        }
    }

    /// Okno pracy: przywracanie dużego dziennika trwa, a do starej bazy nie wolno już pisać.
    pub(super) fn render_restore_progress(&self, ctx: &egui::Context) {
        let Some(task) = &self.runtime.backup.restore else {
            return;
        };
        let lang = self.gui.appearance.language;
        egui::Modal::new(egui::Id::new("log_restore_progress")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.heading(tr(key::BACKUP_RESTORE_CONFIRM_TITLE, lang));
            ui.add_space(SPACE_SM);
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(
                    Msg::new(key::BACKUP_RESTORE_RUNNING)
                        .arg("name", file_name(&task.backup))
                        .text(lang),
                );
            });
        });
    }

    /// Program wystartował bez pliku bazy: dziennik w pamięci nie udaje tego z dysku. Bez
    /// znacznika sesji i kopii, bo dotyczyłyby pliku, na którym program nie pracuje.
    pub(super) fn note_temporary_log(&mut self) -> bool {
        let in_memory = self
            .services
            .db
            .read_blocking(|db| Ok(db.file_path().is_none()))
            .unwrap_or_default();
        if in_memory {
            log::warn!("the log is temporary: it works in memory only");
            self.runtime.backup.storage = LogStorage::MemoryOnly;
        }
        in_memory
    }

    /// Dziennik znowu jest plikiem, więc program pilnuje jego sesji.
    fn leave_temporary_log(&mut self) {
        if self.runtime.backup.storage != LogStorage::MemoryOnly {
            return;
        }
        self.runtime.backup.storage = LogStorage::File;
        self.runtime.backup.temporary = TemporaryLog::default();
        match SessionMarker::acquire(&self.paths.active_db_path) {
            Ok(SessionStart::Acquired { marker, .. }) => {
                self.runtime.backup.session_marker = Some(marker);
            }
            Ok(SessionStart::HeldByAnotherInstance) => {
                log::warn!("another SPLogbook instance holds the session of the restored log");
            }
            Err(e) => log::warn!("session marker of the restored log: {e}"),
        }
    }

    /// Ile QSO bazy tymczasowej przepadnie; 0, gdy nic w niej nie ma albo wszystkie są już w
    /// pliku ADIF. `None`: jeszcze nie policzone. Odpowiada z pamięci, bez pytania bazy.
    fn unsaved_temporary_qsos(&mut self) -> Option<usize> {
        let now = self.services.db.delta_hub().published();
        let temporary = &mut self.runtime.backup.temporary;
        if let Some(counting) = &temporary.counting {
            match counting.try_recv() {
                Ok(counted) => {
                    temporary.counted = Some(counted);
                    temporary.counting = None;
                }
                Err(TryRecvError::Disconnected) => temporary.counting = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if now == 0 || temporary.saved_at == Some(now) {
            return Some(0);
        }
        let known = temporary.counted.filter(|(state, _)| *state == now);
        if known.is_none() && temporary.counting.is_none() {
            self.count_temporary_qsos(now);
        }
        known.map(|(_, count)| count)
    }

    fn count_temporary_qsos(&mut self, state: u64) {
        let (sender, counting) = sync_channel(1);
        let (db, wake) = (self.services.db.clone(), self.repaint_waker());
        let spawned = std::thread::Builder::new()
            .name("temporary-count".to_string())
            .spawn(move || match db.read_blocking(LogDatabase::count_all) {
                Ok(count) => {
                    if sender.send((state, count)).is_ok() {
                        wake();
                    }
                }
                Err(e) => log::error!("temporary log: {e}"),
            });
        match spawned {
            Ok(_) => self.runtime.backup.temporary.counting = Some(counting),
            Err(e) => log::error!("temporary log: {e}"),
        }
    }

    /// Przed zamknięciem programu z QSO, które są tylko w pamięci: pytanie z zapisem do ADIF.
    pub(super) fn ask_about_temporary_log(&mut self, ctx: &egui::Context) {
        self.poll_temporary_save(ctx);
        if self.runtime.backup.storage != LogStorage::MemoryOnly {
            return;
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.runtime.backup.temporary.leave
            && self.unsaved_temporary_qsos() != Some(0)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.runtime.backup.temporary.asking = true;
        }
        if !self.runtime.backup.temporary.asking {
            return;
        }
        let lang = self.gui.appearance.language;
        let count = self
            .unsaved_temporary_qsos()
            .map_or_else(|| "…".to_string(), |count| count.to_string());
        let temporary = &self.runtime.backup.temporary;
        let idle = temporary.saving.is_none();
        let mut choice = None;
        egui::Modal::new(egui::Id::new("temporary_log_question")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading(tr(key::TEMPORARY_CLOSE_TITLE, lang));
            ui.add_space(SPACE_SM);
            ui.label(
                Msg::new(key::TEMPORARY_CLOSE_BODY)
                    .arg("count", count)
                    .text(lang),
            );
            if let Some(error) = &temporary.error {
                let danger = ui.palette().danger;
                ui.colored_label(danger, error);
            }
            ui.add_space(SPACE_SM);
            ui.horizontal_wrapped(|ui| {
                for (label, answer) in [
                    (key::TEMPORARY_SAVE_ADIF, LeaveChoice::Save),
                    (key::TEMPORARY_CLOSE_ANYWAY, LeaveChoice::Leave),
                    (key::BTN_CANCEL, LeaveChoice::Stay),
                ] {
                    if ui
                        .add_enabled(idle, egui::Button::new(tr(label, lang)))
                        .clicked()
                    {
                        choice = Some(answer);
                    }
                }
            });
        });
        match choice {
            Some(LeaveChoice::Save) => {
                let picked = rfd::FileDialog::new()
                    .add_filter(tr(key::FILE_FILTER_ADIF, lang), &["adi", "adif"])
                    .set_file_name("SPLogbook_export.adi")
                    .set_title(tr(key::FILE_SAVE_ADIF_EXPORT, lang))
                    .save_file();
                if let Some(path) = picked {
                    self.save_temporary_log(path);
                }
            }
            Some(LeaveChoice::Leave) => self.close_without_temporary_log(ctx),
            Some(LeaveChoice::Stay) => {
                self.runtime.backup.temporary.asking = false;
                self.runtime.backup.temporary.error = None;
            }
            None => {}
        }
    }

    fn close_without_temporary_log(&mut self, ctx: &egui::Context) {
        self.runtime.backup.temporary.asking = false;
        self.runtime.backup.temporary.leave = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Zapisuje w tle wszystkie QSO bazy tymczasowej, ze wszystkich dzienników, do jednego ADIF.
    pub(crate) fn save_temporary_log(&mut self, path: PathBuf) {
        if self.runtime.backup.temporary.saving.is_some() {
            return;
        }
        let db = self.services.db.clone();
        let wake = self.repaint_waker();
        let (sender, receiver) = sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name("temporary-log".to_string())
            .spawn(move || {
                let failed = |e: &dyn std::fmt::Display| BackupError::WriteAdif(e.to_string());
                // Stan przed kopią: zmiana, której w niej nie ma, zawsze jest późniejsza.
                let state = db.delta_hub().published();
                let end = db
                    .read_blocking(LogDatabase::copy_in_memory)
                    .map_err(|e: DbError| failed(&e))
                    .and_then(|copy| {
                        super::app_files::write_file_atomic_with(&path, |w| {
                            copy.export_whole_log_adif(w)
                        })
                        .map_err(|e| failed(&e))
                    })
                    .map(|count| (state, count));
                if sender.send(end).is_ok() {
                    wake();
                }
            });
        let temporary = &mut self.runtime.backup.temporary;
        temporary.error = None;
        match spawned {
            Ok(_) => temporary.saving = Some(receiver),
            Err(e) => temporary.error = Some(e.to_string()),
        }
    }

    fn poll_temporary_save(&mut self, ctx: &egui::Context) {
        let temporary = &mut self.runtime.backup.temporary;
        let Some(saving) = &temporary.saving else {
            return;
        };
        let end = match saving.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(BackupError::WriteAdif("the worker stopped".to_string()))
            }
            Ok(end) => end,
        };
        temporary.saving = None;
        match end {
            Ok((state, count)) => {
                temporary.saved_at = Some(state);
                let asking = temporary.asking;
                let close = asking && self.unsaved_temporary_qsos() == Some(0);
                self.say(Msg::new(key::TEMPORARY_SAVED).arg("count", count));
                if close {
                    self.close_without_temporary_log(ctx);
                }
            }
            Err(e) => {
                let text = Msg::new(key::BACKUP_ADIF_FAILED)
                    .arg("err", e)
                    .text(self.gui.appearance.language);
                temporary.error = Some(text);
            }
        }
    }
}
