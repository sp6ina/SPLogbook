use super::SpLogApp;
use crate::core::i18n::{Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::gui::csv_export_dialog::{CsvExportRequest, CsvExportScope};
use std::fmt::Write as _;

impl SpLogApp {
    pub fn import_adif_content(&mut self, content: &str, source_name: &str) {
        let report = crate::core::adif::parse_adif_with_report(content);
        let parsed = report.qsos;
        let rejected = report.rejected;
        let errors = report.errors;

        let active_journal_id = self.active_journal.id.clone();
        let options = crate::core::ingest::ImportOptions {
            journal_id: active_journal_id,
            enrich: true,
            keep_probable_duplicates: false,
        };

        match self.services.ingestor.import_batch(parsed, &options) {
            Ok(import_report) => {
                self.reload_qsos();
                self.invalidate_cluster_badges();
                let inserted = import_report.inserted;
                let mut msg = Msg::new(key::IMPORT_SUCCESS_SOURCE)
                    .arg("count", inserted)
                    .arg("source", source_name)
                    .text(self.gui.appearance.language);
                let mut details: Vec<String> = Vec::new();
                if rejected > 0 {
                    details.push(
                        Msg::new(key::IMPORT_REJECTED_DAMAGED)
                            .arg("count", rejected)
                            .text(self.gui.appearance.language),
                    );
                }
                if import_report.rejected_invalid > 0 {
                    details.push(
                        Msg::new(key::IMPORT_REJECTED_VALIDATION)
                            .arg("count", import_report.rejected_invalid)
                            .text(self.gui.appearance.language),
                    );
                }
                if import_report.skipped_duplicates > 0 {
                    details.push(
                        Msg::new(key::IMPORT_SKIPPED_DUPLICATES)
                            .arg("count", import_report.skipped_duplicates)
                            .text(self.gui.appearance.language),
                    );
                }
                if import_report.probable_duplicates > 0 {
                    details.push(
                        Msg::new(key::IMPORT_PROBABLE_DUPLICATES)
                            .arg("count", import_report.probable_duplicates)
                            .text(self.gui.appearance.language),
                    );
                }
                if !details.is_empty() {
                    let _ = write!(msg, " ({})", details.join(", "));
                }
                if let Some(first_error) = errors.first()
                    && (rejected > 0 || !errors.is_empty())
                {
                    let _ = write!(msg, " | {first_error}");
                }
                if let Some(issue) = import_report.first_issue {
                    let reason = issue.msg().text(self.gui.appearance.language);
                    let first_err_prefix = tr(
                        key::IMPORT_FIRST_VALIDATION_ERROR,
                        self.gui.appearance.language,
                    );
                    let _ = write!(msg, " | {first_err_prefix}: {reason}");
                }
                self.gui.chrome.status_message = Some(msg);
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Success,
                    crate::core::i18n::Msg::new(crate::core::i18n::key::IMPORT_DONE_TOAST)
                        .arg("count", inserted)
                        .text(self.gui.appearance.language),
                );
            }
            Err(e) => {
                let err_text = Msg::new(key::IMPORT_DB_SAVE_ERROR)
                    .arg("err", &e)
                    .text(self.gui.appearance.language);
                self.gui.chrome.status_message = Some(err_text.clone());
                self.report_error(err_text);
            }
        }
    }

    pub fn trigger_import_adif(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                crate::core::i18n::tr(
                    crate::core::i18n::key::FILE_FILTER_ADIF,
                    self.gui.appearance.language,
                ),
                &["adi", "adif"],
            )
            .set_title(crate::core::i18n::tr(
                crate::core::i18n::key::FILE_PICK_ADIF_IMPORT,
                self.gui.appearance.language,
            ))
            .pick_file()
        {
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let content = String::from_utf8_lossy(&bytes);
                    self.import_adif_content(&content, &path.display().to_string());
                }
                Err(e) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::FILE_READ_ERROR)
                            .arg("path", path.display().to_string())
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }
    }

    pub fn trigger_export_adif(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                crate::core::i18n::tr(
                    crate::core::i18n::key::FILE_FILTER_ADIF,
                    self.gui.appearance.language,
                ),
                &["adi", "adif"],
            )
            .set_file_name("SPLogbook_export.adi")
            .set_title(crate::core::i18n::tr(
                crate::core::i18n::key::FILE_SAVE_ADIF_EXPORT,
                self.gui.appearance.language,
            ))
            .save_file()
        {
            let qsos = {
                let db = self
                    .services
                    .log_db
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match db.get_all_qsos_for_journal_with_extras(&self.active_journal.id) {
                    Ok(list) => list,
                    Err(e) => {
                        self.gui.chrome.status_message = Some(
                            Msg::new(key::EXPORT_ERR_READ_LOG)
                                .arg("err", e.to_string())
                                .text(self.gui.appearance.language),
                        );
                        return;
                    }
                }
            };
            let count = qsos.len();
            let adif_text =
                crate::core::adif::export_adif(&qsos, "SPLogbook", &self.config.station.callsign);
            match std::fs::write(&path, adif_text) {
                Ok(()) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::EXPORT_SUCCESS)
                            .arg("count", count)
                            .arg("path", path.display().to_string())
                            .text(self.gui.appearance.language),
                    );
                }
                Err(e) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::FILE_WRITE_ERROR)
                            .arg("path", path.display().to_string())
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }
    }

    /// Liczba rekordów i treść eksportu ADX aktywnego dziennika razem z polami spoza mapowania
    /// (`qso_extra`, M-01), jak w eksporcie ADI.
    pub fn journal_adx_export(&self) -> rusqlite::Result<(usize, String)> {
        let db = self
            .services
            .log_db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let qsos = db.get_all_qsos_for_journal_with_extras(&self.active_journal.id)?;
        Ok((qsos.len(), crate::core::adif::export_adx(&qsos)))
    }

    pub fn trigger_export_adx(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                crate::core::i18n::tr(
                    crate::core::i18n::key::FILE_FILTER_ADX,
                    self.gui.appearance.language,
                ),
                &["adx", "xml"],
            )
            .set_file_name("SPLogbook_export.adx")
            .set_title(crate::core::i18n::tr(
                crate::core::i18n::key::FILE_SAVE_ADX_EXPORT,
                self.gui.appearance.language,
            ))
            .save_file()
        {
            let (count, adx_text) = match self.journal_adx_export() {
                Ok(export) => export,
                Err(e) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::EXPORT_ERR_READ_LOG)
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                    return;
                }
            };
            match std::fs::write(&path, adx_text) {
                Ok(()) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::EXPORT_SUCCESS)
                            .arg("count", count)
                            .arg("path", path.display().to_string())
                            .text(self.gui.appearance.language),
                    );
                }
                Err(e) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::FILE_WRITE_ERROR)
                            .arg("path", path.display().to_string())
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }
    }

    pub fn perform_csv_export(&mut self, req: &CsvExportRequest) {
        let qsos: Vec<QsoRecord> = match req.scope {
            CsvExportScope::All => {
                let db = self
                    .services
                    .log_db
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match db.get_all_qsos_for_journal(&self.active_journal.id) {
                    Ok(list) => list,
                    Err(e) => {
                        self.gui.chrome.status_message = Some(
                            Msg::new(key::EXPORT_ERR_READ_LOG)
                                .arg("err", e.to_string())
                                .text(self.gui.appearance.language),
                        );
                        return;
                    }
                }
            }
            CsvExportScope::Filtered => self.log_view.recent_qsos.clone(),
            CsvExportScope::Selected => self
                .log_view
                .recent_qsos
                .iter()
                .filter(|q| {
                    q.id.is_some_and(|id| self.log_view.selected_qso_ids.contains(&id))
                })
                .cloned()
                .collect(),
        };

        if qsos.is_empty() {
            self.gui.chrome.status_message =
                Some(tr(key::EXPORT_NO_QSOS_IN_RANGE, self.gui.appearance.language).to_string());
            return;
        }

        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                crate::core::i18n::tr(
                    crate::core::i18n::key::FILE_FILTER_CSV,
                    self.gui.appearance.language,
                ),
                &["csv", "tsv"],
            )
            .add_filter(
                crate::core::i18n::tr(
                    crate::core::i18n::key::FILE_FILTER_ALL,
                    self.gui.appearance.language,
                ),
                &["*"],
            )
            .set_file_name("SPLogbook_export.csv")
            .set_title(crate::core::i18n::tr(
                crate::core::i18n::key::FILE_SAVE_CSV_EXPORT,
                self.gui.appearance.language,
            ))
            .save_file()
        {
            let csv_text = crate::core::csv_export::export_csv(
                &qsos,
                &req.columns,
                req.delimiter,
                req.include_header,
            );
            match std::fs::write(&path, csv_text) {
                Ok(()) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::EXPORT_SUCCESS)
                            .arg("count", qsos.len())
                            .arg("path", path.display().to_string())
                            .text(self.gui.appearance.language),
                    );
                }
                Err(e) => {
                    self.gui.chrome.status_message = Some(
                        Msg::new(key::FILE_WRITE_ERROR)
                            .arg("path", path.display().to_string())
                            .arg("err", e.to_string())
                            .text(self.gui.appearance.language),
                    );
                }
            }
        }
    }
}
