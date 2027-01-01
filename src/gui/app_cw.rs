// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Nadawanie CW z GUI (STAGE-V140-S6): podłączenie klucza, makra, terminal i postęp.

use super::SpLogApp;
use crate::cat::cw_keyer::{self, CwCommand, CwEvent, CwKeyerError, CwKeyerKind, CwSendError};
use crate::cat::morse::estimated_duration;
use crate::cat::routing::RigId;
use crate::cat::tx_arbiter::{CW_KEYING_MAX, TxArbiterError};
use crate::core::i18n::{Msg, key};
use crate::gui::cw_terminal::{CwTerminalAction, keyer_kind_label};
use crate::gui::tx_status::minutes_seconds;
use std::time::Duration;

/// Najdłuższe czekanie w tle, aż klucz zatrzyma radio przy odłączaniu.
const CW_CLOSE_LIMIT: Duration = Duration::from_secs(5);

fn text_too_long() -> Msg {
    Msg::new(key::CW_KEYER_TOO_LONG).arg("max", (CW_KEYING_MAX.as_secs() / 60).to_string())
}

impl SpLogApp {
    /// Podłącza klucz wybrany w ustawieniach. Błąd otwarcia portu jest zgłaszany.
    pub fn connect_cw_keyer(&mut self) {
        self.disconnect_cw_keyer();
        let settings = self.config.cw.keyer.clone();
        let mut keyer_rig = None;
        let opened = match settings.kind {
            CwKeyerKind::WinKeyer => cw_keyer::open_winkeyer(&settings),
            CwKeyerKind::SerialDtr | CwKeyerKind::SerialRts => {
                cw_keyer::open_serial_line(&settings)
            }
            // Adres `rigctld` radia ze stacji, a nie ostatnio zapisany w ustawieniach.
            CwKeyerKind::Hamlib => cw_keyer::hamlib_keyer_rig(
                self.config.cat_station.as_ref(),
                &self.cat.runtime.snapshot(),
            )
            .map(|(rig_id, host, port)| {
                keyer_rig = Some((settings.kind, rig_id));
                cw_keyer::spawn_hamlib(host, port, settings.wpm)
            })
            .ok_or(CwKeyerError::NoCatRig),
            // F-06: enkoder CW radia SDR przez aktywne połączenie CAT i arbiter TX.
            CwKeyerKind::Tci | CwKeyerKind::FlexCwx => {
                let snapshot = self.cat.runtime.snapshot();
                cw_keyer::cat_keyer_rig(self.config.cat_station.as_ref(), &snapshot, settings.kind)
                    .map(|rig_id| {
                        keyer_rig = Some((settings.kind, rig_id.clone()));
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
                terminal.keyer_rig = keyer_rig;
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
        if let Some((rig, text)) = self.take_cw_lease() {
            self.cat.runtime.try_end_local_cw_up_to(&rig, text);
        }
    }

    /// Radio i numer tekstu dzierżawy, którą okno przestaje prowadzić.
    fn take_cw_lease(&mut self) -> Option<(RigId, u64)> {
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        let rig = terminal.cw_lease_rig.take()?;
        Some((rig, terminal.cw_lease_text))
    }

    /// Limit czasu nadawania radia, dla którego klucz nadaje.
    fn cw_time_limit(&self, rig: Option<&RigId>) -> Duration {
        let station = self.config.cat_station.as_ref();
        station.zip(rig).map_or(
            crate::cat::service::TX_WATCHDOG_TIMEOUT,
            |(station, rig)| station.tx_watchdog(rig),
        )
    }

    /// Odłącza klucz; zadanie klucza zwalnia linie i zamyka WinKeyera. Dzierżawa kończy się
    /// dopiero wtedy, gdy klucz to potwierdzi.
    pub fn disconnect_cw_keyer(&mut self) {
        let Some(keyer) = self.gui.dialogs.cw_terminal_dialog.keyer.take() else {
            self.release_cw_lease();
            return;
        };
        // Przerywa każde opóźnienie nadawania i zwalnia klucz oraz PTT, bez czekania.
        keyer.close();
        if let Some((rig, text)) = self.take_cw_lease() {
            let runtime = self.cat.runtime.clone();
            tokio::task::spawn_blocking(move || {
                if keyer.shutdown(CW_CLOSE_LIMIT) {
                    runtime.try_end_local_cw_up_to(&rig, text);
                }
            });
        }
        self.show_keyer_disconnected();
    }

    fn show_keyer_disconnected(&mut self) {
        let lang = self.gui.appearance.language;
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        terminal.keyer_rig = None;
        terminal.ready = false;
        terminal.buffer.abort();
        terminal.status_text = crate::core::i18n::tr(key::CW_TERM_DISCONNECTED, lang).to_string();
    }

    /// Każe kluczowi przerwać nadawanie, bez czekania. Początek zamykania programu.
    pub(super) fn close_cw_keyer(&self) {
        if let Some(keyer) = &self.gui.dialogs.cw_terminal_dialog.keyer {
            keyer.close();
        }
    }

    /// Zamknięcie klucza przy wyjściu z programu: przerwanie nadawania i ograniczone
    /// czekanie, aż zadanie klucza zwolni linie klucza i PTT (B-06).
    pub fn shutdown_cw_keyer(&mut self, timeout: std::time::Duration) {
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        terminal.ready = false;
        terminal.buffer.abort();
        if let Some(keyer) = terminal.keyer.take()
            && !keyer.shutdown(timeout)
        {
            log::warn!("CW keyer did not confirm shutdown within {timeout:?}");
            return;
        }
        self.release_cw_lease();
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
        if rig_connected && let Some(busy) = self.programs_transmit() {
            self.warn(busy);
            return;
        }
        // Aktywne jest już inne radio: klucz ma nadawać przez nie, a nie przez poprzednie.
        let other_rig = {
            let keyer_rig = self.gui.dialogs.cw_terminal_dialog.keyer_rig.as_ref();
            keyer_rig.is_some_and(|(_, keyer_rig)| Some(keyer_rig) != rig.as_ref())
        };
        if other_rig {
            self.connect_cw_keyer();
        }
        let limit = self.cw_time_limit(rig.as_ref());
        let terminal = &self.gui.dialogs.cw_terminal_dialog;
        let Some(keyer) = terminal.keyer.as_ref() else {
            return;
        };
        // Czas liczy się według najwolniejszego tempa, którym klucz może jeszcze nadawać.
        let mut wpm = self.config.cw.keyer.wpm.min(keyer.pace());
        if terminal.cw_lease_rig.is_some() {
            wpm = wpm.min(terminal.cw_lease_wpm);
        }
        if !keyer.has_room(text.chars().count()) {
            self.warn_cw_queue_full();
            return;
        }
        let keyed_by_hub = matches!(
            terminal.keyer_rig,
            Some((CwKeyerKind::Tci | CwKeyerKind::FlexCwx, _))
        );
        if !keyed_by_hub {
            keyer.set_limit(limit);
        }
        // Ostrzeżenie przed nadaniem, raz: przy tekście, z którym kolejka przekracza limit.
        let waiting = &terminal.buffer.queued_text;
        let total = estimated_duration(&format!("{waiting}{text}"), wpm);
        if total > limit && (waiting.is_empty() || estimated_duration(waiting, wpm) <= limit) {
            self.warn(
                Msg::new(key::CW_KEYER_OVER_LIMIT)
                    .arg("time", minutes_seconds(total))
                    .arg("limit", minutes_seconds(limit)),
            );
        }
        let mut fresh_lease = false;
        // Dzierżawa tylko dla połączonego radia: w trybie samodzielnym bez połączenia nie ma
        // komu jej udzielić (audyt MED-02).
        // Dla TCI i SmartSDR dzierżawę bierze hub razem z poleceniem `SendCw`.
        if rig_connected
            && !keyed_by_hub
            && let Some(rig_id) = rig
        {
            let duration = estimated_duration(text, wpm);
            match self.cat.runtime.try_begin_local_cw(&rig_id, duration) {
                Ok(()) => {}
                Err(TxArbiterError::CwTooLong { .. }) => {
                    self.warn(text_too_long());
                    return;
                }
                Err(error) => {
                    log::warn!("CW keying refused by the TX arbiter: {error}");
                    self.warn(Msg::new(key::CW_KEYER_TX_REFUSED).arg("err", error.to_string()));
                    return;
                }
            }
            let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
            fresh_lease = terminal.cw_lease_rig.replace(rig_id).is_none();
            terminal.cw_lease_text = self.cat.runtime.last_local_cw();
            terminal.cw_lease_wpm = wpm;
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
            // Pełna kolejka: tekst odrzucony bez czekania; to, co już czeka, nadaje się dalej
            // pod swoją dzierżawą.
            Err(CwSendError::Full) => {
                if fresh_lease {
                    self.release_cw_lease();
                }
                self.warn_cw_queue_full();
            }
            Err(CwSendError::Closed) => {
                self.release_cw_lease();
                self.disconnect_cw_keyer();
                self.warn(Msg::new(key::CW_KEYER_NOT_CONNECTED));
            }
        }
    }

    fn warn_cw_queue_full(&mut self) {
        self.warn(
            Msg::new(key::CW_KEYER_QUEUE_FULL).arg("max", cw_keyer::MAX_PENDING_CHARS.to_string()),
        );
    }

    /// Natychmiastowe przerwanie nadawania. Zawsze dozwolone: bez dzierżawy i bez bramek,
    /// także w stanie `Unknown`. Dzierżawę CW zwalnia dopiero [`CwEvent::Idle`], czyli klucz,
    /// który naprawdę przestał nadawać.
    pub fn abort_cw(&mut self) {
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        let keyer = terminal.keyer.as_ref();
        let stopping = keyer.is_some_and(|keyer| keyer.send(CwCommand::Abort));
        terminal.buffer.abort();
        if !stopping {
            self.release_cw_lease();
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
            .replace(
                "%SERIAL%",
                &format!("{:03}", self.next_serial(&self.entry.band)),
            )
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
                    // Wolniej znaczy dłużej: blokada drugiego radia obejmuje resztę tekstu,
                    // także tego, który klucz już oddał radiu. Szybciej niczego nie skraca.
                    let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
                    if let Some(rig) = &terminal.cw_lease_rig
                        && wpm < terminal.cw_lease_wpm
                    {
                        let before = std::mem::replace(&mut terminal.cw_lease_wpm, wpm);
                        self.cat.runtime.slow_local_cw(rig, before, wpm);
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
                // Koniec ostatniego tekstu: wcześniejsze klucz pomija, gdy czeka następny.
                CwEvent::Idle => self.release_cw_lease(),
                CwEvent::Error(e) => {
                    let message = match e {
                        CwKeyerError::TxRefused(detail) => {
                            Msg::new(key::CW_KEYER_TX_REFUSED).arg("err", detail)
                        }
                        CwKeyerError::TooLong => text_too_long(),
                        other => Msg::new(key::CW_KEYER_ERROR).arg("err", other),
                    };
                    // Błąd nie znaczy, że radio już nie nadaje: dzierżawę kończy `Idle` albo
                    // `Closed`, które klucz zgłasza po zatrzymaniu.
                    self.fail(message);
                }
                CwEvent::LimitReached(limit) => {
                    self.warn(
                        Msg::new(key::CW_KEYER_LIMIT_REACHED).arg("time", minutes_seconds(limit)),
                    );
                }
                CwEvent::Closed => {
                    terminal.keyer = None;
                    terminal.keyer_rig = None;
                    terminal.ready = false;
                    terminal.status_text =
                        crate::core::i18n::tr(key::CW_TERM_DISCONNECTED, lang).to_string();
                    self.release_cw_lease();
                }
            }
        }
        // Skończone i przerwane teksty znikają z bufora, a późniejszy zostaje.
        let terminal = &mut self.gui.dialogs.cw_terminal_dialog;
        let waiting = (terminal.keyer.as_ref()).map_or(0, cw_keyer::CwKeyerHandle::pending_chars);
        terminal.buffer.keep_last(waiting);
        if !terminal.buffer.queued_text.is_empty() {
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

/// D-02: radio aktywne jako TX/RX jest „połączone” wyłącznie w stanie `Ready`. Sama obecność
/// w `snap.rigs` nie wystarcza — sesja w stanie `Created`, `Connecting`, `Synchronizing`,
/// `Disconnecting`, `Disconnected` lub `Failed` nie zna pasma, trybu ani stanu TX (audyt
/// MED-02). `Degraded` też jest wykluczone (re-audyt MED-R2-01): telemetria jest `Stale`,
/// trwa auto-reconnect, a CAT-017 zabrania w nim `SetPtt(true)`.
pub(crate) fn cw_rig_connected(
    snapshot: &crate::cat::hub::RigHubSnapshot,
    rig: Option<&crate::cat::routing::RigId>,
) -> bool {
    use crate::cat::service::RigServiceState;
    rig.and_then(|id| snapshot.rigs.get(id))
        .is_some_and(|session| session.lifecycle == RigServiceState::Ready)
}
