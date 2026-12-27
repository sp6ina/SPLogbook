// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kopie zapasowe w trakcie pracy programu (STAGE-V140-S5): okresowe, ręczne, przy
//! zamknięciu oraz kontrola bazy po nieoczekiwanym zakończeniu poprzedniej sesji.
//! Przywracanie kopii i jawny stan błędu bazy po nieudanym ponownym otwarciu
//! (STAGE-V140-S17C: B-04, B-05, H-06).

use super::SpLogApp;
use crate::core::backup::{
    BackupError, BackupManager, DbFingerprint, RestoreOutcome, SessionMarker, SessionStart,
};
use crate::core::database::handle::DB_SWAP_DRAIN_TIMEOUT;
use crate::core::database::{DbError, DbHandle, LogDatabase, SwapGuard};
use crate::core::i18n::{Msg, key, tr};
use crate::gui::startup_window::HeldSession;
use crate::gui::state::ToastSeverity;
use crate::gui::state::runtime::LogStorage;
use crate::gui::theme::{SPACE_SM, ThemeExt};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// Katalog kopii zapasowych: `backups/` obok pliku bazy.
pub fn backup_dir_for(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Kopia ADIF dziennika `journal_id`. Błąd odczytu bazy jest zwracany, a nie zamieniany na
/// pustą kopię.
fn write_adif_backup(
    log_db: &Mutex<LogDatabase>,
    journal_id: &str,
    callsign: &str,
    backup_dir: &Path,
    keep: usize,
) -> Result<PathBuf, BackupError> {
    let _ = callsign;
    // `v1.5.0` #5: ADI strumieniowo (bez `Vec<QsoRecord>`), bajty jak w `export_adif`.
    let mut adif = Vec::new();
    log_db
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .export_journal_adif(journal_id, &mut adif)
        .map_err(|e| BackupError::WriteAdif(e.to_string()))?;
    let adif = String::from_utf8_lossy(&adif);
    BackupManager::backup_adif_keeping(&adif, backup_dir, keep)
}

/// Wznawia uchwyt bazy po udanej podmianie pliku.
pub(super) fn resume_after_swap(guard: SwapGuard) {
    if let Err(e) = guard.resume() {
        log::error!("the log database handle could not resume after the file swap: {e}");
    }
}

fn resume_handle(db: &DbHandle) {
    if let Err(e) = db.resume() {
        log::error!("the log database handle could not resume: {e}");
    }
}

/// Decyzja operatora w oknie błędu bazy.
enum ReopenChoice {
    Retry,
    Exit,
    MemoryOnly,
}

impl SpLogApp {
    /// Zakłada znacznik sesji pod blokadą plikową systemu. Jeśli poprzednia sesja go nie
    /// usunęła, w tle sprawdza spójność bazy i zapisuje jej kopię, a wynik pokazuje
    /// operatorowi. Gdy blokadę trzyma druga działająca instancja programu, operator dostaje
    /// ostrzeżenie zamiast fałszywego alarmu awarii (F-09).
    pub fn start_session_guard(&mut self) {
        self.start_session_guard_with(BackupManager::backup_after_unclean_shutdown);
    }

    /// Jak [`Self::start_session_guard`], gdy sesję dziennika przejęło już okno migracji.
    pub fn start_held_session(&mut self, held: Option<HeldSession>) {
        match held {
            None => self.start_session_guard(),
            Some(held) => self.session_started(
                held.marker,
                held.previous_left_open,
                BackupManager::backup_after_unclean_shutdown,
            ),
        }
    }

    /// Jak [`Self::start_session_guard`], z kontrolą bazy podaną z zewnątrz. Kontrola liczy
    /// się jako kopia w toku (`in_flight`), więc przywracanie i kolejne kopie na nią czekają
    /// (H-06).
    pub(crate) fn start_session_guard_with<F>(&mut self, check: F)
    where
        F: FnOnce(&Path, &Path) -> Result<PathBuf, BackupError> + Send + 'static,
    {
        let db_path = self.paths.active_db_path.clone();
        match SessionMarker::acquire(&db_path) {
            Ok(SessionStart::Acquired {
                marker,
                previous_left_open,
            }) => self.session_started(marker, previous_left_open, check),
            // F-09: druga instancja na tym samym dzienniku to nie awaria — bez kontroli „po
            // awarii” i bez ruszania znacznika działającej instancji.
            Ok(SessionStart::HeldByAnotherInstance) => {
                log::warn!(
                    "another SPLogbook instance holds the session of {}",
                    db_path.display()
                );
                self.runtime.notice_sender().send(
                    ToastSeverity::Warning,
                    Msg::new(key::BACKUP_SESSION_OTHER_INSTANCE).arg("path", db_path.display()),
                );
            }
            Err(e) => log::warn!("session marker for {}: {e}", db_path.display()),
        }
    }

    /// Znacznik sesji należy do programu; po awarii poprzedniej sesji baza jest sprawdzana w tle.
    fn session_started<F>(&mut self, marker: SessionMarker, left_open: bool, check: F)
    where
        F: FnOnce(&Path, &Path) -> Result<PathBuf, BackupError> + Send + 'static,
    {
        let db_path = self.paths.active_db_path.clone();
        self.runtime.backup.session_marker = Some(marker);
        if let Some(dir) = db_path.parent() {
            self.watch_interrupted_imports(dir);
        }
        if !left_open || !db_path.exists() {
            return;
        }
        let in_flight = self.runtime.backup.in_flight.clone();
        in_flight.store(true, Ordering::Release);
        let notices = self.runtime.notice_sender();
        std::thread::spawn(move || {
            let notice = match check(&db_path, &backup_dir_for(&db_path)) {
                Ok(copy) => (
                    ToastSeverity::Warning,
                    Msg::new(key::BACKUP_UNCLEAN_SHUTDOWN_OK).arg("name", file_name(&copy)),
                ),
                Err(e) => (
                    ToastSeverity::Error,
                    Msg::new(key::BACKUP_UNCLEAN_SHUTDOWN_FAILED).arg("err", e),
                ),
            };
            in_flight.store(false, Ordering::Release);
            notices.send(notice.0, notice.1);
        });
    }

    /// Uruchamia kopię okresową, gdy minął ustawiony odstęp, poprzednia kopia się
    /// zakończyła, a baza zmieniła się od ostatniej kopii. Kopia działa w osobnym wątku
    /// na własnym połączeniu SQLite i nie blokuje GUI ani zapisu QSO.
    pub fn run_backup_schedule(&mut self, now: Instant) {
        let Some(interval) = self.config.backup.interval() else {
            return;
        };
        if !self.runtime.backup.storage.is_file() {
            return;
        }
        let state = &mut self.runtime.backup;
        if now.saturating_duration_since(state.last_periodic) < interval
            || state.in_flight.load(Ordering::Acquire)
        {
            return;
        }
        state.last_periodic = now;

        let db_path = self.paths.active_db_path.clone();
        let Some(fingerprint) = DbFingerprint::of(&db_path) else {
            return;
        };
        if state.last_fingerprint.as_ref() == Some(&fingerprint) {
            return;
        }
        state.in_flight.store(true, Ordering::Release);

        let in_flight = state.in_flight.clone();
        let done = state.done_tx.clone();
        let keep = self.config.backup.keep_count();
        let notices = self.runtime.notice_sender();
        std::thread::spawn(move || {
            match BackupManager::backup_database_keeping(&db_path, &backup_dir_for(&db_path), keep)
            {
                Ok(copy) => {
                    log::info!("periodic backup: {}", copy.display());
                    let _ = done.send(fingerprint);
                }
                Err(e) => notices.send(
                    ToastSeverity::Error,
                    Msg::new(key::BACKUP_PERIODIC_FAILED).arg("err", e),
                ),
            }
            in_flight.store(false, Ordering::Release);
        });
    }

    /// Odbiera odciski baz, z których powstała udana kopia okresowa.
    pub fn poll_backup_results(&mut self) {
        while let Ok(fingerprint) = self.runtime.backup.done_rx.try_recv() {
            self.runtime.backup.last_fingerprint = Some(fingerprint);
        }
    }

    /// Kopia ręczna (menu): baza i — zgodnie z ustawieniami — ADIF. Działa w osobnym wątku,
    /// więc nie blokuje interfejsu (H-06); wynik i każdy błąd trafiają do operatora jako
    /// powiadomienie.
    pub fn run_manual_backup(&mut self) {
        if !self.runtime.backup.storage.is_file() {
            self.warn(Msg::new(key::BACKUP_MEMORY_ONLY_BLOCKED));
            return;
        }
        let in_flight = self.runtime.backup.in_flight.clone();
        if in_flight.swap(true, Ordering::AcqRel) {
            self.warn(Msg::new(key::BACKUP_MANUAL_BUSY));
            return;
        }
        let db_path = self.paths.active_db_path.clone();
        let backup_dir = backup_dir_for(&db_path);
        let keep = self.config.backup.keep_count();
        let adif = self.config.backup.with_adif.then(|| {
            (
                self.services.log_db.clone(),
                self.active_journal.id.clone(),
                self.config.station.callsign.clone(),
            )
        });
        let notices = self.runtime.notice_sender();
        std::thread::spawn(move || {
            match BackupManager::backup_database_keeping(&db_path, &backup_dir, keep) {
                Ok(copy) => notices.send(
                    ToastSeverity::Info,
                    Msg::new(key::BACKUP_CREATED_TOAST).arg("name", file_name(&copy)),
                ),
                Err(e) => notices.send(ToastSeverity::Error, e.msg()),
            }
            if let Some((log_db, journal_id, callsign)) = adif
                && let Err(e) =
                    write_adif_backup(&log_db, &journal_id, &callsign, &backup_dir, keep)
            {
                notices.send(
                    ToastSeverity::Error,
                    Msg::new(key::BACKUP_ADIF_FAILED).arg("err", e),
                );
            }
            in_flight.store(false, Ordering::Release);
        });
    }

    /// Kopia przy zamknięciu programu i zdjęcie znacznika sesji. GUI już nie istnieje,
    /// więc błędy trafiają do logu. Gdy dziennik nie pracuje na pliku bazy, nic nie jest
    /// kopiowane: kopia ADIF pustej bazy w RAM wyparłaby prawdziwe kopie (B-05).
    pub fn backup_on_exit(&mut self) {
        if self.config.backup.on_exit && !self.runtime.backup.storage.is_file() {
            log::warn!("backup on exit skipped: the log is not working on its database file");
        } else if self.config.backup.on_exit {
            let backup_dir = backup_dir_for(&self.paths.active_db_path);
            let keep = self.config.backup.keep_count();
            if let Err(e) = BackupManager::backup_database_keeping(
                &self.paths.active_db_path,
                &backup_dir,
                keep,
            ) {
                log::error!("backup on exit: {e}");
            }
            if self.config.backup.with_adif
                && let Err(e) = write_adif_backup(
                    &self.services.log_db,
                    &self.active_journal.id,
                    &self.config.station.callsign,
                    &backup_dir,
                    keep,
                )
            {
                log::error!("ADIF backup on exit: {e}");
            }
        }
        if let Some(marker) = self.runtime.backup.session_marker.take()
            && let Err(e) = marker.release()
        {
            log::warn!("session marker: {e}");
        }
    }

    /// Menu Plik: wybór kopii, potwierdzenie i przywrócenie bazy.
    pub fn restore_from_backup_dialog(&mut self) {
        let lang = self.gui.appearance.language;
        let Some(backup) = rfd::FileDialog::new()
            .set_directory(backup_dir_for(&self.paths.active_db_path))
            .add_filter("SQLite", &["db"])
            .pick_file()
        else {
            return;
        };
        let confirmed = rfd::MessageDialog::new()
            .set_title(crate::core::i18n::tr(
                key::BACKUP_RESTORE_CONFIRM_TITLE,
                lang,
            ))
            .set_description(
                Msg::new(key::BACKUP_RESTORE_CONFIRM_BODY)
                    .arg("name", file_name(&backup))
                    .text(lang),
            )
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if matches!(confirmed, rfd::MessageDialogResult::Yes) {
            self.restore_from_backup(&backup);
        }
    }

    /// Przywraca bazę z kopii `backup`.
    pub fn restore_from_backup(&mut self, backup: &Path) {
        self.restore_from_backup_with(backup, |path| LogDatabase::open(path));
    }

    /// Przywracanie z funkcją ponownego otwarcia bazy `reopen` (B-04, B-05, H-06):
    /// 1. przy otwartej bazie sprawdza wybraną kopię i przygotowuje ją w stagingu,
    /// 2. zapisuje bieżącą bazę w `backups/pre-restore/` (uszkodzona trafi do kwarantanny),
    /// 3. zamyka połączenie, podmienia plik (z wycofaniem przy błędzie) i otwiera bazę.
    ///
    /// Nieudane ponowne otwarcie przechodzi w jawny, blokujący stan błędu zamiast cichej
    /// pracy na pustej bazie w RAM.
    pub(crate) fn restore_from_backup_with<E: std::fmt::Display>(
        &mut self,
        backup: &Path,
        reopen: impl FnOnce(&Path) -> Result<LogDatabase, E>,
    ) {
        if self.runtime.backup.in_flight.load(Ordering::Acquire) {
            self.warn(Msg::new(key::BACKUP_RESTORE_BUSY));
            return;
        }
        if self.runtime.adif_import.is_running() {
            self.warn(Msg::new(key::BACKUP_RESTORE_IMPORT_RUNNING));
            return;
        }
        if !self.runtime.backup.storage.is_file() {
            self.warn(Msg::new(key::BACKUP_MEMORY_ONLY_BLOCKED));
            return;
        }
        let db_path = self.paths.active_db_path.clone();
        let prepared = match BackupManager::prepare_restore(backup, &db_path) {
            Ok(prepared) => prepared,
            Err(e) => return self.fail(Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e)),
        };
        let previous = match BackupManager::save_before_restore(&db_path, &backup_dir_for(&db_path))
        {
            Ok(previous) => previous,
            Err(e) => return self.fail(Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e)),
        };

        let swapped = self.with_log_slot(|db| {
            let placeholder = LogDatabase::closed_placeholder().map_err(|e| e.to_string())?;
            drop(std::mem::replace(db, placeholder));
            let committed = prepared.commit(&previous);
            // Brak pliku jest błędem (B-05), zanim `reopen` dostanie ścieżkę.
            let reopened = match LogDatabase::require_existing_file(&db_path) {
                Ok(()) => reopen(&db_path)
                    .map(|file_db| *db = file_db)
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            Ok::<_, String>((committed, reopened))
        });
        let ((committed, reopened), guard) = match swapped {
            Ok((Ok(swapped), guard)) => (swapped, guard),
            // Baza zastępcza nie powstała: plik i połączenie bez zmian.
            Ok((Err(e), guard)) => {
                resume_after_swap(guard);
                self.resume_log_workers();
                return self.fail(Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e));
            }
            Err(e) => return self.fail(Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e)),
        };

        if let Err(error) = reopened {
            // Uchwyt wstrzymany do decyzji operatora (ponowna próba albo praca w RAM).
            guard.halt();
            let detail = match &committed {
                Ok(_) => error,
                Err(restore_error) => format!("{restore_error}; {error}"),
            };
            self.enter_log_reopen_failure(detail);
            return;
        }
        resume_after_swap(guard);
        // Po zrobieniu kopii QSO mogło już wyjść: serwisy bez kontroli duplikatów czekają.
        if let Err(e) = self
            .services
            .db
            .write_blocking(|db| db.distrust_restored_queue())
        {
            log::error!("upload queue after a restore: {e}");
        }
        self.reload_replaced_log();
        match committed {
            Ok(outcome) => {
                let name = file_name(backup);
                let msg = match outcome {
                    RestoreOutcome::Saved(copy) => Msg::new(key::BACKUP_RESTORED)
                        .arg("name", name)
                        .arg("safety", file_name(&copy)),
                    RestoreOutcome::Quarantined(dir) => Msg::new(key::BACKUP_RESTORED_QUARANTINED)
                        .arg("name", name)
                        .arg("dir", dir.display()),
                    RestoreOutcome::NoPrevious => {
                        Msg::new(key::BACKUP_RESTORED_NO_PREVIOUS).arg("name", name)
                    }
                };
                self.say(msg);
            }
            Err(e) => self.fail(Msg::new(key::BACKUP_RESTORE_FAILED).arg("err", e)),
        }
    }

    /// Jedyny punkt dostępu do gniazda bazy dziennika na czas jej zamiany (przywracanie kopii,
    /// powrót do poprzedniej wersji D-10). Najpierw `DbHandle` wstrzymuje kolejki i zamyka całą
    /// pulę czytelników (`v1.5.0` #3, `journal_mode=DELETE` i `rename` wymagają wyłączności),
    /// potem `f` dostaje jedyne połączenie piszące pod blokadą i może je zastąpić. Wywołujący
    /// decyduje o wznowieniu zwróconym [`SwapGuard`] po zwolnieniu blokady; zadanie w toku
    /// dłuższe niż [`DB_SWAP_DRAIN_TIMEOUT`] przerywa operację bez zmian (`DbError::Busy`).
    pub(super) fn with_log_slot<T>(
        &mut self,
        f: impl FnOnce(&mut LogDatabase) -> T,
    ) -> Result<(T, SwapGuard), DbError> {
        // Reszta importu nie może trafić do podstawionej bazy.
        if self.runtime.adif_import.is_running() {
            return Err(DbError::Busy);
        }
        // `v1.5.0` #5: workery `log-load`/`log-view` są anulowane i wychodzą z zapytań do puli,
        // zanim `DbHandle` zacznie czekać na zadania w toku (limit `SwapGuard`).
        self.pause_log_workers_for_swap();
        let guard = match self
            .services
            .db
            .suspend_for_file_swap(DB_SWAP_DRAIN_TIMEOUT)
        {
            Ok(guard) => guard,
            Err(e) => {
                self.resume_log_workers();
                return Err(e);
            }
        };
        let mut db = self
            .services
            .log_db
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Self::journals_before_swap(&mut self.gui.dialogs.open_calls, &db);
        let result = f(&mut db);
        // `v1.5.0` #6: nowe połączenie piszące (przywrócenie, D-10) publikuje delty jak poprzednie.
        db.attach_delta_hub(self.services.db.delta_hub());
        let journals = Self::journals_of_swapped(&db);
        drop(db);
        self.journals_after_swap(journals);
        Ok((result, guard))
    }

    /// Po podmianie bazy stan UI wskazujący wiersze poprzedniej bazy jest nieaktualny, a
    /// przywrócona baza przechodzi to samo odtworzenie checkpointów uploadu co po restarcie
    /// programu (H-06).
    pub(super) fn reload_replaced_log(&mut self) {
        let view = &mut self.log_view;
        view.history.reset();
        view.grid.reset();
        view.selected_qso_ids.clear();
        view.close_editor();
        view.drill_filter = None;
        view.bump_revision();
        self.forget_views_of_the_log();
        self.runtime.backup.last_fingerprint = None;
        // `10B.1b` (`B-05`, `B-06`): statystyki i widoki dyplomów liczą się od nowa z nowego pliku.
        crate::gui::statistics::invalidate_stats_cache();
        crate::gui::awards_matrix::reset_award_views();

        let journal = self
            .services
            .log_db
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_active_journal();
        match journal {
            Ok(journal) => self.active_journal = journal,
            Err(e) => log::error!("active journal after the log was replaced: {e}"),
        }
        if self.runtime.backup.storage.is_file() {
            self.online.interrupted_plans =
                crate::gui::online_sync_upload::recover_upload_checkpoints_after_restart(
                    &self.services.db,
                    &mut self.online.online_sync_logs,
                    self.gui.appearance.language,
                );
        }
        // `v1.5.0` #5: czysta przebudowa indeksu, SCP i dyplomów w tle (nowa generacja); baza
        // zastępcza (ponowne otwarcie zawiodło, D-10) nie jest ładowana.
        let live = matches!(
            self.runtime.backup.storage,
            LogStorage::File | LogStorage::MemoryOnly
        );
        self.rebuild_log_after_swap(live);
    }

    /// Ponowne otwarcie bazy zawiodło: blokujący modal z wyborem, a baza zastępcza odrzuca
    /// każdy zapis do czasu decyzji operatora (B-05).
    pub(super) fn enter_log_reopen_failure(&mut self, error: String) {
        log::error!("the log database could not be reopened: {error}");
        self.runtime.backup.storage = LogStorage::ReopenFailed { error };
        self.reload_replaced_log();
    }

    /// Okno błędu bazy: ponowna próba otwarcia pliku bazy.
    pub fn retry_log_reopen(&mut self) {
        if !matches!(self.runtime.backup.storage, LogStorage::ReopenFailed { .. }) {
            return;
        }
        let db_path = self.paths.active_db_path.clone();
        match LogDatabase::open_existing(&db_path) {
            Ok(mut file_db) => {
                self.pause_log_workers_for_swap();
                file_db.attach_delta_hub(self.services.db.delta_hub());
                let journals = Self::journals_of_swapped(&file_db);
                *self
                    .services
                    .log_db
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = file_db;
                self.journals_after_swap(journals);
                self.runtime.backup.storage = LogStorage::File;
                resume_handle(&self.services.db);
                self.reload_replaced_log();
                self.say(Msg::new(key::DB_REOPEN_DONE));
            }
            Err(e) => {
                log::error!("the log database could not be reopened: {e}");
                self.runtime.backup.storage = LogStorage::ReopenFailed {
                    error: e.to_string(),
                };
            }
        }
    }

    /// Okno błędu bazy: jawna praca tylko w RAM (trwały baner, bez kopii na dysk).
    pub fn continue_in_memory_only(&mut self) {
        if !matches!(self.runtime.backup.storage, LogStorage::ReopenFailed { .. }) {
            return;
        }
        let unlocked = self
            .services
            .log_db
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_query_only(false);
        match unlocked {
            Ok(()) => {
                log::warn!("the operator chose to continue with an in-memory log");
                self.runtime.backup.storage = LogStorage::MemoryOnly;
                // Baza w RAM: bez puli czytelników, odczyty idą do pisarza.
                resume_handle(&self.services.db);
                self.rebuild_log_after_swap(true);
            }
            Err(e) => log::error!("cannot enable writes to the in-memory log: {e}"),
        }
    }

    /// Modal błędu ponownego otwarcia bazy (B-05). Zamyka go tylko decyzja operatora.
    pub fn render_log_reopen_failure(&mut self, ctx: &egui::Context) {
        let LogStorage::ReopenFailed { error } = &self.runtime.backup.storage else {
            return;
        };
        let lang = self.gui.appearance.language;
        let body = Msg::new(key::DB_REOPEN_FAILED_BODY)
            .arg("path", self.paths.active_db_path.display())
            .arg("err", error)
            .text(lang);
        let mut choice = None;
        egui::Modal::new(egui::Id::new("log_reopen_failure")).show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.heading(tr(key::DB_REOPEN_FAILED_TITLE, lang));
            ui.add_space(SPACE_SM);
            ui.label(body);
            ui.add_space(SPACE_SM);
            let warning = ui.palette().warning;
            ui.label(egui::RichText::new(tr(key::DB_REOPEN_MEMORY_ONLY_HINT, lang)).color(warning));
            ui.add_space(SPACE_SM);
            ui.horizontal(|ui| {
                if ui.button(tr(key::DB_REOPEN_RETRY, lang)).clicked() {
                    choice = Some(ReopenChoice::Retry);
                }
                if ui.button(tr(key::DB_REOPEN_EXIT, lang)).clicked() {
                    choice = Some(ReopenChoice::Exit);
                }
                if ui.button(tr(key::DB_REOPEN_MEMORY_ONLY, lang)).clicked() {
                    choice = Some(ReopenChoice::MemoryOnly);
                }
            });
        });
        match choice {
            Some(ReopenChoice::Retry) => self.retry_log_reopen(),
            Some(ReopenChoice::Exit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(ReopenChoice::MemoryOnly) => self.continue_in_memory_only(),
            None => {}
        }
    }
}
