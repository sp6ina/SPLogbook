// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan widoku „kto mnie słyszy”. Wiersze są liczone po zmianie danych, a nie w każdej klatce.

use crate::cloud::psk_reporter::{Activity, PskQuery};
use crate::core::feed::FeedError;
use crate::core::hearing::{BandSummary, HeardRow, HeardSet, HeardView};

/// Zgłoszenia, lokator stacji i baza prefiksów, z których powstały wiersze.
pub type RowsKey = (u64, String, u64);

#[derive(Default)]
pub struct HearingState {
    pub set: HeardSet,
    /// Zadanie pytające PSK Reporter; tylko przy włączonym odbiorze.
    pub query: Option<PskQuery>,
    pub activity: Option<Activity>,
    /// Kiedy klaster przysłał ostatni spot skimmera, także cudzy.
    pub last_skimmer: Option<i64>,
    /// Kliknięcia „Sprawdź teraz”.
    pub checks: u64,
    pub error: Option<FeedError>,
    /// Znak stacji, którego dotyczą zgłoszenia.
    pub station: String,
    /// Minuta ostatniego usunięcia starych zgłoszeń.
    pub pruned: i64,
    pub view: HeardView,
    pub rows_key: Option<RowsKey>,
    pub rows: Vec<HeardRow>,
    pub bands: Vec<BandSummary>,
    pub modes: Vec<String>,
    /// Widok, dla którego wybrano [`Self::picked`]; `None` = wybierz od nowa.
    pub picked_for: Option<HeardView>,
    pub picked: Vec<usize>,
    pub sending: super::psk_sending::PskSendingState,
}
