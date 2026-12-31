// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Okno „Stan TX” (`3.14`): dlaczego nadawanie jest zablokowane i jak zdjąć blokadę.
//!
//! Dwa kroki. Pierwszy wysyła `PTT OFF` i czyta stan: świeży RX zdejmuje blokadę bez pytań.
//! Drugi, dostępny dopiero po próbie OFF i tylko dla radia, które nie odpowiada na odczyt PTT,
//! to decyzja operatora, który sam sprawdził radio. To jedyne miejsce programu, które ją
//! przekazuje (strażnik `v160_only_the_tx_window_confirms_receive`): bez skrótu, bez REST,
//! proxy, wtyczek i reguł, bez „nie pytaj więcej”.
//!
//! Okno jest niemodalne, żeby nie zamykało żadnej drogi `PTT OFF`.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::cat::routing::RigId;
use crate::cat::tx_arbiter::{OperatorRxConfirmation, TxArbiterState, TxUnknownReason};
use crate::cat::tx_insight::{TxReading, TxUnknownInfo};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use crate::gui::tx_status::TxShown;
use eframe::egui;

const WINDOW_ID: &str = "tx_status_window";
/// Przycisk pierwszego kroku: dostaje fokus po otwarciu okna.
const SEND_OFF_ID: &str = "tx_status_send_off";
/// Region `live` z tym, co operator może teraz zrobić.
pub(crate) const STATUS_ID: &str = "tx_status_live";

/// Stan okna. Blokadę TX prowadzi arbiter, a nie okno.
#[derive(Debug, Default)]
pub(crate) struct TxStatusWindow {
    is_open: bool,
    focus_first_step: bool,
    /// Generacja arbitra, którą operator widzi.
    seen: Option<u64>,
    /// Zmianę stanu wywołało OFF z tego okna.
    own_off: bool,
    /// Stan zmienił się sam, odkąd operator na niego patrzy.
    changed: bool,
    /// Radia zaznaczone jako sprawdzone, gdy podejrzanych jest więcej niż jedno.
    checked: BTreeSet<RigId>,
}

impl TxStatusWindow {
    pub(crate) fn open(&mut self) {
        *self = Self {
            is_open: true,
            focus_first_step: true,
            ..Self::default()
        };
    }

    pub(crate) fn close(&mut self) {
        self.is_open = false;
    }

    pub(crate) fn is_open(&self) -> bool {
        self.is_open
    }

    /// Zapamiętuje stan, na który patrzy operator. Zmiana stanu kasuje zaznaczenia.
    fn look_at(&mut self, info: Option<&TxUnknownInfo>) {
        let generation = info.map(|info| info.generation);
        if self.seen == generation {
            return;
        }
        self.changed = self.seen.is_some() && generation.is_some() && !self.own_off;
        self.seen = generation;
        self.own_off = false;
        self.checked.clear();
    }
}

/// Przyczyna `Unknown` słowami.
pub(crate) fn reason_text(reason: &TxUnknownReason, lang: Language) -> String {
    match reason {
        TxUnknownReason::Timeout | TxUnknownReason::CommandTimeout => {
            tr(key::TX_STATUS_REASON_TIMEOUT, lang).to_string()
        }
        TxUnknownReason::TransportLoss
        | TxUnknownReason::TransportError
        | TxUnknownReason::ChannelClosed => tr(key::TX_STATUS_REASON_LINK, lang).to_string(),
        TxUnknownReason::ReleaseTimeout => tr(key::TX_STATUS_REASON_RELEASE, lang).to_string(),
        TxUnknownReason::BackendError(error) => Msg::new(key::TX_STATUS_REASON_BACKEND)
            .arg("err", error)
            .text(lang),
        TxUnknownReason::UnconfirmedState | TxUnknownReason::ManualResyncRequired => {
            tr(key::TX_STATUS_REASON_UNCONFIRMED, lang).to_string()
        }
    }
}

/// Godzina UTC chwili `at`, liczona od początku pobytu w `Unknown`.
fn utc_time(info: &TxUnknownInfo, at: tokio::time::Instant) -> String {
    let after = at.saturating_duration_since(info.since);
    let utc = jiff::SignedDuration::try_from(after)
        .ok()
        .and_then(|after| info.since_utc.checked_add(after).ok())
        .unwrap_or(info.since_utc);
    utc.strftime("%H:%M:%S").to_string()
}

fn reading_text(info: &TxUnknownInfo, reading: TxReading, lang: Language) -> String {
    let (message, at) = match reading {
        TxReading::Missing => return tr(key::TX_STATUS_READING_NONE, lang).to_string(),
        TxReading::Receive(at) => (key::TX_STATUS_READING_RX, at),
        TxReading::Transmit(at) => (key::TX_STATUS_READING_TX, at),
    };
    Msg::new(message).arg("time", utc_time(info, at)).text(lang)
}

/// Co operator może teraz zrobić.
fn advice(info: &TxUnknownInfo) -> crate::core::i18n::Key {
    let transmits =
        |rig: &crate::cat::tx_insight::TxSuspect| matches!(rig.reading, TxReading::Transmit(_));
    if info.suspects.iter().any(transmits) {
        key::TX_STATUS_STILL_TX
    } else if info.needs_operator() {
        key::TX_STATUS_OPERATOR_STEP
    } else {
        key::TX_STATUS_FIRST_STEP
    }
}

pub(crate) fn render_tx_status_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.cat.tx_window.is_open {
        return;
    }
    let lang = app.gui.appearance.language;
    let snapshot = app.cat.runtime.snapshot();
    let info = snapshot.tx.unknown.clone();
    app.cat.tx_window.look_at(info.as_ref());
    // Odczyty i wynik OFF przychodzą z radia, bez działania operatora.
    ctx.request_repaint_after(Duration::from_millis(250));

    let mut open = true;
    let mut send_off = false;
    let mut confirm = false;
    let window_id = egui::Id::new(WINDOW_ID);
    egui::Window::new(tr(key::TX_STATUS_TITLE, lang))
        .id(window_id)
        .open(&mut open)
        .resizable(true)
        .default_width(460.0)
        .show(ctx, |ui| {
            a11y::name_window_title_bar(ui.ctx(), window_id, tr(key::TX_STATUS_TITLE, lang));
            let receiving = format!("{} · RX", tr(key::TX_STATE_RECEIVE, lang));
            let (Some(info), TxArbiterState::Unknown { reason, .. }) = (&info, &snapshot.tx_state)
            else {
                let shown = app.tx_shown();
                ui.label(egui::RichText::new(app.tx_shown_text(&shown, &receiving)).strong());
                let note = if matches!(shown, TxShown::Unknown(_)) {
                    key::TX_STATUS_SILENT
                } else {
                    key::TX_STATUS_FREE
                };
                ui.label(tr(note, lang));
                return;
            };
            let palette = ui.palette();
            ui.label(
                egui::RichText::new(tr(key::TX_STATUS_BLOCKED, lang))
                    .strong()
                    .color(palette.danger),
            );
            let since = info.since_utc.strftime("%H:%M:%S").to_string();
            ui.label(Msg::new(key::TX_STATUS_SINCE).arg("time", since).text(lang));
            let reason = reason_text(reason, lang);
            ui.label(
                Msg::new(key::TX_STATUS_REASON)
                    .arg("reason", reason)
                    .text(lang),
            );
            ui.separator();
            let several = info.suspects.len() > 1;
            let window = &mut app.cat.tx_window;
            let labels: Vec<String> = info
                .suspects
                .iter()
                .map(|rig| {
                    crate::gui::tx_status::rig_label(app.config.cat_station.as_ref(), &rig.rig_id)
                })
                .collect();
            for (rig, label) in info.suspects.iter().zip(&labels) {
                let text = format!("{label}: {}", reading_text(info, rig.reading, lang));
                if several {
                    let mut checked = window.checked.contains(&rig.rig_id);
                    if ui.checkbox(&mut checked, text).changed() {
                        if checked {
                            window.checked.insert(rig.rig_id.clone());
                        } else {
                            window.checked.remove(&rig.rig_id);
                        }
                    }
                } else {
                    ui.label(text);
                }
            }
            ui.separator();
            if window.changed {
                ui.label(
                    egui::RichText::new(tr(key::TX_STATUS_CHANGED, lang)).color(palette.warning),
                );
            }
            let advice = tr(advice(info), lang);
            ui.label(advice);
            a11y::status_region(
                ui.ctx(),
                egui::Id::new(STATUS_ID),
                egui::accesskit::Live::Polite,
                advice,
            );
            let first = ui
                .push_id(SEND_OFF_ID, |ui| {
                    ui.button(egui::RichText::new(tr(key::TX_STATUS_SEND_OFF, lang)).strong())
                })
                .inner;
            if std::mem::take(&mut window.focus_first_step) {
                first.request_focus();
            }
            send_off = first.clicked();
            let all_checked = !several
                || info
                    .suspects
                    .iter()
                    .all(|rig| window.checked.contains(&rig.rig_id));
            confirm = ui
                .add_enabled(
                    info.needs_operator() && all_checked,
                    egui::Button::new(tr(key::TX_STATUS_CONFIRM, lang)),
                )
                .on_disabled_hover_text(advice)
                .clicked();
        });

    if send_off {
        app.cat.tx_window.own_off = true;
        let _ = app.dispatch_ptt(
            crate::gui::ptt_input::PttActionSource::ScreenButton,
            crate::gui::ptt_input::PttIntent::RequestOff,
        );
    }
    if confirm && let Some(info) = info {
        let confirmation = OperatorRxConfirmation {
            rigs: info.suspects.into_iter().map(|rig| rig.rig_id).collect(),
            generation: info.generation,
        };
        let rigs = confirmation.rigs.iter().cloned().collect();
        let result = app.cat.runtime.confirm_receive_by_operator(confirmation);
        app.tx_off_notices().watch_confirmation(rigs, result);
    }
    if !open {
        app.cat.tx_window.is_open = false;
    }
}
