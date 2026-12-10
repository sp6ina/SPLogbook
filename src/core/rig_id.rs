// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Identyfikatory radiostacji ([`RigId`]) i odbiorników ([`ReceiverId`]) — typy danych
//! konfiguracji CAT (D-29: przeniesione z `cat::routing`, które je re-eksportuje).

use serde::{Deserialize, Serialize};
use std::fmt;

/// Silnie typowany, unikalny identyfikator instancji radiostacji w systemie CAT.
///
/// Identyfikator jest niezależny od kolejności rejestracji sesji, indeksów kolekcji
/// oraz nazwy wyświetlanej użytkownikowi. Nie może być pusty ani składać się wyłącznie
/// ze znaków białych.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RigId(String);

impl TryFrom<String> for RigId {
    type Error = RigIdError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::new(s)
    }
}

impl From<RigId> for String {
    fn from(r: RigId) -> Self {
        r.0
    }
}

impl RigId {
    /// Tworzy nowy [`RigId`] po uprzedniej walidacji.
    ///
    /// # Błędy
    /// Zwraca [`RigIdError::Empty`], jeżeli ciąg jest pusty, lub
    /// [`RigIdError::WhitespaceOnly`], jeżeli składa się wyłącznie z białych znaków.
    pub fn new(id: impl Into<String>) -> Result<Self, RigIdError> {
        let raw = id.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if raw.is_empty() {
                return Err(RigIdError::Empty);
            }
            return Err(RigIdError::WhitespaceOnly);
        }
        if raw.chars().any(char::is_control) {
            return Err(RigIdError::ContainsControlCharacters);
        }
        // Ochrona przed przypadkowym umieszczeniem haseł lub tokenów w ID
        if raw.contains("password=") || raw.contains("token=") || raw.contains("secret=") {
            return Err(RigIdError::ContainsSensitiveInfo);
        }
        Ok(Self(trimmed.to_string()))
    }

    /// Zwraca reprezentację tekstową identyfikatora.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Bezpieczny identyfikator logiczny centralnego dyspozytora (huba).
    pub fn hub() -> Self {
        Self("hub".to_string())
    }

    /// Bezpieczny identyfikator logiczny braku przypisania.
    pub fn none() -> Self {
        Self("none".to_string())
    }
}

impl fmt::Display for RigId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Debug for RigId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RigId({:?})", self.0)
    }
}

/// Błędy walidacji identyfikatora [`RigId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RigIdError {
    /// Identyfikator jest pusty.
    Empty,
    /// Identyfikator zawiera wyłącznie białe znaki.
    WhitespaceOnly,
    /// Identyfikator zawiera niedozwolone znaki kontrolne.
    ContainsControlCharacters,
    /// Identyfikator zawiera niedozwolone wzorce poświadczeń/tajemnic.
    ContainsSensitiveInfo,
}

impl fmt::Display for RigIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "RigId nie może być pusty"),
            Self::WhitespaceOnly => {
                write!(f, "RigId nie może składać się wyłącznie z białych znaków")
            }
            Self::ContainsControlCharacters => {
                write!(f, "RigId nie może zawierać znaków kontrolnych")
            }
            Self::ContainsSensitiveInfo => {
                write!(f, "RigId nie może zawierać tokenów ani poświadczeń")
            }
        }
    }
}

impl std::error::Error for RigIdError {}

/// Silnie typowany identyfikator odbiornika / VFO / slice.
///
/// Gwarantuje brak niepożądanego aliasowania pomiędzy tradycyjnym modelem VFO (Main, Sub, VfoA, VfoB)
/// a wieloodbiornikową architekturą SDR Multi-Slice (np. FlexRadio SmartSDR `Slice(u32)`).
/// Wartość `Slice(0)` nie jest równoważna ani `VfoA`, ani `Main`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ReceiverId {
    /// Główny odbiornik klasycznego radia.
    Main,
    /// Odbiornik pomocniczy (Sub-receiver) klasycznego radia (np. dual watch, KRX3, FT-991A/FTDX101).
    Sub,
    /// Dedykowany VFO A w protokołach bazujących na VFO (np. Yaesu, Kenwood).
    VfoA,
    /// Dedykowany VFO B w protokołach bazujących na VFO.
    VfoB,
    /// Niezależny plaster odbiorczy SDR (FlexRadio SmartSDR Slice ID `0..=7`).
    Slice(u32),
    /// Odbiornik o niestandardowej tożsamości zdefiniowanej przez backend.
    BackendDefined(String),
}

impl ReceiverId {
    /// Tworzy niestandardowy identyfikator odbiornika specyficzny dla backendu.
    ///
    /// # Błędy
    /// Zwraca [`ReceiverIdError::EmptyBackendDefined`], jeśli ciąg jest pusty lub zawiera tylko spacje.
    pub fn backend_defined(id: impl Into<String>) -> Result<Self, ReceiverIdError> {
        let raw = id.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ReceiverIdError::EmptyBackendDefined);
        }
        Ok(Self::BackendDefined(trimmed.to_string()))
    }

    /// Tworzy identyfikator VFO-A.
    pub const fn vfo_a() -> Self {
        Self::VfoA
    }

    /// Tworzy identyfikator VFO-B.
    pub const fn vfo_b() -> Self {
        Self::VfoB
    }

    /// Tworzy identyfikator plastra SDR.
    pub const fn slice(id: u32) -> Self {
        Self::Slice(id)
    }

    /// Sprawdza, czy odbiornik jest klasycznym VFO (VFO-A lub VFO-B).
    pub fn is_vfo(&self) -> bool {
        matches!(self, Self::VfoA | Self::VfoB)
    }

    /// Zwraca indeks plastra SDR, jeśli odbiornik reprezentuje `Slice(u32)`.
    pub fn slice_index(&self) -> Option<u32> {
        self.as_slice_id()
    }

    /// Sprawdza, czy odbiornik jest plastrem SDR Multi-Slice.
    pub fn is_slice(&self) -> bool {
        matches!(self, Self::Slice(_))
    }

    /// Pobiera numer plastra SDR, jeśli odbiornik reprezentuje `Slice(u32)`.
    pub fn as_slice_id(&self) -> Option<u32> {
        match self {
            Self::Slice(id) => Some(*id),
            _ => None,
        }
    }
}

impl fmt::Display for ReceiverId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Main => write!(f, "main"),
            Self::Sub => write!(f, "sub"),
            Self::VfoA => write!(f, "vfo_a"),
            Self::VfoB => write!(f, "vfo_b"),
            Self::Slice(id) => write!(f, "slice_{id}"),
            Self::BackendDefined(s) => write!(f, "backend:{s}"),
        }
    }
}

/// Błędy walidacji identyfikatora [`ReceiverId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiverIdError {
    /// Wariant `BackendDefined` nie może być pusty.
    EmptyBackendDefined,
}

impl fmt::Display for ReceiverIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBackendDefined => {
                write!(
                    f,
                    "identyfikator ReceiverId::BackendDefined nie może być pusty"
                )
            }
        }
    }
}

impl std::error::Error for ReceiverIdError {}
