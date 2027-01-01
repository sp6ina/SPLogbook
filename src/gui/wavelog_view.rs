// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ustawienia i polecenia własnego serwera Wavelog albo Cloudlog (`v1.6.0` #4, `4B`):
//! sprawdzenie połączenia, wybór profilu z listy, nowe QSO i same potwierdzenia.

use crate::cloud::confirm_fetch::{FetchError, NewQsosMark, keep_new_qsos_mark, new_wavelog_qsos};
use crate::cloud::upload_plan::UploadTarget;
use crate::cloud::wavelog::{Server, ServerInfo, Station, WavelogError, api_base};
use crate::core::confirm_sync::ConfirmService;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::ingest::adif_file::{AdifImportEnd, AdifImportOutcome};
use crate::core::log_compare::Comparison;
use crate::gui::app::SpLogApp;
use crate::gui::confirm_fetch_view::fetch_controls;
use crate::gui::log_compare_view::CompareResult;
use crate::gui::state::online_sync::{BusyGuard, SyncEffect};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Nazwa źródła importu.
pub(crate) const SOURCE: &str = "Wavelog";

/// Stan zakładki Wavelog i Cloudlog.
#[derive(Debug, Default)]
pub struct WavelogUi {
    /// Trwa sprawdzanie połączenia albo odczyt nowych QSO.
    pub busy: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub info: Option<ServerInfo>,
    /// Co zapamiętać, gdy trwający import się uda.
    pub importing: Option<NewQsosMark>,
}

/// Znak profilu, który nie zgadza się ze znakiem dziennika.
fn other_call<'a>(profile: &'a str, journal: &str) -> Option<&'a str> {
    let (profile, journal) = (profile.trim(), journal.trim());
    let differs =
        !profile.is_empty() && !journal.is_empty() && !profile.eq_ignore_ascii_case(journal);
    differs.then_some(profile)
}

fn station_text(station: &Station) -> String {
    format!(
        "{}  {} {} ({})",
        station.callsign, station.name, station.grid, station.id
    )
}

impl SpLogApp {
    pub(crate) fn wavelog_server(&self) -> Option<Server> {
        let config = &self.config;
        Server::new(
            &config.cloudlog_url,
            &config.cloudlog_api_key,
            &config.cloudlog_station_id,
        )
    }

    /// Zajmuje zakładkę jedną pracą w tle; `None`, gdy inna trwa.
    fn wavelog_work(&mut self) -> Option<(BusyGuard, Arc<AtomicBool>)> {
        let state = &mut self.online.wavelog;
        if state.busy.load(Ordering::SeqCst) {
            return None;
        }
        state.stop = Arc::default();
        Some((BusyGuard::take(&state.busy), Arc::clone(&state.stop)))
    }

    fn wavelog_says(&self, msg: &Msg, good: bool) {
        let lang = self.gui.appearance.language;
        let text = format!("{}: {}", UploadTarget::Cloudlog.label(), msg.text(lang));
        let _ = self.online.sync_log_tx.send((text, good));
    }

    pub(crate) fn check_wavelog(&mut self) {
        let Some(server) = self.wavelog_server() else {
            self.wavelog_says(&WavelogError::Missing.msg(), false);
            return;
        };
        let Some((busy, _)) = self.wavelog_work() else {
            return;
        };
        let effects = self.online.sync_effect_tx.clone();
        tokio::spawn(async move {
            let result = server.check().await;
            let _ = effects.send(SyncEffect::WavelogChecked(Box::new(result)));
            drop(busy);
        });
    }

    pub(crate) fn finish_wavelog_check(&mut self, result: Result<ServerInfo, WavelogError>) {
        let info = match result {
            Ok(info) => info,
            Err(error) => {
                self.online.wavelog.info = None;
                self.wavelog_says(&error.msg(), false);
                return;
            }
        };
        let config = &mut self.config;
        if api_base(&config.cloudlog_url) != info.base {
            config.cloudlog_url.clone_from(&info.base);
        }
        config.cloudlog_is_wavelog = info.wavelog.is_some();
        let chosen = |station: &&Station| station.id == config.cloudlog_station_id.trim();
        let call = info.stations.iter().find(chosen);
        config.cloudlog_station_callsign =
            call.map_or_else(String::new, |station| station.callsign.clone());
        let msg = Msg::new(key::WAVELOG_CHECK_OK).arg("count", info.stations.len());
        self.online.wavelog.info = Some(info);
        self.apply_upload_settings();
        self.wavelog_says(&msg, true);
    }

    /// Czyta QSO dopisane na serwerze i pokazuje te, których nie ma w dzienniku.
    pub(crate) fn fetch_wavelog_qsos(&mut self) {
        let Some(store) = self.online.confirm.store.clone() else {
            return;
        };
        let Some(mut job) = self.confirm_job(ConfirmService::Wavelog, false) else {
            return;
        };
        let Some((busy, stop)) = self.wavelog_work() else {
            return;
        };
        job.stop = stop;
        let (db, effects) = (self.services.db.clone(), self.online.sync_effect_tx.clone());
        tokio::spawn(async move {
            let journal = job.scope.journal.clone();
            let result = new_wavelog_qsos(db, store, job).await;
            let _ = effects.send(SyncEffect::WavelogNew(journal, Box::new(result)));
            drop(busy);
        });
    }

    pub(crate) fn finish_wavelog_qsos(
        &mut self,
        journal: String,
        result: Result<(Comparison, NewQsosMark), FetchError>,
    ) {
        let (comparison, mark) = match result {
            Ok(done) => done,
            Err(error) => {
                self.wavelog_says(&error.msg(), false);
                return;
            }
        };
        let unreadable = mark.unreadable();
        if unreadable > 0 {
            let msg = Msg::new(key::WAVELOG_UNREADABLE).arg("count", unreadable);
            self.wavelog_says(&msg, false);
        }
        let nothing = comparison.only_there_count == 0;
        if nothing {
            // Wszystko z serwera jest już w dzienniku, więc nie ma na co czekać.
            self.keep_wavelog_mark(mark.clone());
            if unreadable == 0 {
                self.wavelog_says(&Msg::new(key::WAVELOG_NOTHING_NEW), true);
            }
        }
        if !nothing || comparison.different_count > 0 || comparison.unreadable > 0 {
            self.online.confirm.comparison = Some(CompareResult {
                journal,
                comparison,
                wavelog: Some(mark),
            });
        }
    }

    /// Zapamiętuje w tle, dokąd sięga dziennik z serwera.
    fn keep_wavelog_mark(&self, mark: NewQsosMark) {
        let Some(store) = self.online.confirm.store.clone() else {
            return;
        };
        let db = self.services.db.clone();
        std::thread::spawn(move || {
            if let Err(error) = keep_new_qsos_mark(&db, &store, mark) {
                log::warn!("Wavelog marker: {error:?}");
            }
        });
    }

    /// Po imporcie QSO z serwera. Przerwany albo nieudany import zostawia stary znacznik.
    pub(crate) fn finish_wavelog_import(&mut self, outcome: &AdifImportOutcome) {
        if outcome.source != SOURCE {
            return;
        }
        if let Some(mark) = self.online.wavelog.importing.take()
            && matches!(outcome.end, AdifImportEnd::Done)
        {
            self.keep_wavelog_mark(mark);
        }
    }
}

/// Wybór profilu: lista z serwera, a przed sprawdzeniem samo pole z numerem.
fn station_choice(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let label = ui.label(tr(key::SYNC_CLOUDLOG_STATION_ID, lang));
    let config = &mut app.config;
    let stations = app
        .online
        .wavelog
        .info
        .as_ref()
        .map(|info| info.stations.as_slice())
        .unwrap_or_default();
    if stations.is_empty() {
        let edit = egui::TextEdit::singleline(&mut config.cloudlog_station_id)
            .desired_width(80.0)
            .hint_text("1");
        if ui.add(edit).labelled_by(label.id).changed() {
            config.cloudlog_station_callsign.clear();
        }
        return;
    }
    let chosen = stations
        .iter()
        .find(|station| station.id == config.cloudlog_station_id.trim());
    let text = chosen.map_or_else(
        || tr(key::WAVELOG_CHOOSE_STATION, lang).to_string(),
        station_text,
    );
    let combo = egui::ComboBox::from_id_salt("wavelog_station")
        .selected_text(text)
        .width(320.0)
        .show_ui(ui, |ui| {
            for station in stations {
                let mut id = config.cloudlog_station_id.trim().to_string();
                let text = station_text(station);
                if ui
                    .selectable_value(&mut id, station.id.clone(), text)
                    .clicked()
                {
                    config.cloudlog_station_id = id;
                    config
                        .cloudlog_station_callsign
                        .clone_from(&station.callsign);
                }
            }
        });
    combo.response.labelled_by(label.id);
}

/// Część okna synchronizacji z serwerem Wavelog albo Cloudlog.
pub(crate) fn section(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let busy = app.online.wavelog.busy.load(Ordering::SeqCst);
    ui.group(|ui| {
        let title = egui::RichText::new(tr(key::SYNC_TAB_CLOUDLOG, lang)).strong();
        ui.label(title.size(13.0).color(palette.accent));
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(tr(key::SYNC_SERVER_URL, lang));
            let edit = egui::TextEdit::singleline(&mut app.config.cloudlog_url)
                .desired_width(260.0)
                .hint_text("https://cloudlog.twojadomena.pl");
            if ui.add(edit).labelled_by(label.id).changed() {
                // Inny serwer: to, co było sprawdzone, już nie obowiązuje.
                app.config.cloudlog_is_wavelog = false;
                app.config.cloudlog_station_callsign.clear();
                app.online.wavelog.info = None;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(tr(key::SYNC_CLOUDLOG_API_KEY, lang));
            let edit = egui::TextEdit::singleline(&mut app.config.cloudlog_api_key)
                .password(true)
                .desired_width(220.0);
            ui.add(edit).labelled_by(label.id);
            let check = egui::Button::new(tr(key::CLUBLOG_TEST_BTN, lang));
            if ui.add_enabled(!busy, check).clicked() {
                app.check_wavelog();
            }
        });
        ui.horizontal_wrapped(|ui| station_choice(app, ui, lang));
        if let Some(info) = &app.online.wavelog.info {
            let kind = info.wavelog.as_ref().map_or_else(
                || tr(key::WAVELOG_KIND_UNKNOWN, lang).to_string(),
                |version| format!("Wavelog {version}"),
            );
            ui.label(kind);
            if info.can_write == Some(false) {
                ui.colored_label(palette.warning, tr(key::WAVELOG_READ_ONLY, lang));
            }
        }
        let journal = &app.active_journal.station_callsign;
        if let Some(profile) = other_call(&app.config.cloudlog_station_callsign, journal) {
            let text = Msg::new(key::WAVELOG_OTHER_CALL)
                .arg("profile", profile)
                .arg("journal", journal);
            ui.colored_label(palette.warning, text.text(lang));
        }
        let live = key::SYNC_LIVE_AUTO_UPLOAD;
        crate::gui::online_sync::live_switch(ui, app, live, |c| &mut c.live_auto_upload_cloudlog);
        let send = tr(key::SYNC_CLOUDLOG_UPLOAD_BTN, lang);
        if crate::gui::online_sync::upload_button(ui, app, UploadTarget::Cloudlog, send) {
            if app.wavelog_server().is_none() {
                app.wavelog_says(&WavelogError::Missing.msg(), false);
            } else {
                crate::gui::online_sync_upload::start_upload(app, UploadTarget::Cloudlog, lang);
            }
        }
        if !app.config.cloudlog_is_wavelog {
            let text = egui::RichText::new(tr(key::WAVELOG_CHECK_FIRST, lang));
            ui.label(text.small().color(palette.text_muted));
            return;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            let fetch = egui::Button::new(tr(key::WAVELOG_NEW_BTN, lang));
            let fetch = ui.add_enabled(!busy, fetch);
            if fetch
                .on_hover_text(tr(key::WAVELOG_NEW_HINT, lang))
                .clicked()
            {
                app.fetch_wavelog_qsos();
            }
            if busy {
                let text = tr(key::SYNC_IN_PROGRESS, lang);
                let kind = crate::gui::theme::StatusKind::Busy;
                crate::gui::theme::status_badge(ui, &palette, kind, text);
                if ui.button(tr(key::IMPORT_STOP, lang)).clicked() {
                    app.online.wavelog.stop.store(true, Ordering::SeqCst);
                }
            }
        });
        fetch_controls(app, ui, ConfirmService::Wavelog);
    });
}

#[cfg(test)]
#[path = "wavelog_view_tests.rs"]
mod tests;
