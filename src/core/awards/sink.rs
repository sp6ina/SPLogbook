// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #6 (6B.1, O3/O5): odbiorca `QsoDelta` dla [`AwardsEngine`].
//!
//! Delta jest stosowana od razu, w wątku, który zatwierdził zapis (`db-writer`), pod krótką
//! blokadą silnika — tylko operacje w RAM, O(1)–O(log N), nigdy `DbHandle` ani blokada pisarza.
//! Silnik przyjmuje wyłącznie rekordy swojego dziennika (DATA-005, `AwardsEngine::in_scope`).
//!
//! Przebudowa w tle (`log-load`): [`AwardsSink::begin_rebuild`] przed otwarciem migawki
//! odczytu, potem budowa z migawki `S` (`qso_history.seq`) i [`AwardsSink::finish_rebuild`],
//! które dosypuje zbuforowane delty o `seq > S` i podmienia silnik. Bufor ma twardy limit
//! [`REBUILD_BUFFER_LIMIT`] — przepełnienie odrzuca wynik, a przebudowa rusza od nowa.

use super::AwardsEngine;
use crate::core::database::{DeltaHub, DeltaSink, QsoChange, QsoDelta};
use std::sync::{Arc, Mutex, PoisonError};

/// Najwięcej delt buforowanych w trakcie przebudowy (§8.1 p. 4).
pub const REBUILD_BUFFER_LIMIT: usize = 512;

/// Wynik przebudowy odrzucony, bo bufor delt się przepełnił.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebuildOverflow;

#[derive(Default)]
struct Rebuild {
    pending: Option<Vec<Arc<QsoDelta>>>,
    overflowed: bool,
}

/// Odbiorca delt silnika dyplomów (jeden na `Arc<Mutex<AwardsEngine>>`).
pub struct AwardsSink {
    awards: Arc<Mutex<AwardsEngine>>,
    rebuild: Mutex<Rebuild>,
}

impl std::fmt::Debug for AwardsSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AwardsSink").finish_non_exhaustive()
    }
}

/// Zmiana jednego rekordu w silniku (zakres dziennika sprawdza silnik).
fn apply_change(engine: &mut AwardsEngine, change: &QsoChange) {
    match change {
        QsoChange::Inserted(after) => engine.register_qso_record(after),
        QsoChange::Deleted(before) => engine.unregister_qso_record(before),
        QsoChange::Updated { before, after } => engine.replace_qso_record(before, after),
    }
}

/// Delta w silniku. `JournalReset` nie zmienia liczników — odbiorca UI zleca przebudowę.
pub fn apply_delta(engine: &mut AwardsEngine, delta: &QsoDelta) {
    for change in delta.changes() {
        apply_change(engine, change);
    }
}

impl AwardsSink {
    /// Odbiorca silnika `awards` w `hub` — jeden na silnik (kolejne wywołania zwracają ten sam).
    pub fn attach(hub: &DeltaHub, awards: Arc<Mutex<AwardsEngine>>) -> Arc<Self> {
        hub.attach_shared(Arc::new(Self {
            awards,
            rebuild: Mutex::new(Rebuild::default()),
        }))
    }

    /// Silnik odbiorcy.
    #[must_use]
    pub fn engine(&self) -> &Arc<Mutex<AwardsEngine>> {
        &self.awards
    }

    /// Początek przebudowy: od teraz delty są także buforowane (przed migawką odczytu).
    pub fn begin_rebuild(&self) {
        let mut rebuild = self.rebuild.lock().unwrap_or_else(PoisonError::into_inner);
        rebuild.pending = Some(Vec::new());
        rebuild.overflowed = false;
    }

    /// Przerwanie przebudowy (anulowanie) — bufor znika.
    pub fn abort_rebuild(&self) {
        let mut rebuild = self.rebuild.lock().unwrap_or_else(PoisonError::into_inner);
        rebuild.pending = None;
        rebuild.overflowed = false;
    }

    /// Koniec przebudowy z migawki `snapshot_seq`: delty o `seq > snapshot_seq` trafiają do
    /// nowego silnika, który zastępuje bieżący. Przepełniony bufor odrzuca wynik.
    pub fn finish_rebuild(
        &self,
        mut engine: AwardsEngine,
        snapshot_seq: i64,
    ) -> Result<(), RebuildOverflow> {
        let mut rebuild = self.rebuild.lock().unwrap_or_else(PoisonError::into_inner);
        let pending = rebuild.pending.take();
        if std::mem::take(&mut rebuild.overflowed) {
            return Err(RebuildOverflow);
        }
        let pending = pending.unwrap_or_default();
        // `10B.1b` (`B-02`): operacja masowa zatwierdzona w trakcie przebudowy niesie
        // `JournalReset` bez zmian rekordów — jej treści nie ma ani w migawce, ani w buforze,
        // więc wynik byłby nieaktualny. Odrzucenie (jak przepełnienie) ponawia przebudowę z
        // nowej migawki (`LogLoader::rebuild_awards`).
        let reset = pending.iter().any(|delta| {
            delta.seq() > snapshot_seq
                && matches!(delta.as_ref(), QsoDelta::JournalReset { .. })
                && engine
                    .scoped_journal_id
                    .as_deref()
                    .is_none_or(|journal| delta.touches(journal))
        });
        if reset {
            return Err(RebuildOverflow);
        }
        for delta in pending {
            if delta.seq() > snapshot_seq {
                apply_delta(&mut engine, &delta);
            }
        }
        *self.awards.lock().unwrap_or_else(PoisonError::into_inner) = engine;
        Ok(())
    }
}

impl DeltaSink for AwardsSink {
    fn key(&self) -> usize {
        Arc::as_ptr(&self.awards) as usize
    }

    fn deliver(&self, delta: &Arc<QsoDelta>) {
        // Porządek blokad: stan przebudowy → silnik (jak w `finish_rebuild`).
        let mut rebuild = self.rebuild.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pending) = rebuild.pending.as_mut() {
            if pending.len() < REBUILD_BUFFER_LIMIT {
                pending.push(Arc::clone(delta));
            } else {
                rebuild.overflowed = true;
            }
        }
        apply_delta(
            &mut self.awards.lock().unwrap_or_else(PoisonError::into_inner),
            delta,
        );
    }
}
