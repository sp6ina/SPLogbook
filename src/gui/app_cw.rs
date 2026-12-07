// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Nadawanie CW z GUI (STAGE-V140-S6): podłączenie klucza, makra, terminal i postęp.

use super::SpLogApp;
use crate::cat::cw_keyer::{self, CwCommand, CwEvent, CwKeyerError, CwKeyerKind, CwSendError};
use crate::core::i18n::{Msg, key};
use crate::gui::cw_terminal::{CwTerminalAction, keyer_kind_label};

impl SpLogApp {
    /// Podłącza klucz wybrany w ustawieniach. Błąd otwarcia portu jest zgłaszany.
    pub fn connect_cw_keyer(&mut self) {
        self.disconnect_cw_keyer();
        let settings = self.config.cw.keyer.clone();
        let opened = match settings.kind {
            CwKeyerKind::WinKeyer => cw_keyer::open_winkeyer(&settings),
            CwKeyerKind::SerialDtr | CwKeyerKind::SerialRts => {
                cw_keyer::open_serial_line(&settings)
            }
            CwKeyerKind::Hamlib => Ok(cw_keyer::spawn_hamlib(
                self.config.cat_host.clone(),
                self.config.cat_port,
                settings.wpm,
            )),
            // F-06: enkoder CW radia SDR przez aktywne połączenie CAT i arbiter TX.
            CwKeyerKind::Tci | CwKeyerKind::FlexCwx => {
                let snapshot = self.cat.runtime.snapshot();
                cw_keyer::cat_keyer_rig(self.config.cat_station.as_ref(), &snapshot, settings.kind)
                    .map(|rig_id| {
                        cw_keyer::spawn_cat_keyer(
                            self.cat.runtime.clone(),
                            rig_id,
                            settings.kind,
                            settings.wpm,
                        )
                    })
                    .ok_or(CwKeyerError::NoCatRig)
            }
        };
        let lang = self.gui.appearance.language;
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        match opened {
            Ok(handle) => {
                terminal.keyer = Some(handle);
                terminal.ready = false;
                terminal.status_text =
                    Msg::new(key::CW_TERM_CONNECTING).text(self.gui.appearance.language);
            }
            Err(CwKeyerError::NoCatRig) => self.fail(
                Msg::new(key::CW_KEYER_NO_CAT_RIG)
                    .arg("kind", keyer_kind_label(settings.kind, lang)),
            ),
            Err(e) => self.fail(Msg::new(key::CW_KEYER_ERROR).arg("err", e)),
        }
    }

    /// Zwalnia dzierżawę CW w arbitrze TX, jeśli klucz ją trzyma.
    fn release_cw_lease(&mut self) {
        if let Some(rig) = self.gui.dialogs.cw_terminal_dialog.cw_lease_rig.take() {
            self.cat.runtime.try_end_local_cw(&rig);
        }
    }

    /// Odłącza klucz; zadanie klucza zwalnia linie i zamyka WinKeyera.
    pub fn disconnect_cw_keyer(&mut self) {
        self.release_cw_lease();
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        // Zamknięcie uchwytu przerywa każde opóźnienie nadawania i zwalnia klucz oraz PTT.
        if terminal.keyer.take().is_some() {
            terminal.ready = false;
            terminal.buffer.abort();
            terminal.status_text =
                crate::core::i18n::tr(key::CW_TERM_DISCONNECTED, self.gui.appearance.language)
                    .to_string();
        }
    }

    /// Zamknięcie klucza przy wyjściu z programu: przerwanie nadawania i ograniczone
    /// czekanie, aż zadanie klucza zwolni linie klucza i PTT (B-06).
    pub fn shutdown_cw_keyer(&mut self, timeout: std::time::Duration) {
        self.release_cw_lease();
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        terminal.ready = false;
        terminal.buffer.abort();
        if let Some(keyer) = terminal.keyer.take()
            && !keyer.shutdown(timeout)
        {
            log::warn!("CW keyer did not confirm shutdown within {timeout:?}");
        }
    }

    /// Wysyła tekst do klucza i dopisuje go do bufora terminala. Bez podłączonego klucza
    /// nic nie jest „udawane”: operator dostaje ostrzeżenie.
    ///
    /// Bramki wejściowe: modal i brak fokusu okna blokują start CW. Fokus pola tekstowego
    /// jest świadomie pomijany — makra F1–F8 i terminal działają podczas wpisywania znaku.
    /// F-15 (D1b/D1a) nie dotyczy CW. Bez połączonego radia w `CatRuntime` tekst jest
    /// odrzucany, chyba że włączono tryb „klucz samodzielny” (D-02); bramki wejściowe
    /// obowiązują w obu trybach. Pełna kolejka klucza odrzuca tekst bez blokowania.
    pub fn send_cw(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let gates = self.ptt.gates;
        if gates.modal_open || !gates.window_focused {
            self.warn(Msg::new(key::CW_KEYER_INPUT_BLOCKED));
            return;
        }
        if self.gui.dialogs.cw_terminal_dialog.keyer.is_none() {
            self.warn(Msg::new(key::CW_KEYER_NOT_CONNECTED));
            return;
        }

        // Dzierżawa TX: radio aktywne jako TX albo RX.
        let (rig, rig_connected) = {
            let snap = self.cat.runtime.snapshot();
            let rig = snap
                .active_tx
                .as_ref()
                .or(snap.active_rx.as_ref())
                .map(|target| target.rig_id.clone());
            let connected = cw_rig_connected(&snap, rig.as_ref());
            (rig, connected)
        };
        // D-02: bez połączonego radia w `CatRuntime` program nie zna pasma, trybu ani stanu
        // TX, więc CW jest zablokowane dla każdego rodzaju klucza, chyba że operator świadomie
        // włączył tryb „klucz samodzielny”.
        if !rig_connected && !self.config.cw.keyer.standalone_key {
            self.warn(Msg::new(key::CW_KEYER_NO_CAT_BLOCKED));
            return;
        }
        // Dzierżawa tylko dla połączonego radia: w trybie samodzielnym bez połączenia nie ma
        // komu jej udzielić (audyt MED-02).
        if rig_connected && let Some(rig_id) = rig {
            let wpm = self.config.cw.keyer.wpm;
            let duration =
                crate::cat::hub::cw_lease_duration(text, wpm) + std::time::Duration::from_secs(2);
            if let Err(error) = self.cat.runtime.try_begin_local_cw(&rig_id, duration) {
                log::warn!("CW keying refused by the TX arbiter: {error}");
                self.warn(Msg::new(key::CW_KEYER_TX_REFUSED).arg("err", error.to_string()));
                return;
            }
            self.gui.dialogs.cw_terminal_dialog.cw_lease_rig = Some(rig_id);
        }

        let sent = {
            let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
            let Some(keyer) = terminal.keyer.as_ref() else {
                self.warn(Msg::new(key::CW_KEYER_NOT_CONNECTED));
                return;
            };
            let sent = keyer.try_send(CwCommand::Send(text.to_string()));
            if sent.is_ok() {
                terminal.buffer.append_to_queue(text);
            }
            sent
        };
        match sent {
            Ok(()) => {}
            // Pełna kolejka: tekst odrzucony bez czekania; to, co już czeka, nadaje się dalej.
            Err(CwSendError::Full) => {
                if self
                    .gui
                    .dialogs
                    .cw_terminal_dialog
                    .buffer
                    .queued_text
                    .is_empty()
                {
                    self.release_cw_lease();
                }
                self.warn(
                    Msg::new(key::CW_KEYER_QUEUE_FULL)
                        .arg("max", cw_keyer::MAX_PENDING_CHARS.to_string()),
                );
            }
            Err(CwSendError::Closed) => {
                self.release_cw_lease();
                self.disconnect_cw_keyer();
                self.warn(Msg::new(key::CW_KEYER_NOT_CONNECTED));
            }
        }
    }

    /// Natychmiastowe przerwanie nadawania. Zawsze dozwolone: bez dzierżawy i bez bramek,
    /// także w stanie `Unknown`; zwalnia dzierżawę CW.
    pub fn abort_cw(&mut self) {
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        if let Some(keyer) = terminal.keyer.as_ref() {
            keyer.send(CwCommand::Abort);
        }
        terminal.buffer.abort();
        if let Some(rig_id) = terminal.cw_lease_rig.take() {
            self.cat.runtime.try_end_local_cw(&rig_id);
        }
    }

    /// Makro z podstawionymi zmiennymi (`%MYCALL%`, `%HISCALL%`, `%RST%`, `%SERIAL%`,
    /// `%MYQTH%`, `%MYLOC%`).
    pub fn resolve_cw_macro(&self, text: &str) -> String {
        text.replace("%MYCALL%", &self.config.station.callsign)
            .replace("%MYQTH%", &self.config.station.city)
            .replace("%MYLOC%", &self.config.station.gridsquare)
            .replace("%HISCALL%", &self.entry.callsign)
            .replace("%RST%", &self.entry.rst_sent)
            .replace("%SERIAL%", &format!("{:03}", self.contest.stx))
    }

    /// Nadaje makro (okno makr, terminal, pluginy).
    pub fn transmit_cw_macro(&mut self, text: &str) {
        let resolved = self.resolve_cw_macro(text);
        let with_gap = if resolved.ends_with(' ') {
            resolved
        } else {
            format!("{resolved} ")
        };
        self.send_cw(&with_gap);
    }

    /// Wykonuje działania wybrane w terminalu CW.
    pub fn apply_cw_terminal_actions(&mut self, actions: Vec<CwTerminalAction>) {
        for action in actions {
            match action {
                CwTerminalAction::Connect => self.connect_cw_keyer(),
                CwTerminalAction::Disconnect => self.disconnect_cw_keyer(),
                CwTerminalAction::Send(text) => self.send_cw(&text),
                CwTerminalAction::Macro(index) => {
                    if let Some(text) = self.cw.macros.get(index).cloned() {
                        self.transmit_cw_macro(&text);
                    }
                }
                CwTerminalAction::Abort => self.abort_cw(),
                CwTerminalAction::SetSpeed(wpm) => {
                    if let Some(keyer) = self.gui.dialogs.cw_terminal_dialog.keyer.as_ref() {
                        keyer.send(CwCommand::SetSpeed(wpm));
                    }
                }
                CwTerminalAction::SettingsChanged => self.save_station_config(),
            }
        }
    }

    /// Zdarzenia klucza: postęp nadawania, gotowość, błędy, zamknięcie.
    pub fn poll_cw_keyer(&mut self) {
        let lang = self.gui.appearance.language;
        let events = match self.gui.dialogs.cw_terminal_dialog.keyer.as_ref() {
            Some(keyer) => keyer.drain_events(),
            None => return,
        };
        for event in events {
            let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
            match event {
                CwEvent::Ready(detail) => {
                    terminal.ready = true;
                    terminal.status_text = Msg::new(key::CW_TERM_READY)
                        .arg("detail", keyer_description(&self.config.cw.keyer, &detail))
                        .text(lang);
                }
                CwEvent::Sent(count) => terminal.buffer.advance_sent(count),
                CwEvent::Idle => {
                    if !terminal.buffer.queued_text.is_empty() {
                        terminal.buffer.abort();
                    }
                    self.release_cw_lease();
                }
                CwEvent::Error(e) => {
                    terminal.buffer.abort();
                    let message = match e {
                        CwKeyerError::TxRefused(detail) => {
                            Msg::new(key::CW_KEYER_TX_REFUSED).arg("err", detail)
                        }
                        other => Msg::new(key::CW_KEYER_ERROR).arg("err", other),
                    };
                    self.release_cw_lease();
                    self.fail(message);
                }
                CwEvent::Closed => {
                    terminal.keyer = None;
                    terminal.ready = false;
                    terminal.status_text =
                        crate::core::i18n::tr(key::CW_TERM_DISCONNECTED, lang).to_string();
                    self.release_cw_lease();
                }
            }
        }
        if !self
            .gui
            .dialogs
            .cw_terminal_dialog
            .buffer
            .queued_text
            .is_empty()
        {
            self.runtime.request_repaint();
        }
    }
}

/// Opis klucza w pasku stanu terminala.
fn keyer_description(settings: &cw_keyer::CwKeyerSettings, detail: &str) -> String {
    if !settings.kind.needs_port() || settings.port.is_empty() {
        detail.to_string()
    } else if detail.is_empty() {
        settings.port.clone()
    } else {
        format!("{detail} ({})", settings.port)
    }
}

/// D-02: radio aktywne jako TX/RX jest „połączone”, gdy jego sesja przyjmuje polecenia
/// (`Ready` albo `Degraded`). Sama obecność w `snap.rigs` nie wystarcza — sesja w stanie
/// `Created`, `Connecting`, `Synchronizing`, `Disconnecting`, `Disconnected` lub `Failed`
/// nie zna pasma, trybu ani stanu TX (audyt MED-02).
pub(crate) fn cw_rig_connected(
    snapshot: &crate::cat::hub::RigHubSnapshot,
    rig: Option<&crate::cat::routing::RigId>,
) -> bool {
    use crate::cat::service::RigServiceState;
    rig.and_then(|id| snapshot.rigs.get(id))
        .is_some_and(|session| {
            matches!(
                session.lifecycle,
                RigServiceState::Ready | RigServiceState::Degraded
            )
        })
}
