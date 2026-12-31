// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan okna JS8Call (`v1.6.0` #4, `4A`). Wiadomości i stacje żyją do końca pracy programu.

use crate::digital::js8_action::Js8Action;
use crate::digital::js8_inbox::{Audience, Inbox};
use crate::digital::js8_link::Js8Remote;
use crate::digital::js8_protocol::Js8Config;
use crate::gui::state::callers::Place;
use crate::gui::state::spot_mark::SpotRating;
use std::collections::HashMap;

/// Co program wie o słyszanej stacji.
#[derive(Debug, Clone)]
pub struct Js8Facts {
    pub band: String,
    pub rating: SpotRating,
    pub country: Option<String>,
    pub place: Option<Place>,
}

/// Od czego zależą dane stacji: wersja listy i ocen, znak i lokator operatora.
pub type FactsBasis = (u64, u64, String, String);

#[derive(Debug, Default)]
pub struct Js8State {
    pub remote: Option<Js8Remote>,
    pub inbox: Inbox,
    /// Ustawienia JS8Call; `None`, gdy wersja ich nie podaje.
    pub config: Option<Js8Config>,
    /// Czy JS8Call nadaje; `None`: nie wiadomo.
    pub transmits: Option<bool>,
    pub info: String,
    pub status: String,
    pub next_number: u64,
    /// Ostatnie działanie operatora i jego wynik.
    pub action: Option<Js8Action>,
    /// Zatrzymanie, o którego niepowodzeniu operator już wie.
    pub halt_reported: Option<u64>,
    /// Adresat i treść wpisane przez operatora.
    pub to: String,
    pub body: String,
    /// Nowy szablon.
    pub template: String,
    /// Grupy wpisywane w ustawieniach.
    pub groups_draft: Option<String>,
    /// Pokazywane wiadomości; `None`: wszystkie.
    pub audience: Option<Audience>,
    pub facts: HashMap<String, Js8Facts>,
    pub basis: Option<FactsBasis>,
}

impl Js8State {
    /// Koniec połączenia: zostają wiadomości, stacje i wpisany tekst.
    pub fn disconnect(&mut self) {
        self.remote = None;
        self.forget_program();
    }

    /// Czego po rozłączeniu już nie wiadomo.
    pub fn forget_program(&mut self) {
        self.config = None;
        self.transmits = None;
        self.info.clear();
        self.status.clear();
    }
}
