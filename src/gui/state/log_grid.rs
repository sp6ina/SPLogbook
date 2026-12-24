// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Tabela dziennika bez myszy (`v1.6.0` #2, `2B`): aktywna komórka, zakres, edycja w wierszu i
//! zmiana zbiorcza. Aktywny wiersz jest przypisany do `id`, więc nowe QSO ani sortowanie go nie
//! zmienia.

use crate::core::log_cells::{BulkPlan, CellField};
use crate::core::qso::QsoRecord;
use crate::gui::state::history::ReadError;
use crate::gui::state::log_pipeline::ViewKey;
use std::collections::HashSet;
use std::sync::mpsc::Receiver;

/// Dokąd wraca fokus po zamknięciu okna otwartego z klawiatury.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnFocus {
    /// Pole znaku.
    Entry,
    /// Tabela dziennika.
    Table,
}

/// Edycja jednej komórki.
#[derive(Debug, Clone, PartialEq)]
pub struct CellEdit {
    pub id: i64,
    pub field: CellField,
    /// QSO z chwili otwarcia komórki.
    pub base: QsoRecord,
    pub text: String,
    /// Dlaczego wpis nie został zapisany; tekst zostaje w komórce.
    pub error: Option<String>,
    /// Co zmieni się razem z tym polem (kraj i strefy po zmianie znaku).
    pub note: Option<String>,
    /// Fokus do pola w następnej klatce.
    pub focus: bool,
}

/// Czego dotyczy podgląd zmiany zbiorczej; `revision` odświeża go po zmianie dziennika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkRequest {
    pub field: CellField,
    pub text: String,
    pub revision: u64,
}

pub type BulkAnswer = (BulkRequest, Result<BulkPlan, ReadError>);

/// Okno zmiany jednego pola w zaznaczonych QSO.
#[derive(Debug)]
pub struct BulkEdit {
    pub ids: Vec<i64>,
    pub field: CellField,
    pub text: String,
    pub preview: Option<BulkAnswer>,
    pub pending: Option<Receiver<BulkAnswer>>,
    pub focus: bool,
}

#[derive(Debug, Default)]
pub struct LogGrid {
    /// `id` aktywnego wiersza.
    pub active: Option<i64>,
    /// Ostatnio znane miejsce aktywnego wiersza w wyniku; oszczędza przeszukiwania listy.
    pub position: usize,
    /// Aktywna kolumna (identyfikator z ustawień); pusta to pierwsza widoczna.
    pub column: String,
    /// Aktywny jest nagłówek kolumny, nie wiersz.
    pub in_header: bool,
    /// Początek zakresu `Shift` i wiersze, które ten zakres zaznaczył.
    pub range: Option<(i64, Vec<i64>)>,
    pub cell: Option<CellEdit>,
    pub bulk: Option<BulkEdit>,
    /// Przewiń tabelę do aktywnego wiersza.
    pub scroll: bool,
    /// Fokus do tabeli w następnej klatce.
    pub focus_requested: bool,
    pub return_to: Option<ReturnFocus>,
    /// Widok i rewizja, dla których `position` jest aktualne.
    pub seen: Option<(ViewKey, u64)>,
    /// Zaznaczenie powstało z klawisza `Delete` na aktywnym wierszu; anulowanie je zdejmuje.
    pub implicit_selection: bool,
}

/// Miejsce `id` na liście; `hint` sprawdza najpierw ostatnio znane.
#[must_use]
pub fn position_of(ids: &[i64], id: i64, hint: usize) -> Option<usize> {
    if ids.get(hint) == Some(&id) {
        return Some(hint);
    }
    ids.iter().position(|known| *known == id)
}

impl LogGrid {
    /// Zapomina wiersz, zakres i edycję (inny dziennik albo inna baza).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Zakres od początku do `position`: zaznacza jego wiersze i zdejmuje te, które ten sam
    /// zakres objął wcześniej. Wiersze zaznaczone inaczej zostają.
    pub fn extend_range(&mut self, ids: &[i64], position: usize, selected: &mut HashSet<i64>) {
        let Some((anchor, added)) = self.range.take() else {
            return;
        };
        for id in &added {
            selected.remove(id);
        }
        let Some(start) = position_of(ids, anchor, self.position) else {
            return;
        };
        let (first, last) = (start.min(position), start.max(position));
        let covered = ids.get(first..=last).unwrap_or_default();
        let added = covered.iter().copied().filter(|id| selected.insert(*id));
        let added = added.collect();
        self.range = Some((anchor, added));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_2b_a_range_grows_and_shrinks_without_touching_other_rows() {
        let ids: Vec<i64> = (10..20).collect();
        let mut selected = HashSet::from([12, 19]);
        let mut grid = LogGrid {
            range: Some((11, Vec::new())),
            ..LogGrid::default()
        };
        let sorted = |selected: &HashSet<i64>| {
            let mut all: Vec<i64> = selected.iter().copied().collect();
            all.sort_unstable();
            all
        };
        grid.extend_range(&ids, 4, &mut selected);
        assert_eq!(sorted(&selected), [11, 12, 13, 14, 19]);
        grid.extend_range(&ids, 2, &mut selected);
        assert_eq!(sorted(&selected), [11, 12, 19]);
        grid.extend_range(&ids, 0, &mut selected);
        assert_eq!(sorted(&selected), [10, 11, 12, 19]);
    }

    #[test]
    fn v160_2b_the_known_position_is_checked_first() {
        let ids = [5, 6, 7];
        assert_eq!(position_of(&ids, 6, 1), Some(1));
        assert_eq!(position_of(&ids, 7, 0), Some(2));
        assert_eq!(position_of(&ids, 8, 9), None);
    }
}
