// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan współpracy z FLDigi: odczyt w tle, odbiór QSO i pobieranie pól do formularza.

use crate::core::i18n::Key;
use crate::core::i18n::key;
use crate::digital::fldigi_link::{FldigiLogListener, FldigiReader, FldigiReading};

/// Nazwa FLDigi w [`crate::digital::program_tuning::ProgramTuning`].
pub const FLDIGI_SOURCE: &str = "FLDigi\0";

/// Pole formularza, które może wypełnić FLDigi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormField {
    Call,
    Band,
    Mode,
    Name,
    Qth,
    Grid,
    RstSent,
    RstRcvd,
}

impl FormField {
    /// Pola poza znakiem, w kolejności wypełniania.
    pub const AFTER_CALL: [Self; 7] = [
        Self::Band,
        Self::Mode,
        Self::Name,
        Self::Qth,
        Self::Grid,
        Self::RstSent,
        Self::RstRcvd,
    ];

    #[must_use]
    pub const fn name(self) -> Key {
        match self {
            Self::Call => key::QSO_CALLSIGN,
            Self::Band => key::QSO_BAND,
            Self::Mode => key::QSO_MODE,
            Self::Name => key::QSO_NAME,
            Self::Qth => key::QSO_QTH,
            Self::Grid => key::QSO_LOCATOR,
            Self::RstSent => key::QSO_RST_SENT,
            Self::RstRcvd => key::QSO_RST_RCVD,
        }
    }
}

/// Pobranie pól, które czeka na decyzje operatora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FldigiFetch {
    /// Znak w formularzu, którego dotyczą pytania; inny znak kasuje pytania.
    pub form_call: String,
    /// Pola, które operator ma już wypełnione inaczej, z wartością z FLDigi.
    pub questions: Vec<(FormField, String)>,
    /// Odczyt z chwili kliknięcia: odpowiedź dotyczy tego, co operator zobaczył.
    pub rest: Vec<(FormField, String)>,
}

#[derive(Debug, Default)]
pub struct FldigiState {
    pub reader: Option<FldigiReader>,
    pub reading: FldigiReading,
    /// Odbiór QSO zapisanych w FLDigi.
    pub log: Option<FldigiLogListener>,
    /// Port, na którym próbowano go uruchomić.
    pub log_port: Option<u16>,
    /// Dlaczego odbiór nie działa.
    pub log_problem: Option<String>,
    pub fetch: Option<FldigiFetch>,
}
