// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „STOP nadawania” mówi „zatrzymano” dopiero, gdy potwierdzą to wszystkie radia, klucz CW
//! i połączone programy (`v1.6.0` 7C). Do tego czasu „zatrzymuję…”, a po limicie ostrzeżenie
//! z nazwą tego, co milczy.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::cat::cw_keyer::CwKeyerHandle;
use crate::core::i18n::{Msg, key};
use crate::digital::js8_action::Outcome;
use crate::digital::js8_protocol::Js8Command;
use crate::gui::SpLogApp;
use crate::gui::state::ToastSeverity;

/// Tyle STOP czeka na potwierdzenia.
const CONFIRM_LIMIT: Duration = Duration::from_secs(5);

const CONFIRMED: u8 = 1;
const FAILED: u8 = 2;

/// Wynik STOP dla radii, podawany przez zadanie w tle.
#[derive(Debug, Clone, Default)]
pub(crate) struct RadioStop(Arc<AtomicU8>);

impl RadioStop {
    pub(crate) fn settle(&self, confirmed: bool) {
        let result = if confirmed { CONFIRMED } else { FAILED };
        self.0.store(result, Ordering::Release);
    }
}

/// Jedno „STOP nadawania”, które czeka na potwierdzenia.
#[derive(Debug)]
pub(crate) struct StopWatch {
    asked: Instant,
    radios: RadioStop,
    /// Coś się nie zatrzymało i operator dostał już o tym osobne ostrzeżenie.
    failed: bool,
    /// Polecenie zatrzymania dla JS8Call.
    js8: Option<u64>,
    /// Dymek „zatrzymuję…”.
    toast: u64,
}

impl StopWatch {
    pub(crate) fn radios(&self) -> RadioStop {
        self.radios.clone()
    }
}

impl SpLogApp {
    /// Zaczyna czekać na potwierdzenia. Następne STOP zastępuje poprzednie.
    pub(crate) fn begin_stop_watch(&mut self) {
        let text = Msg::new(key::TX_STOP_STOPPING).text(self.gui.appearance.language);
        let toast = self.gui.chrome.toasts.push(ToastSeverity::Info, text);
        self.cat.stop_watch = Some(StopWatch {
            asked: Instant::now(),
            radios: RadioStop::default(),
            failed: false,
            js8: None,
            toast,
        });
    }

    /// Polecenia zatrzymania wyszły: zapisuje, na co trzeba poczekać.
    pub(crate) fn expect_stop_confirmations(&mut self) {
        let js8_connected = self.digital.js8call_state.connected;
        let action = self.digital.js8.action.as_ref();
        let js8 = action
            .filter(|action| js8_connected && action.command == Js8Command::Halt)
            .map(|action| action.number);
        // Bez kanału poleceń WSJT-X nie dostał zatrzymania, a starsze JS8Call go nie zna.
        // Operator dostał już o tym ostrzeżenie.
        let wsjtx = &self.digital.wsjtx;
        let unreachable = (!wsjtx.clients.is_empty() && wsjtx.halts.is_empty())
            || (js8_connected && self.digital.js8call_state.version.is_none());
        if let Some(watch) = &mut self.cat.stop_watch {
            watch.js8 = js8;
            watch.failed |= unreachable;
        }
    }

    /// Coś się nie zatrzymało, a operator dostał o tym osobne ostrzeżenie.
    pub(crate) fn fail_stop_watch(&mut self) {
        if let Some(watch) = &mut self.cat.stop_watch {
            watch.failed = true;
        }
    }

    /// „Zatrzymano”, gdy potwierdziły wszystkie źródła; ostrzeżenie, gdy któreś milczy za długo.
    pub(crate) fn poll_stop_watch(&mut self, now: Instant) {
        let Some(watch) = &self.cat.stop_watch else {
            return;
        };
        let mut failed = watch.failed;
        let mut silent = Vec::new();
        match watch.radios.0.load(Ordering::Acquire) {
            CONFIRMED => {}
            FAILED => failed = true,
            _ => silent.push("CAT".to_string()),
        }
        let cw = &self.gui.dialogs.cw_terminal_dialog;
        if cw.cw_lease_rig.is_some() || cw.keyer.as_ref().is_some_and(CwKeyerHandle::is_keying) {
            let rig = cw.cw_lease_rig.as_ref();
            silent.push(rig.map_or_else(
                || "CW".to_string(),
                |rig| format!("CW ({})", self.rig_label(rig)),
            ));
        }
        let halts = self.digital.wsjtx.halts.iter();
        silent.extend(halts.map(|halt| halt.client_id.clone()));
        match self.js8_stopped(watch.js8) {
            Some(true) => {}
            Some(false) => failed = true,
            None => silent.push("JS8Call".to_string()),
        }

        let late = now.saturating_duration_since(watch.asked) >= CONFIRM_LIMIT;
        if !silent.is_empty() && !late {
            return;
        }
        let toast = watch.toast;
        self.cat.stop_watch = None;
        self.gui.chrome.toasts.dismiss(toast);
        if !silent.is_empty() {
            self.warn(Msg::new(key::TX_STOP_UNCONFIRMED).arg("who", silent.join(", ")));
        } else if !failed {
            let text = Msg::new(key::TX_STOP_DONE).text(self.gui.appearance.language);
            let chrome = &mut self.gui.chrome;
            chrome.push_status_toast(ToastSeverity::Success, text);
        }
    }

    /// Czy JS8Call zatrzymał się po poleceniu `number`; `None`: jeszcze nie wiadomo.
    fn js8_stopped(&self, number: Option<u64>) -> Option<bool> {
        let Some(number) = number else {
            return Some(true);
        };
        let js8 = &self.digital.js8;
        let action = js8.action.as_ref();
        match action.filter(|action| action.number == number) {
            Some(action) if action.outcome == Outcome::Halted => Some(true),
            Some(action) if action.outcome.is_problem() => Some(false),
            // JS8Call mówi o nadawaniu tylko przy zmianie, więc gdy nie nadaje, nic nie dopowie.
            Some(action) if action.outcome != Outcome::HaltPassed => None,
            _ => (js8.transmits == Some(false)).then_some(true),
        }
    }
}
