// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zakładka Club Log (`v1.6.0` #4, `4B`): token i znaki, starszy sposób wysyłki, trafienia w
//! logach innych stacji i prośby o kartę. Trafienie ani prośba nie są potwierdzeniem i nigdzie
//! nie liczą się do dyplomów.

use crate::cloud::clublog::{Access, ClubLogError, FileState};
use crate::cloud::clublog_file::{FileSent, pause_before, send_whole_log};
use crate::cloud::confirm_fetch::{CardRequests, FetchError, fetch_card_requests};
use crate::core::confirm_sync::ConfirmService;
use crate::core::database::ChangeOrigin;
use crate::core::database::confirm_match::CardRequest;
use crate::core::database::history::RecordChange;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::qso_change::{FieldChange, OnConflict};
use crate::core::upload_plan::{JournalId, UploadTarget};
use crate::gui::app::SpLogApp;
use crate::gui::confirm_fetch_view::{Line, fetch_controls, section};
use crate::gui::state::history::LogChange;
use crate::gui::state::online_sync::{BusyGuard, SyncEffect};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Opis tokenu na stronie Club Log.
const TOKEN_HELP: &str =
    "https://clublog.org/support/knowledgebase/rest-api/access-and-limits/getting-started/";
/// Ile kart oznacza jedno kliknięcie; tyle mieści jedno działanie do cofnięcia.
const CARDS_AT_ONCE: usize = 2_000;

/// Prośby o kartę pobrane dla dziennika `journal`.
#[derive(Debug, Clone, Default)]
pub struct CardList {
    pub journal: String,
    pub requests: Vec<CardRequest>,
    /// Serwis przerwał w połowie, więc próśb może być więcej.
    pub partial: bool,
}

/// Stan zakładki Club Log.
#[derive(Debug, Default)]
pub struct ClubLogUi {
    /// Trwa sprawdzanie tokenu, wysyłka pliku albo pobieranie próśb.
    pub busy: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub cards: Option<CardList>,
}

/// Prośba, którą da się oznaczyć: QSO jest w dzienniku, a karta jeszcze nie wyszła.
fn can_mark(request: &CardRequest) -> bool {
    request.qso_id.is_some() && matches!(request.card.as_deref(), Some("N" | ""))
}

fn card_state(request: &CardRequest, lang: Language) -> &'static str {
    let state = match request.card.as_deref() {
        None => key::CLUBLOG_CARD_NO_QSO,
        Some("Y") => key::CLUBLOG_CARD_SENT,
        Some("R" | "Q") => key::CLUBLOG_CARD_TO_SEND,
        Some("I") => key::CLUBLOG_CARD_IGNORED,
        Some(_) => key::CLUBLOG_CARD_NOT_SENT,
    };
    tr(state, lang)
}

impl SpLogApp {
    /// Token i znaki z pól; bez nich mówi, czego brakuje.
    pub(crate) fn clublog_access(&self) -> Option<Access> {
        let config = &self.config;
        let access = Access::new(
            &config.clublog_token,
            &config.clublog_account_callsign,
            &config.clublog_callsign,
        );
        if access.is_none() {
            let lang = self.gui.appearance.language;
            let text = tr(key::CLUBLOG_MISSING, lang).to_string();
            let _ = self.online.sync_log_tx.send((text, false));
        }
        access
    }

    /// Zajmuje zakładkę jedną pracą w tle; `None`, gdy inna trwa.
    fn clublog_work(&mut self) -> Option<(BusyGuard, Arc<AtomicBool>)> {
        let state = &mut self.online.clublog;
        if state.busy.load(Ordering::SeqCst) {
            return None;
        }
        state.stop = Arc::default();
        Some((BusyGuard::take(&state.busy), Arc::clone(&state.stop)))
    }

    /// Jedno zapytanie, które niczego nie zmienia w logu.
    pub(crate) fn test_clublog(&mut self) {
        let Some(access) = self.clublog_access() else {
            return;
        };
        let Some((busy, _)) = self.clublog_work() else {
            return;
        };
        let lang = self.gui.appearance.language;
        let logs = self.online.sync_log_tx.clone();
        let endpoints = self.online.confirm.endpoints.clone();
        // Operator pyta świadomie, więc wcześniejsza odmowa nie zamyka drogi.
        endpoints.clublog_budget.allow_again();
        tokio::spawn(async move {
            let result = endpoints.clublog(&access).test().await;
            let (msg, good) = match &result {
                Ok(()) => (
                    Msg::new(key::CLUBLOG_TEST_OK).arg("call", access.log_call()),
                    true,
                ),
                Err(error) => (error.msg(), false),
            };
            let _ = logs.send((
                format!("{}: {}", ConfirmService::ClubLog.label(), msg.text(lang)),
                good,
            ));
            drop(busy);
        });
    }

    /// Wysyła cały aktywny dziennik jako plik; serwis tylko dopisuje.
    pub(crate) fn send_clublog_file(&mut self) {
        let Some(access) = self.clublog_access() else {
            return;
        };
        let Ok(journal) = JournalId::new(&self.active_journal.id) else {
            return;
        };
        let Some((busy, stop)) = self.clublog_work() else {
            return;
        };
        let lang = self.gui.appearance.language;
        let db = self.services.db.clone();
        let logs = self.online.sync_log_tx.clone();
        let effects = self.online.sync_effect_tx.clone();
        let endpoints = self.online.confirm.endpoints.clone();
        tokio::spawn(async move {
            let result = send_whole_log(db, journal, access, endpoints, stop, pause_before).await;
            let (msg, good) = file_message(&result);
            let _ = logs.send((
                format!("{}: {}", ConfirmService::ClubLog.label(), msg.text(lang)),
                good,
            ));
            if let Ok(sent) = &result
                && sent.held > 0
            {
                let held = Msg::new(key::QUEUE_HELD).arg("count", sent.held);
                let _ = logs.send((
                    format!("{}: {}", ConfirmService::ClubLog.label(), held.text(lang)),
                    false,
                ));
            }
            if let Ok(sent) = result
                && !sent.marked.is_empty()
            {
                let _ = effects.send(SyncEffect::InvalidateRows(sent.marked));
            }
            drop(busy);
        });
    }

    /// Pobiera prośby o kartę i szuka ich QSO w aktywnym dzienniku.
    pub(crate) fn fetch_clublog_cards(&mut self) {
        let Some(mut job) = self.confirm_job(ConfirmService::ClubLog, true) else {
            return;
        };
        let Some((busy, stop)) = self.clublog_work() else {
            return;
        };
        job.stop = stop;
        let (db, effects) = (self.services.db.clone(), self.online.sync_effect_tx.clone());
        let endpoints = self.online.confirm.endpoints.clone();
        tokio::spawn(async move {
            let journal = job.scope.journal.clone();
            let result = fetch_card_requests(db, job, endpoints).await;
            let _ = effects.send(SyncEffect::CardRequests(journal, Box::new(result)));
            drop(busy);
        });
    }

    pub(crate) fn finish_clublog_cards(
        &mut self,
        journal: String,
        result: Result<CardRequests, FetchError>,
    ) {
        let lang = self.gui.appearance.language;
        let (msg, good) = match result {
            Ok(CardRequests { requests, partial }) => {
                let count = requests.len();
                let msg = match &partial {
                    None => Msg::new(key::CLUBLOG_CARDS_DONE),
                    Some(error) => {
                        Msg::new(key::CLUBLOG_CARDS_PARTIAL).arg("reason", error.msg().text(lang))
                    }
                };
                let whole = partial.is_none();
                if !requests.is_empty() {
                    self.online.clublog.cards = Some(CardList {
                        journal,
                        requests,
                        partial: !whole,
                    });
                }
                (msg.arg("count", count), whole)
            }
            Err(error) => (error.msg(), false),
        };
        let text = format!("{}: {}", ConfirmService::ClubLog.label(), msg.text(lang));
        let _ = self.online.sync_log_tx.send((text, good));
    }

    /// Oznacza karty „do wysłania” (`QSL_SENT` = `R`: druga stacja prosi o kartę) jednym
    /// działaniem do cofnięcia.
    pub(crate) fn mark_clublog_cards(&mut self) {
        let Some(list) = self.online.clublog.cards.as_mut() else {
            return;
        };
        if list.journal != self.active_journal.id {
            return;
        }
        let mut seen = HashSet::new();
        let mut records = Vec::new();
        for request in list.requests.iter_mut().filter(|request| can_mark(request)) {
            let Some(id) = request.qso_id else { continue };
            if records.len() == CARDS_AT_ONCE {
                break;
            }
            let before = request.card.replace("R".to_string()).unwrap_or_default();
            if seen.insert(id) {
                records.push(RecordChange {
                    id,
                    changes: vec![FieldChange {
                        field: "qsl_sent".to_string(),
                        before: before.into(),
                        after: "R".into(),
                    }],
                });
            }
        }
        let change = LogChange::Edit {
            records,
            origin: ChangeOrigin::BulkEdit,
        };
        self.run_change(change, OnConflict::Ask);
    }
}

fn file_message(result: &Result<FileSent, ClubLogError>) -> (Msg, bool) {
    match result {
        Ok(sent) if sent.qsos == 0 => (Msg::new(key::CLUBLOG_FILE_EMPTY), false),
        Ok(sent) => match sent.state {
            FileState::Waiting => (
                Msg::new(key::CLUBLOG_FILE_WAITING).arg("count", sent.qsos),
                false,
            ),
            FileState::Finished { .. } if sent.differs() => (
                Msg::new(key::CLUBLOG_FILE_MISMATCH)
                    .arg("counted", sent.counted().unwrap_or_default())
                    .arg("count", sent.qsos),
                false,
            ),
            FileState::Finished { .. } if sent.changed_meanwhile() => (
                Msg::new(key::CLUBLOG_FILE_CHANGED)
                    .arg("marked", sent.marked.len())
                    .arg("count", sent.qsos),
                false,
            ),
            FileState::Finished {
                accepted,
                duplicates,
                faults,
            } => (
                Msg::new(if faults == 0 {
                    key::CLUBLOG_FILE_DONE
                } else {
                    key::CLUBLOG_FILE_FAULTS
                })
                .arg("accepted", accepted)
                .arg("duplicates", duplicates)
                .arg("faults", faults),
                faults == 0,
            ),
        },
        Err(ClubLogError::Shape) => (Msg::new(key::CLUBLOG_FILE_UNKNOWN), false),
        Err(error) => (error.msg(), false),
    }
}

fn field(ui: &mut egui::Ui, name: &str, value: &mut String, secret: bool, width: f32) {
    let label = ui.label(name);
    let edit = egui::TextEdit::singleline(value)
        .password(secret)
        .desired_width(width);
    ui.add(edit).labelled_by(label.id);
}

/// Zakładka Club Log w oknie synchronizacji.
pub(crate) fn tab(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let busy = app.online.clublog.busy.load(Ordering::SeqCst);
    let small = |ui: &mut egui::Ui, text| {
        let text = tr(text, lang);
        ui.label(egui::RichText::new(text).small().color(palette.text_muted));
    };
    ui.group(|ui| {
        let title = tr(key::SYNC_TAB_CLUBLOG, lang);
        let title = egui::RichText::new(title).strong().size(13.0);
        ui.label(title.color(palette.success));
        ui.separator();
        let config = &mut app.config;
        ui.horizontal_wrapped(|ui| {
            let call = tr(key::CLUBLOG_LOG_CALL, lang);
            field(ui, call, &mut config.clublog_callsign, false, 100.0);
            let account = tr(key::CLUBLOG_ACCOUNT_CALL, lang);
            let value = &mut config.clublog_account_callsign;
            field(ui, account, value, false, 100.0);
        });
        ui.horizontal_wrapped(|ui| {
            let token = tr(key::CLUBLOG_TOKEN, lang);
            field(ui, token, &mut config.clublog_token, true, 260.0);
        });
        small(ui, key::CLUBLOG_STEPS);
        small(ui, key::CLUBLOG_AGENT_NOTE);
        ui.horizontal_wrapped(|ui| {
            let test = egui::Button::new(tr(key::CLUBLOG_TEST_BTN, lang));
            if ui.add_enabled(!busy, test).clicked() {
                app.apply_upload_settings();
                app.test_clublog();
            }
            if ui.button(tr(key::CLUBLOG_HELP_BTN, lang)).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(TOKEN_HELP));
            }
        });
        old_way(app, ui, lang);
        ui.add_space(4.0);
        let live = key::SYNC_LIVE_AUTO_UPLOAD_CLUBLOG;
        crate::gui::online_sync::live_switch(ui, app, live, |c| &mut c.live_auto_upload_clublog);
        let send = format!("📤 {}", tr(key::SYNC_CLUBLOG_UPLOAD, lang));
        if crate::gui::online_sync::upload_button(ui, app, UploadTarget::ClubLog, send) {
            let ready = crate::cloud::upload_worker::UploadCredentials::from_config(&app.config);
            if ready.configured(UploadTarget::ClubLog) {
                crate::gui::online_sync_upload::start_upload(app, UploadTarget::ClubLog, lang);
            } else {
                let text = tr(key::CLUBLOG_MISSING, lang).to_string();
                app.online.online_sync_logs.push(text);
            }
        }
        if app.config.clublog_token.trim().is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let file = egui::Button::new(tr(key::CLUBLOG_FILE_BTN, lang));
            let file = ui.add_enabled(!busy, file);
            if file
                .on_hover_text(tr(key::CLUBLOG_FILE_HINT, lang))
                .clicked()
            {
                app.send_clublog_file();
            }
            let cards = egui::Button::new(tr(key::CLUBLOG_CARDS_BTN, lang));
            let cards = ui.add_enabled(!busy, cards);
            if cards
                .on_hover_text(tr(key::CLUBLOG_CARDS_HINT, lang))
                .clicked()
            {
                app.fetch_clublog_cards();
            }
            if busy {
                let text = tr(key::SYNC_IN_PROGRESS, lang);
                let kind = crate::gui::theme::StatusKind::Busy;
                crate::gui::theme::status_badge(ui, &palette, kind, text);
                if ui.button(tr(key::IMPORT_STOP, lang)).clicked() {
                    app.online.clublog.stop.store(true, Ordering::SeqCst);
                }
            }
        });
        ui.separator();
        fetch_controls(app, ui, ConfirmService::ClubLog);
    });
}

/// E-mail, hasło i klucz: działają dalej u tych, którzy mają je wpisane i nie mają tokenu.
fn old_way(app: &mut SpLogApp, ui: &mut egui::Ui, lang: Language) {
    let config = &mut app.config;
    let has_old = !config.clublog_password.is_empty() || !config.clublog_api_key.is_empty();
    let uses_old = has_old && config.clublog_token.trim().is_empty();
    if uses_old {
        let color = ui.palette().warning;
        ui.colored_label(color, tr(key::CLUBLOG_OLD_WAY_NOTE, lang));
    }
    egui::CollapsingHeader::new(tr(key::CLUBLOG_OLD_WAY, lang))
        .id_salt("clublog_old_way")
        .default_open(uses_old)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let email = tr(key::WIZARD_EMAIL, lang);
                field(ui, email, &mut config.clublog_email, false, 160.0);
                let password = tr(key::SYNC_PASSWORD, lang);
                field(ui, password, &mut config.clublog_password, true, 120.0);
            });
            ui.horizontal_wrapped(|ui| {
                let name = tr(key::SYNC_API_KEY_OPTIONAL, lang);
                field(ui, name, &mut config.clublog_api_key, true, 140.0);
            });
        });
}

/// Okno z prośbami o kartę.
pub(crate) fn render_cards(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(list) = app.online.clublog.cards.take() else {
        return;
    };
    let lang = app.gui.appearance.language;
    let active = list.journal == app.active_journal.id;
    let (mut open, mut mark, mut edit) = (true, false, None);
    egui::Window::new(tr(key::CLUBLOG_CARDS_TITLE, lang))
        .id(egui::Id::new("clublog_cards"))
        .open(&mut open)
        .default_size([700.0, 340.0])
        .resizable(true)
        .show(ctx, |ui| {
            if !active {
                let text = Msg::new(key::CONFIRM_OTHER_JOURNAL).arg("journal", &list.journal);
                ui.label(text.text(lang));
            }
            ui.label(tr(key::CLUBLOG_CARDS_NOTE, lang));
            if list.partial {
                let text = tr(key::CLUBLOG_CARDS_INCOMPLETE, lang);
                ui.colored_label(ui.palette().warning, text);
            }
            let requests = &list.requests;
            let title = key::CLUBLOG_CARDS_SECTION;
            edit = section(ui, title, requests.len(), lang, active, |at| {
                let request = &requests[at];
                let asked = &request.asked;
                Line {
                    text: format!(
                        "{}  {} {}, {}, {}: {}",
                        asked.callsign,
                        asked.qso_date,
                        asked.time_on.as_deref().unwrap_or("—"),
                        asked.band,
                        asked.mode,
                        card_state(request, lang)
                    ),
                    edit: request.qso_id.map(|id| (id, asked.callsign.clone())),
                }
            });
            let count = requests.iter().filter(|request| can_mark(request)).count();
            if count > 0 {
                let text = Msg::new(key::CLUBLOG_CARDS_MARK_BTN).arg("count", count);
                mark = ui
                    .add_enabled(active, egui::Button::new(text.text(lang)))
                    .on_hover_text(tr(key::CLUBLOG_CARDS_MARK_HINT, lang))
                    .clicked();
            }
        });
    if open {
        app.online.clublog.cards = Some(list);
    }
    if mark {
        app.mark_clublog_cards();
    }
    if let Some(id) = edit {
        app.open_qso_editor(id);
    }
}

#[cfg(test)]
#[path = "clublog_view_tests.rs"]
mod tests;
