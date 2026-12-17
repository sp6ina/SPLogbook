// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `LogIndex` — indeks aktywnego dziennika w RAM (`v1.5.0` #5, roadmapa v3 §5.2 p. 3, §5.3).
//!
//! * [`IndexEntry`] ma dokładnie 32 B (asercja w czasie kompilacji): 500k QSO ≈ 16 MB zamiast
//!   ≈ 1 GB `Vec<QsoRecord>`.
//! * Wpisy są w porządku `ORDER_CHRONO_DESC` (`chrono_utc DESC, id DESC`, `NULL` na końcu) w
//!   blokach CoW po [`BLOCK`] wpisów (`Arc<Vec<IndexEntry>>`): migawka to tanie `clone`, a delta
//!   kopiuje tylko dotknięty blok (`Arc::make_mut`, 128 KiB), nie cały indeks.
//! * Napisy (znak, lokator, kraj, pasmo, emisja) są w [`Interner`]ach; przepełnienie pola `u8`
//!   albo `u16` to błąd ([`IndexError::Overflow`]) — wywołujący zostaje przy starej ścieżce.
//! * Rekordy ze złą datą/czasem (`chrono_utc = NULL`) mają surowe `qso_date`/`time_on` w małej
//!   mapie bocznej, więc drill-down po miesiącu/godzinie i sortowanie po dacie są identyczne ze
//!   starą ścieżką `Vec`.

pub mod interner;
pub mod loader;
pub mod page_cache;
pub mod query;
pub mod worker;

use crate::core::database::{IndexRow, LogDatabase};
pub use interner::{Interner, InternerOverflow};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

/// Wpisów w bloku CoW (4096 × 32 B = 128 KiB).
pub const BLOCK: usize = 4096;
/// Blok dzielony na dwa po przekroczeniu tej liczby wpisów.
const MAX_BLOCK: usize = 2 * BLOCK;

/// `chrono_utc = NULL`.
pub const NO_CHRONO: i64 = i64::MIN;
/// Brak DXCC.
pub const NO_DXCC: u16 = u16::MAX;
/// Co ile wierszy budowa sprawdza anulowanie.
pub const CANCEL_CHECK_ROWS: usize = 1024;

/// Bity [`IndexEntry::flags`] (wartości dokładnie `'Y'`/`'V'`, jak w GUI i `AwardsEngine`).
pub mod flags {
    pub const QSL_Y: u8 = 1;
    pub const LOTW_Y: u8 = 2;
    pub const LOTW_V: u8 = 4;
    pub const EQSL_Y: u8 = 8;
    pub const EQSL_V: u8 = 16;
}

/// Wpis indeksu: 32 B, wyrównanie 8, bez wypełnienia.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    pub id: i64,
    /// [`NO_CHRONO`] dla `NULL`.
    pub chrono_utc: i64,
    pub call: u32,
    /// Pełny lokator (bez zmian), `""` gdy brak.
    pub grid: u32,
    /// [`NO_DXCC`] gdy brak.
    pub dxcc: u16,
    /// Kraj (bez zmian), `""` gdy brak.
    pub country: u16,
    pub band: u8,
    pub mode: u8,
    /// Strefa CQ (0 = brak, 255 = poza zakresem `u8`).
    pub cqz: u8,
    pub flags: u8,
}

const _: () = assert!(std::mem::size_of::<IndexEntry>() == 32);
const _: () = assert!(std::mem::align_of::<IndexEntry>() == 8);

impl IndexEntry {
    /// Klucz porządku indeksu: większy = wcześniej (`chrono_utc DESC, id DESC`).
    #[must_use]
    pub const fn order_key(&self) -> (i64, i64) {
        (self.chrono_utc, self.id)
    }
}

/// Surowa data i czas rekordu z `chrono_utc = NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTime {
    pub qso_date: String,
    pub time_on: String,
}

/// Błąd budowy albo aktualizacji indeksu.
#[derive(Debug)]
pub enum IndexError {
    Sqlite(rusqlite::Error),
    Overflow(InternerOverflow),
    /// Błąd uchwytu bazy (`DbHandle`: kolejka pełna, podmiana pliku, zamknięcie).
    Handle(String),
}

impl std::fmt::Display for IndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "{e}"),
            Self::Overflow(e) => write!(f, "{e}"),
            Self::Handle(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for IndexError {}

impl From<rusqlite::Error> for IndexError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<InternerOverflow> for IndexError {
    fn from(e: InternerOverflow) -> Self {
        Self::Overflow(e)
    }
}

/// Internery kolumn (współdzielone przez migawki; tylko dopisywanie).
#[derive(Debug)]
pub struct Interners {
    pub call: Interner,
    pub grid: Interner,
    pub country: Interner,
    pub band: Interner,
    pub mode: Interner,
}

impl Default for Interners {
    fn default() -> Self {
        Self {
            call: Interner::new("callsign", u32::MAX as usize),
            grid: Interner::new("gridsquare", u32::MAX as usize),
            country: Interner::new("country", usize::from(u16::MAX) + 1),
            band: Interner::new("band", usize::from(u8::MAX) + 1),
            mode: Interner::new("mode", usize::from(u8::MAX) + 1),
        }
    }
}

#[derive(Debug, Clone)]
struct State {
    journal_id: Arc<str>,
    blocks: Vec<Arc<Vec<IndexEntry>>>,
    len: usize,
    revision: u64,
    interners: Arc<Interners>,
    invalid: Arc<BTreeMap<i64, RawTime>>,
}

/// Indeks dziennika; `clone` to migawka (bloki i internery współdzielone).
#[derive(Debug, Clone)]
pub struct LogIndex(Arc<State>);

fn flags_of(row: &IndexRow) -> u8 {
    let mut f = 0;
    if row.qsl_rcvd == "Y" {
        f |= flags::QSL_Y;
    }
    match row.lotw_qsl_rcvd.as_str() {
        "Y" => f |= flags::LOTW_Y,
        "V" => f |= flags::LOTW_V,
        _ => {}
    }
    match row.eqsl_qsl_rcvd.as_str() {
        "Y" => f |= flags::EQSL_Y,
        "V" => f |= flags::EQSL_V,
        _ => {}
    }
    f
}

impl LogIndex {
    /// Pusty indeks dziennika.
    #[must_use]
    pub fn empty(journal_id: &str) -> Self {
        Self(Arc::new(State {
            journal_id: Arc::from(journal_id),
            blocks: Vec::new(),
            len: 0,
            revision: 0,
            interners: Arc::new(Interners::default()),
            invalid: Arc::new(BTreeMap::new()),
        }))
    }

    /// Buduje indeks strumieniowo z bazy (wąski odczyt, bez `Vec<QsoRecord>`).
    pub fn build(db: &LogDatabase, journal_id: &str) -> Result<Self, IndexError> {
        Self::build_cancellable(db, journal_id, &|| false)
            .map(|built| built.unwrap_or_else(|| Self::empty(journal_id)))
    }

    /// Jak [`Self::build`], ale `cancel` jest sprawdzane co [`CANCEL_CHECK_ROWS`] wierszy;
    /// `Ok(None)` = przerwano (np. nowsza generacja albo wstrzymanie bazy przed zamianą pliku).
    pub fn build_cancellable(
        db: &LogDatabase,
        journal_id: &str,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, IndexError> {
        let mut index = Self::empty(journal_id);
        let state = Arc::make_mut(&mut index.0);
        let mut block: Vec<IndexEntry> = Vec::with_capacity(BLOCK);
        let mut invalid = BTreeMap::new();
        let mut failure: Option<IndexError> = None;
        let mut cancelled = false;
        db.for_each_index_row(journal_id, |row| match entry_of(&state.interners, &row) {
            Ok(_) if state.len.is_multiple_of(CANCEL_CHECK_ROWS) && cancel() => {
                cancelled = true;
                Err(rusqlite::Error::InvalidQuery)
            }
            Ok(entry) => {
                if entry.chrono_utc == NO_CHRONO {
                    invalid.insert(entry.id, raw_time(&row));
                }
                state.interners.call.add_count(entry.call, 1);
                block.push(entry);
                if block.len() == BLOCK {
                    state.blocks.push(Arc::new(std::mem::replace(
                        &mut block,
                        Vec::with_capacity(BLOCK),
                    )));
                }
                state.len += 1;
                Ok(())
            }
            Err(e) => {
                failure = Some(e);
                Err(rusqlite::Error::InvalidQuery)
            }
        })
        .or_else(|e| {
            if cancelled {
                Ok(())
            } else {
                Err(failure.take().unwrap_or(IndexError::Sqlite(e)))
            }
        })?;
        if cancelled || cancel() {
            return Ok(None);
        }
        if !block.is_empty() {
            block.shrink_to_fit();
            state.blocks.push(Arc::new(block));
        }
        state.invalid = Arc::new(invalid);
        Ok(Some(index))
    }

    /// Buduje indeks przez pulę RO `DbHandle` (wątek systemowy, np. worker startu).
    pub fn load(
        handle: &crate::core::database::DbHandle,
        journal_id: &str,
    ) -> Result<Self, IndexError> {
        let journal = journal_id.to_string();
        handle
            .read_blocking(move |db| Ok(Self::build(db, &journal)))
            .map_err(|e| IndexError::Handle(e.to_string()))?
    }

    /// Dziennik indeksu.
    #[must_use]
    pub fn journal_id(&self) -> &str {
        &self.0.journal_id
    }

    /// Liczba wpisów.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len
    }

    /// Czy indeks jest pusty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    /// Rewizja (rośnie z każdą deltą).
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.0.revision
    }

    /// Internery (współdzielone przez migawki).
    #[must_use]
    pub fn interners(&self) -> &Interners {
        &self.0.interners
    }

    /// Czy każdy wpis ma `chrono_utc` (`10B.1b`, pkt 13): wtedy porządek indeksu (malejący
    /// klucz `(chrono_utc, id)`) jest dokładnie domyślnym sortowaniem tabeli po dacie malejąco.
    #[must_use]
    pub fn has_no_invalid_chrono(&self) -> bool {
        self.0.invalid.is_empty()
    }

    /// Surowa data/czas rekordu z `chrono_utc = NULL`.
    #[must_use]
    pub fn raw_time(&self, id: i64) -> Option<&RawTime> {
        self.0.invalid.get(&id)
    }

    /// Wpisy w porządku indeksu.
    pub fn entries(&self) -> impl Iterator<Item = &IndexEntry> {
        self.0.blocks.iter().flat_map(|b| b.iter())
    }

    /// Wpis o pozycji `position` w porządku indeksu.
    #[must_use]
    pub fn entry_at(&self, mut position: usize) -> Option<&IndexEntry> {
        for block in &self.0.blocks {
            if position < block.len() {
                return block.get(position);
            }
            position -= block.len();
        }
        None
    }

    /// Liczba wpisów przed kluczem `(chrono_utc, id)` w porządku indeksu (od najnowszego),
    /// O(log n). Numer chronologiczny istniejącego QSO to `len() - position(key)`.
    #[must_use]
    pub fn position(&self, key: (i64, i64)) -> usize {
        let blocks = &self.0.blocks;
        // Bloki są posortowane malejąco: pierwszy blok, którego ostatni wpis nie jest „większy”.
        let block = blocks.partition_point(|b| b.last().is_some_and(|e| e.order_key() > key));
        let before: usize = blocks[..block].iter().map(|b| b.len()).sum();
        before
            + blocks
                .get(block)
                .map_or(0, |b| b.partition_point(|e| e.order_key() > key))
    }

    /// Numer chronologiczny (najstarsze QSO = 1) rekordu o kluczu `(chrono_utc, id)`, jeśli
    /// jest w indeksie.
    #[must_use]
    pub fn number_of(&self, key: (i64, i64)) -> Option<usize> {
        let position = self.position(key);
        self.entry_at(position)
            .filter(|e| e.order_key() == key)
            .map(|_| self.0.len - position)
    }

    /// Ile QSO ma znak (O(1), stan najnowszej migawki).
    #[must_use]
    pub fn worked_count(&self, callsign: &str) -> u32 {
        self.0
            .interners
            .call
            .lookup(callsign)
            .map_or(0, |id| self.0.interners.call.count(id))
    }

    /// Pamięć wpisów i internerów w bajtach (budżet `≤ 32 MB` przy 500k QSO).
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        let entries: usize = self
            .0
            .blocks
            .iter()
            .map(|b| b.capacity() * std::mem::size_of::<IndexEntry>())
            .sum();
        let i = &self.0.interners;
        entries
            + self.0.blocks.capacity() * std::mem::size_of::<Arc<Vec<IndexEntry>>>()
            + i.call.memory_bytes()
            + i.grid.memory_bytes()
            + i.country.memory_bytes()
            + i.band.memory_bytes()
            + i.mode.memory_bytes()
            + self.0.invalid.len() * 96
    }

    /// Delta po zapisie, edycji albo usunięciu: wąskie wiersze `ids` czytane ponownie z bazy;
    /// `id` nieobecne w dzienniku są usuwane z indeksu. Kopiuje tylko dotknięte bloki.
    pub fn refresh(&mut self, db: &LogDatabase, ids: &[i64]) -> Result<(), IndexError> {
        if ids.is_empty() {
            return Ok(());
        }
        let rows = db.index_rows_by_ids(&self.0.journal_id, ids)?;
        self.apply(ids, &rows)
    }

    /// Delta z gotowych wierszy: usuwa wpisy `ids` (pełny skan), potem wstawia `rows`.
    pub fn apply(&mut self, ids: &[i64], rows: &[IndexRow]) -> Result<(), IndexError> {
        let entries = self.prepare(rows)?;
        let state = Arc::make_mut(&mut self.0);
        remove_by_scan(state, ids);
        finish_apply(state, ids, entries.0, entries.1);
        Ok(())
    }

    /// Delta z kluczami usuwanych wpisów (`v1.5.0` #6c, O1): każdy wpis szukany jest w
    /// O(log n) pod kluczami `(chrono_utc, id)` z [`KeyedRemoval`]; czyste wstawienie nie
    /// usuwa niczego poza ewentualnym duplikatem pod własnym kluczem. Wpis, którego nie ma
    /// tam, gdzie powinien być (`expected`), usuwa awaryjny pełny skan — wynik jest zawsze
    /// identyczny z [`Self::apply`].
    pub fn apply_keyed(
        &mut self,
        removals: &[KeyedRemoval],
        rows: &[IndexRow],
    ) -> Result<(), IndexError> {
        let entries = self.prepare(rows)?;
        let state = Arc::make_mut(&mut self.0);
        let mut fallback = Vec::new();
        for removal in removals {
            let mut removed = false;
            for chrono in removal.keys.iter().flatten() {
                if remove_at_key(state, (*chrono, removal.id)) {
                    removed = true;
                    break;
                }
            }
            if removal.expected && !removed {
                fallback.push(removal.id);
            }
        }
        if !fallback.is_empty() {
            log::debug!(
                "log index: {} keyed removal(s) fell back to a full scan",
                fallback.len()
            );
            remove_by_scan(state, &fallback);
        }
        let ids: Vec<i64> = removals.iter().map(|r| r.id).collect();
        finish_apply(state, &ids, entries.0, entries.1);
        Ok(())
    }

    /// Wpisy z wierszy (internery) i surowe czasy rekordów bez `chrono_utc`.
    ///
    /// `10B.1a`/`10B.1b` (`B-01`): wiele wierszy tego samego `id` w jednej delcie (np. dwa
    /// `Updated` jednego QSO z raportu LoTW/eQSL) daje jeden wpis — ostatni stan.
    fn prepare(&self, rows: &[IndexRow]) -> Result<PreparedRows, IndexError> {
        let interners = &self.0.interners;
        let mut entries = Vec::with_capacity(rows.len());
        let mut raw = Vec::new();
        let mut seen = HashSet::with_capacity(rows.len());
        let last_rows: Vec<&IndexRow> = {
            let mut kept: Vec<&IndexRow> =
                rows.iter().rev().filter(|r| seen.insert(r.id)).collect();
            kept.reverse();
            kept
        };
        for row in last_rows {
            let entry = entry_of(interners, row)?;
            if entry.chrono_utc == NO_CHRONO {
                raw.push((entry.id, raw_time(row)));
            }
            entries.push(entry);
        }
        Ok((entries, raw))
    }
}

type PreparedRows = (Vec<IndexEntry>, Vec<(i64, RawTime)>);

/// Usunięcie wskazane kluczem (`v1.5.0` #6c): `keys` — `chrono_utc` sprzed zmiany i po niej
/// ([`NO_CHRONO`] dla `NULL`); `expected` — wpis powinien być w indeksie (rekord sprzed
/// zmiany należał do dziennika indeksu), więc jego brak pod kluczem uruchamia pełny skan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyedRemoval {
    pub id: i64,
    pub keys: [Option<i64>; 2],
    pub expected: bool,
}

/// Usuwa wpis o dokładnym kluczu `(chrono_utc, id)` (O(log n)); `false` = brak.
fn remove_at_key(state: &mut State, key: (i64, i64)) -> bool {
    let blocks = &mut state.blocks;
    let at = blocks.partition_point(|b| b.last().is_some_and(|e| e.order_key() > key));
    let Some(block) = blocks.get(at) else {
        return false;
    };
    let position = block.partition_point(|e| e.order_key() > key);
    if block.get(position).is_none_or(|e| e.order_key() != key) {
        return false;
    }
    let block = Arc::make_mut(&mut blocks[at]);
    let entry = block.remove(position);
    state.interners.call.add_count(entry.call, -1);
    if block.is_empty() {
        blocks.remove(at);
    }
    true
}

/// Usuwa wpisy `ids` jednym przejściem; kopiowane są tylko bloki zawierające któreś `id`.
fn remove_by_scan(state: &mut State, ids: &[i64]) {
    if ids.is_empty() {
        return;
    }
    let interners = Arc::clone(&state.interners);
    let wanted: HashSet<i64> = ids.iter().copied().collect();
    for block in &mut state.blocks {
        if block.iter().any(|e| wanted.contains(&e.id)) {
            let block = Arc::make_mut(block);
            block.retain(|e| {
                let remove = wanted.contains(&e.id);
                if remove {
                    interners.call.add_count(e.call, -1);
                }
                !remove
            });
        }
    }
    state.blocks.retain(|b| !b.is_empty());
}

/// Mapa surowych czasów, wstawienie nowych wpisów, długość i rewizja.
fn finish_apply(
    state: &mut State,
    ids: &[i64],
    entries: Vec<IndexEntry>,
    raw: Vec<(i64, RawTime)>,
) {
    if ids.iter().any(|id| state.invalid.contains_key(id)) || !raw.is_empty() {
        let invalid = Arc::make_mut(&mut state.invalid);
        for id in ids {
            invalid.remove(id);
        }
        invalid.extend(raw);
    }
    let interners = Arc::clone(&state.interners);
    for entry in entries {
        interners.call.add_count(entry.call, 1);
        insert_sorted(&mut state.blocks, entry);
    }
    state.len = state.blocks.iter().map(|b| b.len()).sum();
    state.revision += 1;
}

fn raw_time(row: &IndexRow) -> RawTime {
    RawTime {
        qso_date: row.qso_date.clone(),
        time_on: row.time_on.clone(),
    }
}

fn entry_of(interners: &Interners, row: &IndexRow) -> Result<IndexEntry, IndexError> {
    let band = interners.band.intern(&row.band)?;
    let mode = interners.mode.intern(&row.mode)?;
    let country = interners
        .country
        .intern(row.country.as_deref().unwrap_or(""))?;
    let dxcc = match row.dxcc {
        None => NO_DXCC,
        Some(value) => {
            u16::try_from(value)
                .ok()
                .filter(|v| *v != NO_DXCC)
                .ok_or(InternerOverflow {
                    field: "dxcc",
                    capacity: usize::from(NO_DXCC),
                })?
        }
    };
    Ok(IndexEntry {
        id: row.id,
        chrono_utc: row.chrono_utc.unwrap_or(NO_CHRONO),
        call: interners.call.intern(&row.callsign)?,
        grid: interners
            .grid
            .intern(row.gridsquare.as_deref().unwrap_or(""))?,
        dxcc,
        country: u16::try_from(country).unwrap_or(u16::MAX),
        band: u8::try_from(band).unwrap_or(u8::MAX),
        mode: u8::try_from(mode).unwrap_or(u8::MAX),
        cqz: row.cqz.map_or(0, |z| u8::try_from(z).unwrap_or(u8::MAX)),
        flags: flags_of(row),
    })
}

/// Wstawia wpis w porządku indeksu (malejący `order_key`), dzieląc za duży blok.
fn insert_sorted(blocks: &mut Vec<Arc<Vec<IndexEntry>>>, entry: IndexEntry) {
    let key = entry.order_key();
    // Pierwszy blok, którego ostatni wpis jest „mniejszy” od nowego (wpis trafia przed niego).
    let target = blocks
        .iter()
        .position(|b| b.last().is_some_and(|last| last.order_key() < key));
    let index = if let Some(i) = target {
        i
    } else {
        if blocks.last().is_none_or(|b| b.len() >= BLOCK) {
            blocks.push(Arc::new(Vec::with_capacity(BLOCK)));
        }
        blocks.len() - 1
    };
    let block = Arc::make_mut(&mut blocks[index]);
    let position = block.partition_point(|e| e.order_key() > key);
    block.insert(position, entry);
    if block.len() > MAX_BLOCK {
        let tail = block.split_off(block.len() / 2);
        blocks.insert(index + 1, Arc::new(tail));
    }
}

#[cfg(test)]
mod tests;
