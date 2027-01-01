// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #5 (5B.2): potok dziennika GUI na `LogIndex`.
//!
//! * Start „okno najpierw” (O10): `build` zgłasza ładowanie do workera `log-load` i od razu
//!   zwraca; pierwsza klatka pokazuje „Wczytywanie dziennika…”.
//! * Mutacje operatora (O9) nakładają delty po `id` na indeks po zatwierdzeniu w bazie; w
//!   trakcie ładowania dotknięte `id` są dosypywane po zdarzeniu `Index`.
//! * Operacje masowe (import, zmiana dziennika, przywrócenie bazy, D-10) uruchamiają
//!   przebudowę w tle z nową generacją.
//! * Przed zamianą pliku bazy (`SwapGuard`) oba workery są anulowane i czekamy na ich wyjście
//!   z zapytań; przy zamknięciu programu są dołączane przed REST API, `SyncService` i
//!   `DbHandle::shutdown`.

use super::SpLogApp;
use crate::core::database::{DbError, IndexRow};
use crate::core::i18n::{Msg, key};
use crate::core::log_index::loader::{LoadEvent, LoadRequest, LogLoader, steps};
use crate::core::log_index::query::{QueryResult, SortSpec, run_query};
use crate::core::log_index::worker::{ViewRequest, ViewWorker};
use crate::core::log_index::{LogIndex, NO_CHRONO};
use crate::core::qso::QsoRecord;
use crate::gui::state::log_pipeline::{StartupStatus, ViewKey, core_query};
use std::collections::HashMap;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

/// Czas na wyjście workerów z zapytań przed zamianą pliku bazy (krótszy niż
/// `DB_SWAP_DRAIN_TIMEOUT`, który obejmuje też pozostałe zadania puli).
pub const LOG_WORKER_SWAP_TIMEOUT: Duration = Duration::from_secs(4);

/// Czas na dołączenie wątku liczników „needed” przy zamknięciu programu; odczyt trwa milisekundy.
const NEEDED_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

/// Najwięcej rekordów jednej delty wstawianych do cache stron (`10B.1b`, pkt 15): zapis i
/// edycja pojedynczych QSO trafiają tam od razu, większa partia tylko unieważnia wiersze
/// (nie wypiera cache tysiącami niewidocznych rekordów).
const PAGE_INSERT_MAX: usize = crate::core::database::log_index_sql::ID_CHUNK;

/// Strona wczytywana w całości przed rysowaniem tabeli; dłuższa (rozmiar „wszystkie”) jest
/// doczytywana leniwie dla wierszy widocznych na ekranie.
pub const PREFETCH_PAGE_ROWS: usize = 512;

/// Wynik drenażu delt (`10B.1b`, `B-09`): `id` nałożone na widok i to, czy któraś delta
/// (`JournalReset`) zleciła pełne przeładowanie dziennika w tle.
#[derive(Debug, Default)]
pub(crate) struct DrainedDeltas {
    pub(crate) applied: Vec<i64>,
    pub(crate) reset: bool,
}

impl SpLogApp {
    /// Uruchamia workery `log-load` i `log-view` (idempotentne; nie po zatrzymaniu na stałe).
    pub(crate) fn start_log_workers(&mut self) {
        if self.log.halted {
            return;
        }
        let wake = self.repaint_waker();
        if self.log.deltas.is_none() {
            // `v1.5.0` #6: zatwierdzone zapisy (GUI, REST API, sync LAN, import) docierają do
            // `LogIndex` i stron przez kanał `DeltaHub`.
            let wake = wake.clone();
            self.log.deltas = Some(self.services.db.delta_hub().subscribe(Box::new(wake)));
        }
        if self.log.loader.is_none() {
            let sink = std::sync::Arc::clone(self.services.ingestor.awards_sink());
            match LogLoader::spawn(self.services.db.clone(), sink, Box::new(wake.clone())) {
                Ok(loader) => self.log.loader = Some(loader),
                Err(e) => log::error!("the log-load worker could not start: {e}"),
            }
        }
        if self.log.viewer.is_none() {
            match ViewWorker::spawn(Box::new(self.services.db.clone()), Box::new(wake)) {
                Ok(viewer) => self.log.viewer = Some(viewer),
                Err(e) => log::error!("the log-view worker could not start: {e}"),
            }
        }
    }

    /// Zgłasza ładowanie etapów `requested` (maska `steps`) aktywnego dziennika w tle. Etapy
    /// bieżącego ładowania, które jeszcze nie dotarły, są dołączane (nowa generacja zastępuje
    /// bieżącą). Indeks innego dziennika jest od razu odrzucany.
    pub fn request_log_load(&mut self, requested: u8) {
        if self.log.halted {
            return;
        }
        if requested & steps::INDEX != 0 {
            self.log.index_error = None;
        }
        self.start_log_workers();
        let journal = self.active_journal.id.clone();
        if self
            .log
            .index
            .as_ref()
            .is_some_and(|index| index.journal_id() != journal)
        {
            self.drop_log_index();
        }
        let wanted = requested | self.log.pending_steps;
        if wanted & steps::INDEX != 0 {
            self.log.touched.clear();
        }
        if wanted & steps::SCP != 0 {
            self.log.touched_calls.clear();
        }
        let request = LoadRequest {
            journal_id: journal,
            steps: wanted,
            master_scp: Some(self.master_scp_path()),
        };
        if let Some(loader) = self.log.loader.as_ref() {
            self.log.load_generation = loader.submit(request);
            self.log.pending_steps = wanted;
        }
    }

    fn drop_log_index(&mut self) {
        self.log.index = None;
        self.cluster.needed.reset();
        self.cluster.contest.session.reset();
        self.contest.invalidate_score();
        self.log.index_stamp += 1;
        self.log.result = None;
        self.log.result_key = None;
        self.log.submitted = None;
        self.log.pages.clear();
        self.log_view.bump_revision();
    }

    /// Jedyne miejsce, w którym GUI blokuje silnik SCP (podmiana po przebudowie, znaki z delt).
    fn with_scp_engine(&self, f: impl FnOnce(&mut crate::core::scp::ScpEngine)) {
        f(&mut self
            .services
            .scp_engine
            .lock()
            .unwrap_or_else(PoisonError::into_inner));
    }

    /// Stan startu „okno najpierw” (O10).
    #[must_use]
    pub fn startup_status(&self) -> StartupStatus {
        let loading = self.log.index.is_none()
            || self.log.pending_steps & (steps::INDEX | steps::SCP) != 0
            || (self.log.result.is_none() && self.log.view_error.is_none());
        if loading {
            StartupStatus::LoadingLog
        } else if self.log.pending_steps & steps::AWARDS != 0 {
            StartupStatus::LogReady
        } else {
            StartupStatus::Ready
        }
    }

    /// Odbiera zdarzenia workerów i zgłasza zapytanie widoku, gdy zmienił się filtr, sortowanie
    /// albo indeks. Wołane na początku każdej klatki.
    pub fn poll_log_pipeline(&mut self) {
        let events = self
            .log
            .loader
            .as_ref()
            .map(LogLoader::take_events)
            .unwrap_or_default();
        for event in events {
            if event.generation() == self.log.load_generation {
                self.apply_load_event(event);
            }
        }
        self.drain_log_deltas();
        self.refresh_qsos_of_entered_station();
        self.refresh_log_view();
        self.poll_needed_snapshot();
    }

    /// QSO ze stacją z pola znaku, gdy dziennik wczytał się po jej wpisaniu albo jej QSO doszło
    /// inną drogą (LAN, WSJT-X, import) lub zniknęło.
    fn refresh_qsos_of_entered_station(&mut self) {
        let stamp = self.log.index_stamp;
        if std::mem::replace(&mut self.log.entry_stamp, stamp) == stamp {
            return;
        }
        let call = self.entry.callsign.trim().to_uppercase();
        let Some(index) = self.log.index.as_ref().filter(|_| !call.is_empty()) else {
            return;
        };
        let calls = &index.interners().call;
        let count = calls.lookup(&call).map_or(0, |id| calls.count(id));
        let changed = std::mem::take(&mut self.log.entry_changed);
        if changed || self.entry.past_qsos_for_active_call.len() != count as usize {
            self.entry.past_qsos_for_active_call = self.previous_qsos(&call);
            self.log.entry_version += 1;
        }
    }

    fn apply_load_event(&mut self, event: LoadEvent) {
        match event {
            LoadEvent::Index { mut index, .. } => {
                let touched = std::mem::take(&mut self.log.touched);
                if !touched.is_empty() {
                    match self.read_index_rows(&touched) {
                        Ok(rows) => {
                            if let Err(e) = index.apply(&touched, &rows) {
                                log::error!("log index delta after the load failed: {e}");
                            }
                        }
                        Err(e) => log::error!("log index delta rows could not be read: {e}"),
                    }
                }
                self.log.index = Some(index);
                self.log.index_stamp += 1;
                self.log.entry_changed = true;
                self.log.pages.clear();
                self.log.pending_steps &= !steps::INDEX;
                self.log_view.bump_revision();
            }
            LoadEvent::Scp { mut engine, .. } => {
                for call in std::mem::take(&mut self.log.touched_calls) {
                    engine.insert(&call);
                }
                self.with_scp_engine(|current| *current = *engine);
                self.log.pending_steps &= !steps::SCP;
            }
            LoadEvent::Awards { .. } => {
                // Silnik podmienił już `AwardsSink` (z deltami o `seq > S`, `v1.5.0` #6).
                self.log.pending_steps &= !steps::AWARDS;
            }
            LoadEvent::Failed { step, error, .. } => {
                log::error!("Failed to load the logbook (step {step}): {error}");
                self.log.pending_steps &= !step;
                // `10B.1b` (`B-12`): bez indeksu tabela pokazuje błąd i „Ponów”, nie spinner.
                if step & steps::INDEX != 0 && self.log.index.is_none() {
                    self.log.index_error = Some(error.to_string());
                }
                self.gui.chrome.push_status_toast(
                    crate::gui::state::ToastSeverity::Error,
                    Msg::new(key::LOG_LOAD_ERROR)
                        .arg("err", &error)
                        .text(self.gui.appearance.language),
                );
            }
            LoadEvent::Finished { .. } => {
                self.log.pending_steps = 0;
            }
        }
    }

    /// Klucz bieżącego widoku (filtr, drill-down, sortowanie, indeks, filtr zaawansowany).
    pub(crate) fn current_view_key(&self) -> ViewKey {
        ViewKey {
            index_stamp: self.log.index_stamp,
            quick: self.log_view.search_query.clone(),
            drill: self.log_view.drill_filter.clone(),
            sort: SortSpec {
                column: self.log_view.sort_column,
                ascending: self.log_view.sort_asc,
            },
            advanced_stamp: self.log.advanced_stamp,
        }
    }

    fn refresh_log_view(&mut self) {
        let Some(index) = self.log.index.as_ref() else {
            return;
        };
        let key = self.current_view_key();
        if self.log.submitted.as_ref() != Some(&key)
            && let Some(viewer) = self.log.viewer.as_ref()
        {
            let query = core_query(&key, self.log.advanced.as_ref());
            self.log.view_generation = viewer.submit(ViewRequest {
                index: index.clone(),
                query,
            });
            self.log.submitted = Some(key);
        }
        let Some(result) = self.log.viewer.as_ref().and_then(ViewWorker::take_result) else {
            return;
        };
        if result.generation != self.log.view_generation {
            return;
        }
        match result.result {
            Ok(found) => {
                self.log.result = Some(found);
                self.log.view_error = None;
            }
            Err(e) => {
                log::warn!("log view query failed: {e}");
                self.log.result = None;
                self.log.view_error = Some(e.to_string());
            }
        }
        self.log.result_key.clone_from(&self.log.submitted);
    }

    /// Czeka (najwyżej `timeout`), aż ładowanie w tle i zapytanie widoku się zakończą, i
    /// stosuje ich wyniki. Dla testów, pomiaru i operacji, które potrzebują pełnego stanu.
    pub fn settle_log(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.poll_log_pipeline();
            let loading = self.log.pending_steps != 0
                || self.log.loader.as_ref().is_some_and(LogLoader::is_busy);
            let viewing = self.log.viewer.is_some()
                && self.log.index.is_some()
                && (self.log.submitted.as_ref() != Some(&self.current_view_key())
                    || self.log.result_key != self.log.submitted);
            if !loading && !viewing {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let slice = (deadline - now).min(Duration::from_millis(20));
            if loading && let Some(loader) = self.log.loader.as_ref() {
                loader.wait_idle(slice);
            } else if let Some(viewer) = self.log.viewer.as_ref() {
                viewer.wait_idle(slice);
            }
        }
    }

    /// Anuluje workery i czeka na ich wyjście z zapytań przed `suspend_for_file_swap`
    /// (przywracanie kopii, D-10, ponowne otwarcie bazy). `false` = któryś nie zdążył.
    pub(crate) fn pause_log_workers_for_swap(&mut self) -> bool {
        let idle = self.stop_log_workers_within(LOG_WORKER_SWAP_TIMEOUT);
        if !idle {
            log::warn!("log workers did not leave the database in time before the file swap");
        }
        idle
    }

    /// Jak [`Self::pause_log_workers_for_swap`], ale bez czekania: na zapytania w toku poczeka
    /// `suspend_for_file_swap`.
    pub(crate) fn cancel_log_workers_for_swap(&mut self) {
        self.stop_log_workers_within(Duration::ZERO);
    }

    fn stop_log_workers_within(&mut self, timeout: Duration) -> bool {
        let loader_idle = self
            .log
            .loader
            .as_ref()
            .is_none_or(|l| l.cancel_and_wait(timeout));
        let viewer_idle = self
            .log
            .viewer
            .as_ref()
            .is_none_or(|v| v.cancel_and_wait(timeout));
        // Liczniki „needed” ze starego pliku są nieważne; po zamianie wczyta je nowa klatka.
        let needed_idle = self.cluster.needed.stop(timeout);
        let contest_idle = self.cluster.contest.session.stop(timeout);
        self.log.paused_steps |= self.log.pending_steps;
        self.log.pending_steps = 0;
        self.log.submitted = None;
        // `10B.1b` (`B-05`, `B-06`): wyniki statystyk i widoków dyplomów liczone na pliku sprzed
        // podmiany są odrzucane (nowe pokolenie / zerwany kanał).
        crate::gui::statistics::invalidate_stats_cache();
        crate::gui::awards_matrix::reset_award_views();
        loader_idle && viewer_idle && needed_idle && contest_idle
    }

    /// Po nieudanej zamianie pliku (baza bez zmian): ładowanie przerwane przez
    /// [`Self::pause_log_workers_for_swap`] rusza od nowa, widok liczy się ponownie.
    pub(crate) fn resume_log_workers(&mut self) {
        let paused = std::mem::take(&mut self.log.paused_steps);
        self.log.submitted = None;
        if paused != 0 {
            self.request_log_load(paused);
        }
    }

    /// Po zamianie pliku bazy: stary indeks jest odrzucany, a gdy baza pracuje (plik albo
    /// jawny tryb RAM), rusza czysta przebudowa w tle z nową generacją.
    pub(crate) fn rebuild_log_after_swap(&mut self, live: bool) {
        self.log.paused_steps = 0;
        self.log.advanced = None;
        self.log.advanced_stamp += 1;
        self.drop_log_index();
        if live {
            self.request_log_load(steps::ALL);
        }
    }

    /// Zatrzymuje i dołącza workery na stałe (zamknięcie programu, D-10 `close_permanently`).
    pub(crate) fn shutdown_log_workers(&mut self) {
        self.log.halted = true;
        if let Some(mut loader) = self.log.loader.take() {
            loader.shutdown();
        }
        if let Some(mut viewer) = self.log.viewer.take() {
            viewer.shutdown();
        }
        self.cluster.needed.stop(NEEDED_SHUTDOWN_TIMEOUT);
        self.cluster.contest.session.stop(NEEDED_SHUTDOWN_TIMEOUT);
        self.log.pending_steps = 0;
    }

    /// Wąskie wiersze indeksu dla `ids` aktywnego dziennika (pula RO).
    fn read_index_rows(&self, ids: &[i64]) -> Result<Vec<IndexRow>, DbError> {
        let journal = self.active_journal.id.clone();
        let ids = ids.to_vec();
        self.services
            .db
            .read_blocking(move |db| db.index_rows_by_ids(&journal, &ids))
    }

    /// Mutacja operatora zatwierdzona w bazie (O9): delta indeksu po `ids`, unieważnienie
    /// stron, nowa rewizja widoku; w trakcie ładowania `id` trafiają do dosypania. `awards`
    /// — stan dyplomów wymaga przeliczenia (edycja, usunięcie); `stored` — zapisane rekordy
    /// (znaki dla SCP; gdy odczyt po zapisie zawiedzie, indeks i strona dostają właśnie je).
    pub(crate) fn note_log_mutation(&mut self, ids: &[i64], stored: &[QsoRecord]) {
        if self.log.pending_steps & steps::INDEX != 0 {
            self.log.touched.extend_from_slice(ids);
        }
        if self.log.pending_steps & steps::SCP != 0 {
            self.log
                .touched_calls
                .extend(stored.iter().map(|q| q.callsign.clone()));
        }
        self.log.pages.invalidate(ids);
        if let Some(mut index) = self.log.index.take() {
            let rows = self.read_index_rows(ids).or_else(|e| {
                log::warn!(
                    "log index delta rows could not be read ({e}); using the stored records"
                );
                for qso in stored {
                    self.log.pages.insert(qso.clone());
                }
                Ok::<_, DbError>(stored.iter().filter_map(IndexRow::from_qso).collect())
            });
            if let Ok(rows) = rows
                && let Err(e) = index.apply(ids, &rows)
            {
                log::error!("log index delta failed: {e}");
            }
            self.log.index = Some(index);
            self.log.index_stamp += 1;
        }
        // Zapis bez delty: przyrostowe migawki go nie znają.
        self.cluster.needed.request_reload();
        self.cluster.contest.session.request_reload();
        self.log_view.bump_revision();
    }

    /// Delty zatwierdzonych zapisów (`DeltaHub`): wiersze indeksu wprost z rekordów delty (bez
    /// odczytu bazy), usuwanie z indeksu po kluczu `(chrono_utc, id)` rekordu sprzed zmiany
    /// (O(log n), `v1.5.0` #6c) i strony; `JournalReset` aktywnego
    /// dziennika — przebudowa w tle. Dyplomy zmienił już `AwardsSink` przy `COMMIT`.
    /// Idempotentne wobec [`Self::note_log_mutation`]. Zwraca `id` nałożone na widok.
    pub(crate) fn drain_log_deltas(&mut self) -> DrainedDeltas {
        let mut drained = DrainedDeltas::default();
        let Some(deltas) = self.log.deltas.as_ref() else {
            return drained;
        };
        let pending: Vec<_> = deltas.try_iter().collect();
        let journal = self.active_journal.id.clone();
        let entered = self.entry.callsign.trim().to_uppercase();
        let mut scp_calls = Vec::new();
        for delta in pending {
            self.cluster.needed.push(&delta);
            self.withdraw_psk_reports(&delta);
            self.drop_worked_from_queue(&delta);
            self.cluster.contest.session.push(&delta);
            if !delta.touches(&journal) {
                continue;
            }
            self.online.confirm.note_delta(&delta);
            if let crate::core::database::QsoDelta::JournalReset { .. } = delta.as_ref() {
                self.request_log_load(steps::ALL);
                drained.reset = true;
                continue;
            }
            let mut ids = Vec::new();
            let mut removals = Vec::new();
            let mut rows = Vec::new();
            let in_journal =
                |q: &&QsoRecord| q.journal_id.as_deref().unwrap_or("DEFAULT") == journal;
            let chrono_of = |q: &QsoRecord| {
                crate::core::database::schema::chrono_utc(&q.qso_date, &q.time_on)
                    .unwrap_or(NO_CHRONO)
            };
            let keep_fresh = delta.changes().len() <= PAGE_INSERT_MAX;
            let mut fresh: Vec<QsoRecord> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for change in delta.changes() {
                let Some(id) = change.id() else {
                    continue;
                };
                ids.push(id);
                // `B-01`: kilka zmian jednego `id` w delcie — liczy się ostatnia, także gdy
                // jest nią usunięcie albo przeniesienie do innego dziennika.
                if !seen.insert(id) {
                    rows.retain(|row: &IndexRow| row.id != id);
                    fresh.retain(|qso| qso.id != Some(id));
                }
                let before = change.before().filter(in_journal);
                let after = change.after().filter(in_journal);
                let mut calls = before.iter().chain(&after).map(|qso| &qso.callsign);
                self.log.entry_changed |= calls.any(|call| *call == entered);
                removals.push(crate::core::log_index::KeyedRemoval {
                    id,
                    keys: [before.map(chrono_of), after.map(chrono_of)],
                    expected: before.is_some(),
                });
                if self.log.pending_steps & steps::INDEX != 0 {
                    self.log.touched.push(id);
                }
                if let Some(after) = after {
                    // `10B.1b` (`B-08`): znak trafia do SCP zawsze — w trakcie przebudowy do
                    // dosypania, poza nią prosto do silnika (wynik przebudowy mógł zostać
                    // podmieniony, zanim delta dotarła do kanału).
                    if self.log.pending_steps & steps::SCP != 0 {
                        self.log.touched_calls.push(after.callsign.clone());
                    } else {
                        scp_calls.push(after.callsign.clone());
                    }
                    rows.extend(IndexRow::from_qso(after));
                    // Znacznik „zmienione po wysłaniu” powstaje przy zapisie i nie ma go w delcie,
                    // więc zmieniony i wysłany wiersz jest czytany z bazy.
                    let marked = change.before().is_some()
                        && crate::core::service_state::service_states(after)
                            .iter()
                            .any(|state| state.sent);
                    if keep_fresh && !marked {
                        fresh.push(after.clone());
                    }
                }
            }
            if ids.is_empty() {
                continue;
            }
            // Pkt 15 (klatka po zapisie): rekord „po” z delty trafia od razu do cache stron —
            // bez synchronicznego `qsos_by_ids` w wątku UI; usunięte i przeniesione do innego
            // dziennika są unieważniane.
            self.log.pages.invalidate(&ids);
            for qso in fresh {
                self.log.pages.insert(qso);
            }
            if let Some(index) = self.log.index.as_mut() {
                if let Err(e) = index.apply_keyed(&removals, &rows) {
                    log::error!("log index delta failed: {e}");
                }
                self.log.index_stamp += 1;
            }
            self.log_view.bump_revision();
            drained.applied.extend(ids);
        }
        if !scp_calls.is_empty() {
            self.with_scp_engine(|engine| {
                for call in &scp_calls {
                    engine.insert(call);
                }
            });
        }
        drained
    }

    /// Własny zapis GUI zatwierdzony przez `DbHandle` (`v1.5.0` #6c, O2): delta jest już
    /// doręczona (publikacja przed powrotem `write*`, #6b), więc widok i indeks dostają ją od
    /// razu — jedno nałożenie, bez ponownego odczytu wierszy z puli. `id` bez delty (brak
    /// `DeltaHub`, zapis poza uchwytem) idą starą ścieżką [`Self::note_log_mutation`]
    /// (audyt MED-08: indeks dostaje wtedy wiersz z bazy albo zapisany rekord).
    pub(crate) fn apply_own_mutation(&mut self, ids: &[i64], stored: &[QsoRecord]) {
        let drained = self.drain_log_deltas();
        // `10B.1b` (`B-09`): `JournalReset` (operacja > `BATCH_DELTA_LIMIT`) zlecił już pełne
        // przeładowanie w tle — bez `ceil(N/200)` synchronicznych odczytów i skanu indeksu.
        if drained.reset {
            self.refresh_log_view();
            return;
        }
        // Zbiór: masowe usunięcie przekazuje tysiące `id`.
        let applied: std::collections::HashSet<i64> = drained.applied.into_iter().collect();
        let missing: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| !applied.contains(id))
            .collect();
        if !missing.is_empty() {
            let stored: Vec<QsoRecord> = stored
                .iter()
                .filter(|q| q.id.is_some_and(|id| missing.contains(&id)))
                .cloned()
                .collect();
            self.note_log_mutation(&missing, &stored);
        }
        self.refresh_log_view();
    }

    /// Audyt MED-08: `QsoLogged` po edycji — dyplomy zmieniła już delta przy `COMMIT`
    /// (`AwardsSink`, `v1.5.0` #6), więc zdarzenie idzie od razu po nowym stanie.
    pub(crate) fn defer_qso_updated_event(&mut self, qso: &QsoRecord) {
        self.services.ingestor.publish_qso_updated(qso);
    }

    /// Liczba QSO aktywnego dziennika według indeksu (0 do końca ładowania).
    #[must_use]
    pub fn journal_len(&self) -> usize {
        self.log.journal_len()
    }

    /// Liczba wierszy widoku tabeli (po filtrach).
    #[must_use]
    pub fn log_view_total(&self) -> usize {
        self.log.result.as_ref().map_or(0, QueryResult::total)
    }

    /// Wiersze `ids` z cache stron (brakujące doczytane przez pulę RO w porcjach ≤ 200).
    pub fn log_rows_by_id(&mut self, ids: &[i64]) -> HashMap<i64, Arc<QsoRecord>> {
        let journal = self.active_journal.id.clone();
        let db = self.services.db.clone();
        let mut asked_database = false;
        let fetched = self.log.pages.page(ids, |missing| {
            asked_database = true;
            let missing = missing.to_vec();
            db.read_blocking(move |db| db.qsos_with_extras_by_ids(&journal, &missing))
        });
        match fetched {
            Ok(rows) => {
                if asked_database {
                    self.log.page_error = None;
                }
                rows.into_iter()
                    .filter_map(|row| row.id.map(|id| (id, row)))
                    .collect()
            }
            Err(e) => {
                let error = e.to_string();
                // Nieudany odczyt powtarza każda klatka, a dziennik programu ma mieć jeden wpis.
                if self.log.page_error.as_ref() != Some(&error) {
                    log::warn!("log page rows could not be read: {error}");
                }
                self.log.page_error = Some(error);
                HashMap::new()
            }
        }
    }

    /// Numer chronologiczny QSO w dzienniku (najstarsze = 1).
    #[must_use]
    pub fn qso_number(&self, qso: &QsoRecord) -> Option<usize> {
        let id = qso.id?;
        let chrono = crate::core::database::schema::chrono_utc(&qso.qso_date, &qso.time_on)
            .unwrap_or(NO_CHRONO);
        self.log.index.as_ref()?.number_of((chrono, id))
    }

    /// Cały aktywny dziennik w porządku indeksu (od najnowszego; `chrono_utc = NULL` na
    /// końcu) — dla testów i diagnostyki, czyta wiersze przez pulę RO.
    pub fn journal_rows(&mut self) -> Vec<QsoRecord> {
        let ids: Vec<i64> = self
            .log
            .index
            .as_ref()
            .map(|index| index.entries().map(|e| e.id).collect())
            .unwrap_or_default();
        self.rows_in_order(&ids)
    }

    /// Wiersze bieżącego widoku tabeli w jego kolejności (testy i diagnostyka).
    pub fn view_rows(&mut self) -> Vec<QsoRecord> {
        let ids = self
            .log
            .result
            .as_ref()
            .map(|r| r.ids.clone())
            .unwrap_or_default();
        self.rows_in_order(&ids)
    }

    fn rows_in_order(&self, ids: &[i64]) -> Vec<QsoRecord> {
        let journal = self.active_journal.id.clone();
        let wanted = ids.to_vec();
        let rows = self
            .services
            .db
            .read_blocking(move |db| db.qsos_with_extras_by_ids(&journal, &wanted))
            .unwrap_or_default();
        let mut by_id: HashMap<i64, QsoRecord> = rows
            .into_iter()
            .filter_map(|q| q.id.map(|id| (id, q)))
            .collect();
        ids.iter().filter_map(|id| by_id.remove(id)).collect()
    }

    /// Poprzednie QSO ze znakiem `callsign` (porównanie dokładne, jak w zapytaniu SQL) w
    /// aktywnym dzienniku, od najnowszego (F-01). Znak nieobecny w interneże kosztuje O(1),
    /// bez odczytu bazy; trafienie czyta tylko swoje wiersze przez pulę RO.
    pub fn previous_qsos(&mut self, callsign: &str) -> Vec<QsoRecord> {
        let Some(index) = self.log.index.as_ref() else {
            return Vec::new();
        };
        let calls = &index.interners().call;
        let Some(call) = calls.lookup(callsign).filter(|&id| calls.count(id) > 0) else {
            return Vec::new();
        };
        let ids: Vec<i64> = index
            .entries()
            .filter(|e| e.call == call)
            .map(|e| e.id)
            .collect();
        self.rows_in_order(&ids)
    }

    /// Czy znak `callsign_upper` (wielkimi literami) ma QSO w aktywnym dzienniku, O(1). Znaki
    /// są zapisywane wielkimi literami (`schema::for_storage`), więc to ten sam wynik co dawny
    /// zbiór znaków bufora po `to_ascii_uppercase`.
    #[must_use]
    pub fn is_worked_call(&self, callsign_upper: &str) -> bool {
        self.log.index.as_ref().is_some_and(|index| {
            let calls = &index.interners().call;
            calls
                .lookup(callsign_upper)
                .is_some_and(|id| calls.count(id) > 0)
        })
    }

    /// Filtr zaawansowany (O6): liczony przez silnik na indeksie, bez drugiej kopii dziennika.
    /// Zwraca liczbę dopasowań.
    pub fn apply_advanced_filter(
        &mut self,
        filter: crate::core::database::AdvancedQsoFilter,
    ) -> Result<usize, DbError> {
        let count = match self.log.index.as_ref() {
            Some(index) => {
                let query = crate::core::log_index::query::LogQuery {
                    advanced: Some(filter.clone()),
                    ..Default::default()
                };
                run_query(index, &query, &self.services.db, &|| false)
                    .map_err(DbError::Sqlite)?
                    .map_or(0, |r| r.total())
            }
            None => 0,
        };
        self.log.advanced = Some(filter);
        self.log.advanced_stamp += 1;
        self.log_view.page = 0;
        Ok(count)
    }

    /// Zdejmuje filtr zaawansowany.
    pub fn clear_advanced_filter(&mut self) {
        self.log.advanced = None;
        self.log.advanced_stamp += 1;
    }

    /// Indeks dziennika (mapa, dyplomy, statystyki, testy).
    #[must_use]
    pub fn log_index(&self) -> Option<&LogIndex> {
        self.log.index.as_ref()
    }

    /// Otwiera okno dzienników z listą czytaną przez pulę RO (`v1.5.0` #6, O13).
    pub(crate) fn open_journal_manager(&mut self) {
        self.gui
            .dialogs
            .journal_dialog
            .reload_from(&self.services.db);
        self.gui.dialogs.journal_dialog.is_open = true;
    }
}
