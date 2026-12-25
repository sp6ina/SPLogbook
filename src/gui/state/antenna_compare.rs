// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan okna „Porównanie anten”. Zgłoszenia i przełączenia żyją tylko w pamięci.

use crate::core::antenna_compare::{Comparison, History, Timeline};
use crate::gui::state::world_map::Kept;

/// Zgłoszenia, przełączenia, lokator, baza prefiksów, oba stany i odstęp pary.
pub type ComparisonKey = (u64, u64, String, u64, [Option<String>; 2], i64);

#[derive(Default)]
pub struct AntennaCompareState {
    pub window: bool,
    /// Program zbiera zgłoszenia; po uruchomieniu zawsze wyłączone.
    pub enabled: bool,
    pub history: History,
    pub timeline: Timeline,
    /// Nazwy porównywanych stanów: A i B.
    pub pair: [Option<String>; 2],
    /// Pola nowego stanu.
    pub new_antenna: String,
    pub new_note: String,
    pub result: Kept<ComparisonKey, Comparison>,
}
