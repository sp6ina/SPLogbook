// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Abstrakcja magazynu danych dla synchronizacji QSO (`src/sync/store.rs`).

use super::error::SyncError;
use super::protocol::ProposedChange;
use crate::core::database::LogDatabase;
use crate::core::database::departed::Departed;
use crate::core::ingest::{ImportOptions, QsoIngestor};
use crate::core::qso::{QsoIdentity, QsoRecord};
use crate::core::qso_change::{FieldChange, OnConflict, diff, is_confirmation_field, merge};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

/// Wynik operacji magazynu: obiektowo-bezpieczne `async` bez dodatkowych crate'ów.
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SyncError>> + Send + 'a>>;

/// Obiektowo-bezpieczny interfejs magazynu synchronizacji (kompatybilny z `Arc<dyn SyncStore>`).
///
/// Metody są `async` (`v1.5.0` #3): procedura Catch-Up działa w zadaniach Tokio, więc magazyn
/// SQLite czeka na wątki `DbHandle` zamiast blokować worker runtime'u.
pub trait SyncStore: Send + Sync + 'static {
    /// Zwraca zbiór tożsamości `QsoIdentity` dla wskazanego dziennika.
    fn inventory<'a>(&'a self, journal: &'a str) -> StoreFuture<'a, HashSet<QsoIdentity>>;

    /// Pobiera pełne rekordy QSO, z polami dodatkowymi ADIF, dla wskazanych tożsamości z danego
    /// dziennika.
    fn records_for<'a>(
        &'a self,
        journal: &'a str,
        wanted: &'a HashSet<QsoIdentity>,
    ) -> StoreFuture<'a, Vec<QsoRecord>>;

    /// Importuje partię rekordów QSO do wskazanego dziennika bez nadpisywania i usuwania.
    /// Zwraca liczbę nowo wstawionych rekordów.
    fn import<'a>(&'a self, journal: &'a str, qsos: Vec<QsoRecord>) -> StoreFuture<'a, usize>;

    /// Jak [`Self::import`], z liczbą QSO, na które operator ma spojrzeć.
    fn import_counted<'a>(
        &'a self,
        journal: &'a str,
        qsos: Vec<QsoRecord>,
    ) -> StoreFuture<'a, Imported> {
        Box::pin(async move {
            Ok(Imported {
                inserted: self.import(journal, qsos).await?,
                ..Imported::default()
            })
        })
    }

    /// Te z `missing`, które operator usunął albo zmienił, albo o których historia już nie mówi.
    fn departed<'a>(
        &'a self,
        _journal: &'a str,
        _missing: &'a HashSet<QsoIdentity>,
    ) -> StoreFuture<'a, HashMap<QsoIdentity, Departed>> {
        Box::pin(async { Ok(HashMap::new()) })
    }

    /// Propozycje innej stacji, które coś tu zmienią, z `id` własnego QSO.
    fn answerable<'a>(
        &'a self,
        _journal: &'a str,
        _changes: Vec<ProposedChange>,
    ) -> StoreFuture<'a, Vec<(i64, ProposedChange)>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// Wynik zapisu porcji uzupełnianych QSO.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imported {
    pub inserted: usize,
    /// Zapisane, choć bardzo podobne QSO już było.
    pub similar: usize,
    /// Niezapisane z powodu braku wymaganych pól.
    pub rejected: usize,
}

/// Pola, które zmienił operator innej stacji. Potwierdzenia i stan wysyłki każda stacja ma swoje.
#[must_use]
pub fn proposed_fields(before: &QsoRecord, after: &QsoRecord) -> Vec<FieldChange> {
    let mut changes = diff(before, after);
    changes.retain(|change| {
        !is_confirmation_field(&change.field)
            && !matches!(change.field.as_str(), "id" | "journal_id")
    });
    changes
}

/// Własne QSO, którego dotyczy propozycja; `None`, gdy go nie ma albo jest już takie.
fn answerable_in(
    db: &LogDatabase,
    journal: &str,
    change: &ProposedChange,
) -> rusqlite::Result<Option<i64>> {
    let Some(id) = db.id_of_identity(journal, &change.before.identity())? else {
        return Ok(None);
    };
    let Some(after) = &change.after else {
        return Ok(Some(id));
    };
    let current = db.qsos_with_extras_by_ids(journal, &[id])?;
    let fields = proposed_fields(&change.before, after);
    let differs = current.first().is_some_and(|current| {
        merge(current, &fields, OnConflict::Overwrite).is_ok_and(|merged| merged.applied > 0)
    });
    Ok(differs.then_some(id))
}

impl SyncStore for QsoIngestor {
    fn inventory<'a>(&'a self, journal: &'a str) -> StoreFuture<'a, HashSet<QsoIdentity>> {
        let journal = journal.to_string();
        Box::pin(async move {
            self.db()
                .read(move |db| db.existing_identities(&journal))
                .await
                .map_err(|e| SyncError::Store(e.to_string()))
        })
    }

    fn records_for<'a>(
        &'a self,
        journal: &'a str,
        wanted: &'a HashSet<QsoIdentity>,
    ) -> StoreFuture<'a, Vec<QsoRecord>> {
        let journal = journal.to_string();
        let wanted = wanted.clone();
        Box::pin(async move {
            self.db()
                .read(move |db| db.qsos_by_identities(&journal, &wanted))
                .await
                .map_err(|e| SyncError::Store(e.to_string()))
        })
    }

    fn import<'a>(&'a self, journal: &'a str, qsos: Vec<QsoRecord>) -> StoreFuture<'a, usize> {
        Box::pin(async move { Ok(self.import_counted(journal, qsos).await?.inserted) })
    }

    fn departed<'a>(
        &'a self,
        journal: &'a str,
        missing: &'a HashSet<QsoIdentity>,
    ) -> StoreFuture<'a, HashMap<QsoIdentity, Departed>> {
        let (journal, missing) = (journal.to_string(), missing.clone());
        Box::pin(async move {
            self.db()
                .read(move |db| db.departed(&journal, &missing))
                .await
                .map_err(|e| SyncError::Store(e.to_string()))
        })
    }

    fn answerable<'a>(
        &'a self,
        journal: &'a str,
        changes: Vec<ProposedChange>,
    ) -> StoreFuture<'a, Vec<(i64, ProposedChange)>> {
        let journal = journal.to_string();
        Box::pin(async move {
            self.db()
                .read(move |db| {
                    let mut found = Vec::new();
                    for change in changes {
                        if let Some(id) = answerable_in(db, &journal, &change)? {
                            found.push((id, change));
                        }
                    }
                    Ok(found)
                })
                .await
                .map_err(|e| SyncError::Store(e.to_string()))
        })
    }

    /// Podobne QSO zostaje: druga stacja ma je jako osobną łączność (`D-07-MED-06`).
    fn import_counted<'a>(
        &'a self,
        journal: &'a str,
        qsos: Vec<QsoRecord>,
    ) -> StoreFuture<'a, Imported> {
        let options = ImportOptions {
            origin: crate::core::database::ChangeOrigin::Lan,
            journal_id: journal.to_string(),
            enrich: false,
            keep_probable_duplicates: true,
        };
        Box::pin(async move {
            let report = self
                .import_batch_async(qsos, &options)
                .await
                .map_err(|e| SyncError::Store(e.to_string()))?;
            Ok(Imported {
                inserted: report.inserted,
                similar: report.probable_duplicates,
                rejected: report.rejected_invalid,
            })
        })
    }
}

/// Magazyn pamięciowy używany do testów jednostkowych i symulacji bez SQLite.
#[derive(Default, Clone)]
pub struct MemorySyncStore {
    data: Arc<Mutex<HashMap<String, HashMap<QsoIdentity, QsoRecord>>>>,
}

impl MemorySyncStore {
    /// Tworzy nowy, pusty magazyn pamięciowy.
    pub fn new() -> Self {
        Self {
            data: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Pomocnicza metoda testowa: wstawia QSO do magazynu.
    pub fn insert_test_qso(&self, journal: &str, qso: QsoRecord) {
        let mut d = self
            .data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let journal_map = d.entry(journal.to_string()).or_default();
        journal_map.insert(qso.identity(), qso);
    }

    /// Pomocnicza metoda testowa: zwraca liczbę rekordów w dzienniku.
    pub fn count(&self, journal: &str) -> usize {
        self.data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(journal)
            .map_or(0, std::collections::HashMap::len)
    }

    /// Pomocnicza metoda testowa: pobiera wszystkie QSO z danego dziennika.
    pub fn get_all(&self, journal: &str) -> Vec<QsoRecord> {
        self.data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(journal)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }
}

impl SyncStore for MemorySyncStore {
    fn inventory<'a>(&'a self, journal: &'a str) -> StoreFuture<'a, HashSet<QsoIdentity>> {
        Box::pin(async move {
            let d = self
                .data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(d.get(journal)
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default())
        })
    }

    fn records_for<'a>(
        &'a self,
        journal: &'a str,
        wanted: &'a HashSet<QsoIdentity>,
    ) -> StoreFuture<'a, Vec<QsoRecord>> {
        Box::pin(async move {
            let d = self
                .data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(d.get(journal).map_or_else(Vec::new, |m| {
                m.iter()
                    .filter(|(id, _)| wanted.contains(id))
                    .map(|(_, q)| q.clone())
                    .collect()
            }))
        })
    }

    fn import<'a>(&'a self, journal: &'a str, qsos: Vec<QsoRecord>) -> StoreFuture<'a, usize> {
        Box::pin(async move {
            let mut d = self
                .data
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let journal_map = d.entry(journal.to_string()).or_default();
            let mut inserted = 0;
            for q in qsos {
                let id = q.identity();
                if let std::collections::hash_map::Entry::Vacant(e) = journal_map.entry(id) {
                    e.insert(q);
                    inserted += 1;
                }
            }
            Ok(inserted)
        })
    }
}
