// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

#[cfg(test)]
mod delta_tests;
#[cfg(test)]
mod legacy_oracle;
#[cfg(test)]
mod rules_tests;
pub mod sink;
pub mod views;
#[cfg(test)]
mod views_tests;

use crate::core::bandplan::band_key;
use crate::core::qso::{QsoRecord, station_mode};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// Lista 50 stanów USA w programie WAS (Worked All States)
pub const US_STATES: [&str; 50] = [
    "AK", "AL", "AR", "AZ", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "IA", "ID", "IL", "IN", "KS",
    "KY", "LA", "MA", "MD", "ME", "MI", "MN", "MO", "MS", "MT", "NC", "ND", "NE", "NH", "NJ", "NM",
    "NV", "NY", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VA", "VT", "WA", "WI",
    "WV", "WY",
];

/// 6 kontynentów w programie WAC (Worked All Continents — Antarktyda `AN` nie należy do WAC).
pub const CONTINENTS: [&str; 6] = ["AF", "AS", "EU", "NA", "OC", "SA"];

/// 5 dodatkowych europejskich encji WAE poza listą DXCC (DARC WAE Award).
pub const WAE_EUROPEAN_EXTRA_ENTITIES: [&str; 5] = ["4U1V", "GM/S", "IT9", "JW/B", "TA1"];

/// Czy łączność kwalifikuje się do dyplomu ARRL VUCC (pasma ≥ 50 MHz / 6m i wyżej lub satelity SAT).
pub fn is_vucc_eligible(band: &str, prop_mode: Option<&str>) -> bool {
    if prop_mode.is_some_and(|p| p.trim().eq_ignore_ascii_case("SAT")) {
        return true;
    }
    matches!(
        band.trim().to_ascii_lowercase().as_str(),
        "6m" | "4m"
            | "2m"
            | "1.25m"
            | "70cm"
            | "33cm"
            | "23cm"
            | "13cm"
            | "9cm"
            | "6cm"
            | "3cm"
            | "1.25cm"
            | "6mm"
            | "4mm"
            | "2.5mm"
            | "2mm"
            | "1mm"
            | "submm"
    )
}

/// Kwadrat Maidenhead z początku lokatora (`JO81WA` → `JO81`).
fn grid_square(locator: &str) -> Option<String> {
    let square = locator.trim().get(..4)?.to_ascii_uppercase();
    let bytes = square.as_bytes();
    let valid = bytes[..2].iter().all(|b| (b'A'..=b'R').contains(b))
        && bytes[2..].iter().all(u8::is_ascii_digit);
    valid.then_some(square)
}

/// Encje DXCC, w których są rejony RDA: Rosja europejska i azjatycka, Kaliningrad, Ziemia
/// Franciszka Józefa i Mały Wysocki.
pub const RDA_ENTITIES: [u32; 5] = [15, 54, 61, 126, 151];

/// Kody obwodów RDA i najwyższy numer rejonu, także skreślonego
/// (`http://www.rdaward.org/rda_eng.txt`, stan na 2026-01-01).
const RDA_REGIONS: &[(&str, u8)] = &[
    ("AB", 3),
    ("AD", 9),
    ("AL", 79),
    ("AM", 29),
    ("AO", 17),
    ("AR", 37),
    ("BA", 81),
    ("BO", 33),
    ("BR", 37),
    ("BU", 25),
    ("CB", 56),
    ("CK", 9),
    ("CN", 24),
    ("CU", 28),
    ("DA", 53),
    ("DO", 49),
    ("EA", 6),
    ("EV", 3),
    ("GA", 11),
    ("HA", 13),
    ("HE", 24),
    ("HK", 28),
    ("HM", 23),
    ("IN", 13),
    ("IR", 55),
    ("IV", 31),
    ("KA", 26),
    ("KB", 13),
    ("KC", 12),
    ("KE", 53),
    ("KG", 31),
    ("KI", 48),
    ("KK", 71),
    ("KL", 23),
    ("KM", 16),
    ("KN", 26),
    ("KO", 24),
    ("KP", 7),
    ("KR", 68),
    ("KS", 32),
    ("KT", 15),
    ("KU", 35),
    ("KY", 4),
    ("LO", 37),
    ("LP", 23),
    ("LU", 35),
    ("MA", 12),
    ("MD", 27),
    ("MG", 9),
    ("MO", 95),
    ("MR", 17),
    ("MU", 22),
    ("NN", 67),
    ("NO", 3),
    ("NS", 47),
    ("NV", 24),
    ("OB", 53),
    ("OM", 42),
    ("OR", 30),
    ("PE", 36),
    ("PK", 40),
    ("PM", 58),
    ("PS", 26),
    ("RA", 32),
    ("RK", 29),
    ("RO", 66),
    ("SA", 58),
    ("SE", 4),
    ("SL", 27),
    ("SM", 29),
    ("SO", 12),
    ("SP", 20),
    ("SR", 47),
    ("ST", 38),
    ("SV", 94),
    ("TA", 66),
    ("TB", 32),
    ("TL", 38),
    ("TM", 5),
    ("TN", 30),
    ("TO", 25),
    ("TU", 19),
    ("TV", 53),
    ("UD", 34),
    ("UL", 28),
    ("UO", 6),
    ("VG", 46),
    ("VL", 28),
    ("VO", 30),
    ("VR", 44),
    ("YA", 40),
    ("YN", 14),
    ("YR", 28),
    ("ZK", 41),
    ("ZP", 16),
];

/// Klucz pasma dla dyplomu VUCC (per pasmo lub `SAT`).
fn vucc_band_key(band: &str, prop_mode: Option<&str>) -> String {
    if prop_mode.is_some_and(|p| p.trim().eq_ignore_ascii_case("SAT")) {
        "SAT".to_string()
    } else {
        band.trim().to_ascii_lowercase()
    }
}

/// Normalizuje stan USA dla dyplomu ARRL WAS: wymaga DXCC USA (`291`, `6`, `110`)
/// oraz mapuje `DC` (District of Columbia) na `MD` (Maryland) zgodnie z regulaminem WAS.
pub fn normalize_was_state(state: &str, dxcc: Option<u32>) -> Option<String> {
    if !matches!(dxcc, Some(291 | 6 | 110)) {
        return None;
    }
    let clean = state.trim().to_ascii_uppercase();
    let mapped = if clean == "DC" { "MD" } else { clean.as_str() };
    US_STATES.contains(&mapped).then(|| mapped.to_string())
}

/// Status łączności względem dyplomów (do podświetleń i alarmów w locie)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QsoAwardStatus {
    pub is_worked_b4: bool, // Czy ta sama stacja była już pracowana na tym samym paśmie i emisji
    pub is_new_dxcc: bool,  // Nowy kraj DXCC (All Time New One - ATNO)
    pub is_new_band: bool,  // Nowe pasmo dla danego kraju DXCC
    pub is_new_mode: bool,  // Nowa emisja dla danego kraju DXCC
    pub is_new_pga: bool,   // Nowa gmina polska w programie PGA
    pub is_new_waz: bool,   // Nowa strefa CQ (WAZ 1-40)
    pub is_new_was: bool,   // Nowy stan USA (WAS)
    pub is_new_wac: bool,   // Nowy kontynent (WAC)
    pub is_new_iota: bool,  // Nowa wyspa IOTA
}

/// Okręgi Polskiego Związku Krótkofalowców (PZK) i województwa
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolishDistrictInfo {
    pub district: u8,
    pub voivodeships: Vec<String>,
}

/// Kraje listy WAE, które są też encjami DXCC (oficjalna lista DARC: 73 kraje razem z
/// [`WAE_EUROPEAN_EXTRA_ENTITIES`], stan na 2026-12-31).
pub const WAE_EUROPEAN_ENTITIES: &[u32] = &[
    5, 7, 21, 27, 40, 45, 52, 54, 61, 106, 114, 117, 118, 122, 126, 145, 146, 149, 167, 179, 180,
    203, 206, 209, 212, 214, 221, 222, 223, 224, 225, 227, 230, 233, 236, 239, 242, 245, 246, 248,
    251, 254, 257, 259, 260, 263, 265, 266, 269, 272, 275, 278, 279, 281, 284, 287, 288, 294, 295,
    296, 497, 499, 501, 502, 503, 504, 514, 522,
];

pub const SP_DISTRICTS: &[&str] = &[
    "SP1", "SP2", "SP3", "SP4", "SP5", "SP6", "SP7", "SP8", "SP9", "SO1", "SO2", "SO3", "SO4",
    "SO5", "SO6", "SO7", "SO8", "SO9", "SN1", "SN2", "SN3", "SN4", "SN5", "SN6", "SN7", "SN8",
    "SN9", "3Z1", "3Z2", "3Z3", "3Z4", "3Z5", "3Z6", "3Z7", "3Z8", "3Z9", "HF1", "HF2", "HF3",
    "HF4", "HF5", "HF6", "HF7", "HF8", "HF9", "SQ1", "SQ2", "SQ3", "SQ4", "SQ5", "SQ6", "SQ7",
    "SQ8", "SQ9", "SR1", "SR2", "SR3", "SR4", "SR5", "SR6", "SR7", "SR8", "SR9",
];

fn parse_sp_call(callsign: &str) -> Option<(&'static str, u8)> {
    let call = callsign.trim().to_uppercase();
    let parts: Vec<&str> = call.split('/').collect();
    let base = parts.first().copied().unwrap_or(&call);

    let portable_digit = parts
        .get(1..)
        .and_then(|rest_parts| {
            rest_parts
                .iter()
                .rev()
                .find(|p| p.len() == 1 && p.chars().all(|c| c.is_ascii_digit() && c != '0'))
        })
        .and_then(|s| s.chars().next());

    for prefix in &["SP", "SQ", "SO", "SN", "3Z", "HF", "SR"] {
        if let Some(rest) = base.strip_prefix(prefix) {
            if let Some(d) = portable_digit {
                return Some((prefix, d.to_digit(10)? as u8));
            }
            if let Some(digit) = rest.chars().find(char::is_ascii_digit)
                && digit != '0'
            {
                return Some((prefix, digit.to_digit(10)? as u8));
            }
        }
    }
    None
}

pub fn extract_sp_district(callsign: &str) -> Option<String> {
    if crate::core::contest_multipliers::is_outside_countries(callsign) {
        return None;
    }
    parse_sp_call(callsign).map(|(prefix, digit)| format!("{prefix}{digit}"))
}

/// Przykład referencji WWFF do podpowiedzi w pustym polu.
pub const WWFF_REF_EXAMPLE: &str = "SPFF-0001";

/// Waliduje format referencji programu WWFF (np. SPFF-0001, OKFF-0123).
pub fn is_valid_wwff_ref(reference: &str) -> bool {
    let trimmed = reference.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 2 {
        return false;
    }
    let prefix = parts[0];
    let num = parts[1];
    if !prefix.ends_with("FF") && !prefix.ends_with("ff") {
        return false;
    }
    let call_pfx = &prefix[..prefix.len() - 2];
    if call_pfx.is_empty()
        || call_pfx.len() > 4
        || !call_pfx.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return false;
    }
    num.len() == 4 && num.chars().all(|c| c.is_ascii_digit())
}

/// Waliduje format referencji programu RDA (np. MA-01, MO-12).
pub fn is_valid_rda_ref(reference: &str) -> bool {
    let trimmed = reference.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 2 {
        return false;
    }
    let (region, number) = (parts[0].to_ascii_uppercase(), parts[1]);
    let known = RDA_REGIONS.iter().find(|(code, _)| *code == region);
    number.len() == 2
        && number.bytes().all(|b| b.is_ascii_digit())
        && known.is_some_and(|(_, last)| {
            number
                .parse::<u8>()
                .is_ok_and(|number| (1..=*last).contains(&number))
        })
}

/// Normalizuje referencję WWFF (uppercase, trim). Zwraca Some(ref) jeśli poprawna.
pub fn normalize_wwff_ref(reference: &str) -> Option<String> {
    let clean = reference.trim().to_uppercase();
    if is_valid_wwff_ref(&clean) {
        Some(clean)
    } else {
        None
    }
}

/// Normalizuje referencję RDA (uppercase, trim). Zwraca Some(ref) jeśli poprawna.
pub fn normalize_rda_ref(reference: &str) -> Option<String> {
    let clean = reference.trim().to_uppercase();
    if is_valid_rda_ref(&clean) {
        Some(clean)
    } else {
        None
    }
}

/// Ekstrahuje referencję WWFF z dowolnego ciągu znaków.
pub fn extract_wwff_reference(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ':') {
        let trimmed = token.trim();
        if let Some(norm) = normalize_wwff_ref(trimmed) {
            return Some(norm);
        }
    }
    None
}

/// Rejony RDA zapisane w tekście, każdy raz.
fn rda_references(text: &str) -> Vec<String> {
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '(' | ')');
    let mut found: Vec<String> = text
        .split(separator)
        .filter_map(normalize_rda_ref)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Rejony RDA łączności: z `CNTY`, a gdy tam ich nie ma, z komentarza albo stanu (starsze
/// zapisy). Tylko dla stacji z [`RDA_ENTITIES`].
#[must_use]
pub fn rda_of(qso: &QsoRecord) -> Vec<String> {
    if !qso.dxcc.is_some_and(|dxcc| RDA_ENTITIES.contains(&dxcc)) {
        return Vec::new();
    }
    [&qso.cnty, &qso.comment, &qso.state]
        .into_iter()
        .flatten()
        .map(|text| rda_references(text))
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

/// Liczniki jednego slotu dyplomu: liczba QSO i liczba QSO potwierdzonych każdym kanałem
/// (dokładnie `'Y'`, jak triggery `agg_journal_slot`). Potwierdzenie slotu to istnienie
/// potwierdzającego QSO, więc wynik każdej polityki sponsora wynika z liczników (`v1.5.0` #6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub worked: u32,
    pub paper: u32,
    pub lotw: u32,
    pub eqsl: u32,
}

/// Polityka potwierdzenia sponsora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sponsor {
    /// Karta QSL.
    Paper,
    /// LoTW.
    Lotw,
    /// eQSL.
    Eqsl,
    /// ARRL / CQ / DARC: karta albo LoTW (bez eQSL).
    ArrlCq,
    /// Dowolne potwierdzenie (z eQSL) — programy terenowe i lokalne.
    Any,
}

/// Kanały potwierdzenia jednego QSO.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Confirmations {
    pub paper: bool,
    pub lotw: bool,
    pub eqsl: bool,
}

impl Confirmations {
    /// Kanały rekordu (dokładnie `'Y'`).
    #[must_use]
    pub fn of(qso: &QsoRecord) -> Self {
        Self {
            paper: qso.qsl_rcvd == "Y",
            lotw: qso.lotw_qsl_rcvd == "Y",
            eqsl: qso.eqsl_qsl_rcvd == "Y",
        }
    }
}

impl Counters {
    pub(crate) fn step(&mut self, confirmations: Confirmations, sign: i64) {
        let apply = |value: &mut u32, on: bool| {
            if on {
                *value = u32::try_from(i64::from(*value) + sign).unwrap_or(0);
            }
        };
        apply(&mut self.worked, true);
        apply(&mut self.paper, confirmations.paper);
        apply(&mut self.lotw, confirmations.lotw);
        apply(&mut self.eqsl, confirmations.eqsl);
    }

    /// Czy slot jest potwierdzony według polityki `sponsor`.
    #[must_use]
    pub fn confirmed(&self, sponsor: Sponsor) -> bool {
        match sponsor {
            Sponsor::Paper => self.paper > 0,
            Sponsor::Lotw => self.lotw > 0,
            Sponsor::Eqsl => self.eqsl > 0,
            Sponsor::ArrlCq => self.paper > 0 || self.lotw > 0,
            Sponsor::Any => self.paper > 0 || self.lotw > 0 || self.eqsl > 0,
        }
    }

    fn is_empty(&self) -> bool {
        self.worked == 0
    }
}

/// Liczniki slotów jednego dyplomu (`HashMap<SlotKey, Counters>`).
#[derive(Debug, Clone)]
pub struct Tally<K: Eq + Hash> {
    slots: HashMap<K, Counters>,
}

impl<K: Eq + Hash> Default for Tally<K> {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash> Tally<K> {
    fn step(&mut self, key: K, confirmations: Confirmations, sign: i64) {
        let entry = self.slots.entry(key);
        match entry {
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                slot.get_mut().step(confirmations, sign);
                if slot.get().is_empty() {
                    slot.remove();
                }
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                if sign > 0 {
                    slot.insert(Counters::default()).step(confirmations, sign);
                }
            }
        }
    }

    /// Liczniki slotu.
    pub fn get<Q>(&self, key: &Q) -> Option<&Counters>
    where
        K: std::borrow::Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.slots.get(key)
    }

    /// Wszystkie sloty z licznikami.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &Counters)> {
        self.slots.iter()
    }

    /// Zrobione sloty (co najmniej jedno QSO).
    #[must_use]
    pub fn worked(&self) -> SlotView<'_, K> {
        SlotView {
            tally: self,
            sponsor: None,
        }
    }

    /// Sloty potwierdzone według `sponsor`.
    #[must_use]
    pub fn confirmed(&self, sponsor: Sponsor) -> SlotView<'_, K> {
        SlotView {
            tally: self,
            sponsor: Some(sponsor),
        }
    }

    fn memory_bytes(&self) -> usize {
        self.slots.capacity() * (std::mem::size_of::<(K, Counters)>() + 1)
    }
}

/// Widok zbioru slotów (zrobionych albo potwierdzonych): API jak dawny `HashSet`.
#[derive(Clone, Copy)]
pub struct SlotView<'a, K: Eq + Hash> {
    tally: &'a Tally<K>,
    sponsor: Option<Sponsor>,
}

impl<'a, K: Eq + Hash> SlotView<'a, K> {
    fn holds(&self, counters: &Counters) -> bool {
        self.sponsor.is_none_or(|s| counters.confirmed(s))
    }

    /// Czy slot należy do widoku.
    pub fn contains<Q>(&self, key: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.tally.slots.get(key).is_some_and(|c| self.holds(c))
    }

    /// Liczba slotów widoku.
    #[must_use]
    pub fn len(&self) -> usize {
        match self.sponsor {
            None => self.tally.slots.len(),
            Some(_) => self.tally.slots.values().filter(|c| self.holds(c)).count(),
        }
    }

    /// Czy widok jest pusty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Klucze widoku.
    pub fn iter(&self) -> impl Iterator<Item = &'a K> + '_ {
        self.tally
            .slots
            .iter()
            .filter(|(_, c)| self.holds(c))
            .map(|(k, _)| k)
    }
}

impl<K: Eq + Hash + Clone> SlotView<'_, K> {
    /// Kopia kluczy (testy, porównania).
    #[must_use]
    pub fn to_set(&self) -> HashSet<K> {
        self.iter().cloned().collect()
    }
}

/// Członkowie klucza dyplomu z listą szczegółów (zakładka „Inne”): liczniki i `(chrono_utc,
/// id)` QSO posortowane rosnąco — najnowsze QSO jest ostatnie (O6). Szczegóły QSO są czytane
/// leniwie po `id`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Members {
    pub counters: Counters,
    pub qsos: Vec<(i64, i64)>,
}

impl Members {
    /// Najnowsze QSO klucza `(chrono_utc, id)`.
    #[must_use]
    pub fn newest(&self) -> Option<(i64, i64)> {
        self.qsos.last().copied()
    }

    fn step(&mut self, member: Option<(i64, i64)>, confirmations: Confirmations, sign: i64) {
        self.counters.step(confirmations, sign);
        let Some(member) = member else {
            return;
        };
        match self.qsos.binary_search(&member) {
            Ok(at) if sign < 0 => {
                self.qsos.remove(at);
            }
            Err(at) if sign > 0 => self.qsos.insert(at, member),
            _ => {}
        }
    }
}

/// Mapa kluczy dyplomu na członków.
pub type MemberMap = HashMap<String, Members>;

fn step_members(
    map: &mut MemberMap,
    key: String,
    member: Option<(i64, i64)>,
    confirmations: Confirmations,
    sign: i64,
) {
    let entry = map.entry(key);
    match entry {
        std::collections::hash_map::Entry::Occupied(mut slot) => {
            slot.get_mut().step(member, confirmations, sign);
            if slot.get().counters.is_empty() {
                slot.remove();
            }
        }
        std::collections::hash_map::Entry::Vacant(slot) => {
            if sign > 0 {
                slot.insert(Members::default())
                    .step(member, confirmations, sign);
            }
        }
    }
}

/// Licznik „worked before” `(znak, pasmo, emisja)` (O7): klucze w jednym interneże
/// (arena tekstu), liczba QSO na klucz — O(1), bez trzech `String` na kombinację.
#[derive(Debug)]
pub struct WorkedBefore {
    keys: crate::core::log_index::interner::Interner,
}

impl Default for WorkedBefore {
    fn default() -> Self {
        Self {
            keys: crate::core::log_index::interner::Interner::new(
                "worked_before",
                u32::MAX as usize,
            ),
        }
    }
}

impl WorkedBefore {
    fn key(call: &str, band: &str, mode: &str) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}",
            call.to_uppercase(),
            band_key(band),
            mode.to_uppercase()
        )
    }

    fn step(&self, call: &str, band: &str, mode: &str, sign: i32) {
        let key = Self::key(call, band, mode);
        if let Ok(id) = self.keys.intern(&key) {
            self.keys.add_count(id, sign);
        }
    }

    /// Czy jest QSO z tym znakiem na tym paśmie tą emisją, bez względu na wielkość liter.
    #[must_use]
    pub fn contains(&self, call: &str, band: &str, mode: &str) -> bool {
        self.keys
            .lookup(&Self::key(call, band, mode))
            .is_some_and(|id| self.keys.count(id) > 0)
    }

    /// Zeruje licznik (testy).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Liczba kombinacji z co najmniej jednym QSO.
    #[must_use]
    pub fn len(&self) -> usize {
        (0..self.keys.len())
            .filter(|&id| self.keys.count(id as u32) > 0)
            .count()
    }

    /// Czy brak kombinacji.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Kombinacje `(znak, pasmo, emisja)` z co najmniej jednym QSO (testy, diagnostyka).
    #[must_use]
    pub fn combinations(&self) -> HashSet<(String, String, String)> {
        (0..self.keys.len())
            .filter(|&id| self.keys.count(id as u32) > 0)
            .filter_map(|id| {
                let key = self.keys.value(id as u32);
                let mut parts = key.split('\u{1f}');
                Some((
                    parts.next()?.to_string(),
                    parts.next()?.to_string(),
                    parts.next()?.to_string(),
                ))
            })
            .collect()
    }

    fn memory_bytes(&self) -> usize {
        self.keys.memory_bytes()
    }
}

/// Klucze dyplomów jednego QSO (`v1.5.0` #6): wyznaczane w jednym miejscu, więc dodanie i
/// odjęcie rekordu są dokładnie odwracalne, a każdy `(dyplom, slot)` rośnie najwyżej o 1.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AwardKeys {
    pub call: String,
    pub band: String,
    /// Emisja stacji ([`station_mode`]): jedna nazwa bez względu na wstęgę z radia i zapis ADIF.
    pub station_mode: String,
    pub confirmations: Confirmations,
    pub member: Option<(i64, i64)>,
    pub dxcc: Option<u32>,
    pub waz: Option<u32>,
    pub was: Option<String>,
    pub wac: Option<String>,
    /// Antarktyda nie należy do WAC, ale operator widzi jej stan.
    pub antarctica: bool,
    pub wpx: Option<String>,
    pub iota: Option<String>,
    /// `(klucz pasma VUCC, lokator 4-znakowy)`.
    pub vucc: Vec<(String, String)>,
    pub sota: Option<String>,
    pub pota: Vec<String>,
    pub pga: Option<String>,
    pub wwff: Vec<String>,
    pub rda: Vec<String>,
    pub sp_district: Option<String>,
    pub wae: Option<u32>,
    pub wae_extra: Option<String>,
}

impl AwardKeys {
    /// Klucze rekordu — te same reguły co dawne `register_qso_record` + `register_qso_full`.
    #[must_use]
    pub fn of(qso: &QsoRecord) -> Self {
        let call = qso.callsign.to_uppercase();
        let band = band_key(qso.band.trim()).to_string();
        let station_mode = station_mode(&qso.mode, qso.submode.as_deref());
        let member = qso.id.map(|id| {
            (
                crate::core::database::schema::chrono_utc(&qso.qso_date, &qso.time_on)
                    .unwrap_or(i64::MIN),
                id,
            )
        });
        let clean = |value: &Option<String>| {
            value
                .as_deref()
                .map(|v| v.trim().to_uppercase())
                .filter(|v| !v.is_empty())
        };
        // Stacja na granicy kwadratów podaje wszystkie w `VUCC_GRIDS`.
        let mut vucc: Vec<(String, String)> = Vec::new();
        if is_vucc_eligible(&band, qso.prop_mode.as_deref()) {
            let key = vucc_band_key(&band, qso.prop_mode.as_deref());
            let grids = qso.vucc_grids.iter().flat_map(|list| list.split(','));
            let grids = grids.chain(qso.gridsquare.as_deref());
            vucc.extend(grids.filter_map(grid_square).map(|g| (key.clone(), g)));
            vucc.sort_unstable();
            vucc.dedup();
        }
        let mut pota: Vec<String> = qso
            .pota_ref
            .as_deref()
            .map(|p| {
                crate::core::award_refs::split_reference_list(p)
                    .into_iter()
                    .map(|park| crate::core::award_refs::park_of(park).to_ascii_uppercase())
                    .collect()
            })
            .unwrap_or_default();
        pota.sort_unstable();
        pota.dedup();
        let mut wwff: Vec<String> = Vec::new();
        if let Some(ref field) = qso.wwff_ref {
            wwff.extend(
                crate::core::award_refs::split_reference_list(field)
                    .into_iter()
                    .filter_map(normalize_wwff_ref),
            );
        }
        if let Some(ref comment) = qso.comment {
            wwff.extend(extract_wwff_reference(comment));
        }
        if let Some(ref p) = qso.pota_ref {
            wwff.extend(extract_wwff_reference(p));
        }
        wwff.sort_unstable();
        wwff.dedup();
        let wpx = Some(crate::core::prefix::extract_wpx_prefix(&call)).filter(|p| !p.is_empty());
        let (wae, wae_extra) = match crate::core::contest_multipliers::detect_wae_entity(&call) {
            Some(extra) if WAE_EUROPEAN_EXTRA_ENTITIES.contains(&extra) => {
                (None, Some(extra.to_string()))
            }
            // Lista DARC nie wymienia Lampedusy i Pantellerii (IG9, IH9). Leżą w Afryce, więc nie
            // liczą się też jako Włochy.
            Some("IG9") => (None, None),
            _ => (qso.dxcc.filter(|d| WAE_EUROPEAN_ENTITIES.contains(d)), None),
        };
        Self {
            confirmations: Confirmations::of(qso),
            member,
            // ADIF: `DXCC = 0` to brak podmiotu (np. `/MM`), nie kraj.
            dxcc: qso.dxcc.filter(|d| *d > 0),
            waz: qso.cqz.filter(|z| (1..=40).contains(z)),
            was: qso
                .state
                .as_deref()
                .and_then(|st| normalize_was_state(st, qso.dxcc)),
            wac: qso
                .continent
                .as_deref()
                .map(|c| c.trim().to_uppercase())
                .filter(|c| CONTINENTS.contains(&c.as_str())),
            antarctica: qso
                .continent
                .as_deref()
                .is_some_and(|c| c.trim().eq_ignore_ascii_case("AN")),
            wpx,
            iota: clean(&qso.iota),
            vucc,
            sota: clean(&qso.sota_ref),
            pota,
            pga: clean(&qso.pga_ref),
            wwff,
            rda: rda_of(qso),
            sp_district: extract_sp_district(&call),
            wae,
            wae_extra,
            call,
            band,
            station_mode,
        }
    }
}

/// Silnik śledzenia postępu dyplomowego na licznikach (`v1.5.0` #6, roadmapa v3 §5.2 p. 5):
/// sloty dyplomów z licznikami per kanał potwierdzenia, listy członków `(chrono_utc, id)` dla
/// dyplomów ze szczegółami i licznik „worked before”. `register_qso_record` /
/// `unregister_qso_record` są dokładnie odwrotne, więc delta `QsoDelta` daje ten sam stan co
/// pełna przebudowa.
#[derive(Debug)]
pub struct AwardsEngine {
    pub scoped_journal_id: Option<String>,
    /// Wersja stanu — rośnie przy każdej zmianie (klucz cache widoków, `v1.5.0` #6).
    pub version: u64,
    pub worked_calls: WorkedBefore,
    pub dxcc: Tally<u32>,
    pub dxcc_band: Tally<(u32, String)>,
    pub dxcc_mode: Tally<(u32, String)>,
    pub waz: Tally<u32>,
    pub was: Tally<String>,
    pub wac: Tally<String>,
    pub antarctica: Tally<()>,
    pub vucc_band: Tally<(String, String)>,
    pub sp_districts: Tally<String>,
    pub wae: Tally<u32>,
    pub wae_extra: Tally<String>,
    pub wpx: MemberMap,
    pub iota: MemberMap,
    /// Klucz `pasmo:lokator`.
    pub vucc: MemberMap,
    pub sota: MemberMap,
    pub pota: MemberMap,
    pub pga: MemberMap,
    pub wwff: MemberMap,
    pub rda: MemberMap,
}

/// Widok kluczy mapy członków (zrobione albo potwierdzone według polityki).
#[derive(Clone, Copy)]
pub struct MemberView<'a> {
    map: &'a MemberMap,
    sponsor: Option<Sponsor>,
    /// VUCC: klucz mapy `pasmo:lokator`, widok po samym lokatorze.
    grid_only: bool,
}

impl<'a> MemberView<'a> {
    fn keys(&self) -> HashSet<&'a str> {
        self.map
            .iter()
            .filter(|(_, m)| self.sponsor.is_none_or(|s| m.counters.confirmed(s)))
            .map(|(k, _)| {
                if self.grid_only {
                    k.split_once(':').map_or(k.as_str(), |(_, grid)| grid)
                } else {
                    k.as_str()
                }
            })
            .collect()
    }

    /// Czy klucz należy do widoku.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        if self.grid_only {
            return self.keys().contains(key);
        }
        self.map
            .get(key)
            .is_some_and(|m| self.sponsor.is_none_or(|s| m.counters.confirmed(s)))
    }

    /// Liczba kluczy.
    #[must_use]
    pub fn len(&self) -> usize {
        if self.grid_only || self.sponsor.is_some() {
            return self.keys().len();
        }
        self.map.len()
    }

    /// Czy widok jest pusty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Źródło wersji stanu silników (unikalne w procesie).
static ENGINE_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_engine_version() -> u64 {
    ENGINE_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for AwardsEngine {
    fn default() -> Self {
        Self {
            scoped_journal_id: None,
            version: next_engine_version(),
            worked_calls: WorkedBefore::default(),
            dxcc: Tally::default(),
            dxcc_band: Tally::default(),
            dxcc_mode: Tally::default(),
            waz: Tally::default(),
            was: Tally::default(),
            wac: Tally::default(),
            antarctica: Tally::default(),
            vucc_band: Tally::default(),
            sp_districts: Tally::default(),
            wae: Tally::default(),
            wae_extra: Tally::default(),
            wpx: MemberMap::default(),
            iota: MemberMap::default(),
            vucc: MemberMap::default(),
            sota: MemberMap::default(),
            pota: MemberMap::default(),
            pga: MemberMap::default(),
            wwff: MemberMap::default(),
            rda: MemberMap::default(),
        }
    }
}

impl AwardsEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pusty stan dyplomów ograniczony do dziennika `journal_id`.
    #[must_use]
    pub fn for_journal(journal_id: &str) -> Self {
        Self {
            scoped_journal_id: Some(journal_id.to_string()),
            ..Self::default()
        }
    }

    /// Buduje silnik dziennika z wąskiego strumienia (`v1.5.0` #6) w jednej migawce odczytu;
    /// zwraca też `qso_history.seq` migawki (O5). `None` — anulowano (`cancel` sprawdzane co
    /// `CANCEL_CHECK_ROWS` wierszy).
    pub fn build_from_db(
        db: &crate::core::database::LogDatabase,
        journal_id: &str,
        cancel: &dyn Fn() -> bool,
    ) -> rusqlite::Result<Option<(i64, Self)>> {
        db.read_snapshot(|db| {
            let seq = db.history_seq()?;
            let mut engine = Self::for_journal(journal_id);
            let mut cancelled = false;
            let mut seen = 0usize;
            db.for_each_award_row(journal_id, |qso| {
                seen += 1;
                if seen.is_multiple_of(crate::core::log_index::CANCEL_CHECK_ROWS) && cancel() {
                    cancelled = true;
                    return std::ops::ControlFlow::Break(());
                }
                engine.register_qso_record(&qso);
                std::ops::ControlFlow::Continue(())
            })?;
            Ok((!cancelled).then_some((seq, engine)))
        })
    }

    /// Odbudowuje stan dyplomów wyłącznie dla wskazanego dziennika (DATA-005).
    pub fn rebuild_for_journal(&mut self, journal_id: &str, qsos: &[QsoRecord]) {
        *self = Self::for_journal(journal_id);
        for q in qsos {
            self.register_qso_record(q);
        }
    }

    pub fn rebuild_from_qsos(&mut self, qsos: &[QsoRecord]) {
        *self = Self::new();
        for q in qsos {
            self.register_qso_record(q);
        }
    }

    /// Czy rekord należy do dziennika silnika (silnik bez zakresu przyjmuje wszystko).
    #[must_use]
    pub fn in_scope(&self, qso: &QsoRecord) -> bool {
        self.scoped_journal_id
            .as_deref()
            .is_none_or(|scoped| qso.journal_id.as_deref().unwrap_or("DEFAULT") == scoped)
    }

    /// Dodaje rekord do liczników (rekordy innego dziennika są pomijane).
    pub fn register_qso_record(&mut self, qso: &QsoRecord) {
        if self.in_scope(qso) {
            self.step(&AwardKeys::of(qso), 1);
        }
    }

    /// Odejmuje rekord — dokładnie odwrotność [`Self::register_qso_record`].
    pub fn unregister_qso_record(&mut self, qso: &QsoRecord) {
        if self.in_scope(qso) {
            self.step(&AwardKeys::of(qso), -1);
        }
    }

    /// Zmiana jednego rekordu (`QsoDelta`): odjęcie stanu sprzed i dodanie stanu po.
    pub fn replace_qso_record(&mut self, before: &QsoRecord, after: &QsoRecord) {
        self.unregister_qso_record(before);
        self.register_qso_record(after);
    }

    fn step(&mut self, keys: &AwardKeys, sign: i64) {
        self.version = next_engine_version();
        let arrl = keys.confirmations;
        self.worked_calls.step(
            &keys.call,
            &keys.band,
            &keys.station_mode,
            i32::try_from(sign).unwrap_or(0),
        );
        if let Some(dxcc) = keys.dxcc {
            self.dxcc.step(dxcc, arrl, sign);
            self.dxcc_band.step((dxcc, keys.band.clone()), arrl, sign);
            self.dxcc_mode
                .step((dxcc, keys.station_mode.clone()), arrl, sign);
        }
        if let Some(zone) = keys.waz {
            self.waz.step(zone, arrl, sign);
        }
        if let Some(state) = &keys.was {
            self.was.step(state.clone(), arrl, sign);
        }
        if let Some(cont) = &keys.wac {
            self.wac.step(cont.clone(), arrl, sign);
        }
        if keys.antarctica {
            self.antarctica.step((), arrl, sign);
        }
        for (band_key, grid) in &keys.vucc {
            self.vucc_band
                .step((band_key.clone(), grid.clone()), arrl, sign);
            step_members(
                &mut self.vucc,
                format!("{band_key}:{grid}"),
                keys.member,
                arrl,
                sign,
            );
        }
        if let Some(district) = &keys.sp_district {
            self.sp_districts.step(district.clone(), arrl, sign);
        }
        if let Some(wae) = keys.wae {
            self.wae.step(wae, arrl, sign);
        }
        if let Some(extra) = &keys.wae_extra {
            self.wae_extra.step(extra.clone(), arrl, sign);
        }
        for (map, key) in [
            (&mut self.wpx, &keys.wpx),
            (&mut self.iota, &keys.iota),
            (&mut self.sota, &keys.sota),
            (&mut self.pga, &keys.pga),
        ] {
            if let Some(key) = key {
                step_members(map, key.clone(), keys.member, arrl, sign);
            }
        }
        for (map, list) in [
            (&mut self.pota, &keys.pota),
            (&mut self.wwff, &keys.wwff),
            (&mut self.rda, &keys.rda),
        ] {
            for key in list {
                step_members(map, key.clone(), keys.member, arrl, sign);
            }
        }
    }

    // ---- Widoki zgodne z dawnymi zbiorami (polityki potwierdzeń sprzed `v1.5.0` #6) ----

    pub fn worked_dxcc_all(&self) -> SlotView<'_, u32> {
        self.dxcc.worked()
    }
    pub fn confirmed_dxcc(&self) -> SlotView<'_, u32> {
        self.dxcc.confirmed(Sponsor::ArrlCq)
    }
    pub fn worked_dxcc_band(&self) -> SlotView<'_, (u32, String)> {
        self.dxcc_band.worked()
    }
    pub fn worked_dxcc_mode(&self) -> SlotView<'_, (u32, String)> {
        self.dxcc_mode.worked()
    }
    pub fn worked_waz(&self) -> SlotView<'_, u32> {
        self.waz.worked()
    }
    pub fn confirmed_waz(&self) -> SlotView<'_, u32> {
        self.waz.confirmed(Sponsor::ArrlCq)
    }
    pub fn worked_was(&self) -> SlotView<'_, String> {
        self.was.worked()
    }
    pub fn confirmed_was(&self) -> SlotView<'_, String> {
        self.was.confirmed(Sponsor::ArrlCq)
    }
    pub fn worked_wac(&self) -> SlotView<'_, String> {
        self.wac.worked()
    }
    pub fn confirmed_wac(&self) -> SlotView<'_, String> {
        self.wac.confirmed(Sponsor::ArrlCq)
    }
    pub fn worked_vucc_band(&self) -> SlotView<'_, (String, String)> {
        self.vucc_band.worked()
    }
    /// Okręgi SP: jedno naliczenie na QSO, potwierdzenie dowolnym kanałem (jak suma dawnych
    /// dwóch rejestracji).
    pub fn worked_sp_districts(&self) -> SlotView<'_, String> {
        self.sp_districts.worked()
    }
    pub fn confirmed_sp_districts(&self) -> SlotView<'_, String> {
        self.sp_districts.confirmed(Sponsor::Any)
    }
    pub fn worked_wae(&self) -> SlotView<'_, u32> {
        self.wae.worked()
    }
    pub fn confirmed_wae(&self) -> SlotView<'_, u32> {
        self.wae.confirmed(Sponsor::ArrlCq)
    }
    pub fn worked_wae_extra(&self) -> SlotView<'_, String> {
        self.wae_extra.worked()
    }
    pub fn confirmed_wae_extra(&self) -> SlotView<'_, String> {
        self.wae_extra.confirmed(Sponsor::ArrlCq)
    }

    fn members(map: &MemberMap, sponsor: Option<Sponsor>) -> MemberView<'_> {
        MemberView {
            map,
            sponsor,
            grid_only: false,
        }
    }

    pub fn worked_wpx(&self) -> MemberView<'_> {
        Self::members(&self.wpx, None)
    }
    pub fn worked_iota(&self) -> MemberView<'_> {
        Self::members(&self.iota, None)
    }
    /// Lokatory VUCC (bez pasma).
    pub fn worked_vucc(&self) -> MemberView<'_> {
        MemberView {
            map: &self.vucc,
            sponsor: None,
            grid_only: true,
        }
    }
    pub fn worked_sota(&self) -> MemberView<'_> {
        Self::members(&self.sota, None)
    }
    pub fn worked_pota(&self) -> MemberView<'_> {
        Self::members(&self.pota, None)
    }
    pub fn worked_pga(&self) -> MemberView<'_> {
        Self::members(&self.pga, None)
    }
    pub fn worked_wwff(&self) -> MemberView<'_> {
        Self::members(&self.wwff, None)
    }
    /// Czy referencji parku, szczytu albo obszaru nie ma jeszcze w dzienniku.
    #[must_use]
    pub fn is_new_reference(
        &self,
        program: crate::cluster::award_spots::AwardProgram,
        reference: &str,
    ) -> bool {
        use crate::cluster::award_spots::AwardProgram;
        let known = match program {
            AwardProgram::Pota => &self.pota,
            AwardProgram::Sota => &self.sota,
            AwardProgram::Wwff => &self.wwff,
        };
        let reference = match program {
            AwardProgram::Pota => crate::core::award_refs::park_of(reference),
            AwardProgram::Sota | AwardProgram::Wwff => reference.trim(),
        };
        let reference = reference.to_uppercase();
        !reference.is_empty() && !known.contains_key(&reference)
    }
    pub fn confirmed_wwff(&self) -> MemberView<'_> {
        Self::members(&self.wwff, Some(Sponsor::Any))
    }
    pub fn worked_rda(&self) -> MemberView<'_> {
        Self::members(&self.rda, None)
    }
    pub fn confirmed_rda(&self) -> MemberView<'_> {
        Self::members(&self.rda, Some(Sponsor::Any))
    }

    /// Polityka potwierdzenia szczegółów dyplomów w kolejności zakładki „Inne”: WPX, IOTA,
    /// VUCC (ARRL/CQ), SOTA, POTA, PGA, WWFF, RDA (dowolne potwierdzenie).
    pub const DETAILS_SPONSORS: [Sponsor; 8] = [
        Sponsor::ArrlCq,
        Sponsor::ArrlCq,
        Sponsor::ArrlCq,
        Sponsor::Any,
        Sponsor::Any,
        Sponsor::Any,
        Sponsor::Any,
        Sponsor::Any,
    ];

    /// Łączna liczba zaliczonych europejskich encji WAE (DXCC + 5 encji WAE-only).
    pub fn wae_worked_count(&self) -> usize {
        self.worked_wae().len() + self.worked_wae_extra().len()
    }

    /// Łączna liczba potwierdzonych europejskich encji WAE (DXCC + 5 encji WAE-only).
    pub fn wae_confirmed_count(&self) -> usize {
        self.confirmed_wae().len() + self.confirmed_wae_extra().len()
    }

    /// Rejestruje zaliczoną referencję programu WWFF (rekord syntetyczny bez `id`).
    pub fn register_wwff(&mut self, wwff: &str, is_confirmed: bool) {
        if normalize_wwff_ref(wwff).is_none() {
            return;
        }
        let qso = QsoRecord {
            wwff_ref: Some(wwff.to_string()),
            qsl_rcvd: if is_confirmed { "Y" } else { "N" }.to_string(),
            journal_id: self.scoped_journal_id.clone(),
            ..Default::default()
        };
        let mut keys = AwardKeys::of(&qso);
        keys = AwardKeys {
            wwff: keys.wwff,
            confirmations: keys.confirmations,
            ..AwardKeys::default()
        };
        self.step_refs_only(&keys);
    }

    /// Alias dla register_wwff
    pub fn register_wwff_reference(&mut self, wwff: &str, is_confirmed: bool) {
        self.register_wwff(wwff, is_confirmed);
    }

    /// Rejestruje zaliczoną referencję programu RDA (rekord syntetyczny bez `id`).
    pub fn register_rda(&mut self, rda: &str, is_confirmed: bool) {
        let Some(clean) = normalize_rda_ref(rda) else {
            return;
        };
        let keys = AwardKeys {
            rda: vec![clean],
            confirmations: Confirmations {
                paper: is_confirmed,
                ..Confirmations::default()
            },
            ..AwardKeys::default()
        };
        self.step_refs_only(&keys);
    }

    fn step_refs_only(&mut self, keys: &AwardKeys) {
        self.version = next_engine_version();
        for key in &keys.wwff {
            step_members(&mut self.wwff, key.clone(), None, keys.confirmations, 1);
        }
        for key in &keys.rda {
            step_members(&mut self.rda, key.clone(), None, keys.confirmations, 1);
        }
    }

    /// Alias dla register_rda
    pub fn register_rda_reference(&mut self, rda: &str, is_confirmed: bool) {
        self.register_rda(rda, is_confirmed);
    }

    /// Rejestruje rekord QSO w silniku nagród (alias dla `register_qso_record`)
    pub fn ingest_qso(&mut self, qso: &QsoRecord) {
        self.register_qso_record(qso);
    }

    /// Rejestracja z samych pól (testy, narzędzia): rekord syntetyczny bez `id`.
    pub fn register_qso(
        &mut self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
    ) {
        self.register_qso_full(
            call, band, mode, dxcc, pga, None, None, None, None, None, None, None, false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_qso_full(
        &mut self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
        cqz: Option<u32>,
        state: Option<&str>,
        continent: Option<&str>,
        iota: Option<&str>,
        gridsquare: Option<&str>,
        sota: Option<&str>,
        pota: Option<&str>,
        is_confirmed: bool,
    ) {
        let qso = QsoRecord {
            callsign: call.to_string(),
            band: band.to_string(),
            mode: mode.to_string(),
            dxcc,
            pga_ref: pga.map(str::to_string),
            cqz,
            state: state.map(str::to_string),
            continent: continent.map(str::to_string),
            iota: iota.map(str::to_string),
            gridsquare: gridsquare.map(str::to_string),
            sota_ref: sota.map(str::to_string),
            pota_ref: pota.map(str::to_string),
            qsl_rcvd: if is_confirmed { "Y" } else { "N" }.to_string(),
            journal_id: self.scoped_journal_id.clone(),
            ..Default::default()
        };
        self.register_qso_record(&qso);
    }

    pub fn check_status(
        &self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
    ) -> QsoAwardStatus {
        self.check_status_full(call, band, mode, dxcc, pga, None, None, None, None)
    }

    /// Status QSO, którego jeszcze nie ma w dzienniku.
    #[must_use]
    pub fn status_of(&self, qso: &QsoRecord) -> QsoAwardStatus {
        self.check_status_full(
            &qso.callsign,
            &qso.band,
            &station_mode(&qso.mode, qso.submode.as_deref()),
            qso.dxcc,
            qso.pga_ref.as_deref(),
            qso.cqz,
            qso.state.as_deref(),
            qso.continent.as_deref(),
            qso.iota.as_deref(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn check_status_full(
        &self,
        call: &str,
        band: &str,
        mode: &str,
        dxcc: Option<u32>,
        pga: Option<&str>,
        cqz: Option<u32>,
        state: Option<&str>,
        continent: Option<&str>,
        iota: Option<&str>,
    ) -> QsoAwardStatus {
        let band = band_key(band.trim());
        // Emisje mają te same nazwy co w dzienniku: `USB` to `SSB`, a `MFSK`/`FT4` to `FT4`.
        let mode = station_mode(mode, None);
        let is_worked_b4 = self.worked_calls.contains(call, band, &mode);

        let (is_new_dxcc, is_new_band, is_new_mode) = match dxcc.filter(|d| *d > 0) {
            Some(dxcc_id) => (
                !self.dxcc.worked().contains(&dxcc_id),
                !self
                    .dxcc_band
                    .worked()
                    .contains(&(dxcc_id, band.to_string())),
                !self.dxcc_mode.worked().contains(&(dxcc_id, mode)),
            ),
            None => (false, false, false),
        };

        let fresh_member = |map: &MemberMap, value: Option<&str>| {
            value.is_some_and(|v| {
                let clean = v.trim().to_uppercase();
                !clean.is_empty() && !map.contains_key(&clean)
            })
        };

        QsoAwardStatus {
            is_worked_b4,
            is_new_dxcc,
            is_new_band,
            is_new_mode,
            is_new_pga: fresh_member(&self.pga, pga),
            is_new_waz: cqz
                .is_some_and(|z| (1..=40).contains(&z) && !self.waz.worked().contains(&z)),
            is_new_was: state.is_some_and(|st| {
                normalize_was_state(st, dxcc).is_some_and(|m| !self.was.worked().contains(&m))
            }),
            is_new_wac: continent.is_some_and(|c| {
                let c = c.trim().to_uppercase();
                CONTINENTS.contains(&c.as_str()) && !self.wac.worked().contains(&c)
            }),
            is_new_iota: fresh_member(&self.iota, iota),
        }
    }

    /// Pamięć liczników, członków i „worked before” w bajtach (szacunek, pomiar `v1.5.0` #6).
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        let members = |map: &MemberMap| {
            map.iter()
                .map(|(k, m)| {
                    k.capacity()
                        + std::mem::size_of::<(String, Members)>()
                        + m.qsos.capacity() * std::mem::size_of::<(i64, i64)>()
                        + 8
                })
                .sum::<usize>()
        };
        self.worked_calls.memory_bytes()
            + self.dxcc.memory_bytes()
            + self.dxcc_band.memory_bytes()
            + self.dxcc_mode.memory_bytes()
            + self.waz.memory_bytes()
            + self.was.memory_bytes()
            + self.wac.memory_bytes()
            + self.antarctica.memory_bytes()
            + self.vucc_band.memory_bytes()
            + self.sp_districts.memory_bytes()
            + self.wae.memory_bytes()
            + self.wae_extra.memory_bytes()
            + [
                &self.wpx, &self.iota, &self.vucc, &self.sota, &self.pota, &self.pga, &self.wwff,
                &self.rda,
            ]
            .into_iter()
            .map(members)
            .sum::<usize>()
    }

    pub fn get_polish_district(call: &str) -> Option<PolishDistrictInfo> {
        let (_, district) = parse_sp_call(call)?;

        let voivodeships: Vec<String> = match district {
            1 => vec!["Zachodniopomorskie"],
            2 => vec!["Kujawsko-Pomorskie", "Pomorskie"],
            3 => vec!["Wielkopolskie", "Lubuskie"],
            4 => vec!["Warmińsko-Mazurskie", "Podlaskie"],
            5 => vec!["Mazowieckie"],
            6 => vec!["Dolnośląskie", "Opolskie"],
            7 => vec!["Łódzkie", "Świętokrzyskie"],
            8 => vec!["Lubelskie", "Podkarpackie"],
            9 => vec!["Małopolskie", "Śląskie"],
            _ => vec!["Polska"],
        }
        .into_iter()
        .map(std::string::ToString::to_string)
        .collect();

        Some(PolishDistrictInfo {
            district,
            voivodeships,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// STAGE-V141 #6: szczegóły WWFF/RDA dla zakładek — referencja z kilku pól jednej
    /// łączności liczy się raz, a liczniki `worked_*` zostają bez zmian.
    #[test]
    fn v141_wwff_and_rda_details_count_each_qso_once() {
        let mut engine = AwardsEngine::new();
        engine.register_qso_record(&QsoRecord {
            id: Some(1),
            callsign: "SP9WWF".to_string(),
            band: "40m".to_string(),
            mode: "SSB".to_string(),
            qso_date: "20261201".to_string(),
            wwff_ref: Some("spff-0001, SPFF-0002".to_string()),
            comment: Some("park SPFF-0001 today".to_string()),
            qsl_rcvd: "Y".to_string(),
            ..Default::default()
        });
        engine.register_qso_record(&QsoRecord {
            id: Some(2),
            callsign: "UA3RDA".to_string(),
            dxcc: Some(54),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261202".to_string(),
            state: Some("ma-01".to_string()),
            comment: Some("RDA MA-01".to_string()),
            ..Default::default()
        });

        assert_eq!(engine.worked_wwff().len(), 2);
        assert_eq!(
            engine.wwff["SPFF-0001"].counters.worked, 1,
            "one QSO, one record"
        );
        assert_eq!(engine.wwff["SPFF-0001"].qsos.len(), 1);
        assert_eq!(engine.wwff["SPFF-0002"].counters.worked, 1);
        assert!(engine.wwff["SPFF-0001"].counters.confirmed(Sponsor::Any));
        assert_eq!(
            engine.wwff["SPFF-0001"].newest().map(|(_, id)| id),
            Some(1),
            "the member is the SP9WWF QSO"
        );
        assert_eq!(engine.worked_rda().len(), 1);
        assert_eq!(engine.rda["MA-01"].counters.worked, 1);
        assert!(!engine.rda["MA-01"].counters.confirmed(Sponsor::Any));
        assert!(engine.confirmed_rda().is_empty());
    }

    #[test]
    fn awards_wwff_registers_worked_and_confirmed() {
        let mut engine = AwardsEngine::new();
        engine.register_wwff("SPFF-0001", false);
        assert!(engine.worked_wwff().contains("SPFF-0001"));
        assert!(!engine.confirmed_wwff().contains("SPFF-0001"));

        engine.register_wwff("SPFF-0001", true);
        assert!(engine.worked_wwff().contains("SPFF-0001"));
        assert!(engine.confirmed_wwff().contains("SPFF-0001"));
    }

    #[test]
    fn awards_wwff_validates_format() {
        assert!(is_valid_wwff_ref("SPFF-0001"));
        assert!(is_valid_wwff_ref("OKFF-0123"));
        assert!(is_valid_wwff_ref("KFF-1234"));
        assert!(!is_valid_wwff_ref("SPFF-1"));
        assert!(!is_valid_wwff_ref("INVALID"));
        assert!(!is_valid_wwff_ref(""));
    }

    #[test]
    fn awards_wwff_normalizes_reference() {
        assert_eq!(
            normalize_wwff_ref("  spff-0001  "),
            Some("SPFF-0001".to_string())
        );
        assert_eq!(
            normalize_wwff_ref("okff-0999"),
            Some("OKFF-0999".to_string())
        );
        assert_eq!(normalize_wwff_ref("not-wwff"), None);
    }

    /// ADIF 3.1.8: `@lokalizacja` mówi, z której części parku była stacja; park jest ten sam.
    #[test]
    fn v160_2c_every_park_of_a_list_counts_once_whatever_its_location() {
        let mut qso = QsoRecord::new("K0TST", "20m", "CW");
        qso.pota_ref = Some("US-4578@US-WY, us-0001,US-4578@US-CO".to_string());
        assert_eq!(AwardKeys::of(&qso).pota, ["US-0001", "US-4578"]);
        let mut engine = AwardsEngine::new();
        engine.register_qso_record(&qso);
        for (park, new) in [
            ("US-4578", false),
            ("US-4578@US-NE", false),
            ("US-0001", false),
            ("US-0002@US-CA", true),
        ] {
            assert_eq!(
                engine.is_new_reference(crate::cluster::award_spots::AwardProgram::Pota, park),
                new,
                "{park}"
            );
        }
    }

    #[test]
    fn awards_rda_registers_worked_and_confirmed() {
        let mut engine = AwardsEngine::new();
        engine.register_rda("MA-01", false);
        assert!(engine.worked_rda().contains("MA-01"));
        assert!(!engine.confirmed_rda().contains("MA-01"));

        engine.register_rda("MA-01", true);
        assert!(engine.worked_rda().contains("MA-01"));
        assert!(engine.confirmed_rda().contains("MA-01"));
    }

    #[test]
    fn awards_rda_validates_format() {
        assert!(is_valid_rda_ref("MA-01"));
        assert!(is_valid_rda_ref("MO-12"));
        assert!(!is_valid_rda_ref("M-01"));
        assert!(!is_valid_rda_ref("MA-1"));
        assert!(!is_valid_rda_ref("MA-001"));
        assert!(!is_valid_rda_ref(""));
    }

    #[test]
    fn awards_rda_normalizes_reference() {
        assert_eq!(normalize_rda_ref("  ma-01  "), Some("MA-01".to_string()));
        assert_eq!(normalize_rda_ref("mo-12"), Some("MO-12".to_string()));
        assert_eq!(normalize_rda_ref("invalid"), None);
    }

    #[test]
    fn awards_wwff_and_rda_deduplicate_entries() {
        let mut engine = AwardsEngine::new();
        engine.register_wwff("SPFF-0001", true);
        engine.register_wwff("SPFF-0001", true);
        assert_eq!(engine.worked_wwff().len(), 1);
        assert_eq!(engine.confirmed_wwff().len(), 1);

        engine.register_rda("MA-01", true);
        engine.register_rda("MA-01", true);
        assert_eq!(engine.worked_rda().len(), 1);
        assert_eq!(engine.confirmed_rda().len(), 1);
    }

    #[test]
    fn awards_rebuild_resets_wwff_and_rda_cleanly() {
        let mut engine = AwardsEngine::new();
        engine.register_wwff("SPFF-0001", true);
        engine.register_rda("MA-01", true);
        assert_eq!(engine.worked_wwff().len(), 1);
        assert_eq!(engine.worked_rda().len(), 1);

        engine.rebuild_from_qsos(&[]);
        assert!(engine.worked_wwff().is_empty());
        assert!(engine.confirmed_wwff().is_empty());
        assert!(engine.worked_rda().is_empty());
        assert!(engine.confirmed_rda().is_empty());
    }

    #[test]
    fn awards_delete_qso_recalculates_wwff_and_rda() {
        let mut qso1 = QsoRecord::default();
        qso1.callsign = "SP6INA".to_string();
        qso1.comment = Some("WWFF SPFF-0001".to_string());
        qso1.qsl_rcvd = "Y".to_string();

        let mut qso2 = QsoRecord::default();
        qso2.callsign = "RA1ABC".to_string();
        qso2.dxcc = Some(54);
        qso2.comment = Some("RDA MA-01".to_string());
        qso2.qsl_rcvd = "Y".to_string();

        let mut engine = AwardsEngine::new();
        engine.rebuild_from_qsos(&[qso1.clone(), qso2.clone()]);
        assert_eq!(engine.worked_wwff().len(), 1);
        assert_eq!(engine.worked_rda().len(), 1);

        // Usuwamy qso1 (pozostaje tylko qso2)
        engine.rebuild_from_qsos(&[qso2]);
        assert!(engine.worked_wwff().is_empty());
        assert_eq!(engine.worked_rda().len(), 1);
    }

    #[test]
    fn awards_scoped_journal_isolates_wwff_and_rda() {
        let mut qso_a = QsoRecord::default();
        qso_a.callsign = "SP6INA".to_string();
        qso_a.journal_id = Some("JOURNAL_A".to_string());
        qso_a.comment = Some("SPFF-0001".to_string());
        qso_a.qsl_rcvd = "Y".to_string();

        let mut qso_b = QsoRecord::default();
        qso_b.callsign = "RA1ABC".to_string();
        qso_b.dxcc = Some(54);
        qso_b.journal_id = Some("JOURNAL_B".to_string());
        qso_b.comment = Some("MA-01".to_string());
        qso_b.qsl_rcvd = "Y".to_string();

        let mut engine_a = AwardsEngine::new();
        engine_a.rebuild_for_journal("JOURNAL_A", &[qso_a.clone(), qso_b.clone()]);
        assert!(engine_a.worked_wwff().contains("SPFF-0001"));
        assert!(!engine_a.worked_rda().contains("MA-01"));

        // Próba bezpośredniej rejestracji QSO z innego dziennika powinna być zignorowana
        engine_a.register_qso_record(&qso_b);
        assert!(!engine_a.worked_rda().contains("MA-01"));
    }

    #[test]
    fn test_award_status_tracking() {
        let mut engine = AwardsEngine::new();

        let st = engine.check_status("SP6INA", "20m", "CW", Some(269), Some("WR01"));
        assert!(!st.is_worked_b4);
        assert!(st.is_new_dxcc);
        assert!(st.is_new_band);
        assert!(st.is_new_pga);

        engine.register_qso("SP6INA", "20m", "CW", Some(269), Some("WR01"));

        let st2 = engine.check_status("SP6INA", "20m", "CW", Some(269), Some("WR01"));
        assert!(st2.is_worked_b4);
        assert!(!st2.is_new_dxcc);
        assert!(!st2.is_new_pga);

        let st3 = engine.check_status("SP6INA", "40m", "CW", Some(269), None);
        assert!(!st3.is_worked_b4);
        assert!(!st3.is_new_dxcc);
        assert!(st3.is_new_band);
    }

    #[test]
    fn test_polish_district() {
        let d6 = AwardsEngine::get_polish_district("SP6INA").unwrap();
        assert_eq!(d6.district, 6);
        assert!(d6.voivodeships.iter().any(|v| v == "Dolnośląskie"));

        let d5 = AwardsEngine::get_polish_district("SQ5ABC").unwrap();
        assert_eq!(d5.district, 5);
        assert!(d5.voivodeships.iter().any(|v| v == "Mazowieckie"));

        let d1 = AwardsEngine::get_polish_district("SP6INA/1").unwrap();
        assert_eq!(d1.district, 1);
        assert!(d1.voivodeships.iter().any(|v| v == "Zachodniopomorskie"));
    }

    #[test]
    fn test_atno_and_dupe_detection() {
        let mut engine = AwardsEngine::new();

        // Nowy kraj DXCC -> ATNO (All Time New One)
        let atno = engine.check_status("K1ABC", "20m", "SSB", Some(291), None);
        assert!(atno.is_new_dxcc);
        assert!(!atno.is_worked_b4);

        engine.register_qso("K1ABC", "20m", "SSB", Some(291), None);

        // Ten sam znak + pasmo + emisja -> dupe
        let dupe = engine.check_status("K1ABC", "20m", "SSB", Some(291), None);
        assert!(dupe.is_worked_b4);
        assert!(!dupe.is_new_dxcc);
        assert!(!dupe.is_new_band);
        assert!(!dupe.is_new_mode);

        // Ten sam kraj i pasmo, ale inna emisja -> nie dupe, nowa emisja
        let new_mode = engine.check_status("K1ABC", "20m", "FT8", Some(291), None);
        assert!(!new_mode.is_worked_b4);
        assert!(!new_mode.is_new_dxcc);
        assert!(new_mode.is_new_mode);
    }

    #[test]
    fn test_invalid_waz_zone_ignored() {
        let engine = AwardsEngine::new();
        assert!(
            !engine
                .check_status_full("X", "20m", "SSB", None, None, Some(0), None, None, None)
                .is_new_waz
        );
        assert!(
            !engine
                .check_status_full("X", "20m", "SSB", None, None, Some(41), None, None, None)
                .is_new_waz
        );
        assert!(
            engine
                .check_status_full("X", "20m", "SSB", None, None, Some(15), None, None, None)
                .is_new_waz
        );
    }

    #[test]
    fn test_invalid_state_and_continent_ignored() {
        let engine = AwardsEngine::new();
        assert!(
            !engine
                .check_status_full(
                    "X",
                    "20m",
                    "SSB",
                    Some(291),
                    None,
                    None,
                    Some("ZZ"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            !engine
                .check_status_full(
                    "X",
                    "20m",
                    "SSB",
                    Some(269),
                    None,
                    None,
                    Some("CA"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            engine
                .check_status_full(
                    "W1AW",
                    "20m",
                    "SSB",
                    Some(291),
                    None,
                    None,
                    Some("CA"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            engine
                .check_status_full(
                    "W3DC",
                    "20m",
                    "SSB",
                    Some(291),
                    None,
                    None,
                    Some("DC"),
                    None,
                    None
                )
                .is_new_was
        );
        assert!(
            !engine
                .check_status_full("X", "20m", "SSB", None, None, None, None, Some("XX"), None)
                .is_new_wac
        );
        assert!(
            !engine
                .check_status_full(
                    "KC4AAA",
                    "20m",
                    "SSB",
                    None,
                    None,
                    None,
                    None,
                    Some("AN"),
                    None
                )
                .is_new_wac
        );
        assert!(
            engine
                .check_status_full("X", "20m", "SSB", None, None, None, None, Some("EU"), None)
                .is_new_wac
        );
    }

    #[test]
    fn awards_rules_wwff_vucc_was_wac_eqsl_wae_and_pota_list() {
        let mut engine = AwardsEngine::new();

        // 1. WWFF z dedykowanego pola wwff_ref
        let mut q_wwff = QsoRecord::new("SP6FF", "40m", "CW");
        q_wwff.wwff_ref = Some("SPFF-0123".to_string());
        q_wwff.eqsl_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_wwff);
        assert!(engine.worked_wwff().contains("SPFF-0123"));
        assert!(engine.confirmed_wwff().contains("SPFF-0123"));

        // 2. VUCC: 20m HF ignorowane; 6m i SAT zaliczane per pasmo
        let mut q_hf = QsoRecord::new("DL1ABC", "20m", "FT8");
        q_hf.gridsquare = Some("JO62AA".to_string());
        engine.register_qso_record(&q_hf);
        assert!(!engine.worked_vucc().contains("JO62"));

        let mut q_6m = QsoRecord::new("DL1VHF", "6m", "FT8");
        q_6m.gridsquare = Some("JO62AA".to_string());
        engine.register_qso_record(&q_6m);
        assert!(engine.worked_vucc().contains("JO62"));
        assert!(
            engine
                .worked_vucc_band()
                .contains(&("6m".to_string(), "JO62".to_string()))
        );

        let mut q_sat = QsoRecord::new("G0SAT", "20m", "SSB");
        q_sat.prop_mode = Some("SAT".to_string());
        q_sat.gridsquare = Some("IO91VL".to_string());
        engine.register_qso_record(&q_sat);
        assert!(
            engine
                .worked_vucc_band()
                .contains(&("SAT".to_string(), "IO91".to_string()))
        );

        // 3. WAS: wymaga DXCC 291/6/110, mapuje DC -> MD
        let mut q_non_us = QsoRecord::new("VE3ABC", "20m", "CW");
        q_non_us.dxcc = Some(1);
        q_non_us.state = Some("CA".to_string());
        engine.register_qso_record(&q_non_us);
        assert!(!engine.worked_was().contains("CA"));

        let mut q_dc = QsoRecord::new("W3DC", "20m", "CW");
        q_dc.dxcc = Some(291);
        q_dc.state = Some("DC".to_string());
        q_dc.lotw_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_dc);
        assert!(engine.worked_was().contains("MD"));
        assert!(engine.confirmed_was().contains("MD"));

        // 4. WAC: AN nie należy do 6 kontynentów WAC
        let mut q_an = QsoRecord::new("DP0GVN", "20m", "CW");
        q_an.continent = Some("AN".to_string());
        engine.register_qso_record(&q_an);
        assert!(!engine.worked_wac().contains("AN"));

        // 5. eQSL nie potwierdza DXCC/WAZ/WAS/WAC, ale potwierdza programy ogólne (np. POTA/WWFF)
        let mut q_eqsl = QsoRecord::new("JA1EQSL", "20m", "FT8");
        q_eqsl.dxcc = Some(339);
        q_eqsl.cqz = Some(25);
        q_eqsl.continent = Some("AS".to_string());
        q_eqsl.eqsl_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_eqsl);
        assert!(engine.worked_dxcc_all().contains(&339));
        assert!(!engine.confirmed_dxcc().contains(&339));
        assert!(!engine.confirmed_waz().contains(&25));
        assert!(!engine.confirmed_wac().contains("AS"));

        // 6. WAE: 5 europejskich encji WAE-only (IT9, TA1, 4U1V, GM/S, JW/B)
        let mut q_it9 = QsoRecord::new("IT9ABC", "20m", "CW");
        q_it9.dxcc = Some(248);
        q_it9.lotw_qsl_rcvd = "Y".to_string();
        engine.register_qso_record(&q_it9);
        assert!(engine.worked_wae_extra().contains("IT9"));
        assert!(engine.confirmed_wae_extra().contains("IT9"));

        let mut q_ta1 = QsoRecord::new("TA1XYZ", "20m", "SSB");
        q_ta1.dxcc = Some(390);
        engine.register_qso_record(&q_ta1);
        assert!(engine.worked_wae_extra().contains("TA1"));

        // 7. POTARefList (wiele parków po przecinku)
        let mut q_pota = QsoRecord::new("K1POTA", "20m", "CW");
        q_pota.pota_ref = Some("US-0001, US-0002".to_string());
        engine.register_qso_record(&q_pota);
        assert!(engine.worked_pota().contains("US-0001"));
        assert!(engine.worked_pota().contains("US-0002"));
        assert!(engine.pota.contains_key("US-0001"));
        assert!(engine.pota.contains_key("US-0002"));
    }
}
