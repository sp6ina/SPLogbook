// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolejka „Do zawołania” (`v1.6.0` #4, `4A`). Dodaje, usuwa i woła tylko operator; program co
//! najwyżej podpowiada i nigdy nie nadaje sam.

use super::SpLogApp;
use super::app_callers::is_needed;
use crate::core::database::QsoDelta;
use crate::core::database::schema::chrono_utc;
use crate::core::i18n::{Msg, key, tr};
use crate::core::qso::station_mode;
use crate::digital::call_queue::{MAX_QUEUED, NotAdded, Readiness, readiness, running_qso};
use crate::digital::callers::Doing;
use crate::digital::wsjtx::{SpecialOperation, WsjtxStatus};
use crate::digital::wsjtx_effect::same_call;
use crate::gui::state::call_queue::{Confirm, QueueRow, Suggestion};
use crate::gui::state::callers::WsjtxView;
use crate::gui::state::{Tile, ToastSeverity};

/// Ile stacji program proponuje naraz.
const SUGGESTIONS: usize = 3;
/// Otwarta kolejka rysuje się co sekundę; po takim czasie operator jej nie widzi.
const DRAWN_SECS: u64 = 3;
/// QSO starsze od wpisu w kolejce (np. z importu) nie usuwa stacji; tyle różnią się zegary.
const CLOCKS_DIFFER_SECS: i64 = 10 * 60;

impl SpLogApp {
    /// Dodaje stację na życzenie operatora. Puste pasmo i emisja znaczą „gdziekolwiek ją słychać”.
    pub(crate) fn enqueue_call(&mut self, call: &str, band: &str, mode: &str) -> bool {
        let lang = self.lang();
        let now = self.feeds.clock.now().unix;
        let queue = &mut self.digital.wsjtx.queue.list;
        let call = call.trim().to_ascii_uppercase();
        let (severity, text) = match queue.add(&call, band, mode, now) {
            Ok(_) => {
                for row in self.digital.wsjtx.callers.list.rows() {
                    queue.observe(row);
                }
                (ToastSeverity::Info, key::QUEUE_ADDED)
            }
            Err(NotAdded::NotACall) => (ToastSeverity::Warning, key::QUEUE_NOT_A_CALL),
            Err(NotAdded::Already) => (ToastSeverity::Info, key::QUEUE_ALREADY),
            Err(NotAdded::Full) => (ToastSeverity::Warning, key::QUEUE_FULL),
        };
        let text = Msg::new(text).arg("call", call).arg("n", MAX_QUEUED);
        let chrome = &mut self.gui.chrome;
        chrome.push_status_toast(severity, text.text(lang));
        severity == ToastSeverity::Info
    }

    /// Stan programu, który ostatnio słyszał stację z kolejki.
    fn queued_program(&self, number: u64) -> Option<&WsjtxStatus> {
        let heard = self.digital.wsjtx.queue.list.find(number)?.heard.as_ref()?;
        self.digital.wsjtx.clients.get(&heard.client)
    }

    fn queued_readiness(&self, number: u64, now: i64) -> Option<Readiness> {
        let item = self.digital.wsjtx.queue.list.find(number)?;
        Some(readiness(item, self.queued_program(number), now))
    }

    /// Kolejka do narysowania. `held`: operator ją wskazuje, więc kolejność stoi.
    pub(crate) fn queue_rows(&mut self, now: i64, held: bool) -> Vec<QueueRow> {
        let items = self.digital.wsjtx.queue.list.items().to_vec();
        let mut rows = Vec::with_capacity(items.len());
        for item in items {
            let heard = item.heard.as_ref();
            let band = heard.map_or(&item.band, |heard| &heard.band).clone();
            let mode = heard.map_or(&item.mode, |heard| &heard.mode).clone();
            let known = Some(mode.trim()).filter(|mode| !mode.is_empty());
            // Ocena pochodzi z pamięci odznak: liczy się raz po zmianie dziennika albo zasad.
            let rating = self.station_rating(&item.call, &band, known);
            let program = self.queued_program(item.number);
            rows.push(QueueRow {
                number: item.number,
                readiness: readiness(&item, program, now),
                hound: program.is_some_and(|p| p.special == Some(SpecialOperation::Hound)),
                heard_at: item.heard.as_ref().map(|heard| heard.at),
                call: item.call,
                band,
                mode,
                rating,
            });
        }
        if self.digital.wsjtx.queue.by_need {
            rows.sort_by_key(|row| row.rating.mark().index());
        }
        let order = &mut self.digital.wsjtx.queue.order;
        if held {
            // Nowe stacje na końcu, a po usuniętych zostaje puste miejsce.
            for row in &rows {
                if !order.contains(&row.number) {
                    order.push(row.number);
                }
            }
        } else {
            *order = rows.iter().map(|row| row.number).collect();
        }
        rows
    }

    /// Potrzebne stacje, które wołają CQ, a nie ma ich w kolejce: propozycja, nic więcej.
    pub(crate) fn queue_suggestions(&self, now: i64) -> Vec<Suggestion> {
        let queue = &self.digital.wsjtx.queue.list;
        let rows = self.digital.wsjtx.callers.list.rows().iter();
        let mut wanted: Vec<_> = rows
            .filter(|row| matches!(row.doing, Doing::Cq { .. }) && row.last_cq.is_some())
            .filter(|row| is_needed(row.info.rating.mark()))
            .filter(|row| !self.config.callers.is_hidden(&row.call, now))
            .filter(|row| !queue.contains(&row.call, &row.band, &row.mode))
            .collect();
        wanted.sort_by_key(|row| (row.info.rating.mark().index(), -row.last_at));
        let mut found: Vec<Suggestion> = Vec::new();
        for row in wanted {
            // Dwie instancje mogą słyszeć tę samą stację.
            let suggestion = Suggestion {
                call: row.call.clone(),
                band: row.band.clone(),
                mode: row.mode.clone(),
            };
            if !found.contains(&suggestion) {
                found.push(suggestion);
            }
            if found.len() == SUGGESTIONS {
                break;
            }
        }
        found
    }

    /// Dlaczego stacji nie da się teraz zawołać.
    pub(crate) fn readiness_text(&self, readiness: &Readiness) -> String {
        let text = match readiness {
            Readiness::Ready => key::QUEUE_READY,
            Readiness::NeverHeard => key::QUEUE_NEVER_HEARD,
            Readiness::Silent => key::QUEUE_SILENT,
            Readiness::Busy { .. } => key::QUEUE_BUSY,
            Readiness::CallsMe => key::QUEUE_CALLS_ME,
            Readiness::NoFreshCq => key::QUEUE_NO_FRESH_CQ,
            Readiness::NoProgram => key::QUEUE_NO_PROGRAM,
            Readiness::Fox => key::QUEUE_FOX,
        };
        let with = match readiness {
            Readiness::Busy { with } => with.as_str(),
            _ => "",
        };
        Msg::new(text).arg("call", with).text(self.lang())
    }

    /// „Zawołaj”: jedno `Reply` na najświeższe CQ stacji o tym numerze. Gdy w tym programie trwa
    /// QSO, prosi o drugie potwierdzenie (`confirmed`). Żadne wywołanie nie wysyła więcej niż
    /// jednego pakietu.
    pub(crate) fn call_queued(&mut self, number: u64, confirmed: bool) {
        let now = self.feeds.clock.now().unix;
        self.digital.wsjtx.queue.confirm = None;
        let Some(state) = self.queued_readiness(number, now) else {
            return;
        };
        let Some(item) = self.digital.wsjtx.queue.list.find(number).cloned() else {
            return;
        };
        let cq = item.heard.and_then(|heard| heard.cq);
        let (true, Some(decode)) = (state.is_ready(), cq) else {
            let text = Msg::new(key::WSJTX_REPLY_REFUSED)
                .arg("call", item.call)
                .arg("reason", self.readiness_text(&state))
                .text(self.lang());
            let chrome = &mut self.gui.chrome;
            chrome.push_status_toast(ToastSeverity::Warning, text);
            return;
        };
        let calls_me = |call: &str| {
            let mut rows = self.digital.wsjtx.callers.list.rows().iter();
            rows.any(|row| {
                row.client == decode.id && row.doing == Doing::CallsMe && same_call(&row.call, call)
            })
        };
        let running =
            (self.queued_program(number)).and_then(|status| running_qso(status, calls_me));
        if let Some(running) = running.filter(|_| !confirmed) {
            self.digital.wsjtx.queue.confirm = Some(Confirm { number, running });
            return;
        }
        self.send_wsjtx_reply(&decode);
    }

    /// Polecenie z palety albo skrótu. Woła tylko stację, której znak okno już pokazuje; inaczej
    /// samo otwarcie okna jest całym skutkiem.
    pub(crate) fn call_from_queue(&mut self, next: bool) {
        let now = self.feeds.clock.now().unix;
        let queue = &self.digital.wsjtx.queue;
        let chosen = if next {
            queue.next_shown
        } else {
            queue.selected
        };
        let in_view = now.abs_diff(queue.drawn_at) <= DRAWN_SECS;
        if let Some(number) = chosen.filter(|_| in_view) {
            self.call_queued(number, false);
            return;
        }
        self.digital.wsjtx.callers.view = WsjtxView::Queue;
        self.open_tile(Tile::Wsjtx);
        let text = tr(key::QUEUE_CHOOSE_FIRST, self.lang());
        self.gui.chrome.push_status_toast(ToastSeverity::Info, text);
    }

    /// Zapisane QSO usuwają stacje z kolejki.
    pub(super) fn drop_worked_from_queue(&mut self, delta: &QsoDelta) {
        let queue = &mut self.digital.wsjtx.queue.list;
        if queue.items().is_empty() {
            return;
        }
        for change in delta.changes() {
            if change.before().is_some() {
                continue;
            }
            let Some(q) = change.after() else {
                continue;
            };
            let at = chrono_utc(&q.qso_date, &q.time_on);
            let mode = station_mode(&q.mode, q.submode.as_deref());
            queue.worked(&q.callsign, &q.band, &mode, |added_at| {
                at.is_none_or(|at| at + CLOCKS_DIFFER_SECS >= added_at)
            });
        }
    }
}
