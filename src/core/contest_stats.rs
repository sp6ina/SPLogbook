// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Statystyki kontestowe: metr tempa QSO/h, historia tempa do wykresu oraz
//! macierz mnożników per pasmo z podświetleniem potrzebnych mnożników.

use crate::core::bandplan::band_key;
use crate::core::qso::QsoRecord;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;

/// Konwertuje datę i czas QSO na uniksowy znacznik czasu (sekundy, UTC).
/// Obsługuje formaty ADIF: `YYYY-MM-DD`/`YYYYMMDD` oraz `HH:MM:SS`/`HHMMSS`.
pub fn qso_epoch_secs(q: &QsoRecord) -> Option<i64> {
    let d = q.qso_date.trim();
    let date = if d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()) {
        Date::strptime("%Y%m%d", d).ok()
    } else {
        Date::strptime("%Y-%m-%d", d).ok()
    }?;

    let t: String = q.time_on.trim().chars().filter(|c| *c != ':').collect();
    let time = match t.len() {
        6 if t.bytes().all(|b| b.is_ascii_digit()) => Time::strptime("%H%M%S", &t).ok(),
        4 if t.bytes().all(|b| b.is_ascii_digit()) => Time::strptime("%H%M", &t).ok(),
        _ => None,
    }
    .unwrap_or(Time::midnight());

    TimeZone::UTC
        .to_timestamp(date.to_datetime(time))
        .ok()
        .map(jiff::Timestamp::as_second)
}

/// Wynik pomiaru tempa pracy w kontescie.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RateStats {
    pub now_secs: i64,
    /// Liczba QSO w ostatnich 1/5/10/60 minutach.
    pub last_1m: u32,
    pub last_5m: u32,
    pub last_10m: u32,
    pub last_60m: u32,
    /// Historia tempa: 60 kubełków po 1 minucie, od najstarszego do najnowszego.
    pub per_minute: Vec<u32>,
}

impl RateStats {
    /// Tempo ekstrapolowane na godzinę (QSO/h) dla okna 1 minuty.
    pub fn rate_1m(&self) -> u32 {
        self.last_1m.saturating_mul(60)
    }
    /// Tempo ekstrapolowane na godzinę (QSO/h) dla okna 5 minut.
    pub fn rate_5m(&self) -> u32 {
        self.last_5m.saturating_mul(12)
    }
    /// Tempo ekstrapolowane na godzinę (QSO/h) dla okna 10 minut.
    pub fn rate_10m(&self) -> u32 {
        self.last_10m.saturating_mul(6)
    }
    /// Tempo rzeczywiste (QSO/h) dla okna 60 minut.
    pub fn rate_60m(&self) -> u32 {
        self.last_60m
    }
}

/// Number of leading rows of a newest-first journal that can count towards the rate meter:
/// every row dated on the previous UTC day or later (the 60-minute window can cross midnight).
pub fn rate_window_len(rows_newest_first: &[QsoRecord], now_secs: i64) -> usize {
    let Ok(cutoff) = jiff::Timestamp::from_second(now_secs - 86_400) else {
        return rows_newest_first.len();
    };
    let cutoff = cutoff.strftime("%Y%m%d").to_string();
    rows_newest_first.partition_point(|q| q.qso_date.replace('-', "") >= cutoff)
}

/// Oblicza metr tempa dla podanych QSO względem `now_secs` (uniksowy czas UTC).
pub fn compute_rate(qsos: &[QsoRecord], now_secs: i64) -> RateStats {
    let mut stats = RateStats {
        now_secs,
        per_minute: vec![0u32; 60],
        ..Default::default()
    };

    for q in qsos {
        let Some(ts) = qso_epoch_secs(q) else {
            continue;
        };
        let age = now_secs - ts;
        if age < 0 {
            continue;
        }
        if age <= 60 {
            stats.last_1m += 1;
        }
        if age <= 300 {
            stats.last_5m += 1;
        }
        if age <= 600 {
            stats.last_10m += 1;
        }
        if age <= 3600 {
            stats.last_60m += 1;
            let bucket = (age / 60) as usize;
            if bucket < 60 {
                stats.per_minute[59 - bucket] += 1;
            }
        }
    }

    stats
}

/// Rodzaj mnożnika w kontescie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultKind {
    /// Kraje DXCC (`dxcc`).
    Dxcc,
    /// Strefy CQ (`cqz`), pełny zbiór 1..=40.
    CqZone,
    /// Stany/prowincje/obwody (`state`).
    State,
    /// Lokatory (`gridsquare`, 4 znaki).
    Grid,
    /// Referencje IOTA (`iota`).
    Iota,
    /// Prefiksy znaków (WPX).
    Prefix,
    /// Kraj × pasmo (np. BARTG).
    DxccPerBand,
    /// Strefy ITU albo skróty stacji HQ / urzędników IARU (IARU HF Championship).
    ItuZoneOrHq,
    /// Brak mnożnika (konkursy tylko punktowe).
    None,
}

impl MultKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MultKind::Dxcc => "DXCC",
            MultKind::CqZone => "CQ Zone",
            MultKind::State => "State/Prov",
            MultKind::Grid => "Grid",
            MultKind::Iota => "IOTA",
            MultKind::Prefix => "Prefix",
            MultKind::DxccPerBand => "DXCC/Band",
            MultKind::ItuZoneOrHq => "ITU Zone/HQ",
            MultKind::None => "None",
        }
    }
}

/// Wyciąga wartość mnożnika z rekordu QSO dla danego rodzaju.
pub fn mult_value(kind: MultKind, q: &QsoRecord) -> Option<String> {
    match kind {
        MultKind::Dxcc => q.dxcc.map(|d| d.to_string()),
        MultKind::CqZone => q.cqz.map(|z| format!("{z:02}")),
        MultKind::State => q.state.clone(),
        MultKind::Grid => q.gridsquare.as_ref().map(|g| g.chars().take(4).collect()),
        MultKind::Iota => q.iota.clone(),
        MultKind::Prefix => {
            let prefix = crate::core::prefix::extract_wpx_prefix(&q.callsign);
            if prefix.is_empty() {
                None
            } else {
                Some(prefix)
            }
        }
        MultKind::DxccPerBand => q.dxcc.map(|d| format!("{}-{}", d, band_key(&q.band))),
        MultKind::ItuZoneOrHq => crate::core::contest_rules::iaru_mult_label(q),
        MultKind::None => None,
    }
}

/// Macierz mnożników: wiersze = pasma, kolumny = mnożniki.
///
/// Każda komórka `worked` przyjmuje:
/// - `2` — mnożnik zaliczony na tym paśmie (zielony),
/// - `1` — mnożnik zaliczony gdzie indziej, dostępny na tym paśmie (żółty),
/// - `0` — mnożnik nigdy niezliczony (szary = potrzebny).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MultMatrix {
    pub bands: Vec<String>,
    pub columns: Vec<String>,
    pub worked: Vec<Vec<u8>>,
}

impl MultMatrix {
    /// Liczba mnożników nigdy niezliczonych (potrzebnych) w całej macierzy.
    pub fn needed_count(&self) -> usize {
        self.columns
            .iter()
            .enumerate()
            .filter(|(ci, _)| self.worked.iter().all(|row| row[*ci] == 0))
            .count()
    }
}

/// Buduje macierz mnożników dla pasm `bands` i listy QSO.
pub fn compute_mult_matrix(kind: MultKind, bands: &[&str], qsos: &[QsoRecord]) -> MultMatrix {
    let mut columns_set: Vec<String> = Vec::new();

    let push_col = |columns_set: &mut Vec<String>, value: String| {
        if !columns_set.contains(&value) {
            columns_set.push(value);
        }
    };

    // Zbiór mnożników z QSO + (dla stref CQ) pełny zestaw 1..=40.
    for q in qsos {
        if let Some(v) = mult_value(kind, q) {
            push_col(&mut columns_set, v);
        }
    }
    if kind == MultKind::CqZone {
        for z in 1..=40u32 {
            push_col(&mut columns_set, format!("{z:02}"));
        }
    }

    columns_set.sort();

    let band_rows: Vec<String> = bands.iter().map(std::string::ToString::to_string).collect();

    let mut worked = vec![vec![0u8; columns_set.len()]; band_rows.len()];

    for q in qsos {
        let Some(v) = mult_value(kind, q) else {
            continue;
        };
        let Some(col) = columns_set.iter().position(|c| *c == v) else {
            continue;
        };
        let Some(row) = band_rows
            .iter()
            .position(|b| b.eq_ignore_ascii_case(&q.band))
        else {
            continue;
        };
        worked[row][col] = 2; // zaliczony na tym paśmie
    }

    // Oznacz mnożniki dostępne na danym paśmie, ale zaliczone gdzie indziej.
    for col in 0..columns_set.len() {
        let worked_somewhere = worked.iter().any(|row| row[col] == 2);
        if worked_somewhere {
            for row in worked.iter_mut().take(band_rows.len()) {
                if row[col] == 0 {
                    row[col] = 1;
                }
            }
        }
    }

    MultMatrix {
        bands: band_rows,
        columns: columns_set,
        worked,
    }
}

/// Podsumowanie punktacji zawodów (Scoreboard).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scoreboard {
    pub qsos: u32,
    pub points: u32,
    pub mults: u32,
    pub total: u32,
}

/// Oblicza czyste podsumowanie punktacji kontestu (Scoreboard) na podstawie nazwy zawodów,
/// listy reguł niestandardowych, rekordów QSO oraz własnego DXCC i CQ Zone.
///
/// Przed wyliczeniem punktów i mnożników rekordy są porządkowane w kanonicznym porządku
/// chronologicznym rosnącym (`canonical_qso_sort_key`, zgodnym z `ORDER_CHRONO_ASC` i `cabrillo::build`),
/// dzięki czemu deduplikacja zawsze zalicza pierwsze chronologicznie QSO od początku zawodów.
pub fn compute_scoreboard(
    contest_name: &str,
    custom_contests: &[crate::core::station::CustomContest],
    qsos: &[QsoRecord],
    my_dxcc: u32,
    my_cqzone: u8,
) -> Scoreboard {
    let mut ordered_qsos = qsos.to_vec();
    ordered_qsos.sort_by_key(crate::core::cabrillo::canonical_qso_sort_key);
    let qsos = ordered_qsos.as_slice();

    if let Some(contest) = custom_contests.iter().find(|c| c.name == contest_name) {
        let mut points = 0;
        let mut multipliers = std::collections::HashSet::new();
        let mut seen = std::collections::HashSet::new();
        let on_a_band = |qso: &&QsoRecord| {
            let mut bands = contest.bands.iter();
            contest.bands.is_empty() || bands.any(|b| b.eq_ignore_ascii_case(qso.band.trim()))
        };
        for qso in qsos.iter().filter(on_a_band) {
            // Stacja liczy się raz na paśmie, tak jak w ostrzeżeniu o duplikacie.
            let station = qso.callsign.trim().to_uppercase();
            if !seen.insert((station, band_key(qso.band.trim()))) {
                continue;
            }
            points += contest.points_per_qso;
            if let Some(d) = qso.dxcc {
                multipliers.insert(d.to_string());
            } else if let Some(z) = qso.cqz {
                multipliers.insert(z.to_string());
            } else if !qso.rst_rcvd.is_empty() {
                multipliers.insert(qso.rst_rcvd.clone());
            }
        }
        let mult_count = multipliers.len() as u32;
        Scoreboard {
            qsos: qsos.len() as u32,
            points,
            mults: mult_count,
            total: points * mult_count,
        }
    } else if let Some(profile) =
        crate::core::contest_rules::ContestProfile::from_name(contest_name)
    {
        if let Ok((points, mults, total)) = profile.score_qsos(qsos, my_dxcc, my_cqzone) {
            Scoreboard {
                qsos: qsos.len() as u32,
                points,
                mults,
                total,
            }
        } else {
            Scoreboard::default()
        }
    } else if crate::core::contest_rules::score_rule_verified(contest_name) {
        if let Some(rule_idx) = crate::core::contest_rules::RULES
            .iter()
            .position(|r| r.name.eq_ignore_ascii_case(contest_name))
        {
            let active_rule = &crate::core::contest_rules::RULES[rule_idx];
            let (points, mults, total) =
                crate::core::contest_rules::calculate_score(active_rule, qsos, my_dxcc, my_cqzone);
            Scoreboard {
                qsos: qsos.len() as u32,
                points,
                mults,
                total,
            }
        } else {
            Scoreboard::default()
        }
    } else {
        Scoreboard::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(date: &str, time: &str) -> QsoRecord {
        let mut q = QsoRecord::new("SP6INA", "20m", "CW");
        q.qso_date = date.to_string();
        q.time_on = time.to_string();
        q
    }

    fn epoch(date: &str, time: &str) -> i64 {
        qso_epoch_secs(&at(date, time)).expect("valid timestamp")
    }

    #[test]
    fn epoch_accepts_every_adif_time_form() {
        let reference = epoch("20261120", "123400");
        assert_eq!(epoch("20261120", "1234"), reference);
        assert_eq!(epoch("2026-11-20", "12:34"), reference);
        assert_eq!(epoch("20261120", "12:34:00"), reference);
    }

    #[test]
    fn rate_counts_minute_precision_form_qsos() {
        let now = epoch("20261120", "123500");
        let rate = compute_rate(&[at("20261120", "1234"), at("20261120", "1200")], now);
        assert_eq!(rate.last_1m, 1);
        assert_eq!(rate.last_60m, 2);
    }

    #[test]
    fn rate_window_is_a_prefix_that_keeps_the_result() {
        let now = epoch("20261120", "003000");
        let rows = vec![
            at("20261120", "0020"),
            at("20261119", "2350"),
            at("20261119", "0100"),
            at("20261118", "2359"),
            at("20250101", "1200"),
        ];
        let window = rate_window_len(&rows, now);
        assert_eq!(window, 3);
        assert_eq!(compute_rate(&rows[..window], now), compute_rate(&rows, now));
    }

    fn qso(
        call: &str,
        band: &str,
        date: &str,
        time: &str,
        dxcc: Option<u32>,
        cqz: Option<u32>,
    ) -> QsoRecord {
        let mut q = QsoRecord::new(call, band, "CW");
        q.qso_date = date.to_string();
        q.time_on = time.to_string();
        q.dxcc = dxcc;
        q.cqz = cqz;
        q
    }

    #[test]
    fn test_qso_epoch_secs_both_formats() {
        let a = qso("SP6INA", "20m", "2026-01-01", "12:34:56", None, None);
        let b = qso("SP6INA", "20m", "20260101", "123456", None, None);
        assert_eq!(qso_epoch_secs(&a), qso_epoch_secs(&b));
        // 2026-01-01 12:34:56 UTC
        let expected = "2026-01-01T12:34:56Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        assert_eq!(qso_epoch_secs(&a), Some(expected));
        let midnight = qso("SP6INA", "20m", "20260101", "", None, None);
        assert_eq!(qso_epoch_secs(&midnight), Some(expected - 45_296));
        let bad = qso("SP6INA", "20m", "20261301", "123456", None, None);
        assert_eq!(qso_epoch_secs(&bad), None);
    }

    #[test]
    fn test_compute_rate_windows() {
        let now = qso_epoch_secs(&qso("X", "20m", "2026-01-01", "12:00:00", None, None)).unwrap();
        // 2 QSO w ostatniej minucie, 1 w 5 min, 1 w 10 min, 1 w 60 min
        let qsos = vec![
            qso("A", "20m", "2026-01-01", "11:59:30", None, None),
            qso("B", "20m", "2026-01-01", "11:59:10", None, None),
            qso("C", "20m", "2026-01-01", "11:57:00", None, None),
            qso("D", "20m", "2026-01-01", "11:54:00", None, None),
            qso("E", "20m", "2026-01-01", "11:20:00", None, None),
            qso("F", "20m", "2026-01-01", "10:00:00", None, None), // poza oknem
        ];

        let stats = compute_rate(&qsos, now);
        assert_eq!(stats.last_1m, 2);
        assert_eq!(stats.last_5m, 3);
        assert_eq!(stats.last_10m, 4);
        assert_eq!(stats.last_60m, 5);
        assert_eq!(stats.rate_1m(), 120);
        assert_eq!(stats.rate_5m(), 36);
        assert_eq!(stats.rate_60m(), 5);
    }

    #[test]
    fn test_mult_matrix_dxcc() {
        let qsos = vec![
            qso("A", "20m", "2026-01-01", "12:00:00", Some(269), None),
            qso("B", "20m", "2026-01-01", "12:01:00", Some(291), None),
            qso("C", "40m", "2026-01-01", "12:02:00", Some(269), None),
        ];

        let m = compute_mult_matrix(MultKind::Dxcc, &["20m", "40m"], &qsos);
        assert_eq!(m.bands, vec!["20m", "40m"]);
        assert_eq!(m.columns, vec!["269", "291"]);
        // 269 na 20m = 2, na 40m = 2; 291 tylko na 20m = 2, na 40m = 1
        assert_eq!(m.worked[0], vec![2, 2]);
        assert_eq!(m.worked[1], vec![2, 1]);
        assert_eq!(m.needed_count(), 0);
    }

    #[test]
    fn test_mult_matrix_cqzone_full_set() {
        let qsos = vec![qso("A", "20m", "2026-01-01", "12:00:00", None, Some(15))];

        let m = compute_mult_matrix(MultKind::CqZone, &["20m"], &qsos);
        assert_eq!(m.columns.len(), 40);
        assert!(m.columns.contains(&"15".to_string()));
        // 39 stref nigdy niezaliczonych
        assert_eq!(m.needed_count(), 39);
    }

    #[test]
    fn scoreboard_matches_calculate_score_for_known_rule() {
        let qsos = vec![
            qso(
                "SP1ABC",
                "20m",
                "2026-04-04",
                "12:00:00",
                Some(269),
                Some(15),
            ),
            qso(
                "DL1XYZ",
                "20m",
                "2026-04-04",
                "12:05:00",
                Some(230),
                Some(14),
            ),
        ];
        let rule_idx = crate::core::contest_rules::RULES
            .iter()
            .position(|r| r.name == "SP DX Contest")
            .unwrap();
        let rule = &crate::core::contest_rules::RULES[rule_idx];
        let (calc_pts, calc_mults, calc_total) =
            crate::core::contest_rules::calculate_score(rule, &qsos, 269, 15);

        let sb = compute_scoreboard("SP DX Contest", &[], &qsos, 269, 15);
        assert_eq!(sb.qsos, qsos.len() as u32);
        assert_eq!(sb.points, calc_pts);
        assert_eq!(sb.mults, calc_mults);
        assert_eq!(sb.total, calc_total);
    }

    #[test]
    fn scoreboard_custom_contest() {
        let mut qso1 = qso("SP1ABC", "20m", "2026-04-04", "12:00:00", Some(269), None);
        qso1.rst_rcvd = "599001".to_string();
        let mut qso2 = qso("DL1XYZ", "20m", "2026-04-04", "12:05:00", Some(230), None);
        qso2.rst_rcvd = "599002".to_string();
        let qsos = vec![qso1, qso2];

        let custom = crate::core::station::CustomContest {
            name: "My Custom Contest".to_string(),
            exchange_format: "RST+SERIAL".to_string(),
            points_per_qso: 5,
            bands: vec!["20m".to_string()],
            description: "Custom test".to_string(),
        };

        let sb = compute_scoreboard("My Custom Contest", &[custom], &qsos, 269, 15);
        assert_eq!(sb.qsos, 2);
        assert_eq!(sb.points, 10);
        assert_eq!(sb.mults, 2);
        assert_eq!(sb.total, 20);
    }

    /// `D-05-MED-08`: tylko wybrane pasma, a stacja raz na paśmie.
    #[test]
    fn v160_7b_a_custom_contest_counts_its_bands_and_a_station_once() {
        let at = |call: &str, band: &str, time: &str| {
            qso(call, band, "2026-04-04", time, Some(269), None)
        };
        let qsos = vec![
            at("SP1ABC", "20m", "12:00:00"),
            at("sp1abc", "20M", "12:05:00"),
            at("SP2ABC", "40m", "12:10:00"),
        ];
        let mut custom = crate::core::station::CustomContest {
            name: "Club".to_string(),
            exchange_format: "RST+SERIAL".to_string(),
            points_per_qso: 5,
            bands: vec!["20m".to_string()],
            description: String::new(),
        };
        let board = compute_scoreboard("Club", std::slice::from_ref(&custom), &qsos, 269, 15);
        assert_eq!((board.qsos, board.points), (3, 5));
        custom.bands.clear();
        let board = compute_scoreboard("Club", &[custom], &qsos, 269, 15);
        assert_eq!(board.points, 10, "no chosen bands: every band");
    }

    #[test]
    fn scoreboard_unknown_rule_is_zero() {
        let qsos = vec![qso(
            "SP1ABC",
            "20m",
            "2026-04-04",
            "12:00:00",
            Some(269),
            Some(15),
        )];
        let sb = compute_scoreboard("Unknown Contest XYZ", &[], &qsos, 269, 15);
        assert_eq!(
            sb,
            Scoreboard {
                qsos: 0,
                points: 0,
                mults: 0,
                total: 0
            }
        );
    }

    #[test]
    fn scoreboard_is_invariant_to_asc_or_desc_input_order_when_duplicates_exist() {
        // Pierwsza łączność (12:00:00, id=1) ma kompletne metadane (województwo R dla stacji SP1AA).
        // Późniejszy duplikat tej samej stacji (13:00:00, id=2) nie ma wpisanego województwa.
        // Niezależnie od tego, czy wektor wejściowy pochodzi z ORDER_CHRONO_ASC czy ORDER_CHRONO_DESC,
        // compute_scoreboard musi najpierw uporządkować QSO chronologicznie rosnąco i zaliczyć pierwsze QSO.
        let mut first = qso("SP1AA", "20m", "20260404", "120000", Some(269), Some(15));
        first.id = Some(1);
        first.srx_string = Some("R".to_string());

        let mut dup_later = qso("SP1AA", "20m", "20260404", "130000", Some(269), Some(15));
        dup_later.id = Some(2);
        dup_later.srx_string = None;

        let mut other = qso("SP2BB", "40m", "20260404", "123000", Some(269), Some(15));
        other.id = Some(3);
        other.srx_string = Some("D".to_string());

        let asc = vec![first.clone(), other.clone(), dup_later.clone()];
        let desc = vec![dup_later, other, first];

        // Stacja zagraniczna (DL, my_dxcc=230) w SP DX Contest:
        // 2 unikalne QSO z SP (3+3=6 pkt) i 2 województwa (R@20m, D@40m -> 2 mults) => total 12
        let sb_asc = compute_scoreboard("SP DX Contest", &[], &asc, 230, 14);
        let sb_desc = compute_scoreboard("SP DX Contest", &[], &desc, 230, 14);

        assert_eq!(sb_asc.points, 6);
        assert_eq!(sb_asc.mults, 2);
        assert_eq!(sb_asc.total, 12);
        assert_eq!(
            sb_asc, sb_desc,
            "compute_scoreboard must yield identical Scoreboard for ASC and DESC input slices"
        );
    }

    #[test]
    fn d12_unverified_contests_never_score() {
        let qso = QsoRecord::new("SP6INA", "20m", "CW");
        for name in [
            "ARRL DX",
            "ARRL Field Day",
            "WAE DX Contest",
            "WAE",
            "RSGB IOTA Contest",
            "RSGB IOTA",
            "Scandinavian Activity Contest",
            "SAC",
            "JIDX Contest",
            "JIDX",
            "RDA Contest",
            "RDA",
            "OK/OM DX Contest",
            "OK/OM DX",
            "BARTG HF RTTY",
            "BARTG",
            "NA RTTY Sprint",
            "VHFUHF (SP)",
            "VHF/UHF",
            "SP DX RTTY",
            "ARI DX",
            "RDXC",
            "ARRL 10m",
            "ARRL 160m",
        ] {
            assert!(
                !crate::core::contest_rules::score_rule_verified(name),
                "{name} must not be verified"
            );
            let scoreboard = compute_scoreboard(name, &[], std::slice::from_ref(&qso), 269, 15);
            assert_eq!(
                (
                    scoreboard.qsos,
                    scoreboard.points,
                    scoreboard.mults,
                    scoreboard.total
                ),
                (0, 0, 0, 0),
                "{name} must stay fail-closed"
            );
        }
    }

    #[test]
    fn d12_verified_contests_still_use_their_rules() {
        for name in [
            "SP DX Contest",
            "CQ World Wide DX Contest (CW)",
            "CQ World Wide DX Contest (SSB)",
            "CQ WPX Contest (CW)",
            "CQ WPX Contest (SSB)",
            "IARU HF Championship",
        ] {
            assert!(
                crate::core::contest_rules::score_rule_verified(name),
                "{name} must be verified"
            );
        }
        let profile = crate::core::contest_rules::ContestProfile::from_name("SP DX Contest")
            .expect("SP DX profile");
        let qso = QsoRecord::new("SP6INA", "20m", "CW");
        let score = profile.score_qsos(std::slice::from_ref(&qso), 269, 15);
        assert!(score.is_ok(), "verified SP DX must score: {score:?}");
    }
}
