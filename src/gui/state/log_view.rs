// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::log_cells::{CellField, CellIssue};
use crate::core::qso::QsoRecord;
use crate::gui::drill_filter::DrillFilter;
use crate::gui::pagination::{PaginationInput, PaginationWindow, paginate};
use crate::gui::state::HistoryState;
use crate::gui::state::log_grid::LogGrid;
use std::collections::HashSet;

/// Rozmiary strony dziennika do wyboru; 0 = wszystkie wiersze.
pub const LOG_PAGE_SIZES: [usize; 4] = [25, 50, 100, 0];

/// Pola okna edycji, które w QSO są liczbami: tekst zostaje, także gdy nie da się go odczytać.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EditingText {
    pub frequency: String,
    pub cq_zone: String,
    /// Fokus do pola znaku w następnej klatce.
    pub focus: bool,
    pub added: AddedField,
}

/// „Dodaj pole ADIF”: wpisana nazwa i wartość.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddedField {
    pub name: String,
    pub value: String,
    /// Pole, którego obecną wartość pokazano w `value`.
    pub opened: String,
    pub issue: Option<crate::core::special_fields::FieldIssue>,
}

impl EditingText {
    #[must_use]
    pub fn of(qso: &QsoRecord) -> Self {
        Self {
            frequency: CellField::Freq.text(qso),
            cq_zone: CellField::CqZone.text(qso),
            focus: false,
            added: AddedField::default(),
        }
    }

    /// Po dodaniu pola ADIF: teksty pól, które to pole zmieniło, są nowe (`fresh`). Inne wpisane
    /// i jeszcze niezapisane wartości zostają.
    pub fn refresh(&mut self, before: &Self, fresh: Self) {
        if before.frequency != fresh.frequency {
            self.frequency = fresh.frequency;
        }
        if before.cq_zone != fresh.cq_zone {
            self.cq_zone = fresh.cq_zone;
        }
        self.added = fresh.added;
    }

    /// Wpisuje pola do QSO; nietknięty tekst niczego nie zmienia.
    pub fn write(&self, qso: &mut QsoRecord) -> Result<(), CellIssue> {
        for (field, text) in [
            (CellField::Freq, &self.frequency),
            (CellField::CqZone, &self.cq_zone),
        ] {
            if field.text(qso) != text.trim() {
                field.write(qso, text)?;
            }
        }
        Ok(())
    }
}

/// Stan widoku dziennika: filtr, sortowanie, strona, zaznaczenie i historia operacji. Wiersze
/// tabeli pochodzą z `LogIndex` i cache stron (`v1.5.0` #5); bufor całego dziennika w RAM
/// ścieżki awaryjnej `SPLOG_LOG_VIEW=legacy` usunięto w `v1.5.0` #10 (10B.1, O1(b)).
#[derive(Debug)]
pub struct LogViewState {
    pub search_query: String,
    pub drill_filter: Option<DrillFilter>,
    pub editing_qso: Option<QsoRecord>,
    /// QSO z chwili otwarcia edycji: zapis zmienia tylko pola, które różnią się od niego.
    pub editing_base: Option<QsoRecord>,
    pub editing_text: Option<EditingText>,
    /// Aktywna komórka tabeli, edycja w wierszu i zmiana zbiorcza.
    pub grid: LogGrid,
    pub sort_column: u8,
    pub sort_asc: bool,
    pub page: usize,
    pub page_size: usize,
    /// Selected rows by stable QSO id (STAGE-V141 #2, P-12: O(1) lookup per visible row).
    pub selected_qso_ids: HashSet<i64>,
    pub confirm_bulk_delete: bool,
    pub stats_tab: usize,
    pub history: HistoryState,
    /// Rośnie przy każdej zmianie dziennika widocznej dla widoków pochodnych (statystyki,
    /// mapa, dyplomy, okno zawodów).
    pub log_revision: u64,
}

impl Default for LogViewState {
    fn default() -> Self {
        Self {
            search_query: String::new(),
            drill_filter: None,
            editing_qso: None,
            editing_base: None,
            editing_text: None,
            grid: LogGrid::default(),
            sort_column: 0,
            sort_asc: false,
            page: 0,
            page_size: 50,
            selected_qso_ids: HashSet::new(),
            confirm_bulk_delete: false,
            stats_tab: 0,
            history: HistoryState::default(),
            log_revision: 0,
        }
    }
}

impl LogViewState {
    pub fn bump_revision(&mut self) {
        self.log_revision = self.log_revision.wrapping_add(1);
    }

    /// Otwiera edycję pełnego rekordu (z polami dodatkowymi).
    pub fn open_editor(&mut self, qso: QsoRecord) {
        self.editing_base = Some(qso.clone());
        self.editing_text = Some(EditingText {
            focus: true,
            ..EditingText::of(&qso)
        });
        self.editing_qso = Some(qso);
    }

    /// Zamyka edycję bez zapisu.
    pub fn close_editor(&mut self) {
        self.editing_qso = None;
        self.editing_base = None;
        self.editing_text = None;
    }

    /// Wpisuje do otwartego okna edycji tekst z komórki tabeli.
    pub fn draft(&mut self, field: CellField, text: &str) {
        let Some(qso) = &mut self.editing_qso else {
            return;
        };
        let texts = self
            .editing_text
            .get_or_insert_with(|| EditingText::of(qso));
        match field {
            CellField::Freq => texts.frequency = text.to_string(),
            CellField::CqZone => texts.cq_zone = text.to_string(),
            // Wpis, którego nie da się odczytać, nie zmienia pola.
            _ => drop(field.write(qso, text)),
        }
    }

    /// Normalizuje `page` względem bieżącego wyniku i zwraca okno paginacji.
    ///
    /// To jedyne miejsce, które zapisuje `self.page = window.normalized_page`.
    pub fn pagination_window(&mut self, total_items: usize) -> PaginationWindow {
        let window = paginate(PaginationInput {
            requested_page: self.page,
            page_size: self.page_size,
            total_items,
        });
        self.page = window.normalized_page;
        window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = LogViewState::default();
        assert_eq!(state.search_query, "");
        assert!(state.drill_filter.is_none());
        assert!(state.editing_qso.is_none());
        assert_eq!(state.sort_column, 0);
        assert!(!state.sort_asc);
        assert_eq!(state.page, 0);
        assert_eq!(state.page_size, 50);
        assert!(state.selected_qso_ids.is_empty());
        assert!(!state.confirm_bulk_delete);
        assert_eq!(state.stats_tab, 0);
        assert!(state.history.loaded.is_none());
        assert_eq!(state.log_revision, 0);
    }

    #[test]
    fn bump_revision_wraps_without_overflow() {
        let mut state = LogViewState {
            log_revision: u64::MAX,
            ..Default::default()
        };
        state.bump_revision();
        assert_eq!(state.log_revision, 0);
    }

    #[test]
    fn pagination_window_normalizes_stale_page() {
        let mut state = LogViewState::default();
        state.page = 9;
        state.page_size = 50;
        let window = state.pagination_window(10);
        assert_eq!(state.page, 0);
        assert_eq!(window.page_count, 1);
        assert_eq!((window.start, window.end), (0, 10));
        assert!(window.was_clamped);
    }

    #[test]
    fn pagination_window_empty_result_resets_page() {
        let mut state = LogViewState::default();
        state.page = 4;
        let window = state.pagination_window(0);
        assert_eq!(state.page, 0);
        assert_eq!((window.page_count, window.start, window.end), (0, 0, 0));
    }
}
