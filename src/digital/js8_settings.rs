// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ustawienia okna JS8Call w konfiguracji programu.

use serde::{Deserialize, Serialize};

/// Najwięcej własnych szablonów wiadomości.
pub const MAX_TEMPLATES: usize = 12;

/// Wszystko, co mogłoby nadać albo wysłać dane dalej, jest domyślnie wyłączone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Js8Settings {
    /// Zgoda na nadawanie z tego programu: wiadomość i heartbeat.
    pub send: bool,
    /// Dźwięk i komunikat, gdy przychodzi wiadomość do operatora.
    pub alert: bool,
    /// Słyszane stacje na liście spotów.
    pub spots: bool,
    /// Grupy operatora, oprócz tych z ustawień JS8Call.
    pub groups: Vec<String>,
    pub templates: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_4a_an_old_configuration_never_allows_transmitting() {
        let old: Js8Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old, Js8Settings::default());
        assert!(!old.send && !old.alert && !old.spots);
        let full = Js8Settings {
            send: true,
            templates: vec!["TNX 73".to_string()],
            ..Js8Settings::default()
        };
        let text = serde_json::to_string(&full).unwrap();
        assert_eq!(serde_json::from_str::<Js8Settings>(&text).unwrap(), full);
    }
}
