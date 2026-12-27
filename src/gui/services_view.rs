// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zakładka „Potwierdzenia i serwisy” oraz lista „Co mogę jeszcze potwierdzić” (`v1.6.0` #4,
//! `4B`). Klatka czyta tylko podsumowania z pamięci; dziennik jest przeglądany w tle.

use crate::cloud::upload_plan::UploadTarget;
use crate::core::confirm_gaps::{Gap, GapKind, LISTED_SLOTS, Routes, find_gaps};
use crate::core::confirm_sync::ConfirmService;
use crate::core::i18n::{Key, Language, Msg, key, tr};
use crate::core::qso::QsoRecord;
use crate::core::service_state::{Place, Received, service_states};
use crate::core::upload_state::{CLUBLOG_MATCH, extra};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::confirm_fetch_view::{Line, utc_text, wrapped_section};
use crate::gui::state::SyncTab;
use crate::gui::state::online_sync::{BusyGuard, SyncEffect};
use crate::gui::theme::ThemeExt;
use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Jeden wiersz listy braków: brak i najlepsze QSO.
#[derive(Debug, Clone, PartialEq)]
pub struct GapRow {
    pub gap: Gap,
    pub qso: QsoRecord,
    pub routes: Routes,
}

/// Braki z bazy, jeszcze bez list LoTW i eQSL AG, które trzyma okno.
#[derive(Debug, Clone, PartialEq)]
pub struct GapsFound {
    pub journal: String,
    pub gaps: Vec<Gap>,
    pub left: usize,
    pub rows: Vec<QsoRecord>,
}

/// Gotowa lista braków.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GapsList {
    pub journal: String,
    pub rows: Vec<GapRow>,
    pub left: usize,
}

/// Stan zakładki i listy braków.
#[derive(Debug, Default)]
pub struct ServicesUi {
    /// Serwisy, które czekają w „Pobierz nowe ze wszystkich”.
    pub queue: VecDeque<ConfirmService>,
    pub current: Option<ConfirmService>,
    pub gaps_busy: Arc<AtomicBool>,
    pub gaps: Option<GapsList>,
}

/// Serwis z odczytem, który odpowiada celowi wysyłki.
const fn reads(target: UploadTarget) -> Option<ConfirmService> {
    match target {
        UploadTarget::Lotw => Some(ConfirmService::Lotw),
        UploadTarget::Eqsl => Some(ConfirmService::Eqsl),
        UploadTarget::ClubLog => Some(ConfirmService::ClubLog),
        UploadTarget::Qrz => Some(ConfirmService::Qrz),
        UploadTarget::Cloudlog => Some(ConfirmService::Wavelog),
        UploadTarget::HamQth | UploadTarget::HrdLog => None,
    }
}

const fn tab_of(target: UploadTarget) -> SyncTab {
    match target {
        UploadTarget::Lotw => SyncTab::Lotw,
        UploadTarget::Eqsl => SyncTab::Eqsl,
        UploadTarget::ClubLog => SyncTab::Clublog,
        UploadTarget::Qrz | UploadTarget::HamQth => SyncTab::QrzHamqth,
        UploadTarget::Cloudlog | UploadTarget::HrdLog => SyncTab::CloudlogHrdlog,
    }
}

/// Stan QSO w każdym serwisie, słowami.
#[must_use]
pub fn service_lines(qso: &QsoRecord, lang: Language) -> Vec<String> {
    let line = |state: crate::core::service_state::ServiceState| {
        let mut words = Vec::new();
        match state.received {
            Received::Confirmed if state.place == Place::Service(UploadTarget::Qrz) => {
                words.push(tr(key::SERVICES_CONFIRMED_QRZ, lang));
            }
            Received::Confirmed => words.push(tr(key::SERVICES_CONFIRMED, lang)),
            Received::OtherLog => words.push(tr(key::SERVICES_OTHER_LOG, lang)),
            Received::Nothing => {}
        }
        if state.changed {
            words.push(tr(key::SERVICES_CHANGED, lang));
        } else if state.sent {
            words.push(tr(key::SERVICES_SENT, lang));
        }
        format!("{}: {}", state.place.label(), words.join(", "))
    };
    service_states(qso).into_iter().map(line).collect()
}

impl SpLogApp {
    /// „Pobierz nowe ze wszystkich”: serwisy z danymi logowania, jeden po drugim.
    pub(crate) fn fetch_all_services(&mut self) {
        if self.online.services.current.is_some() || !self.online.services.queue.is_empty() {
            return;
        }
        let ready = |service: &ConfirmService| self.can_fetch(*service);
        let queue: VecDeque<_> = ConfirmService::ALL.into_iter().filter(ready).collect();
        if queue.is_empty() {
            let text = tr(key::SERVICES_NOTHING_SET, self.gui.appearance.language);
            let _ = self.online.sync_log_tx.send((text.to_string(), false));
            return;
        }
        self.online.services.queue = queue;
        self.poll_fetch_all();
    }

    /// Przerywa bieżący pobór i nie zaczyna następnych.
    pub(crate) fn stop_fetch_all(&mut self) {
        self.online.services.queue.clear();
        if let Some(service) = self.online.services.current {
            let stop = self.online.confirm.stop_flag(service);
            stop.store(true, Ordering::SeqCst);
        }
    }

    /// Raz na klatkę: gdy bieżący serwis skończył, zaczyna następny.
    pub(crate) fn poll_fetch_all(&mut self) {
        if let Some(service) = self.online.services.current {
            if self.online.fetch_busy(service).load(Ordering::SeqCst) {
                return;
            }
            self.online.services.current = None;
        }
        if let Some(next) = self.online.services.queue.pop_front() {
            self.start_confirm_fetch(next, false);
            self.online.services.current = Some(next);
        }
    }

    /// Szuka w tle QSO, które dałyby nowy kraj albo pasmo.
    pub(crate) fn find_confirm_gaps(&mut self) {
        let busy = Arc::clone(&self.online.services.gaps_busy);
        let Some(index) = self.log_index().cloned() else {
            return;
        };
        if busy.load(Ordering::SeqCst) {
            return;
        }
        let guard = BusyGuard::take(&busy);
        let (db, effects) = (self.services.db.clone(), self.online.sync_effect_tx.clone());
        let wake = self.repaint_waker();
        std::thread::spawn(move || {
            let found = find_gaps(&index, LISTED_SLOTS);
            let journal = index.journal_id().to_string();
            let ids: Vec<i64> = found
                .gaps
                .iter()
                .flat_map(|gap| gap.candidates.iter().copied())
                .collect();
            let of = journal.clone();
            match db.read_blocking(move |db| db.qsos_with_extras_by_ids(&of, &ids)) {
                Ok(rows) => {
                    let _ = effects.send(SyncEffect::GapsFound(Box::new(GapsFound {
                        journal,
                        gaps: found.gaps,
                        left: found.left,
                        rows,
                    })));
                }
                Err(error) => log::warn!("unconfirmed countries: {error}"),
            }
            drop(guard);
            wake();
        });
    }

    /// Dokłada listy LoTW i eQSL AG i wybiera dla każdego braku QSO z najlepszą drogą.
    pub(crate) fn finish_confirm_gaps(&mut self, found: GapsFound) {
        let alerts = &self.cluster.alerts;
        let mut known: HashMap<i64, (QsoRecord, Routes)> = HashMap::new();
        for qso in found.rows {
            let Some(id) = qso.id else { continue };
            let manager = [&qso.qsl_manager, &qso.qsl_via]
                .into_iter()
                .flatten()
                .map(|call| call.trim())
                .find(|call| !call.is_empty())
                .map(str::to_uppercase);
            let lotw = alerts.lotw.find(&qso.callsign);
            let routes = Routes {
                lotw: lotw.map(|user| user.last_upload().to_string()),
                eqsl_ag: alerts.eqsl_ag.find(&qso.callsign).is_some(),
                other_log: extra(&qso, CLUBLOG_MATCH) == Some("Y"),
                manager,
            };
            known.insert(id, (qso, routes));
        }
        let row = |gap: Gap| {
            let ids = gap.candidates.iter().enumerate();
            let best = ids
                .filter_map(|(at, id)| Some((known.get(id)?, at)))
                .max_by_key(|((_, routes), at)| (routes.weight(), std::cmp::Reverse(*at)));
            let ((qso, routes), _) = best?;
            Some(GapRow {
                qso: qso.clone(),
                routes: routes.clone(),
                gap,
            })
        };
        let mut rows: Vec<GapRow> = found.gaps.into_iter().filter_map(row).collect();
        // Najpierw nowe kraje, a w nich to, co najłatwiej potwierdzić.
        rows.sort_by_key(|row| (row.gap.kind, std::cmp::Reverse(row.routes.weight())));
        self.online.services.gaps = Some(GapsList {
            journal: found.journal,
            rows,
            left: found.left,
        });
    }

    fn gap_line(&self, row: &GapRow, lang: Language) -> Line {
        let dxcc = u32::from(row.gap.dxcc);
        let country = self.services.prefix_matcher.country_name(dxcc);
        let country = country.unwrap_or_else(|| format!("DXCC {dxcc}"));
        let gain = match row.gap.kind {
            GapKind::Country => Msg::new(key::CONFIRM_GAIN_COUNTRY),
            GapKind::Band => Msg::new(key::CONFIRM_GAIN_BAND).arg("band", &row.gap.band),
        };
        let mut ways = Vec::new();
        if let Some(day) = &row.routes.lotw {
            ways.push(Msg::new(key::GAPS_WAY_LOTW).arg("date", day).text(lang));
        }
        if let Some(call) = &row.routes.manager {
            ways.push(Msg::new(key::GAPS_WAY_MANAGER).arg("call", call).text(lang));
        }
        if row.routes.other_log {
            ways.push(tr(key::GAPS_WAY_CLUBLOG, lang).to_string());
        }
        if row.routes.eqsl_ag {
            ways.push(tr(key::GAPS_WAY_EQSL, lang).to_string());
        }
        if ways.is_empty() {
            ways.push(tr(key::GAPS_WAY_NONE, lang).to_string());
        }
        let qso = &row.qso;
        let mut text = format!(
            "{}  {}  {} {}, {}, {}: {}",
            gain.arg("name", country).text(lang),
            qso.callsign,
            qso.qso_date,
            qso.time_on,
            qso.band,
            qso.mode,
            ways.join("; ")
        );
        if row.gap.total > 1 {
            text.push_str("  ");
            let more = Msg::new(key::GAPS_MORE_QSOS).arg("count", row.gap.total - 1);
            text.push_str(&more.text(lang));
        }
        Line {
            text,
            edit: qso.id.map(|id| (id, qso.callsign.clone())),
        }
    }
}

/// Zakładka z jednym obrazem wszystkich serwisów.
pub(crate) fn tab(app: &mut SpLogApp, ui: &mut egui::Ui) {
    let lang = app.gui.appearance.language;
    let palette = ui.palette();
    let running = app.online.services.current;
    let mut open_tab = None;
    ui.horizontal_wrapped(|ui| {
        let all = egui::Button::new(format!("📥 {}", tr(key::SERVICES_FETCH_ALL, lang)));
        if ui.add_enabled(running.is_none(), all).clicked() {
            app.fetch_all_services();
        }
        if let Some(service) = running {
            ui.label(format!(
                "{}: {}",
                service.label(),
                tr(key::SYNC_IN_PROGRESS, lang)
            ));
            if ui.button(tr(key::IMPORT_STOP, lang)).clicked() {
                app.stop_fetch_all();
            }
        }
        let searching = app.online.services.gaps_busy.load(Ordering::SeqCst);
        let gaps = egui::Button::new(tr(key::GAPS_BTN, lang));
        let gaps = ui.add_enabled(!searching, gaps);
        if gaps.on_hover_text(tr(key::GAPS_HINT, lang)).clicked() {
            app.find_confirm_gaps();
        }
    });
    ui.add_space(6.0);
    let view = app.services.uploads.view();
    egui::Grid::new("services_grid")
        .num_columns(6)
        .striped(true)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for header in [
                key::SYNC_QUEUE_COL_SERVICE,
                key::SERVICES_COL_FETCHED,
                key::SERVICES_COL_NEW,
                key::SERVICES_COL_UNMATCHED,
                key::SERVICES_COL_TO_SEND,
                key::SERVICES_COL_DECIDE,
            ] {
                ui.label(egui::RichText::new(tr(header, lang)).strong());
            }
            ui.end_row();
            for target in UploadTarget::ALL {
                let queue = view.of(target);
                let settings = tr(key::SERVICES_SETTINGS_HINT, lang);
                if ui.link(target.label()).on_hover_text(settings).clicked() {
                    open_tab = Some(tab_of(target));
                }
                fetched_cells(app, ui, target);
                let to_send = queue.waiting + queue.collecting + queue.sending + queue.held;
                cell(
                    ui,
                    target,
                    key::SERVICES_COL_TO_SEND,
                    &to_send.to_string(),
                    lang,
                );
                let deciding = queue.rejected + queue.unknown;
                let stopped = queue.suspended.is_some();
                if deciding == 0 && !stopped {
                    cell(ui, target, key::SERVICES_COL_DECIDE, "0", lang);
                } else {
                    let mut text = format!("⚠ {deciding}");
                    if stopped {
                        text.push_str(", ");
                        text.push_str(tr(key::QUEUE_STATE_SUSPENDED, lang));
                    }
                    let shown = ui.button(egui::RichText::new(&text).color(palette.warning));
                    let shown = a11y::named_with(shown, || {
                        cell_name(target, key::SERVICES_COL_DECIDE, &text, lang)
                    });
                    if shown
                        .on_hover_text(tr(key::QUEUE_STATUSBAR_HINT, lang))
                        .clicked()
                    {
                        app.online.queue_open = Some(target);
                        open_tab = Some(SyncTab::Queue);
                    }
                }
                ui.end_row();
            }
        });
    ui.add_space(6.0);
    let legend = egui::RichText::new(tr(key::SERVICES_LEGEND, lang)).small();
    ui.label(legend.color(palette.text_muted));
    if let Some(tab) = open_tab {
        app.online.active_tab = tab;
    }
}

/// Nazwa komórki dla czytnika ekranu: samo „0” nic by nie mówiło.
fn cell_name(target: UploadTarget, header: Key, text: &str, lang: Language) -> String {
    format!("{}, {}: {text}", target.label(), tr(header, lang))
}

fn cell(ui: &mut egui::Ui, target: UploadTarget, header: Key, text: &str, lang: Language) {
    a11y::named_with(ui.label(text), || cell_name(target, header, text, lang));
}

/// Trzy komórki odczytu: kiedy, ile nowych, ile bez pary.
fn fetched_cells(app: &mut SpLogApp, ui: &mut egui::Ui, target: UploadTarget) {
    let lang = app.gui.appearance.language;
    let service = reads(target);
    let summary = service.and_then(|service| app.online.confirm.summary_for(service).cloned());
    let (Some(service), Some(summary)) = (service, summary) else {
        let text = match service {
            // Te serwisy tylko przyjmują QSO.
            None => key::SERVICES_ONLY_SENDS,
            Some(service) if app.can_fetch(service) => key::CONFIRM_NEVER,
            Some(_) => key::SERVICES_NOT_SET,
        };
        cell(ui, target, key::SERVICES_COL_FETCHED, tr(text, lang), lang);
        cell(ui, target, key::SERVICES_COL_NEW, "—", lang);
        cell(ui, target, key::SERVICES_COL_UNMATCHED, "—", lang);
        return;
    };
    let fetched = utc_text(summary.fetched_at);
    cell(ui, target, key::SERVICES_COL_FETCHED, &fetched, lang);
    let new = summary.last_new.to_string();
    cell(ui, target, key::SERVICES_COL_NEW, &new, lang);
    let waiting = summary.waiting.to_string();
    if summary.waiting == 0 {
        cell(ui, target, key::SERVICES_COL_UNMATCHED, &waiting, lang);
        return;
    }
    let button = a11y::named_with(ui.button(&waiting), || {
        cell_name(target, key::SERVICES_COL_UNMATCHED, &waiting, lang)
    });
    if button
        .on_hover_text(tr(key::SERVICES_UNMATCHED_HINT, lang))
        .clicked()
    {
        app.show_waiting_confirmations(service);
    }
}

/// Okno „Co mogę jeszcze potwierdzić”.
pub(crate) fn render_gaps(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(list) = app.online.services.gaps.take() else {
        return;
    };
    let lang = app.gui.appearance.language;
    let editable = list.journal == app.active_journal.id;
    let mut open = true;
    let mut chosen = None;
    egui::Window::new(tr(key::GAPS_BTN, lang))
        .id(egui::Id::new("confirm_gaps"))
        .open(&mut open)
        .default_size([720.0, 460.0])
        .resizable(true)
        .vscroll(true)
        .show(ctx, |ui| {
            if !editable {
                let text = Msg::new(key::CONFIRM_OTHER_JOURNAL).arg("journal", &list.journal);
                ui.label(text.text(lang));
            }
            ui.label(tr(key::GAPS_HINT, lang));
            if list.rows.is_empty() {
                ui.label(tr(key::GAPS_EMPTY, lang));
            }
            let countries = list
                .rows
                .iter()
                .take_while(|row| row.gap.kind == GapKind::Country)
                .count();
            let (countries, bands) = list.rows.split_at(countries);
            for (title, rows) in [(key::GAPS_COUNTRIES, countries), (key::GAPS_BANDS, bands)] {
                let shown = wrapped_section(ui, title, rows.len(), lang, editable, |at| {
                    app.gap_line(&rows[at], lang)
                });
                chosen = chosen.or(shown);
            }
            if list.left > 0 {
                let text = Msg::new(key::GAPS_LEFT).arg("count", list.left);
                ui.label(text.text(lang));
            }
        });
    if open {
        app.online.services.gaps = Some(list);
    }
    if let Some(id) = chosen {
        app.open_qso_editor(id);
    }
}

/// Komórka „QSL”: litera serwisu i znaki, a po najechaniu pełne słowa.
pub(crate) fn state_cell(ui: &mut egui::Ui, qso: &QsoRecord, lang: Language) {
    let states = service_states(qso);
    let palette = ui.palette();
    let confirmed = states.iter().any(|state| {
        state.received == Received::Confirmed
            && matches!(
                state.place,
                Place::Paper | Place::Service(UploadTarget::Lotw)
            )
    });
    let color = if confirmed {
        palette.qsl_rcvd
    } else {
        palette.text_primary
    };
    let text = egui::RichText::new(crate::core::service_state::compact(&states)).color(color);
    let label = ui.add(egui::Label::new(text).truncate());
    if !states.is_empty() {
        label.on_hover_ui(|ui| {
            for line in service_lines(qso, lang) {
                ui.label(line);
            }
        });
    }
}

#[cfg(test)]
#[path = "services_view_tests.rs"]
mod tests;
