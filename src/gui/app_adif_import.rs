// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Import ADIF w tle od strony okna (`F-MED-24`): start, postęp, „Przerwij” i wynik.

use super::SpLogApp;
use crate::core::database::journals::{DEFAULT_JOURNAL_ID, shown_journal_name};
use crate::core::i18n::{Msg, key, tr};
use crate::core::ingest::adif_file::{
    self, AdifImportEnd, AdifImportJob, AdifImportOutcome, AdifSource, ImportControl, ImportMarker,
    ImportStage,
};
use crate::gui::a11y;
use crate::gui::state::ToastSeverity;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const WINDOW_ID: &str = "adif_import_window";
/// Ślad importu przerwanego przez zamknięcie programu leży obok bazy.
const MARKER_FILE: &str = "adif_import.json";

/// Import w toku.
struct RunningImport {
    source: String,
    control: Arc<ImportControl>,
    thread: std::thread::JoinHandle<AdifImportOutcome>,
}

#[derive(Default)]
pub struct AdifImportState {
    running: Option<RunningImport>,
    /// Gdzie zapisać ślad; `None` w testach i gdy dziennik trzyma inna instancja programu.
    marker: Option<PathBuf>,
    /// Import przerwany przy poprzednim zamknięciu programu; czeka na potwierdzenie operatora.
    pub(crate) interrupted: Option<ImportMarker>,
}

impl AdifImportState {
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    #[must_use]
    pub fn stage(&self) -> Option<ImportStage> {
        self.running.as_ref().map(|run| run.control.stage())
    }

    pub fn cancel(&self) {
        if let Some(run) = &self.running {
            run.control.cancel();
        }
    }
}

impl SpLogApp {
    /// Ślad z poprzedniego uruchomienia i miejsce na następny.
    pub(crate) fn watch_interrupted_imports(&mut self, dir: &Path) {
        let path = dir.join(MARKER_FILE);
        let state = &mut self.runtime.adif_import;
        state.interrupted = ImportMarker::load(&path);
        state.marker = Some(path);
    }

    /// Zaczyna import w osobnym wątku do dziennika aktywnego w tej chwili.
    pub(crate) fn start_adif_import(&mut self, source: AdifSource) {
        let journal = &self.active_journal;
        let (id, name) = (journal.id.clone(), journal.name.clone());
        self.import_into(source, id, name);
    }

    /// Kończy import przerwany przez zamknięcie programu, do tego samego dziennika co wtedy.
    pub(crate) fn finish_interrupted_import(&mut self) {
        let Some(marker) = self.runtime.adif_import.interrupted.clone() else {
            return;
        };
        let Some(file) = marker.file else {
            return;
        };
        let id = marker.journal_id.clone();
        match self
            .services
            .db
            .read_blocking(move |db| db.get_journal(&id))
        {
            Ok(Some(journal)) => {
                self.import_into(AdifSource::File(file), journal.id, journal.name);
            }
            Ok(None) => {
                self.warn(Msg::new(key::IMPORT_JOURNAL_MISSING).arg("journal", marker.journal));
            }
            Err(e) => self.fail(Msg::new(key::IMPORT_DB_SAVE_ERROR).arg("err", e)),
        }
    }

    fn import_into(&mut self, source: AdifSource, journal_id: String, journal_name: String) {
        if self.runtime.adif_import.is_running() {
            self.warn(Msg::new(key::IMPORT_ALREADY_RUNNING));
            return;
        }
        let state = &self.runtime.adif_import;
        let on_file = self.runtime.backup.storage.is_file();
        let job = AdifImportJob {
            source,
            journal_id,
            journal_name,
            marker: state.marker.clone().filter(|_| on_file),
        };
        let source = job.source.name();
        let control = Arc::new(ImportControl::default());
        let ingestor = self.services.ingestor.clone();
        let wake = self.runtime.repaint_waker();
        let shared = Arc::clone(&control);
        let spawned = std::thread::Builder::new()
            .name("adif-import".to_string())
            .spawn(move || {
                let outcome = adif_file::run(&ingestor, job, &shared);
                wake();
                outcome
            });
        match spawned {
            Ok(thread) => {
                self.runtime.adif_import.interrupted = None;
                self.runtime.adif_import.running = Some(RunningImport {
                    source,
                    control,
                    thread,
                });
            }
            Err(e) => self.fail(Msg::new(key::IMPORT_DB_SAVE_ERROR).arg("err", e)),
        }
    }

    /// Odbiera wynik skończonego importu; w toku nie robi nic.
    pub(crate) fn poll_adif_import(&mut self) {
        let finished = |run: &RunningImport| run.thread.is_finished();
        if self
            .runtime
            .adif_import
            .running
            .as_ref()
            .is_some_and(finished)
        {
            self.finish_adif_import();
        }
    }

    /// Czeka na koniec importu i pokazuje wynik.
    fn finish_adif_import(&mut self) {
        let Some(run) = self.runtime.adif_import.running.take() else {
            return;
        };
        match run.thread.join() {
            Ok(outcome) => self.report_adif_import(&outcome),
            Err(_) => self
                .fail(Msg::new(key::IMPORT_DB_SAVE_ERROR).arg("err", "the import thread panicked")),
        }
    }

    /// Zamykanie programu: import kończy się po bieżącej porcji, a ślad zostaje na dysku.
    pub(crate) fn stop_adif_import(&mut self) {
        if let Some(run) = self.runtime.adif_import.running.take() {
            run.control.close();
            if run.thread.join().is_err() {
                log::error!("the import thread panicked");
            }
        }
    }

    fn report_adif_import(&mut self, outcome: &AdifImportOutcome) {
        let lang = self.gui.appearance.language;
        let report = &outcome.report;
        self.finish_wavelog_import(outcome);
        if report.inserted > 0 && outcome.journal_id == self.active_journal.id {
            self.reload_qsos();
        }
        let (severity, headline) = match &outcome.end {
            AdifImportEnd::Done => (
                ToastSeverity::Success,
                Msg::new(key::IMPORT_SUCCESS_SOURCE)
                    .arg("count", report.inserted)
                    .arg("source", &outcome.source),
            ),
            AdifImportEnd::Cancelled => (
                ToastSeverity::Warning,
                Msg::new(key::IMPORT_CANCELLED)
                    .arg("stored", report.inserted)
                    .arg("total", outcome.total)
                    .arg("source", &outcome.source),
            ),
            AdifImportEnd::Unreadable(e) => (
                ToastSeverity::Error,
                Msg::new(key::FILE_READ_ERROR)
                    .arg("path", &outcome.source)
                    .arg("err", e),
            ),
            AdifImportEnd::Invalid(e) => (
                ToastSeverity::Error,
                Msg::new(key::IMPORT_REFUSED)
                    .arg("source", &outcome.source)
                    .arg("err", e.msg().text(lang)),
            ),
            AdifImportEnd::Failed(e) if report.inserted == 0 => (
                ToastSeverity::Error,
                Msg::new(key::IMPORT_DB_SAVE_ERROR).arg("err", e),
            ),
            AdifImportEnd::Failed(e) => (
                ToastSeverity::Error,
                Msg::new(key::IMPORT_FAILED_PARTLY)
                    .arg("stored", report.inserted)
                    .arg("total", outcome.total)
                    .arg("err", e),
            ),
        };
        let mut details = Vec::new();
        for (count, label) in [
            (outcome.damaged, key::IMPORT_REJECTED_DAMAGED),
            (report.rejected_invalid, key::IMPORT_REJECTED_VALIDATION),
            (report.skipped_duplicates, key::IMPORT_SKIPPED_DUPLICATES),
            (report.probable_duplicates, key::IMPORT_PROBABLE_DUPLICATES),
            (report.without_own_call, key::IMPORT_WITHOUT_OWN_CALL),
            (report.without_report, key::IMPORT_WITHOUT_REPORT),
            (outcome.notices, key::IMPORT_INCOMPLETE_SIG),
        ] {
            if count > 0 {
                details.push(Msg::new(label).arg("count", count).text(lang));
            }
        }
        let mut text = headline.text(lang);
        if !details.is_empty() {
            text = format!("{text} ({})", details.join(", "));
        }
        if outcome.journal_id != self.active_journal.id {
            let name = shown_journal_name(&outcome.journal_id, &outcome.journal_name, lang);
            let journal = Msg::new(key::IMPORT_INTO_JOURNAL).arg("journal", name);
            text = format!("{text} | {}", journal.text(lang));
        }
        if let Some(error) = &outcome.first_error {
            text = format!("{text} | {error}");
        }
        if let Some(issue) = &report.first_issue {
            let prefix = tr(key::IMPORT_FIRST_VALIDATION_ERROR, lang);
            text = format!("{text} | {prefix}: {}", issue.msg().text(lang));
        }
        match severity {
            ToastSeverity::Error => log::error!("{text}"),
            ToastSeverity::Warning => log::warn!("{text}"),
            _ => log::info!("{text}"),
        }
        self.gui.chrome.status_message = Some(text.clone());
        self.gui.chrome.push_status_toast(severity, text);
    }

    /// Okno postępu albo wiadomość o imporcie przerwanym przy zamknięciu programu.
    pub(crate) fn render_adif_import(&mut self, ctx: &egui::Context) {
        let lang = self.gui.appearance.language;
        let state = &self.runtime.adif_import;
        if state.running.is_none() && state.interrupted.is_none() {
            return;
        }
        let (mut confirmed, mut finish) = (false, false);
        let title = tr(key::IMPORT_WINDOW_TITLE, lang);
        egui::Window::new(title)
            .id(egui::Id::new(WINDOW_ID))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -48.0])
            .show(ctx, |ui| {
                if let Some(run) = &state.running {
                    render_progress(ui, run, lang);
                } else if let Some(marker) = &state.interrupted {
                    // Ślad sprzed `7B` ma samą nazwę dziennika, bez identyfikatora.
                    let id = match marker.journal_id.as_str() {
                        "" => DEFAULT_JOURNAL_ID,
                        id => id,
                    };
                    let journal = shown_journal_name(id, &marker.journal, lang);
                    let text = Msg::new(key::IMPORT_INTERRUPTED)
                        .arg("source", &marker.source)
                        .arg("journal", journal)
                        .arg("stored", marker.stored)
                        .arg("total", marker.total);
                    ui.label(text.text(lang));
                    ui.horizontal_wrapped(|ui| {
                        if marker.file.is_some() && !marker.journal_id.is_empty() {
                            finish = ui.button(tr(key::IMPORT_FINISH, lang)).clicked();
                        }
                        confirmed = ui.button(tr(key::IMPORT_INTERRUPTED_OK, lang)).clicked();
                    });
                }
            });
        a11y::name_window_title_bar(ctx, egui::Id::new(WINDOW_ID), title);
        if finish {
            self.finish_interrupted_import();
        } else if confirmed {
            self.forget_interrupted_import();
        }
    }

    /// Operator przeczytał wiadomość o przerwanym imporcie.
    pub(crate) fn forget_interrupted_import(&mut self) {
        let state = &mut self.runtime.adif_import;
        if state.interrupted.take().is_some()
            && let Some(path) = &state.marker
        {
            ImportMarker::remove(path);
        }
    }

    /// Import gotowego tekstu z czekaniem na wynik; program importuje pliki w tle.
    pub fn import_adif_content(&mut self, content: &str, source_name: &str) {
        self.start_adif_import(AdifSource::Text {
            name: source_name.to_string(),
            content: content.to_string(),
        });
        self.finish_adif_import();
    }
}

fn render_progress(ui: &mut egui::Ui, run: &RunningImport, lang: crate::core::i18n::Language) {
    ui.label(&run.source);
    let (fraction, text) = match run.control.stage() {
        ImportStage::Reading { records, percent } => (
            percent as f32 / 100.0,
            Msg::new(key::IMPORT_PROGRESS_READING)
                .arg("count", records)
                .arg("percent", percent),
        ),
        ImportStage::Storing { stored, total } => (
            stored as f32 / total.max(1) as f32,
            Msg::new(key::IMPORT_PROGRESS_STORING)
                .arg("stored", stored)
                .arg("total", total),
        ),
    };
    ui.add(egui::ProgressBar::new(fraction));
    ui.label(text.text(lang));
    let cancelled = run.control.is_cancelled();
    let label = if cancelled {
        key::IMPORT_STOPPING
    } else {
        key::IMPORT_STOP
    };
    if ui
        .add_enabled(!cancelled, egui::Button::new(tr(label, lang)))
        .clicked()
    {
        run.control.cancel();
    }
}
