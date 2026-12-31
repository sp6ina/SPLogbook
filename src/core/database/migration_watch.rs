// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Podgląd migracji bazy (`v1.6.0`, `3.2`): co się teraz dzieje, gdzie jest kopia i jak
//! bezpiecznie zatrzymać. Każdy krok to jedna transakcja, więc przerwany krok cofa się w
//! całości, a następne otwarcie zaczyna od niego.

use super::LogDatabase;
use super::migrations::LATEST_SCHEMA_VERSION;
use rusqlite::{Connection, InterruptHandle, OpenFlags, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Migracja, która czeka na bazę z łącznościami.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingMigration {
    pub from: i64,
    pub to: i64,
    /// Rozmiar pliku bazy.
    pub bytes: u64,
}

impl PendingMigration {
    /// Liczba kroków: każda wersja schematu to osobny krok.
    #[must_use]
    pub fn steps(&self) -> i64 {
        self.to - self.from
    }
}

/// Etap otwierania bazy, która wymaga migracji.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum MigrationStage {
    #[default]
    Checking,
    /// Kopia bazy przed migracją; ułamek jest znany z liczby stron.
    Copying(f32),
    /// Kontrola spójności kopii.
    CheckingCopy,
    /// Krok `number` z `of`.
    Step { number: i64, of: i64 },
    /// Wszystkie kroki zapisane; porządkowanie pliku.
    Finishing,
}

#[derive(Default)]
struct WatchState {
    stage: MigrationStage,
    copy: Option<PathBuf>,
    interrupt: Option<InterruptHandle>,
    #[cfg(test)]
    seen: Vec<MigrationStage>,
    #[cfg(test)]
    stop_at: Option<MigrationStage>,
}

/// Wspólny dla wątku migracji i okna.
#[derive(Default)]
pub struct MigrationWatch {
    state: Mutex<WatchState>,
    stop: AtomicBool,
}

impl MigrationWatch {
    fn state(&self) -> MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn stage(&self) -> MigrationStage {
        self.state().stage
    }

    /// Kopia bazy sprzed migracji, gdy już jest gotowa.
    #[must_use]
    pub fn copy(&self) -> Option<PathBuf> {
        self.state().copy.clone()
    }

    /// Zatrzymuje migrację: krok w toku cofa się, następny się nie zaczyna. Można wołać wiele
    /// razy, dopóki wątek nie skończy.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(interrupt) = &self.state().interrupt {
            interrupt.interrupt();
        }
    }

    #[must_use]
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(super) fn enter(&self, stage: MigrationStage) -> Result<()> {
        if self.stopped() {
            return super::cancelled_read();
        }
        self.state().stage = stage;
        #[cfg(test)]
        self.record(stage);
        Ok(())
    }

    #[cfg(test)]
    fn record(&self, stage: MigrationStage) {
        let mut state = self.state();
        state.seen.push(stage);
        if state.stop_at == Some(stage) {
            self.stop.store(true, Ordering::Release);
        }
    }

    /// Etapy w kolejności, w jakiej się zaczynały.
    #[cfg(test)]
    pub(crate) fn seen(&self) -> Vec<MigrationStage> {
        self.state().seen.clone()
    }

    /// Polecenie zatrzymania pada dokładnie na początku tego etapu.
    #[cfg(test)]
    pub(crate) fn stopping_at(stage: MigrationStage) -> Self {
        let watch = Self::default();
        watch.state().stop_at = Some(stage);
        watch
    }

    pub(super) fn attach(&self, conn: &Connection) {
        self.state().interrupt = Some(conn.get_interrupt_handle());
    }

    /// Baza jest gotowa albo otwarcie się nie udało: nie ma już czego przerywać.
    pub(super) fn detach(&self) {
        self.state().interrupt = None;
    }

    pub(super) fn copied_to(&self, path: PathBuf) {
        self.state().copy = Some(path);
    }
}

/// Opis bazy bez przerywania i bez okna (`LogDatabase::open`).
pub(super) fn enter(watch: Option<&MigrationWatch>, stage: MigrationStage) -> Result<()> {
    watch.map_or(Ok(()), |watch| watch.enter(stage))
}

impl LogDatabase {
    /// Sprawdza sam numer wersji, w miarę możności tylko do odczytu. `None`: baza jest aktualna, nowa, pusta,
    /// nowsza niż program albo nieczytelna, czyli zwykłe [`Self::open`] nie ma na co czekać.
    #[must_use]
    pub fn pending_migration(path: &Path) -> Option<PendingMigration> {
        let bytes = std::fs::metadata(path)
            .ok()
            .filter(|meta| meta.is_file() && meta.len() > 0)?
            .len();
        let probe = |flags| -> Result<(i64, bool)> {
            let conn = Connection::open_with_flags(path, flags)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))?;
            let from = Self::probe_schema_version(&conn)?;
            Ok((
                from,
                from < LATEST_SCHEMA_VERSION && Self::probe_has_qsos(&conn)?,
            ))
        };
        // Po przerwanym zapisie baza czeka na odtworzenie, do którego trzeba prawa zapisu.
        let (from, waits) = probe(OpenFlags::SQLITE_OPEN_READ_ONLY)
            .or_else(|e| {
                log::warn!("read-only check of {}: {e}", path.display());
                probe(OpenFlags::SQLITE_OPEN_READ_WRITE)
            })
            .ok()?;
        waits.then_some(PendingMigration {
            from,
            to: LATEST_SCHEMA_VERSION,
            bytes,
        })
    }

    /// Jak [`Self::open`], z podglądem i możliwością bezpiecznego zatrzymania.
    pub fn open_watched(path: &Path, watch: &MigrationWatch) -> Result<Self> {
        let opened = Self::open_with_policy(path, super::PreMigrationBackup::Required, Some(watch));
        watch.detach();
        opened
    }
}

#[cfg(test)]
#[path = "migration_watch_tests.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::{first_version_log, raw_sql};
