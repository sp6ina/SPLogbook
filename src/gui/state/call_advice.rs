// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan listy „Gdzie teraz zawołać?” w oknie asystenta.

use crate::cluster::telnet::DxSpot;
use crate::core::call_advice::{Facts, Score};
use crate::core::i18n::Key;
use crate::core::map_projection::Route;
use crate::core::propagation::BandOpeningStatus;
use crate::core::station::CallAdviceSettings;
use eframe::egui;
use std::collections::HashMap;
use std::time::Duration;

/// Dane, po których zmianie lista może się przeliczyć.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdviceKey {
    pub spots: u64,
    pub log: u64,
    pub ratings: (u64, u64),
    pub hearing: u64,
    pub minute: i64,
    pub grid: String,
    pub hidden: usize,
}

/// Jedna stacja na liście. Ma własną kopię spotu, więc klik trafia w to, co widać, także gdy
/// lista spotów już się zmieniła.
#[derive(Debug, Clone)]
pub struct Advice {
    pub spot: DxSpot,
    pub country: String,
    pub facts: Facts,
    pub score: Score,
    pub model: Option<BandOpeningStatus>,
    /// Krótka i długa droga; `None` bez lokatora stacji albo miejsca korespondenta.
    pub route: Option<Route>,
}

#[derive(Default)]
pub struct CallAdviceState {
    pub list: Vec<Advice>,
    /// Dlaczego lista jest pusta.
    pub empty: Option<Key>,
    pub key: Option<AdviceKey>,
    pub settings: Option<CallAdviceSettings>,
    /// Kiedy ostatnio liczono (zegar, który się nie cofa).
    pub computed: Option<Duration>,
    pub builds: u64,
    /// Stacje ukryte przez operatora i do kiedy.
    pub hidden: HashMap<String, i64>,
    /// Stacja zaznaczona na liście albo na mapie.
    pub selected: Option<String>,
    /// Klatka okna głównego, w której lista była ostatnio widoczna.
    pub shown: Option<u64>,
    /// Miejsce listy i jej kontrolki z poprzedniej klatki.
    pub area: Option<egui::Rect>,
    pub widgets: Vec<egui::Id>,
    /// Operator wskazuje listę myszą albo klawiaturą: kolejność się nie zmienia.
    pub held: bool,
    /// Są nowsze dane, ale lista czeka.
    pub waiting: bool,
}
