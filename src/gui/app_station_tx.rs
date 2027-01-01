// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czy stacja nadaje: jedna odpowiedź dla profili, alertów, okna i kolejnych nadawań
//! (`v1.6.0` 7A).

use super::SpLogApp;
use crate::cat::service::{RigServiceSnapshot, RigServiceState, StateFreshness};
use crate::core::i18n::{Msg, key, tr};
use crate::gui::ptt_input::PttTransmitState;
use crate::gui::tx_status::TxShown;
use std::time::{Duration, Instant};

/// Po takim czasie bez wiadomości z WSJT-X jego ostatni stan nic nie mówi o teraz.
const WSJTX_SILENT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum StationTx {
    Receives,
    /// Nie wiadomo, czy nadajnik jest wyłączony.
    Unknown,
    Transmits,
}

/// Program cyfrowy, który sam włącza nadajnik.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DigitalProgram {
    /// Nazwa instancji WSJT-X albo JTDX.
    Wsjtx(String),
    Js8Call,
}

impl DigitalProgram {
    fn name(&self) -> &str {
        match self {
            Self::Wsjtx(id) => id,
            Self::Js8Call => "JS8Call",
        }
    }

    /// „{program} właśnie nadaje” z nazwami wszystkich programów; `None`, gdy lista jest pusta.
    fn busy(programs: &[Self]) -> Option<Msg> {
        let names: Vec<&str> = programs.iter().map(Self::name).collect();
        let text = match names.len() {
            0 => return None,
            1 => key::DIGITAL_TX_PROGRAM,
            _ => key::DIGITAL_TX_PROGRAMS,
        };
        Some(Msg::new(text).arg("program", names.join(", ")))
    }
}

impl SpLogApp {
    /// Dlaczego teraz nie wolno prosić programu `asked` o nadawanie; `None`, gdy wolno. Jego
    /// własne nadawanie nie przeszkadza.
    pub(crate) fn digital_tx_refusal(&self, asked: &DigitalProgram) -> Option<String> {
        let lang = self.gui.appearance.language;
        let reason = |key| Some(tr(key, lang).to_string());
        match self.ptt_transmit_state() {
            PttTransmitState::Idle => {}
            PttTransmitState::Unknown => return reason(key::DIGITAL_TX_UNKNOWN),
            PttTransmitState::Requesting
            | PttTransmitState::Owned
            | PttTransmitState::Releasing => return reason(key::DIGITAL_TX_BUSY),
        }
        if self.keys_cw_or_voice() {
            return reason(key::DIGITAL_TX_BUSY);
        }
        let programs = self.transmitting_programs();
        let (own, others): (Vec<_>, Vec<_>) =
            programs.into_iter().partition(|program| program == asked);
        if let Some(busy) = DigitalProgram::busy(&others) {
            return Some(busy.text(lang));
        }
        // Program kluczuje najwyżej jedno radio, więc następne nadaje z czego innego.
        if self.radios_transmitting() > own.len() || (own.is_empty() && self.is_transmitting()) {
            return reason(key::DIGITAL_TX_RADIO);
        }
        None
    }

    /// Ile radii zgłasza teraz nadawanie.
    fn radios_transmitting(&self) -> usize {
        let snapshot = self.cat.runtime.snapshot();
        let transmits = |session: &&RigServiceSnapshot| {
            session.lifecycle == RigServiceState::Ready
                && session.freshness == StateFreshness::Fresh
                && session.state.as_ref().is_some_and(|state| state.ptt)
        };
        snapshot.rigs.values().filter(transmits).count()
    }

    /// Czy program sam nadaje tekst CW albo komunikat głosowy.
    fn keys_cw_or_voice(&self) -> bool {
        let cw = &self.gui.dialogs.cw_terminal_dialog;
        self.voice_keyer.tx.is_gated_active()
            || cw.cw_lease_rig.is_some()
            || !cw.buffer.queued_text.is_empty()
    }

    /// Wszystkie programy cyfrowe, które teraz nadają.
    fn transmitting_programs(&self) -> Vec<DigitalProgram> {
        let clients = self.digital.wsjtx.clients.values();
        let mut programs: Vec<DigitalProgram> = clients
            .filter(|client| client.transmitting && self.wsjtx_is_heard(&client.id))
            .map(|client| DigitalProgram::Wsjtx(client.id.clone()))
            .collect();
        if self.digital.js8call_state.connected && self.digital.js8.transmits == Some(true) {
            programs.push(DigitalProgram::Js8Call);
        }
        programs
    }

    /// „{program} właśnie nadaje”; `None`, gdy żaden program cyfrowy nie nadaje.
    pub(crate) fn programs_transmit(&self) -> Option<Msg> {
        DigitalProgram::busy(&self.transmitting_programs())
    }

    /// Czy ostatni stan tej instancji mówi coś o teraz. Inna instancja go nie odświeża.
    fn wsjtx_is_heard(&self, id: &str) -> bool {
        let wsjtx = &self.digital.wsjtx;
        let recent = |at: &Instant| at.elapsed() < WSJTX_SILENT;
        wsjtx.last_message.as_ref().is_some_and(recent) && wsjtx.heard.get(id).is_none_or(recent)
    }

    /// Czy któryś program cyfrowy może nadawać, a nie powiedział, czy to robi. Starsze JS8Call
    /// mówi o nadawaniu dopiero przy pierwszej zmianie, więc jego milczenie nic nie znaczy.
    fn digital_program_is_unknown(&self) -> bool {
        let wsjtx = &self.digital.wsjtx;
        let js8 = &self.digital.js8call_state;
        let mut clients = wsjtx.clients.values();
        clients.any(|client| client.tx_unknown && self.wsjtx_is_heard(&client.id))
            || (js8.connected && js8.version.is_some() && self.digital.js8.transmits.is_none())
    }

    /// Co program wie o nadawaniu stacji: radia, klucz głosowy, CW, WSJT-X, JTDX i JS8Call.
    /// Tylko odczyt.
    pub(crate) fn station_tx(&self) -> StationTx {
        if (self.cat.connected && (self.cat.ptt_active || self.cat.rig_state.ptt))
            || self.keys_cw_or_voice()
            || !self.transmitting_programs().is_empty()
        {
            return StationTx::Transmits;
        }
        match self.tx_shown() {
            TxShown::Receive if self.digital_program_is_unknown() => StationTx::Unknown,
            TxShown::Receive => StationTx::Receives,
            TxShown::Unknown(_) => StationTx::Unknown,
            TxShown::Keying(_) | TxShown::Transmit(_) | TxShown::Releasing(_) => {
                StationTx::Transmits
            }
        }
    }

    /// Czy stacja na pewno nadaje.
    pub(crate) fn is_transmitting(&self) -> bool {
        self.station_tx() == StationTx::Transmits
    }

    /// Czy stacja nadaje albo nie wiadomo, czy nadajnik jest wyłączony.
    pub(crate) fn may_be_transmitting(&self) -> bool {
        self.station_tx() != StationTx::Receives
    }
}
