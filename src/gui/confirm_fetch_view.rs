// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pobieranie potwierdzeń w oknie (`v1.6.0` #4, `4B`): polecenia, wynik jako lista i poprawki
//! operatora. Sieć, plik i baza są w tle; klatka czyta tylko to, co już przyszło.

use crate::cloud::confirm_fetch::{
    FetchDone, FetchEndpoints, FetchError, FetchJob, fetch, recheck_pending,
};
use crate::core::confirm_sync::{
    ConfirmService, ConfirmStore, FullReason, NEW_QSOS, Pending, PendingReason, Since,
};
use crate::core::database::confirm_match::{Applied, ConfirmScope, Gain, fill_changes};
use crate::core::database::{ChangeOrigin, QsoDelta};
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::qso_change::OnConflict;
use crate::gui::app::SpLogApp;
use crate::gui::log_compare_view::CompareResult;
use crate::gui::state::history::LogChange;
use crate::gui::state::online_sync::{BusyGuard, SyncEffect};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Ile QSO uzupełnia jedno kliknięcie; tyle mieści jedno działanie do cofnięcia.
const FILL_AT_ONCE: usize = 2_000;

/// Stan jednego serwisu pokazywany w zakładce.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchSummary {
    pub fetched_at: u64,
    pub last_new: usize,
    pub waiting: usize,
    pub overflow: bool,
}

/// Które czekające potwierdzenia sprawdzić ponownie po zmianach w dzienniku.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Recheck {
    #[default]
    Nothing,
    Calls(HashSet<String>),
    Everything,
}

/// Okno wyniku: ostatni pobór albo sama lista czekających.
#[derive(Debug, Clone)]
pub struct ConfirmResult {
    pub service: ConfirmService,
    pub journal: String,
    pub done: Option<FetchDone>,
    pub pending: Vec<Pending>,
}

/// Stan pobierania potwierdzeń w oknie programu.
#[derive(Debug)]
pub struct ConfirmUi {
    /// `None`, dopóki program nie wystartował w tle.
    pub store: Option<Arc<ConfirmStore>>,
    pub endpoints: FetchEndpoints,
    /// „Przerwij” osobno dla każdego serwisu, w kolejności [`ConfirmService::ALL`].
    pub stop: [Arc<AtomicBool>; ConfirmService::ALL.len()],
    pub result: Option<ConfirmResult>,
    pub comparison: Option<CompareResult>,
    /// Podsumowania dziennika `summary_of`, w kolejności [`ConfirmService::ALL`].
    pub summary: [Option<FetchSummary>; ConfirmService::ALL.len()],
    pub summary_of: String,
    pub recheck: Recheck,
    pub recheck_busy: Arc<AtomicBool>,
}

impl Default for ConfirmUi {
    fn default() -> Self {
        Self {
            store: None,
            endpoints: FetchEndpoints::official(),
            stop: Default::default(),
            result: None,
            comparison: None,
            summary: Default::default(),
            summary_of: String::new(),
            recheck: Recheck::Nothing,
            recheck_busy: Arc::default(),
        }
    }
}

impl ConfirmUi {
    /// Zapamiętuje, które znaki zmieniły się w dzienniku.
    pub fn note_delta(&mut self, delta: &QsoDelta) {
        if self.summary.iter().flatten().all(|s| s.waiting == 0) {
            return;
        }
        match (delta, &mut self.recheck) {
            (_, Recheck::Everything) => {}
            (QsoDelta::JournalReset { .. }, recheck) => *recheck = Recheck::Everything,
            (_, recheck) => {
                let changes = delta.changes().iter();
                let calls = changes
                    .filter_map(|change| change.after())
                    .map(|qso| qso.callsign.trim().to_uppercase());
                match recheck {
                    Recheck::Calls(known) => known.extend(calls),
                    _ => *recheck = Recheck::Calls(calls.collect()),
                }
            }
        }
    }

    pub(crate) fn summary_for(&self, service: ConfirmService) -> Option<&FetchSummary> {
        self.summary[service as usize].as_ref()
    }

    pub(crate) const fn stop_flag(&mut self, service: ConfirmService) -> &mut Arc<AtomicBool> {
        &mut self.stop[service as usize]
    }
}

fn reason_key(reason: FullReason) -> Option<Key> {
    Some(match reason {
        FullReason::Asked => return None,
        FullReason::First => key::CONFIRM_FULL_FIRST,
        FullReason::OtherLogin => key::CONFIRM_FULL_LOGIN,
        FullReason::OtherQuery => key::CONFIRM_FULL_QUERY,
        FullReason::OtherDatabase => key::CONFIRM_FULL_DATABASE,
        FullReason::Overflow => key::CONFIRM_FULL_OVERFLOW,
        FullReason::NewOwnCall => key::CONFIRM_FULL_OWN_CALL,
        FullReason::NoMarker => key::CONFIRM_FULL_NO_MARKER,
    })
}

const fn pending_key(reason: PendingReason) -> Key {
    match reason {
        PendingReason::NoQso => key::CONFIRM_REASON_NO_QSO,
        PendingReason::OtherTime => key::CONFIRM_REASON_TIME,
        PendingReason::OtherBand => key::CONFIRM_REASON_BAND,
        PendingReason::OtherMode => key::CONFIRM_REASON_MODE,
        PendingReason::Ambiguous => key::CONFIRM_REASON_AMBIGUOUS,
    }
}

impl SpLogApp {
    /// Wczytuje plik ze znacznikami i uruchamia włączone pobory przy starcie.
    pub(crate) fn start_confirmations(&mut self, data_dir: &std::path::Path) {
        let store = ConfirmStore::load(&data_dir.join("confirmations.json"));
        self.online.confirm.store = Some(Arc::new(store));
        // Kolejka i pobory liczą żądania do Club Log razem.
        self.online.confirm.endpoints.clublog_budget = self.services.uploads.clublog_budget();
        let now = crate::cloud::scheduler::now_unix();
        for service in ConfirmService::ALL {
            let wanted = match service {
                ConfirmService::Lotw => self.config.lotw_fetch_daily,
                ConfirmService::Eqsl => self.config.eqsl_fetch_daily,
                ConfirmService::Qrz | ConfirmService::ClubLog | ConfirmService::Wavelog => false,
            };
            if !wanted || self.confirm_login(service).is_none() {
                continue;
            }
            let store = self.online.confirm.store.clone();
            let due = store.map(|store| store.claim_daily(service, &self.active_journal.id, now));
            match due {
                Some(Ok(true)) => self.start_confirm_fetch(service, false),
                Some(Err(error)) => log::warn!("daily {} download: {error}", service.label()),
                _ => {}
            }
        }
    }

    /// Czy serwis ma komplet danych do odczytu. Cloudlog nie oddaje dziennika, więc liczy się
    /// tylko serwer rozpoznany jako Wavelog.
    pub(crate) fn can_fetch(&self, service: ConfirmService) -> bool {
        let reads = service != ConfirmService::Wavelog || self.config.cloudlog_is_wavelog;
        reads && self.confirm_login(service).is_some()
    }

    /// Login i hasło serwisu; `None`, gdy czegoś brakuje. QRZ ma sam klucz dziennika.
    fn confirm_login(&self, service: ConfirmService) -> Option<(String, String)> {
        let (login, password) = match service {
            ConfirmService::Qrz => {
                let key = self.config.qrz_api_key.trim();
                return (!key.is_empty()).then(|| (String::new(), key.to_string()));
            }
            ConfirmService::ClubLog => {
                let access = self.clublog_access()?;
                return Some((access.log_call().to_string(), String::new()));
            }
            ConfirmService::Wavelog => {
                let server = self.wavelog_server()?;
                return Some((server.login(), String::new()));
            }
            ConfirmService::Lotw => (&self.config.lotw_username, &self.config.lotw_password),
            ConfirmService::Eqsl => (&self.config.eqsl_username, &self.config.eqsl_password),
        };
        let ready = !login.trim().is_empty() && !password.is_empty();
        ready.then(|| (login.trim().to_string(), password.clone()))
    }

    /// Zlecenie poboru dla aktywnego dziennika. Bez danych logowania mówi, czego brakuje.
    pub(crate) fn confirm_job(
        &mut self,
        service: ConfirmService,
        everything: bool,
    ) -> Option<FetchJob> {
        let Some((login, password)) = self.confirm_login(service) else {
            let lang = self.gui.appearance.language;
            let missing = match service {
                ConfirmService::Qrz => key::SYNC_QRZ_MISSING_API_KEY,
                ConfirmService::Lotw => key::SYNC_LOTW_MISSING_CREDS,
                ConfirmService::Eqsl => key::SYNC_EQSL_MISSING_CREDS,
                ConfirmService::Wavelog => key::SYNC_CLOUDLOG_MISSING_CREDS,
                // Powiedział to już odczyt tokenu.
                ConfirmService::ClubLog => return None,
            };
            let _ = self
                .online
                .sync_log_tx
                .send((tr(missing, lang).to_string(), false));
            return None;
        };
        let stop: Arc<AtomicBool> = Arc::default();
        *self.online.confirm.stop_flag(service) = Arc::clone(&stop);
        Some(FetchJob {
            scope: ConfirmScope {
                service,
                journal: self.active_journal.id.clone(),
                journal_call: self.active_journal.station_callsign.clone(),
            },
            login,
            password,
            clublog: (service == ConfirmService::ClubLog)
                .then(|| self.clublog_access())
                .flatten(),
            wavelog: (service == ConfirmService::Wavelog)
                .then(|| self.wavelog_server())
                .flatten(),
            detail: self.config.lotw_fetch_detail,
            everything,
            stop,
        })
    }

    /// Pobiera potwierdzenia aktywnego dziennika w tle.
    pub(crate) fn start_confirm_fetch(&mut self, service: ConfirmService, everything: bool) {
        if self.online.fetch_busy(service).load(Ordering::SeqCst) {
            return;
        }
        let Some(store) = self.online.confirm.store.clone() else {
            return;
        };
        let Some(job) = self.confirm_job(service, everything) else {
            return;
        };
        let guard = BusyGuard::take(self.online.fetch_busy(service));
        let (db, effects) = (self.services.db.clone(), self.online.sync_effect_tx.clone());
        let endpoints = self.online.confirm.endpoints.clone();
        tokio::spawn(async move {
            let result = fetch(db, store, job, endpoints).await;
            // Kolejny pobór może ruszyć dopiero po odebraniu wyniku przez okno.
            let _ = effects.send(SyncEffect::Fetched(service, Box::new(result)));
            drop(guard);
        });
    }

    /// Wynik poboru: komunikat, okno z listą i nowe podsumowanie.
    pub(crate) fn finish_confirm_fetch(
        &mut self,
        service: ConfirmService,
        result: Result<FetchDone, FetchError>,
    ) {
        let lang = self.gui.appearance.language;
        let logs = self.online.sync_log_tx.clone();
        self.refresh_confirm_summary();
        let done = match result {
            Ok(done) => done,
            Err(error) => {
                let text = format!("{}: {}", service.label(), error.msg().text(lang));
                let _ = logs.send((text, false));
                return;
            }
        };
        let _ = logs.send((done_text(&done, lang), true));
        if let Some(error) = &done.partial {
            let _ = logs.send((partial_text(&done, error, lang), false));
        }
        if let Since::Everything(reason) = &done.since
            && let Some(reason) = reason_key(*reason)
        {
            let _ = logs.send((format!("{}: {}", service.label(), tr(reason, lang)), true));
        }
        let applied = &done.applied;
        let worth_showing = !applied.new.is_empty()
            || !applied.pending.is_empty()
            || !applied.fills.is_empty()
            || !applied.differences.is_empty();
        if worth_showing {
            self.online.confirm.result = Some(ConfirmResult {
                service,
                journal: done.scope.journal.clone(),
                pending: done.applied.pending.clone(),
                done: Some(done),
            });
        }
    }

    /// Czyta podsumowanie z pamięci magazynu; tylko po zmianie, nie w każdej klatce.
    fn refresh_confirm_summary(&mut self) {
        let journal = self.active_journal.id.clone();
        let states = self
            .online
            .confirm
            .store
            .as_ref()
            .map(|store| store.of_journal(&journal))
            .unwrap_or_default();
        self.online.confirm.summary = ConfirmService::ALL.map(|service| {
            let of_service = states
                .iter()
                .filter(|state| state.key.service == service && state.key.query != NEW_QSOS);
            let last = of_service.max_by_key(|state| state.fetched_at)?;
            Some(FetchSummary {
                fetched_at: last.fetched_at,
                last_new: last.last_new,
                waiting: last.pending.len(),
                overflow: last.overflow,
            })
        });
        self.online.confirm.summary_of = journal;
    }

    /// Raz na klatkę, bez pracy: po zmianie dziennika czyta podsumowanie, a po zmianach QSO zleca
    /// w tle ponowne dopasowanie czekających potwierdzeń.
    pub(crate) fn poll_confirmations(&mut self) {
        if self.online.confirm.store.is_none() {
            return;
        }
        if self.online.confirm.summary_of != self.active_journal.id {
            self.refresh_confirm_summary();
            self.online.confirm.recheck = Recheck::Everything;
        }
        let waiting = self.online.confirm.summary.iter().flatten();
        if waiting.map(|summary| summary.waiting).sum::<usize>() == 0 {
            self.online.confirm.recheck = Recheck::Nothing;
        }
        let fetching = ConfirmService::ALL
            .iter()
            .any(|service| self.online.fetch_busy(*service).load(Ordering::SeqCst));
        let confirm = &mut self.online.confirm;
        if confirm.recheck == Recheck::Nothing
            || fetching
            || confirm.recheck_busy.load(Ordering::SeqCst)
        {
            return;
        }
        let calls = match std::mem::take(&mut confirm.recheck) {
            Recheck::Nothing => return,
            Recheck::Calls(calls) => Some(calls),
            Recheck::Everything => None,
        };
        let Some(store) = confirm.store.clone() else {
            return;
        };
        let busy = BusyGuard::take(&confirm.recheck_busy);
        let effects = self.online.sync_effect_tx.clone();
        let db = self.services.db.clone();
        let (journal, call) = (
            self.active_journal.id.clone(),
            self.active_journal.station_callsign.clone(),
        );
        std::thread::spawn(move || {
            let result = recheck_pending(&db, &store, &journal, &call, calls.as_ref());
            let found = result.unwrap_or_else(|error| {
                log::warn!("waiting confirmations: {error:?}");
                Vec::new()
            });
            let _ = effects.send(SyncEffect::Rechecked(found));
            drop(busy);
        });
    }

    /// Czekające potwierdzenia, które znalazły swoje QSO.
    pub(crate) fn finish_recheck(&mut self, found: &[(ConfirmService, Applied)]) {
        let lang = self.gui.appearance.language;
        for (service, applied) in found {
            let text = Msg::new(word(
                *service,
                key::CONFIRM_REMATCHED,
                key::CLUBLOG_REMATCHED,
            ))
            .arg("service", service.label())
            .arg("count", applied.new.len())
            .text(lang);
            let _ = self.online.sync_log_tx.send((text, true));
        }
        self.refresh_confirm_summary();
        let waiting = self.waiting_confirmations();
        if let Some(result) = self.online.confirm.result.as_mut()
            && result.journal == self.active_journal.id
            && let Some((_, pending)) = waiting
                .into_iter()
                .find(|(service, _)| *service == result.service)
        {
            result.pending = pending;
        }
    }

    fn waiting_confirmations(&self) -> Vec<(ConfirmService, Vec<Pending>)> {
        let store = self.online.confirm.store.as_ref();
        let mut states = store
            .map(|store| store.of_journal(&self.active_journal.id))
            .unwrap_or_default();
        states.sort_by_key(|state| std::cmp::Reverse(state.fetched_at));
        states
            .into_iter()
            .map(|state| (state.key.service, state.pending))
            .collect()
    }

    /// Otwiera listę potwierdzeń bez pary.
    pub(crate) fn show_waiting_confirmations(&mut self, service: ConfirmService) {
        let waiting = self.waiting_confirmations();
        let pending = waiting.into_iter().find(|(of, _)| *of == service);
        self.online.confirm.result = Some(ConfirmResult {
            service,
            journal: self.active_journal.id.clone(),
            done: None,
            pending: pending.map(|(_, pending)| pending).unwrap_or_default(),
        });
    }

    /// Uzupełnia puste pola pokazane na liście jako jedno działanie do cofnięcia.
    pub(crate) fn fill_from_result(&mut self) {
        let Some(result) = self.online.confirm.result.as_ref() else {
            return;
        };
        let Some(done) = result.done.as_ref() else {
            return;
        };
        if result.journal != self.active_journal.id {
            return;
        }
        let mut records = fill_changes(&done.applied.fills);
        records.truncate(FILL_AT_ONCE);
        let ids: HashSet<i64> = records.iter().map(|record| record.id).collect();
        let change = LogChange::Edit {
            records,
            origin: ChangeOrigin::BulkEdit,
        };
        self.run_change(change, OnConflict::Ask);
        // Zapisane albo oddane do okna konfliktu: lista nie proponuje ich drugi raz.
        if let Some(done) = self
            .online
            .confirm
            .result
            .as_mut()
            .and_then(|result| result.done.as_mut())
        {
            done.applied
                .fills
                .retain(|fill| !ids.contains(&fill.qso_id));
        }
    }
}

/// Trafienie w Club Log ma własne słowa: to nie jest potwierdzenie.
fn word(service: ConfirmService, confirmation: Key, found: Key) -> Key {
    if service == ConfirmService::ClubLog {
        found
    } else {
        confirmation
    }
}

fn partial_text(
    done: &FetchDone,
    error: &crate::cloud::clublog::ClubLogError,
    lang: Language,
) -> String {
    let service = done.scope.service.label();
    let part = tr(key::CLUBLOG_PARTIAL, lang);
    format!("{service}: {part} {}", error.msg().text(lang))
}

fn done_text(done: &FetchDone, lang: Language) -> String {
    let service = done.scope.service;
    Msg::new(word(service, key::CONFIRM_DONE, key::CLUBLOG_DONE))
        .arg("service", done.scope.service.label())
        .arg("new", done.applied.new.len())
        .arg("known", done.applied.known)
        .arg("pending", done.applied.pending.len())
        .text(lang)
}

/// Data i godzina UTC z czasu komputera.
pub(crate) fn utc_text(at: u64) -> String {
    i64::try_from(at)
        .ok()
        .and_then(|at| jiff::Timestamp::from_second(at).ok())
        .map(|at| at.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default()
}

/// Polecenia i stan poboru w zakładce serwisu.
pub(crate) fn fetch_controls(app: &mut SpLogApp, ui: &mut egui::Ui, service: ConfirmService) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let busy = app.online.fetch_busy(service).load(Ordering::SeqCst);
    ui.horizontal_wrapped(|ui| {
        let new = match service {
            ConfirmService::Lotw | ConfirmService::Eqsl => key::CONFIRM_FETCH_NEW,
            ConfirmService::Qrz | ConfirmService::Wavelog => key::CONFIRM_FETCH_QRZ,
            ConfirmService::ClubLog => key::CLUBLOG_FETCH_BTN,
        };
        let new = egui::Button::new(format!("📥 {}", tr(new, lang)));
        if ui.add_enabled(!busy, new).clicked() {
            app.start_confirm_fetch(service, false);
        }
        let (other, hint) = if service == ConfirmService::Qrz {
            (key::COMPARE_BTN, key::COMPARE_BTN_HINT)
        } else {
            (key::CONFIRM_FETCH_ALL, key::CONFIRM_FETCH_ALL_HINT)
        };
        // Wavelog zawsze czyta wszystko, więc drugi przycisk robiłby to samo.
        let other = egui::Button::new(tr(other, lang));
        if service != ConfirmService::Wavelog
            && ui
                .add_enabled(!busy, other)
                .on_hover_text(tr(hint, lang))
                .clicked()
        {
            if service == ConfirmService::Qrz {
                app.start_qrz_compare();
            } else {
                app.start_confirm_fetch(service, true);
            }
        }
        if busy {
            let text = tr(key::SYNC_IN_PROGRESS, lang);
            crate::gui::theme::status_badge(
                ui,
                &palette,
                crate::gui::theme::StatusKind::Busy,
                text,
            );
            if ui.button(tr(key::IMPORT_STOP, lang)).clicked() {
                let stop = app.online.confirm.stop_flag(service);
                stop.store(true, Ordering::SeqCst);
            }
        }
    });
    let summary = app.online.confirm.summary_for(service).cloned();
    match &summary {
        None => {
            let never = word(service, key::CONFIRM_NEVER, key::CLUBLOG_NEVER);
            ui.label(tr(never, lang));
        }
        Some(summary) => {
            ui.label(
                Msg::new(word(service, key::CONFIRM_LAST, key::CLUBLOG_LAST))
                    .arg("date", utc_text(summary.fetched_at))
                    .arg("count", summary.last_new)
                    .text(lang),
            );
            if summary.waiting > 0 {
                ui.horizontal_wrapped(|ui| {
                    let text = word(service, key::CONFIRM_WAITING, key::CLUBLOG_WAITING);
                    let text = Msg::new(text).arg("count", summary.waiting);
                    ui.label(text.text(lang));
                    if ui.button(tr(key::QUEUE_SHOW_BTN, lang)).clicked() {
                        app.show_waiting_confirmations(service);
                    }
                });
            }
            if summary.overflow {
                ui.colored_label(palette.warning, tr(key::CONFIRM_OVERFLOW, lang));
            }
        }
    }
    let daily = match service {
        ConfirmService::Lotw => &mut app.config.lotw_fetch_daily,
        ConfirmService::Eqsl => &mut app.config.eqsl_fetch_daily,
        ConfirmService::Qrz | ConfirmService::ClubLog | ConfirmService::Wavelog => {
            let text = match service {
                ConfirmService::ClubLog => key::CLUBLOG_NOTE,
                ConfirmService::Wavelog => key::WAVELOG_NOTE,
                _ => key::CONFIRM_QRZ_NOTE,
            };
            let text = tr(text, lang);
            ui.label(egui::RichText::new(text).small().color(palette.text_muted));
            return;
        }
    };
    let mut changed = ui.checkbox(daily, tr(key::CONFIRM_DAILY, lang)).changed();
    if service == ConfirmService::Lotw {
        let detail = &mut app.config.lotw_fetch_detail;
        changed |= ui.checkbox(detail, tr(key::CONFIRM_DETAIL, lang)).changed();
    }
    if changed {
        app.save_station_config();
    }
}

/// Jeden wiersz listy i ewentualny przycisk poprawki.
pub(crate) struct Line {
    pub text: String,
    pub edit: Option<(i64, String)>,
}

impl Line {
    pub(crate) const fn plain(text: String) -> Self {
        Self { text, edit: None }
    }
}

fn gain_text(gain: &Gain, app: &SpLogApp, lang: Language) -> String {
    let name = |dxcc: u32| {
        let name = app.services.prefix_matcher.country_name(dxcc);
        name.unwrap_or_else(|| format!("DXCC {dxcc}"))
    };
    match gain {
        Gain::Country(dxcc) => Msg::new(key::CONFIRM_GAIN_COUNTRY).arg("name", name(*dxcc)),
        Gain::CountryOnBand(dxcc, band) => Msg::new(key::CONFIRM_GAIN_BAND)
            .arg("name", name(*dxcc))
            .arg("band", band),
        Gain::Zone(zone) => Msg::new(key::CONFIRM_GAIN_ZONE).arg("zone", zone),
    }
    .text(lang)
}

fn new_line(done: &FetchDone, at: usize, app: &SpLogApp, lang: Language) -> Line {
    let item = &done.applied.new[at];
    let mut text = format!(
        "{}  {}, {}, {}",
        item.callsign, item.qso_date, item.band, item.mode
    );
    for gain in &item.gains {
        text.push_str("  ★ ");
        text.push_str(&gain_text(gain, app, lang));
    }
    if let Some(credit) = &item.credit {
        text.push_str("  ");
        text.push_str(
            &Msg::new(key::CONFIRM_CREDIT)
                .arg("value", credit)
                .text(lang),
        );
    }
    Line::plain(text)
}

fn pending_line(item: &Pending, lang: Language) -> Line {
    let c = &item.confirmation;
    let mut text = format!(
        "{}  {} {}, {}, {}: {}",
        c.callsign,
        c.qso_date,
        c.time_on.as_deref().unwrap_or("—"),
        c.band,
        c.mode,
        tr(pending_key(item.reason), lang)
    );
    if let Some(near) = &item.near {
        text.push_str("; ");
        text.push_str(
            &Msg::new(key::CONFIRM_NEAR)
                .arg("date", &near.qso_date)
                .arg("time", &near.time_on)
                .arg("band", &near.band)
                .arg("mode", &near.mode)
                .text(lang),
        );
    }
    Line {
        text,
        edit: item
            .near
            .as_ref()
            .map(|near| (near.qso_id, c.callsign.clone())),
    }
}

/// Rozwijana część listy; rysuje tylko widoczne wiersze.
pub(crate) fn section(
    ui: &mut egui::Ui,
    title: Key,
    count: usize,
    lang: Language,
    editable: bool,
    line: impl Fn(usize) -> Line,
) -> Option<i64> {
    if count == 0 {
        return None;
    }
    let mut clicked = None;
    let heading = Msg::new(title).arg("count", count).text(lang);
    egui::CollapsingHeader::new(heading)
        .id_salt(title.as_str())
        .default_open(true)
        .show(ui, |ui| {
            let height = ui.spacing().interact_size.y;
            egui::ScrollArea::both()
                .id_salt((title.as_str(), "rows"))
                .max_height(170.0)
                .auto_shrink([false, true])
                .show_rows(ui, height, count, |ui, rows| {
                    for at in rows {
                        ui.horizontal(|ui| {
                            ui.set_min_height(height);
                            clicked = clicked.or(line_content(ui, line(at), lang, editable));
                        });
                    }
                });
        });
    clicked
}

fn line_content(ui: &mut egui::Ui, line: Line, lang: Language, editable: bool) -> Option<i64> {
    let mut clicked = None;
    if let Some((id, call)) = line.edit.filter(|_| editable) {
        let name = Msg::new(key::CONFIRM_EDIT_BTN).arg("call", call);
        if ui.button(name.text(lang)).clicked() {
            clicked = Some(id);
        }
    }
    ui.label(line.text);
    clicked
}

/// Jak [`section`], ale długi wiersz się zawija. Rysuje wszystkie wiersze, więc tylko dla
/// krótkich list.
pub(crate) fn wrapped_section(
    ui: &mut egui::Ui,
    title: Key,
    count: usize,
    lang: Language,
    editable: bool,
    line: impl Fn(usize) -> Line,
) -> Option<i64> {
    if count == 0 {
        return None;
    }
    let mut clicked = None;
    let heading = Msg::new(title).arg("count", count).text(lang);
    egui::CollapsingHeader::new(heading)
        .id_salt(title.as_str())
        .default_open(true)
        .show(ui, |ui| {
            for at in 0..count {
                ui.horizontal_wrapped(|ui| {
                    clicked = clicked.or(line_content(ui, line(at), lang, editable));
                });
            }
        });
    clicked
}

/// Okno z wynikiem poboru albo z listą czekających potwierdzeń.
pub(crate) fn render_result(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(result) = app.online.confirm.result.take() else {
        return;
    };
    let lang = app.gui.appearance.language;
    let editable = result.journal == app.active_journal.id;
    let mut open = true;
    let mut edit = None;
    let mut fill = false;
    let title = word(
        result.service,
        key::CONFIRM_RESULT_TITLE,
        key::CLUBLOG_RESULT_TITLE,
    );
    let title = Msg::new(title).arg("service", result.service.label());
    egui::Window::new(title.text(lang))
        .id(egui::Id::new("confirm_result"))
        .open(&mut open)
        .default_size([620.0, 440.0])
        .resizable(true)
        .vscroll(true)
        .show(ctx, |ui| {
            if !editable {
                let text = Msg::new(key::CONFIRM_OTHER_JOURNAL).arg("journal", &result.journal);
                ui.label(text.text(lang));
            }
            if let Some(done) = &result.done {
                ui.label(done_text(done, lang));
                let applied = &done.applied;
                section(
                    ui,
                    word(
                        result.service,
                        key::CONFIRM_SECTION_NEW,
                        key::CLUBLOG_SECTION_NEW,
                    ),
                    applied.new.len(),
                    lang,
                    false,
                    |at| new_line(done, at, app, lang),
                );
            }
            let pending = &result.pending;
            edit = section(
                ui,
                word(
                    result.service,
                    key::CONFIRM_SECTION_PENDING,
                    key::CLUBLOG_SECTION_PENDING,
                ),
                pending.len(),
                lang,
                editable,
                |at| pending_line(&pending[at], lang),
            );
            let Some(done) = &result.done else {
                return;
            };
            if done.overflow {
                let color = ui.palette().warning;
                ui.colored_label(color, tr(key::CONFIRM_OVERFLOW, lang));
            }
            let fills = &done.applied.fills;
            section(
                ui,
                key::CONFIRM_SECTION_FILLS,
                fills.len(),
                lang,
                false,
                |at| {
                    let fill = &fills[at];
                    let field = fill.field.to_uppercase();
                    Line::plain(format!("{}  {field}: {}", fill.callsign, fill.value))
                },
            );
            if !fills.is_empty() {
                let text = Msg::new(key::CONFIRM_FILL_BTN).arg("count", fills.len());
                fill = ui
                    .add_enabled(editable, egui::Button::new(text.text(lang)))
                    .on_hover_text(tr(key::CONFIRM_FILL_HINT, lang))
                    .clicked();
            }
            let differences = &done.applied.differences;
            let title = key::CONFIRM_SECTION_DIFFERENCES;
            section(ui, title, differences.len(), lang, false, |at| {
                let item = &differences[at];
                let text = Msg::new(key::CONFIRM_DIFFERENCE)
                    .arg("field", item.field.to_uppercase())
                    .arg("ours", &item.ours)
                    .arg("theirs", &item.theirs);
                Line::plain(format!("{}  {}", item.callsign, text.text(lang)))
            });
            if !done.applied.other_calls.is_empty() {
                let list: Vec<String> = done
                    .applied
                    .other_calls
                    .iter()
                    .take(20)
                    .map(|(call, count)| format!("{call} ({count})"))
                    .collect();
                let text = Msg::new(key::CONFIRM_OTHER_CALLS).arg("list", list.join(", "));
                ui.label(text.text(lang));
            }
            if done.refused > 0 {
                let text = Msg::new(key::CONFIRM_REFUSED).arg("count", done.refused);
                ui.label(text.text(lang));
            }
        });
    if open {
        app.online.confirm.result = Some(result);
    }
    if fill {
        app.fill_from_result();
    }
    if let Some(id) = edit {
        app.open_qso_editor(id);
    }
}
