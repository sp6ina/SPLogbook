// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::qso::QsoRecord;
use crate::gui::drill_filter::DrillFilter;
use crate::gui::pagination::{PaginationInput, PaginationWindow, paginate};
use crate::gui::state::HistoryState;
use std::collections::HashSet;

/// Rozmiary strony dziennika do wyboru; 0 = wszystkie wiersze.
pub const LOG_PAGE_SIZES: [usize; 4] = [25, 50, 100, 0];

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
        self.editing_qso = Some(qso);
    }

    /// Zamyka edycję bez zapisu.
    pub fn close_editor(&mut self) {
        self.editing_qso = None;
        self.editing_base = None;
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
