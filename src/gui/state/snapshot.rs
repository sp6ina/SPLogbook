// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Migawka dziennika w wątku UI, wczytywana w tle i zmieniana przyrostowo (`v1.6.0` #1).
//! Korzystają z niej odznaki dyplomowe (`needed`) i statusy zawodów (`contest_spots`).
//!
//! Pełne wczytanie robi wątek tła jedną migawką odczytu puli RO `DbHandle` razem z
//! `qso_history.seq` = `S`. Wynik wraca kanałem do wątku UI. Jest potrzebne tylko na starcie, po
//! zmianie zakresu (dziennik, sesja zawodów), po dużej operacji (`JournalReset`), po luce w `seq`
//! i po błędzie.
//!
//! Każdy inny zapis zmienia migawkę przyrostowo: wątek UI odkłada delty z kanału `DeltaHub`
//! ([`SnapshotState::push`]) i nakłada je na początku klatki ([`SnapshotState::poll`]), więc w
//! trakcie klatki migawka się nie zmienia, a klatka nie używa muteksu ani SQL. Delty, które
//! przyszły w trakcie wczytywania, czekają na wynik i wchodzą te o `seq > S` — żadna nie ginie
//! i żadna nie liczy się dwa razy. Do czasu wyniku służy poprzednia migawka **tego samego**
//! zakresu; po błędzie odczytu nie ma żadnej.

use crate::core::awards::sink::REBUILD_BUFFER_LIMIT;
use crate::core::database::{DbHandle, DbResult, LogDatabase, QsoChange, QsoDelta, ReadResult};
use crate::core::spot_need::SnapshotMismatch;
use std::borrow::Borrow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Po takim czasie nieudany odczyt jest ponawiany, choć dziennik się nie zmienił.
pub const SNAPSHOT_RETRY: Duration = Duration::from_secs(10);

/// Dane dziennika, które da się wczytać w tle i zmieniać zatwierdzonymi zmianami rekordów z
/// wynikiem identycznym z wczytaniem od zera.
pub trait DeltaSnapshot: Clone + Send + Sync + 'static {
    /// Zakres migawki; inny zakres to inna migawka.
    type Key: ?Sized + PartialEq + ToOwned<Owned: Send>;
    /// Czego dotyczyły nałożone zmiany.
    type Touched: Default;
    /// Nazwa wątku wczytującego (także w dzienniku programu).
    const WORKER: &'static str;

    fn key(&self) -> &Self::Key;

    /// Dziennik zakresu.
    fn journal(key: &Self::Key) -> &str;

    /// Pełne wczytanie razem z `qso_history.seq`, w jednej migawce odczytu; `None` — anulowano.
    fn load(
        db: &LogDatabase,
        key: &Self::Key,
        cancelled: &dyn Fn() -> bool,
    ) -> ReadResult<Option<(i64, Self)>>;

    /// Nakłada zmianę rekordu. `Ok(false)` — zmiana nie dotyczy zakresu. Po błędzie migawka nie
    /// nadaje się do użycia.
    fn apply(
        &mut self,
        change: &QsoChange,
        touched: &mut Self::Touched,
    ) -> Result<bool, SnapshotMismatch>;

    /// Czy zmian jest tak dużo, że taniej ocenić wszystko od nowa.
    fn is_too_much(touched: &Self::Touched) -> bool;
}

/// Migawka i `qso_history.seq`, do którego jest aktualna.
pub(super) struct Loaded<S> {
    snapshot: Arc<S>,
    pub(super) seq: i64,
}

/// `Ok(None)` — anulowano.
type LoadResult<S> = DbResult<Option<(i64, S)>>;

struct Pending<S: DeltaSnapshot> {
    key: <S::Key as ToOwned>::Owned,
    result: Receiver<LoadResult<S>>,
    cancel: Arc<AtomicBool>,
}

/// Stan migawki `S` (wyłącznie wątek UI).
pub struct SnapshotState<S: DeltaSnapshot> {
    pub(super) ready: Option<Loaded<S>>,
    pending: Option<Pending<S>>,
    /// Delty do nałożenia, w kolejności publikacji.
    queued: Vec<Arc<QsoDelta>>,
    /// Migawka wymaga pełnego wczytania.
    reload: bool,
    failed: Option<Instant>,
    /// Wątki wczytujące w toku (także anulowane), dołączane przy zamknięciu.
    pub(super) workers: Vec<std::thread::JoinHandle<()>>,
    version: u64,
    loads: u64,
    /// Co zmieniły delty nałożone po wersji `touched_from`.
    touched: S::Touched,
    touched_from: u64,
}

impl<S: DeltaSnapshot> Default for SnapshotState<S> {
    fn default() -> Self {
        Self {
            ready: None,
            pending: None,
            queued: Vec::new(),
            reload: false,
            failed: None,
            workers: Vec::new(),
            version: 0,
            loads: 0,
            touched: S::Touched::default(),
            touched_from: 0,
        }
    }
}

impl<S: DeltaSnapshot> SnapshotState<S> {
    /// Migawka zakresu `key`; `None`, dopóki nie jest wczytana.
    #[must_use]
    pub fn snapshot(&self, key: &S::Key) -> Option<&Arc<S>> {
        self.current().filter(|snapshot| snapshot.key() == key)
    }

    /// Wczytana migawka, jakikolwiek ma zakres. Po [`Self::poll`] jest to zakres tej klatki.
    #[must_use]
    pub fn current(&self) -> Option<&Arc<S>> {
        self.ready.as_ref().map(|loaded| &loaded.snapshot)
    }

    /// Wersja danych, z których liczone są odznaki zakresu `key` — klucz ważności ich cache.
    /// `0` oznacza brak migawki tego zakresu.
    #[must_use]
    pub fn version(&self, key: &S::Key) -> u64 {
        self.snapshot(key).map_or(0, |_| self.version)
    }

    /// [`Self::version`] wczytanej migawki, jakikolwiek ma zakres.
    #[must_use]
    pub fn current_version(&self) -> u64 {
        self.current().map_or(0, |_| self.version)
    }

    /// Czy trwa pełne wczytanie.
    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    /// Czy ostatni odczyt się nie udał (następny jest za [`SNAPSHOT_RETRY`]).
    #[must_use]
    pub const fn has_failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Czy migawka zakresu jest gotowa i nic nie czeka na nałożenie ani wczytanie.
    #[must_use]
    pub fn is_settled(&self, key: &S::Key) -> bool {
        self.snapshot(key).is_some()
            && self.pending.is_none()
            && self.queued.is_empty()
            && !self.reload
    }

    /// Ile pełnych wczytań zlecono (testy i pomiar).
    #[must_use]
    pub fn loads(&self) -> u64 {
        self.loads
    }

    /// Oddaje zmiany między wersją `since` a bieżącą i zaczyna zbierać następne. `None` —
    /// migawkę wczytano w tym czasie od nowa albo zmian było za dużo, więc zmienić się mogło
    /// wszystko.
    pub fn take_touched(&mut self, since: u64) -> Option<S::Touched> {
        let touched = std::mem::take(&mut self.touched);
        let from = std::mem::replace(&mut self.touched_from, self.version);
        (from == since && self.ready.is_some() && !S::is_too_much(&touched)).then_some(touched)
    }

    fn set_ready(&mut self, ready: Option<Loaded<S>>) {
        self.version += u64::from(ready.is_some());
        self.ready = ready;
        self.touched = S::Touched::default();
        self.touched_from = self.version;
    }

    fn cancel_pending(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Release);
        }
    }

    /// Migawka jest nieważna (podmiana pliku bazy, inny zakres): znika razem z odczytem w toku
    /// i odłożonymi deltami; spóźniony wynik trafia do zerwanego kanału.
    pub fn reset(&mut self) {
        self.cancel_pending();
        self.queued.clear();
        self.reload = false;
        self.failed = None;
        self.set_ready(None);
    }

    /// [`Self::reset`], gdy jest co usunąć, także błąd odczytu (wołane co klatkę).
    pub fn clear(&mut self) {
        if self.ready.is_some() || self.pending.is_some() || self.failed.is_some() {
            self.reset();
        }
    }

    /// Zleca pełne wczytanie w następnej klatce (zmiana dziennika bez delty).
    pub fn request_reload(&mut self) {
        self.failed = None;
        self.reload = true;
    }

    /// Odkłada zatwierdzoną deltę (każdego dziennika — ciągłość `seq` jest wspólna).
    pub fn push(&mut self, delta: &Arc<QsoDelta>) {
        if self.ready.is_none() && self.pending.is_none() {
            // Nic nie jest wczytane ani w toku: przyszły odczyt obejmie tę zmianę, a delta sprzed
            // podmiany pliku bazy go nie dotyczy.
            self.failed = None;
        } else if self.pending.is_some() && self.queued.len() >= REBUILD_BUFFER_LIMIT {
            self.queued.clear();
            self.cancel_pending();
            self.reload = true;
        } else {
            self.queued.push(Arc::clone(delta));
        }
    }

    /// Odbiera wynik, nakłada odłożone delty i — gdy trzeba — zleca pełne wczytanie, najwyżej
    /// jedno naraz. `may_load` — dziennik jest wczytany (tabela ma pierwszeństwo na starcie), a
    /// kanał delt już działa.
    pub fn poll(
        &mut self,
        key: &S::Key,
        may_load: bool,
        db: &DbHandle,
        wake: impl FnOnce() + Send + 'static,
    ) {
        if self.current().is_some_and(|snapshot| snapshot.key() != key)
            || self.pending.as_ref().is_some_and(|p| p.key.borrow() != key)
        {
            self.reset();
        }
        self.receive();
        self.apply_queued(S::journal(key));
        let failed = self.failed.is_some_and(|at| at.elapsed() < SNAPSHOT_RETRY);
        let wanted = self.reload || self.ready.is_none();
        if wanted && may_load && !failed && self.pending.is_none() {
            self.spawn(key, db, wake);
        }
    }

    fn receive(&mut self) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let result = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => return,
            received => received.ok(),
        };
        self.pending = None;
        match result {
            Some(Ok(Some((seq, snapshot)))) => {
                self.failed = None;
                self.set_ready(Some(Loaded {
                    snapshot: Arc::new(snapshot),
                    seq,
                }));
            }
            Some(Ok(None)) => {}
            Some(Err(e)) => self.fail(&e.to_string()),
            None => self.fail("the worker ended without a result"),
        }
    }

    /// Nakłada odłożone delty o `seq > S`. Delta, która nie idzie zaraz po `S`, i zmiana, która
    /// nie pasuje do migawki, zlecają pełne wczytanie; do jego końca zostaje migawka sprzed niej.
    fn apply_queued(&mut self, journal_id: &str) {
        if self.pending.is_some() || self.queued.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.queued);
        let Some(loaded) = self.ready.as_mut().filter(|_| !self.reload) else {
            return;
        };
        let mut changed = false;
        for delta in queued {
            if delta.seq() <= loaded.seq {
                continue;
            }
            let reset = matches!(delta.as_ref(), QsoDelta::JournalReset { .. });
            if delta.seq() != loaded.seq + delta.history_rows()
                || reset && delta.touches(journal_id)
            {
                self.reload = true;
                break;
            }
            let snapshot = Arc::make_mut(&mut loaded.snapshot);
            let touched = &mut self.touched;
            let applied: Result<bool, SnapshotMismatch> =
                delta.changes().iter().try_fold(false, |any, change| {
                    Ok(snapshot.apply(change, touched)? || any)
                });
            let Ok(applied) = applied else {
                log::warn!(
                    "a QSO change does not match the {} snapshot; reading it again",
                    S::WORKER
                );
                // Częściowo zmieniona migawka nie może oceniać spotów.
                self.request_reload();
                self.set_ready(None);
                return;
            };
            changed |= applied;
            loaded.seq = delta.seq();
        }
        self.version += u64::from(changed);
    }

    /// Bez aktualnych danych nie ma oceny: stara migawka znika, odznaki są zwykłe.
    fn fail(&mut self, error: &str) {
        log::warn!("the {} snapshot could not be read: {error}", S::WORKER);
        self.queued.clear();
        self.failed = Some(Instant::now());
        self.set_ready(None);
    }

    fn spawn(&mut self, key: &S::Key, db: &DbHandle, wake: impl FnOnce() + Send + 'static) {
        let (tx, result) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let owned = key.to_owned();
        let db = db.clone();
        let spawned = std::thread::Builder::new()
            .name(S::WORKER.to_string())
            .spawn(move || {
                let loaded = db.read_blocking(move |db| {
                    S::load(db, owned.borrow(), &|| cancelled.load(Ordering::Acquire))
                });
                let _ = tx.send(loaded);
                wake();
            });
        self.workers.retain(|worker| !worker.is_finished());
        self.reload = false;
        match spawned {
            Ok(worker) => {
                self.loads += 1;
                self.workers.push(worker);
                self.pending = Some(Pending {
                    key: key.to_owned(),
                    result,
                    cancel,
                });
            }
            Err(e) => self.fail(&e.to_string()),
        }
    }

    /// Reset i dołączenie wątków w czasie `timeout` (podmiana pliku bazy, zamknięcie programu).
    /// `false` — któryś jeszcze pracuje (zostaje odłączony).
    pub fn stop(&mut self, timeout: Duration) -> bool {
        self.reset();
        let deadline = Instant::now() + timeout;
        let mut all_joined = true;
        for worker in std::mem::take(&mut self.workers) {
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            if worker.is_finished() {
                let _ = worker.join();
            } else {
                all_joined = false;
            }
        }
        if !all_joined {
            log::warn!("the {} worker is still running; detached", S::WORKER);
        }
        all_joined
    }
}
