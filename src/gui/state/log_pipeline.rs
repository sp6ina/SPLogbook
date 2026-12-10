// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #5 (5B.2): stan potoku dziennika GUI — `LogIndex`, worker `log-load` (start
//! „okno najpierw”, przebudowy w tle), worker `log-view` (szybki filtr, drill-down, filtr
//! zaawansowany, sortowanie) i cache stron LRU. Domyślna ścieżka nigdy nie trzyma pełnego
//! `Vec<QsoRecord>`; ścieżka awaryjna `SPLOG_LOG_VIEW=legacy` (O13) wraca do bufora w RAM dla
//! tabeli dziennika (pozostali konsumenci zawsze czytają indeks).

use crate::core::database::AdvancedQsoFilter;
use crate::core::log_index::LogIndex;
use crate::core::log_index::loader::LogLoader;
use crate::core::log_index::page_cache::{PAGE_CACHE_ROWS, PageCache};
use crate::core::log_index::query::{Drill, LogQuery, QslDrill, QueryResult, SortSpec};
use crate::core::log_index::worker::ViewWorker;
use crate::gui::drill_filter::{DrillFilter, QslDrillStatus};

/// Zmienna środowiskowa ścieżki awaryjnej widoku dziennika (O13).
pub const LOG_VIEW_ENV: &str = "SPLOG_LOG_VIEW";

/// Tryb tabeli dziennika.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogViewMode {
    /// `LogIndex` + worker `log-view` + cache stron (domyślnie).
    #[default]
    Indexed,
    /// Ścieżka awaryjna: cały dziennik w `LogViewState::recent_qsos` (tylko z
    /// `SPLOG_LOG_VIEW=legacy`, bez przełącznika w UI).
    Legacy,
}

impl LogViewMode {
    /// Tryb z wartości zmiennej [`LOG_VIEW_ENV`] (`legacy` bez względu na wielkość liter).
    #[must_use]
    pub fn from_env_value(value: Option<&str>) -> Self {
        if value.is_some_and(|v| v.trim().eq_ignore_ascii_case("legacy")) {
            Self::Legacy
        } else {
            Self::Indexed
        }
    }

    /// Tryb procesu (czyta [`LOG_VIEW_ENV`]).
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var(LOG_VIEW_ENV).ok().as_deref())
    }
}

/// Stan startu „okno najpierw” (O10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartupStatus {
    /// Okno działa, dziennik wczytuje się w tle.
    #[default]
    LoadingLog,
    /// `LogIndex` i pierwsza strona gotowe; podpowiedzi SCP i dyplomy mogą jeszcze się liczyć.
    LogReady,
    /// Wszystko gotowe (także SCP i dyplomy).
    Ready,
}

/// Klucz zapytania widoku: wynik jest aktualny, gdy klucz się nie zmienił.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewKey {
    pub index_stamp: u64,
    pub quick: String,
    pub drill: Option<DrillFilter>,
    pub sort: SortSpec,
    pub advanced_stamp: u64,
}

/// Stan potoku dziennika (workery nie są `Clone`, więc żyje obok `LogViewState`).
#[derive(Debug)]
pub struct LogPipeline {
    pub mode: LogViewMode,
    pub loader: Option<LogLoader>,
    pub viewer: Option<ViewWorker>,
    /// Ostatnio zgłoszona generacja `log-load`.
    pub load_generation: u64,
    /// Etapy bieżącego ładowania, które jeszcze nie dotarły (maska `steps`).
    pub pending_steps: u8,
    /// Etapy przerwane przed zamianą pliku bazy (wznawiane, gdy zamiana się nie powiedzie).
    pub paused_steps: u8,
    /// Indeks aktywnego dziennika (`None` do pierwszego zdarzenia `Index`).
    pub index: Option<LogIndex>,
    /// Rośnie przy każdej zmianie indeksu (nowa budowa albo delta).
    pub index_stamp: u64,
    /// `id` zmienione przez operatora w trakcie ładowania indeksu (dosypywane po `Index`).
    pub touched: Vec<i64>,
    /// Znaki zapisane w trakcie przebudowy SCP (dosypywane po `Scp`).
    pub touched_calls: Vec<String>,
    /// Dyplomy trzeba przeliczyć ponownie po bieżącym ładowaniu (mutacja w jego trakcie).
    pub awards_dirty: bool,
    /// Rekordy po edycji, których `QsoLogged` czeka na przebudowę dyplomów (MED-08).
    pub deferred_events: Vec<crate::core::qso::QsoRecord>,
    /// Ostatnio zgłoszona generacja `log-view` i jej klucz.
    pub view_generation: u64,
    pub submitted: Option<ViewKey>,
    /// Wynik wyświetlany w tabeli i jego klucz.
    pub result: Option<QueryResult>,
    pub result_key: Option<ViewKey>,
    /// Filtr zaawansowany (O6: liczony przez silnik, bez drugiej kopii dziennika).
    pub advanced: Option<AdvancedQsoFilter>,
    pub advanced_stamp: u64,
    pub pages: PageCache,
    /// Zakres wierszy strony widocznych w poprzedniej klatce (leniwe doczytywanie strony
    /// „wszystkie”).
    pub visible_rows: (usize, usize),
    /// Workery zatrzymane na stałe (D-10 `close_permanently`, zamknięcie programu).
    pub halted: bool,
}

impl Default for LogPipeline {
    fn default() -> Self {
        Self {
            mode: LogViewMode::Indexed,
            loader: None,
            viewer: None,
            load_generation: 0,
            pending_steps: 0,
            paused_steps: 0,
            index: None,
            index_stamp: 0,
            touched: Vec::new(),
            touched_calls: Vec::new(),
            awards_dirty: false,
            deferred_events: Vec::new(),
            view_generation: 0,
            submitted: None,
            result: None,
            result_key: None,
            advanced: None,
            advanced_stamp: 0,
            pages: PageCache::new(PAGE_CACHE_ROWS),
            visible_rows: (0, 0),
            halted: false,
        }
    }
}

impl LogPipeline {
    /// Liczba QSO aktywnego dziennika według indeksu (0 do końca ładowania).
    #[must_use]
    pub fn journal_len(&self) -> usize {
        self.index.as_ref().map_or(0, LogIndex::len)
    }

    /// Czy wyświetlany wynik odpowiada kluczowi `key`.
    #[must_use]
    pub fn result_is_current(&self, key: &ViewKey) -> bool {
        self.result_key.as_ref() == Some(key)
    }
}

/// Drill-down GUI → silnik `core::log_index`.
#[must_use]
pub fn core_drill(drill: &DrillFilter) -> Drill {
    match drill {
        DrillFilter::Band(b) => Drill::Band(b.clone()),
        DrillFilter::Mode(m) => Drill::Mode(m.clone()),
        DrillFilter::Country(c) => Drill::Country(c.clone()),
        DrillFilter::Month(m) => Drill::Month(m.clone()),
        DrillFilter::Hour(h) => Drill::Hour(*h),
        DrillFilter::Qsl(QslDrillStatus::Lotw) => Drill::Qsl(QslDrill::Lotw),
        DrillFilter::Qsl(QslDrillStatus::Eqsl) => Drill::Qsl(QslDrill::Eqsl),
        DrillFilter::Qsl(QslDrillStatus::Paper) => Drill::Qsl(QslDrill::Paper),
        DrillFilter::Qsl(QslDrillStatus::None) => Drill::Qsl(QslDrill::None),
    }
}

/// Zapytanie silnika dla klucza widoku i filtra zaawansowanego.
#[must_use]
pub fn core_query(key: &ViewKey, advanced: Option<&AdvancedQsoFilter>) -> LogQuery {
    LogQuery {
        quick: key.quick.clone(),
        drill: key.drill.as_ref().map(core_drill),
        advanced: advanced.cloned(),
        sort: key.sort,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v150_log_view_mode_needs_the_explicit_legacy_value() {
        assert_eq!(LogViewMode::from_env_value(None), LogViewMode::Indexed);
        assert_eq!(LogViewMode::from_env_value(Some("")), LogViewMode::Indexed);
        assert_eq!(LogViewMode::from_env_value(Some("1")), LogViewMode::Indexed);
        assert_eq!(
            LogViewMode::from_env_value(Some("index")),
            LogViewMode::Indexed
        );
        assert_eq!(
            LogViewMode::from_env_value(Some("legacy")),
            LogViewMode::Legacy
        );
        assert_eq!(
            LogViewMode::from_env_value(Some(" LEGACY ")),
            LogViewMode::Legacy
        );
    }
}
