// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Bieżące skróty i okno ich zmiany (`v1.6.0` #2, `2B`).

use crate::core::shortcuts::{KeyCombo, Keymap, Keys, Proposal, Rejected};
use crate::gui::shortcut_map::definitions;
use crate::gui::shortcuts::ShortcutRegistry;
use std::sync::Arc;

pub struct ShortcutsState {
    /// Rejestr budowany po zmianie ustawień, nie w klatce.
    pub registry: Arc<ShortcutRegistry>,
    pub keymap: Keymap,
    /// Wpisy ustawień pominięte przy wczytaniu.
    pub rejected: Vec<Rejected>,
    /// Okno zmiany skrótów; `None` to zamknięte.
    pub editor: Option<ShortcutEditor>,
}

impl Default for ShortcutsState {
    fn default() -> Self {
        Self {
            registry: Arc::new(ShortcutRegistry::standard().clone()),
            keymap: Keymap::standard(definitions()),
            rejected: Vec::new(),
            editor: None,
        }
    }
}

/// Dokąd trafi następny naciśnięty klawisz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    Search,
    Slot(&'static str, usize),
}

/// Zmiana czekająca na decyzję: konflikt albo zgoda na klawisz, który nadaje.
#[derive(Debug, Clone)]
pub struct PendingKeys {
    pub action: &'static str,
    pub keys: Keys,
    pub proposal: Proposal,
    pub consent: bool,
}

/// Podgląd zestawu, importu albo powrotu do wzoru.
#[derive(Debug, Clone)]
pub struct KeysPreview {
    pub map: Keymap,
    pub rejected: Vec<Rejected>,
    pub consent: bool,
}

#[derive(Default)]
pub struct ShortcutEditor {
    pub search: String,
    pub search_key: Option<KeyCombo>,
    pub capture: Option<Capture>,
    pub pending: Option<PendingKeys>,
    pub preview: Option<KeysPreview>,
    /// Ostatni wynik: zapis albo powód odmowy.
    pub message: Option<String>,
    pub focus: bool,
}
