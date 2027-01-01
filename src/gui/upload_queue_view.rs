// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno kolejki wysyłki (`v1.6.0` #4, `4B`): stan każdego serwisu, pozycje z powodem i decyzje
//! operatora. Rysuje wyłącznie z pamięci; lista pozycji jest czytana w tle po zmianie kolejki.

use crate::cloud::upload_plan::UploadTarget;
use crate::core::database::upload_queue::{ItemState, QueueAction, QueueItem, ServiceQueue};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::upload_outcome::{replaces_one_by_one, replaces_records};
use crate::gui::app::SpLogApp;
use crate::gui::online_sync_upload::{
    FirstUploadChoice, answer_first_upload, cancel_waiting, decide_items, history_date,
    overwrite_one, reason_text, resend_changed, resume_service,
};
use crate::gui::state::online_sync::{QueueList, SyncEffect};
use crate::gui::theme::ThemeExt;
use eframe::egui;

/// Ile pozycji pokazuje lista; reszta jest podana liczbą.
const LISTED: usize = 200;
/// Ile zmienionych QSO do nadpisania w QRZ pokazać naraz.
const OVERWRITE_LISTED: usize = 50;

/// Co operator wybrał w oknie; wykonywane po narysowaniu.
enum Choice {
    Open(Option<UploadTarget>),
    Resume(UploadTarget),
    Clear(UploadTarget),
    Decide(UploadTarget, Option<i64>, QueueAction),
    Resend(UploadTarget),
    Overwrite(UploadTarget, i64),
    Visit(UploadTarget),
    /// Jakim znakiem zrobiono QSO bez własnego.
    OwnCall,
}

/// Strona, na której operator sprawdzi, czy QSO doszło.
fn service_page(app: &SpLogApp, target: UploadTarget) -> String {
    match target {
        UploadTarget::Lotw => "https://lotw.arrl.org/".to_string(),
        UploadTarget::Eqsl => "https://www.eqsl.cc/".to_string(),
        UploadTarget::ClubLog => "https://clublog.org/".to_string(),
        UploadTarget::Qrz => "https://logbook.qrz.com/".to_string(),
        UploadTarget::HamQth => "https://www.hamqth.com/".to_string(),
        UploadTarget::HrdLog => "https://www.hrdlog.net/".to_string(),
        UploadTarget::Cloudlog => app.config.cloudlog_url.trim().to_string(),
    }
}

/// Kiedy następna próba, słowami.
fn next_attempt(queue: &ServiceQueue, configured: bool, lang: Language) -> String {
    if queue.suspended.is_some() {
        return tr(key::QUEUE_STATE_SUSPENDED, lang).to_string();
    }
    // Zostały tylko QSO, o których znak program pyta.
    if queue.held > 0 && queue.next_at.is_none() {
        return tr(key::QUEUE_STATE_HELD, lang).to_string();
    }
    if queue.total() > 0 && !configured {
        return tr(key::QUEUE_NO_CREDENTIALS, lang).to_string();
    }
    match queue.next_at {
        None => "—".to_string(),
        Some(at) => {
            let wait = at.saturating_sub(crate::cloud::scheduler::now_unix());
            if wait == 0 {
                tr(key::QUEUE_NEXT_NOW, lang).to_string()
            } else {
                Msg::new(key::QUEUE_NEXT_IN)
                    .arg("min", wait.div_ceil(60))
                    .text(lang)
            }
        }
    }
}

fn state_name(state: ItemState, lang: Language) -> &'static str {
    tr(
        match state {
            ItemState::Waiting => key::QUEUE_STATE_WAITING,
            ItemState::Collecting => key::QUEUE_STATE_COLLECTING,
            ItemState::Retry => key::QUEUE_STATE_RETRY,
            ItemState::Sending => key::QUEUE_STATE_SENDING,
            ItemState::Rejected => key::QUEUE_STATE_REJECTED,
            ItemState::Unknown => key::QUEUE_STATE_UNKNOWN,
        },
        lang,
    )
}

/// Zamawia listę pozycji, gdy zmieniła się kolejka albo wybrany serwis.
fn refresh_list(app: &mut SpLogApp, version: u64) {
    let journal = app.active_journal.id.clone();
    let wanted = Some((app.online.queue_open, version, journal.clone()));
    if app.online.queue_listed == wanted {
        return;
    }
    if app.online.queue_list.journal != journal {
        app.online.queue_list = QueueList::default();
    }
    app.online.queue_listed = wanted;
    let (db, effects) = (app.services.db.clone(), app.online.sync_effect_tx.clone());
    let target = app.online.queue_open;
    let name = journal;
    let journal = crate::cloud::upload_plan::JournalId::new(&name).ok();
    std::thread::spawn(move || {
        let listed = db.read_blocking(move |db| {
            Ok(QueueList {
                journal: name,
                target,
                items: match target {
                    Some(target) => db.upload_queue_items(target, LISTED)?,
                    None => Vec::new(),
                },
                changed: match &journal {
                    Some(journal) => db.count_changed_after_upload(journal)?,
                    None => std::collections::BTreeMap::new(),
                },
                overwrite: match &journal {
                    Some(journal) => {
                        db.changed_after_upload(journal, UploadTarget::Qrz, OVERWRITE_LISTED)?
                    }
                    None => Vec::new(),
                },
            })
        });
        match listed {
            Ok(list) => {
                let _ = effects.send(SyncEffect::QueueListed(list));
            }
            Err(error) => log::warn!("upload queue list: {error}"),
        }
    });
}

/// Zakładka „Kolejka wysyłki”.
pub(crate) fn render(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let view = app.services.uploads.view();
    refresh_list(app, view.version);
    let mut choice = None;

    ui.label(
        egui::RichText::new(tr(key::SYNC_QUEUE_DESCRIPTION, lang))
            .small()
            .color(palette.text_muted),
    );
    ui.add_space(6.0);
    egui::Grid::new("upload_queue_grid")
        .num_columns(8)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for header in [
                key::SYNC_QUEUE_COL_SERVICE,
                key::SYNC_QUEUE_STATUS_PENDING,
                key::SYNC_QUEUE_STATUS_SENDING,
                key::QUEUE_COL_REJECTED,
                key::QUEUE_COL_UNKNOWN,
                key::QUEUE_COL_NEXT,
                key::SYNC_QUEUE_COL_LAST_ERROR,
            ] {
                ui.label(egui::RichText::new(tr(header, lang)).strong());
            }
            ui.label("");
            ui.end_row();
            for target in UploadTarget::ALL {
                let queue = view.of(target);
                ui.label(target.label());
                ui.label((queue.waiting + queue.collecting + queue.held).to_string());
                ui.label(queue.sending.to_string());
                for count in [queue.rejected, queue.unknown] {
                    let color = if count > 0 {
                        palette.warning
                    } else {
                        palette.text_muted
                    };
                    ui.colored_label(color, count.to_string());
                }
                ui.label(next_attempt(
                    &queue,
                    app.services.uploads.configured(target),
                    lang,
                ));
                let reason = queue.suspended.as_ref().or(queue.last_reason.as_ref());
                let reason = reason.map_or_else(|| "—".to_string(), |r| reason_text(r, lang));
                ui.add(egui::Label::new(reason.as_str()).truncate())
                    .on_hover_text(reason);
                ui.horizontal(|ui| {
                    service_buttons(app, ui, target, &queue, &mut choice);
                });
                ui.end_row();
            }
        });

    let held: usize = view.services.values().map(|queue| queue.held).sum();
    if held > 0 {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let text = Msg::new(key::QUEUE_HELD).arg("count", held).text(lang);
            ui.colored_label(palette.warning, format!("⚠ {text}"));
            if ui.button(tr(key::OPEN_CALL_DECIDE, lang)).clicked() {
                choice = Some(Choice::OwnCall);
            }
        });
    }

    if let Some(target) = app.online.queue_open {
        items(app, ui, target, &view.of(target), &mut choice);
    }
    changed_after_sending(app, ui, &mut choice);
    match choice {
        None => {}
        Some(Choice::Open(target)) => app.online.queue_open = target,
        Some(Choice::Resume(target)) => resume_service(app, target),
        Some(Choice::Clear(target)) => cancel_waiting(app, target),
        Some(Choice::Decide(target, id, action)) => decide_items(app, target, id, action),
        Some(Choice::Resend(target)) => resend_changed(app, target),
        Some(Choice::OwnCall) => app.ask_about_open_call(None),
        Some(Choice::Overwrite(target, id)) => overwrite_one(app, target, id),
        Some(Choice::Visit(target)) => {
            let _ = open::that(service_page(app, target));
        }
    }
}

fn service_buttons(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    target: UploadTarget,
    queue: &ServiceQueue,
    choice: &mut Option<Choice>,
) {
    let lang = app.gui.appearance.language;
    let open = app.online.queue_open == Some(target);
    if queue.total() > 0 || open {
        let label = if open {
            key::QUEUE_HIDE_BTN
        } else {
            key::QUEUE_SHOW_BTN
        };
        if ui.small_button(tr(label, lang)).clicked() {
            *choice = Some(Choice::Open((!open).then_some(target)));
        }
    }
    if queue.suspended.is_some() && ui.small_button(tr(key::QUEUE_RESUME_BTN, lang)).clicked() {
        *choice = Some(Choice::Resume(target));
    }
    if queue.waiting + queue.collecting + queue.held > 0
        && ui
            .small_button(tr(key::SYNC_UPLOAD_CANCEL_BTN, lang))
            .on_hover_text(tr(key::QUEUE_CANCEL_HINT, lang))
            .clicked()
    {
        *choice = Some(Choice::Clear(target));
    }
}

/// Pozycje jednego serwisu: najpierw te, które czekają na decyzję.
fn items(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    target: UploadTarget,
    queue: &ServiceQueue,
    choice: &mut Option<Choice>,
) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    ui.add_space(8.0);
    ui.separator();
    ui.label(egui::RichText::new(target.label()).strong());
    let deciding = queue.rejected + queue.unknown;
    if deciding > 0 {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                Msg::new(key::QUEUE_ALL_DECIDE)
                    .arg("count", deciding)
                    .text(lang),
            );
            for (label, action) in ACTIONS {
                if ui.button(tr(label, lang)).clicked() {
                    *choice = Some(Choice::Decide(target, None, action));
                }
            }
            if queue.unknown > 0 && ui.button(tr(key::QUEUE_CHECK_BTN, lang)).clicked() {
                *choice = Some(Choice::Visit(target));
            }
        });
        if queue.unknown > 0 {
            ui.label(
                egui::RichText::new(tr(key::QUEUE_UNKNOWN_HINT, lang))
                    .small()
                    .color(palette.text_muted),
            );
        }
    }
    let list = &app.online.queue_list;
    if list.target != Some(target) {
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("upload_queue_items")
        .max_height(180.0)
        .show(ui, |ui| {
            egui::Grid::new("upload_queue_item_grid")
                .num_columns(4)
                .striped(true)
                .show(ui, |ui| {
                    for item in &list.items {
                        item_row(ui, target, item, lang, choice);
                    }
                });
        });
    let hidden = queue.total().saturating_sub(list.items.len());
    if hidden > 0 {
        ui.label(Msg::new(key::QUEUE_MORE).arg("count", hidden).text(lang));
    }
}

const ACTIONS: [(crate::core::i18n::Key, QueueAction); 3] = [
    (key::QUEUE_SEND_AGAIN_BTN, QueueAction::SendAgain),
    (key::QUEUE_TREAT_SENT_BTN, QueueAction::TreatAsSent),
    (key::QUEUE_REMOVE_BTN, QueueAction::Remove),
];

fn item_row(
    ui: &mut egui::Ui,
    target: UploadTarget,
    item: &QueueItem,
    lang: Language,
    choice: &mut Option<Choice>,
) {
    ui.label(format!(
        "{}  {} {}  {} {}",
        item.callsign, item.qso_date, item.time_on, item.band, item.mode
    ));
    ui.label(if item.held {
        tr(key::QUEUE_STATE_HELD, lang)
    } else {
        state_name(item.note.state, lang)
    });
    let why = item.note.why.as_deref().unwrap_or_default();
    let why = reason_text(why, lang);
    ui.add(egui::Label::new(why.as_str()).truncate())
        .on_hover_text(why);
    ui.horizontal(|ui| {
        if item.note.state.needs_decision() {
            for (label, action) in ACTIONS {
                if ui.small_button(tr(label, lang)).clicked() {
                    *choice = Some(Choice::Decide(target, Some(item.qso_id), action));
                }
            }
        } else if item.note.state != ItemState::Sending
            && ui.small_button(tr(key::QUEUE_REMOVE_BTN, lang)).clicked()
        {
            *choice = Some(Choice::Decide(
                target,
                Some(item.qso_id),
                QueueAction::Remove,
            ));
        }
    });
    ui.end_row();
}

/// QSO zmienione po wysłaniu: propozycja ponownego wysłania tam, gdzie serwis zastępuje wpis.
fn changed_after_sending(app: &SpLogApp, ui: &mut egui::Ui, choice: &mut Option<Choice>) {
    let lang = app.gui.appearance.language;
    let changed = &app.online.queue_list.changed;
    if changed.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.separator();
    ui.label(egui::RichText::new(tr(key::QUEUE_CHANGED_HEADING, lang)).strong());
    for target in UploadTarget::ALL {
        let Some(count) = changed.get(target.as_str()) else {
            continue;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{}: {count}", target.label()));
            if replaces_one_by_one(target) {
                ui.label(tr(key::QUEUE_OVERWRITE_INFO, lang));
            } else if replaces_records(target) {
                if ui.button(tr(key::QUEUE_RESEND_BTN, lang)).clicked() {
                    *choice = Some(Choice::Resend(target));
                }
            } else {
                ui.label(tr(key::QUEUE_CHANGED_INFO, lang));
            }
        });
        if replaces_one_by_one(target) {
            for qso in &app.online.queue_list.overwrite {
                ui.horizontal_wrapped(|ui| {
                    let name = Msg::new(key::QUEUE_OVERWRITE_BTN)
                        .arg("call", &qso.callsign)
                        .arg("service", target.label());
                    if ui.small_button(name.text(lang)).clicked() {
                        *choice = Some(Choice::Overwrite(target, qso.qso_id));
                    }
                    ui.label(format!(
                        "{} {}, {}, {}",
                        qso.qso_date, qso.time_on, qso.band, qso.mode
                    ));
                });
            }
        }
    }
}

/// Pytanie przed pierwszą wysyłką dziennika do serwisu.
pub(crate) fn render_first_upload(app: &mut SpLogApp, ctx: &egui::Context) {
    let lang = app.gui.appearance.language;
    let Some(question) = app.online.first_upload.as_mut() else {
        return;
    };
    let mut choice = None;
    egui::Window::new(tr(key::QUEUE_FIRST_TITLE, lang))
        .id(egui::Id::new("first_upload_question"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label(
                Msg::new(key::QUEUE_FIRST_BODY)
                    .arg("service", question.target.label())
                    .arg("count", question.unsent)
                    .arg("journal", question.journal.as_str())
                    .text(lang),
            );
            ui.add_space(8.0);
            if ui
                .button(
                    Msg::new(key::QUEUE_FIRST_ALL_BTN)
                        .arg("count", question.unsent)
                        .text(lang),
                )
                .clicked()
            {
                choice = Some(FirstUploadChoice::SendAll);
            }
            ui.horizontal(|ui| {
                let label = ui.label(tr(key::QUEUE_FIRST_DATE, lang));
                ui.add(
                    egui::TextEdit::singleline(&mut question.date)
                        .desired_width(90.0)
                        .hint_text("20260101"),
                )
                .labelled_by(label.id);
                let valid = history_date(&question.date).is_some();
                if ui
                    .add_enabled(
                        valid,
                        egui::Button::new(tr(key::QUEUE_FIRST_OLDER_BTN, lang)),
                    )
                    .clicked()
                {
                    choice = Some(FirstUploadChoice::TreatOlderAsSent);
                }
            });
            if ui.button(tr(key::BTN_CANCEL, lang)).clicked() {
                choice = Some(FirstUploadChoice::Cancel);
            }
        });
    if let Some(choice) = choice {
        answer_first_upload(app, choice);
    }
}

/// Element paska stanu: tylko wtedy, gdy kolejka czeka na decyzję operatora.
pub(crate) fn status_item(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let count = app.services.uploads.decisions();
    if count == 0 {
        return;
    }
    let lang = app.gui.appearance.language;
    let text = Msg::new(key::QUEUE_STATUSBAR)
        .arg("count", count)
        .text(lang);
    let color = ui.palette().warning;
    if ui
        .link(
            egui::RichText::new(text)
                .size(crate::gui::theme::TEXT_CAPTION)
                .color(color),
        )
        .on_hover_text(tr(key::QUEUE_STATUSBAR_HINT, lang))
        .clicked()
    {
        app.online.show_online_sync_window = true;
        app.online.active_tab = crate::gui::state::SyncTab::Queue;
    }
    ui.separator();
}
