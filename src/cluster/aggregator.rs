// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wspólny agregator spotów: jedna lista spotów ze wszystkich źródeł (DX Cluster Telnet,
//! skimmery RBN przekazywane przez węzeł, POTA, SOTA, dekody WSJT-X, spoty lokalne; WWFF
//! w kolejnej bramce).
//!
//! Moduł jest czysty i deterministyczny — bez sieci, zegara i blokad; czas („teraz”)
//! podaje wywołujący. Zasady:
//!
//! - **Deduplikacja:** ten sam znak (po normalizacji) na tym samym paśmie i w odległości
//!   mniejszej niż [`DEDUP_TOLERANCE_KHZ`] to ta sama stacja. Zgłoszenie w oknie
//!   [`DEDUP_WINDOW_SECS`] od poprzedniego jest z nim scalane (świeższy czas i zgłaszający,
//!   niepusty komentarz, program POTA/SOTA i współrzędne bez utraty, suma źródeł i liczba
//!   niezależnych zgłoszeń); późniejsze zgłoszenie zastępuje stary wpis.
//! - **Człowiek przed automatem:** zgłoszenie automatyczne (`is_skimmer`: RBN, WSJT-X) nie
//!   zastępuje komentarza ani zgłaszającego człowieka przez [`DEDUP_WINDOW_SECS`] od
//!   ostatniego zgłoszenia człowieka ([`HumanReport`]), bo komentarz niesie split (`UP 2`).
//! - **Niezależne zgłoszenia:** [`SpotOrigin::reports`] rośnie tylko przy nowej parze
//!   (źródło, zgłaszający) w obrębie wpisu ([`SpotReporters`]); cykliczne pobranie tej samej
//!   aktywacji z API POTA/SOTA odświeża wpis, ale nie zwiększa licznika.
//! - **Limity:** lista nigdy nie przekracza [`MAX_SPOTS_HARD`] ani limitu z ustawień,
//!   a źródła lokalne i skimmery RBN mają własne, ciaśniejsze limity
//!   ([`SpotSource::hard_cap`], [`RBN_LIST_SHARE`]). Przy przepełnieniu odpada spot najdawniej
//!   zgłoszony (koniec listy).
//! - **Dane skimmerów:** wpis z wielu skimmerów ma najlepszy SNR, najświeższą prędkość i liczbę
//!   różnych skimmerów ([`crate::cluster::rbn::RbnInfo`]), także po scaleniu ze zgłoszeniem
//!   człowieka.
//! - **Retencja:** spoty starsze niż limit wieku z ustawień są usuwane.
//! - **Wersja:** każda zmiana listy zwiększa [`SpotAggregator::version`] (`B-14`), z której
//!   korzysta indeks pasków panoramy i wirtualizacja tabeli klastra.
//! - **Utwardzenie (`F-LOW-10`):** częstotliwość musi być skończona i leżeć w zakresie
//!   [`SPOT_FREQ_KHZ_RANGE`]; pola tekstowe tracą sekwencje ANSI i znaki sterujące.

use crate::cluster::rbn::RbnInfo;
use crate::cluster::spot_info::{SpotMode, comment_mode};
use crate::cluster::telnet::DxSpot;

/// Twardy górny limit liczby spotów niezależnie od ustawień (górna granica ustawień).
pub const MAX_SPOTS_HARD: usize = 5000;
/// Limit spotów lokalnych (wysłanych przez operatora i z wtyczek).
pub const MAX_LOCAL_SPOTS: usize = 100;
/// Limit spotów z dekodów WSJT-X / JTDX.
pub const MAX_WSJTX_SPOTS: usize = 300;
/// Limit spotów stacji słyszanych przez JS8Call.
pub const MAX_JS8_SPOTS: usize = 300;
/// Limit spotów RBN, których nie zgłosił też człowiek. Po scaleniu to jeden wpis na stację
/// i pasmo, a tyle różnych stacji naraz słychać tylko w dużych zawodach.
pub const MAX_RBN_SPOTS: usize = 1000;
/// Największa część listy (licznik, mianownik) dla RBN: skimmery zgłaszają stacje bez przerwy,
/// więc bez tego limitu przy domyślnych 500 spotach wypchnęłyby rzadsze zgłoszenia ludzi.
pub const RBN_LIST_SHARE: (usize, usize) = (3, 5);
/// Najwięcej par (źródło, zgłaszający) zapamiętanych w jednym wpisie ([`SpotReporters`]).
/// Silną stację słyszy kilkadziesiąt skimmerów RBN, a każdy powtarza zgłoszenie co kilka
/// minut; mniejszy stan liczyłby te same skimmery wielokrotnie.
pub const MAX_TRACKED_REPORTERS: usize = 128;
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
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SpotSource {
    /// DX Cluster (Telnet).
    #[default]
    Telnet,
    /// Skimmer Reverse Beacon Network przekazany przez węzeł DX Clustera (`-#`).
    Rbn,
    /// Parks on the Air (API POTA).
    Pota,
    /// Summits on the Air (SOTAwatch).
    Sota,
    /// World Wide Flora & Fauna (Bramka `#2`).
    Wwff,
    /// Dekody WSJT-X / JTDX (stacje wołające CQ).
    Wsjtx,
    /// Stacje słyszane przez JS8Call.
    Js8Call,
    /// Spot operatora wysłany do klastra albo spot z wtyczki.
    Local,
}

impl SpotSource {
    /// Wszystkie źródła w stałej kolejności.
    pub const ALL: [Self; 8] = [
        Self::Telnet,
        Self::Rbn,
        Self::Pota,
        Self::Sota,
        Self::Wwff,
        Self::Wsjtx,
        Self::Js8Call,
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
            Self::Js8Call => "js8call",
            Self::Local => "local",
        }
    }

    /// Stację odebrał program na tym stanowisku, a nie zgłosił ktoś inny.
    pub const fn is_own_receiver(self) -> bool {
        matches!(self, Self::Wsjtx | Self::Js8Call)
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// Twardy limit spotów, których ostatnie zgłoszenie pochodzi z tego źródła.
    pub const fn hard_cap(self) -> usize {
        match self {
            Self::Local => MAX_LOCAL_SPOTS,
            Self::Wsjtx => MAX_WSJTX_SPOTS,
            Self::Js8Call => MAX_JS8_SPOTS,
            Self::Rbn => MAX_RBN_SPOTS,
            Self::Telnet | Self::Pota | Self::Sota | Self::Wwff => MAX_SPOTS_HARD,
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

/// Zgłaszający jednego wpisu: odciski par (źródło, zgłaszający), najwyżej
/// [`MAX_TRACKED_REPORTERS`] (stała tablica na stercie, przydzielana przy pierwszym
/// odcisku — `DxSpot` w zdarzeniu `ClusterEvent::Spot` rośnie tylko o 8 B).
///
/// Odcisk to 32-bitowy FNV-1a z identyfikatora źródła i znaku zgłaszającego po normalizacji
/// (trim + wielkie litery), więc stan jest deterministyczny. Po zapełnieniu tablicy nowa
/// para zastępuje najdawniej dodaną (pierścień): przy więcej niż [`MAX_TRACKED_REPORTERS`]
/// różnych zgłaszających w jednym oknie powrót zapomnianej pary może zostać policzony
/// ponownie, a kolizja odcisków może co najwyżej nie policzyć jednego zgłoszenia.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpotReporters(Option<Box<ReporterRing>>);

/// Pierścień odcisków [`SpotReporters`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReporterRing {
    fingerprints: [u32; MAX_TRACKED_REPORTERS],
    len: usize,
    next: usize,
}

impl SpotReporters {
    /// Pusty zbiór (bez przydziału pamięci).
    pub const fn new() -> Self {
        Self(None)
    }

    /// Odcisk pary (źródło, zgłaszający).
    pub fn fingerprint(source: SpotSource, spotter: &str) -> u32 {
        const OFFSET: u32 = 0x811c_9dc5;
        const PRIME: u32 = 0x0100_0193;
        let bytes = source
            .id()
            .bytes()
            .chain(std::iter::once(0xff))
            .chain(spotter.trim().bytes().map(|b| b.to_ascii_uppercase()));
        bytes.fold(OFFSET, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(PRIME)
        })
    }

    /// Zapamiętane odciski.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        let known: &[u32] = match &self.0 {
            Some(ring) => &ring.fingerprints[..ring.len],
            None => &[],
        };
        known.iter().copied()
    }

    pub fn contains(&self, fingerprint: u32) -> bool {
        self.iter().any(|known| known == fingerprint)
    }

    /// Liczba zapamiętanych par (najwyżej [`MAX_TRACKED_REPORTERS`]).
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |ring| ring.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Dodaje odcisk; zwraca `true`, gdy para jest nowa w tym wpisie.
    pub fn insert(&mut self, fingerprint: u32) -> bool {
        if self.contains(fingerprint) {
            return false;
        }
        let ring = self.0.get_or_insert_with(|| {
            Box::new(ReporterRing {
                fingerprints: [0; MAX_TRACKED_REPORTERS],
                len: 0,
                next: 0,
            })
        });
        ring.fingerprints[ring.next] = fingerprint;
        ring.next = (ring.next + 1) % MAX_TRACKED_REPORTERS;
        ring.len = MAX_TRACKED_REPORTERS.min(ring.len + 1);
        true
    }
}

/// Ostatnie zgłoszenie człowieka (nie skimmera ani dekodu), które podpisuje wpis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HumanReport {
    /// Czas UTC (s) zgłoszenia.
    pub at: i64,
    /// Czy komentarz wpisu napisał człowiek (`false`: pusty albo ze zgłoszenia automatycznego).
    pub has_comment: bool,
}

/// Emisja podana jawnie w zgłoszeniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedMode {
    /// Czas UTC (s) zgłoszenia.
    pub at: i64,
    pub mode: SpotMode,
}

/// Pochodzenie spotu: źródło ostatniego zgłoszenia i informacja o scaleniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotOrigin {
    /// Źródło ostatniego zgłoszenia.
    pub source: SpotSource,
    /// Wszystkie źródła scalone w tym wpisie.
    pub sources: SpotSources,
    /// Liczba niezależnych zgłoszeń (co najmniej 1): różnych par (źródło, zgłaszający)
    /// scalonych w tym wpisie.
    pub reports: u32,
    /// Czas UTC (s) pierwszego zgłoszenia scalonego w tym wpisie.
    pub first_seen: i64,
    /// Pary (źródło, zgłaszający), które już policzono w [`Self::reports`].
    pub reporters: SpotReporters,
    /// Człowiek, od którego pochodzi zgłaszający wpisu; `None`, gdy to zgłoszenie
    /// automatyczne. Na stercie, żeby `DxSpot` w `ClusterEvent::Spot` nie urósł.
    pub human: Option<Box<HumanReport>>,
    /// Emisja z najświeższego zgłoszenia, które podało ją jawnie. Komentarz wpisu może pochodzić
    /// ze starszego zgłoszenia człowieka, więc sam nie wystarcza.
    pub mode: Option<Box<ReportedMode>>,
    /// Wiersz historii `sh/dx`, o którą program prosi węzeł po połączeniu: stary spot z nowym
    /// czasem odbioru.
    pub history: bool,
    /// Zgłaszający najbliżej operatora. Zgłoszenie starsze od nowego o ponad
    /// [`DEDUP_WINDOW_SECS`] ustępuje nowemu, choćby było bliższe.
    pub nearest: Option<Box<NearReport>>,
}

/// Kto zgłosił stację i jak daleko jest od operatora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearReport {
    pub by: String,
    /// Własny odbiornik operatora (dekod WSJT-X).
    pub own: bool,
    /// Odległość według środka kraju zgłaszającego.
    pub km: u32,
    pub at: i64,
}

fn nearer(old: Option<Box<NearReport>>, new: Option<Box<NearReport>>) -> Option<Box<NearReport>> {
    let (Some(a), Some(b)) = (&old, &new) else {
        return old.or(new);
    };
    let (fresh_only, old_is_fresher) = ((a.at - b.at).abs() > DEDUP_WINDOW_SECS, a.at > b.at);
    let keep_old = if fresh_only || a.km == b.km {
        old_is_fresher
    } else {
        a.km < b.km
    };
    if keep_old { old } else { new }
}

impl SpotOrigin {
    /// Pochodzenie pojedynczego zgłoszenia z podanego źródła.
    pub const fn new(source: SpotSource) -> Self {
        Self {
            source,
            sources: SpotSources::only(source),
            reports: 1,
            first_seen: 0,
            reporters: SpotReporters::new(),
            human: None,
            mode: None,
            history: false,
            nearest: None,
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
        let max_spots = self.max_spots();
        let share = match source {
            SpotSource::Rbn => (max_spots * RBN_LIST_SHARE.0 / RBN_LIST_SHARE.1).max(1),
            _ => max_spots,
        };
        source.hard_cap().min(share)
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

    /// Liczby spotów objętych limitem źródła (indeks: `SpotSource as usize`).
    fn counts(&self) -> [usize; SpotSource::ALL.len()] {
        let mut counts = [0; SpotSource::ALL.len()];
        for spot in &self.spots {
            if counts_towards_cap(spot) {
                counts[spot.origin.source as usize] += 1;
            }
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
            human: (!spot.is_skimmer).then(|| {
                Box::new(HumanReport {
                    at: spot.received_at,
                    has_comment: !spot.comment.is_empty(),
                })
            }),
            mode: comment_mode(&spot.comment).map(|mode| {
                Box::new(ReportedMode {
                    at: spot.received_at,
                    mode,
                })
            }),
            history: spot.origin.history,
            nearest: spot.origin.nearest.take(),
            ..SpotOrigin::new(source)
        };
        spot.origin
            .reporters
            .insert(SpotReporters::fingerprint(source, &spot.spotter));
        follow_mode(&mut spot);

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
                } else if spot.received_at < old.received_at {
                    // Spóźnione zgłoszenie (plik WWFF, historia) dokłada tylko referencje:
                    // świeższy wpis zostaje.
                    let mut kept = old;
                    kept.awards.merge(spot.awards);
                    kept.origin.first_seen = kept.origin.first_seen.min(spot.origin.first_seen);
                    spot = kept;
                    SpotIngest::Merged
                } else {
                    // Późne zgłoszenie zaczyna nowy wpis, ale nie gubi referencji aktywacji
                    // ani współrzędnych tej samej stacji. Stacja, która jest jeszcze na liście,
                    // nie staje się nowością.
                    spot.origin.first_seen = old.origin.first_seen.min(spot.origin.first_seen);
                    spot.awards.merge(old.awards);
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

    /// Usuwa wpisy zgłoszone wyłącznie przez `source` (np. po wyłączeniu dekodów WSJT-X
    /// w ustawieniach); wpis scalony z innym źródłem zostaje. Zwraca liczbę usuniętych.
    pub fn remove_source_only(&mut self, source: SpotSource) -> usize {
        let only = SpotSources::only(source);
        let before = self.spots.len();
        self.spots.retain(|spot| spot.origin.sources != only);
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
                    .rposition(|spot| spot.origin.source == source && counts_towards_cap(spot))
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

/// Czy spot wlicza się do limitu źródła swojego ostatniego zgłoszenia. Spot człowieka
/// odświeżony przez skimmer nie jest „spotem RBN”: obowiązuje go tylko limit ogólny.
fn counts_towards_cap(spot: &DxSpot) -> bool {
    spot.origin.source != SpotSource::Rbn || spot.is_skimmer
}

/// Znacznik FT8 zgodny z jawną emisją wpisu; bez niej zostaje znacznik ze źródła.
fn follow_mode(spot: &mut DxSpot) {
    if let Some(reported) = &spot.origin.mode {
        spot.is_ft8 = reported.mode.is_ft8_family();
    }
}

/// Wybiera komentarz i zgłaszającego scalonego wpisu (wynik w `fresh`). Między ludźmi i między
/// zgłoszeniami automatycznymi wygrywa świeższy, a pusty komentarz nie kasuje niepustego.
/// Komentarza człowieka (np. `UP 2`) zgłoszenie automatyczne nie zastępuje przez
/// [`DEDUP_WINDOW_SECS`] od ostatniego zgłoszenia człowieka; później nieaktualny znika.
fn merge_text(fresh: &mut DxSpot, stale: &mut DxSpot) {
    let signed = |spot: &DxSpot| spot.origin.human.as_deref().copied();
    match (signed(fresh), signed(stale)) {
        // Ostatni zgłosił człowiek: świeższy z ludzi podpisuje wpis.
        (Some(first), Some(second)) => {
            let stale_is_newer = second.at > first.at;
            if stale_is_newer {
                std::mem::swap(&mut fresh.spotter, &mut stale.spotter);
            }
            let (newer, older) = if stale_is_newer {
                (second, first)
            } else {
                (first, second)
            };
            // Komentarz nowszego człowieka, a gdy go nie ma — starszego.
            let take_stale = if newer.has_comment || !older.has_comment {
                stale_is_newer
            } else {
                !stale_is_newer
            };
            if (take_stale && !stale.comment.is_empty()) || fresh.comment.is_empty() {
                std::mem::swap(&mut fresh.comment, &mut stale.comment);
            }
            fresh.origin.human = Some(Box::new(HumanReport {
                at: newer.at,
                has_comment: first.has_comment || second.has_comment,
            }));
        }
        (None, Some(human)) if human.has_comment => {
            if fresh.received_at - human.at <= DEDUP_WINDOW_SECS {
                std::mem::swap(&mut fresh.spotter, &mut stale.spotter);
                std::mem::swap(&mut fresh.comment, &mut stale.comment);
                fresh.origin.human = stale.origin.human.take();
            }
        }
        (_, _) => {
            if fresh.comment.is_empty() {
                std::mem::swap(&mut fresh.comment, &mut stale.comment);
            }
        }
    }
}

/// Scala zgłoszenie `new` z wpisem `old` tej samej stacji. Świeższe zgłoszenie wyznacza
/// czas, częstotliwość i źródło, a zwykle też zgłaszającego ([`merge_text`]); nic, czego
/// nie ma drugie zgłoszenie, nie ginie (komentarz, referencje aktywacji, współrzędne,
/// potwierdzenie człowieka). Emisję podaje najświeższe zgłoszenie, które ją zna ([`SpotOrigin::mode`]).
/// Liczba zgłoszeń rośnie tylko o pary (źródło, zgłaszający) nowe dla tego wpisu, a dane
/// skimmerów zachowują najlepszy SNR ([`RbnInfo::merge`]).
fn merge(mut old: DxSpot, mut new: DxSpot) -> DxSpot {
    let first_seen = old.origin.first_seen.min(new.origin.first_seen);
    let sources = old.origin.sources.union(new.origin.sources);
    let mut reporters = std::mem::take(&mut old.origin.reporters);
    let mut reports = old.origin.reports;
    for fingerprint in new.origin.reporters.iter() {
        if reporters.insert(fingerprint) {
            reports = reports.saturating_add(1);
        }
    }
    let new_is_fresher = new.received_at >= old.received_at;
    let new_reporter = reports > old.origin.reports;
    let rbn = match (old.rbn.take(), new.rbn.take()) {
        (Some(known), Some(heard)) => {
            let skimmers = known.skimmers.saturating_add(u32::from(new_reporter));
            let (stale, fresh) = if new_is_fresher {
                (known, heard)
            } else {
                (heard, known)
            };
            Some(Box::new(RbnInfo::merge(*stale, *fresh, skimmers)))
        }
        (known, heard) => known.or(heard),
    };
    let is_skimmer = old.is_skimmer && new.is_skimmer;
    let history = old.origin.history && new.origin.history;
    let nearest = nearer(old.origin.nearest.take(), new.origin.nearest.take());
    let is_ft8 = old.is_ft8 || new.is_ft8;
    let mode = match (old.origin.mode.take(), new.origin.mode.take()) {
        (Some(known), Some(heard)) if known.at > heard.at => Some(known),
        (known, heard) => heard.or(known),
    };
    let (mut fresh, mut stale) = if new_is_fresher {
        (new, old)
    } else {
        (old, new)
    };
    merge_text(&mut fresh, &mut stale);
    fresh.awards.merge(stale.awards);
    if fresh.coords.is_none() {
        fresh.coords = stale.coords;
    }
    fresh.rbn = rbn;
    fresh.is_skimmer = is_skimmer;
    fresh.is_ft8 = is_ft8;
    fresh.origin.mode = mode;
    follow_mode(&mut fresh);
    fresh.origin.sources = sources;
    fresh.origin.reports = reports;
    fresh.origin.reporters = reporters;
    fresh.origin.first_seen = first_seen;
    fresh.origin.history = history;
    fresh.origin.nearest = nearest;
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::award_spots::AwardProgram;
    use crate::cluster::spot_awards::SpotAwards;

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
            awards: SpotAwards::default(),
            origin: SpotOrigin::new(source),
            rbn: None,
        }
    }

    fn pota(reference: &str, seen: i64) -> SpotAwards {
        SpotAwards::one(AwardProgram::Pota, reference, seen)
    }

    fn near(by: &str, km: u32, at: i64) -> DxSpot {
        let mut spot = spot(SpotSource::Telnet, "OH2XYZ", 14_025.0, at);
        spot.spotter = by.to_string();
        spot.origin.nearest = Some(Box::new(NearReport {
            by: by.to_string(),
            own: false,
            km,
            at,
        }));
        spot
    }

    #[test]
    fn v160_3b_the_nearest_reporter_survives_merging() {
        let mut list = SpotAggregator::new();
        let nearest = |list: &SpotAggregator| {
            let near = list[0].origin.nearest.as_ref();
            near.map(|near| (near.by.clone(), near.km))
        };
        let expect = |by: &str, km: u32| Some((by.to_string(), km));
        list.ingest(near("SP7VV", 180, NOW), LIMITS);
        list.ingest(near("K3LR", 6900, NOW + 60), LIMITS);
        assert_eq!(nearest(&list), expect("SP7VV", 180), "a closer one stays");
        list.ingest(near("DL8TST", 90, NOW + 120), LIMITS);
        assert_eq!(nearest(&list), expect("DL8TST", 90));
        list.ingest(
            spot(SpotSource::Pota, "OH2XYZ", 14_025.0, NOW + 180),
            LIMITS,
        );
        assert_eq!(nearest(&list), expect("DL8TST", 90), "unknown distance");
        for minutes in [10, 20] {
            list.ingest(near("K3LR", 6900, NOW + minutes * 60), LIMITS);
        }
        assert_eq!(list.len(), 1);
        assert_eq!(nearest(&list), expect("K3LR", 6900), "the old one is gone");
    }

    /// Wiersz `sh/dx` zostaje oznaczony na liście, dopóki nie zgłosi go ktoś na żywo.
    #[test]
    fn v160_3b_a_history_row_stays_marked_in_the_list() {
        let mut list = SpotAggregator::new();
        let mut row = spot(SpotSource::Telnet, "OH2XYZ", 14_025.0, NOW);
        row.origin.history = true;
        list.ingest(row.clone(), LIMITS);
        assert!(list[0].origin.history);
        list.ingest(row, LIMITS);
        assert!(list[0].origin.history, "two rows of history");
        list.ingest(
            spot(SpotSource::Telnet, "OH2XYZ", 14_025.0, NOW + 5),
            LIMITS,
        );
        assert!(!list[0].origin.history, "a live report");
    }

    #[test]
    fn telnet_pota_sota_and_wsjtx_reports_of_one_station_merge_into_one_spot() {
        let mut list = SpotAggregator::new();
        let mut telnet = spot(SpotSource::Telnet, "oh2xyz", 14_074.0, NOW);
        telnet.comment = "FT8 -10 dB".to_string();
        telnet.coords = Some([60.0, 25.0]);
        assert_eq!(list.ingest(telnet, LIMITS), SpotIngest::New);

        let mut from_pota = spot(SpotSource::Pota, "OH2XYZ", 14_074.5, NOW + 60);
        from_pota.awards = pota("FI-0001", NOW + 60);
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
            merged.awards,
            pota("FI-0001", NOW + 60),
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
        late.awards = pota("DE-0001", NOW - 120);
        assert_eq!(list.ingest(late, LIMITS), SpotIngest::Merged);
        assert_eq!(list[0].received_at, NOW);
        assert_eq!(list[0].spotter, "SP2NEW");
        assert_eq!(list[0].comment, "UP 2");
        assert_eq!(list[0].awards, pota("DE-0001", NOW - 120));
        assert_eq!(list[0].origin.source, SpotSource::Telnet);
        assert_eq!(list[0].origin.first_seen, NOW - 120);
    }

    /// Serwis WWFF trzyma spoty godzinami: stary spot nie cofa świeższego wpisu, a w każdej
    /// kolejności zostają referencje wszystkich programów.
    #[test]
    fn v160_3a_an_old_wwff_spot_adds_its_reference_and_nothing_else() {
        let from = |source, program: AwardProgram, reference: &str, at| {
            let mut spot = spot(source, "N0TST", 14_062.0, at);
            spot.awards = SpotAwards::one(program, reference, at);
            spot.comment = format!("{} {reference}", program.label());
            spot
        };
        let pota = from(SpotSource::Pota, AwardProgram::Pota, "US-0001", NOW);
        for age in [60, 3 * DEDUP_WINDOW_SECS] {
            let wwff = from(SpotSource::Wwff, AwardProgram::Wwff, "KFF-0001", NOW - age);
            for order in [[&pota, &wwff], [&wwff, &pota]] {
                let mut list = SpotAggregator::new();
                for spot in order {
                    list.ingest(spot.clone(), LIMITS);
                }
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].received_at, NOW, "{age}");
                assert_eq!(list[0].comment, "POTA US-0001");
                let names: Vec<_> = list[0].awards.iter().map(|a| &a.reference).collect();
                assert_eq!(names, ["US-0001", "KFF-0001"]);
            }
        }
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
        first.awards = pota("US-0001", NOW);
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
        assert_eq!(list[0].awards, pota("US-0001", NOW));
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

    /// `1A.1`: cykliczne pobrania tej samej aktywacji z API POTA (to samo źródło i ten sam
    /// zgłaszający) to jedno zgłoszenie; licznik rośnie dopiero przy nowym zgłaszającym albo
    /// nowym źródle, a powtórzenie odświeża czas wpisu.
    #[test]
    fn repeated_polls_of_one_activation_count_as_one_report() {
        let mut list = SpotAggregator::new();
        for poll in 0..6 {
            let mut activation = spot(SpotSource::Pota, "N0POTA", 14_062.0, NOW + poll * 120);
            activation.spotter = "N0POTA".to_string();
            activation.awards = pota("US-0001", NOW + poll * 120);
            list.ingest(activation, LIMITS);
        }
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].origin.reports, 1, "six polls, one report");
        assert_eq!(
            list[0].received_at,
            NOW + 5 * 120,
            "a repeat refreshes the time"
        );

        let mut telnet = spot(SpotSource::Telnet, "N0POTA", 14_062.1, NOW + 700);
        telnet.spotter = "SP2BBB".to_string();
        list.ingest(telnet.clone(), LIMITS);
        assert_eq!(list[0].origin.reports, 2, "a second spotter on Telnet");
        telnet.received_at = NOW + 760;
        telnet.spotter = " sp2bbb ".to_string();
        list.ingest(telnet, LIMITS);
        assert_eq!(list[0].origin.reports, 2, "the same Telnet spotter again");
        assert_eq!(list[0].received_at, NOW + 760);

        let mut same_spotter_other_source = spot(SpotSource::Sota, "N0POTA", 14_062.0, NOW + 800);
        same_spotter_other_source.spotter = "N0POTA".to_string();
        list.ingest(same_spotter_other_source, LIMITS);
        assert_eq!(
            list[0].origin.reports, 3,
            "the same spotter from another source"
        );
        assert_eq!(list[0].awards, pota("US-0001", NOW + 600));
    }

    /// Stan licznika jest ograniczony: tablica par ma stały rozmiar, każda nowa para liczy się
    /// raz, a odciski są deterministyczne i rozróżniają źródło oraz zgłaszającego.
    #[test]
    fn the_reporter_state_is_bounded_and_deterministic() {
        assert_eq!(
            SpotReporters::fingerprint(SpotSource::Telnet, " sp2bbb "),
            SpotReporters::fingerprint(SpotSource::Telnet, "SP2BBB")
        );
        assert_ne!(
            SpotReporters::fingerprint(SpotSource::Telnet, "SP2BBB"),
            SpotReporters::fingerprint(SpotSource::Pota, "SP2BBB")
        );
        let mut list = SpotAggregator::new();
        let spotters = MAX_TRACKED_REPORTERS as i64 + 24;
        for n in 0..spotters {
            let mut report = spot(SpotSource::Telnet, "VP8DX", 14_020.0, NOW + n);
            report.spotter = format!("DL{n}ZZ");
            list.ingest(report, LIMITS);
            assert!(list[0].origin.reporters.len() <= MAX_TRACKED_REPORTERS);
        }
        assert_eq!(
            i64::from(list[0].origin.reports),
            spotters,
            "different spotters"
        );
        assert_eq!(list[0].origin.reporters.len(), MAX_TRACKED_REPORTERS);
        let mut recent = spot(SpotSource::Telnet, "VP8DX", 14_020.0, NOW + spotters);
        recent.spotter = format!("DL{}ZZ", spotters - 1);
        list.ingest(recent, LIMITS);
        assert_eq!(
            i64::from(list[0].origin.reports),
            spotters,
            "a remembered spotter is not counted twice"
        );
    }

    /// `1B`: `reports` to liczba skimmerów, które słyszą stację; ponowne zgłoszenia tych samych
    /// skimmerów (RBN powtarza je co kilka minut) nie zwiększają licznika.
    #[test]
    fn rbn_reports_count_the_skimmers_that_hear_the_station() {
        for skimmers in [5_i64, 60] {
            let mut list = SpotAggregator::new();
            for round in 0..3 {
                for n in 0..skimmers {
                    let mut heard = spot(SpotSource::Rbn, "K0TST", 14_025.0, NOW + round * 600 + n);
                    heard.spotter = format!("DK{n}TST-#");
                    heard.is_skimmer = true;
                    list.ingest(heard, LIMITS);
                }
            }
            assert_eq!(list.len(), 1);
            assert_eq!(i64::from(list[0].origin.reports), skimmers);
        }
    }

    fn heard(line: &str, at: i64) -> DxSpot {
        let mut spot = crate::cluster::telnet::parse_dx_spot(line).expect(line);
        spot.received_at = at;
        spot
    }

    /// `1B`: wpis z wielu skimmerów ma najlepszy SNR (i skimmer, który go dał), najświeższą
    /// prędkość i liczbę różnych skimmerów; spóźnione zgłoszenie nie cofa prędkości.
    #[test]
    fn reports_of_many_skimmers_keep_the_best_snr_and_the_freshest_speed() {
        use crate::cluster::rbn::SpeedUnit::Wpm;
        let mut list = SpotAggregator::new();
        for (line, at) in [
            (
                "DX de DK1TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z",
                NOW,
            ),
            (
                "DX de W0TST-2-#: 14025.0 K0TST CW 31 dB 23 WPM CQ 1415Z",
                NOW + 5,
            ),
            (
                "DX de DK2TST-#: 14025.1 K0TST CW 8 dB 24 WPM CQ 1416Z",
                NOW + 60,
            ),
            (
                "DX de DK1TST-#: 14025.1 K0TST CW 14 dB 25 WPM CQ 1420Z",
                NOW + 300,
            ),
            (
                "DX de DK3TST-#: 14025.1 K0TST CW 5 dB 19 WPM CQ 1414Z",
                NOW - 60,
            ),
        ] {
            assert!(list.ingest(heard(line, at), LIMITS).is_accepted());
        }
        assert_eq!(list.len(), 1);
        let rbn = list[0].rbn.as_deref().expect("skimmer data");
        assert_eq!(rbn.snr_db, Some(31));
        assert_eq!(rbn.skimmer, "W0TST-2");
        assert_eq!(rbn.speed, Some((25, Wpm)));
        assert_eq!(rbn.skimmers, 4, "DK1TST reported twice");
        assert_eq!(list[0].origin.reports, 4);
        assert_eq!(list[0].origin.source, SpotSource::Rbn);
        assert_eq!(list[0].spotter, "DK1TST-#");
    }

    const SPLIT_BY_A_HUMAN: &str = "DX de W0TST: 14025.0 K0TST UP 2 1415Z";
    const SKIMMER: &str = "DX de DK1TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z";

    fn wsjtx_decode(at: i64) -> DxSpot {
        let mut decode = spot(SpotSource::Wsjtx, "K0TST", 14_025.1, at);
        decode.spotter = "WSJT-X".to_string();
        decode.comment = "FT8 -05 dB CQ K0TST FN42".to_string();
        decode.is_skimmer = true;
        decode
    }

    /// `1B.1`: zgłoszenie automatyczne odświeża czas i częstotliwość, ale nie zastępuje
    /// komentarza ani zgłaszającego człowieka, w obu kolejnościach i także spóźnione.
    #[test]
    fn an_automatic_report_keeps_the_comment_and_the_spotter_of_a_human() {
        use crate::cluster::spot_info::{SplitHint, split_hint};
        for automatic in [|at| heard(SKIMMER, at), wsjtx_decode] {
            for (human_at, automatic_at) in [(NOW, NOW + 60), (NOW + 60, NOW)] {
                for human_first in [true, false] {
                    let human = heard(SPLIT_BY_A_HUMAN, human_at);
                    let (first, second) = if human_first {
                        (human, automatic(automatic_at))
                    } else {
                        (automatic(automatic_at), human)
                    };
                    let mut list = SpotAggregator::new();
                    list.ingest(first, LIMITS);
                    assert_eq!(list.ingest(second, LIMITS), SpotIngest::Merged);
                    let spot = &list[0];
                    assert_eq!(spot.comment, "UP 2");
                    assert_eq!(spot.spotter, "W0TST");
                    assert_eq!(spot.received_at, NOW + 60);
                    let fresh_khz = if automatic_at > human_at {
                        14_025.1
                    } else {
                        14_025.0
                    };
                    assert_eq!(spot.frequency_khz, fresh_khz);
                    assert_eq!(
                        split_hint(&spot.comment, 14_025_000),
                        Some(SplitHint::Tx(14_027_000))
                    );
                }
            }
        }
    }

    /// `1B.1`: ochrona trwa okno deduplikacji od ostatniego zgłoszenia człowieka, choć
    /// skimmery bez przerwy przedłużają życie wpisu; potem nieaktualny komentarz znika.
    #[test]
    fn the_comment_of_a_human_is_kept_only_for_the_deduplication_window() {
        for empty_comment in [false, true] {
            let mut list = SpotAggregator::new();
            list.ingest(heard(SPLIT_BY_A_HUMAN, NOW), LIMITS);
            for at in [300, 600, DEDUP_WINDOW_SECS] {
                list.ingest(heard(SKIMMER, NOW + at), LIMITS);
                assert_eq!(list[0].comment, "UP 2", "{at}");
            }
            let mut late = heard(SKIMMER, NOW + DEDUP_WINDOW_SECS + 1);
            if empty_comment {
                late.comment.clear();
            }
            let expected = late.comment.clone();
            assert_eq!(list.ingest(late, LIMITS), SpotIngest::Merged);
            assert_eq!(list[0].comment, expected);
            assert_eq!(list[0].spotter, "DK1TST-#");

            // Nowe zgłoszenie człowieka otwiera ochronę od nowa.
            list.ingest(heard(SPLIT_BY_A_HUMAN, NOW + 1000), LIMITS);
            list.ingest(heard(SKIMMER, NOW + 1800), LIMITS);
            assert_eq!(list[0].comment, "UP 2");
        }
    }

    /// `1B.1`: między ludźmi wygrywa nowsze zgłoszenie, także gdy starsze dotrze później albo
    /// między nimi był skimmer.
    #[test]
    fn the_newest_comment_of_a_human_wins() {
        let second = "DX de K9TST: 14025.0 K0TST UP 5 1416Z";
        let mut list = SpotAggregator::new();
        list.ingest(heard(SPLIT_BY_A_HUMAN, NOW), LIMITS);
        list.ingest(heard(SKIMMER, NOW + 300), LIMITS);
        list.ingest(heard(second, NOW + 100), LIMITS);
        assert_eq!((&*list[0].comment, &*list[0].spotter), ("UP 5", "K9TST"));
        assert_eq!(list[0].received_at, NOW + 300, "the entry is not older");
        list.ingest(heard(SPLIT_BY_A_HUMAN, NOW + 50), LIMITS);
        assert_eq!((&*list[0].comment, &*list[0].spotter), ("UP 5", "K9TST"));
        list.ingest(heard(SPLIT_BY_A_HUMAN, NOW + 400), LIMITS);
        assert_eq!((&*list[0].comment, &*list[0].spotter), ("UP 2", "W0TST"));
        // Człowiek bez komentarza nie kasuje splitu, a ochrona liczy się od jego zgłoszenia.
        let mut silent = heard(second, NOW + 1000);
        silent.comment.clear();
        list.ingest(silent, LIMITS);
        assert_eq!((&*list[0].comment, &*list[0].spotter), ("UP 2", "K9TST"));
        list.ingest(heard(SKIMMER, NOW + 1800), LIMITS);
        assert_eq!((&*list[0].comment, &*list[0].spotter), ("UP 2", "K9TST"));
    }

    /// `1B.1`: pusty komentarz człowieka nie blokuje komentarza skimmera, a tekst skimmera nie
    /// staje się przez to komentarzem człowieka.
    #[test]
    fn an_empty_comment_of_a_human_does_not_block_the_skimmer() {
        let human = |at| {
            let mut spot = heard(SPLIT_BY_A_HUMAN, at);
            spot.comment.clear();
            spot
        };
        let faster = "DX de DK2TST-#: 14025.1 K0TST CW 9 dB 30 WPM CQ 1416Z";
        let mut list = SpotAggregator::new();
        list.ingest(human(NOW), LIMITS);
        list.ingest(heard(SKIMMER, NOW + 10), LIMITS);
        assert!(list[0].comment.contains("22 WPM"), "{}", list[0].comment);
        assert_eq!(list[0].spotter, "DK1TST-#");
        list.ingest(human(NOW + 20), LIMITS);
        list.ingest(heard(faster, NOW + 30), LIMITS);
        assert!(list[0].comment.contains("30 WPM"), "{}", list[0].comment);
        assert!(!list[0].is_skimmer);
    }

    /// `1B.1`: spot człowieka odświeżony przez skimmer nie jest „spotem RBN” i nie odpada, gdy
    /// skimmery przepełnią swój limit; same skimmery nadal mają limit.
    #[test]
    fn a_human_spot_refreshed_by_rbn_does_not_count_towards_the_rbn_cap() {
        let mut list = SpotAggregator::new();
        list.ingest(heard(SPLIT_BY_A_HUMAN, NOW), LIMITS);
        list.ingest(heard(SKIMMER, NOW + 1), LIMITS);
        assert_eq!(list[0].origin.source, SpotSource::Rbn);
        for n in 0..400 {
            let mut skimmed = spot(SpotSource::Rbn, &format!("K{n}R"), 7_010.0, NOW + 2);
            skimmed.is_skimmer = true;
            list.ingest(skimmed, LIMITS);
        }
        let kept = list.iter().find(|spot| spot.dx_call == "K0TST");
        assert_eq!(kept.expect("the human spot").comment, "UP 2");
        assert_eq!(list.iter().filter(|spot| spot.is_skimmer).count(), 300);
        assert_eq!(list.len(), 301);
    }

    /// `1B`: zgłoszenie człowieka i skimmerów to jeden wpis człowieka z danymi RBN, niezależnie
    /// od kolejności; człowiek nie jest liczony jako skimmer.
    #[test]
    fn a_human_report_merged_with_rbn_stays_human_and_keeps_the_skimmer_data() {
        let skimmer = "DX de DK1TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z";
        let human = "DX de W0TST: 14025.0 K0TST UP 2 1415Z";
        for (first, second) in [(skimmer, human), (human, skimmer)] {
            let mut list = SpotAggregator::new();
            list.ingest(heard(first, NOW), LIMITS);
            list.ingest(heard(second, NOW + 30), LIMITS);
            assert_eq!(list.len(), 1);
            let spot = &list[0];
            assert!(!spot.is_skimmer, "the human report wins");
            assert_eq!(
                spot.origin.sources.iter().collect::<Vec<_>>(),
                [SpotSource::Telnet, SpotSource::Rbn]
            );
            assert_eq!(spot.origin.reports, 2);
            let rbn = spot.rbn.as_deref().expect("skimmer data");
            assert_eq!(rbn.snr_db, Some(12));
            assert_eq!(rbn.skimmers, 1);
        }
    }

    /// `1B`: po oknie scalania dane skimmerów poprzedniego wpisu nie przechodzą dalej.
    #[test]
    fn skimmer_data_does_not_outlive_the_deduplication_window() {
        let mut list = SpotAggregator::new();
        list.ingest(
            heard(
                "DX de DK1TST-#: 14025.1 K0TST CW 12 dB 22 WPM CQ 1415Z",
                NOW,
            ),
            LIMITS,
        );
        list.ingest(
            heard(
                "DX de W0TST: 14025.0 K0TST UP 2 1440Z",
                NOW + DEDUP_WINDOW_SECS + 1,
            ),
            LIMITS,
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].rbn, None);
    }

    /// `1B`: skimmery nie wypychają spotów ludzi — RBN zajmuje najwyżej 3/5 listy i nigdy
    /// więcej niż `MAX_RBN_SPOTS`.
    #[test]
    fn rbn_spots_are_capped_and_leave_room_for_other_sources() {
        for (max_spots, rbn_cap) in [(500, 300), (50, 30), (1, 1), (5000, MAX_RBN_SPOTS)] {
            let limits = SpotLimits {
                max_spots,
                ..LIMITS
            };
            let humans = max_spots.saturating_sub(rbn_cap).min(200);
            let mut list = SpotAggregator::new();
            for n in 0..humans {
                list.ingest(
                    spot(SpotSource::Telnet, &format!("SP{n}T"), 14_025.0, NOW),
                    limits,
                );
            }
            for n in 0..(MAX_RBN_SPOTS + 200) {
                let mut heard = spot(SpotSource::Rbn, &format!("K{n}R"), 7_010.0, NOW);
                heard.is_skimmer = true;
                list.ingest(heard, limits);
            }
            assert_eq!(list.count_of(SpotSource::Rbn), rbn_cap, "{max_spots}");
            assert_eq!(list.count_of(SpotSource::Telnet), humans, "{max_spots}");
            assert_eq!(list[0].dx_call, format!("K{}R", MAX_RBN_SPOTS + 199));
        }
    }

    /// `1A.1`: wyłączenie źródła usuwa tylko wpisy zgłoszone wyłącznie przez nie; wpis
    /// scalony z innym źródłem zostaje, a usunięcie podnosi wersję (`B-14`).
    #[test]
    fn removing_a_source_drops_only_its_own_entries_and_moves_the_version() {
        let mut list = SpotAggregator::new();
        list.ingest(spot(SpotSource::Wsjtx, "JA1FT8", 14_074.5, NOW), LIMITS);
        list.ingest(spot(SpotSource::Telnet, "DL1XYZ", 14_075.0, NOW), LIMITS);
        list.ingest(
            spot(SpotSource::Wsjtx, "DL1XYZ", 14_075.5, NOW + 15),
            LIMITS,
        );
        list.ingest(spot(SpotSource::Wsjtx, "VK2FT4", 7_047.5, NOW + 30), LIMITS);
        list.ingest(spot(SpotSource::Pota, "K1POTA", 14_062.0, NOW + 30), LIMITS);
        assert_eq!(list.len(), 4);
        let before = list.version();

        assert_eq!(list.remove_source_only(SpotSource::Wsjtx), 2);
        assert!(list.version() > before);
        let calls: Vec<&str> = list.iter().map(|s| s.dx_call.as_str()).collect();
        assert_eq!(calls, vec!["K1POTA", "DL1XYZ"]);
        assert_eq!(
            list[1].origin.source,
            SpotSource::Wsjtx,
            "the merged entry stays although its last report came from WSJT-X"
        );

        let after = list.version();
        assert_eq!(list.remove_source_only(SpotSource::Wsjtx), 0);
        assert_eq!(list.version(), after, "nothing removed, no new version");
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
            let source = SpotSource::ALL[(next() % 8) as usize];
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
