// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czy stacja nadaje: jedna odpowiedź dla profili, alertów, okna i kolejnych nadawań
//! (`v1.6.0` 7A).

use super::SpLogApp;
use crate::core::i18n::{Msg, key, tr};
use crate::gui::ptt_input::PttTransmitState;
use crate::gui::tx_status::TxShown;
use std::time::Duration;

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
    /// „{program} właśnie nadaje”.
    pub(crate) fn busy(&self) -> Msg {
        let name = match self {
            Self::Wsjtx(id) => id,
            Self::Js8Call => "JS8Call",
        };
        Msg::new(key::DIGITAL_TX_PROGRAM).arg("program", name)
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
        match self.transmitting_program() {
            Some(program) if std::mem::discriminant(&program) == std::mem::discriminant(asked) => {
                None
            }
            Some(program) => Some(program.busy().text(lang)),
            None if self.is_transmitting() => reason(key::DIGITAL_TX_RADIO),
            None => None,
        }
    }

    /// Czy program sam nadaje tekst CW albo komunikat głosowy.
    fn keys_cw_or_voice(&self) -> bool {
        let cw = &self.gui.dialogs.cw_terminal_dialog;
        self.voice_keyer.tx.is_gated_active()
            || cw.cw_lease_rig.is_some()
            || !cw.buffer.queued_text.is_empty()
    }

    /// Program cyfrowy, który teraz nadaje.
    pub(crate) fn transmitting_program(&self) -> Option<DigitalProgram> {
        let wsjtx = &self.digital.wsjtx;
        let client = wsjtx.clients.values().find(|client| client.transmitting);
        if let Some(client) = client.filter(|_| self.wsjtx_is_heard()) {
            return Some(DigitalProgram::Wsjtx(client.id.clone()));
        }
        let js8 = self.digital.js8call_state.connected && self.digital.js8.transmits == Some(true);
        js8.then_some(DigitalProgram::Js8Call)
    }

    fn wsjtx_is_heard(&self) -> bool {
        let last = self.digital.wsjtx.last_message;
        last.is_some_and(|at| at.elapsed() < WSJTX_SILENT)
    }

    /// Czy któryś program cyfrowy może nadawać, a nie powiedział, czy to robi. Starsze JS8Call
    /// mówi o nadawaniu dopiero przy pierwszej zmianie, więc jego milczenie nic nie znaczy.
    fn digital_program_is_unknown(&self) -> bool {
        let wsjtx = &self.digital.wsjtx;
        let js8 = &self.digital.js8call_state;
        (self.wsjtx_is_heard() && wsjtx.clients.values().any(|client| client.tx_unknown))
            || (js8.connected && js8.version.is_some() && self.digital.js8.transmits.is_none())
    }

    /// Co program wie o nadawaniu stacji: radia, klucz głosowy, CW, WSJT-X, JTDX i JS8Call.
    /// Tylko odczyt.
    pub(crate) fn station_tx(&self) -> StationTx {
        if (self.cat.connected && (self.cat.ptt_active || self.cat.rig_state.ptt))
            || self.keys_cw_or_voice()
            || self.transmitting_program().is_some()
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
