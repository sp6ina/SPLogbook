// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ocena spotu względem dziennika (`v1.6.0` #1, `1C.1`): czy stacja jest potrzebna i dlaczego.
//!
//! Czysta logika — bez GUI, sieci, bazy i zegara:
//!
//! * [`NeedSnapshot`] to stan jednego dziennika: liczniki DXCC z `agg_journal_slot` (kraj,
//!   pasmo, klasa emisji) i zrobione stacje; [`NeedSnapshot::apply`] nakłada zmianę rekordu, z
//!   wynikiem identycznym z wczytaniem od zera;
//! * [`assess`] zwraca status i powód ([`NeedReason`]) — osobno stan kraju, pasma, klasy emisji
//!   i slotu. Teksty dla użytkownika powstają w GUI.
//!
//! Emisje są liczone klasami CW / fonia / cyfrowe ([`mode_class`]): dyplom DXCC ma jeden wariant
//! Digital, więc FT4 po FT8 albo USB po SSB nie jest nową emisją.

use crate::core::awards::views::{MODE_CLASSES, SlotStatus, merge, mode_class};
use crate::core::awards::{Counters, Sponsor};
use crate::core::database::award_slots::NeededSlot;
use crate::core::database::delta::QsoChange;
use crate::core::qso::QsoRecord;
use std::collections::{BTreeMap, HashMap};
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

/// Odejmuje licznik jednego rekordu; `None`, gdy rekordu nie było w sumie.
fn subtract(from: &Counters, other: &Counters) -> Option<Counters> {
    Some(Counters {
        worked: from.worked.checked_sub(other.worked)?,
        paper: from.paper.checked_sub(other.paper)?,
        lotw: from.lotw.checked_sub(other.lotw)?,
        eqsl: from.eqsl.checked_sub(other.eqsl)?,
    })
}

/// Liczniki `[klasa emisji]`.
type Cells = [Counters; MODE_CLASSES];

fn is_empty(cells: &Cells) -> bool {
    cells.iter().all(|c| *c == Counters::default())
}

fn band_key(band: &str) -> String {
    band.trim().to_ascii_lowercase()
}

/// Liczniki kraju: łącznie i dla każdego pasma. Pasmo bez QSO nie ma wpisu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EntitySlots {
    modes: Cells,
    bands: BTreeMap<String, Cells>,
}

impl EntitySlots {
    fn band(&self, band: &str) -> Cells {
        self.bands.get(&band_key(band)).copied().unwrap_or_default()
    }
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.trim().to_uppercase().hash(&mut hasher);
    hasher.finish()
}

/// Skrót stacji: znak + pasmo + emisja, bez względu na wielkość liter.
#[must_use]
pub fn station_key(call: &str, band: &str, mode: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    (text_hash(call), text_hash(band), text_hash(mode)).hash(&mut hasher);
    hasher.finish()
}

/// Zrobione stacje z liczbą QSO każdej: usunięcie jednego z dwóch takich samych QSO nie kasuje
/// stacji.
///
/// Wczytany dziennik to posortowane 64-bitowe skróty (8 B na QSO, z powtórzeniami), a późniejsze
/// zmiany to mała mapa różnic. Zbieżność skrótów (rząd 10⁻⁸ przy 500 tys. QSO) dałaby najwyżej
/// odznakę „zrobiona” zamiast „bez potwierdzenia”.
#[derive(Debug, Clone, Default)]
pub struct WorkedStations {
    loaded: Vec<u64>,
    changes: HashMap<u64, i64>,
}

impl WorkedStations {
    /// Stacje ze skrótów wszystkich QSO dziennika ([`station_key`]).
    #[must_use]
    pub fn from_keys(mut keys: Vec<u64>) -> Self {
        keys.sort_unstable();
        keys.shrink_to_fit();
        Self {
            loaded: keys,
            changes: HashMap::new(),
        }
    }

    fn count(&self, key: u64) -> i64 {
        let start = self.loaded.partition_point(|k| *k < key);
        let same = self.loaded[start..].partition_point(|k| *k == key);
        i64::try_from(same).unwrap_or(i64::MAX) + self.changes.get(&key).copied().unwrap_or(0)
    }

    fn change(&mut self, key: u64, by: i64) {
        let change = self.changes.entry(key).or_insert(0);
        *change += by;
        if *change == 0 {
            self.changes.remove(&key);
        }
    }

    /// Czy stacja jest w dzienniku na tym paśmie i tą emisją.
    #[must_use]
    pub fn contains(&self, call: &str, band: &str, mode: &str) -> bool {
        self.count(station_key(call, band, mode)) > 0
    }
}

/// Migawka „needed” jednego dziennika.
#[derive(Debug, Clone)]
pub struct NeedSnapshot {
    journal_id: String,
    entities: HashMap<u32, EntitySlots>,
    stations: WorkedStations,
}

/// Zmiana nie pasuje do migawki (usuwany rekord nie był w niej policzony) — trzeba ją wczytać
/// od nowa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotMismatch;

impl NeedSnapshot {
    /// Migawka z liczników DXCC dziennika i zrobionych stacji.
    #[must_use]
    pub fn new(journal_id: &str, slots: &[NeededSlot], stations: WorkedStations) -> Self {
        let mut snapshot = Self {
            journal_id: journal_id.to_string(),
            entities: HashMap::new(),
            stations,
        };
        for slot in slots {
            snapshot.add_slot(slot.dxcc, &slot.band, &slot.mode, &slot.counters);
        }
        snapshot
    }

    /// Dziennik migawki.
    #[must_use]
    pub fn journal_id(&self) -> &str {
        &self.journal_id
    }

    fn add_slot(&mut self, dxcc: u32, band: &str, mode: &str, counters: &Counters) {
        if dxcc == 0 {
            return;
        }
        let class = mode_class(mode);
        let entity = self.entities.entry(dxcc).or_default();
        merge(&mut entity.modes[class], counters);
        merge(
            &mut entity.bands.entry(band_key(band)).or_default()[class],
            counters,
        );
    }

    fn remove_slot(
        &mut self,
        dxcc: u32,
        band: &str,
        mode: &str,
        counters: &Counters,
    ) -> Result<(), SnapshotMismatch> {
        if dxcc == 0 {
            return Ok(());
        }
        let (class, band) = (mode_class(mode), band_key(band));
        let entity = self.entities.get_mut(&dxcc).ok_or(SnapshotMismatch)?;
        let cells = entity.bands.get_mut(&band).ok_or(SnapshotMismatch)?;
        cells[class] = subtract(&cells[class], counters).ok_or(SnapshotMismatch)?;
        if is_empty(cells) {
            entity.bands.remove(&band);
        }
        entity.modes[class] = subtract(&entity.modes[class], counters).ok_or(SnapshotMismatch)?;
        if is_empty(&entity.modes) {
            self.entities.remove(&dxcc);
        }
        Ok(())
    }

    /// Nakłada zatwierdzoną zmianę rekordu. `Ok(false)` — zmiana nie dotyczy tego dziennika. Po
    /// błędzie migawka jest częściowo zmieniona i nie nadaje się do użycia.
    pub fn apply(&mut self, change: &QsoChange) -> Result<bool, SnapshotMismatch> {
        let journal = self.journal_id.clone();
        let mine = |q: &&QsoRecord| q.journal_id.as_deref().unwrap_or("DEFAULT") == journal;
        let (before, after) = (change.before().filter(mine), change.after().filter(mine));
        if let Some(q) = before {
            let key = station_key(&q.callsign, &q.band, &q.mode);
            if self.stations.count(key) < 1 {
                return Err(SnapshotMismatch);
            }
            self.stations.change(key, -1);
            if let Some(dxcc) = q.dxcc {
                self.remove_slot(dxcc, &q.band, &q.mode, &counters_of(q))?;
            }
        }
        if let Some(q) = after {
            self.stations
                .change(station_key(&q.callsign, &q.band, &q.mode), 1);
            if let Some(dxcc) = q.dxcc {
                self.add_slot(dxcc, &q.band, &q.mode, &counters_of(q));
            }
        }
        Ok(before.is_some() || after.is_some())
    }
}

/// Migawki są równe, gdy mają te same liczniki i te same stacje z tą samą liczbą QSO, bez
/// względu na to, czy powstały z wczytania, czy ze zmian.
impl PartialEq for NeedSnapshot {
    fn eq(&self, other: &Self) -> bool {
        let same_stations = |a: &WorkedStations, b: &WorkedStations| {
            a.loaded
                .iter()
                .chain(a.changes.keys())
                .all(|key| a.count(*key) == b.count(*key))
        };
        self.journal_id == other.journal_id
            && self.entities == other.entities
            && same_stations(&self.stations, &other.stations)
            && same_stations(&other.stations, &self.stations)
    }
}

/// Licznik jednego rekordu, jak triggery `agg_slot_*`: potwierdza dokładnie `Y`.
fn counters_of(q: &QsoRecord) -> Counters {
    Counters {
        worked: 1,
        paper: u32::from(q.qsl_rcvd == "Y"),
        lotw: u32::from(q.lotw_qsl_rcvd == "Y"),
        eqsl: u32::from(q.eqsl_qsl_rcvd == "Y"),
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
