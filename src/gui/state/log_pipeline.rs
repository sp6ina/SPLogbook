// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #5 (5B.2): stan potoku dziennika GUI — `LogIndex`, worker `log-load` (start
//! „okno najpierw”, przebudowy w tle), worker `log-view` (szybki filtr, drill-down, filtr
//! zaawansowany, sortowanie) i cache stron LRU. GUI nigdy nie trzyma pełnego
//! `Vec<QsoRecord>`; ścieżka awaryjna `SPLOG_LOG_VIEW=legacy` (O13) i jej bufor w RAM zostały
//! usunięte w `v1.5.0` #10 (10B.1, O1(b)) po dwóch zielonych przebiegach nocnych.

use crate::core::database::AdvancedQsoFilter;
use crate::core::log_index::LogIndex;
use crate::core::log_index::loader::LogLoader;
use crate::core::log_index::page_cache::{PAGE_CACHE_ROWS, PageCache};
use crate::core::log_index::query::{Drill, LogQuery, QslDrill, QueryResult, SortSpec};
use crate::core::log_index::worker::ViewWorker;
use crate::gui::drill_filter::{DrillFilter, QslDrillStatus};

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
    /// Stan indeksu (`index_stamp`), z którego są QSO ze stacją wpisaną w polu znaku.
    pub entry_stamp: u64,
    /// Zmieniło się QSO ze stacją z pola znaku (np. samo potwierdzenie).
    pub entry_changed: bool,
    /// Rośnie, gdy lista QSO ze stacją z pola znaku została odczytana ponownie.
    pub entry_version: u64,
    /// `id` zmienione przez operatora w trakcie ładowania indeksu (dosypywane po `Index`).
    pub touched: Vec<i64>,
    /// Znaki zapisane w trakcie przebudowy SCP (dosypywane po `Scp`).
    pub touched_calls: Vec<String>,
    /// Delty zatwierdzonych zapisów (`DeltaHub`, `v1.5.0` #6).
    pub deltas: Option<std::sync::mpsc::Receiver<std::sync::Arc<crate::core::database::QsoDelta>>>,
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
    /// Tyle całych wierszy mieści tabela: krok `PageUp` i `PageDown`.
    pub rows_per_screen: usize,
    /// Workery zatrzymane na stałe (D-10 `close_permanently`, zamknięcie programu).
    pub halted: bool,
    /// Budowa `LogIndex` zawiodła (`10B.1b`, `B-12`): komunikat i „Ponów” zamiast wiecznego
    /// spinnera; czyszczone przy kolejnym zleceniu ładowania.
    pub index_error: Option<String>,
    /// Zapytanie widoku zawiodło (`F-LOW-13`). Wynik jest wtedy pusty: wiersze poprzedniego
    /// filtra wyglądałyby na wiersze bieżącego.
    pub view_error: Option<String>,
    /// Wierszy strony nie dało się odczytać: komunikat i „Ponów” zamiast wiecznego „…”.
    pub page_error: Option<String>,
}

impl Default for LogPipeline {
    fn default() -> Self {
        Self {
            loader: None,
            viewer: None,
            load_generation: 0,
            pending_steps: 0,
            paused_steps: 0,
            index: None,
            index_stamp: 0,
            entry_stamp: 0,
            entry_changed: false,
            entry_version: 0,
            touched: Vec::new(),
            touched_calls: Vec::new(),
            deltas: None,
            view_generation: 0,
            submitted: None,
            result: None,
            result_key: None,
            advanced: None,
            advanced_stamp: 0,
            pages: PageCache::new(PAGE_CACHE_ROWS),
            visible_rows: (0, 0),
            rows_per_screen: 0,
            halted: false,
            index_error: None,
            view_error: None,
            page_error: None,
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
        DrillFilter::Worked(slot) => Drill::Worked {
            call: slot.call.clone(),
            dxcc: slot.country.0,
            band: slot.band.clone(),
            class: slot.class,
        },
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
