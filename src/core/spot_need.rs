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
use crate::core::qso::{QsoRecord, station_mode};
use crate::core::worked_squares::{WorkedSquares, counters_of};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Status spotu, od najważniejszego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

impl SpotNeed {
    /// Wszystkie statusy w kolejności legendy.
    pub const ALL: [Self; 7] = [
        Self::Atno,
        Self::NewBand,
        Self::NewMode,
        Self::NewSlot,
        Self::Unconfirmed,
        Self::Worked,
        Self::Standard,
    ];
}

/// Które potwierdzenie liczy się w ocenie spotów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotConfirmation {
    Lotw,
    Card,
    /// Dowolne potwierdzenie, także eQSL.
    Any,
    /// Karta albo LoTW, bez eQSL (jak DXCC); także wartość nieznana w tej wersji programu.
    #[default]
    #[serde(other)]
    CardOrLotw,
}

impl SpotConfirmation {
    pub const ALL: [Self; 4] = [Self::CardOrLotw, Self::Lotw, Self::Card, Self::Any];

    /// Odpowiadająca polityka potwierdzeń dyplomów.
    #[must_use]
    pub const fn sponsor(self) -> Sponsor {
        match self {
            Self::CardOrLotw => Sponsor::ArrlCq,
            Self::Lotw => Sponsor::Lotw,
            Self::Card => Sponsor::Paper,
            Self::Any => Sponsor::Any,
        }
    }
}

/// Pasma liczone domyślnie jako „nowe pasmo” i „nowy slot”: te, na których ARRL wydaje dyplom
/// DXCC jednego pasma. Łączności z 60 m nie liczą się do dyplomów ARRL.
pub const DEFAULT_COUNTED_BANDS: [&str; 15] = [
    "160m", "80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "2m", "70cm", "23cm",
    "13cm", "3cm",
];

/// Zasady oceny spotu ustawiane przez operatora. ATNO nie ma przełącznika.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NeedRules {
    pub confirmation: SpotConfirmation,
    pub show_new_band: bool,
    pub show_new_mode: bool,
    pub show_new_slot: bool,
    pub show_worked: bool,
    pub show_unconfirmed: bool,
    /// Pasma liczone jako „nowe pasmo” i „nowy slot”.
    pub counted_bands: Vec<String>,
}

impl Default for NeedRules {
    fn default() -> Self {
        Self {
            confirmation: SpotConfirmation::default(),
            show_new_band: true,
            show_new_mode: true,
            show_new_slot: true,
            show_worked: true,
            show_unconfirmed: true,
            counted_bands: DEFAULT_COUNTED_BANDS.map(str::to_string).to_vec(),
        }
    }
}

impl NeedRules {
    /// Czy pasmo liczy się jako „nowe pasmo” i „nowy slot”.
    #[must_use]
    pub fn counts_band(&self, band: &str) -> bool {
        self.counted_bands
            .iter()
            .any(|counted| counted.eq_ignore_ascii_case(band.trim()))
    }

    /// Włącza albo wyłącza liczenie pasma, w kolejności pasm amatorskich.
    pub fn set_band(&mut self, band: &str, counted: bool) {
        let wanted: Vec<String> = crate::core::bandplan::AMATEUR_BANDS
            .iter()
            .map(|known| known.name)
            .filter(|name| {
                if name.eq_ignore_ascii_case(band) {
                    counted
                } else {
                    self.counts_band(name)
                }
            })
            .map(str::to_string)
            .collect();
        self.counted_bands = wanted;
    }
}

/// Powód oceny: stan każdego składnika według polityki potwierdzeń.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeedReason {
    pub entity: SlotStatus,
    /// Kraj na paśmie spotu; `None`, gdy pasmo jest nieznane albo nieliczone.
    pub band: Option<SlotStatus>,
    /// Kraj klasą emisji spotu; `None`, gdy emisja jest nieznana.
    pub mode: Option<SlotStatus>,
    /// Kraj na paśmie i klasą emisji razem; `None`, gdy pasmo albo emisja są nieznane, albo
    /// pasmo jest nieliczone.
    pub slot: Option<SlotStatus>,
    /// Pasmo jest znane, ale operator nie liczy go jako „nowe” ([`NeedRules::counted_bands`]).
    pub band_ignored: bool,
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
    pub const UNKNOWN: Self = Self {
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
pub fn known_band(band: &str) -> Option<&str> {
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

/// Skrót stacji: znak + pasmo + emisja ([`station_mode`]), bez względu na wielkość liter.
#[must_use]
pub fn station_key(call: &str, band: &str, mode: &str, submode: Option<&str>) -> u64 {
    key_of(call, band, text_hash(&station_mode(mode, submode)))
}

fn key_of(call: &str, band: &str, mode: u64) -> u64 {
    let mut hasher = DefaultHasher::new();
    (text_hash(call), text_hash(band), mode).hash(&mut hasher);
    hasher.finish()
}

/// Skrót stacji zapisanego QSO.
#[must_use]
pub fn qso_station_key(q: &QsoRecord) -> u64 {
    station_key(&q.callsign, &q.band, &q.mode, q.submode.as_deref())
}

/// Skróty stacji całego dziennika ([`station_key`]): emisja każdej zapisanej pary (`MODE`,
/// `SUBMODE`) jest liczona raz.
#[derive(Debug, Default)]
pub struct StationKeys {
    keys: Vec<u64>,
    modes: Vec<(String, String, u64)>,
}

impl StationKeys {
    /// Najwięcej zapamiętanych par; dziennik ma ich zwykle kilkanaście.
    const MODES: usize = 64;

    pub fn push(&mut self, call: &str, band: &str, mode: &str, submode: &str) {
        let mut modes = self.modes.iter();
        let known = modes.find(|(known, sub, _)| known == mode && sub == submode);
        let hash = if let Some((_, _, hash)) = known {
            *hash
        } else {
            let hash = text_hash(&station_mode(mode, Some(submode)));
            if self.modes.len() < Self::MODES {
                let pair = (mode.to_string(), submode.to_string(), hash);
                self.modes.push(pair);
            }
            hash
        };
        self.keys.push(key_of(call, band, hash));
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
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
    /// Stacje ze skrótów wszystkich QSO dziennika.
    #[must_use]
    pub fn from_keys(StationKeys { mut keys, .. }: StationKeys) -> Self {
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
        self.count(station_key(call, band, mode, None)) > 0
    }
}

/// Migawka „needed” jednego dziennika.
#[derive(Debug, Clone)]
pub struct NeedSnapshot {
    journal_id: String,
    entities: HashMap<u32, EntitySlots>,
    stations: WorkedStations,
    squares: WorkedSquares,
}

/// Zmiana nie pasuje do migawki (usuwany rekord nie był w niej policzony) — trzeba ją wczytać
/// od nowa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotMismatch;

impl NeedSnapshot {
    /// Migawka z liczników DXCC dziennika, zrobionych stacji i kwadratów.
    #[must_use]
    pub fn new(
        journal_id: &str,
        slots: &[NeededSlot],
        stations: WorkedStations,
        squares: WorkedSquares,
    ) -> Self {
        let mut snapshot = Self {
            journal_id: journal_id.to_string(),
            entities: HashMap::new(),
            stations,
            squares,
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

    /// Kwadraty lokatora zrobione na każdym paśmie.
    #[must_use]
    pub const fn squares(&self) -> &WorkedSquares {
        &self.squares
    }

    /// Stan kraju na paśmie osobno dla każdej klasy emisji.
    #[must_use]
    pub fn country_on_band(
        &self,
        dxcc: u32,
        band: &str,
        sponsor: Sponsor,
    ) -> [SlotStatus; MODE_CLASSES] {
        let cells = self.entities.get(&dxcc).map(|slots| slots.band(band));
        cells
            .unwrap_or_default()
            .map(|counters| SlotStatus::of(&counters, sponsor))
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
            let key = qso_station_key(q);
            if self.stations.count(key) < 1 {
                return Err(SnapshotMismatch);
            }
            self.stations.change(key, -1);
            self.squares.remove(
                &q.band,
                q.gridsquare.as_deref().unwrap_or_default(),
                counters_of(q),
            )?;
            if let Some(dxcc) = q.dxcc {
                self.remove_slot(dxcc, &q.band, &q.mode, &counters_of(q))?;
            }
        }
        if let Some(q) = after {
            self.stations.change(qso_station_key(q), 1);
            self.squares.add(
                &q.band,
                q.gridsquare.as_deref().unwrap_or_default(),
                counters_of(q),
            );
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
            && self.squares == other.squares
            && same_stations(&self.stations, &other.stations)
            && same_stations(&other.stations, &self.stations)
    }
}

/// Ocena spotu według zasad `rules`. `None` w miejscu migawki oznacza, że dane dziennika nie są
/// wczytane — brak danych to nie „nowe”, więc wynik jest [`SpotNeed::Standard`].
#[must_use]
pub fn assess(
    snapshot: Option<&NeedSnapshot>,
    spot: &SpotFacts<'_>,
    rules: &NeedRules,
) -> SpotAssessment {
    let (Some(snapshot), Some(dxcc)) = (snapshot, spot.dxcc.filter(|d| *d > 0)) else {
        return SpotAssessment::UNKNOWN;
    };
    let empty = EntitySlots::default();
    let entity = snapshot.entities.get(&dxcc).unwrap_or(&empty);
    let band = known_band(spot.band);
    // Na paśmie nieliczonym zostają kraj i emisja; „ta sama stacja” dalej z prawdziwego pasma.
    let counted = band.filter(|band| rules.counts_band(band));
    let cells = counted.map(|band| entity.band(band));
    let sponsor = rules.confirmation.sponsor();
    let status = |counters: &Counters| SlotStatus::of(counters, sponsor);
    let class = spot.mode.map(mode_class);
    let reason = NeedReason {
        entity: status(&sum(&entity.modes)),
        band: cells.map(|cells| status(&sum(&cells))),
        mode: class.map(|c| status(&entity.modes[c])),
        slot: cells.zip(class).map(|(cells, c)| status(&cells[c])),
        band_ignored: band.is_some() && counted.is_none(),
        station_worked: band
            .zip(spot.mode)
            .is_some_and(|(band, mode)| snapshot.stations.contains(spot.call, band, mode)),
    };
    SpotAssessment {
        need: need_of(reason, rules),
        reason: Some(reason),
    }
}

/// Pierwszy pasujący status, którego operator nie wyłączył.
fn need_of(reason: NeedReason, rules: &NeedRules) -> SpotNeed {
    let needed = Some(SlotStatus::Needed);
    if reason.entity == SlotStatus::Needed {
        SpotNeed::Atno
    } else if rules.show_new_band && reason.band == needed {
        SpotNeed::NewBand
    } else if rules.show_new_mode && reason.mode == needed {
        SpotNeed::NewMode
    } else if rules.show_new_slot && reason.slot == needed {
        SpotNeed::NewSlot
    } else if rules.show_worked && reason.station_worked {
        SpotNeed::Worked
    } else if rules.show_unconfirmed
        && [Some(reason.entity), reason.band, reason.mode].contains(&Some(SlotStatus::Worked))
    {
        // Slot bez potwierdzenia nie wystarcza: nie ma odpowiednika „nowego slotu”.
        SpotNeed::Unconfirmed
    } else {
        SpotNeed::Standard
    }
}

#[cfg(test)]
#[path = "spot_need_tests.rs"]
mod tests;
