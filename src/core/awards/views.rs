// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Widoki dyplomów liczone z `agg_journal_slot` (`v1.5.0` #6, 6B.2, O10–O12): DXCC Challenge,
//! 5BDXCC, 5BWAZ, CQ DX Marathon, macierz encja × pasmo × emisja i rozdział potwierdzeń per
//! sponsor. [`AwardViews::load`] czyta liczniki jednym spójnym odczytem (pula RO `DbHandle`,
//! wątek tła) i liczy wszystkie widoki raz; zmiana sponsora w GUI tylko przelicza status z
//! zachowanych [`Counters`] (bez nowego zapytania).

use super::{Counters, Sponsor};
use crate::core::contest_multipliers::detect_wae_entity;
use crate::core::database::LogDatabase;
use crate::core::database::award_slots::{AWARD_DXCC, AWARD_WAZ, AggSlot};
use crate::core::special_fields::{Dok, dok_kind};
use std::collections::BTreeMap;

/// DXCC Challenge (O10): 10 pasm HF + 6 m, bez 60 m.
pub const CHALLENGE_BANDS: [&str; 10] = [
    "160m", "80m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m",
];

/// 5BDXCC i 5BWAZ: pięć klasycznych pasm.
pub const FIVE_BANDS: [&str; 5] = ["80m", "40m", "20m", "15m", "10m"];

/// Pasma macierzy encja × pasmo × emisja (jak macierz zakładki DXCC).
pub const MATRIX_BANDS: [&str; 14] = [
    "160m", "80m", "60m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m", "4m", "2m", "70cm",
];

/// Klasy emisji macierzy: CW, fonia, emisje cyfrowe.
pub const MODE_CLASSES: usize = 3;

/// Polityki sponsora w kolejności przełącznika GUI: Papier, LoTW, eQSL, ARRL+CQ, Dowolne.
pub const SPONSORS: [Sponsor; 5] = [
    Sponsor::Paper,
    Sponsor::Lotw,
    Sponsor::Eqsl,
    Sponsor::ArrlCq,
    Sponsor::Any,
];

/// Próg 5BDXCC: 100 potwierdzonych encji na każdym z pięciu pasm.
pub const FIVE_BAND_DXCC_TARGET: usize = 100;
/// Próg 5BWAZ: 40 stref × 5 pasm.
pub const FIVE_BAND_WAZ_SLOTS: usize = 200;

/// Klasa emisji: 0 CW, 1 fonia, 2 cyfrowe (wszystko poza CW i fonią). Wstęga i szerokość
/// z radia (`CW-U`, `FM-N`) nie zmieniają klasy.
#[must_use]
pub fn mode_class(mode: &str) -> usize {
    match mode.trim().to_ascii_uppercase().as_str() {
        "CW" | "CW-R" | "CWR" | "CW-REV" | "CW-U" | "CW-L" | "PCW" => 0,
        "SSB" | "USB" | "LSB" | "AM" | "AM-N" | "FM" | "FM-N" | "DV" | "DIGITALVOICE" | "C4FM"
        | "DMR" | "DSTAR" | "FREEDV" => 1,
        _ => 2,
    }
}

/// Pozycja pasma na liście `bands` (bez wielkości liter i białych znaków), `None` poza listą.
#[must_use]
pub fn band_position(bands: &[&str], band: &str) -> Option<usize> {
    let band = band.trim();
    bands.iter().position(|b| b.eq_ignore_ascii_case(band))
}

/// Status slotu według polityki sponsora.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SlotStatus {
    #[default]
    Needed,
    Worked,
    Confirmed,
}

impl SlotStatus {
    /// Status z liczników slotu.
    #[must_use]
    pub fn of(counters: &Counters, sponsor: Sponsor) -> Self {
        if counters.confirmed(sponsor) {
            Self::Confirmed
        } else if counters.worked > 0 {
            Self::Worked
        } else {
            Self::Needed
        }
    }
}

fn add(into: &mut Counters, slot: &AggSlot) {
    into.worked = into.worked.saturating_add(slot.worked);
    into.paper = into.paper.saturating_add(slot.paper);
    into.lotw = into.lotw.saturating_add(slot.lotw);
    into.eqsl = into.eqsl.saturating_add(slot.eqsl);
}

pub(crate) fn merge(into: &mut Counters, other: &Counters) {
    into.worked = into.worked.saturating_add(other.worked);
    into.paper = into.paper.saturating_add(other.paper);
    into.lotw = into.lotw.saturating_add(other.lotw);
    into.eqsl = into.eqsl.saturating_add(other.eqsl);
}

/// Klucz sortowania encji: numerycznie (DXCC, strefy), potem tekstowo.
fn entity_order(entity: &str) -> (u64, String) {
    (
        entity.trim().parse::<u64>().unwrap_or(u64::MAX),
        entity.to_string(),
    )
}

/// Wiersz siatki encja × pasmo: liczniki zsumowane po emisjach i latach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridRow {
    pub entity: String,
    pub cells: Vec<Counters>,
}

impl GridRow {
    /// Liczniki encji ze wszystkich pasm siatki.
    #[must_use]
    pub fn total(&self) -> Counters {
        let mut total = Counters::default();
        for cell in &self.cells {
            merge(&mut total, cell);
        }
        total
    }
}

/// Siatka encja × pasmo (DXCC Challenge, 5BDXCC, 5BWAZ).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BandGrid {
    pub bands: Vec<&'static str>,
    pub rows: Vec<GridRow>,
}

impl BandGrid {
    /// Siatka ze slotów: wiersz dla każdej encji z QSO na paśmie siatki oraz dla każdej encji z
    /// `universe` (np. strefy 1–40 w 5BWAZ, także bez QSO).
    #[must_use]
    pub fn build(slots: &[AggSlot], bands: &[&'static str], universe: &[String]) -> Self {
        let mut rows: BTreeMap<(u64, String), Vec<Counters>> = BTreeMap::new();
        for entity in universe {
            rows.entry(entity_order(entity))
                .or_insert_with(|| vec![Counters::default(); bands.len()]);
        }
        for slot in slots {
            let Some(column) = band_position(bands, &slot.band) else {
                continue;
            };
            let cells = rows
                .entry(entity_order(&slot.entity))
                .or_insert_with(|| vec![Counters::default(); bands.len()]);
            add(&mut cells[column], slot);
        }
        Self {
            bands: bands.to_vec(),
            rows: rows
                .into_iter()
                .map(|((_, entity), cells)| GridRow { entity, cells })
                .collect(),
        }
    }

    /// Status komórki (wiersz, kolumna pasma).
    #[must_use]
    pub fn status(&self, row: usize, column: usize, sponsor: Sponsor) -> SlotStatus {
        self.rows
            .get(row)
            .and_then(|r| r.cells.get(column))
            .map_or(SlotStatus::Needed, |c| SlotStatus::of(c, sponsor))
    }

    /// Sloty (encja, pasmo): zrobione i potwierdzone.
    #[must_use]
    pub fn slot_totals(&self, sponsor: Sponsor) -> (usize, usize) {
        let cells = self.rows.iter().flat_map(|r| r.cells.iter());
        let worked = cells.clone().filter(|c| c.worked > 0).count();
        let confirmed = cells.filter(|c| c.confirmed(sponsor)).count();
        (worked, confirmed)
    }

    /// Encje na każdym paśmie: (zrobione, potwierdzone).
    #[must_use]
    pub fn band_totals(&self, sponsor: Sponsor) -> Vec<(usize, usize)> {
        (0..self.bands.len())
            .map(|column| {
                let cells = self.rows.iter().filter_map(|r| r.cells.get(column));
                let worked = cells.clone().filter(|c| c.worked > 0).count();
                let confirmed = cells.filter(|c| c.confirmed(sponsor)).count();
                (worked, confirmed)
            })
            .collect()
    }
}

/// Wiersz macierzy encja × pasmo × emisja: `[pasmo][klasa emisji]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityModes {
    pub entity: String,
    pub cells: Vec<[Counters; MODE_CLASSES]>,
}

/// Rozdział potwierdzeń per sponsor: encje zrobione i potwierdzone według każdej polityki
/// z [`SPONSORS`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SponsorBreakdown {
    pub worked: usize,
    pub confirmed: [usize; 5],
}

impl SponsorBreakdown {
    /// Encje ze slotów (wszystkie pasma, emisje i lata).
    #[must_use]
    pub fn of(slots: &[AggSlot]) -> Self {
        let mut entities: BTreeMap<&str, Counters> = BTreeMap::new();
        for slot in slots {
            add(entities.entry(slot.entity.as_str()).or_default(), slot);
        }
        let mut confirmed = [0usize; 5];
        for (i, sponsor) in SPONSORS.iter().enumerate() {
            confirmed[i] = entities.values().filter(|c| c.confirmed(*sponsor)).count();
        }
        Self {
            worked: entities.values().filter(|c| c.worked > 0).count(),
            confirmed,
        }
    }
}

/// CQ DX Marathon dla roku: różne encje DXCC i strefy CQ (tylko „zrobione”).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarathonYear {
    pub year: i64,
    pub dxcc: usize,
    pub waz: usize,
}

impl MarathonYear {
    /// Wynik Marathonu: encje + strefy.
    #[must_use]
    pub const fn score(&self) -> usize {
        self.dxcc + self.waz
    }
}

/// Wszystkie widoki 6B.2 dla dziennika, policzone raz z jednego odczytu liczników.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AwardViews {
    pub challenge: BandGrid,
    pub five_band_dxcc: BandGrid,
    pub five_band_waz: BandGrid,
    pub entity_modes: Vec<EntityModes>,
    pub dxcc_breakdown: SponsorBreakdown,
    pub waz_breakdown: SponsorBreakdown,
    /// Od najnowszego roku.
    pub marathon: Vec<MarathonYear>,
    /// Encje DXCC i strefy CQ zrobione w każdym roku (lista do kliknięcia w Marathonie).
    pub marathon_entities: BTreeMap<i64, MarathonEntities>,
    pub doks: DokViews,
}

/// DOK-i zrobione i potwierdzone na pasmach; specjalne osobno. O dyplomie DLD decyduje DCL,
/// więc to tylko zestawienie dziennika.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DokViews {
    pub regular: BandGrid,
    pub special: BandGrid,
    /// QSO z każdym DOK-iem: pasmo i `id`, od najnowszego.
    pub contacts: BTreeMap<String, Vec<(String, i64)>>,
}

impl DokViews {
    #[must_use]
    pub fn of(contacts: Vec<(AggSlot, i64)>) -> Self {
        let has = |name: &str| {
            contacts
                .iter()
                .any(|(slot, _)| slot.band.trim().eq_ignore_ascii_case(name))
        };
        let bands: Vec<&'static str> = crate::core::bandplan::AMATEUR_BANDS
            .iter()
            .map(|band| band.name)
            .filter(|name| has(name))
            .collect();
        let mut views = Self::default();
        let (mut regular, mut special) = (Vec::new(), Vec::new());
        for (slot, id) in contacts {
            let own = views.contacts.entry(slot.entity.clone()).or_default();
            own.push((slot.band.clone(), id));
            match dok_kind(&slot.entity) {
                Dok::Regular => regular.push(slot),
                Dok::Special | Dok::Unknown => special.push(slot),
            }
        }
        views.regular = BandGrid::build(&regular, &bands, &[]);
        views.special = BandGrid::build(&special, &bands, &[]);
        views
    }
}

/// Encje DXCC i strefy CQ zrobione w roku (posortowane numerycznie).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarathonEntities {
    pub dxcc: Vec<String>,
    pub waz: Vec<String>,
}

fn marathon_entities(dxcc: &[AggSlot], waz: &[AggSlot]) -> BTreeMap<i64, MarathonEntities> {
    type Entities = std::collections::BTreeSet<(u64, String)>;
    let mut years: BTreeMap<i64, (Entities, Entities)> = BTreeMap::new();
    // `B-15`: rok `0` (uszkodzona data) nie jest rokiem Marathonu.
    for slot in dxcc.iter().filter(|s| s.worked > 0 && s.year > 0) {
        years
            .entry(slot.year)
            .or_default()
            .0
            .insert(entity_order(&slot.entity));
    }
    for slot in waz.iter().filter(|s| s.worked > 0 && s.year > 0) {
        years
            .entry(slot.year)
            .or_default()
            .1
            .insert(entity_order(&slot.entity));
    }
    let names = |set: Entities| set.into_iter().map(|(_, entity)| entity).collect();
    years
        .into_iter()
        .map(|(year, (d, w))| {
            (
                year,
                MarathonEntities {
                    dxcc: names(d),
                    waz: names(w),
                },
            )
        })
        .collect()
}

/// Kraje DXCC, których część jest osobną encją Marathonu (lista WAE i „African Italy”):
/// Austria, Włochy, Svalbard, Szkocja i Turcja.
const MARATHON_SPLIT: &str = ",206,248,259,279,390,";

/// Encje Marathonu spoza listy DXCC, tak jak podaje je [`detect_wae_entity`].
const MARATHON_EXTRAS: [&str; 6] = ["4U1V", "GM/S", "IG9", "IT9", "JW/B", "TA1"];

impl AwardViews {
    /// Wydziela w każdym roku encje spoza DXCC, np. Sycylię z Włoch. Kraj zostaje, gdy w tym
    /// roku jest w nim choć jedna stacja spoza wydzielonej części.
    fn split_marathon(&mut self, calls: &[(i64, u32, String)]) {
        let mut parts: BTreeMap<(i64, u32), (bool, std::collections::BTreeSet<&str>)> =
            BTreeMap::new();
        for (year, dxcc, call) in calls {
            let (rest, extras) = parts.entry((*year, *dxcc)).or_default();
            match detect_wae_entity(call) {
                Some(extra) => _ = extras.insert(extra),
                None => *rest = true,
            }
        }
        for ((year, dxcc), (rest, extras)) in parts {
            let Some(lists) = self.marathon_entities.get_mut(&year) else {
                continue;
            };
            if !rest {
                lists.dxcc.retain(|entity| *entity != dxcc.to_string());
            }
            lists.dxcc.extend(extras.into_iter().map(str::to_string));
        }
        for year in &mut self.marathon {
            if let Some(lists) = self.marathon_entities.get(&year.year) {
                year.dxcc = lists.dxcc.len();
            }
        }
    }

    /// Widoki ze slotów DXCC i WAZ oraz wyników Marathonu.
    #[must_use]
    pub fn from_slots(dxcc: &[AggSlot], waz: &[AggSlot], marathon: Vec<MarathonYear>) -> Self {
        let zones: Vec<String> = (1..=40).map(|z: u32| z.to_string()).collect();
        Self {
            challenge: BandGrid::build(dxcc, &CHALLENGE_BANDS, &[]),
            five_band_dxcc: BandGrid::build(dxcc, &FIVE_BANDS, &[]),
            five_band_waz: BandGrid::build(waz, &FIVE_BANDS, &zones),
            entity_modes: entity_modes(dxcc),
            dxcc_breakdown: SponsorBreakdown::of(dxcc),
            waz_breakdown: SponsorBreakdown::of(waz),
            marathon,
            marathon_entities: marathon_entities(dxcc, waz),
            doks: DokViews::default(),
        }
    }

    /// Odczyt liczników dziennika (jedna migawka) i policzenie widoków: sloty DXCC/WAZ po
    /// kluczu głównym, lata i `COUNT(DISTINCT entity)` Marathonu dla każdego roku.
    pub fn load(db: &LogDatabase, journal_id: &str) -> rusqlite::Result<Self> {
        db.read_snapshot(|db| {
            let dxcc = db.award_slots(journal_id, AWARD_DXCC)?;
            let waz = db.award_slots(journal_id, AWARD_WAZ)?;
            let mut years = db.award_years(journal_id, AWARD_DXCC)?;
            years.extend(db.award_years(journal_id, AWARD_WAZ)?);
            years.sort_unstable_by(|a, b| b.cmp(a));
            years.dedup();
            // `10B.1b` (`B-15`): rok `0` (pusta albo uszkodzona data → `CAST(... AS INTEGER)`)
            // nie jest rokiem Marathonu — szczegóły i tak nie dopasowałyby żadnego QSO.
            years.retain(|year| *year > 0);
            let marathon = years
                .into_iter()
                .map(|year| {
                    Ok(MarathonYear {
                        year,
                        dxcc: db.marathon_count(journal_id, AWARD_DXCC, year)?,
                        waz: db.marathon_count(journal_id, AWARD_WAZ, year)?,
                    })
                })
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut views = Self::from_slots(&dxcc, &waz, marathon);
            views.split_marathon(&db.marathon_split_calls(journal_id, MARATHON_SPLIT)?);
            views.doks = DokViews::of(db.dok_contacts(journal_id)?);
            Ok(views)
        })
    }
}

/// Macierz encja × pasmo × emisja ze slotów DXCC (wiersze tylko dla encji z QSO na paśmie
/// macierzy).
#[must_use]
pub fn entity_modes(slots: &[AggSlot]) -> Vec<EntityModes> {
    let mut rows: BTreeMap<(u64, String), Vec<[Counters; MODE_CLASSES]>> = BTreeMap::new();
    for slot in slots {
        let Some(band) = band_position(&MATRIX_BANDS, &slot.band) else {
            continue;
        };
        let cells = rows
            .entry(entity_order(&slot.entity))
            .or_insert_with(|| vec![[Counters::default(); MODE_CLASSES]; MATRIX_BANDS.len()]);
        add(&mut cells[band][mode_class(&slot.mode)], slot);
    }
    rows.into_iter()
        .map(|((_, entity), cells)| EntityModes { entity, cells })
        .collect()
}

/// Encja komórki widoku dla leniwych szczegółów.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwardEntity {
    /// Numer DXCC.
    Dxcc(u16),
    /// Strefa CQ `1..=40`.
    Zone(u8),
    /// Encja Marathonu spoza listy DXCC, np. `IT9`.
    Extra(&'static str),
    /// Kraj DXCC bez stacji, które Marathon liczy jako osobną encję.
    Rest(u16),
}

impl AwardEntity {
    /// Encja z listy krajów Marathonu.
    #[must_use]
    pub fn of_marathon(entity: &str) -> Option<Self> {
        let extra = MARATHON_EXTRAS.iter().find(|extra| **extra == entity);
        match extra {
            Some(extra) => Some(Self::Extra(extra)),
            None => entity.parse().ok().map(Self::Rest),
        }
    }
}

/// Komórka albo wiersz widoku dyplomu, którego QSO pokazują leniwe szczegóły (2.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwardCell {
    pub entity: AwardEntity,
    /// Dopuszczalne pasma (bez wielkości liter); puste = każde pasmo.
    pub bands: Vec<String>,
    /// Klasa emisji ([`mode_class`]); `None` = każda.
    pub mode_class: Option<usize>,
    /// Rok z daty QSO (jak kolumna `year` liczników); `None` = każdy.
    pub year: Option<i64>,
}

/// Wiersze na stronę leniwych szczegółów (strona czytana przez pulę RO po `id`).
pub const DETAIL_PAGE: usize = 50;

/// `id` QSO komórki, od najnowszego (porządek `LogIndex`) — filtr w RAM bez SQL; maski
/// pasm i emisji liczone raz na wartość internera.
#[must_use]
pub fn award_cell_ids(index: &crate::core::log_index::LogIndex, cell: &AwardCell) -> Vec<i64> {
    let interners = index.interners();
    let band_ok = interners.band.matching(|band| {
        cell.bands.is_empty()
            || cell
                .bands
                .iter()
                .any(|b| b.eq_ignore_ascii_case(band.trim()))
    });
    let mode_ok = interners.mode.matching(|mode| {
        cell.mode_class
            .is_none_or(|class| mode_class(mode) == class)
    });
    let splits = |dxcc: u16| MARATHON_SPLIT.contains(&format!(",{dxcc},"));
    index
        .entries()
        .filter(|e| match cell.entity {
            AwardEntity::Dxcc(code) => e.dxcc == code,
            AwardEntity::Zone(zone) => e.cqz == zone,
            AwardEntity::Extra(extra) => {
                splits(e.dxcc) && detect_wae_entity(&interners.call.value(e.call)) == Some(extra)
            }
            AwardEntity::Rest(code) => {
                let extra = || detect_wae_entity(&interners.call.value(e.call)).is_some();
                e.dxcc == code && !(splits(code) && extra())
            }
        })
        .filter(|e| band_ok.get(usize::from(e.band)).copied().unwrap_or(false))
        .filter(|e| mode_ok.get(usize::from(e.mode)).copied().unwrap_or(false))
        .filter(|e| {
            cell.year.is_none_or(|year| {
                let date = crate::core::log_index::query::entry_date(index, e);
                date.get(..4).and_then(|y| y.parse::<i64>().ok()) == Some(year)
            })
        })
        .map(|e| e.id)
        .collect()
}

/// Liczba stron szczegółów dla `len` QSO (co najmniej 1).
#[must_use]
pub const fn detail_pages(len: usize) -> usize {
    if len == 0 {
        1
    } else {
        len.div_ceil(DETAIL_PAGE)
    }
}

/// `id` strony `page` (od 0) szczegółów; poza zakresem — pusto.
#[must_use]
pub fn detail_page(ids: &[i64], page: usize) -> &[i64] {
    let start = page.saturating_mul(DETAIL_PAGE).min(ids.len());
    let end = start.saturating_add(DETAIL_PAGE).min(ids.len());
    &ids[start..end]
}

/// `id` członków dyplomu (lista `(chrono, id)` z `AwardsEngine`) od najnowszego — ten sam
/// porządek co `LogIndex` (`chrono_utc DESC, id DESC`).
#[must_use]
pub fn members_newest_first(members: &[(i64, i64)]) -> Vec<i64> {
    let mut sorted = members.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    sorted.into_iter().map(|(_, id)| id).collect()
}
