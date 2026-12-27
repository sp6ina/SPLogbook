// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Projektant i kolejka drukowania etykiet na karty QSL (Avery A4)

use crate::core::adif::adif_date_part;
use crate::core::database::LogDatabase;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::path::{Path, PathBuf};

/// Kolory fizycznego projektu karty i naklejki QSL.
///
/// W przeciwieństwie do dynamicznego motywu UI aplikacji, projekt wydruku karty QSL
/// i naklejek samoprzylepnych operuje na stałych parametrach poligraficznych (RGB/CMYK)
/// niezależnych od aktualnego profilu ciemnego/jasnego interfejsu.
pub mod qsl_colors {
    use eframe::egui::Color32;

    pub const CALLSIGN_HIGHLIGHT: Color32 = Color32::from_rgb(250, 204, 21);
    pub const CARD_BORDER: Color32 = Color32::from_rgb(100, 116, 139);
    pub const CARD_BG: Color32 = Color32::WHITE;
    pub const CARD_TEXT: Color32 = Color32::BLACK;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelSheetFormat {
    Avery2x7, // 14 etykiet (99.1 x 38.1 mm)
    Avery2x8, // 16 etykiet (99.1 x 33.8 mm)
    Avery3x7, // 21 etykiet (63.5 x 38.1 mm)
    Avery3x8, // 24 etykiety (70.0 x 36.0 mm)
}

pub struct QslDesignerDialog {
    pub is_open: bool,
    pub sheet_format: LabelSheetFormat,
    pub queued_qsos: Vec<QsoRecord>,
    pub status_message: Option<String>,
    // Kalibracja drukarki (marginesy w mm)
    pub margin_left_mm: f32,
    pub margin_top_mm: f32,
    // Reguły masowego wyboru kart do wydruku
    pub only_unprinted: bool,
    pub batch_band: String,
    pub batch_mode: String,
    pub batch_date_from: String,
    pub batch_date_to: String,
    pub batch_limit: usize,
    /// Czy [`Self::status_message`] opisuje błąd.
    pub status_is_error: bool,
    /// Odczyt dziennika albo zapis PDF w tle; okno pracuje dalej.
    job: Option<std::sync::mpsc::Receiver<JobDone>>,
}

/// Wynik pracy w tle.
enum JobDone {
    Queued(Vec<QsoRecord>),
    Saved { pages: usize, path: PathBuf },
    Failed(Msg),
}

/// Wygląd arkusza: siatka etykiet i marginesy.
#[derive(Debug, Clone, Copy)]
struct SheetLayout {
    format: LabelSheetFormat,
    margin_left_mm: f32,
    margin_top_mm: f32,
}

impl Default for QslDesignerDialog {
    fn default() -> Self {
        Self {
            is_open: false,
            sheet_format: LabelSheetFormat::Avery3x8,
            queued_qsos: Vec::new(),
            status_message: None,
            margin_left_mm: 10.0,
            margin_top_mm: 10.0,
            only_unprinted: true,
            batch_band: String::new(),
            batch_mode: String::new(),
            batch_date_from: String::new(),
            batch_date_to: String::new(),
            batch_limit: 48,
            status_is_error: false,
            job: None,
        }
    }
}

impl LabelSheetFormat {
    /// Kolumny i wiersze arkusza.
    fn grid(self) -> (usize, usize) {
        match self {
            Self::Avery3x8 => (3, 8),
            Self::Avery3x7 => (3, 7),
            Self::Avery2x8 => (2, 8),
            Self::Avery2x7 => (2, 7),
        }
    }
}

/// Granica dat z okna jako `RRRRMMDD`: puste pole to brak granicy, a niepełna albo
/// nieistniejąca data jest błędem (`F-MED-16`).
fn date_limit(text: &str) -> Result<Option<String>, Msg> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match adif_date_part(text) {
        Some(date) => Ok(Some(date)),
        None => Err(Msg::new(key::QSL_DATE_INVALID).arg("date", text)),
    }
}

/// Błędy walidacji projektu kart QSL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QslValidationError {
    QueueEmpty,
    MissingCallsign,
}

impl QslValidationError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::QueueEmpty => Msg::new(key::QSL_QUEUE_EMPTY),
            Self::MissingCallsign => Msg::new(key::QSL_MISSING_CALLSIGN),
        }
    }
}

impl std::fmt::Display for QslValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueueEmpty => write!(f, "QSO queue is empty"),
            Self::MissingCallsign => write!(f, "Station callsign is missing"),
        }
    }
}

impl std::error::Error for QslValidationError {}

impl QslDesignerDialog {
    /// Kolejka kart z dziennika według reguł, czytana w tle z puli RO `DbHandle` (`10B.1b`,
    /// `C-07`; `F-MED-16`). `v1.5.0` #5: dziennik strumieniowo, w pamięci tylko karty z kolejki.
    pub fn queue_by_rules(
        &mut self,
        ctx: &egui::Context,
        db: &crate::core::database::DbHandle,
        lang: Language,
        journal_id: &str,
    ) {
        let limits = date_limit(&self.batch_date_from)
            .and_then(|from| Ok((from, date_limit(&self.batch_date_to)?)));
        let (from, to) = match limits {
            Ok(limits) => limits,
            Err(problem) => return self.say(problem.text(lang), true),
        };
        let band = self.batch_band.trim().to_uppercase();
        let mode = self.batch_mode.trim().to_uppercase();
        let only_unprinted = self.only_unprinted;
        let limit = if self.batch_limit == 0 {
            48
        } else {
            self.batch_limit
        };
        let keep = move |q: &QsoRecord| {
            if only_unprinted && q.qsl_sent != "N" && q.qsl_sent != "R" {
                return false;
            }
            if !band.is_empty() && q.band.to_uppercase() != band {
                return false;
            }
            if !mode.is_empty() && q.mode.to_uppercase() != mode {
                return false;
            }
            if from.is_none() && to.is_none() {
                return true;
            }
            // Dziennik może mieć daty z kreskami i bez; QSO bez czytelnej daty nie spełnia
            // żadnej granicy.
            adif_date_part(&q.qso_date).is_some_and(|date| {
                from.as_ref().is_none_or(|from| &date >= from)
                    && to.as_ref().is_none_or(|to| &date <= to)
            })
        };
        let (db, journal) = (db.clone(), journal_id.to_string());
        self.start(ctx, move || {
            let read = db.read_blocking(move |db: &LogDatabase| {
                let mut queued = Vec::new();
                db.for_each_qso_for_journal(&journal, false, |q| {
                    if queued.len() >= limit {
                        return std::ops::ControlFlow::Break(());
                    }
                    if keep(&q) {
                        queued.push(q);
                    }
                    std::ops::ControlFlow::Continue(())
                })?;
                Ok(queued)
            });
            match read {
                Ok(queued) => JobDone::Queued(queued),
                Err(e) => {
                    log::warn!("QSL queue could not read the log: {e}");
                    let problem = Msg::new(key::EXPORT_ERR_READ_LOG);
                    JobDone::Failed(problem.arg("err", e.to_string()))
                }
            }
        });
    }

    fn say(&mut self, text: String, is_error: bool) {
        self.status_message = Some(text);
        self.status_is_error = is_error;
    }

    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> JobDone + Send + 'static) {
        let (done, job) = std::sync::mpsc::channel();
        self.job = Some(job);
        self.status_message = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = done.send(work());
            ctx.request_repaint();
        });
    }

    /// Odbiera wynik pracy w tle. Praca przerwana paniką też ją kończy.
    fn collect(&mut self, lang: Language) {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.job else { return };
        let done = match job.try_recv() {
            Err(TryRecvError::Empty) => return,
            done => done.ok(),
        };
        self.job = None;
        match done {
            Some(JobDone::Queued(queued)) => {
                let count = queued.len();
                self.queued_qsos = queued;
                let text = Msg::new(key::QSL_ADDED_TO_QUEUE).arg("count", count);
                self.say(text.text(lang), false);
            }
            Some(JobDone::Saved { pages, path }) => {
                let text = Msg::new(key::QSL_PDF_SAVED).arg("pages", pages);
                self.say(text.arg("path", path.display()).text(lang), false);
                let _ = open::that(&path);
            }
            Some(JobDone::Failed(problem)) => self.say(problem.text(lang), true),
            None => {
                let problem = Msg::new(key::EXPORT_ERR_SAVE_PDF).arg("err", "-");
                self.say(problem.text(lang), true);
            }
        }
    }

    /// Tworzy i zapisuje arkusz PDF w tle; plik powstaje cały albo wcale.
    fn save_pdf(&mut self, ctx: &egui::Context, path: PathBuf, my_callsign: &str) {
        let layout = SheetLayout {
            format: self.sheet_format,
            margin_left_mm: self.margin_left_mm,
            margin_top_mm: self.margin_top_mm,
        };
        let (qsos, call) = (self.queued_qsos.clone(), my_callsign.to_string());
        self.start(ctx, move || write_sheet(&path, &qsos, layout, &call));
    }

    /// Walidacja przed generacją PDF. Zwraca błąd, jeśli nie można drukować.
    fn validate(&self, my_callsign: &str) -> Result<(), QslValidationError> {
        if self.queued_qsos.is_empty() {
            return Err(QslValidationError::QueueEmpty);
        }
        if my_callsign.trim().is_empty() {
            return Err(QslValidationError::MissingCallsign);
        }
        Ok(())
    }

    /// Rysuje okno; baza jest czytana tylko na czas dodawania kart z bazy (pula RO
    /// `DbHandle`), nie podczas rysowania ani systemowego okna zapisu PDF (H-12).
    pub fn render(
        &mut self,
        ctx: &egui::Context,
        db: &crate::core::database::DbHandle,
        my_callsign: &str,
        lang: Language,
        journal_id: &str,
    ) {
        if !self.is_open {
            return;
        }

        self.collect(lang);
        let mut open = self.is_open;
        let mut close_requested = false;
        egui::Window::new(tr(key::QSL_DESIGNER_WINDOW_TITLE, lang))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(620.0)
            .show(ctx, |ui| {
                let palette = ui.palette();
                ui.heading(tr(key::QSL_DESIGNER_HEADING, lang));
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label(tr(key::QSL_SHEET_FORMAT, lang));
                    egui::ComboBox::from_id_salt("sheet_fmt_combo")
                        .selected_text(sheet_label(self.sheet_format, lang))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.sheet_format,
                                LabelSheetFormat::Avery3x8,
                                sheet_label(LabelSheetFormat::Avery3x8, lang),
                            );
                            ui.selectable_value(
                                &mut self.sheet_format,
                                LabelSheetFormat::Avery3x7,
                                sheet_label(LabelSheetFormat::Avery3x7, lang),
                            );
                            ui.selectable_value(
                                &mut self.sheet_format,
                                LabelSheetFormat::Avery2x8,
                                sheet_label(LabelSheetFormat::Avery2x8, lang),
                            );
                            ui.selectable_value(
                                &mut self.sheet_format,
                                LabelSheetFormat::Avery2x7,
                                sheet_label(LabelSheetFormat::Avery2x7, lang),
                            );
                        });
                });

                let idle = self.job.is_none();
                ui.horizontal(|ui| {
                    let add = egui::Button::new(tr(key::QSL_ADD_FROM_DB_RULES, lang));
                    if ui.add_enabled(idle, add).clicked() {
                        self.queue_by_rules(ctx, db, lang, journal_id);
                    }
                    let clear = egui::Button::new(tr(key::QSL_CLEAR_QUEUE, lang));
                    if ui.add_enabled(idle, clear).clicked() {
                        self.queued_qsos.clear();
                        self.say(tr(key::QSL_QUEUE_CLEARED, lang).to_string(), false);
                    }
                });

                // Reguły masowego wyboru kart do wydruku
                ui.separator();
                ui.collapsing(tr(key::QSL_SELECTION_RULES, lang), |ui| {
                    ui.checkbox(
                        &mut self.only_unprinted,
                        tr(key::QSL_ONLY_UNCONFIRMED, lang),
                    );
                    ui.horizontal(|ui| {
                        ui.label(tr(key::QSL_BAND_LABEL, lang));
                        ui.text_edit_singleline(&mut self.batch_band);
                        ui.label(tr(key::QSL_MODE_LABEL, lang));
                        ui.text_edit_singleline(&mut self.batch_mode);
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(key::QSL_DATE_FROM, lang));
                        ui.text_edit_singleline(&mut self.batch_date_from);
                        ui.label(tr(key::QSL_DATE_TO, lang));
                        ui.text_edit_singleline(&mut self.batch_date_to);
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(key::QSL_LIMIT_LABEL, lang));
                        ui.add(egui::DragValue::new(&mut self.batch_limit).range(1..=1000));
                        ui.label(tr(key::QSL_DEFAULT_LIMIT_HINT, lang));
                    });
                });

                // Kalibracja drukarki
                ui.separator();
                ui.collapsing(
                    format!("🖶 {}", tr(key::QSL_PRINT_CALIBRATION, lang)),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSL_MARGIN_LEFT, lang));
                            ui.add(egui::Slider::new(&mut self.margin_left_mm, 0.0..=30.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label(tr(key::QSL_MARGIN_TOP, lang));
                            ui.add(egui::Slider::new(&mut self.margin_top_mm, 0.0..=30.0));
                        });
                        ui.label(
                            egui::RichText::new(tr(key::QSL_MARGINS_HINT, lang))
                                .small()
                                .color(palette.text_muted),
                        );
                    },
                );

                if self.job.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr(key::QSL_WORKING, lang));
                    });
                } else if let Some(ref msg) = self.status_message {
                    let text = if self.status_is_error {
                        egui::RichText::new(format!("⚠ {msg}")).color(palette.danger)
                    } else {
                        egui::RichText::new(msg).color(palette.accent)
                    };
                    ui.label(text);
                }

                ui.separator();
                ui.label(
                    egui::RichText::new(
                        Msg::new(key::QSL_QUEUE_COUNT_HEADING)
                            .arg("count", self.queued_qsos.len())
                            .text(lang),
                    )
                    .strong(),
                );

                let (cols, rows_per_page) = self.sheet_format.grid();

                // Podgląd siatki etykiet
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        let total_cells = cols * rows_per_page;
                        egui::Grid::new("qsl_sheet_grid")
                            .num_columns(cols)
                            .spacing([10.0, 8.0])
                            .show(ui, |ui| {
                                for i in 0..total_cells {
                                    ui.group(|ui| {
                                        ui.set_min_size(egui::vec2(160.0, 70.0));
                                        if i < self.queued_qsos.len() {
                                            let qso = &self.queued_qsos[i];
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "TO: {}",
                                                    qso.callsign
                                                ))
                                                .strong()
                                                .color(qsl_colors::CALLSIGN_HIGHLIGHT),
                                            );
                                            ui.label(format!(
                                                "CFM QSO: {} {}",
                                                qso.qso_date, qso.time_on
                                            ));
                                            ui.label(format!(
                                                "{} | {} | RST {}",
                                                qso.band, qso.mode, qso.rst_sent
                                            ));
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "TNX QSL PSE! de {my_callsign}"
                                                ))
                                                .small()
                                                .italics(),
                                            );
                                        } else {
                                            ui.label(
                                                egui::RichText::new(
                                                    Msg::new(key::QSL_EMPTY_SLOT)
                                                        .arg("n", i + 1)
                                                        .text(lang),
                                                )
                                                .color(palette.text_muted),
                                            );
                                        }
                                    });
                                    if (i + 1) % cols == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    let save = egui::Button::new(tr(key::QSL_EXPORT_PDF_BTN, lang));
                    if ui.add_enabled(self.job.is_none(), save).clicked() {
                        if let Err(err) = self.validate(my_callsign) {
                            self.say(err.msg().text(lang), true);
                            return;
                        }
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("PDF Document", &["pdf"])
                            .set_file_name("qsl_labels_sheet.pdf")
                            .save_file()
                        {
                            self.save_pdf(ctx, path, my_callsign);
                        }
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

/// Zapisuje arkusz do pliku: plik tymczasowy i podmiana.
fn write_sheet(path: &Path, qsos: &[QsoRecord], layout: SheetLayout, my_call: &str) -> JobDone {
    let (bytes, pages) = sheet_pdf(qsos, layout, my_call);
    match crate::gui::app::app_files::write_file_atomic(path, &bytes) {
        Ok(()) => JobDone::Saved {
            pages,
            path: path.to_path_buf(),
        },
        Err(e) => {
            log::warn!("Failed to write QSL PDF: {e}");
            JobDone::Failed(Msg::new(key::EXPORT_ERR_SAVE_PDF).arg("err", e))
        }
    }
}

/// Arkusz A4 z etykietami: treść pliku i liczba stron.
fn sheet_pdf(qsos: &[QsoRecord], layout: SheetLayout, my_call: &str) -> (Vec<u8>, usize) {
    use crate::gui::app::app_export::{embed_unicode_font, pdf_text_ops};
    use printpdf::{Mm, Op, PdfDocument, PdfPage, PdfSaveOptions};

    let (cols, rows) = layout.format.grid();
    let (left, top) = (layout.margin_left_mm, layout.margin_top_mm);
    let col_w_mm = (210.0 - 2.0 * left) / (cols as f32);
    let row_h_mm = (297.0 - 2.0 * top) / (rows as f32);
    let mut doc = PdfDocument::new("QSL Labels Sheet");
    let font = embed_unicode_font(&mut doc);
    for page in qsos.chunks(cols * rows) {
        let mut ops: Vec<Op> = Vec::new();
        for (i, qso) in page.iter().enumerate() {
            let x_mm = left + ((i % cols) as f32) * col_w_mm + 2.0;
            let y_mm = 297.0 - top - ((i / cols) as f32) * row_h_mm;
            let report = format!("{} | {} | RST {}", qso.band, qso.mode, qso.rst_sent);
            for (text, size, down, bold) in [
                (format!("TO: {}", qso.callsign), 11.0, 5.0, true),
                (
                    format!("QSO: {} {}", qso.qso_date, qso.time_on),
                    9.0,
                    11.0,
                    false,
                ),
                (report, 9.0, 17.0, false),
                (format!("TNX QSL! 73 de {my_call}"), 8.0, 23.0, false),
            ] {
                ops.extend(pdf_text_ops(text, size, x_mm, y_mm - down, bold, &font));
            }
        }
        doc.pages.push(PdfPage::new(Mm(210.0), Mm(297.0), ops));
    }
    let bytes = doc.save(&PdfSaveOptions::default(), &mut Vec::new());
    (bytes, doc.pages.len())
}

/// Nazwa arkusza etykiet w języku interfejsu.
fn sheet_label(format: LabelSheetFormat, lang: crate::core::i18n::Language) -> String {
    let (layout, count, size) = match format {
        LabelSheetFormat::Avery3x8 => ("3x8", 24, "70×36 mm"),
        LabelSheetFormat::Avery3x7 => ("3x7", 21, "63.5×38.1 mm"),
        LabelSheetFormat::Avery2x8 => ("2x8", 16, "99.1×33.8 mm"),
        LabelSheetFormat::Avery2x7 => ("2x7", 14, "99.1×38.1 mm"),
    };
    Msg::new(key::QSL_SHEET_LABEL)
        .arg("layout", layout)
        .arg("count", count)
        .arg("size", size)
        .text(lang)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::database::DbHandle;
    use std::time::Duration;

    fn dialog(from: &str, to: &str) -> QslDesignerDialog {
        QslDesignerDialog {
            is_open: true,
            batch_date_from: from.into(),
            batch_date_to: to.into(),
            ..Default::default()
        }
    }

    fn finish(dialog: &mut QslDesignerDialog) {
        for _ in 0..1000 {
            dialog.collect(Language::En);
            if dialog.job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the background work did not finish");
    }

    fn log() -> DbHandle {
        let db = LogDatabase::open_in_memory().unwrap();
        for (call, date) in [
            ("SP1A", "20260930"),
            ("SP2A", "2026-10-01"),
            ("SP3A", "20261015"),
            ("SP4A", "2026-10-31"),
            ("SP5A", "20261101"),
            ("SP6A", ""),
        ] {
            let mut qso = QsoRecord::new(call, "20m", "CW");
            (qso.qso_date, qso.qsl_sent) = (date.into(), "N".into());
            db.insert_qso(&qso).unwrap();
        }
        DbHandle::new(std::sync::Arc::new(std::sync::Mutex::new(db)))
    }

    /// `F-MED-16`: granice i daty z kreskami i bez znaczą to samo; puste pole niczego nie
    /// ogranicza.
    #[test]
    fn v160_5b_label_dates_ignore_the_dashes() {
        let (db, ctx) = (log(), egui::Context::default());
        let queued = |from: &str, to: &str| {
            let mut dialog = dialog(from, to);
            dialog.queue_by_rules(&ctx, &db, Language::En, "DEFAULT");
            assert!(dialog.job.is_some(), "the log is read in the background");
            finish(&mut dialog);
            assert!(!dialog.status_is_error, "{:?}", dialog.status_message);
            let mut calls: Vec<_> = dialog.queued_qsos.into_iter().map(|q| q.callsign).collect();
            calls.sort();
            calls
        };
        for (from, to) in [
            ("20261001", "20261031"),
            ("2026-10-01", "2026-10-31"),
            (" 2026-10-01 ", "20261031"),
        ] {
            assert_eq!(queued(from, to), ["SP2A", "SP3A", "SP4A"], "{from} {to}");
        }
        assert_eq!(queued("2026-10-31", ""), ["SP4A", "SP5A"]);
        assert_eq!(queued("", "20260930"), ["SP1A"]);
        assert_eq!(queued("", "").len(), 6);
    }

    /// `F-MED-16`: niepełna albo nieistniejąca data jest błędem, a kolejka zostaje.
    #[test]
    fn v160_5b_a_wrong_label_date_is_an_error() {
        let (db, ctx) = (log(), egui::Context::default());
        for (from, to) in [
            ("2026", ""),
            ("2026-10", ""),
            ("", "20261032"),
            ("", "2026-02-30"),
            ("01.10.2026", ""),
        ] {
            let mut dialog = dialog(from, to);
            dialog.queued_qsos = vec![QsoRecord::new("SP9A", "20m", "CW")];
            dialog.queue_by_rules(&ctx, &db, Language::En, "DEFAULT");
            assert!(
                dialog.job.is_none() && dialog.status_is_error,
                "{from} {to}"
            );
            let said = dialog.status_message.unwrap();
            assert!(said.contains(from) && said.contains(to), "{said}");
            assert_eq!(dialog.queued_qsos.len(), 1);
        }
    }

    /// `F-MED-16`: arkusz powstaje w tle i trafia do pliku cały albo wcale.
    #[test]
    fn v160_5b_the_label_sheet_is_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        let qsos: Vec<_> = (0..25)
            .map(|n| QsoRecord::new(format!("SP{}A", n % 10), "20m", "CW"))
            .collect();
        let layout = SheetLayout {
            format: LabelSheetFormat::Avery3x8,
            margin_left_mm: 10.0,
            margin_top_mm: 10.0,
        };
        // Druga nazwa poprzedniego arkusza pokazuje, że plik jest podmieniany, a nie nadpisywany:
        // przerwany zapis zostawia poprzedni arkusz.
        let (path, before) = (dir.path().join("labels.pdf"), dir.path().join("before.pdf"));
        std::fs::write(&path, "poprzedni arkusz").unwrap();
        std::fs::hard_link(&path, &before).unwrap();
        let done = write_sheet(&path, &qsos, layout, "SP6INA");
        assert!(matches!(done, JobDone::Saved { pages: 2, .. }));
        assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF"));
        assert_eq!(std::fs::read(&before).unwrap(), b"poprzedni arkusz");

        // Zapis się nie udał: na miejscu docelowym nic się nie zmienia i nic nie zostaje obok.
        let taken = dir.path().join("taken.pdf");
        std::fs::create_dir(&taken).unwrap();
        let done = write_sheet(&taken, &qsos, layout, "SP6INA");
        assert!(matches!(done, JobDone::Failed(_)));
        assert!(taken.is_dir());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
