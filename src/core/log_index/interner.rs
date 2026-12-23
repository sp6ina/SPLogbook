// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Interner napisów `LogIndex` (O4): tylko dopisywanie, identyfikatory stałe przez cały czas
//! życia indeksu, tekst w jednej arenie (bez osobnej alokacji na napis), rangi sortowania
//! przeliczane leniwie po każdym dopisaniu i liczniki wystąpień (np. „worked before” w O(1)).

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{PoisonError, RwLock};

const NO_NEXT: u32 = u32::MAX;
/// Najwięcej napisów czytanych pod jedną blokadą w [`Interner::map_values`].
const MAP_CHUNK: usize = 4096;

/// Przekroczono pojemność identyfikatora (np. ponad 256 różnych pasm w polu `u8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InternerOverflow {
    pub field: &'static str,
    pub capacity: usize,
}

impl std::fmt::Display for InternerOverflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "log index: more than {} distinct values of `{}`",
            self.capacity, self.field
        )
    }
}

impl std::error::Error for InternerOverflow {}

#[derive(Default)]
struct Data {
    /// Wszystkie napisy jeden za drugim.
    text: String,
    /// Koniec napisu `id` w `text` (początek = koniec poprzedniego).
    ends: Vec<u32>,
    /// Hasz → pierwszy `id`; kolizje w łańcuchu `next`.
    heads: HashMap<u64, u32>,
    next: Vec<u32>,
    /// Liczba wpisów indeksu z danym `id`.
    counts: Vec<u32>,
    /// Ranga `id` w porządku bajtowym napisów (jak `cmp` na `&str`) i długość, dla której
    /// została policzona — dopisanie wartości unieważnia rangi.
    ranks: Vec<u32>,
    ranked_len: usize,
}

impl Data {
    fn get(&self, id: u32) -> &str {
        let id = id as usize;
        let start = if id == 0 {
            0
        } else {
            self.ends[id - 1] as usize
        };
        &self.text[start..self.ends[id] as usize]
    }

    fn find(&self, hash: u64, value: &str) -> Option<u32> {
        let mut cursor = *self.heads.get(&hash)?;
        while cursor != NO_NEXT {
            if self.get(cursor) == value {
                return Some(cursor);
            }
            cursor = self.next[cursor as usize];
        }
        None
    }
}

fn hash_of(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Interner jednej kolumny (znak, lokator, kraj, pasmo albo emisja).
pub struct Interner {
    field: &'static str,
    capacity: usize,
    data: RwLock<Data>,
}

impl std::fmt::Debug for Interner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interner")
            .field("field", &self.field)
            .field("capacity", &self.capacity)
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl Interner {
    /// Interner o pojemności `capacity` identyfikatorów.
    #[must_use]
    pub fn new(field: &'static str, capacity: usize) -> Self {
        Self {
            field,
            capacity,
            data: RwLock::new(Data::default()),
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Data> {
        self.data.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Data> {
        self.data.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Identyfikator napisu, dopisany przy pierwszym wystąpieniu.
    pub fn intern(&self, value: &str) -> Result<u32, InternerOverflow> {
        let hash = hash_of(value);
        if let Some(id) = self.read().find(hash, value) {
            return Ok(id);
        }
        let mut data = self.write();
        if let Some(id) = data.find(hash, value) {
            return Ok(id);
        }
        let id = data.ends.len();
        let overflow = InternerOverflow {
            field: self.field,
            capacity: self.capacity,
        };
        if id >= self.capacity {
            return Err(overflow);
        }
        let end = data.text.len() + value.len();
        let end = u32::try_from(end).map_err(|_| overflow)?;
        let id = u32::try_from(id).map_err(|_| overflow)?;
        data.text.push_str(value);
        data.ends.push(end);
        let previous = data.heads.insert(hash, id).unwrap_or(NO_NEXT);
        data.next.push(previous);
        data.counts.push(0);
        Ok(id)
    }

    /// Identyfikator istniejącego napisu (bez dopisywania).
    #[must_use]
    pub fn lookup(&self, value: &str) -> Option<u32> {
        self.read().find(hash_of(value), value)
    }

    /// Liczba różnych wartości.
    #[must_use]
    pub fn len(&self) -> usize {
        self.read().ends.len()
    }

    /// Czy interner jest pusty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Napis o danym identyfikatorze.
    #[must_use]
    pub fn value(&self, id: u32) -> String {
        self.read().get(id).to_string()
    }

    /// Maska identyfikatorów spełniających warunek (jedno przejście po unikalnych napisach).
    #[must_use]
    pub fn matching(&self, predicate: impl Fn(&str) -> bool) -> Vec<bool> {
        let data = self.read();
        (0..data.ends.len())
            .map(|id| predicate(data.get(id as u32)))
            .collect()
    }

    /// Wynik `f` dla każdego napisu, w kolejności identyfikatorów. Blokada odczytu trwa najwyżej
    /// [`MAP_CHUNK`] napisów, więc przejście w tle nie wstrzymuje dopisywania w wątku UI.
    #[must_use]
    pub fn map_values<T>(&self, f: impl Fn(&str) -> T) -> Vec<T> {
        let mut values = Vec::with_capacity(self.len());
        loop {
            let data = self.read();
            let end = data.ends.len().min(values.len() + MAP_CHUNK);
            if values.len() == end {
                return values;
            }
            for id in values.len()..end {
                values.push(f(data.get(id as u32)));
            }
        }
    }

    /// Rangi w porządku bajtowym napisów; po dopisaniu nowych wartości przeliczane od nowa,
    /// więc sortowanie po delcie daje ten sam porządek co pełna przebudowa.
    #[must_use]
    pub fn ranks(&self) -> Vec<u32> {
        {
            let data = self.read();
            if data.ranked_len == data.ends.len() {
                return data.ranks.clone();
            }
        }
        let mut data = self.write();
        let len = data.ends.len();
        if data.ranked_len != len {
            let mut order: Vec<u32> = (0..len as u32).collect();
            order.sort_by(|a, b| data.get(*a).cmp(data.get(*b)));
            let mut ranks = vec![0u32; len];
            let mut rank = 0u32;
            for (position, id) in order.iter().enumerate() {
                if position > 0 && data.get(order[position - 1]) != data.get(*id) {
                    rank += 1;
                }
                ranks[*id as usize] = rank;
            }
            data.ranks = ranks;
            data.ranked_len = len;
        }
        data.ranks.clone()
    }

    /// Ile wpisów indeksu ma dany identyfikator (np. QSO ze znakiem).
    #[must_use]
    pub fn count(&self, id: u32) -> u32 {
        self.read().counts.get(id as usize).copied().unwrap_or(0)
    }

    pub(crate) fn add_count(&self, id: u32, delta: i32) {
        let mut data = self.write();
        if let Some(count) = data.counts.get_mut(id as usize) {
            *count = count.saturating_add_signed(delta);
        }
    }

    /// Przybliżona pamięć internera w bajtach (arena, przesunięcia, tablica haszy, liczniki).
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        let data = self.read();
        data.text.capacity()
            + data.ends.capacity() * 4
            + data.next.capacity() * 4
            + data.counts.capacity() * 4
            + data.ranks.capacity() * 4
            + data.heads.capacity() * (8 + 4 + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Przejście porcjami zwraca każdą wartość raz, w kolejności identyfikatorów.
    #[test]
    fn v160_map_values_covers_every_chunk_in_id_order() {
        for count in [0, 1, MAP_CHUNK, 2 * MAP_CHUNK + 3] {
            let interner = Interner::new("call", usize::MAX);
            for n in 0..count {
                interner.intern(&format!("N{n}")).unwrap();
            }
            let expected: Vec<String> = (0..count).map(|n| format!("N{n}")).collect();
            assert_eq!(interner.map_values(str::to_string), expected);
        }
    }
}
