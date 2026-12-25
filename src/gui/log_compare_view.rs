// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Porównaj z QRZ” (`v1.6.0` #4, `4B`): czego brakuje tu, czego tam i co się różni. Samo
//! porównanie niczego nie zmienia; wysyłka i import ruszają dopiero z przycisków w wyniku.

use crate::cloud::confirm_fetch::{FetchError, NEW_QSOS_AT_ONCE, NewQsosMark, compare_with_qrz};
use crate::cloud::upload_plan::UploadTarget;
use crate::core::confirm_sync::ConfirmService;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::ingest::adif_file::AdifSource;
use crate::core::log_compare::{Comparison, LocalQso};
use crate::core::qso::QsoRecord;
use crate::gui::app::SpLogApp;
use crate::gui::confirm_fetch_view::{Line, section};
use crate::gui::state::online_sync::{BusyGuard, SyncEffect};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::sync::atomic::Ordering;

/// Wynik porównania dziennika `journal`.
#[derive(Debug, Clone)]
pub struct CompareResult {
    pub journal: String,
    pub comparison: Comparison,
    /// Tylko dla Wavelog: co zapamiętać po imporcie. Porównanie obejmuje wtedy same QSO dopisane
    /// na serwerze, więc nic nie mówi o tym, czego tam brakuje.
    pub wavelog: Option<NewQsosMark>,
}

impl CompareResult {
    const fn service(&self) -> &'static str {
        if self.wavelog.is_some() {
            crate::gui::wavelog_view::SOURCE
        } else {
            "QRZ.com"
        }
    }
}

impl SpLogApp {
    /// Pobiera cały dziennik z QRZ i porównuje go z aktywnym, w tle.
    pub(crate) fn start_qrz_compare(&mut self) {
        let service = ConfirmService::Qrz;
        if self.online.fetch_busy(service).load(Ordering::SeqCst) {
            return;
        }
        let Some(job) = self.confirm_job(service, true) else {
            return;
        };
        let guard = BusyGuard::take(self.online.fetch_busy(service));
        let (db, effects) = (self.services.db.clone(), self.online.sync_effect_tx.clone());
        let endpoints = self.online.confirm.endpoints.clone();
        tokio::spawn(async move {
            let journal = job.scope.journal.clone();
            let result = compare_with_qrz(db, job, endpoints).await;
            let _ = effects.send(SyncEffect::Compared(journal, Box::new(result)));
            drop(guard);
        });
    }

    pub(crate) fn finish_qrz_compare(
        &mut self,
        journal: String,
        result: Result<Comparison, FetchError>,
    ) {
        match result {
            Ok(comparison) => {
                self.online.confirm.comparison = Some(CompareResult {
                    journal,
                    comparison,
                    wavelog: None,
                });
            }
            Err(error) => {
                let lang = self.gui.appearance.language;
                let text = format!("QRZ.com: {}", error.msg().text(lang));
                let _ = self.online.sync_log_tx.send((text, false));
            }
        }
    }

    /// Dopisuje do kolejki QSO, których w QRZ nie ma.
    pub(crate) fn send_missing_to_qrz(&mut self) {
        let Some(result) = self.online.confirm.comparison.as_mut() else {
            return;
        };
        let missing = std::mem::take(&mut result.comparison.only_here);
        let ids = missing.iter().map(|qso| qso.id).collect();
        self.apply_upload_settings();
        crate::gui::online_sync_upload::send_missing(self, UploadTarget::Qrz, ids);
    }

    /// Importuje do dziennika QSO, które są tylko w serwisie, tą samą drogą co plik ADIF.
    pub(crate) fn import_missing(&mut self) {
        // Drugi import w trakcie pierwszego jest odmową, więc lista musi zostać.
        if !self.runtime.adif_import.is_running()
            && let Some(result) = self.online.confirm.comparison.as_mut()
        {
            let qsos = std::mem::take(&mut result.comparison.only_there);
            let name = result.service().to_string();
            self.online.wavelog.importing.clone_from(&result.wavelog);
            self.start_adif_import(AdifSource::Records { name, qsos });
        }
    }
}

fn at_text(at: Option<i64>) -> String {
    at.and_then(|at| jiff::Timestamp::from_second(at).ok())
        .map(|at| at.strftime("%Y%m%d %H%M").to_string())
        .unwrap_or_default()
}

fn here_line(qso: &LocalQso) -> String {
    let at = at_text(qso.at);
    format!("{}  {at}, {}, {}", qso.callsign, qso.band, qso.mode)
}

fn there_line(qso: &QsoRecord) -> String {
    format!(
        "{}  {} {}, {}, {}",
        qso.callsign, qso.qso_date, qso.time_on, qso.band, qso.mode
    )
}

fn summary_text(comparison: &Comparison, lang: Language) -> String {
    Msg::new(key::COMPARE_SUMMARY)
        .arg("same", comparison.same)
        .arg("here", comparison.only_here.len())
        .arg("there", comparison.only_there_count)
        .arg("different", comparison.different_count)
        .text(lang)
}

/// Okno wyniku porównania.
pub(crate) fn render(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(result) = app.online.confirm.comparison.take() else {
        return;
    };
    let lang = app.gui.appearance.language;
    let active = result.journal == app.active_journal.id;
    let importing = app.runtime.adif_import.is_running();
    let mut open = true;
    let (mut send, mut import, mut edit) = (false, false, None);
    let title = Msg::new(key::COMPARE_TITLE).arg("service", result.service());
    let comparison = &result.comparison;
    egui::Window::new(title.text(lang))
        .id(egui::Id::new("log_compare"))
        .open(&mut open)
        .default_size([600.0, 420.0])
        .resizable(true)
        .vscroll(true)
        .show(ctx, |ui| {
            if !active {
                let text = Msg::new(key::CONFIRM_OTHER_JOURNAL).arg("journal", &result.journal);
                ui.label(text.text(lang));
            }
            if result.wavelog.is_none() {
                ui.label(summary_text(comparison, lang));
            } else if comparison.only_there_count >= NEW_QSOS_AT_ONCE {
                ui.label(tr(key::WAVELOG_MORE, lang));
            }
            let small = |ui: &mut egui::Ui, text: String| {
                let muted = ui.palette().text_muted;
                ui.label(egui::RichText::new(text).small().color(muted));
            };
            small(ui, tr(key::COMPARE_RULE, lang).to_string());
            for (count, text) in [
                (comparison.other_call, key::COMPARE_OTHER_CALL),
                (comparison.unreadable, key::COMPARE_UNREADABLE),
            ] {
                if count > 0 {
                    small(ui, Msg::new(text).arg("count", count).text(lang));
                }
            }
            let here: &[LocalQso] = if result.wavelog.is_none() {
                &comparison.only_here
            } else {
                &[]
            };
            section(ui, key::COMPARE_ONLY_HERE, here.len(), lang, false, |at| {
                Line::plain(here_line(&here[at]))
            });
            if !here.is_empty() {
                let text = Msg::new(key::COMPARE_SEND_BTN).arg("count", here.len());
                send = ui
                    .add_enabled(active, egui::Button::new(text.text(lang)))
                    .on_hover_text(tr(key::COMPARE_SEND_HINT, lang))
                    .clicked();
            }
            let there = &comparison.only_there;
            section(
                ui,
                key::COMPARE_ONLY_THERE,
                there.len(),
                lang,
                false,
                |at| Line::plain(there_line(&there[at])),
            );
            if !there.is_empty() {
                let text = Msg::new(key::COMPARE_IMPORT_BTN).arg("count", there.len());
                import = ui
                    .add_enabled(active && !importing, egui::Button::new(text.text(lang)))
                    .on_hover_text(tr(key::COMPARE_IMPORT_HINT, lang))
                    .clicked();
            }
            let different = &comparison.different;
            edit = section(
                ui,
                key::COMPARE_DIFFERENT,
                different.len(),
                lang,
                active,
                |at| {
                    let item = &different[at];
                    let text = Msg::new(key::COMPARE_DIFFERENCE)
                        .arg("here", &item.here)
                        .arg("there", &item.there);
                    Line {
                        text: format!("{}  {}", item.callsign, text.text(lang)),
                        edit: Some((item.qso_id, item.callsign.clone())),
                    }
                },
            );
        });
    if open {
        app.online.confirm.comparison = Some(result);
    }
    if send {
        app.send_missing_to_qrz();
    }
    if import {
        app.import_missing();
    }
    if let Some(id) = edit {
        app.open_qso_editor(id);
    }
}
