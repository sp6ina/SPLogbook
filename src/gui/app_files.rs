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
            let log_db = self.services.log_db.clone();
            let journal_id = self.active_journal.id.clone();
            let callsign = self.config.station.callsign.clone();
            let notice_tx = self.runtime.notice_sender();
            std::thread::spawn(move || {
                let qsos = {
                    let db = log_db
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match db.get_all_qsos_for_journal_with_extras(&journal_id) {
                        Ok(list) => list,
                        Err(e) => {
                            notice_tx.send(
                                crate::gui::state::ToastSeverity::Error,
                                Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                            );
                            return;
                        }
                    }
                };
                let count = qsos.len();
                let adif_text = crate::core::adif::export_adif(&qsos, "SPLogbook", &callsign);
                match write_file_atomic(&path, adif_text.as_bytes()) {
                    Ok(()) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::EXPORT_SUCCESS)
                                .arg("count", count)
                                .arg("path", path.display().to_string()),
                        );
                    }
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::FILE_WRITE_ERROR)
                                .arg("path", path.display().to_string())
                                .arg("err", e.to_string()),
                        );
                    }
                }
            });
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
            let log_db = self.services.log_db.clone();
            let journal_id = self.active_journal.id.clone();
            let notice_tx = self.runtime.notice_sender();
            std::thread::spawn(move || {
                let qsos = {
                    let db = log_db
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match db.get_all_qsos_for_journal_with_extras(&journal_id) {
                        Ok(list) => list,
                        Err(e) => {
                            notice_tx.send(
                                crate::gui::state::ToastSeverity::Error,
                                Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                            );
                            return;
                        }
                    }
                };
                let count = qsos.len();
                let adx_text = crate::core::adif::export_adx(&qsos);
                match write_file_atomic(&path, adx_text.as_bytes()) {
                    Ok(()) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::EXPORT_SUCCESS)
                                .arg("count", count)
                                .arg("path", path.display().to_string()),
                        );
                    }
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::FILE_WRITE_ERROR)
                                .arg("path", path.display().to_string())
                                .arg("err", e.to_string()),
                        );
                    }
                }
            });
        }
    }

    pub fn perform_sota_export(&mut self, req: crate::gui::sota_dialog::SotaExportRequest) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!(
                "SOTA_{}_{}.csv",
                req.activator_call,
                req.summit_ref.replace('/', "_")
            ))
            .add_filter("SOTA CSV File", &["csv"])
            .save_file()
        else {
            return;
        };

        let log_db = self.services.log_db.clone();
        let journal_id = self.active_journal.id.clone();
        let notice_tx = self.runtime.notice_sender();
        std::thread::spawn(move || {
            let qsos = {
                let db = log_db
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match db.get_all_qsos_for_journal(&journal_id) {
                    Ok(list) => list,
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                        );
                        return;
                    }
                }
            };
            let filtered: Vec<_> = if req.filter_today_only {
                let now = jiff::Timestamp::now();
                let today = now.strftime("%Y%m%d").to_string();
                let today_dash = now.strftime("%Y-%m-%d").to_string();
                qsos.into_iter()
                    .filter(|q| q.qso_date == today || q.qso_date == today_dash)
                    .collect()
            } else {
                qsos
            };
            match crate::core::sota_export::SotaExporter::export_csv_v2(
                &filtered,
                &req.activator_call,
                &req.summit_ref,
            ) {
                Ok(csv_content) => match write_file_atomic(&path, csv_content.as_bytes()) {
                    Ok(()) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::SOTA_SAVED_QSOS)
                                .arg("count", filtered.len())
                                .arg("path", path.display().to_string()),
                        );
                    }
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::SOTA_ERR_SAVE_FILE).arg("err", e.to_string()),
                        );
                    }
                },
                Err(e) => {
                    notice_tx.send(crate::gui::state::ToastSeverity::Error, e.msg());
                }
            }
        });
    }

    pub fn perform_csv_export(&mut self, req: &CsvExportRequest) {
        let Some(path) = rfd::FileDialog::new()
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
        else {
            return;
        };

        let log_db = self.services.log_db.clone();
        let journal_id = self.active_journal.id.clone();
        let scope = req.scope;
        let columns = req.columns.clone();
        let delimiter = req.delimiter;
        let include_header = req.include_header;
        let search_query = self.log_view.search_query.trim().to_uppercase();
        let drill_filter = self.log_view.drill_filter.clone();
        let selected_ids = self.log_view.selected_qso_ids.clone();
        let notice_tx = self.runtime.notice_sender();

        std::thread::spawn(move || {
            let all_qsos = {
                let db = log_db
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match db.get_all_qsos_for_journal(&journal_id) {
                    Ok(list) => list,
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                        );
                        return;
                    }
                }
            };

            let qsos: Vec<QsoRecord> = match scope {
                CsvExportScope::All => all_qsos,
                CsvExportScope::Filtered => {
                    filter_qsos_for_csv(all_qsos, &search_query, drill_filter.as_ref())
                }
                CsvExportScope::Selected => all_qsos
                    .into_iter()
                    .filter(|q| q.id.is_some_and(|id| selected_ids.contains(&id)))
                    .collect(),
            };

            if qsos.is_empty() {
                notice_tx.send(
                    crate::gui::state::ToastSeverity::Warning,
                    Msg::new(key::EXPORT_NO_QSOS_IN_RANGE),
                );
                return;
            }

            let csv_text =
                crate::core::csv_export::export_csv(&qsos, &columns, delimiter, include_header);
            match write_file_atomic(&path, csv_text.as_bytes()) {
                Ok(()) => {
                    notice_tx.send(
                        crate::gui::state::ToastSeverity::Success,
                        Msg::new(key::EXPORT_SUCCESS)
                            .arg("count", qsos.len())
                            .arg("path", path.display().to_string()),
                    );
                }
                Err(e) => {
                    notice_tx.send(
                        crate::gui::state::ToastSeverity::Error,
                        Msg::new(key::FILE_WRITE_ERROR)
                            .arg("path", path.display().to_string())
                            .arg("err", e.to_string()),
                    );
                }
            }
        });
    }
}

/// Filtruje pełną listę QSO zgodnie z aktywnym zapytaniem wyszukiwania i filtrem drill-down.
pub(crate) fn filter_qsos_for_csv(
    qsos: Vec<QsoRecord>,
    search_query_upper: &str,
    drill: Option<&crate::gui::drill_filter::DrillFilter>,
) -> Vec<QsoRecord> {
    qsos.into_iter()
        .filter(|qso| {
            if let Some(d) = drill
                && !d.matches(qso)
            {
                return false;
            }
            if search_query_upper.is_empty() {
                return true;
            }
            crate::gui::logbook_table::contains_case_insensitive(&qso.callsign, search_query_upper)
                || crate::gui::logbook_table::contains_case_insensitive(
                    &qso.band,
                    search_query_upper,
                )
                || crate::gui::logbook_table::contains_case_insensitive(
                    &qso.mode,
                    search_query_upper,
                )
                || crate::gui::logbook_table::contains_case_insensitive(
                    qso.country.as_deref().unwrap_or(""),
                    search_query_upper,
                )
                || crate::gui::logbook_table::contains_case_insensitive(
                    qso.name.as_deref().unwrap_or(""),
                    search_query_upper,
                )
                || crate::gui::logbook_table::contains_case_insensitive(
                    qso.qth.as_deref().unwrap_or(""),
                    search_query_upper,
                )
                || crate::gui::logbook_table::contains_case_insensitive(
                    qso.gridsquare.as_deref().unwrap_or(""),
                    search_query_upper,
                )
                || crate::gui::logbook_table::contains_case_insensitive(
                    qso.comment.as_deref().unwrap_or(""),
                    search_query_upper,
                )
        })
        .collect()
}

/// Zapisuje plik atomowo: zapis do pliku tymczasowego w tym samym katalogu, `sync_all` i `rename`.
pub(crate) fn write_file_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export");
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_path = parent.join(format!(".{file_name}.tmp.{pid}.{nanos}"));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::drill_filter::DrillFilter;

    #[test]
    fn write_file_atomic_replaces_target_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("export.csv");
        write_file_atomic(&target, b"first").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        write_file_atomic(&target, b"second").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
    }

    #[test]
    fn csv_filtered_scope_applies_search_and_drill_filter() {
        let q1 = QsoRecord {
            callsign: "SP6INA".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            ..Default::default()
        };
        let q2 = QsoRecord {
            callsign: "W1AW".to_string(),
            band: "20m".to_string(),
            mode: "SSB".to_string(),
            ..Default::default()
        };
        let q3 = QsoRecord {
            callsign: "SP6XYZ".to_string(),
            band: "40m".to_string(),
            mode: "CW".to_string(),
            ..Default::default()
        };
        let drill = DrillFilter::Band("20m".to_string());
        let out = filter_qsos_for_csv(vec![q1, q2, q3], "SP6", Some(&drill));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].callsign, "SP6INA");
    }
}
