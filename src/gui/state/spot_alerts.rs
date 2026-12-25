// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan alertów spotów (`v1.6.0` #1, `1D`).

use crate::cluster::aggregator::SpotKey;
use crate::cluster::telnet::DxSpot;
use crate::core::eqsl_ag::{AgMember, AgMembers};
use crate::core::lotw_users::{LotwListError, LotwUser, LotwUsers};
use crate::core::spot_alert::{AlertEngine, AlertRule, Report, StoredRule};
use crate::gui::spot_alert_preview::RulePreview;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::SystemTime;

/// Zgłoszenie, którego nie dało się ocenić, bo dziennik się jeszcze nie wczytał: stacja na paśmie
/// i czas pierwszego zgłoszenia, którego scalenie nie zmienia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwaitingSpot {
    pub key: SpotKey,
    pub first_seen: i64,
    pub report: Report,
}

impl AwaitingSpot {
    /// Najwięcej czekających zgłoszeń; przy większej liczbie odpada najstarsze.
    pub const LIMIT: usize = 1000;
    /// Najwięcej ocenianych w jednej klatce.
    pub const PER_FRAME: usize = 100;

    /// Czy to zgłoszenie tego wpisu listy.
    #[must_use]
    pub fn is_of(&self, spot: &DxSpot) -> bool {
        self.first_seen == spot.origin.first_seen
            && spot.dx_call == self.key.call
            && spot.band.eq_ignore_ascii_case(&self.key.band)
    }
}

/// Lista znaków z pobranego pliku.
pub trait CallList: Sized + Send + 'static {
    /// Nazwa do dziennika pracy programu.
    const NAME: &'static str;
    /// Nazwa wątku, który czyta plik.
    const WORKER: &'static str;

    fn load(path: &Path) -> Result<Self, LotwListError>;
    /// Liczba znaków i pominiętych wierszy.
    fn counts(&self) -> (usize, usize);
}

impl CallList for LotwUsers {
    const NAME: &'static str = "LoTW user list";
    const WORKER: &'static str = "lotw-users";

    fn load(path: &Path) -> Result<Self, LotwListError> {
        Self::load(path)
    }

    fn counts(&self) -> (usize, usize) {
        (self.len(), self.skipped())
    }
}

impl CallList for AgMembers {
    const NAME: &'static str = "eQSL AG list";
    const WORKER: &'static str = "eqsl-ag";

    fn load(path: &Path) -> Result<Self, LotwListError> {
        Self::load(path)
    }

    fn counts(&self) -> (usize, usize) {
        (self.len(), self.skipped())
    }
}

pub(crate) type LoadedList<L> = Result<(L, Option<SystemTime>), LotwListError>;

pub type LotwListState = CallListState<LotwUsers>;
pub type AgListState = CallListState<AgMembers>;

/// Lista użytkowników LoTW albo stacji eQSL AG: czytana w tle na starcie i po pobraniu pliku, a w
/// klatce dostępna bez blokad.
#[derive(Debug)]
pub struct CallListState<L> {
    /// Plik, z którego pochodzi lista albo trwające wczytywanie.
    path: Option<PathBuf>,
    pending: Option<Receiver<LoadedList<L>>>,
    users: Option<L>,
    file_time: Option<SystemTime>,
    error: Option<LotwListError>,
    /// Rośnie z każdą nową listą.
    version: u64,
}

impl<L> Default for CallListState<L> {
    fn default() -> Self {
        Self {
            path: None,
            pending: None,
            users: None,
            file_time: None,
            error: None,
            version: 0,
        }
    }
}

impl<L: CallList> CallListState<L> {
    /// Odbiera wczytaną listę i zleca wczytanie nowego pliku. Zły plik nie zastępuje listy, która
    /// już jest w pamięci.
    pub fn poll(&mut self, path: &Path, wake: impl FnOnce() + Send + 'static) {
        if self.path.as_deref() != Some(path) {
            self.path = Some(path.to_path_buf());
            self.load(path.to_path_buf(), wake);
        }
        let Some(loaded) = &self.pending else {
            return;
        };
        match loaded.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok((users, file_time))) => {
                let (count, skipped) = users.counts();
                log::info!("{}: {count} calls, skipped lines: {skipped}", L::NAME);
                self.users = Some(users);
                self.file_time = file_time;
                self.error = None;
                self.version += 1;
            }
            Ok(Err(error)) => {
                if error != LotwListError::Missing {
                    log::warn!("{} not loaded: {error:?}", L::NAME);
                }
                self.error = Some(error);
            }
            Err(TryRecvError::Disconnected) => {
                self.error = Some(LotwListError::Io("reader stopped".to_string()));
            }
        }
        self.pending = None;
    }

    /// Następne [`Self::poll`] wczyta plik od nowa.
    pub fn reload(&mut self) {
        self.path = None;
    }

    fn load(&mut self, path: PathBuf, wake: impl FnOnce() + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::Builder::new().name(L::WORKER.to_string());
        let spawned = reader.spawn(move || {
            let time = std::fs::metadata(&path).and_then(|file| file.modified());
            let _ = tx.send(L::load(&path).map(|users| (users, time.ok())));
            wake();
        });
        // Bez wątku kanał jest zamknięty i `poll` zgłosi błąd.
        if let Err(error) = spawned {
            log::error!("{}: the reader did not start: {error}", L::NAME);
        }
        self.pending = Some(rx);
    }

    /// Trwające wczytywanie pliku `path`, które kończy test, wysyłając wynik.
    #[cfg(test)]
    pub(crate) fn load_from_test(&mut self, path: &Path) -> std::sync::mpsc::Sender<LoadedList<L>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.path = Some(path.to_path_buf());
        self.pending = Some(rx);
        tx
    }

    #[must_use]
    pub const fn users(&self) -> Option<&L> {
        self.users.as_ref()
    }

    /// Data pliku, z którego jest lista.
    #[must_use]
    pub const fn file_time(&self) -> Option<SystemTime> {
        self.file_time
    }

    /// Dlaczego ostatnie wczytanie się nie udało.
    #[must_use]
    pub const fn error(&self) -> Option<&LotwListError> {
        self.error.as_ref()
    }

    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

impl LotwListState {
    /// Czy znak wysyła do LoTW; `None` także bez listy.
    #[must_use]
    pub fn find(&self, call: &str) -> Option<LotwUser> {
        self.users.as_ref()?.find(call)
    }
}

impl AgListState {
    /// Czy znak ma eQSL AG; `None` także bez listy.
    #[must_use]
    pub fn find(&self, call: &str) -> Option<AgMember> {
        self.users.as_ref()?.find(call)
    }
}

/// Zakładka okna alertów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlertTab {
    #[default]
    Rules,
    History,
    Limits,
}

/// Teksty pól wybranej reguły w trakcie pisania.
#[derive(Debug, Default)]
pub struct RuleDrafts {
    pub calls: String,
    pub excluded: String,
    /// Znak albo prefiks kraju do dodania.
    pub country: String,
}

/// Okno „Alerty spotów”.
#[derive(Debug, Default)]
pub struct AlertWindow {
    pub open: bool,
    pub tab: AlertTab,
    /// Pozycja wybranej reguły.
    pub selected: usize,
    /// Ostatnio usunięta reguła i jej pozycja.
    pub removed: Option<(usize, StoredRule)>,
    /// Reguła z kalendarza albo zapowiedzi, która czeka na zatwierdzenie.
    pub proposed: Option<AlertRule>,
    pub drafts: RuleDrafts,
    pub preview: RulePreview,
    /// Znak stacji z listy sprawdzanej w podglądzie.
    pub checked_call: String,
    /// Pasmo sprawdzanego spotu, gdy wybrano go z przykładów; wpisany znak pasma nie ma.
    pub checked_band: Option<String>,
}

/// Alerty spotów (tylko w pamięci).
#[derive(Debug, Default)]
pub struct SpotAlertState {
    pub engine: AlertEngine,
    /// Zgłoszenia sprzed wczytania dziennika, które czekają na ocenę.
    pub awaiting: VecDeque<AwaitingSpot>,
    /// Dziennik, dla którego zapamiętano powtórki.
    pub journal: String,
    /// Kiedy połączono się z węzłem (s, UTC).
    pub connected_at: Option<i64>,
    pub lotw: LotwListState,
    pub eqsl_ag: AgListState,
    pub window: AlertWindow,
}
