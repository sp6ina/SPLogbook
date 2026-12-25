// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan kolejki „Do zawołania” (`v1.6.0` #4, `4A`). Żyje do końca pracy programu i nie trafia do
//! żadnego pliku.

use crate::digital::call_queue::{CallQueue, Readiness};
use crate::gui::state::spot_mark::SpotRating;

/// Stacja z kolejki przygotowana do narysowania.
#[derive(Debug, Clone)]
pub struct QueueRow {
    pub number: u64,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub rating: SpotRating,
    pub readiness: Readiness,
    pub heard_at: Option<i64>,
    /// Program, który ją słyszał, pracuje jako Hound.
    pub hound: bool,
}

/// Stacja, którą program proponuje dodać.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub call: String,
    pub band: String,
    pub mode: String,
}

/// Zawołanie, które czeka na drugie potwierdzenie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    /// Numer stacji w kolejce.
    pub number: u64,
    /// Z kim trwa QSO; pusty, gdy program nadaje, a nie podał znaku.
    pub running: String,
}

#[derive(Debug, Default)]
pub struct QueueState {
    pub list: CallQueue,
    /// Znak wpisywany przez operatora.
    pub typed: String,
    /// Kolejność według potrzeby zamiast ręcznej.
    pub by_need: bool,
    pub selected: Option<u64>,
    pub confirm: Option<Confirm>,
    /// Stacja, której znak pokazuje przycisk „Zawołaj następną”.
    pub next_shown: Option<u64>,
    /// Kiedy kolejkę ostatnio narysowano. Skrót woła tylko stację, którą operator widzi.
    pub drawn_at: i64,
    /// Numery stacji w pokazywanej kolejności. Pod wskaźnikiem się nie zmienia.
    pub order: Vec<u64>,
    pub area: Option<eframe::egui::Rect>,
}
