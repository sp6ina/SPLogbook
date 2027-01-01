// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Zaawansowane okno wyszukiwania i filtrowania łączności z eksportem ADIF

#[cfg(test)]
use crate::core::database::LogDatabase;
use crate::core::database::{AdvancedQsoFilter, DbHandle, ExportStreamError};
use crate::core::i18n::{Language, Msg, key, tr};
#[cfg(test)]
use crate::core::qso::QsoRecord;
use crate::gui::state::runtime::NoticeSender;
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub struct AdvancedFilterDialog {
    pub is_open: bool,
    pub date_from: String,
    pub date_to: String,
    pub selected_bands: Vec<String>,
    pub selected_modes: Vec<String>,
    pub lotw_only: bool,
    pub eqsl_only: bool,
    pub qsl_rcvd_only: bool,
    pub qrz_only: bool,
    pub clublog_only: bool,
    pub call_query: String,
    pub reference_query: String,
    pub is_filtered_active: bool,
    pub filtered_count: usize,
    pub status_message: Option<String>,
    /// Eksport filtra w toku (`10B.1b`, `B-04`): wątek `filter-export` strumieniuje wynik z
    /// puli RO `DbHandle` prosto do pliku (bez `Vec<QsoRecord>` i bez ADIF w pamięci wątku UI),
    /// a wynik zgłasza przez `NoticeSender` — także po zamknięciu okna filtra.
    pub export_running: Arc<AtomicBool>,
}

/// Wynik eksportu filtra jako powiadomienie (M-01: błąd zapisu i odczytu jest zgłaszany).
fn report_filtered_export(
    notice: &NoticeSender,
    path: &std::path::Path,
    written: crate::core::database::DbResult<Result<Option<usize>, ExportStreamError>>,
) {
    use crate::gui::state::ToastSeverity;
    let path_text = path.display().to_string();
    match written {
        Ok(Ok(Some(_))) => notice.send(
            ToastSeverity::Success,
            Msg::new(key::FILTER_EXPORT_SUCCESS).arg("path", path_text),
        ),
        Ok(Ok(None)) => notice.send(ToastSeverity::Info, Msg::new(key::FILTER_NO_QSOS_TO_EXPORT)),
        Ok(Err(ExportStreamError::Io(e))) => notice.send(
            ToastSeverity::Error,
            Msg::new(key::FILE_WRITE_ERROR)
                .arg("path", path_text)
                .arg("err", e.to_string()),
        ),
        Ok(Err(e)) => notice.send(
            ToastSeverity::Error,
            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
        ),
        Err(e) => notice.send(
            ToastSeverity::Error,
            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
        ),
    }
}

impl AdvancedFilterDialog {
    pub fn build_filter(&self, journal_id: Option<&str>) -> AdvancedQsoFilter {
        AdvancedQsoFilter {
            date_from: if self.date_from.is_empty() {
                None
            } else {
                Some(self.date_from.clone())
            },
            date_to: if self.date_to.is_empty() {
                None
            } else {
                Some(self.date_to.clone())
            },
            bands: self.selected_bands.clone(),
            modes: self.selected_modes.clone(),
            lotw_confirmed: if self.lotw_only { Some(true) } else { None },
            eqsl_confirmed: if self.eqsl_only { Some(true) } else { None },
            qsl_rcvd: if self.qsl_rcvd_only { Some(true) } else { None },
            qrz_confirmed: self.qrz_only.then_some(true),
            clublog_match: self.clublog_only.then_some(true),
            callsign_query: if self.call_query.is_empty() {
                None
            } else {
                Some(self.call_query.clone())
            },
            reference_query: (!self.reference_query.trim().is_empty())
                .then(|| self.reference_query.trim().to_string()),
            journal_id: journal_id.map(std::string::ToString::to_string),
        }
    }

    /// Wynik zastosowania filtra (liczba dopasowań albo błąd zapytania).
    pub fn report_filter_result(
        &mut self,
        result: &Result<usize, crate::core::database::DbError>,
        lang: Language,
    ) {
        match result {
            Ok(count) => {
                self.filtered_count = *count;
                self.is_filtered_active = true;
                self.status_message = Some(
                    Msg::new(key::FILTER_MATCHES_FOUND)
                        .arg("count", self.filtered_count)
                        .text(lang),
                );
            }
            Err(e) => {
                log::warn!("Advanced filter query failed: {e}");
                self.status_message =
                    Some(Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e).text(lang));
            }
        }
    }

    /// Czy eksport filtra trwa (spinner, zablokowany przycisk).
    #[must_use]
    pub fn export_in_progress(&self) -> bool {
        self.export_running.load(Ordering::Acquire)
    }

    /// Eksport wyniku `filter` do `path` w tle (`10B.1b`, `B-04`): pula RO `DbHandle`,
    /// zapis strumieniowy do pliku tymczasowego i atomowe `rename` — plik powstaje tylko dla
    /// niepustego wyniku. Wynik idzie przez `notice` (wątek UI nie czeka i nie odbiera
    /// rekordów). Zamknięty uchwyt (`on_exit`) albo podmiana pliku (`SwapGuard`) kończą
    /// eksport od razu błędem. Zwraca uchwyt wątku (testy) albo `None`, gdy eksport już trwa.
    pub fn start_export(
        &mut self,
        db: &DbHandle,
        filter: AdvancedQsoFilter,
        path: std::path::PathBuf,
        notice: NoticeSender,
    ) -> Option<std::thread::JoinHandle<()>> {
        if self.export_running.swap(true, Ordering::AcqRel) {
            return None;
        }
        let running = Arc::clone(&self.export_running);
        let db = db.clone();
        let spawned = std::thread::Builder::new()
            .name("filter-export".to_string())
            .spawn(move || {
                let target = path.clone();
                let (reader, journal) = (db.clone(), filter.journal_id.clone());
                let written = reader.read_blocking(move |db| {
                    Ok(crate::gui::app::app_files::write_file_atomic_if(
                        &target,
                        |w| db.export_filtered_adif(&filter, w),
                        |count| *count > 0,
                    ))
                });
                let saved = matches!(&written, Ok(Ok(Some(_))));
                report_filtered_export(&notice, &path, written);
                if let Some(journal) = journal.filter(|_| saved) {
                    crate::gui::app::app_open_calls::warn_after_export(&notice, &db, &journal);
                }
                running.store(false, Ordering::Release);
            });
        match spawned {
            Ok(handle) => Some(handle),
            Err(e) => {
                log::error!("the filter export worker could not start: {e}");
                self.export_running.store(false, Ordering::Release);
                None
            }
        }
    }

    /// Rysuje okno; zapytania idą przez `DbHandle` — nic nie blokuje bazy podczas rysowania
    /// ani systemowego okna wyboru pliku (H-12, `v1.5.0` #7).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        ctx: &egui::Context,
        db: &DbHandle,
        notice: &NoticeSender,
        active_journal_id: Option<&str>,
        lang: Language,
        on_filter_applied: &mut dyn FnMut(AdvancedQsoFilter),
        on_filter_cleared: &mut dyn FnMut(),
    ) {
        if !self.is_open {
            return;
        }

        let mut open = self.is_open;
        let mut close_requested = false;
        egui::Window::new(tr(key::FILTER_DIALOG_TITLE, lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.heading(tr(key::FILTER_CRITERIA_HEADING, lang));
                ui.separator();

                egui::Grid::new("filter_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(tr(key::FILTER_DATE_FROM, lang));
                        ui.text_edit_singleline(&mut self.date_from);
                        ui.end_row();

                        ui.label(tr(key::FILTER_DATE_TO, lang));
                        ui.text_edit_singleline(&mut self.date_to);
                        ui.end_row();

                        ui.label(tr(key::FILTER_CALL_QUERY, lang));
                        ui.text_edit_singleline(&mut self.call_query);
                        ui.end_row();

                        let label = ui.label(tr(key::FILTER_REFERENCE_QUERY, lang));
                        let field = ui.text_edit_singleline(&mut self.reference_query);
                        crate::gui::a11y::labelled(field, &label);
                        ui.end_row();
                    });

                ui.add_space(8.0);
                ui.label(egui::RichText::new(tr(key::FILTER_BANDS_SELECTION, lang)).strong());
                let bands = [
                    "160m", "80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "2m",
                    "70cm",
                ];
                ui.horizontal_wrapped(|ui| {
                    for band in &bands {
                        let mut is_sel = self.selected_bands.contains(&band.to_string());
                        if ui.checkbox(&mut is_sel, *band).changed() {
                            if is_sel {
                                self.selected_bands.push(band.to_string());
                            } else {
                                self.selected_bands.retain(|x| x != *band);
                            }
                        }
                    }
                    if ui.button(tr(key::FILTER_ALL_BTN, lang)).clicked() {
                        self.selected_bands.clear();
                    }
                });

                ui.add_space(8.0);
                ui.label(egui::RichText::new(tr(key::FILTER_MODES_SELECTION, lang)).strong());
                let modes = ["CW", "SSB", "FT8", "FT4", "RTTY", "PSK", "FM", "AM"];
                ui.horizontal_wrapped(|ui| {
                    for mode in &modes {
                        let mut is_sel = self.selected_modes.contains(&mode.to_string());
                        if ui.checkbox(&mut is_sel, *mode).changed() {
                            if is_sel {
                                self.selected_modes.push(mode.to_string());
                            } else {
                                self.selected_modes.retain(|x| x != *mode);
                            }
                        }
                    }
                    if ui.button(tr(key::FILTER_ALL_BTN, lang)).clicked() {
                        self.selected_modes.clear();
                    }
                });

                ui.add_space(8.0);
                ui.label(egui::RichText::new(tr(key::FILTER_QSL_STATUS_HEADING, lang)).strong());
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.lotw_only, tr(key::FILTER_LOTW_ONLY, lang));
                    ui.checkbox(&mut self.eqsl_only, tr(key::FILTER_EQSL_ONLY, lang));
                    ui.checkbox(&mut self.qsl_rcvd_only, tr(key::FILTER_PAPER_ONLY, lang));
                    ui.checkbox(&mut self.qrz_only, tr(key::FILTER_QRZ_ONLY, lang));
                    ui.checkbox(&mut self.clublog_only, tr(key::CLUBLOG_FILTER, lang));
                });

                ui.separator();

                if let Some(ref msg) = self.status_message {
                    ui.label(egui::RichText::new(msg).color(palette.info));
                }

                ui.horizontal(|ui| {
                    if ui
                        .button(format!("🔎 {}", tr(key::FILTER_APPLY_BTN, lang)))
                        .clicked()
                    {
                        // `v1.5.0` #5 (O6): filtr liczy silnik widoku na `LogIndex`; wynik
                        // (liczbę dopasowań) podaje `report_filter_result`.
                        on_filter_applied(self.build_filter(active_journal_id));
                    }

                    if ui
                        .button(format!("❌ {}", tr(key::FILTER_CLEAR_BTN, lang)))
                        .clicked()
                    {
                        self.date_from.clear();
                        self.date_to.clear();
                        self.selected_bands.clear();
                        self.selected_modes.clear();
                        self.lotw_only = false;
                        self.eqsl_only = false;
                        self.qsl_rcvd_only = false;
                        self.qrz_only = false;
                        self.clublog_only = false;
                        self.call_query.clear();
                        self.reference_query.clear();
                        self.is_filtered_active = false;
                        self.status_message = Some(tr(key::FILTER_RESET_MSG, lang).to_string());
                        on_filter_cleared();
                    }

                    if ui
                        .add_enabled(
                            !self.export_in_progress(),
                            egui::Button::new(format!(
                                "📤 {}",
                                tr(key::FILTER_EXPORT_ADIF_BTN, lang)
                            )),
                        )
                        .clicked()
                    {
                        // B-04: ścieżka przed startem zadania (jak eksport dziennika); nic nie
                        // trzyma bazy w czasie systemowego okna wyboru pliku (H-12).
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter(tr(key::FILE_FILTER_ADIF, lang), &["adi", "adif"])
                            .set_file_name("SPLogbook-filtered.adi")
                            .save_file()
                        {
                            let filter = self.build_filter(active_journal_id);
                            self.start_export(db, filter, path, notice.clone());
                        }
                    }
                    if self.export_in_progress() {
                        ui.spinner();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                            close_requested = true;
                        }
                    });
                });
            });

        if close_requested {
            open = false;
        }
        self.is_open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::state::ToastSeverity;
    use crate::gui::state::runtime::BackgroundNotice;
    use std::sync::Mutex;

    fn export_db() -> DbHandle {
        let db = LogDatabase::open_in_memory().expect("db");
        for (call, band, pga) in [
            ("W1AW", "20m", None),
            ("K1ABC", "40m", None),
            ("DL1XYZ", "20m", Some("WR01")),
        ] {
            let mut q = QsoRecord::new(call, band, "CW");
            q.qso_date = "20260601".to_string();
            q.time_on = "120000".to_string();
            q.pga_ref = pga.map(str::to_string);
            if call == "W1AW" {
                q.extra_fields = vec![("APP_TEST_FOO".to_string(), "bar".to_string())];
            }
            db.insert_qso(&q).expect("insert");
        }
        DbHandle::new(Arc::new(Mutex::new(db)))
    }

    fn run_export(
        dialog: &mut AdvancedFilterDialog,
        handle: &DbHandle,
        filter: AdvancedQsoFilter,
        path: std::path::PathBuf,
    ) -> BackgroundNotice {
        let (notice, rx) = NoticeSender::for_tests();
        let worker = dialog
            .start_export(handle, filter, path, notice)
            .expect("worker started");
        worker.join().expect("worker");
        assert!(!dialog.export_in_progress(), "the flag is cleared");
        rx.try_recv().expect("one notice")
    }

    /// M-01 + `10B.1b` (`B-04`): eksport filtra strumieniowo z puli RO — bajt w bajt jak
    /// `export_adif(search_qsos_for_export(filter))` (także `USERDEF` i `qso_extra`), a błąd
    /// zapisu pliku jest zgłaszany.
    #[test]
    fn m01_filtered_export_keeps_extra_fields_and_reports_write_errors() {
        let handle = export_db();
        let filter = AdvancedFilterDialog::default().build_filter(Some("DEFAULT"));
        let expected = {
            let f = filter.clone();
            let qsos = handle
                .read_blocking(move |db| db.search_qsos_for_export(&f))
                .expect("filtered");
            crate::core::adif::export_adif(&qsos)
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("filtered.adi");
        let mut dialog = AdvancedFilterDialog::default();
        let notice = run_export(&mut dialog, &handle, filter.clone(), path.clone());
        assert_eq!(notice.severity, ToastSeverity::Success, "{notice:?}");
        let text = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(text, expected, "streamed bytes equal the old export");
        assert!(text.contains("<APP_TEST_FOO:3>bar"), "{text}");
        assert!(text.contains("PGA_REF"), "{text}");

        for bad in [
            dir.path().to_path_buf(),
            dir.path().join("missing").join("f.adi"),
        ] {
            let notice = run_export(&mut dialog, &handle, filter.clone(), bad.clone());
            assert_eq!(notice.severity, ToastSeverity::Error, "{notice:?}");
            let text = notice.msg.text(Language::En);
            assert!(
                text.contains(&bad.display().to_string()),
                "a write error names the file: {text}"
            );
        }
    }

    /// `10B.1b` (`B-04`): eksport w wątku `filter-export` nie oddaje rekordów do wątku UI —
    /// plik powstaje w tle (tylko dla niepustego wyniku), wynik idzie przez `NoticeSender`
    /// niezależnie od okna filtra, a zamknięty uchwyt kończy eksport błędem bez pliku.
    #[test]
    fn v150_filtered_export_streams_to_a_file_in_the_background() {
        let handle = export_db();
        let dir = tempfile::tempdir().expect("tempdir");
        let mut dialog = AdvancedFilterDialog {
            selected_bands: vec!["20m".to_string()],
            ..AdvancedFilterDialog::default()
        };
        let filter = dialog.build_filter(Some("DEFAULT"));
        dialog.is_open = false;
        let path = dir.path().join("20m.adi");
        let notice = run_export(&mut dialog, &handle, filter.clone(), path.clone());
        assert_eq!(notice.severity, ToastSeverity::Success);
        let calls: Vec<String> =
            crate::core::adif::parse_adif(&std::fs::read_to_string(&path).unwrap())
                .into_iter()
                .map(|q| q.callsign)
                .collect();
        assert_eq!(calls, ["DL1XYZ", "W1AW"]);

        let empty = AdvancedFilterDialog {
            call_query: "NOBODY".to_string(),
            ..AdvancedFilterDialog::default()
        }
        .build_filter(Some("DEFAULT"));
        let none = dir.path().join("none.adi");
        let notice = run_export(&mut dialog, &handle, empty, none.clone());
        assert_eq!(notice.severity, ToastSeverity::Info);
        assert_eq!(notice.msg, Msg::new(key::FILTER_NO_QSOS_TO_EXPORT));
        assert!(!none.exists(), "no file for an empty result");

        assert!(handle.shutdown(std::time::Duration::from_secs(5)));
        let closed = dir.path().join("closed.adi");
        let notice = run_export(&mut dialog, &handle, filter, closed.clone());
        assert_eq!(notice.severity, ToastSeverity::Error);
        assert!(
            notice.msg.text(Language::En).contains("closed"),
            "{notice:?}"
        );
        assert!(!closed.exists());
    }
}
