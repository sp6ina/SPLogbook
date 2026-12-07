// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::qso::QsoRecord;
use crate::gui::drill_filter::DrillFilter;
use crate::gui::pagination::{PaginationInput, PaginationWindow, paginate};
use std::collections::{HashMap, HashSet, VecDeque};

/// Atomowa akcja w historii operacji Undo/Redo (DATA-004)
/// Rozmiary strony dziennika do wyboru; 0 = wszystkie wiersze.
pub const LOG_PAGE_SIZES: [usize; 4] = [25, 50, 100, 0];

#[derive(Debug, Clone, PartialEq)]
pub enum UndoAction {
    DeleteSingle {
        journal_id: String,
        qso: Box<QsoRecord>,
    },
    DeleteBatch {
        journal_id: String,
        qsos: Vec<QsoRecord>,
    },
}

/// Klucz bufora widoku tabeli łączności (PERF-002).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogViewCacheKey {
    pub profile_id: String,
    pub log_identity: String,
    pub log_revision: u64,
    pub search_query: String,
    pub drill_filter: Option<DrillFilter>,
    pub sort_column: u8,
    pub sort_asc: bool,
}

/// Pamięć podręczna posortowanych i przefiltrowanych indeksów oraz unikalnych znaków (PERF-002).
#[derive(Debug, Clone, Default)]
pub struct LogViewCache {
    pub key: Option<LogViewCacheKey>,
    pub sorted_indices: Vec<usize>,
    pub worked_callsigns_revision: u64,
    pub worked_callsigns: HashSet<String>,
    /// Znak → pozycje jego QSO w `journal_qsos()` (od najnowszego), zbudowane dla rewizji
    /// `previous_by_call_revision` (F-01).
    pub previous_by_call: HashMap<String, Vec<usize>>,
    pub previous_by_call_revision: Option<u64>,
}

/// Bezpieczne okno bieżącej strony: znormalizowany zakres i skopiowane indeksy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSelection {
    pub window: PaginationWindow,
    pub indices: Vec<usize>,
    /// `true`, gdy uszkodzony cache został jednorazowo odbudowany.
    pub repaired: bool,
}

#[derive(Debug, Clone)]
pub struct LogViewState {
    pub recent_qsos: Vec<QsoRecord>,
    pub qso_numbers: HashMap<i64, usize>,
    pub search_query: String,
    pub drill_filter: Option<DrillFilter>,
    pub editing_qso: Option<QsoRecord>,
    pub sort_column: u8,
    pub sort_asc: bool,
    pub page: usize,
    pub page_size: usize,
    /// Selected rows by stable QSO id (STAGE-V141 #2, P-12: O(1) lookup per visible row).
    pub selected_qso_ids: HashSet<i64>,
    pub confirm_bulk_delete: bool,
    pub stats_tab: usize,
    pub undo_stack: VecDeque<UndoAction>,
    pub redo_stack: VecDeque<UndoAction>,
    pub lotw_users_cache: HashMap<String, bool>,
    pub log_revision: u64,
    pub cache: LogViewCache,
    /// `true` while `recent_qsos` holds an advanced-filter result instead of the whole journal.
    pub buffer_is_filtered: bool,
    /// The whole journal while `recent_qsos` holds an advanced-filter result (H-17), so award
    /// statistics and the world map never see the filtered subset. Read it through
    /// [`LogViewState::journal_qsos`].
    pub journal_rows: Option<Vec<QsoRecord>>,
}

impl Default for LogViewState {
    fn default() -> Self {
        Self {
            recent_qsos: Vec::new(),
            qso_numbers: HashMap::new(),
            search_query: String::new(),
            drill_filter: None,
            editing_qso: None,
            sort_column: 0,
            sort_asc: false,
            page: 0,
            page_size: 50,
            selected_qso_ids: HashSet::new(),
            confirm_bulk_delete: false,
            stats_tab: 0,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            lotw_users_cache: HashMap::new(),
            log_revision: 0,
            cache: LogViewCache::default(),
            buffer_is_filtered: false,
            journal_rows: None,
        }
    }
}

impl LogViewState {
    pub fn invalidate_cache(&mut self) {
        self.cache.key = None;
        self.cache.sorted_indices.clear();
        self.cache.worked_callsigns.clear();
        self.cache.worked_callsigns_revision = 0;
        self.log_revision = self.log_revision.wrapping_add(1);
    }

    pub fn bump_revision(&mut self) {
        self.log_revision = self.log_revision.wrapping_add(1);
    }

    /// Replaces the buffer with journal rows in `ORDER_CHRONO_DESC` order and numbers them.
    pub fn set_journal_rows(&mut self, rows: Vec<QsoRecord>) {
        self.recent_qsos = rows;
        self.buffer_is_filtered = false;
        self.journal_rows = None;
        self.renumber();
        self.bump_revision();
    }

    /// Replaces the buffer with an advanced-filter result; journal numbers are kept.
    pub fn set_filtered_rows(&mut self, rows: Vec<QsoRecord>) {
        if self.buffer_is_filtered {
            self.recent_qsos = rows;
        } else {
            self.journal_rows = Some(std::mem::replace(&mut self.recent_qsos, rows));
        }
        self.buffer_is_filtered = true;
        self.bump_revision();
    }

    /// The whole active journal, also while an advanced filter narrows the view (H-17).
    pub fn journal_qsos(&self) -> &[QsoRecord] {
        self.journal_rows.as_deref().unwrap_or(&self.recent_qsos)
    }

    /// Poprzednie QSO ze znakiem `callsign` (porównanie dokładne, jak w zapytaniu SQL) w
    /// aktywnym dzienniku, od najnowszego (F-01). Indeks znak → pozycje w
    /// [`Self::journal_qsos`] powstaje raz na rewizję dziennika, więc wpisywanie znaku nie
    /// blokuje bazy przy każdym klawiszu.
    pub fn previous_qsos(&mut self, callsign: &str) -> Vec<QsoRecord> {
        if self.cache.previous_by_call_revision != Some(self.log_revision) {
            let mut index: HashMap<String, Vec<usize>> = HashMap::new();
            for (position, qso) in self.journal_qsos().iter().enumerate() {
                index
                    .entry(qso.callsign.clone())
                    .or_default()
                    .push(position);
            }
            self.cache.previous_by_call = index;
            self.cache.previous_by_call_revision = Some(self.log_revision);
        }
        let rows = self.journal_qsos();
        self.cache
            .previous_by_call
            .get(callsign)
            .map(|positions| {
                positions
                    .iter()
                    .filter_map(|&position| rows.get(position).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Chronological numbers derived from the buffer order: the oldest QSO is number 1.
    fn renumber(&mut self) {
        let total = self.recent_qsos.len();
        self.qso_numbers.clear();
        self.qso_numbers.reserve(total);
        for (index, qso) in self.recent_qsos.iter().enumerate() {
            if let Some(id) = qso.id {
                self.qso_numbers.insert(id, total - index);
            }
        }
    }

    /// Inserts or replaces one stored QSO at its chronological position without reloading the
    /// journal. Rows without an id are ignored.
    pub fn upsert_record(&mut self, qso: QsoRecord) {
        let Some(id) = qso.id else {
            return;
        };
        if let Some(existing) = self.recent_qsos.iter().position(|q| q.id == Some(id)) {
            self.recent_qsos.remove(existing);
        }
        let key = crate::core::database::schema::chrono_key(&qso);
        let position = self
            .recent_qsos
            .partition_point(|q| crate::core::database::schema::chrono_key(q) > key);
        self.recent_qsos.insert(position, qso);
        if position == 0 && !self.qso_numbers.contains_key(&id) {
            self.qso_numbers.insert(id, self.recent_qsos.len());
        } else {
            self.renumber();
        }
        self.bump_revision();
    }

    /// Removes the given QSOs from the buffer and the selection.
    pub fn remove_records(&mut self, ids: &[i64]) {
        let ids: HashSet<i64> = ids.iter().copied().collect();
        self.recent_qsos
            .retain(|q| q.id.is_none_or(|id| !ids.contains(&id)));
        if let Some(rows) = self.journal_rows.as_mut() {
            rows.retain(|q| q.id.is_none_or(|id| !ids.contains(&id)));
        }
        self.selected_qso_ids.retain(|id| !ids.contains(id));
        self.renumber();
        self.bump_revision();
    }

    pub fn is_cache_valid(&self, log_identity: &str, profile_id: &str) -> bool {
        if let Some(ref k) = self.cache.key {
            k.log_identity == log_identity
                && k.profile_id == profile_id
                && k.log_revision == self.log_revision
                && k.search_query == self.search_query
                && k.drill_filter == self.drill_filter
                && k.sort_column == self.sort_column
                && k.sort_asc == self.sort_asc
        } else {
            false
        }
    }

    /// Builds (or reuses) the filtered and sorted row indices of the log table (PERF-002).
    ///
    /// STAGE-V141 #2 (P-09): a valid cache costs no allocation per frame — the key is compared
    /// field by field and only built when the result changes. When the only change is a
    /// longer search query that contains the previous one (typing into the filter), the
    /// previous result is narrowed in place: every row matching the longer query also
    /// matches its substring, and filtering keeps the sort order, so no full scan or sort runs.
    pub fn ensure_sorted_indices_cached(&mut self, log_identity: &str, profile_id: &str) {
        if self.is_cache_valid(log_identity, profile_id) {
            return;
        }

        let query = self.search_query.trim().to_uppercase();
        let can_narrow = self.cache.key.as_ref().is_some_and(|k| {
            k.log_identity == log_identity
                && k.profile_id == profile_id
                && k.log_revision == self.log_revision
                && k.drill_filter == self.drill_filter
                && k.sort_column == self.sort_column
                && k.sort_asc == self.sort_asc
                && query.contains(k.search_query.trim().to_uppercase().as_str())
        });

        if can_narrow {
            let rows = &self.recent_qsos;
            self.cache.sorted_indices.retain(|&i| {
                rows.get(i)
                    .is_some_and(|qso| row_matches_query(qso, &query))
            });
        } else {
            let drill = self.drill_filter.as_ref();
            let mut sorted: Vec<usize> = self
                .recent_qsos
                .iter()
                .enumerate()
                .filter(|(_, qso)| {
                    drill.is_none_or(|d| d.matches(qso)) && row_matches_query(qso, &query)
                })
                .map(|(i, _)| i)
                .collect();

            let sc = self.sort_column;
            let sa = self.sort_asc;
            sorted.sort_by(|&a, &b| {
                let (Some(qa), Some(qb)) = (self.recent_qsos.get(a), self.recent_qsos.get(b))
                else {
                    // Nieosiągalne: `a` i `b` pochodzą z `0..recent_qsos.len()`.
                    // Deterministyczny porządek zamiast paniki.
                    return a.cmp(&b);
                };
                let ord = match sc {
                    1 => qa.callsign.cmp(&qb.callsign),
                    2 => qa.band.cmp(&qb.band),
                    3 => qa.mode.cmp(&qb.mode),
                    4 => qa
                        .country
                        .as_deref()
                        .unwrap_or("")
                        .cmp(qb.country.as_deref().unwrap_or("")),
                    _ => {
                        let da =
                            crate::gui::logbook_table::normalize_digits_stack::<8>(&qa.qso_date);
                        let db =
                            crate::gui::logbook_table::normalize_digits_stack::<8>(&qb.qso_date);
                        da.cmp(&db)
                            .then_with(|| {
                                let ta = crate::gui::logbook_table::normalize_digits_stack::<6>(
                                    &qa.time_on,
                                );
                                let tb = crate::gui::logbook_table::normalize_digits_stack::<6>(
                                    &qb.time_on,
                                );
                                ta.cmp(&tb)
                            })
                            .then_with(|| qa.id.cmp(&qb.id))
                    }
                };
                if sa { ord } else { ord.reverse() }
            });
            self.cache.sorted_indices = sorted;
        }

        self.cache.key = Some(LogViewCacheKey {
            profile_id: profile_id.to_string(),
            log_identity: log_identity.to_string(),
            log_revision: self.log_revision,
            search_query: self.search_query.clone(),
            drill_filter: self.drill_filter.clone(),
            sort_column: self.sort_column,
            sort_asc: self.sort_asc,
        });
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

    /// Buduje bezpieczną listę indeksów bieżącej strony.
    ///
    /// Cache jest budowany z `recent_qsos`, więc indeksy powinny zawsze być w
    /// granicach. Gdyby jednak stan był niespójny (np. po przyszłej zmianie
    /// ścieżki danych), cache jest jednorazowo odbudowywany, a dopiero trwałe
    /// naruszenie inwariantu daje kontrolowany pusty widok i wpis w logu.
    pub fn select_page_indices(&mut self, log_identity: &str, profile_id: &str) -> PageSelection {
        self.ensure_sorted_indices_cached(log_identity, profile_id);
        let mut window = self.pagination_window(self.cache.sorted_indices.len());
        let mut repaired = false;
        let indices = loop {
            let candidate = window.slice_of(&self.cache.sorted_indices);
            let is_valid = candidate
                .is_some_and(|slice| slice.iter().all(|&index| index < self.recent_qsos.len()));
            if is_valid {
                break candidate.map(<[usize]>::to_vec).unwrap_or_default();
            }
            if repaired {
                log::error!(
                    "logbook pagination invariant violated after cache repair (window {}..{} over {} cached indices)",
                    window.start,
                    window.end,
                    self.cache.sorted_indices.len()
                );
                break Vec::new();
            }
            repaired = true;
            self.invalidate_cache();
            self.ensure_sorted_indices_cached(log_identity, profile_id);
            window = self.pagination_window(self.cache.sorted_indices.len());
        };
        PageSelection {
            window,
            indices,
            repaired,
        }
    }

    pub fn get_or_compute_sorted_indices<'a>(
        &'a mut self,
        log_identity: &str,
        profile_id: &str,
    ) -> &'a [usize] {
        self.ensure_sorted_indices_cached(log_identity, profile_id);
        &self.cache.sorted_indices
    }

    pub fn get_or_compute_worked_callsigns(&mut self) -> &HashSet<String> {
        if self.cache.worked_callsigns_revision != self.log_revision
            || (self.cache.worked_callsigns.is_empty() && !self.recent_qsos.is_empty())
        {
            let mut set = HashSet::with_capacity(self.recent_qsos.len());
            for q in &self.recent_qsos {
                set.insert(q.callsign.to_ascii_uppercase());
            }
            self.cache.worked_callsigns = set;
            self.cache.worked_callsigns_revision = self.log_revision;
        }
        &self.cache.worked_callsigns
    }
}

/// Free-text filter of the log table: callsign, band, mode, country, name, QTH, locator or
/// comment contains `query_upper` (already trimmed and upper-cased). An empty query matches.
fn row_matches_query(qso: &QsoRecord, query_upper: &str) -> bool {
    use crate::gui::logbook_table::contains_case_insensitive as has;
    query_upper.is_empty()
        || has(&qso.callsign, query_upper)
        || has(&qso.band, query_upper)
        || has(&qso.mode, query_upper)
        || has(qso.country.as_deref().unwrap_or(""), query_upper)
        || has(qso.name.as_deref().unwrap_or(""), query_upper)
        || has(qso.qth.as_deref().unwrap_or(""), query_upper)
        || has(qso.gridsquare.as_deref().unwrap_or(""), query_upper)
        || has(qso.comment.as_deref().unwrap_or(""), query_upper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_initial_values() {
        let state = LogViewState::default();
        assert_eq!(state.recent_qsos, [] as [QsoRecord; 0]);
        assert_eq!(state.qso_numbers.len(), 0);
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
        assert_eq!(state.undo_stack.len(), 0);
        assert_eq!(state.redo_stack.len(), 0);
        assert_eq!(state.lotw_users_cache.len(), 0);
        assert_eq!(state.log_revision, 0);
        assert_eq!(state.cache.sorted_indices, [] as [usize; 0]);
        assert_eq!(state.cache.worked_callsigns.len(), 0);
    }

    fn synthetic_rows(count: usize) -> Vec<QsoRecord> {
        (0..count)
            .map(|index| {
                let mut qso = QsoRecord::new(format!("TST{index:04}"), "20m", "CW");
                qso.id = Some(index as i64 + 1);
                qso
            })
            .collect()
    }

    /// STAGE-V141 #2 (P-09): narrowing the cached result while typing gives exactly the indices
    /// of a full rebuild, for longer queries, Backspace, drill-down and sort changes.
    #[test]
    fn v141_filter_narrowing_equals_a_full_rebuild() {
        let calls = [
            "SP5ABC", "SP5XYZ", "SP6INA", "DL1ABC", "SQ5SP", "OK1SPA", "sp5low", "ŻSP5Ł",
        ];
        let mut state = LogViewState::default();
        let rows: Vec<QsoRecord> = (0..400)
            .map(|index| {
                let call = calls[index % calls.len()];
                let band = if index % 3 == 0 { "40m" } else { "20m" };
                let mut qso = QsoRecord::new(format!("{call}{}", index % 7), band, "CW");
                qso.id = Some(index as i64 + 1);
                qso.qso_date = format!("2026{:02}{:02}", 1 + index % 12, 1 + index % 28);
                qso.time_on = format!("{:02}{:02}00", index % 24, index % 60);
                qso.comment = (index % 5 == 0).then(|| "via SP5 bureau".to_string());
                qso
            })
            .collect();
        state.set_journal_rows(rows);

        let full = |state: &LogViewState| {
            let mut fresh = state.clone();
            fresh.cache = LogViewCache::default();
            fresh.ensure_sorted_indices_cached("journal", "profile");
            fresh.cache.sorted_indices
        };

        let steps: [(&str, Option<DrillFilter>, u8, bool); 12] = [
            ("", None, 0, false),
            ("s", None, 0, false),
            ("sp", None, 0, false),
            ("sp5", None, 0, false),
            ("SP5A", None, 0, false),
            (" sp5a ", None, 0, false),
            ("sp5", None, 0, false),
            ("sp5", Some(DrillFilter::Band("20m".to_string())), 0, false),
            ("sp5 ", Some(DrillFilter::Band("20m".to_string())), 1, true),
            ("p5", Some(DrillFilter::Band("20m".to_string())), 1, true),
            ("xsp5", None, 1, true),
            ("ł", None, 0, false),
        ];
        for (query, drill, sort_column, sort_asc) in steps {
            state.search_query = query.to_string();
            state.drill_filter = drill;
            state.sort_column = sort_column;
            state.sort_asc = sort_asc;
            state.ensure_sorted_indices_cached("journal", "profile");
            assert!(state.is_cache_valid("journal", "profile"));
            assert_eq!(state.cache.sorted_indices, full(&state), "query {query:?}");
        }
        assert_ne!(state.cache.sorted_indices, [] as [usize; 0]);

        // A new revision never narrows a stale result.
        state.search_query = "sp".to_string();
        state.ensure_sorted_indices_cached("journal", "profile");
        state.bump_revision();
        state.search_query = "sp6".to_string();
        state.ensure_sorted_indices_cached("journal", "profile");
        assert_eq!(state.cache.sorted_indices, full(&state));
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

    #[test]
    fn select_page_indices_returns_bounded_indices() {
        let mut state = LogViewState {
            recent_qsos: synthetic_rows(120),
            page: 2,
            page_size: 50,
            ..Default::default()
        };
        let selection = state.select_page_indices("journal", "profile");
        assert!(!selection.repaired);
        assert_eq!(selection.window.normalized_page, 2);
        assert_eq!(selection.window.page_count, 3);
        assert_eq!(selection.indices.len(), 20);
        assert!(selection.indices.iter().all(|&index| index < 120));
    }

    #[test]
    fn select_page_indices_repairs_an_out_of_range_cache() {
        let mut state = LogViewState {
            recent_qsos: synthetic_rows(120),
            page: 1,
            page_size: 50,
            ..Default::default()
        };
        let _ = state.select_page_indices("journal", "profile");
        // Symulacja naruszenia inwariantu: cache wskazuje poza bufor.
        state.cache.sorted_indices = vec![999, 1000];
        let selection = state.select_page_indices("journal", "profile");
        assert!(selection.repaired);
        assert_eq!(selection.indices.len(), 50);
        assert!(selection.indices.iter().all(|&index| index < 120));
        assert!(selection.window.start <= selection.window.end);
    }

    fn dated(id: i64, date: &str, time: &str) -> QsoRecord {
        let mut qso = QsoRecord::new(format!("SP{id}AA"), "20m", "CW");
        qso.id = Some(id);
        qso.qso_date = date.to_string();
        qso.time_on = time.to_string();
        qso
    }

    fn ids(state: &LogViewState) -> Vec<i64> {
        state.recent_qsos.iter().filter_map(|q| q.id).collect()
    }

    fn assert_numbers_follow_order(state: &LogViewState) {
        let total = state.recent_qsos.len();
        assert_eq!(state.qso_numbers.len(), total);
        for (index, qso) in state.recent_qsos.iter().enumerate() {
            let number = qso.id.and_then(|id| state.qso_numbers.get(&id).copied());
            assert_eq!(number, Some(total - index));
        }
    }

    #[test]
    fn upsert_record_keeps_chronological_order_and_numbers() {
        let mut state = LogViewState::default();
        state.set_journal_rows(vec![
            dated(3, "20261003", "1200"),
            dated(2, "20261002", "1200"),
            dated(1, "20261001", "1200"),
        ]);
        let revision = state.log_revision;

        state.upsert_record(dated(4, "20261004", "0000"));
        assert_eq!(ids(&state), [4, 3, 2, 1]);
        state.upsert_record(dated(5, "2026-10-02", "12:30"));
        assert_eq!(ids(&state), [4, 3, 5, 2, 1]);
        assert_numbers_follow_order(&state);
        assert!(state.log_revision > revision);

        // An edited row moves to its new position instead of being duplicated.
        state.upsert_record(dated(2, "20261005", "0100"));
        assert_eq!(ids(&state), [2, 4, 3, 5, 1]);
        assert_numbers_follow_order(&state);

        state.upsert_record(QsoRecord::new("NOID", "20m", "CW"));
        assert_eq!(state.recent_qsos.len(), 5, "rows without an id are ignored");
    }

    #[test]
    fn remove_records_renumbers_and_clears_the_selection() {
        let mut state = LogViewState::default();
        state.set_journal_rows(vec![
            dated(3, "20261003", "1200"),
            dated(2, "20261002", "1200"),
            dated(1, "20261001", "1200"),
        ]);
        state.selected_qso_ids = HashSet::from([2, 3]);
        state.remove_records(&[2]);
        assert_eq!(ids(&state), [3, 1]);
        assert_eq!(state.selected_qso_ids, HashSet::from([3]));
        assert_numbers_follow_order(&state);
    }

    #[test]
    fn filtered_rows_are_flagged_and_keep_journal_numbers() {
        let mut state = LogViewState::default();
        state.set_journal_rows(vec![
            dated(2, "20261002", "1200"),
            dated(1, "20261001", "1200"),
        ]);
        state.set_filtered_rows(vec![dated(1, "20261001", "1200")]);
        assert!(state.buffer_is_filtered);
        assert_eq!(state.qso_numbers.get(&2), Some(&2));
        state.set_journal_rows(vec![dated(1, "20261001", "1200")]);
        assert!(!state.buffer_is_filtered);
    }

    #[test]
    fn h17_a_filtered_view_keeps_the_whole_journal_for_statistics() {
        let mut state = LogViewState::default();
        state.set_journal_rows(synthetic_rows(5));
        assert_eq!(state.journal_qsos().len(), 5);
        state.set_filtered_rows(synthetic_rows(5).into_iter().take(2).collect());
        assert_eq!(state.recent_qsos.len(), 2);
        assert_eq!(state.journal_qsos().len(), 5);
        // A second filter keeps the journal, not the previous filter result.
        state.set_filtered_rows(synthetic_rows(5).into_iter().skip(4).collect());
        assert_eq!(state.recent_qsos.len(), 1);
        assert_eq!(state.journal_qsos().len(), 5);
        state.remove_records(&[1]);
        assert_eq!(state.journal_qsos().len(), 4);
        state.set_journal_rows(synthetic_rows(3));
        assert!(state.journal_rows.is_none());
        assert_eq!(state.journal_qsos().len(), 3);
        assert!(std::ptr::eq(
            state.journal_qsos().as_ptr(),
            state.recent_qsos.as_ptr()
        ));
    }

    #[test]
    fn select_page_indices_empty_dataset_is_safe() {
        let mut state = LogViewState {
            page: 7,
            ..Default::default()
        };
        let selection = state.select_page_indices("journal", "profile");
        assert_eq!(selection.indices, [] as [usize; 0]);
        assert_eq!((selection.window.start, selection.window.end), (0, 0));
        assert_eq!(state.page, 0);
    }
}
