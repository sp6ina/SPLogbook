// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Definicje struktur i typów wiadomości protokołu synchronizacji v2 (`src/sync/protocol.rs`).

use super::error::SyncError;
use crate::core::qso::{QsoIdentity, QsoRecord};
use serde::{Deserialize, Serialize};

/// Wersja protokołu synchronizacji v2.
pub const PROTOCOL_VERSION: u16 = 2;

/// Unikalny identyfikator nagłówka protokołu ("SPLOGSYNC").
pub const MAGIC: &str = "SPLOGSYNC";

/// Początkowa jawna ramka wysyłana przez klienta (Peer) do serwera (Host).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClientHello {
    pub magic: String,
    pub protocol: u16,
    pub station: String,
    pub client_nonce: [u8; 16],
}

/// Jawna ramka odpowiedzi serwera (Host) z wygenerowaną solą oraz noncem.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerHello {
    pub protocol: u16,
    pub station: String,
    pub salt: [u8; 16],
    pub server_nonce: [u8; 16],
}

/// Jawna ramka odrzucenia połączenia przy niezgodności wersji lub magica.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reject {
    pub expected: u16,
}

/// Dziennik stacji podany w powitaniu: identyfikator i nazwa do pokazania.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct JournalTag {
    pub id: String,
    pub name: String,
}

impl JournalTag {
    /// Dziennik znany tylko z identyfikatora.
    #[must_use]
    pub fn unnamed(id: &str) -> Self {
        Self {
            id: id.to_string(),
            name: id.to_string(),
        }
    }
}

/// Stacja przyjmuje [`Message::Proposal`]. Nowe wiadomości idą tylko do stacji, która je
/// zapowiedziała w powitaniu: `1.5.0` zrywa połączenie na nieznanej wiadomości.
pub const FEATURE_PROPOSALS: &str = "proposals";

/// Poprawka (`after`) albo usunięcie (brak `after`) QSO na innej stacji. To propozycja: decyduje
/// operator stacji, która ją dostała.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProposedChange {
    /// Dziennik stacji, która zmieniła QSO.
    pub journal: String,
    pub before: Box<QsoRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Box<QsoRecord>>,
}

impl ProposedChange {
    /// Cofnięte usunięcie: QSO wróciło bez zmian, więc `after` jest takie jak `before`.
    #[must_use]
    pub fn restored(journal: &str, qso: &QsoRecord) -> Self {
        Self {
            journal: journal.to_string(),
            before: Box::new(qso.clone()),
            after: Some(Box::new(qso.clone())),
        }
    }

    #[must_use]
    pub fn is_restored(&self) -> bool {
        self.after.as_ref() == Some(&self.before)
    }
}

/// Wiadomości przesyłane wewnątrz uwierzytelnionej, szyfrowanej sesji.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Message {
    /// Pola nieobowiązkowe są od `1.6.0`; starsza stacja ich nie wysyła i je pomija.
    Hello {
        station: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        journal: Option<JournalTag>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
    },
    Qso(Box<QsoRecord>),
    Inventory {
        journal: String,
        identities: Vec<QsoIdentity>,
        last: bool,
    },
    Request {
        identities: Vec<QsoIdentity>,
        last: bool,
    },
    Records {
        qsos: Vec<QsoRecord>,
        last: bool,
    },
    /// Tylko do stacji z [`FEATURE_PROPOSALS`].
    Proposal {
        changes: Vec<ProposedChange>,
    },
    Ping,
    Pong,
    Bye,
}

impl Message {
    /// Powitanie tej wersji programu.
    #[must_use]
    pub fn hello(station: &str, journal: Option<JournalTag>) -> Self {
        Self::Hello {
            station: station.to_string(),
            journal,
            features: vec![FEATURE_PROPOSALS.to_string()],
        }
    }

    /// Serializuje wiadomość do postaci bajtów JSON.
    pub fn to_json(&self) -> Result<Vec<u8>, SyncError> {
        serde_json::to_vec(self).map_err(|e| SyncError::Serialization(e.to_string()))
    }

    /// Deserializuje wiadomość z postaci bajtów JSON.
    pub fn from_json(bytes: &[u8]) -> Result<Self, SyncError> {
        serde_json::from_slice(bytes).map_err(|e| SyncError::Deserialization(e.to_string()))
    }
}
