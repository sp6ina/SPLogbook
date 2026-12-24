// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Otwarta paleta poleceń: pozycje i wynik wyszukiwania (`v1.6.0` #2, `2B`).

use crate::core::database::Journal;
use crate::core::i18n::Language;
use crate::gui::palette_items::PaletteItem;
use std::sync::mpsc::Receiver;

/// Wiersz wyniku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteRow {
    /// Numer pozycji w [`PaletteState::items`].
    pub item: usize,
    /// Znaki nazwy, które pasują do zapytania.
    pub marked: Vec<usize>,
    /// Pozycja z ostatnio używanych.
    pub recent: bool,
}

/// Lista powstaje przy otwarciu palety, wynik po zmianie zapytania. Klatka tylko je rysuje.
#[derive(Default)]
pub struct PaletteState {
    pub items: Vec<PaletteItem>,
    /// Ile pozycji ma stała lista; za nimi jest polecenie wpisane w polu.
    pub listed: usize,
    pub rows: Vec<PaletteRow>,
    /// Zapytanie i język bieżącego wyniku; `None` to lista do zbudowania.
    pub shown_for: Option<(String, Language)>,
    /// Operator wybrał pozycję strzałką.
    pub moved: bool,
    pub scroll_to_selected: bool,
    pub journals: Vec<Journal>,
    pub journals_pending: Option<Receiver<Vec<Journal>>>,
}
