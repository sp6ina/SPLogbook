// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Abstrakcja magazynu danych dla synchronizacji QSO (`src/sync/store.rs`).

use super::error::SyncError;
use crate::core::ingest::{ImportOptions, QsoIngestor};
use crate::core::qso::{QsoIdentity, QsoRecord};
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

    /// Pobiera pełne rekordy QSO dla wskazanych tożsamości z danego dziennika.
    fn records_for<'a>(
        &'a self,
        journal: &'a str,
        wanted: &'a HashSet<QsoIdentity>,
    ) -> StoreFuture<'a, Vec<QsoRecord>>;

    /// Importuje partię rekordów QSO do wskazanego dziennika bez nadpisywania i usuwania.
    /// Zwraca liczbę nowo wstawionych rekordów.
    fn import<'a>(&'a self, journal: &'a str, qsos: Vec<QsoRecord>) -> StoreFuture<'a, usize>;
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
                .read(move |db| {
                    let all_qsos = db.get_all_qsos_for_journal(&journal)?;
                    Ok(all_qsos
                        .into_iter()
                        .filter(|q| wanted.contains(&q.identity()))
                        .collect())
                })
                .await
                .map_err(|e| SyncError::Store(e.to_string()))
        })
    }

    fn import<'a>(&'a self, journal: &'a str, qsos: Vec<QsoRecord>) -> StoreFuture<'a, usize> {
        let options = ImportOptions {
            origin: crate::core::database::ChangeOrigin::Lan,
            journal_id: journal.to_string(),
            enrich: false,
            keep_probable_duplicates: false,
        };
        Box::pin(async move {
            let report = self
                .import_batch_async(qsos, &options)
                .await
                .map_err(|e| SyncError::Store(e.to_string()))?;
            Ok(report.inserted)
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
