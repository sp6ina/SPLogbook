// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ocena spotu względem dziennika (`v1.6.0` #1, `1C.1`): czy stacja jest potrzebna i dlaczego.
//!
//! Czysta logika — bez GUI, sieci, bazy i zegara:
//!
//! * [`NeedSnapshot`] to niezmienna migawka jednego dziennika: liczniki DXCC z
//!   `agg_journal_slot` (kraj, pasmo, klasa emisji) i zrobione stacje z `LogIndex`;
//! * [`assess`] zwraca status i powód ([`NeedReason`]) — osobno stan kraju, pasma, klasy emisji
//!   i slotu. Teksty dla użytkownika powstają w GUI.
//!
//! Emisje są liczone klasami CW / fonia / cyfrowe ([`mode_class`]): dyplom DXCC ma jeden wariant
//! Digital, więc FT4 po FT8 albo USB po SSB nie jest nową emisją.

use crate::core::awards::views::{MODE_CLASSES, SlotStatus, merge, mode_class};
use crate::core::awards::{Counters, Sponsor};
use crate::core::database::award_slots::NeededSlot;
use crate::core::log_index::{CANCEL_CHECK_ROWS, LogIndex};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Status spotu, od najważniejszego.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotNeed {
    /// Kraj jeszcze nigdy niezrobiony.
    Atno,
    /// Kraj zrobiony, ale nie na tym paśmie.
    NewBand,
    /// Kraj zrobiony, ale nie tą klasą emisji.
    NewMode,
    /// Kraj zrobiony na tym paśmie i tą klasą emisji osobno, ale nie razem.
    NewSlot,
    /// Ta sama stacja jest w dzienniku na tym paśmie i tą emisją.
    Worked,
    /// Wszystko zrobione, ale brak potwierdzenia kraju, kraju na paśmie albo klasą emisji.
    Unconfirmed,
    /// Nic nowego, nieznany kraj albo brak danych dziennika.
    Standard,
}

/// Powód oceny: stan każdego składnika według polityki potwierdzeń.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeedReason {
    pub entity: SlotStatus,
    /// Kraj na paśmie spotu; `None`, gdy pasmo jest nieznane.
    pub band: Option<SlotStatus>,
    /// Kraj klasą emisji spotu; `None`, gdy emisja jest nieznana.
    pub mode: Option<SlotStatus>,
    /// Kraj na paśmie i klasą emisji razem; `None`, gdy pasmo albo emisja są nieznane.
    pub slot: Option<SlotStatus>,
    /// Ta sama stacja na tym paśmie i tą emisją.
    pub station_worked: bool,
}

/// Wynik oceny. Bez powodu, gdy nie ma czego oceniać (nieznany kraj, brak migawki).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotAssessment {
    pub need: SpotNeed,
    pub reason: Option<NeedReason>,
}

impl SpotAssessment {
    const UNKNOWN: Self = Self {
        need: SpotNeed::Standard,
        reason: None,
    };
}

/// Dane spotu potrzebne do oceny.
#[derive(Debug, Clone, Copy)]
pub struct SpotFacts<'a> {
    pub call: &'a str,
    /// Numer DXCC z bazy prefiksów; `None` i `0` to brak kraju.
    pub dxcc: Option<u32>,
    /// Pasmo spotu; `OTHER` (poza pasmami amatorskimi) i puste są nieznane — wtedy liczą się
    /// tylko kraj i emisja.
    pub band: &'a str,
    /// Emisja spotu; `None`, gdy nieznana — wtedy liczą się tylko kraj i pasmo.
    pub mode: Option<&'a str>,
}

/// Pasmo spotu albo `None`, gdy nieznane ([`crate::cluster::telnet::band_for_freq_khz`] daje
/// `OTHER` dla częstotliwości spoza pasm).
fn known_band(band: &str) -> Option<&str> {
    let band = band.trim();
    (!band.is_empty() && !band.eq_ignore_ascii_case("OTHER")).then_some(band)
}

fn sum(counters: &[Counters]) -> Counters {
    let mut total = Counters::default();
    for c in counters {
        merge(&mut total, c);
    }
    total
}

/// Liczniki kraju: `[klasa emisji]` dla każdego pasma i łącznie.
#[derive(Debug, Clone, Default)]
struct EntitySlots {
    modes: [Counters; MODE_CLASSES],
    bands: Vec<(String, [Counters; MODE_CLASSES])>,
}

impl EntitySlots {
    fn band(&self, band: &str) -> [Counters; MODE_CLASSES] {
        let band = band.trim();
        self.bands
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(band))
            .map_or_else(Default::default, |(_, cells)| *cells)
    }
}

/// Zrobione stacje: znak + pasmo + emisja, bez względu na wielkość liter.
///
/// Posortowane 64-bitowe skróty (8 B na kombinację) zamiast napisów: sprawdzenie nie sięga do
/// internerów `LogIndex`, które mają własną blokadę. Zbieżność skrótów (rząd 10⁻⁸ przy 500 tys.
/// QSO) dałaby najwyżej odznakę „zrobiona” zamiast „bez potwierdzenia”.
#[derive(Debug, Clone, Default)]
pub struct WorkedStations {
    keys: Vec<u64>,
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.trim().to_uppercase().hash(&mut hasher);
    hasher.finish()
}

fn station_key(call: u64, band: u64, mode: u64) -> u64 {
    let mut hasher = DefaultHasher::new();
    (call, band, mode).hash(&mut hasher);
    hasher.finish()
}

impl WorkedStations {
    /// Stacje z migawki indeksu; `None` — anulowano.
    #[must_use]
    pub fn from_index(index: &LogIndex, cancel: &dyn Fn() -> bool) -> Option<Self> {
        let interners = index.interners();
        let calls = interners.call.map_values(text_hash);
        let bands = interners.band.map_values(text_hash);
        let modes = interners.mode.map_values(text_hash);
        let mut keys = Vec::with_capacity(index.len());
        for (row, entry) in index.entries().enumerate() {
            if row.is_multiple_of(CANCEL_CHECK_ROWS) && cancel() {
                return None;
            }
            if let (Some(call), Some(band), Some(mode)) = (
                calls.get(entry.call as usize),
                bands.get(usize::from(entry.band)),
                modes.get(usize::from(entry.mode)),
            ) {
                keys.push(station_key(*call, *band, *mode));
            }
        }
        keys.sort_unstable();
        keys.dedup();
        keys.shrink_to_fit();
        Some(Self { keys })
    }

    /// Czy stacja jest w dzienniku na tym paśmie i tą emisją.
    #[must_use]
    pub fn contains(&self, call: &str, band: &str, mode: &str) -> bool {
        let key = station_key(text_hash(call), text_hash(band), text_hash(mode));
        self.keys.binary_search(&key).is_ok()
    }
}

/// Niezmienna migawka „needed” jednego dziennika.
#[derive(Debug, Clone)]
pub struct NeedSnapshot {
    journal_id: String,
    entities: HashMap<u32, EntitySlots>,
    stations: WorkedStations,
}

impl NeedSnapshot {
    /// Migawka z liczników DXCC dziennika i zrobionych stacji.
    #[must_use]
    pub fn new(journal_id: &str, slots: &[NeededSlot], stations: WorkedStations) -> Self {
        let mut entities: HashMap<u32, EntitySlots> = HashMap::new();
        for slot in slots.iter().filter(|s| s.dxcc > 0) {
            let class = mode_class(&slot.mode);
            let entity = entities.entry(slot.dxcc).or_default();
            merge(&mut entity.modes[class], &slot.counters);
            let band = slot.band.trim();
            let position = entity
                .bands
                .iter()
                .position(|(name, _)| name.eq_ignore_ascii_case(band))
                .unwrap_or_else(|| {
                    entity.bands.push((band.to_string(), Default::default()));
                    entity.bands.len() - 1
                });
            merge(&mut entity.bands[position].1[class], &slot.counters);
        }
        Self {
            journal_id: journal_id.to_string(),
            entities,
            stations,
        }
    }

    /// Dziennik migawki.
    #[must_use]
    pub fn journal_id(&self) -> &str {
        &self.journal_id
    }
}

/// Ocena spotu. `sponsor` to polityka potwierdzeń; `None` w miejscu migawki oznacza, że dane
/// dziennika nie są wczytane — brak danych to nie „nowe”, więc wynik jest [`SpotNeed::Standard`].
#[must_use]
pub fn assess(
    snapshot: Option<&NeedSnapshot>,
    spot: &SpotFacts<'_>,
    sponsor: Sponsor,
) -> SpotAssessment {
    let (Some(snapshot), Some(dxcc)) = (snapshot, spot.dxcc.filter(|d| *d > 0)) else {
        return SpotAssessment::UNKNOWN;
    };
    let empty = EntitySlots::default();
    let entity = snapshot.entities.get(&dxcc).unwrap_or(&empty);
    let band = known_band(spot.band);
    let cells = band.map(|band| entity.band(band));
    let status = |counters: &Counters| SlotStatus::of(counters, sponsor);
    let class = spot.mode.map(mode_class);
    let reason = NeedReason {
        entity: status(&sum(&entity.modes)),
        band: cells.map(|cells| status(&sum(&cells))),
        mode: class.map(|c| status(&entity.modes[c])),
        slot: cells.zip(class).map(|(cells, c)| status(&cells[c])),
        station_worked: band
            .zip(spot.mode)
            .is_some_and(|(band, mode)| snapshot.stations.contains(spot.call, band, mode)),
    };
    SpotAssessment {
        need: need_of(reason),
        reason: Some(reason),
    }
}

fn need_of(reason: NeedReason) -> SpotNeed {
    if reason.entity == SlotStatus::Needed {
        SpotNeed::Atno
    } else if reason.band == Some(SlotStatus::Needed) {
        SpotNeed::NewBand
    } else if reason.mode == Some(SlotStatus::Needed) {
        SpotNeed::NewMode
    } else if reason.slot == Some(SlotStatus::Needed) {
        SpotNeed::NewSlot
    } else if reason.station_worked {
        SpotNeed::Worked
    } else if [Some(reason.entity), reason.band, reason.mode].contains(&Some(SlotStatus::Worked)) {
        // Slot bez potwierdzenia nie wystarcza: nie ma odpowiednika „nowego slotu”.
        SpotNeed::Unconfirmed
    } else {
        SpotNeed::Standard
    }
}

#[cfg(test)]
#[path = "spot_need_tests.rs"]
mod tests;
