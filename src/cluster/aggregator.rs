// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wspólny agregator spotów: jedna lista spotów ze wszystkich źródeł (DX Cluster Telnet,
//! POTA, SOTA, dekody WSJT-X, spoty lokalne; RBN i WWFF w kolejnych bramkach).
//!
//! Moduł jest czysty i deterministyczny — bez sieci, zegara i blokad; czas („teraz”)
//! podaje wywołujący. Zasady:
//!
//! - **Deduplikacja:** ten sam znak (po normalizacji) na tym samym paśmie i w odległości
//!   mniejszej niż [`DEDUP_TOLERANCE_KHZ`] to ta sama stacja. Zgłoszenie w oknie
//!   [`DEDUP_WINDOW_SECS`] od poprzedniego jest z nim scalane (świeższy czas i zgłaszający,
//!   niepusty komentarz, program POTA/SOTA i współrzędne bez utraty, suma źródeł i liczba
//!   zgłoszeń); późniejsze zgłoszenie zastępuje stary wpis.
//! - **Limity:** lista nigdy nie przekracza [`MAX_SPOTS_HARD`] ani limitu z ustawień,
//!   a źródła lokalne mają własne, ciaśniejsze limity ([`SpotSource::hard_cap`]). Przy
//!   przepełnieniu odpada spot najdawniej zgłoszony (koniec listy).
//! - **Retencja:** spoty starsze niż limit wieku z ustawień są usuwane.
//! - **Wersja:** każda zmiana listy zwiększa [`SpotAggregator::version`] (`B-14`), z której
//!   korzysta indeks pasków panoramy i wirtualizacja tabeli klastra.
//! - **Utwardzenie (`F-LOW-10`):** częstotliwość musi być skończona i leżeć w zakresie
//!   [`SPOT_FREQ_KHZ_RANGE`]; pola tekstowe tracą sekwencje ANSI i znaki sterujące.

use crate::cluster::telnet::DxSpot;

/// Twardy górny limit liczby spotów niezależnie od ustawień (górna granica ustawień).
pub const MAX_SPOTS_HARD: usize = 5000;
/// Limit spotów lokalnych (wysłanych przez operatora i z wtyczek).
pub const MAX_LOCAL_SPOTS: usize = 100;
/// Limit spotów z dekodów WSJT-X / JTDX.
pub const MAX_WSJTX_SPOTS: usize = 300;
/// Dwa zgłoszenia tego samego znaku na tym samym paśmie bliżej niż ta odległość (kHz)
/// dotyczą tej samej stacji (jak w `v1.5.0`).
pub const DEDUP_TOLERANCE_KHZ: f64 = 2.0;
/// Okno czasowe scalania zgłoszeń tej samej stacji (s).
pub const DEDUP_WINDOW_SECS: i64 = 15 * 60;
/// Najdłuższy komentarz spotu (znaki).
pub const MAX_SPOT_COMMENT_CHARS: usize = 256;
/// Najdłuższe pole znaku, zgłaszającego albo czasu spotu (znaki).
pub const MAX_SPOT_FIELD_CHARS: usize = 32;
/// Sensowny zakres częstotliwości spotu (kHz): od najniższego pasma amatorskiego
/// (2190 m, 135,7 kHz) do 300 GHz.
pub const SPOT_FREQ_KHZ_RANGE: std::ops::RangeInclusive<f64> = 135.0..=300_000_000.0;

/// Źródło spotu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum SpotSource {
    /// DX Cluster (Telnet).
    #[default]
    Telnet,
    /// Reverse Beacon Network (klient w podbramce 1B).
    Rbn,
    /// Parks on the Air (API POTA).
    Pota,
    /// Summits on the Air (SOTAwatch).
    Sota,
    /// World Wide Flora & Fauna (Bramka `#2`).
    Wwff,
    /// Dekody WSJT-X / JTDX (stacje wołające CQ).
    Wsjtx,
    /// Spot operatora wysłany do klastra albo spot z wtyczki.
    Local,
}

impl SpotSource {
    /// Wszystkie źródła w stałej kolejności.
    pub const ALL: [Self; 7] = [
        Self::Telnet,
        Self::Rbn,
        Self::Pota,
        Self::Sota,
        Self::Wwff,
        Self::Wsjtx,
        Self::Local,
    ];

    /// Stały identyfikator źródła (wtyczki, diagnostyka).
    pub const fn id(self) -> &'static str {
        match self {
            Self::Telnet => "telnet",
            Self::Rbn => "rbn",
            Self::Pota => "pota",
            Self::Sota => "sota",
            Self::Wwff => "wwff",
            Self::Wsjtx => "wsjtx",
            Self::Local => "local",
        }
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// Twardy limit spotów, których ostatnie zgłoszenie pochodzi z tego źródła.
    pub const fn hard_cap(self) -> usize {
        match self {
            Self::Local => MAX_LOCAL_SPOTS,
            Self::Wsjtx => MAX_WSJTX_SPOTS,
            Self::Telnet | Self::Rbn | Self::Pota | Self::Sota | Self::Wwff => MAX_SPOTS_HARD,
        }
    }
}

/// Zbiór źródeł, które zgłosiły tę samą stację.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpotSources(u8);

impl SpotSources {
    /// Zbiór z jednym źródłem.
    pub const fn only(source: SpotSource) -> Self {
        Self(source.bit())
    }

    pub const fn contains(self, source: SpotSource) -> bool {
        self.0 & source.bit() != 0
    }

    pub fn insert(&mut self, source: SpotSource) {
        self.0 |= source.bit();
    }

    /// Suma dwóch zbiorów.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn len(self) -> u32 {
        self.0.count_ones()
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Źródła zbioru w stałej kolejności [`SpotSource::ALL`].
    pub fn iter(self) -> impl Iterator<Item = SpotSource> {
        SpotSource::ALL
            .into_iter()
            .filter(move |source| self.contains(*source))
    }
}

/// Pochodzenie spotu: źródło ostatniego zgłoszenia i informacja o scaleniu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotOrigin {
    /// Źródło ostatniego zgłoszenia.
    pub source: SpotSource,
    /// Wszystkie źródła scalone w tym wpisie.
    pub sources: SpotSources,
    /// Liczba scalonych zgłoszeń (co najmniej 1).
    pub reports: u32,
    /// Czas UTC (s) pierwszego zgłoszenia scalonego w tym wpisie.
    pub first_seen: i64,
}

impl SpotOrigin {
    /// Pochodzenie pojedynczego zgłoszenia z podanego źródła.
    pub const fn new(source: SpotSource) -> Self {
        Self {
            source,
            sources: SpotSources::only(source),
            reports: 1,
            first_seen: 0,
        }
    }

    /// Czy wpis potwierdziło więcej niż jedno źródło.
    pub const fn is_multi_source(&self) -> bool {
        self.sources.len() > 1
    }
}

impl Default for SpotOrigin {
    fn default() -> Self {
        Self::new(SpotSource::default())
    }
}

/// Limity listy z ustawień spotów.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotLimits {
    /// Największa liczba spotów (przycinana do `1..=MAX_SPOTS_HARD`).
    pub max_spots: usize,
    /// Największy wiek spotu (s).
    pub max_age_secs: i64,
}

impl SpotLimits {
    fn max_spots(self) -> usize {
        self.max_spots.clamp(1, MAX_SPOTS_HARD)
    }

    fn cap_for(self, source: SpotSource) -> usize {
        source.hard_cap().min(self.max_spots())
    }
}

/// Powód odrzucenia spotu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotRejection {
    /// Częstotliwość nieskończona, `NaN` albo poza [`SPOT_FREQ_KHZ_RANGE`].
    InvalidFrequency,
    /// Pusty znak stacji po oczyszczeniu.
    MissingCallsign,
}

/// Wynik przyjęcia spotu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotIngest {
    /// Nowa stacja; spot jest na początku listy.
    New,
    /// Zgłoszenie scalone z istniejącym spotem, który przeszedł na początek listy.
    Merged,
    /// Spot odrzucony; lista bez zmian.
    Rejected(SpotRejection),
}

impl SpotIngest {
    /// Czy spot trafił na listę (jest pod indeksem 0).
    pub const fn is_accepted(self) -> bool {
        !matches!(self, Self::Rejected(_))
    }
}

/// Klucz deduplikacji: znak po normalizacji i pasmo. Częstotliwość porównuje się
/// z tolerancją [`DEDUP_TOLERANCE_KHZ`], a czas z oknem [`DEDUP_WINDOW_SECS`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpotKey {
    pub call: String,
    pub band: String,
}

impl SpotKey {
    pub fn of(spot: &DxSpot) -> Self {
        Self {
            call: normalize_call(&spot.dx_call),
            band: spot.band.trim().to_ascii_lowercase(),
        }
    }

    fn matches(&self, spot: &DxSpot) -> bool {
        spot.dx_call.trim().eq_ignore_ascii_case(&self.call)
            && spot.band.trim().eq_ignore_ascii_case(&self.band)
    }
}

/// Znak stacji do porównań: bez białych znaków na brzegach, wielkimi literami.
pub fn normalize_call(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

/// Czy częstotliwość spotu jest skończona i leży w [`SPOT_FREQ_KHZ_RANGE`].
pub fn is_valid_spot_frequency(frequency_khz: f64) -> bool {
    frequency_khz.is_finite() && SPOT_FREQ_KHZ_RANGE.contains(&frequency_khz)
}

/// Tekst bez sekwencji ucieczki ANSI (CSI, OSC i dwuznakowych `ESC x`, także w postaci
/// 8-bitowej C1) i bez pozostałych znaków sterujących (zamienianych na spację).
pub fn strip_control_sequences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => skip_csi(&mut chars),
                Some(']' | 'P' | 'X' | '^' | '_') => skip_string_sequence(&mut chars),
                // `ESC` z jednym znakiem (np. `ESC c`) albo samotny `ESC` na końcu.
                Some(_) | None => {}
            },
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' | '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => {
                skip_string_sequence(&mut chars);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Parametry i znak końcowy sekwencji CSI (`0x40..=0x7E`).
fn skip_csi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for c in chars.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&c) {
            break;
        }
        if c.is_control() && c != '\u{1b}' {
            break;
        }
    }
}

/// Sekwencja łańcuchowa (OSC, DCS, SOS, PM, APC) zakończona `BEL`, `ST` (`ESC \`) albo
/// 8-bitowym `ST` (`0x9C`).
fn skip_string_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(c) = chars.next() {
        match c {
            '\u{07}' | '\u{9c}' => break,
            '\u{1b}' => {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                }
                break;
            }
            _ => {}
        }
    }
}

/// Pole tekstowe spotu: bez ANSI i znaków sterujących, bez białych znaków na brzegach,
/// ograniczonej długości.
pub fn sanitize_spot_text(text: &str, max_chars: usize) -> String {
    let clean = strip_control_sequences(text);
    clean.trim().chars().take(max_chars).collect::<String>()
}

/// Oczyszcza pola tekstowe spotu w miejscu.
pub fn sanitize_spot(spot: &mut DxSpot) {
    spot.spotter = sanitize_spot_text(&spot.spotter, MAX_SPOT_FIELD_CHARS);
    spot.dx_call = sanitize_spot_text(&spot.dx_call, MAX_SPOT_FIELD_CHARS);
    spot.comment = sanitize_spot_text(&spot.comment, MAX_SPOT_COMMENT_CHARS);
    spot.time_utc = sanitize_spot_text(&spot.time_utc, MAX_SPOT_FIELD_CHARS);
    spot.band = sanitize_spot_text(&spot.band, MAX_SPOT_FIELD_CHARS);
}

/// Lista spotów ze wszystkich źródeł, od najświeżej zgłoszonego.
///
/// Odczyt przez [`std::ops::Deref`] do `[DxSpot]`; każda zmiana listy przechodzi przez
/// metody agregatora, które pilnują limitów i podnoszą [`Self::version`].
#[derive(Debug, Default, Clone)]
pub struct SpotAggregator {
    spots: Vec<DxSpot>,
    version: u64,
}

impl std::ops::Deref for SpotAggregator {
    type Target = [DxSpot];

    fn deref(&self) -> &[DxSpot] {
        &self.spots
    }
}

impl<'a> IntoIterator for &'a SpotAggregator {
    type Item = &'a DxSpot;
    type IntoIter = std::slice::Iter<'a, DxSpot>;

    fn into_iter(self) -> Self::IntoIter {
        self.spots.iter()
    }
}

impl SpotAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wersja listy (`B-14`): rośnie przy każdej zmianie.
    pub const fn version(&self) -> u64 {
        self.version
    }

    fn changed(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// Liczba spotów, których ostatnie zgłoszenie pochodzi z `source`.
    pub fn count_of(&self, source: SpotSource) -> usize {
        self.spots
            .iter()
            .filter(|spot| spot.origin.source == source)
            .count()
    }

    /// Liczby spotów według źródła ostatniego zgłoszenia (indeks: `SpotSource as usize`).
    fn counts(&self) -> [usize; SpotSource::ALL.len()] {
        let mut counts = [0; SpotSource::ALL.len()];
        for spot in &self.spots {
            counts[spot.origin.source as usize] += 1;
        }
        counts
    }

    /// Przyjmuje spot ze źródła wskazanego w `spot.origin.source`: waliduje go, oczyszcza,
    /// scala z tą samą stacją albo dodaje na początek listy, a potem egzekwuje limity.
    pub fn ingest(&mut self, mut spot: DxSpot, limits: SpotLimits) -> SpotIngest {
        if !is_valid_spot_frequency(spot.frequency_khz) {
            return SpotIngest::Rejected(SpotRejection::InvalidFrequency);
        }
        sanitize_spot(&mut spot);
        spot.dx_call = normalize_call(&spot.dx_call);
        if spot.dx_call.is_empty() {
            return SpotIngest::Rejected(SpotRejection::MissingCallsign);
        }
        let source = spot.origin.source;
        spot.origin = SpotOrigin {
            first_seen: spot.received_at,
            ..SpotOrigin::new(source)
        };

        let key = SpotKey::of(&spot);
        let previous = self.spots.iter().position(|old| {
            key.matches(old) && (old.frequency_khz - spot.frequency_khz).abs() < DEDUP_TOLERANCE_KHZ
        });
        let outcome = match previous {
            Some(index) => {
                let old = self.spots.remove(index);
                if (spot.received_at - old.received_at).abs() <= DEDUP_WINDOW_SECS {
                    spot = merge(old, spot);
                    SpotIngest::Merged
                } else {
                    // Późne zgłoszenie zaczyna nowy wpis, ale nie gubi programu POTA/SOTA
                    // ani współrzędnych tej samej stacji.
                    if spot.award.is_none() {
                        spot.award = old.award;
                    }
                    if spot.coords.is_none() {
                        spot.coords = old.coords;
                    }
                    SpotIngest::New
                }
            }
            None => SpotIngest::New,
        };
        self.spots.insert(0, spot);
        self.enforce_caps(limits);
        self.changed();
        outcome
    }

    /// Usuwa spoty starsze niż limit wieku i przycina listę do limitów. Zwraca liczbę
    /// usuniętych spotów.
    pub fn prune(&mut self, limits: SpotLimits, now: i64) -> usize {
        let before = self.spots.len();
        if self
            .spots
            .iter()
            .any(|spot| now - spot.received_at > limits.max_age_secs)
        {
            self.spots
                .retain(|spot| now - spot.received_at <= limits.max_age_secs);
        }
        self.enforce_caps(limits);
        let removed = before - self.spots.len();
        if removed > 0 {
            self.changed();
        }
        removed
    }

    /// Ręczne wyczyszczenie listy.
    pub fn clear(&mut self) {
        self.spots.clear();
        self.changed();
    }

    /// Zastępuje całą listę (testy, odtworzenie stanu); bez walidacji, z twardym limitem.
    pub fn replace_all(&mut self, mut spots: Vec<DxSpot>) {
        spots.truncate(MAX_SPOTS_HARD);
        self.spots = spots;
        self.changed();
    }

    /// Limity źródeł, potem limit ogólny; odpada spot najdawniej zgłoszony.
    fn enforce_caps(&mut self, limits: SpotLimits) {
        let counts = self.counts();
        for source in SpotSource::ALL {
            let cap = limits.cap_for(source);
            let mut count = counts[source as usize];
            while count > cap {
                let Some(last) = self
                    .spots
                    .iter()
                    .rposition(|spot| spot.origin.source == source)
                else {
                    break;
                };
                self.spots.remove(last);
                count -= 1;
            }
        }
        self.spots.truncate(limits.max_spots());
    }
}

/// Scala zgłoszenie `new` z wpisem `old` tej samej stacji. Świeższe zgłoszenie wyznacza
/// czas, zgłaszającego, częstotliwość i źródło; nic, czego nie ma drugie zgłoszenie,
/// nie ginie (komentarz, program POTA/SOTA, współrzędne, potwierdzenie człowieka, FT8).
fn merge(old: DxSpot, new: DxSpot) -> DxSpot {
    let first_seen = old.origin.first_seen.min(new.origin.first_seen);
    let sources = old.origin.sources.union(new.origin.sources);
    let reports = old.origin.reports.saturating_add(new.origin.reports);
    let is_skimmer = old.is_skimmer && new.is_skimmer;
    let is_ft8 = old.is_ft8 || new.is_ft8;
    let (mut fresh, stale) = if new.received_at >= old.received_at {
        (new, old)
    } else {
        (old, new)
    };
    if fresh.comment.is_empty() {
        fresh.comment = stale.comment;
    }
    if fresh.award.is_none() {
        fresh.award = stale.award;
    }
    if fresh.coords.is_none() {
        fresh.coords = stale.coords;
    }
    fresh.is_skimmer = is_skimmer;
    fresh.is_ft8 = is_ft8;
    fresh.origin.sources = sources;
    fresh.origin.reports = reports;
    fresh.origin.first_seen = first_seen;
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::award_spots::{AwardProgram, SpotAward};

    const NOW: i64 = 1_800_000_000;
    const LIMITS: SpotLimits = SpotLimits {
        max_spots: 500,
        max_age_secs: 30 * 60,
    };

    fn spot(source: SpotSource, call: &str, khz: f64, at: i64) -> DxSpot {
        DxSpot {
            spotter: "SP1ABC".to_string(),
            frequency_khz: khz,
            dx_call: call.to_string(),
            comment: String::new(),
            time_utc: "1200".to_string(),
            band: crate::cluster::telnet::band_for_freq_khz(khz),
            is_ft8: false,
            is_skimmer: false,
            received_at: at,
            coords: None,
            award: None,
            origin: SpotOrigin::new(source),
        }
    }

    fn pota(reference: &str) -> SpotAward {
        SpotAward {
            program: AwardProgram::Pota,
            reference: reference.to_string(),
        }
    }

    #[test]
    fn telnet_pota_sota_and_wsjtx_reports_of_one_station_merge_into_one_spot() {
        let mut list = SpotAggregator::new();
        let mut telnet = spot(SpotSource::Telnet, "oh2xyz", 14_074.0, NOW);
        telnet.comment = "FT8 -10 dB".to_string();
        telnet.coords = Some([60.0, 25.0]);
        assert_eq!(list.ingest(telnet, LIMITS), SpotIngest::New);

        let mut from_pota = spot(SpotSource::Pota, "OH2XYZ", 14_074.5, NOW + 60);
        from_pota.award = Some(pota("FI-0001"));
        assert_eq!(list.ingest(from_pota, LIMITS), SpotIngest::Merged);

        let mut sota = spot(SpotSource::Sota, " OH2XYZ ", 14_075.0, NOW + 90);
        sota.is_skimmer = true;
        assert_eq!(list.ingest(sota, LIMITS), SpotIngest::Merged);

        let mut decode = spot(SpotSource::Wsjtx, "OH2XYZ", 14_074.9, NOW + 120);
        decode.comment = "FT8 -05 dB CQ OH2XYZ KP20".to_string();
        decode.is_ft8 = true;
        assert_eq!(list.ingest(decode, LIMITS), SpotIngest::Merged);

        assert_eq!(list.len(), 1);
        let merged = &list[0];
        assert_eq!(merged.dx_call, "OH2XYZ");
        assert_eq!(merged.received_at, NOW + 120, "the fresher time wins");
        assert_eq!(merged.frequency_khz, 14_074.9);
        assert_eq!(merged.comment, "FT8 -05 dB CQ OH2XYZ KP20");
        assert_eq!(
            merged.award,
            Some(pota("FI-0001")),
            "the POTA program is kept"
        );
        assert_eq!(merged.coords, Some([60.0, 25.0]));
        assert!(!merged.is_skimmer, "a human report is not lost");
        assert!(merged.is_ft8);
        assert_eq!(merged.origin.source, SpotSource::Wsjtx);
        assert_eq!(merged.origin.reports, 4);
        assert_eq!(merged.origin.first_seen, NOW);
        assert!(merged.origin.is_multi_source());
        assert_eq!(
            merged.origin.sources.iter().collect::<Vec<_>>(),
            vec![
                SpotSource::Telnet,
                SpotSource::Pota,
                SpotSource::Sota,
                SpotSource::Wsjtx
            ]
        );
    }

    #[test]
    fn an_older_report_does_not_overwrite_the_fresher_one() {
        let mut list = SpotAggregator::new();
        let mut fresh = spot(SpotSource::Telnet, "DL1AAA", 7_025.0, NOW);
        fresh.comment = "UP 2".to_string();
        fresh.spotter = "SP2NEW".to_string();
        list.ingest(fresh, LIMITS);
        let mut late = spot(SpotSource::Pota, "DL1AAA", 7_025.1, NOW - 120);
        late.comment = "old".to_string();
        late.award = Some(pota("DE-0001"));
        assert_eq!(list.ingest(late, LIMITS), SpotIngest::Merged);
        assert_eq!(list[0].received_at, NOW);
        assert_eq!(list[0].spotter, "SP2NEW");
        assert_eq!(list[0].comment, "UP 2");
        assert_eq!(list[0].award, Some(pota("DE-0001")));
        assert_eq!(list[0].origin.source, SpotSource::Telnet);
        assert_eq!(list[0].origin.first_seen, NOW - 120);
    }

    #[test]
    fn other_bands_far_frequencies_and_other_calls_stay_separate() {
        let mut list = SpotAggregator::new();
        list.ingest(spot(SpotSource::Telnet, "K1ABC", 14_025.0, NOW), LIMITS);
        list.ingest(spot(SpotSource::Telnet, "K1ABC", 7_025.0, NOW), LIMITS);
        list.ingest(spot(SpotSource::Telnet, "K1ABC", 14_027.0, NOW), LIMITS);
        list.ingest(spot(SpotSource::Telnet, "K1ABC/P", 14_025.0, NOW), LIMITS);
        assert_eq!(list.len(), 4);
        assert_eq!(
            list.ingest(spot(SpotSource::Pota, "k1abc", 14_026.9, NOW), LIMITS),
            SpotIngest::Merged,
            "within 2 kHz of the newest 14 027.0 spot"
        );
        assert_eq!(list.len(), 4);
    }

    #[test]
    fn a_report_after_the_window_starts_a_new_entry_without_losing_the_program() {
        let mut list = SpotAggregator::new();
        let mut first = spot(SpotSource::Pota, "N0POTA", 14_062.0, NOW);
        first.award = Some(pota("US-0001"));
        list.ingest(first, LIMITS);
        list.ingest(spot(SpotSource::Sota, "N0POTA", 14_062.0, NOW + 60), LIMITS);
        assert_eq!(list[0].origin.reports, 2);

        let later = spot(
            SpotSource::Telnet,
            "N0POTA",
            14_062.0,
            NOW + 60 + DEDUP_WINDOW_SECS + 1,
        );
        assert_eq!(list.ingest(later, LIMITS), SpotIngest::New);
        assert_eq!(list.len(), 1, "the station still has one entry");
        assert_eq!(list[0].origin.reports, 1);
        assert_eq!(
            list[0].origin.sources,
            SpotSources::only(SpotSource::Telnet)
        );
        assert_eq!(list[0].award, Some(pota("US-0001")));
    }

    #[test]
    fn the_list_never_exceeds_its_limits_and_drops_the_oldest_first() {
        let limits = SpotLimits {
            max_spots: 50,
            max_age_secs: 3600,
        };
        let mut list = SpotAggregator::new();
        for n in 0..80 {
            let call = format!("DL{n}AA");
            list.ingest(
                spot(
                    SpotSource::Telnet,
                    &call,
                    14_000.0 + f64::from(n) * 3.0,
                    NOW,
                ),
                limits,
            );
            assert!(list.len() <= 50);
        }
        assert_eq!(list.len(), 50);
        assert_eq!(list[0].dx_call, "DL79AA", "newest first");
        assert_eq!(list[49].dx_call, "DL30AA", "the 30 oldest were dropped");

        let huge = SpotLimits {
            max_spots: usize::MAX,
            max_age_secs: i64::MAX,
        };
        let mut list = SpotAggregator::new();
        for n in 0..(MAX_SPOTS_HARD + 20) {
            let call = format!("W{n}X");
            list.ingest(spot(SpotSource::Telnet, &call, 14_000.0, NOW), huge);
        }
        assert_eq!(list.len(), MAX_SPOTS_HARD, "the hard cap holds");
    }

    #[test]
    fn local_spots_have_their_own_cap_and_cannot_push_out_cluster_spots() {
        let mut list = SpotAggregator::new();
        for n in 0..200 {
            list.ingest(
                spot(SpotSource::Telnet, &format!("SP{n}T"), 14_025.0, NOW),
                LIMITS,
            );
        }
        for n in 0..1000 {
            let mut local = spot(SpotSource::Local, &format!("SP{n}L"), 7_030.0, NOW);
            local.comment = format!("plugin {n}");
            list.ingest(local, LIMITS);
        }
        assert_eq!(list.count_of(SpotSource::Local), MAX_LOCAL_SPOTS);
        assert_eq!(list.count_of(SpotSource::Telnet), 200);
        assert_eq!(list[0].dx_call, "SP999L");
        assert!(
            list.iter().all(|s| s.origin.source != SpotSource::Local
                || s.comment.as_str() >= "plugin 900"),
            "the oldest local spots went first"
        );
        for n in 0..1000 {
            list.ingest(
                spot(SpotSource::Wsjtx, &format!("JA{n}W"), 14_074.0, NOW),
                LIMITS,
            );
        }
        assert_eq!(list.count_of(SpotSource::Wsjtx), MAX_WSJTX_SPOTS.min(500));
        assert!(list.len() <= 500);
    }

    #[test]
    fn old_spots_expire_and_the_version_moves_only_on_change() {
        let mut list = SpotAggregator::new();
        let v0 = list.version();
        list.ingest(
            spot(SpotSource::Telnet, "G4OLD", 3_510.0, NOW - 3600),
            LIMITS,
        );
        list.ingest(spot(SpotSource::Telnet, "G4NEW", 3_520.0, NOW - 60), LIMITS);
        let v1 = list.version();
        assert!(v1 > v0);
        assert_eq!(list.prune(LIMITS, NOW), 1);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].dx_call, "G4NEW");
        let v2 = list.version();
        assert!(v2 > v1);
        assert_eq!(list.prune(LIMITS, NOW), 0);
        assert_eq!(list.version(), v2, "nothing removed, no new version");
        list.clear();
        assert!(list.is_empty());
        assert!(list.version() > v2);
        let rejected = list.ingest(spot(SpotSource::Telnet, "X", f64::NAN, NOW), LIMITS);
        assert!(!rejected.is_accepted());
        assert_eq!(list.version(), v2 + 1, "a rejected spot changes nothing");
    }

    /// `F-LOW-10`: częstotliwość `INFINITY` / `NaN` / spoza zakresu nie trafia na listę.
    #[test]
    fn f_low_10_invalid_frequencies_are_rejected() {
        let mut list = SpotAggregator::new();
        for khz in [
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            0.0,
            -7_025.0,
            100.0,
            300_000_001.0,
            f64::MAX,
        ] {
            assert_eq!(
                list.ingest(spot(SpotSource::Local, "SP1ABC", khz, NOW), LIMITS),
                SpotIngest::Rejected(SpotRejection::InvalidFrequency),
                "{khz}"
            );
        }
        assert_eq!(
            list.ingest(spot(SpotSource::Local, " \u{1b}[2J ", 7_025.0, NOW), LIMITS),
            SpotIngest::Rejected(SpotRejection::MissingCallsign)
        );
        assert!(list.is_empty());
        for khz in [135.7, 1_840.0, 10_368_100.0, 24_048_000.0] {
            assert!(
                list.ingest(
                    spot(SpotSource::Local, &format!("SP{}", khz as u64), khz, NOW),
                    LIMITS
                )
                .is_accepted(),
                "{khz}"
            );
        }
    }

    /// `F-LOW-10`: sekwencje ANSI (CSI, OSC, 8-bitowe C1) i znaki sterujące znikają z pól.
    #[test]
    fn f_low_10_ansi_sequences_and_control_characters_are_stripped() {
        assert_eq!(
            strip_control_sequences("\u{1b}[1;31mCQ\u{1b}[0m DX"),
            "CQ DX"
        );
        assert_eq!(
            strip_control_sequences("a\u{1b}]0;title\u{7}b\u{1b}]8;;http://x\u{1b}\\c"),
            "abc"
        );
        assert_eq!(strip_control_sequences("\u{9b}2Jx\u{9d}osc\u{9c}y"), "xy");
        assert_eq!(strip_control_sequences("a\u{1b}cb\u{1b}"), "ab");
        assert_eq!(
            strip_control_sequences("tab\there\r\nnext\u{0}"),
            "tab here  next "
        );
        assert_eq!(strip_control_sequences("Grüße 73"), "Grüße 73");

        let mut list = SpotAggregator::new();
        let mut dirty = spot(SpotSource::Telnet, "ok1\u{1b}[5mabc", 14_025.0, NOW);
        dirty.comment = format!("\u{1b}[2J\u{1b}[H{}\u{7}", "x".repeat(1000));
        dirty.spotter = "SP\u{1b}]0;pwn\u{7}1ABC".to_string();
        assert!(list.ingest(dirty, LIMITS).is_accepted());
        let clean = &list[0];
        assert_eq!(clean.dx_call, "OK1ABC");
        assert_eq!(clean.spotter, "SP1ABC");
        assert_eq!(clean.comment.chars().count(), MAX_SPOT_COMMENT_CHARS);
        for field in [
            &clean.dx_call,
            &clean.spotter,
            &clean.comment,
            &clean.time_utc,
        ] {
            assert!(!field.chars().any(char::is_control), "{field:?}");
        }
    }

    /// Deterministyczny strumień z kolizjami: limity trzymają, a wersja rośnie monotonicznie.
    #[test]
    fn a_long_mixed_stream_stays_bounded_and_the_version_is_monotonic() {
        let limits = SpotLimits {
            max_spots: 400,
            max_age_secs: 600,
        };
        let mut list = SpotAggregator::new();
        let mut seed: u64 = 0x5eed;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            seed >> 33
        };
        let mut version = list.version();
        for n in 0..20_000_i64 {
            let source = SpotSource::ALL[(next() % 7) as usize];
            let call = format!("EA{}Z", next() % 900);
            let khz =
                [3_510.0, 7_025.0, 14_025.0, 21_025.0][(next() % 4) as usize] + (next() % 5) as f64;
            let now = NOW + n / 50;
            list.ingest(spot(source, &call, khz, now), limits);
            if n % 50 == 0 {
                list.prune(limits, now);
            }
            assert!(list.len() <= 400);
            assert!(list.count_of(SpotSource::Local) <= MAX_LOCAL_SPOTS);
            assert!(list.count_of(SpotSource::Wsjtx) <= MAX_WSJTX_SPOTS);
            assert!(list.version() > version);
            version = list.version();
        }
        assert!(
            list.iter()
                .all(|s| s.origin.reports >= 1 && !s.origin.sources.is_empty())
        );
    }
}
