// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Cache stron widoku dziennika (O8): do SQLite trafia wyłącznie widoczna strona
//! (`WHERE id IN (...)` w porcjach ≤ [`crate::core::database::log_index_sql::ID_CHUNK`]),
//! a wiersze są trzymane w LRU o stałej pojemności i unieważniane po `id` przy delcie.

use crate::core::qso::QsoRecord;
use std::collections::HashMap;
use std::sync::Arc;

/// Domyślna pojemność cache (wierszy).
pub const PAGE_CACHE_ROWS: usize = 1024;

/// LRU wierszy dziennika po `id`.
#[derive(Debug)]
pub struct PageCache {
    capacity: usize,
    rows: HashMap<i64, (Arc<QsoRecord>, u64)>,
    clock: u64,
}

impl Default for PageCache {
    fn default() -> Self {
        Self::new(PAGE_CACHE_ROWS)
    }
}

impl PageCache {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            rows: HashMap::new(),
            clock: 0,
        }
    }

    /// Liczba wierszy w cache.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Czy cache jest pusty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Wiersze strony w kolejności `ids`; brakujące są doczytywane jednym wywołaniem `fetch`
    /// (które dzieli listę na porcje). `id` nieznalezione w bazie są pomijane.
    pub fn page<E>(
        &mut self,
        ids: &[i64],
        fetch: impl FnOnce(&[i64]) -> Result<Vec<QsoRecord>, E>,
    ) -> Result<Vec<Arc<QsoRecord>>, E> {
        let missing: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| !self.rows.contains_key(id))
            .collect();
        if !missing.is_empty() {
            for qso in fetch(&missing)? {
                if let Some(id) = qso.id {
                    self.clock += 1;
                    self.rows.insert(id, (Arc::new(qso), self.clock));
                }
            }
        }
        let mut page = Vec::with_capacity(ids.len());
        for id in ids {
            self.clock += 1;
            if let Some((row, used)) = self.rows.get_mut(id) {
                *used = self.clock;
                page.push(Arc::clone(row));
            }
        }
        self.evict(ids);
        Ok(page)
    }

    /// Usuwa najdawniej używane wiersze ponad pojemność (nigdy wierszy bieżącej strony).
    fn evict(&mut self, keep: &[i64]) {
        while self.rows.len() > self.capacity {
            let oldest = self
                .rows
                .iter()
                .filter(|(id, _)| !keep.contains(id))
                .min_by_key(|(_, (_, used))| *used)
                .map(|(id, _)| *id);
            match oldest {
                Some(id) => {
                    self.rows.remove(&id);
                }
                None => break,
            }
        }
    }

    /// Wstawia wiersz znany bez odczytu bazy (zapisany rekord, gdy odczyt po zapisie zawiódł).
    pub fn insert(&mut self, qso: QsoRecord) {
        if let Some(id) = qso.id {
            self.clock += 1;
            self.rows.insert(id, (Arc::new(qso), self.clock));
            self.evict(&[id]);
        }
    }

    /// Unieważnia wiersze zmienione albo usunięte (delta `LogIndex`).
    pub fn invalidate(&mut self, ids: &[i64]) {
        for id in ids {
            self.rows.remove(id);
        }
    }

    /// Czyści cache (zmiana dziennika, przywrócenie kopii, przebudowa indeksu).
    pub fn clear(&mut self) {
        self.rows.clear();
    }
}
