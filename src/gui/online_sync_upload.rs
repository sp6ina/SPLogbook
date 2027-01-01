// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wysyłka z okna programu (F-20, `v1.6.0` #4 `4B`).
//!
//! Przycisk nie wysyła niczego sam: dopisuje niewysłane QSO **aktywnego dziennika** do kolejki w
//! bazie ([`crate::core::database::upload_queue`]) i budzi wykonawcę
//! ([`crate::cloud::upload_worker`]). Zakres to zawsze cały jawny zbiór QSO bez znacznika
//! wysłania, nigdy „ostatnie N”. Brak aktywnego dziennika jest odmową. Praca na bazie idzie w
//! osobnym wątku, więc okno nie czeka na duży dziennik.

use crate::cloud::scheduler::{old_queue_path, read_old_queue, retire_old_queue};
use crate::cloud::upload_checkpoint::{RecoveryAction, recovery_action};
use crate::cloud::upload_plan::{JournalId, UploadTarget};
use crate::cloud::upload_worker::{UploadCredentials, UploadEvent};
use crate::core::database::upload_checkpoint::{CheckpointError, InterruptedUploadPlan};
use crate::core::database::upload_queue::{Enqueue, QueueAction};
use crate::core::database::{DbError, DbHandle, LogDatabase};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::upload_outcome::{
    REASON_FILE, REASON_HTTPS, REASON_INTERRUPTED, REASON_JOURNAL, REASON_OLD_QUEUE,
    REASON_RESTORED, read_other_call,
};
use crate::gui::app::SpLogApp;
use crate::gui::state::online_sync::SyncEffect;
use std::path::Path;

/// Ile nierozpoznanych QSO ze starej kolejki pokazać z nazwy.
const NAMED_QSOS: usize = 20;

/// Pytanie przed pierwszą wysyłką dziennika do serwisu, o którym program nic nie wie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstUpload {
    pub target: UploadTarget,
    pub journal: JournalId,
    pub unsent: usize,
    /// Pole daty w oknie (`RRRRMMDD`).
    pub date: String,
}

/// Odpowiedź operatora na [`FirstUpload`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstUploadChoice {
    SendAll,
    TreatOlderAsSent,
    Cancel,
}

/// Skutek pracy na kolejce zleconej z okna.
#[derive(Default)]
struct Done {
    marked: Vec<i64>,
    say: Option<(Msg, bool)>,
    ask: Option<FirstUpload>,
}

/// Serwisy, dla których program przed `4B` nie zapisywał, co już wysłał.
const fn had_no_history(target: UploadTarget) -> bool {
    !matches!(target, UploadTarget::Lotw | UploadTarget::Eqsl)
}

fn history_key(journal: &JournalId, target: UploadTarget) -> String {
    format!("{}/{}", journal.as_str(), target.as_str())
}

fn push_log(app: &mut SpLogApp, text: String) {
    app.online.online_sync_logs.push(text);
}

/// Powód z kolejki: zdanie programu w języku operatora albo odpowiedź serwisu bez zmian.
pub(crate) fn reason_text(reason: &str, lang: Language) -> String {
    match reason {
        REASON_INTERRUPTED => tr(key::QUEUE_REASON_INTERRUPTED, lang).to_string(),
        REASON_OLD_QUEUE => tr(key::QUEUE_REASON_OLD_QUEUE, lang).to_string(),
        REASON_RESTORED => tr(key::QUEUE_REASON_RESTORED, lang).to_string(),
        REASON_HTTPS => tr(key::QUEUE_REASON_HTTPS, lang).to_string(),
        REASON_FILE => tr(key::QUEUE_REASON_FILE, lang).to_string(),
        REASON_JOURNAL => tr(key::QUEUE_REASON_JOURNAL, lang).to_string(),
        other => read_other_call(other).map_or_else(
            || other.to_string(),
            |(own, journal, answer)| {
                Msg::new(key::QUEUE_REASON_OTHER_CALL)
                    .arg("own", own)
                    .arg("journal", journal)
                    .arg("answer", answer)
                    .text(lang)
            },
        ),
    }
}

/// Wykonuje pracę na kolejce poza wątkiem okna, odświeża migawkę i budzi serwis.
fn on_queue(
    app: &SpLogApp,
    target: UploadTarget,
    work: impl FnOnce(&LogDatabase) -> Result<Done, DbError> + Send + 'static,
) {
    let (db, uploads) = (app.services.db.clone(), app.services.uploads.clone());
    let (logs, effects) = (
        app.online.sync_log_tx.clone(),
        app.online.sync_effect_tx.clone(),
    );
    let lang = app.gui.appearance.language;
    std::thread::spawn(move || {
        let result = db.write_blocking(|db| Ok((work(db), db.upload_queue_summary()?)));
        match result.and_then(|(done, summary)| Ok((done?, summary))) {
            Ok((done, summary)) => {
                uploads.publish(summary);
                uploads.wake(target);
                if !done.marked.is_empty() {
                    let _ = effects.send(SyncEffect::InvalidateRows(done.marked));
                }
                if let Some(ask) = done.ask {
                    let _ = effects.send(SyncEffect::AskFirstUpload(ask));
                }
                if let Some((msg, good)) = done.say {
                    let _ = logs.send((msg.text(lang), good));
                }
            }
            Err(error) => {
                log::error!("upload queue ({}): {error}", target.as_str());
                let text = Msg::new(key::SYNC_UPLOAD_DB_ERROR)
                    .arg("service", target.label())
                    .text(lang);
                let _ = logs.send((text, false));
            }
        }
    });
}

fn queued_message(target: UploadTarget, journal: &JournalId, queued: usize) -> Msg {
    if queued == 0 {
        Msg::new(key::SYNC_UPLOAD_NOTHING_TO_SEND)
            .arg("service", target.label())
            .arg("journal", journal.as_str())
    } else {
        Msg::new(key::QUEUE_ADDED)
            .arg("service", target.label())
            .arg("count", queued)
            .arg("journal", journal.as_str())
    }
}

/// Dopisuje niewysłane QSO aktywnego dziennika do kolejki serwisu. Przed pierwszą wysyłką do
/// serwisu bez zapisanej historii najpierw pyta ([`FirstUpload`]).
pub(crate) fn start_upload(app: &mut SpLogApp, target: UploadTarget, lang: Language) {
    let Ok(journal) = JournalId::new(&app.active_journal.id) else {
        let text = Msg::new(key::SYNC_UPLOAD_NO_JOURNAL).arg("service", target.label());
        push_log(app, text.text(lang));
        return;
    };
    app.apply_upload_settings();
    let ask = had_no_history(target)
        && !app
            .config
            .upload_history_decided
            .contains(&history_key(&journal, target));
    on_queue(app, target, move |db| {
        if ask {
            let (unsent, sent) = db.upload_history(&journal, target)?;
            if unsent > 0 && sent == 0 {
                return Ok(Done {
                    ask: Some(FirstUpload {
                        target,
                        journal,
                        unsent,
                        date: String::new(),
                    }),
                    ..Done::default()
                });
            }
        }
        let queued = db.enqueue_unsent(&journal, target)?;
        Ok(Done {
            say: Some((queued_message(target, &journal, queued), queued > 0)),
            ..Done::default()
        })
    });
}

/// Data z pola pytania: osiem cyfr istniejącego dnia.
pub(crate) fn history_date(text: &str) -> Option<String> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    jiff::civil::Date::strptime("%Y%m%d", &digits).ok()?;
    (digits.len() == 8).then_some(digits)
}

/// Wykonuje odpowiedź na pytanie przed pierwszą wysyłką i ją zapamiętuje.
pub(crate) fn answer_first_upload(app: &mut SpLogApp, choice: FirstUploadChoice) {
    let Some(question) = app.online.first_upload.take() else {
        return;
    };
    let older = match choice {
        FirstUploadChoice::Cancel => return,
        FirstUploadChoice::SendAll => None,
        FirstUploadChoice::TreatOlderAsSent => {
            let date = history_date(&question.date);
            if date.is_none() {
                app.online.first_upload = Some(question);
                return;
            }
            date
        }
    };
    let FirstUpload {
        target, journal, ..
    } = question;
    app.config
        .upload_history_decided
        .push(history_key(&journal, target));
    app.save_station_config();
    on_queue(app, target, move |db| {
        let marked = match &older {
            Some(date) => db.treat_older_as_sent(&journal, target, date)?,
            None => Vec::new(),
        };
        let queued = db.enqueue_unsent(&journal, target)?;
        Ok(Done {
            marked,
            say: Some((queued_message(target, &journal, queued), true)),
            ask: None,
        })
    });
}

/// Decyzja o pozycjach kolejki: jednej (`qso_id`) albo wszystkich, które na nią czekają.
pub(crate) fn decide_items(
    app: &SpLogApp,
    target: UploadTarget,
    qso_id: Option<i64>,
    action: QueueAction,
) {
    on_queue(app, target, move |db| {
        let ids = db.decide_queue_items(target, qso_id, action)?;
        Ok(Done {
            marked: if action == QueueAction::TreatAsSent {
                ids
            } else {
                Vec::new()
            },
            ..Done::default()
        })
    });
}

/// Usuwa z kolejki to, co jeszcze nie wyszło. Paczka w drodze dokończy się i zapisze wynik.
pub(crate) fn cancel_waiting(app: &SpLogApp, target: UploadTarget) {
    on_queue(app, target, move |db| {
        let count = db.clear_waiting_uploads(target)?;
        let msg = Msg::new(key::QUEUE_CANCELLED)
            .arg("service", target.label())
            .arg("count", count);
        Ok(Done {
            say: Some((msg, false)),
            ..Done::default()
        })
    });
}

/// „Wznów” przy serwisie wstrzymanym po odmowie.
pub(crate) fn resume_service(app: &SpLogApp, target: UploadTarget) {
    if target == UploadTarget::ClubLog {
        app.services.uploads.clublog_budget().allow_again();
    }
    on_queue(app, target, move |db| {
        db.resume_upload_service(target)?;
        Ok(Done::default())
    });
}

/// Dopisuje QSO, których według porównania nie ma w serwisie.
pub(crate) fn send_missing(app: &SpLogApp, target: UploadTarget, ids: Vec<i64>) {
    let Ok(journal) = JournalId::new(&app.active_journal.id) else {
        return;
    };
    on_queue(app, target, move |db| {
        let queued = db.enqueue_missing(&journal, target, &ids)?;
        Ok(Done {
            marked: ids,
            say: Some((queued_message(target, &journal, queued), queued > 0)),
            ask: None,
        })
    });
}

/// Nadpisuje w serwisie jedno QSO, które zmieniło się po wysłaniu.
pub(crate) fn overwrite_one(app: &SpLogApp, target: UploadTarget, qso_id: i64) {
    on_queue(app, target, move |db| {
        db.enqueue_upload(qso_id, target, Enqueue::Again)?;
        Ok(Done::default())
    });
}

/// Dopisuje QSO zmienione po wysłaniu, żeby serwis dostał nową treść.
pub(crate) fn resend_changed(app: &SpLogApp, target: UploadTarget) {
    let Ok(journal) = JournalId::new(&app.active_journal.id) else {
        return;
    };
    on_queue(app, target, move |db| {
        let queued = db.enqueue_changed(&journal, target)?;
        Ok(Done {
            say: Some((queued_message(target, &journal, queued), queued > 0)),
            ..Done::default()
        })
    });
}

impl SpLogApp {
    /// Przekazuje kolejce dane logowania i włączone serwisy. Wywoływane po zapisie ustawień i
    /// przed wysyłką, nie przy każdej literze. Zmiana danych wznawia wstrzymany serwis.
    pub(crate) fn apply_upload_settings(&mut self) {
        let credentials = UploadCredentials::from_config(&self.config);
        let on = |target: &UploadTarget| {
            let config = &self.config;
            let wanted = match target {
                UploadTarget::Lotw => config.live_auto_upload_lotw,
                UploadTarget::Eqsl => config.live_auto_upload_eqsl,
                UploadTarget::ClubLog => config.live_auto_upload_clublog,
                UploadTarget::Qrz => config.live_auto_upload_qrz,
                UploadTarget::HamQth => config.live_auto_upload_hamqth,
                UploadTarget::Cloudlog => config.live_auto_upload_cloudlog,
                UploadTarget::HrdLog => config.live_auto_upload_hrdlog,
            };
            wanted && credentials.configured(*target)
        };
        let enabled: Vec<UploadTarget> = UploadTarget::ALL.into_iter().filter(on).collect();
        self.services
            .ingestor
            .live_uploads()
            .set(&enabled, u64::from(self.config.lotw_collect_minutes) * 60);
        let view = self.services.uploads.view();
        for target in self.services.uploads.set_credentials(credentials) {
            if view.of(target).suspended.is_some() {
                resume_service(self, target);
            } else {
                self.services.uploads.wake(target);
            }
        }
    }

    /// Wyniki wykonawcy kolejki: odświeżenie wierszy, wpis w logu, ostrzeżenie o odmowie.
    pub fn poll_upload_events(&mut self) {
        let lang = self.gui.appearance.language;
        let events: Vec<UploadEvent> = self
            .online
            .upload_events
            .as_ref()
            .map(|events| events.try_iter().take(200).collect())
            .unwrap_or_default();
        for event in events {
            match event {
                UploadEvent::Marked(ids) => self.log.pages.invalidate(&ids),
                UploadEvent::Settled {
                    target,
                    sent,
                    rejected,
                    unknown,
                    reason,
                } => {
                    let mut text = Msg::new(key::QUEUE_SETTLED)
                        .arg("service", target.label())
                        .arg("sent", sent)
                        .arg("rejected", rejected)
                        .arg("unknown", unknown)
                        .text(lang);
                    if let Some(reason) = reason {
                        text.push(' ');
                        text.push_str(&reason_text(&reason, lang));
                    }
                    let _ = self
                        .online
                        .sync_log_tx
                        .send((text, rejected + unknown == 0));
                }
                UploadEvent::NotSaved { target } => {
                    let text = Msg::new(key::QUEUE_NOT_SAVED)
                        .arg("service", target.label())
                        .text(lang);
                    push_log(self, text.clone());
                    self.report_warning(text);
                }
                UploadEvent::Suspended { target, reason } => {
                    let text = Msg::new(key::QUEUE_SUSPENDED)
                        .arg("service", target.label())
                        .arg("reason", reason_text(&reason, lang))
                        .text(lang);
                    push_log(self, text.clone());
                    self.report_warning(text);
                }
            }
        }
    }

    /// Uruchamia wykonawców kolejki. Stara kolejka z pliku jest przenoszona wcześniej.
    pub(crate) fn start_uploads(&mut self) {
        let lang = self.gui.appearance.language;
        for (text, good) in migrate_old_queue(&self.services.db, &old_queue_path(), lang) {
            if good {
                push_log(self, text);
            } else {
                push_log(self, text.clone());
                self.report_warning(text);
            }
        }
        self.services.uploads.start();
    }
}

/// Przenosi kolejkę z pliku sprzed `4B` do bazy; komunikaty dla operatora. Plik dostaje nową
/// nazwę dopiero po zapisie w bazie, a uszkodzony zostaje na miejscu.
pub(crate) fn migrate_old_queue(db: &DbHandle, path: &Path, lang: Language) -> Vec<(String, bool)> {
    let items = match read_old_queue(path) {
        Ok(None) => return Vec::new(),
        Ok(Some(items)) => items,
        Err(error) => {
            let text = Msg::new(key::QUEUE_OLD_FILE_DAMAGED)
                .arg("path", path.display())
                .arg("err", error);
            return vec![(text.text(lang), false)];
        }
    };
    let total = items.len();
    let unknown = match db.write_blocking(move |db| db.import_old_queue(items)) {
        Ok(unknown) => unknown,
        Err(error) => {
            let text = Msg::new(key::QUEUE_OLD_FILE_DAMAGED)
                .arg("path", path.display())
                .arg("err", error);
            return vec![(text.text(lang), false)];
        }
    };
    let kept = match retire_old_queue(path) {
        Ok(kept) => kept,
        Err(error) => {
            log::error!("old upload queue {}: {error}", path.display());
            path.to_path_buf()
        }
    };
    let mut said = Vec::new();
    if total > unknown.len() {
        let text = Msg::new(key::QUEUE_OLD_FILE_MOVED)
            .arg("count", total - unknown.len())
            .arg("path", kept.display());
        said.push((text.text(lang), true));
    }
    if !unknown.is_empty() {
        let mut names: Vec<String> = unknown
            .iter()
            .take(NAMED_QSOS)
            .map(|item| {
                format!(
                    "{} {} {} ({})",
                    item.qso.callsign,
                    item.qso.qso_date,
                    item.qso.time_on,
                    item.target.label()
                )
            })
            .collect();
        if unknown.len() > NAMED_QSOS {
            names.push("…".to_string());
        }
        let text = Msg::new(key::QUEUE_OLD_FILE_UNKNOWN)
            .arg("count", unknown.len())
            .arg("list", names.join(", "))
            .arg("path", kept.display());
        said.push((text.text(lang), false));
    }
    said
}

/// Błąd uchwytu bazy jako błąd checkpointu (komunikat dla operatora).
fn handle_error(error: &crate::core::database::DbError) -> CheckpointError {
    CheckpointError::Database(error.to_string())
}

/// Próby kolejki przerwane w locie dostają wynik nieznany. Bez sieci.
pub(crate) fn recover_queue(db: &DbHandle, logs: &mut Vec<String>, lang: Language, now: u64) {
    let recovered = db
        .write_blocking(move |db| Ok(db.recover_upload_queue(now)))
        .unwrap_or_else(|error| Err(handle_error(&error)));
    match recovered {
        Ok(results) => {
            let waiting: usize = results.iter().map(|result| result.waiting).sum();
            let unknown: usize = results.iter().map(|result| result.unknown).sum();
            if waiting + unknown > 0 {
                let text = Msg::new(key::QUEUE_RECOVERED)
                    .arg("waiting", waiting)
                    .arg("unknown", unknown)
                    .text(lang);
                log::warn!("{text}");
                logs.push(text);
            }
        }
        Err(error) => log::error!("upload queue recovery: {error}"),
    }
}

/// F-20R: odtwarza trwałe checkpointy uploadu po restarcie.
///
/// Wyłącznie operacje lokalne: żadnego transportu, żadnego ponowienia.
/// `InFlight` → `Unknown`, `Committing` → `RecoveryRequired`, `Accepted` →
/// dokończenie lokalnego zapisu statusu i daty z trwałego dowodu, `Completed` →
/// nigdy nie wysyłane ponownie.
///
/// Zwraca plany przerwane przed końcem (F-07), które operator może wznowić albo odrzucić.
pub(crate) fn recover_upload_checkpoints_after_restart(
    db: &crate::core::database::DbHandle,
    logs: &mut Vec<String>,
    lang: Language,
) -> Vec<InterruptedUploadPlan> {
    let now = crate::cloud::scheduler::now_unix();
    recover_queue(db, logs, lang, now);
    let recovered = db
        .write_blocking(move |db| Ok(db.recover_upload_checkpoints(now)))
        .unwrap_or_else(|error| Err(handle_error(&error)));
    let reports = match recovered {
        Ok(reports) => reports,
        Err(error) => {
            log::error!("F-20R: recovery checkpointow uploadu nie powiodlo sie: {error}");
            return Vec::new();
        }
    };
    for report in reports {
        if report.batches_recovered_to_unknown > 0 {
            let message = Msg::new(key::SYNC_UPLOAD_RECOVERED_UNKNOWN)
                .arg("service", report.target.label())
                .arg("count", report.batches_recovered_to_unknown)
                .arg("plan", &report.plan_id)
                .text(lang);
            log::warn!("{message}");
            logs.push(message);
        }
        if report.batches_committed_locally > 0 {
            let message = Msg::new(key::SYNC_UPLOAD_RECOVERED_COMMITTED)
                .arg("service", report.target.label())
                .arg("count", report.batches_committed_locally)
                .arg("plan", &report.plan_id)
                .text(lang);
            log::info!("{message}");
            logs.push(message);
        }
        if report.needs_manual_reconciliation() {
            let message = Msg::new(key::SYNC_UPLOAD_NEEDS_MANUAL)
                .arg("service", report.target.label())
                .arg("plan", &report.plan_id)
                .arg("count", report.batches_requiring_manual_reconciliation)
                .text(lang);
            log::warn!("{message}");
            logs.push(message);
        }
    }
    let interrupted = load_interrupted_plans(db);
    if !interrupted.is_empty() {
        let message = Msg::new(key::SYNC_INTERRUPTED_FOUND)
            .arg("count", interrupted.len())
            .text(lang);
        log::info!("{message}");
        logs.push(message);
    }
    interrupted
}

/// Przerwane plany z bazy (F-07); błąd bazy daje pustą listę i wpis w logu.
fn load_interrupted_plans(db: &crate::core::database::DbHandle) -> Vec<InterruptedUploadPlan> {
    db.read_blocking(|db| Ok(db.interrupted_upload_plans()))
        .unwrap_or_else(|error| Err(handle_error(&error)))
        .unwrap_or_else(|error| {
            log::error!("F-07: lista przerwanych wysylek niedostepna: {error}");
            Vec::new()
        })
}

/// Praca na przerwanych planach poza wątkiem okna: zajęta baza nie zatrzymuje programu.
/// `work` zwraca zdanie do dziennika zdarzeń i serwis, którego kolejkę trzeba obudzić.
fn on_plans(
    app: &mut SpLogApp,
    work: impl FnOnce(&DbHandle) -> (Option<String>, Option<UploadTarget>) + Send + 'static,
) {
    if std::mem::replace(&mut app.online.plans_busy, true) {
        return;
    }
    let (db, uploads) = (app.services.db.clone(), app.services.uploads.clone());
    let effects = app.online.sync_effect_tx.clone();
    std::thread::spawn(move || {
        let (say, target) = work(&db);
        if let Some(target) = target {
            uploads.wake(target);
        }
        let _ = effects.send(SyncEffect::PlansListed(load_interrupted_plans(&db), say));
    });
}

impl SpLogApp {
    pub(crate) fn finish_interrupted_plans(
        &mut self,
        plans: Vec<InterruptedUploadPlan>,
        say: Option<String>,
    ) {
        self.online.plans_busy = false;
        self.online.interrupted_plans = plans;
        let listed = |id: &String| {
            let plans = &self.online.interrupted_plans;
            plans.iter().any(|item| item.plan.plan_id == *id)
        };
        if !self.online.pending_discard.as_ref().is_some_and(listed) {
            self.online.pending_discard = None;
        }
        if let Some(say) = say {
            push_log(self, say);
        }
    }
}

/// Odświeża listę przerwanych planów w oknie Online Sync (F-07).
pub(crate) fn refresh_interrupted_plans(app: &mut SpLogApp) {
    on_plans(app, |_| (None, None));
}

/// Wznawia plan przerwany przed `4B` (F-07): QSO z paczek, które jeszcze nie poszły, przechodzą
/// do kolejki, a plan się kończy. Paczki zakończone i o niepewnym wyniku nie są wysyłane.
pub(crate) fn resume_interrupted_plan(app: &mut SpLogApp, plan_id: &str, lang: Language) {
    let plan = plan_id.to_string();
    let now = crate::cloud::scheduler::now_unix();
    on_plans(app, move |db| {
        let id = plan.clone();
        let moved = db
            .write_blocking(move |db| Ok(move_plan_to_queue(db, &id, now)))
            .unwrap_or_else(|error| Err(handle_error(&error)));
        let target = moved.as_ref().ok().map(|moved| moved.target);
        let message = match moved {
            Ok(moved) => {
                let mut text = Msg::new(key::SYNC_RESUME_STARTED)
                    .arg("service", moved.target.label())
                    .arg("count", moved.waiting)
                    .text(lang);
                if moved.uncertain > 0 {
                    let more = Msg::new(key::SYNC_RESUME_UNCERTAIN).arg("count", moved.uncertain);
                    text.push(' ');
                    text.push_str(&more.text(lang));
                }
                text
            }
            Err(CheckpointError::RecordsAlreadySent { count, .. }) => {
                Msg::new(key::SYNC_RESUME_ALREADY_SENT)
                    .arg("plan", plan)
                    .arg("count", count)
                    .text(lang)
            }
            Err(error) => Msg::new(key::SYNC_RESUME_FAILED)
                .arg("plan", plan)
                .arg("err", error)
                .text(lang),
        };
        (Some(message), target)
    });
}

/// Co przeszło z przerwanego planu do kolejki.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MovedPlan {
    pub target: UploadTarget,
    /// QSO, które jeszcze nie wyszły.
    pub waiting: usize,
    /// QSO o niepewnym wyniku: czekają na decyzję operatora.
    pub uncertain: usize,
}

/// Przenosi plan do kolejki w jednej transakcji i go kończy.
pub(crate) fn move_plan_to_queue(
    db: &LogDatabase,
    plan_id: &str,
    now: u64,
) -> Result<MovedPlan, CheckpointError> {
    let tx = db.write_tx()?;
    let (plan, checkpoint) = db.restore_interrupted_upload_plan(plan_id)?;
    let (mut moved, mut uncertain) = (0, 0);
    for (batch, saved) in plan.batches().iter().zip(&checkpoint.batches) {
        match recovery_action(saved.state) {
            RecoveryAction::Resume => {
                for id in batch.record_ids() {
                    moved += usize::from(db.enqueue_upload(*id, plan.target(), Enqueue::Now)?);
                }
            }
            // Dowód przyjęcia już jest: brakuje tylko lokalnego zapisu.
            RecoveryAction::CommitLocalOnly => {
                db.commit_batch_acceptance_with_dates(plan_id, saved.ordinal, now)?;
            }
            // Plan zaraz zniknie z listy, a te QSO nie mogą zniknąć razem z nim.
            RecoveryAction::ManualReconciliation | RecoveryAction::FailClosedUnknown => {
                uncertain += db.enqueue_uncertain(batch.record_ids(), plan.target())?;
            }
            RecoveryAction::NeverResend => {}
        }
    }
    db.cancel_upload_plan(plan_id, now)?;
    tx.commit()?;
    Ok(MovedPlan {
        target: plan.target(),
        waiting: moved,
        uncertain,
    })
}

/// Odrzuca przerwany plan (F-07): jego niewysłane paczki zostają anulowane i nie są
/// wysyłane. Zapis planu i wyniki zakończonych paczek zostają w bazie.
pub(crate) fn discard_interrupted_plan(app: &mut SpLogApp, plan_id: &str, lang: Language) {
    app.online.pending_discard = None;
    let (plan, now) = (plan_id.to_string(), crate::cloud::scheduler::now_unix());
    on_plans(app, move |db| {
        let id = plan.clone();
        let cancelled = db
            .write_blocking(move |db| Ok(db.cancel_upload_plan(&id, now)))
            .unwrap_or_else(|error| Err(handle_error(&error)));
        let message = match cancelled {
            Ok(done) => Msg::new(key::SYNC_PLAN_DISCARDED)
                .arg("service", done.target.label())
                .arg("plan", plan),
            Err(error) => Msg::new(key::SYNC_DISCARD_FAILED)
                .arg("plan", plan)
                .arg("err", error),
        };
        (Some(message.text(lang)), None)
    });
}
