// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

// Eksport logu (Cabrillo, PDF, GPX).
use super::*;
use crate::core::i18n::{Msg, key, tr};

/// Osadzona czcionka TrueType z zasobów `egui::FontDefinitions::default()` (obsługa polskich
/// i europejskich diakrytyków oraz cyrylicy w PDF bez dodatkowych plików w repozytorium).
pub struct PdfUnicodeFont {
    pub font_id: Option<printpdf::FontId>,
    pub font_name: &'static str,
}

/// Próbuje osadzić w dokumencie PDF czcionkę TrueType z wkompilowanych zasobów `egui`
/// (`Ubuntu-Light`, następnie `Hack`), z awaryjnym fallbackiem na czcionkę systemową.
pub fn embed_unicode_font(doc: &mut printpdf::PdfDocument) -> PdfUnicodeFont {
    let defs = eframe::egui::FontDefinitions::default();
    let mut warnings = Vec::new();
    for name in ["Ubuntu-Light", "Hack"] {
        if let Some(font_data) = defs.font_data.get(name)
            && let Some(parsed) =
                printpdf::ParsedFont::from_bytes(&font_data.font, 0, &mut warnings)
        {
            let id = doc.add_font(&parsed);
            return PdfUnicodeFont {
                font_id: Some(id),
                font_name: name,
            };
        }
    }
    let system_candidates: &[(&str, &str)] = &[
        (
            "DejaVuSans",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ),
        // Fedora.
        (
            "DejaVuSans",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        ),
        (
            "LiberationSans",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ),
        ("Arial", r"C:\Windows\Fonts\arial.ttf"),
    ];
    for &(label, path) in system_candidates {
        if let Ok(bytes) = std::fs::read(path)
            && let Some(parsed) = printpdf::ParsedFont::from_bytes(&bytes, 0, &mut warnings)
        {
            let id = doc.add_font(&parsed);
            return PdfUnicodeFont {
                font_id: Some(id),
                font_name: label,
            };
        }
    }
    PdfUnicodeFont {
        font_id: None,
        font_name: "Builtin-Helvetica",
    }
}

/// Buduje operacje tekstowe `printpdf` z obsługą Unicode (osadzony TTF) albo awaryjnym ASCII.
pub fn pdf_text_ops(
    text: impl Into<String>,
    size_pt: f32,
    x_mm: f32,
    y_mm: f32,
    bold: bool,
    unicode_font: &PdfUnicodeFont,
) -> Vec<printpdf::Op> {
    use printpdf::*;
    let raw = text.into();
    let (font, rendered) = match &unicode_font.font_id {
        Some(id) => (PdfFontHandle::External(id.clone()), raw),
        None => (
            PdfFontHandle::Builtin(if bold {
                BuiltinFont::HelveticaBold
            } else {
                BuiltinFont::Helvetica
            }),
            crate::core::text::transliterate_pl(&raw),
        ),
    };
    vec![
        Op::StartTextSection,
        Op::SetFont {
            font,
            size: Pt(size_pt),
        },
        Op::SetFillColor {
            col: Color::Rgb(Rgb::new(0.0, 0.0, 0.0, None)),
        },
        Op::SetTextCursor {
            pos: Point::new(Mm(x_mm), Mm(y_mm)),
        },
        Op::ShowText {
            items: vec![TextItem::Text(rendered)],
        },
        Op::EndTextSection,
    ]
}

/// Generuje dokument PDF z logiem QSO i zwraca `(bajty_pdf, nazwa_użytej_czcionki)`.
pub fn build_log_pdf_bytes(
    callsign: &str,
    qsos: &[crate::core::qso::QsoRecord],
) -> (Vec<u8>, &'static str) {
    use printpdf::*;

    let mut doc = PdfDocument::new("SPLogbook Log");
    let font = embed_unicode_font(&mut doc);

    let headers = [
        "Date", "Time", "Callsign", "Band", "Mode", "RST S", "RST R", "Country", "QSL",
    ];
    let x_positions = [10.0f32, 35.0, 55.0, 85.0, 105.0, 125.0, 140.0, 155.0, 185.0];

    let mut ops: Vec<Op> = Vec::new();
    ops.extend(pdf_text_ops(
        "SPLogbook Log",
        24.0,
        10.0,
        280.0,
        true,
        &font,
    ));
    ops.extend(pdf_text_ops(
        format!("Operator: {callsign}"),
        12.0,
        10.0,
        270.0,
        false,
        &font,
    ));
    ops.extend(pdf_text_ops(
        format!("Date: {}", jiff::ZonedDateTime::now().strftime("%Y-%m-%d")),
        12.0,
        10.0,
        265.0,
        false,
        &font,
    ));

    let mut y_pos = 250.0f32;
    for (i, header) in headers.iter().enumerate() {
        ops.extend(pdf_text_ops(
            *header,
            10.0,
            x_positions[i],
            y_pos,
            true,
            &font,
        ));
    }
    y_pos -= 5.0;

    let mut row_count = 0usize;
    let mut page_num = 1usize;

    for qso in qsos {
        if y_pos < 20.0 {
            doc.pages
                .push(PdfPage::new(Mm(210.0), Mm(297.0), std::mem::take(&mut ops)));
            y_pos = 280.0;
            page_num += 1;
        }
        ops.extend(pdf_text_ops(
            qso.qso_date.as_str(),
            10.0,
            x_positions[0],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.time_on.as_str(),
            10.0,
            x_positions[1],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.callsign.as_str(),
            10.0,
            x_positions[2],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.band.as_str(),
            10.0,
            x_positions[3],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.mode.as_str(),
            10.0,
            x_positions[4],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.rst_sent.as_str(),
            10.0,
            x_positions[5],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.rst_rcvd.as_str(),
            10.0,
            x_positions[6],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            qso.country.as_deref().unwrap_or(""),
            10.0,
            x_positions[7],
            y_pos,
            false,
            &font,
        ));
        ops.extend(pdf_text_ops(
            format!("{}/{}", qso.qsl_sent, qso.qsl_rcvd),
            10.0,
            x_positions[8],
            y_pos,
            false,
            &font,
        ));
        y_pos -= 5.0;
        row_count += 1;
    }

    ops.extend(pdf_text_ops(
        format!("Total QSOs: {row_count}"),
        12.0,
        10.0,
        10.0,
        false,
        &font,
    ));
    ops.extend(pdf_text_ops(
        format!("Page {page_num}"),
        12.0,
        180.0,
        10.0,
        false,
        &font,
    ));

    doc.pages.push(PdfPage::new(Mm(210.0), Mm(297.0), ops));
    let mut warnings = Vec::new();
    (
        doc.save(&PdfSaveOptions::default(), &mut warnings),
        font.font_name,
    )
}

impl SpLogApp {
    pub fn export_cabrillo(&mut self) {
        // Cabrillo to log zawodów: wyłącznie QSO z sesji, nigdy cały dziennik.
        // Sesja innego dziennika nie jest eksportowana z bieżącego (H-16).
        let Some(session) = self
            .contest
            .session
            .clone()
            .filter(|s| s.belongs_to(&self.active_journal.id))
        else {
            self.warn(Msg::new(key::CONTEST_NO_SESSION_EXPORT));
            return;
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Cabrillo (*.cbr, *.log)", &["cbr", "log"])
            .set_file_name(format!(
                "{}_{}.cbr",
                self.config.station.callsign.replace('/', "-"),
                session.contest_id
            ))
            .set_title(tr(
                key::EXPORT_CABRILLO_SAVE_TITLE,
                self.gui.appearance.language,
            ))
            .save_file()
        {
            let db = self.services.db.clone();
            let prefix_matcher = self.services.prefix_matcher.clone();
            let journal_id = self.active_journal.id.clone();
            let station = self.config.station.clone();
            let contest_name = self.contest.name.clone();
            let custom_contests = self.config.custom_contests.clone();
            let notice_tx = self.runtime.notice_sender();

            std::thread::spawn(move || {
                // `v1.5.0` #5: kandydaci z okna czasu sesji przez pulę RO, dokładny filtr sesji
                // i porządek chronologiczny jak dawniej (cały dziennik rosnąco).
                let (from, to) = session.chrono_window();
                let candidates = match db
                    .read_blocking(move |db| db.qsos_in_chrono_window(&journal_id, from, to))
                {
                    Ok(list) => list,
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                        );
                        return;
                    }
                };
                let mut qsos = session.qsos(&candidates);
                qsos.sort_by_key(crate::core::database::schema::chrono_key);

                let my_dxcc: u32 = prefix_matcher
                    .lookup(&station.callsign)
                    .map_or(0, |m| m.dxcc);
                let my_cqzone = station.cq_zone as u8;
                let claimed_score = if contest_name.eq_ignore_ascii_case("IARU HF Championship") {
                    let my_continent = prefix_matcher
                        .lookup(&station.callsign)
                        .map(|info| info.continent)
                        .unwrap_or_default();
                    let (_, _, total) = crate::core::contest_rules::score_iaru_hf(
                        &qsos,
                        station.itu_zone,
                        &my_continent,
                        |q| {
                            prefix_matcher
                                .lookup(&q.callsign)
                                .map(|info| info.continent)
                        },
                    );
                    total
                } else {
                    crate::core::contest_stats::compute_scoreboard(
                        &contest_name,
                        &custom_contests,
                        &qsos,
                        my_dxcc,
                        my_cqzone,
                    )
                    .total
                };

                let address: Vec<String> = [station.city.trim(), station.country.trim()]
                    .into_iter()
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect();
                let created_by = format!("SPLogbook {}", env!("CARGO_PKG_VERSION"));
                let log = crate::core::cabrillo::CabrilloLog {
                    contest_id: &session.contest_id,
                    callsign: &station.callsign,
                    name: &station.operator,
                    address: &address,
                    grid_locator: &station.gridsquare,
                    email: "",
                    claimed_score,
                    categories: &session.categories,
                    created_by: &created_by,
                    qsos: &qsos,
                };
                let out = match crate::core::cabrillo::build_contest_log(&log) {
                    Ok(s) => s,
                    Err(err) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_SAVE_CABRILLO).arg("err", err.to_string()),
                        );
                        return;
                    }
                };

                match super::app_files::write_file_atomic(&path, out.as_bytes()) {
                    Ok(()) => {
                        // Dziennik operatora trafia do pliku także z przerwaną numeracją.
                        if let Err(err) = crate::core::cabrillo::check_sent_serials(&session, &qsos)
                        {
                            notice_tx.send(
                                crate::gui::state::ToastSeverity::Warning,
                                Msg::new(key::EXPORT_CABRILLO_SERIALS).arg("err", err.to_string()),
                            );
                        }
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::EXPORT_CABRILLO_TOAST).arg(
                                "file",
                                path.file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string(),
                            ),
                        );
                    }
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_SAVE_CABRILLO).arg("err", e.to_string()),
                        );
                    }
                }
            });
        }
    }

    /// Eksport PDF i GPX trzyma w pamięci cały dziennik, więc naraz działa tylko jeden.
    pub(crate) fn begin_log_export(&mut self) -> Option<LogExport> {
        use std::sync::atomic::Ordering;
        if self.runtime.log_export.swap(true, Ordering::AcqRel) {
            let text = tr(key::EXPORT_STILL_RUNNING, self.gui.appearance.language);
            let severity = crate::gui::state::ToastSeverity::Warning;
            self.gui.chrome.push_status_toast(severity, text);
            return None;
        }
        Some(LogExport(Arc::clone(&self.runtime.log_export)))
    }

    pub fn export_pdf_log(&mut self) {
        let Some(running) = self.begin_log_export() else {
            return;
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name("SPLogbook.pdf")
            .save_file()
        {
            let db = self.services.db.clone();
            let journal_id = self.active_journal.id.clone();
            let callsign = self.config.station.callsign.clone();
            let notice_tx = self.runtime.notice_sender();
            std::thread::spawn(move || {
                let _running = running;
                let qsos = match journal_qsos_where(&db, journal_id, |_| true) {
                    Ok(list) => list,
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                        );
                        return;
                    }
                };
                let row_count = qsos.len();
                let (bytes, font_name) = build_log_pdf_bytes(&callsign, &qsos);
                if font_name == "Builtin-Helvetica" {
                    log::warn!(
                        "PDF export fell back to Builtin-Helvetica; Unicode characters were transliterated"
                    );
                    notice_tx.send(
                        crate::gui::state::ToastSeverity::Warning,
                        Msg::new(key::EXPORT_ERR_SAVE_PDF).arg(
                            "err",
                            "Unicode TTF font unavailable; used Builtin-Helvetica fallback",
                        ),
                    );
                }
                match super::app_files::write_file_atomic(&path, &bytes) {
                    Ok(()) => {
                        let filename = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::EXPORT_PDF_DONE)
                                .arg("count", row_count)
                                .arg("file", filename),
                        );
                        let _ = open::that(&path);
                    }
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_SAVE_PDF).arg("err", e),
                        );
                    }
                }
            });
        }
    }

    pub fn export_gpx_log(&mut self) {
        let Some(running) = self.begin_log_export() else {
            return;
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("GPX", &["gpx"])
            .set_file_name("SPLogbook.gpx")
            .save_file()
        {
            let db = self.services.db.clone();
            let journal_id = self.active_journal.id.clone();
            let notice_tx = self.runtime.notice_sender();
            std::thread::spawn(move || {
                use geo_types::Point;
                use gpx::{Gpx, GpxVersion, Waypoint};
                let _running = running;

                let qsos = match journal_qsos_where(&db, journal_id, |q| q.gridsquare.is_some()) {
                    Ok(list) => list,
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_READ_LOG).arg("err", e.to_string()),
                        );
                        return;
                    }
                };

                let mut gpx = Gpx {
                    version: GpxVersion::Gpx11,
                    ..Gpx::default()
                };

                let mut row_count = 0usize;
                for qso in &qsos {
                    if let Some(grid) = &qso.gridsquare
                        && let Ok(coords) = crate::core::geo::locator_to_coordinates(grid)
                    {
                        let mut waypoint =
                            Waypoint::new(Point::new(coords.longitude, coords.latitude));
                        waypoint.name = Some(qso.callsign.clone());
                        waypoint.description = Some(format!("{} {}", qso.band, qso.mode));
                        gpx.waypoints.push(waypoint);
                        row_count += 1;
                    }
                }

                let mut buf = Vec::new();
                if let Err(e) = gpx::write(&gpx, &mut buf) {
                    notice_tx.send(
                        crate::gui::state::ToastSeverity::Error,
                        Msg::new(key::EXPORT_ERR_SAVE_GPX).arg("err", e),
                    );
                    return;
                }
                match super::app_files::write_file_atomic(&path, &buf) {
                    Ok(()) => {
                        let filename = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Success,
                            Msg::new(key::EXPORT_GPX_DONE)
                                .arg("count", row_count)
                                .arg("file", filename),
                        );
                        let _ = open::that(&path);
                    }
                    Err(e) => {
                        notice_tx.send(
                            crate::gui::state::ToastSeverity::Error,
                            Msg::new(key::EXPORT_ERR_SAVE_GPX).arg("err", e),
                        );
                    }
                }
            });
        }
    }
}

/// Trwający eksport; kończy się razem z wątkiem, także po błędzie i po zamknięciu wyboru pliku.
#[derive(Debug)]
pub(crate) struct LogExport(Arc<std::sync::atomic::AtomicBool>);

impl Drop for LogExport {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Rekordy aktywnego dziennika (porządek chronologiczny rosnąco) spełniające `keep`, czytane
/// strumieniowo przez pulę RO `DbHandle` (`v1.5.0` #5): blokada pisarza nie jest trzymana, a
/// w pamięci zostają tylko rekordy potrzebne eksportowi.
pub(crate) fn journal_qsos_where(
    db: &crate::core::database::DbHandle,
    journal_id: String,
    keep: impl Fn(&crate::core::qso::QsoRecord) -> bool + Send + 'static,
) -> Result<Vec<crate::core::qso::QsoRecord>, crate::core::database::DbError> {
    db.read_blocking(move |db| {
        let mut out = Vec::new();
        db.for_each_qso_for_journal(&journal_id, false, |qso| {
            if keep(&qso) {
                out.push(qso);
            }
            std::ops::ControlFlow::Continue(())
        })?;
        Ok(out)
    })
}
