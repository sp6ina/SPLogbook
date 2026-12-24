// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zmiana profilu układu, który przełącza też radio, klucz i wtyczki (`v1.6.0` #2, `2B`).

use crate::core::profile_links::{ProfileChanges, SetKind};
use crate::core::station::WorkspaceProfile;
use std::time::Instant;

/// Profil czekający na decyzję operatora razem z tym, co zmieni.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileQuestion {
    pub profile: WorkspaceProfile,
    pub changes: ProfileChanges,
}

/// Zmiana nazwy zestawu w toku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetRename {
    pub kind: SetKind,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, Default)]
pub struct ProfilesState {
    pub question: Option<ProfileQuestion>,
    /// Nazwa nowego zestawu CAT i CW.
    pub new_cat: String,
    pub new_cw: String,
    pub rename: Option<SetRename>,
    /// Klucz CW był podłączony: podłącz go, gdy radio wróci, najpóźniej o tej chwili.
    pub reconnect_cw: Option<Instant>,
    /// Połączenie CAT zaczęła zmiana profilu, więc jego błąd trafia do powiadomienia.
    pub cat_starting: bool,
}
