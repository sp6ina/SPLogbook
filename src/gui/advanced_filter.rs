// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Zaawansowane okno wyszukiwania i filtrowania łączności z eksportem ADIF

use crate::core::adif::export_adif;
#[cfg(test)]
use crate::core::database::LogDatabase;
use crate::core::database::{AdvancedQsoFilter, DbError, DbHandle, DbResult};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::fs::File;
use std::io::Write;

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
    pub call_query: String,
    pub is_filtered_active: bool,
    pub filtered_count: usize,
    pub status_message: Option<String>,
    /// Eksport filtra w toku (`v1.5.0` #7, O12): zapytanie przez pulę RO `DbHandle` w wątku
    /// w tle; wynik odbiera wątek UI w kolejnej klatce.
    pub export_pending: Option<std::sync::mpsc::Receiver<DbResult<Vec<QsoRecord>>>>,
}

/// Zapisuje eksport ADIF do pliku; błąd utworzenia, zapisu i utrwalenia pliku wraca do
/// wywołującego (M-01).
pub fn write_adif_file(
    path: &std::path::Path,
    qsos: &[QsoRecord],
    author_call: &str,
) -> std::io::Result<()> {
    let content = export_adif(qsos, "SPLogbook", author_call);
    let mut file = File::create(path)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()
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
            callsign_query: if self.call_query.is_empty() {
                None
            } else {
                Some(self.call_query.clone())
            },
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

    /// Uruchamia zapytanie eksportu w tle (pula RO `DbHandle`, wątek UI nie czeka). Po
    /// zamknięciu uchwytu (`on_exit`) albo w czasie podmiany pliku (`SwapGuard`) zapytanie
    /// kończy się od razu błędem `Closed`/`Suspended`.
    pub fn start_export(&mut self, db: &DbHandle, filter: AdvancedQsoFilter, ctx: egui::Context) {
        if self.export_pending.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let db = db.clone();
        let spawned = std::thread::Builder::new()
            .name("filter-export".to_string())
            .spawn(move || {
                let result = db.read_blocking(move |db| db.search_qsos_for_export(&filter));
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.export_pending = Some(rx),
            Err(e) => log::error!("the filter export worker could not start: {e}"),
        }
    }

    /// Wynik eksportu, jeśli już jest (zerwany kanał = uchwyt zamknięty).
    pub fn take_export(&mut self) -> Option<DbResult<Vec<QsoRecord>>> {
        let result = match self.export_pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(DbError::Closed),
        };
        self.export_pending = None;
        Some(result)
    }

    /// Rysuje okno; zapytania idą przez `DbHandle` — nic nie blokuje bazy podczas rysowania
    /// ani systemowego okna wyboru pliku (H-12, `v1.5.0` #7).
    pub fn render(
        &mut self,
        ctx: &egui::Context,
        db: &DbHandle,
        active_journal_id: Option<&str>,
        my_callsign: &str,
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
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.lotw_only, tr(key::FILTER_LOTW_ONLY, lang));
                    ui.checkbox(&mut self.eqsl_only, tr(key::FILTER_EQSL_ONLY, lang));
                    ui.checkbox(&mut self.qsl_rcvd_only, tr(key::FILTER_PAPER_ONLY, lang));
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
                        self.call_query.clear();
                        self.is_filtered_active = false;
                        self.status_message = Some(tr(key::FILTER_RESET_MSG, lang).to_string());
                        on_filter_cleared();
                    }

                    if ui
                        .add_enabled(
                            self.export_pending.is_none(),
                            egui::Button::new(format!(
                                "📤 {}",
                                tr(key::FILTER_EXPORT_ADIF_BTN, lang)
                            )),
                        )
                        .clicked()
                    {
                        let filter = self.build_filter(active_journal_id);
                        self.start_export(db, filter, ui.ctx().clone());
                    }
                    if self.export_pending.is_some() {
                        ui.spinner();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(key::BTN_CLOSE, lang)).clicked() {
                            close_requested = true;
                        }
                    });
                });
            });

        if let Some(fetched) = self.take_export() {
            self.finish_export(fetched, my_callsign, lang);
        }
        if close_requested {
            open = false;
        }
        self.is_open = open;
    }

    /// Wynik zapytania eksportu: pusty — komunikat; rekordy — okno wyboru pliku i zapis
    /// (M-01: błąd zapisu jest zgłaszany); błąd bazy — komunikat.
    fn finish_export(
        &mut self,
        fetched: DbResult<Vec<QsoRecord>>,
        my_callsign: &str,
        lang: Language,
    ) {
        match fetched {
            Ok(qsos) if qsos.is_empty() => {
                self.status_message = Some(tr(key::FILTER_NO_QSOS_TO_EXPORT, lang).to_string());
            }
            Ok(qsos) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(tr(key::FILE_FILTER_ADIF, lang), &["adi", "adif"])
                    .set_file_name("SPLogbook-filtered.adi")
                    .save_file()
                {
                    let author_call = if my_callsign.trim().is_empty() {
                        "N0CALL"
                    } else {
                        my_callsign
                    };
                    let path_text = path.display().to_string();
                    self.status_message = Some(match write_adif_file(&path, &qsos, author_call) {
                        Ok(()) => Msg::new(key::FILTER_EXPORT_SUCCESS)
                            .arg("path", path_text)
                            .text(lang),
                        Err(e) => Msg::new(key::FILE_WRITE_ERROR)
                            .arg("path", path_text)
                            .arg("err", e.to_string())
                            .text(lang),
                    });
                }
            }
            Err(e) => {
                self.status_message = Some(
                    Msg::new(key::EXPORT_ERR_READ_LOG)
                        .arg("err", e.to_string())
                        .text(lang),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m01_filtered_export_keeps_extra_fields_and_reports_write_errors() {
        let db = LogDatabase::open_in_memory().expect("db");
        let mut q = QsoRecord::new("W1AW", "20m", "CW");
        q.qso_date = "20260601".to_string();
        q.time_on = "120000".to_string();
        q.extra_fields = vec![("APP_TEST_FOO".to_string(), "bar".to_string())];
        db.insert_qso(&q).expect("insert");

        let filter = AdvancedFilterDialog::default().build_filter(Some("DEFAULT"));
        let qsos = db.search_qsos_for_export(&filter).expect("filtered");
        assert_eq!(qsos.len(), 1);
        assert_eq!(
            qsos[0].extra_fields,
            vec![("APP_TEST_FOO".to_string(), "bar".to_string())]
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("filtered.adi");
        write_adif_file(&path, &qsos, "SP6INA").expect("write");
        let text = std::fs::read_to_string(&path).expect("read back");
        assert!(text.contains("<APP_TEST_FOO:3>bar"), "{text}");

        assert!(write_adif_file(dir.path(), &qsos, "SP6INA").is_err());
        let missing = dir.path().join("missing").join("filtered.adi");
        assert!(write_adif_file(&missing, &qsos, "SP6INA").is_err());
    }

    /// `v1.5.0` #7 (O12): eksport filtra czyta przez pulę RO `DbHandle` w tle (bez muteksu
    /// na wątku UI); zamknięty uchwyt kończy zapytanie błędem zamiast blokady.
    #[test]
    fn v150_filtered_export_reads_through_the_db_handle_in_the_background() {
        use std::sync::{Arc, Mutex};
        let db = LogDatabase::open_in_memory().expect("db");
        for (call, band) in [("W1AW", "20m"), ("K1ABC", "40m"), ("DL1XYZ", "20m")] {
            let mut q = QsoRecord::new(call, band, "CW");
            q.qso_date = "20260601".to_string();
            q.time_on = "120000".to_string();
            db.insert_qso(&q).expect("insert");
        }
        let handle = DbHandle::new(Arc::new(Mutex::new(db)));
        let wait = |dialog: &mut AdvancedFilterDialog| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if let Some(result) = dialog.take_export() {
                    return result;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "export never finished"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let mut dialog = AdvancedFilterDialog {
            selected_bands: vec!["20m".to_string()],
            ..AdvancedFilterDialog::default()
        };
        let filter = dialog.build_filter(Some("DEFAULT"));
        dialog.start_export(&handle, filter.clone(), egui::Context::default());
        assert!(dialog.export_pending.is_some());
        let rows = wait(&mut dialog).expect("export rows");
        let mut calls: Vec<&str> = rows.iter().map(|q| q.callsign.as_str()).collect();
        calls.sort_unstable();
        assert_eq!(calls, ["DL1XYZ", "W1AW"]);
        assert!(dialog.export_pending.is_none());

        assert!(handle.shutdown(std::time::Duration::from_secs(5)));
        dialog.start_export(&handle, filter, egui::Context::default());
        assert!(matches!(wait(&mut dialog), Err(DbError::Closed)));
    }
}
