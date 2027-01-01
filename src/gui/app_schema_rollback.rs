// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Wróć do poprzedniej wersji” po zatwierdzonej aktualizacji (D-10, `v1.5.0` #1, O1).
//!
//! Bez rozbudowy automatu stanów updatera: akcja działa w nowej wersji, po zatwierdzeniu.
//! * Formaty, w których SPLogbook sam podmienia swoje pliki (ZIP, tar.gz, AppImage —
//!   `supports_sp_logbook_rollback`): eksport ADIF przy otwartej bazie → kopia bieżącej bazy
//!   → zamknięcie połączeń (baza zastępcza) → podmiana pliku na przygotowaną kopię
//!   przedmigracyjną → modal pozwalający tylko zamknąć program (ponowne otwarcie zmigrowałoby
//!   bazę z powrotem).
//! * Formaty pakietowe (MSI, Inno, DEB, RPM, Flatpak) i instalacja nierozpoznana:
//!   `ManualInterventionRequired` — aktywna baza i pliki programu bez zmian; program zapisuje
//!   tylko nowe pliki (bazę gotową dla poprzedniej wersji i ADIF) i pokazuje kroki ze
//!   ścieżkami.

use super::SpLogApp;
use super::app_backup::backup_dir_for;
use crate::cloud::updater::{InstallationCapabilities, InstallationType};
use crate::core::backup::{
    BackupError, BackupManager, PreparedRestore, PreviousDatabase, RestoreOutcome,
};
use crate::core::database::LogDatabase;
use crate::core::database::schema_rollback::{
    ExportedAdif, SchemaRollbackPlan, export_post_migration_qsos, plan_schema_rollback,
    read_schema_version, schema_rollback_dir,
};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::state::runtime::LogStorage;
use crate::gui::theme::SPACE_SM;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Czy SPLogbook sam przywraca bazę dla tego typu instalacji (O1).
#[must_use]
pub(crate) fn rollback_is_automatic(installation: InstallationType) -> bool {
    InstallationCapabilities::for_installation_type(installation).supports_sp_logbook_rollback
}

/// Czy plan potwierdzony przez operatora nadal opisuje bazę (`10B.1a`, `A-MED-01`).
///
/// Plan jest liczony od nowa i porównywany w całości (dodane, zmienione, liczba usuniętych,
/// kopia). Sama `qso_history` nie wystarcza jako odcisk: część zapisów (np. oznaczenia
/// wysyłki, przeniesienie QSO usuniętego dziennika) zmienia `qso_records` bez wiersza historii.
fn plan_is_current(db_path: &Path, plan: &SchemaRollbackPlan) -> Result<bool, BackupError> {
    Ok(plan_schema_rollback(db_path)?.is_some_and(|fresh| fresh == *plan))
}

/// Powód przerwania powrotu przed podmianą pliku.
enum Abort {
    Failed(BackupError),
    /// Baza zmieniła się po potwierdzeniu (`A-MED-01`).
    PlanChanged,
}

fn adif_list(files: &[ExportedAdif], lang: Language) -> String {
    if files.is_empty() {
        return format!("  {}", tr(key::UPDATE_ROLLBACK_NO_ADIF, lang));
    }
    files
        .iter()
        .map(|f| format!("  {} ({} QSO)", f.path.display(), f.count))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Wskazówka przywrócenia plików programu (formaty przenośne): katalog `.rollback`
/// zachowany przez updater, jeśli istnieje, inaczej pobranie poprzedniego wydania.
fn program_hint(lang: Language) -> String {
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let kept = app_dir.join(crate::cloud::updater::windows_helper::ROLLBACK_DIR_NAME);
    if kept.is_dir() {
        Msg::new(key::UPDATE_ROLLBACK_PROGRAM_DIR)
            .arg("dir", kept.display())
            .arg("app", app_dir.display())
            .text(lang)
    } else {
        Msg::new(key::UPDATE_ROLLBACK_PROGRAM_DOWNLOAD)
            .arg("app", app_dir.display())
            .text(lang)
    }
}

impl SpLogApp {
    /// Przycisk „Wróć do poprzedniej wersji…”: plan (tylko odczyt), potwierdzenie, wykonanie.
    pub fn request_schema_rollback(&mut self) {
        let lang = self.gui.appearance.language;
        let Some(plan) = self.schema_rollback_plan() else {
            return;
        };
        let installation = crate::cloud::updater::current_installation_type();
        let automatic = rollback_is_automatic(installation);
        let body = if automatic {
            Msg::new(key::UPDATE_ROLLBACK_CONFIRM_AUTO)
        } else {
            Msg::new(key::UPDATE_ROLLBACK_CONFIRM_MANUAL).arg("kind", installation)
        }
        .arg("from", plan.copy.from)
        .arg("copy", plan.copy.path.display())
        .arg("added", plan.added_ids.len())
        .arg("changed", plan.changed_ids.len())
        .arg("deleted", plan.deleted_count)
        .text(lang);
        let confirmed = rfd::MessageDialog::new()
            .set_title(tr(key::UPDATE_ROLLBACK_CONFIRM_TITLE, lang))
            .set_description(&body)
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if !matches!(confirmed, rfd::MessageDialogResult::Yes) {
            return;
        }
        // `10B.1a` (`A-MED-01`): usługi tła zapisywały w czasie modalnego okna. Ścieżka
        // automatyczna sprawdza plan ponownie pod wstrzymanym `DbHandle` (ostatecznie);
        // ręczna — tutaj, zanim zapisze bazę gotową dla poprzedniej wersji i ADIF.
        if !automatic {
            match plan_is_current(&self.paths.active_db_path, &plan) {
                Ok(true) => {}
                Ok(false) => return self.warn(Msg::new(key::UPDATE_ROLLBACK_PLAN_CHANGED)),
                Err(e) => return self.fail(Msg::new(key::UPDATE_ROLLBACK_FAILED).arg("err", e)),
            }
        }
        if automatic {
            self.roll_back_schema_automatically(&plan);
        } else if let Some(body) = self.prepare_manual_schema_rollback(&plan, installation) {
            rfd::MessageDialog::new()
                .set_title(tr(key::UPDATE_ROLLBACK_MANUAL_TITLE, lang))
                .set_description(&body)
                .set_level(rfd::MessageLevel::Info)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        }
    }

    /// Plan powrotu albo komunikat, dlaczego nie ma do czego wracać.
    fn schema_rollback_plan(&mut self) -> Option<SchemaRollbackPlan> {
        if self.runtime.backup.in_flight.load(Ordering::Acquire) {
            self.warn(Msg::new(key::BACKUP_RESTORE_BUSY));
            return None;
        }
        if !self.runtime.backup.storage.is_file() {
            self.warn(Msg::new(key::BACKUP_MEMORY_ONLY_BLOCKED));
            return None;
        }
        let db_path = self.paths.active_db_path.clone();
        match plan_schema_rollback(&db_path) {
            Ok(Some(plan)) => Some(plan),
            Ok(None) => {
                let schema = read_schema_version(&db_path)
                    .ok()
                    .flatten()
                    .map_or_else(|| "?".to_string(), |v| v.to_string());
                self.say(Msg::new(key::UPDATE_ROLLBACK_NONE).arg("schema", schema));
                None
            }
            Err(e) => {
                self.fail(Msg::new(key::UPDATE_ROLLBACK_FAILED).arg("err", e));
                None
            }
        }
    }

    /// Formaty przenośne: przywraca bazę dla poprzedniej wersji i blokuje dalszą pracę.
    ///
    /// Kolejność: przygotowanie (kopia przedmigracyjna w stagingu, bez migracji) → kopia
    /// bieżącej bazy → pod blokadą: eksport ADIF z otwartej bazy, zamknięcie połączeń,
    /// podmiana. Błąd przed podmianą zostawia bazę bez zmian; błąd podmiany przywraca
    /// poprzedni plik (`PreparedRestore::commit`) i ponownie go otwiera.
    pub(crate) fn roll_back_schema_automatically(&mut self, plan: &SchemaRollbackPlan) {
        self.roll_back_schema_automatically_with(
            plan,
            PreparedRestore::commit,
            LogDatabase::open_existing,
        );
    }

    /// Jak [`Self::roll_back_schema_automatically`], z podmianą (`commit`) i ponownym
    /// otwarciem bazy (`reopen`) podanymi z zewnątrz (testy ścieżek błędów).
    ///
    /// `10B.1a` (`A-HIGH-01`): nieudana podmiana i nieudane ponowne otwarcie pliku przechodzą
    /// w jawny stan błędu bazy (`ReopenFailed`, jak przy przywracaniu kopii), a nie zostawiają
    /// bazy zastępczej przy `LogStorage::File` (kopia ADIF przy zamknięciu nadpisałaby
    /// rotację pustą bazą).
    pub(crate) fn roll_back_schema_automatically_with<E: std::fmt::Display>(
        &mut self,
        plan: &SchemaRollbackPlan,
        commit: impl FnOnce(PreparedRestore, &PreviousDatabase) -> Result<RestoreOutcome, BackupError>,
        reopen: impl FnOnce(&Path) -> Result<LogDatabase, E>,
    ) {
        let lang = self.gui.appearance.language;
        let db_path = self.paths.active_db_path.clone();
        let fail = |e: BackupError| Msg::new(key::UPDATE_ROLLBACK_FAILED).arg("err", e);
        let prepared = match BackupManager::prepare_schema_rollback(plan, &db_path) {
            Ok(prepared) => prepared,
            Err(e) => return self.fail(fail(e)),
        };
        let previous = match BackupManager::save_before_restore(&db_path, &backup_dir_for(&db_path))
        {
            Ok(previous) => previous,
            Err(e) => return self.fail(fail(e)),
        };
        let out_dir = schema_rollback_dir(&db_path);
        // Wynik i błąd ponownego otwarcia pliku (`Some` = baza zastępcza po nieudanym wycofaniu).
        let swapped = self.with_log_slot(|db| {
            // Żaden inny program nie ma dziennika i nie otworzy go do końca podmiany.
            let alone = match db.exclude_others() {
                Ok(alone) => alone,
                Err(busy) => {
                    let refused = BackupError::Restore(format!("Rollback refused: {busy}"));
                    return (Err(Abort::Failed(refused)), None);
                }
            };
            // `10B.1a` (`A-MED-01`): pisarze wstrzymani — plan potwierdzony w modalnym oknie
            // musi nadal opisywać bazę, inaczej QSO zapisane w trakcie okna przepadłyby.
            match plan_is_current(&db_path, plan) {
                Ok(true) => {}
                Ok(false) => {
                    db.share_again(alone);
                    return (Err(Abort::PlanChanged), None);
                }
                Err(e) => {
                    db.share_again(alone);
                    return (Err(Abort::Failed(e)), None);
                }
            }
            let exported = match export_post_migration_qsos(db, &db_path, plan, &out_dir) {
                Ok(exported) => exported,
                Err(e) => {
                    db.share_again(alone);
                    return (Err(Abort::Failed(e)), None);
                }
            };
            let placeholder = match LogDatabase::closed_placeholder() {
                Ok(placeholder) => placeholder,
                Err(e) => {
                    db.share_again(alone);
                    return (
                        Err(Abort::Failed(BackupError::Restore(format!(
                            "Cannot close the log: {e}"
                        )))),
                        None,
                    );
                }
            };
            drop(std::mem::replace(db, placeholder));
            let committed = commit(prepared, &previous);
            drop(alone);
            match committed {
                Ok(outcome) => (Ok((outcome, exported)), None),
                Err(e) => {
                    // Podmiana wycofana: poprzedni (zmigrowany) plik wraca do pracy.
                    let reopen_error = match reopen(&db_path) {
                        Ok(file_db) => {
                            *db = file_db;
                            None
                        }
                        Err(open_error) => Some(open_error.to_string()),
                    };
                    (Err(Abort::Failed(e)), reopen_error)
                }
            }
        });
        let ((result, reopen_error), guard) = match swapped {
            Ok(swapped) => swapped,
            Err(e) => return self.fail(Msg::new(key::UPDATE_ROLLBACK_FAILED).arg("err", e)),
        };
        let (outcome, exported) = match result {
            Ok(done) => {
                // D-10: baza ma schemat poprzedniej wersji; ta wersja może się tylko zamknąć.
                guard.close_permanently();
                // Workery dziennika zostają zatrzymane na stałe (bez przebudowy).
                self.shutdown_log_workers();
                done
            }
            Err(abort) => {
                match reopen_error {
                    None => {
                        super::app_backup::resume_after_swap(guard);
                        self.resume_log_workers();
                        match abort {
                            Abort::Failed(e) => self.fail(fail(e)),
                            Abort::PlanChanged => {
                                log::warn!(
                                    "D-10 rollback aborted: the log changed after the confirmation"
                                );
                                self.warn(Msg::new(key::UPDATE_ROLLBACK_PLAN_CHANGED));
                            }
                        }
                    }
                    Some(open_error) => {
                        // Uchwyt wstrzymany do decyzji operatora (ponowna próba, wyjście
                        // albo praca w RAM) — ta sama ścieżka co po nieudanym przywróceniu.
                        guard.halt();
                        let detail = match abort {
                            Abort::Failed(e) => format!("{e}; {open_error}"),
                            Abort::PlanChanged => open_error,
                        };
                        self.enter_log_reopen_failure(detail);
                    }
                }
                return;
            }
        };
        let saved = match (&outcome, &previous) {
            (RestoreOutcome::Saved(copy), _) | (_, PreviousDatabase::Saved(copy)) => {
                copy.display().to_string()
            }
            _ => "—".to_string(),
        };
        let summary = Msg::new(key::UPDATE_ROLLBACK_DONE_BODY)
            .arg("db", db_path.display())
            .arg("from", plan.copy.from)
            .arg("copy", plan.copy.path.display())
            .arg("saved", saved)
            .arg("deleted", plan.deleted_count)
            .arg("files", adif_list(&exported, lang))
            .arg("program", program_hint(lang))
            .text(lang);
        log::warn!(
            "the log was rolled back to schema v{} (D-10)",
            plan.copy.from
        );
        self.runtime.backup.storage = LogStorage::SchemaRolledBack { summary };
        self.reload_replaced_log();
    }

    /// Formaty pakietowe (`ManualInterventionRequired`): aktywna baza i pliki programu bez
    /// zmian; zapisuje bazę gotową dla poprzedniej wersji i ADIF, zwraca instrukcję.
    pub(crate) fn prepare_manual_schema_rollback(
        &mut self,
        plan: &SchemaRollbackPlan,
        installation: InstallationType,
    ) -> Option<String> {
        let lang = self.gui.appearance.language;
        let db_path = self.paths.active_db_path.clone();
        let out_dir = schema_rollback_dir(&db_path);
        let fail = |e: BackupError| Msg::new(key::UPDATE_ROLLBACK_FAILED).arg("err", e);
        let prepared = match BackupManager::prepare_schema_rollback(plan, &db_path) {
            Ok(prepared) => prepared,
            Err(e) => {
                self.fail(fail(e));
                return None;
            }
        };
        let stem = db_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("log");
        let ready: PathBuf = out_dir.join(format!(
            "{stem}_ready_for_v{}_{}.db",
            plan.copy.from,
            BackupManager::backup_timestamp()
        ));
        let ready = match prepared.keep_as(&ready) {
            Ok(ready) => ready,
            Err(e) => {
                self.fail(fail(e));
                return None;
            }
        };
        // Tylko odczyt: eksport z puli czytelników `DbHandle`, bez wstrzymywania bazy.
        let export = {
            let (db_path, plan, out_dir) = (db_path.clone(), plan.clone(), out_dir.clone());
            self.services.db.read_blocking(move |db| {
                Ok(export_post_migration_qsos(db, &db_path, &plan, &out_dir))
            })
        };
        let exported = match export
            .map_err(|e| BackupError::WriteAdif(e.to_string()))
            .and_then(|r| r)
        {
            Ok(exported) => exported,
            Err(e) => {
                self.fail(fail(e));
                return None;
            }
        };
        let body = Msg::new(key::UPDATE_ROLLBACK_MANUAL_BODY)
            .arg("kind", installation)
            .arg("from", plan.copy.from)
            .arg("ready", ready.display())
            .arg("copy", plan.copy.path.display())
            .arg("files", adif_list(&exported, lang))
            .arg("deleted", plan.deleted_count)
            .arg("db", db_path.display())
            .text(lang);
        log::warn!(
            "manual rollback to schema v{} prepared at {} (ManualInterventionRequired)",
            plan.copy.from,
            ready.display()
        );
        self.say(Msg::new(key::UPDATE_ROLLBACK_MANUAL_TITLE));
        Some(body)
    }

    /// Modal po powrocie bazy (D-10). Jedyną akcją jest zamknięcie programu.
    pub fn render_schema_rollback_done(&mut self, ctx: &egui::Context) {
        let LogStorage::SchemaRolledBack { summary } = &self.runtime.backup.storage else {
            return;
        };
        let lang = self.gui.appearance.language;
        let mut close = false;
        egui::Modal::new(egui::Id::new("schema_rollback_done")).show(ctx, |ui| {
            ui.set_max_width(640.0);
            ui.heading(tr(key::UPDATE_ROLLBACK_DONE_TITLE, lang));
            ui.add_space(SPACE_SM);
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| ui.label(summary.as_str()));
            ui.add_space(SPACE_SM);
            if ui.button(tr(key::UPDATE_ROLLBACK_CLOSE, lang)).clicked() {
                close = true;
            }
        });
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
