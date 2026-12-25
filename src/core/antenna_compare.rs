// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Porównanie anten i mocy (`v1.6.0` #3, `3B`): różnica SNR u tego samego odbiorcy przed
//! przełączeniem i po nim. Opis metody i źródła: `docs/ANTENNA_COMPARISON.md`.
//!
//! Para to dwa zgłoszenia z tego samego źródła, od tego samego odbiorcy, z tym samym znakiem,
//! pasmem i emisją, ale z innym stanem nadawania. SNR z PSK Reporter i RBN nigdy nie tworzą
//! pary ani wspólnego wyniku. Nadawania są kolejne, a nie równoczesne, więc różnica zawiera też
//! zmianę propagacji.

use crate::core::hearing::map::{SECTORS, sector_of};
use crate::core::hearing::{Heard, HeardSource, MAX_AGE_SECS, MAX_AHEAD_SECS, band_order};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet, VecDeque};

/// Najwięcej zgłoszeń w historii; ustępują te, które przyszły najwcześniej.
pub const MAX_HISTORY: usize = 10_000;
/// Mniej odbiorców z niezerową różnicą to za mało na werdykt.
pub const MIN_RECEIVERS: usize = 6;
/// Domyślna i największa odległość w czasie między zgłoszeniami pary.
pub const PAIR_MINUTES: u16 = 15;
pub const MAX_PAIR_MINUTES: u16 = 60;
/// RBN: węzeł pomija stację, którą już zgłosił w pobliżu tej częstotliwości, przez 10 minut.
pub const RBN_REPEAT_SECS: i64 = 600;
pub const RBN_SHIFT_HZ: u64 = 300;

/// O ile sekund czas zgłoszenia może się różnić od chwili nadawania.
///
/// - RBN: węzeł klastra podaje czas z dokładnością do minuty, a program zna chwilę, gdy spot
///   przyszedł, czyli po dekodowaniu i przesłaniu: minuta i pół minuty zapasu.
/// - PSK Reporter: `flowStartSeconds` ma sekundy, ale zgłoszenie dotyczy całego okresu
///   nadawania, a zegar odbiorcy bywa niedokładny: pół minuty, przy emisjach z okresem do dwóch
///   minut dwie minuty, a przy tych, których okres bywa dłuższy, pięć minut.
#[must_use]
pub fn time_error_secs(source: HeardSource, mode: &str) -> i64 {
    match source {
        HeardSource::Rbn => 90,
        HeardSource::PskReporter => match mode.trim().to_ascii_uppercase().as_str() {
            "WSPR" | "JT65" | "JT9" => 120,
            "FST4" | "FST4W" | "Q65" => 300,
            _ => 30,
        },
    }
}

/// Historia zgłoszeń własnego znaku, także powtórzonych przez tego samego odbiorcę.
#[derive(Debug, Clone, Default)]
pub struct History {
    reports: VecDeque<Heard>,
    known: HashSet<(HeardSource, String, String, u64, i64, String)>,
    version: u64,
}

fn identity(report: &Heard) -> (HeardSource, String, String, u64, i64, String) {
    (
        report.source,
        report.receiver.clone(),
        report.sender.clone(),
        report.frequency_hz,
        report.at,
        report.mode.clone(),
    )
}

impl History {
    #[must_use]
    pub fn len(&self) -> usize {
        self.reports.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reports.is_empty()
    }

    /// Rośnie przy każdej zmianie.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    pub fn iter(&self) -> impl Iterator<Item = &Heard> {
        self.reports.iter()
    }

    /// Dokłada zgłoszenia z ostatniej doby; to samo zgłoszenie drugi raz nic nie zmienia.
    pub fn extend<'a>(&mut self, reports: impl IntoIterator<Item = &'a Heard>, now: i64) {
        let before = self.version;
        for report in reports {
            let times = now - MAX_AGE_SECS..=now + MAX_AHEAD_SECS;
            if !times.contains(&report.at) || !self.known.insert(identity(report)) {
                continue;
            }
            if self.reports.len() >= MAX_HISTORY
                && let Some(oldest) = self.reports.pop_front()
            {
                self.known.remove(&identity(&oldest));
            }
            self.reports.push_back(report.clone());
            self.version = before + 1;
        }
    }

    /// Usuwa zgłoszenia starsze niż doba i, po cofnięciu zegara, te z przyszłości.
    pub fn prune(&mut self, now: i64) {
        let times = now - MAX_AGE_SECS..=now + MAX_AHEAD_SECS;
        self.retain(|report| times.contains(&report.at));
    }

    /// Zostawia tylko pasujące zgłoszenia (np. po zmianie znaku stacji).
    pub fn retain(&mut self, keep: impl Fn(&Heard) -> bool) {
        let before = self.reports.len();
        self.reports.retain(|report| keep(report));
        if self.reports.len() != before {
            self.known = self.reports.iter().map(identity).collect();
            self.version += 1;
        }
    }
}

/// Kiedy operator przełączał stan nadawania; `None` to czas, gdy stan jest nieznany.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    switches: Vec<(i64, Option<String>)>,
    version: u64,
}

impl Timeline {
    /// Ustawia stan od chwili `now`. Po cofnięciu zegara późniejsze wpisy tracą sens.
    pub fn switch(&mut self, now: i64, state: Option<String>) {
        self.switches.retain(|(at, _)| *at < now);
        if self.current() != state.as_deref() || self.switches.is_empty() {
            self.switches.push((now, state));
        }
        // Granica doby: zostaje jeszcze stan, który wtedy obowiązywał.
        let old = |(at, _): &(i64, Option<String>)| *at < now - MAX_AGE_SECS;
        let extra = self.switches.iter().take_while(|s| old(s)).count();
        self.switches.drain(..extra.saturating_sub(1));
        self.version += 1;
    }

    #[must_use]
    pub fn current(&self) -> Option<&str> {
        self.switches.last()?.1.as_deref()
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Kiedy ustawiono obecny stan.
    #[must_use]
    pub fn since(&self) -> Option<i64> {
        self.switches.last().map(|(at, _)| *at)
    }

    /// Stan w chwili zgłoszenia.
    fn at(&self, report: &Heard) -> Moment<'_> {
        let error = time_error_secs(report.source, &report.mode);
        let next = self.switches.partition_point(|(at, _)| *at <= report.at);
        let Some((since, state)) = next.checked_sub(1).map(|i| &self.switches[i]) else {
            return Moment::Unknown;
        };
        let after = self.switches.get(next).map(|(at, _)| at - report.at);
        if report.at - since < error || after.is_some_and(|secs| secs < error) {
            return Moment::NearSwitch;
        }
        state.as_deref().map_or(Moment::Unknown, Moment::State)
    }
}

#[derive(Debug, PartialEq)]
enum Moment<'a> {
    State(&'a str),
    /// Za blisko przełączenia: nie wiadomo, której anteny dotyczy.
    NearSwitch,
    Unknown,
}

/// Wynik werdyktu dla jednego pasma i źródła.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    TooFewData,
    NoClearDifference,
    BetterA,
    BetterB,
}

/// Jeden kierunek: ilu odbiorców i mediana różnic w dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectorResult {
    pub receivers: usize,
    pub median_db: f64,
}

/// Wynik na jednym paśmie z jednego źródła. Różnica to B minus A, w dB.
#[derive(Debug, Clone, PartialEq)]
pub struct BandResult {
    pub band: &'static str,
    pub source: HeardSource,
    pub pairs: usize,
    pub receivers: usize,
    /// Mediana po odbiorcach z median różnic u każdego z nich.
    pub median_db: f64,
    /// Środkowa połowa wyników odbiorców.
    pub middle_db: (f64, f64),
    pub better_a: usize,
    pub better_b: usize,
    pub equal: usize,
    /// Dokładny dwustronny test znaków po odbiorcach z niezerową różnicą.
    pub p_value: f64,
    pub verdict: Verdict,
    pub sectors: [Option<SectorResult>; SECTORS],
}

/// Porównanie dwóch stanów i to, czego nie dało się użyć.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Comparison {
    pub bands: Vec<BandResult>,
    /// Zgłoszenia za blisko przełączenia.
    pub near_switch: usize,
    pub without_snr: usize,
    /// Zgłoszenia w stanie A albo B, dla których zabrakło pary.
    pub unpaired: usize,
}

/// Różnice u jednego odbiorcy.
struct Receiver {
    median_db: f64,
    pairs: usize,
    azimuth: Option<f64>,
}

type PairKey<'a> = (HeardSource, &'static str, &'a str, &'a str, &'a str);

#[derive(Default)]
struct Samples<'a> {
    a: Vec<(i64, i16)>,
    b: Vec<(i64, i16)>,
    any: Option<&'a Heard>,
}

/// Porównuje stany `a` i `b`. `azimuth` podaje kierunek do odbiorcy, gdy jest znany.
#[must_use]
pub fn compare<'a>(
    reports: impl IntoIterator<Item = &'a Heard>,
    timeline: &Timeline,
    (a, b): (&str, &str),
    pair_secs: i64,
    azimuth: impl Fn(&Heard) -> Option<f64>,
) -> Comparison {
    let mut out = Comparison::default();
    let mut samples: BTreeMap<PairKey<'a>, Samples<'a>> = BTreeMap::new();
    for report in reports {
        let state = match timeline.at(report) {
            Moment::State(state) if state == a || state == b => state,
            Moment::NearSwitch => {
                out.near_switch += 1;
                continue;
            }
            Moment::State(_) | Moment::Unknown => continue,
        };
        let band = report.band();
        if band.is_empty() {
            continue;
        }
        let Some(snr) = report.snr_db else {
            out.without_snr += 1;
            continue;
        };
        let key = (
            report.source,
            band,
            report.receiver.as_str(),
            report.sender.as_str(),
            report.mode.as_str(),
        );
        let sample = samples.entry(key).or_default();
        sample.any = Some(report);
        let side = if state == a {
            &mut sample.a
        } else {
            &mut sample.b
        };
        side.push((report.at, snr));
    }

    // Ten sam odbiorca w kilku emisjach albo ze znakiem `/P` to nadal jeden głos.
    let mut receivers: BTreeMap<(usize, &'static str, HeardSource, &str), Vec<f64>> =
        BTreeMap::new();
    let mut places: BTreeMap<&str, Option<f64>> = BTreeMap::new();
    for ((source, band, receiver, _, _), sample) in &mut samples {
        let differences = pair_differences(&mut sample.a, &mut sample.b, pair_secs);
        out.unpaired += sample.a.len() + sample.b.len() - 2 * differences.len();
        if differences.is_empty() {
            continue;
        }
        let key = (band_order(band), *band, *source, *receiver);
        receivers.entry(key).or_default().extend(differences);
        let place = places.entry(receiver).or_default();
        *place = place.or_else(|| azimuth(sample.any?));
    }

    let mut bands: BTreeMap<(usize, &'static str, HeardSource), Vec<Receiver>> = BTreeMap::new();
    for ((order, band, source, receiver), mut differences) in receivers {
        let found = Receiver {
            pairs: differences.len(),
            median_db: median(&mut differences),
            azimuth: places.get(receiver).copied().flatten(),
        };
        bands.entry((order, band, source)).or_default().push(found);
    }
    let bands = bands.iter();
    let results = bands.map(|((_, band, source), found)| band_result(band, *source, found));
    out.bands = results.collect();
    out
}

/// Różnice B − A par najbliższych w czasie; każde zgłoszenie jest najwyżej w jednej parze.
/// Kolejność danych nie ma znaczenia.
fn pair_differences(a: &mut [(i64, i16)], b: &mut [(i64, i16)], pair_secs: i64) -> Vec<f64> {
    a.sort_unstable();
    b.sort_unstable();
    let mut candidates: Vec<(i64, i64, i64, usize, usize)> = Vec::new();
    for (i, (at, _)) in a.iter().enumerate() {
        let first = b.partition_point(|(other, _)| *other < at - pair_secs);
        for (j, (other, _)) in b.iter().enumerate().skip(first) {
            if *other > at + pair_secs {
                break;
            }
            candidates.push(((other - at).abs(), *at, *other, i, j));
        }
    }
    candidates.sort_unstable();
    let (mut used_a, mut used_b) = (vec![false; a.len()], vec![false; b.len()]);
    let mut differences = Vec::new();
    for (_, _, _, i, j) in candidates {
        if !used_a[i] && !used_b[j] {
            (used_a[i], used_b[j]) = (true, true);
            differences.push(f64::from(b[j].1) - f64::from(a[i].1));
        }
    }
    differences
}

fn band_result(band: &'static str, source: HeardSource, receivers: &[Receiver]) -> BandResult {
    let mut medians: Vec<f64> = receivers.iter().map(|r| r.median_db).collect();
    let count = |test: fn(&f64) -> bool| medians.iter().filter(|db| test(db)).count();
    let (better_a, better_b) = (count(|db| *db < 0.0), count(|db| *db > 0.0));
    let p_value = sign_test(better_a, better_b);
    let verdict = if better_a + better_b < MIN_RECEIVERS {
        Verdict::TooFewData
    } else if p_value >= 0.05 {
        Verdict::NoClearDifference
    } else if better_a > better_b {
        Verdict::BetterA
    } else {
        Verdict::BetterB
    };
    let mut by_sector: [Vec<f64>; SECTORS] = Default::default();
    for receiver in receivers {
        if let Some(azimuth) = receiver.azimuth {
            by_sector[sector_of(azimuth)].push(receiver.median_db);
        }
    }
    let sectors = by_sector.map(|mut medians| {
        (!medians.is_empty()).then(|| SectorResult {
            receivers: medians.len(),
            median_db: median(&mut medians),
        })
    });
    BandResult {
        band,
        source,
        pairs: receivers.iter().map(|r| r.pairs).sum(),
        receivers: receivers.len(),
        median_db: median(&mut medians),
        middle_db: (quantile(&medians, 0.25), quantile(&medians, 0.75)),
        better_a,
        better_b,
        equal: receivers.len() - better_a - better_b,
        p_value,
        verdict,
        sectors,
    }
}

/// Mediana; porządkuje dane.
fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    quantile(values, 0.5)
}

/// Kwantyl uporządkowanych danych, z interpolacją między sąsiadami.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn quantile(sorted: &[f64], part: f64) -> f64 {
    let Some(last) = sorted.len().checked_sub(1) else {
        return 0.0;
    };
    let place = part * last as f64;
    let below = place.floor() as usize;
    let above = (below + 1).min(last);
    sorted[below] + (sorted[above] - sorted[below]) * (place - below as f64)
}

/// Dokładny dwustronny test znaków: szansa na co najmniej tak nierówny podział, gdyby obie
/// strony były tak samo dobre.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn sign_test(minus: usize, plus: usize) -> f64 {
    let (n, less) = (minus + plus, minus.min(plus));
    if n == 0 {
        return 1.0;
    }
    // Logarytmy, bo przy tysiącu odbiorców 2^-n nie mieści się w `f64`.
    let mut term = -(n as f64) * std::f64::consts::LN_2;
    let mut sum = term.exp();
    for i in 1..=less {
        term += ((n + 1 - i) as f64 / i as f64).ln();
        sum += term.exp();
    }
    (2.0 * sum).min(1.0)
}

/// Za ile sekund skimmery RBN znów mogą zgłosić stację na `frequency_hz`; `None`, gdy nic nie
/// przeszkadza.
#[must_use]
pub fn rbn_wait_secs<'a>(
    reports: impl IntoIterator<Item = &'a Heard>,
    frequency_hz: u64,
    now: i64,
) -> Option<i64> {
    let near = |report: &&Heard| {
        report.source == HeardSource::Rbn
            && report.frequency_hz.abs_diff(frequency_hz) < RBN_SHIFT_HZ
    };
    let waits = reports.into_iter().filter(near);
    let waits = waits.map(|report| report.at.min(now) + RBN_REPEAT_SECS - now);
    waits.max().filter(|secs| *secs > 0)
}

#[cfg(test)]
#[path = "antenna_compare_tests.rs"]
mod tests;
