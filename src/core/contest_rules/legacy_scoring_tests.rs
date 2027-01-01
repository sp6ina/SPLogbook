// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Test różnicowy punktacji (`v1.6.0` `1C.3`): wspólne zaliczanie QSO (`credit`) daje dokładnie
//! te same punkty i mnożniki co poprzednie, osobne funkcje każdego zawodów. Ich kopia sprzed
//! zmiany jest w tym pliku i służy tylko temu testowi.
//!
//! Poprawki reguł z `v1.6.0` `7B` są w tej kopii zapisane osobno, drugi raz: kontynent rekordu
//! bez względu na wielkość liter i odstępy (SP DX, WPX), kontynent własnego kraju (WPX), strefa z
//! odebranej wymiany (CQ WW), kraje WAE i mnożnik osobno w CW i w fonii (WAG). Z `7C`:
//! Liechtenstein nie ma kantonu (Helvetia).

use super::*;

/// xorshift64: stałe ziarno, więc każdy przebieg sprawdza te same dzienniki.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[(self.next() % from.len() as u64) as usize]
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.next().is_multiple_of(n)
    }
}

/// Znak, kraj, strefa CQ, strefa ITU, kontynent.
const STATIONS: &[(&str, u32, u32, u32, &str)] = &[
    ("SP6INA", 269, 15, 28, "EU"),
    ("SN7Q", 269, 15, 28, "EU"),
    ("3Z100POL", 269, 15, 28, "EU"),
    ("DL1ABC", 230, 14, 28, "EU"),
    ("DA0HQ", 230, 14, 28, "EU"),
    ("K1ABC", 291, 5, 8, "NA"),
    ("W6XYZ", 291, 3, 6, "NA"),
    ("VE3AAA", 1, 4, 4, "NA"),
    ("VO1AA", 1, 5, 9, "NA"),
    ("KH6ZZ", 110, 31, 61, "OC"),
    ("KL7AA", 6, 1, 1, "NA"),
    ("XE1AA", 50, 6, 10, "NA"),
    ("JA1ABC", 339, 25, 45, "AS"),
    ("JA7QQ/1", 339, 25, 45, "AS"),
    ("BY1AA", 318, 24, 44, "AS"),
    ("UA9AA", 15, 17, 30, "AS"),
    ("UA3AA", 54, 16, 29, "EU"),
    ("UR5QA", 288, 16, 29, "EU"),
    ("EA3AA", 281, 14, 37, "EU"),
    ("EA8AA", 29, 33, 36, "AF"),
    ("HB9AA", 287, 14, 28, "EU"),
    ("HB0AA", 251, 14, 28, "EU"),
    ("IT9AA", 248, 15, 28, "EU"),
    ("IG9A", 248, 33, 37, "AF"),
    ("I2AA", 248, 15, 28, "EU"),
    ("TA1AA", 390, 20, 39, "EU"),
    ("TA3AA", 390, 20, 39, "AS"),
    ("4X1AA", 336, 20, 39, "AS"),
    ("GM/S", 279, 14, 27, "EU"),
    ("ZL1AA", 170, 32, 60, "OC"),
    ("PY2AA", 108, 11, 15, "SA"),
    ("SP6INA/MM", 269, 15, 28, "EU"),
    ("JA1ABC/MM", 339, 25, 45, "AS"),
    ("K1ABC/MM", 291, 5, 8, "NA"),
    ("IT9AA/MM", 248, 15, 28, "EU"),
    ("DL1ABC/AM", 230, 14, 28, "EU"),
    ("G3AA/MM", 0, 0, 0, ""),
    ("QQ1AA", 0, 0, 0, ""),
];
const BANDS: &[&str] = &[
    "160m", "80m", "40m", "20m", "15m", "10m", "20m", "20M", " 40m", "30m", "2m", "",
];
const MODES: &[&str] = &[
    "CW", "CW", "CW", "cw", "CW-R", "SSB", "SSB", "USB", "LSB", "PH", "AM", "FM", "RTTY", "RTTY",
    "FT8", "PSK31", "",
];
const EXCHANGES: &[&str] = &[
    "", "14", "15 MA", "MA", "ON", "K", "B", "D", "001", "599 K", "A01", "50WAG", "NM", "Z12",
    "DARC", "R1", "AC", "28", "05", "91", "0", "M", "GI", "ZH", "BE", "KY", "KI", "98", "7",
    "28 X", "???",
];

fn random_log(random: &mut Random, rows: usize) -> Vec<QsoRecord> {
    (0..rows)
        .map(|n| {
            let (call, dxcc, cqz, ituz, continent) = random.pick(STATIONS);
            let mut q = QsoRecord::new(call, random.pick(BANDS), random.pick(MODES));
            q.id = Some(n as i64 + 1);
            q.qso_date = "20261128".to_string();
            q.time_on = format!("{:02}{:02}", random.next() % 24, random.next() % 60);
            q.dxcc = (dxcc > 0 || random.one_in(2)).then_some(dxcc);
            q.cqz = (cqz > 0 || random.one_in(2)).then_some(cqz);
            q.ituz = (ituz > 0 || random.one_in(2)).then_some(ituz);
            q.continent = (!continent.is_empty()).then(|| continent.to_string());
            if random.one_in(6) {
                q.continent = random
                    .pick(&[None, Some("eu"), Some("XX"), Some(""), Some(" NA ")])
                    .map(str::to_string);
            }
            if random.one_in(12) {
                q.dxcc = random.pick(&[None, Some(0), Some(269)]);
            }
            if random.one_in(12) {
                q.cqz = random.pick(&[None, Some(0), Some(20), Some(41)]);
            }
            let exchange = random.pick(EXCHANGES);
            q.srx_string = (!exchange.is_empty()).then(|| exchange.to_string());
            if random.one_in(5) {
                q.state = Some(random.pick(EXCHANGES).to_string());
            }
            q
        })
        .collect()
}

/// Kraj i strefa CQ własnej stacji: obie strony każdych zawodów z dwiema stronami.
const OWN: &[(u32, u8)] = &[
    (269, 15),
    (230, 14),
    (291, 5),
    (1, 4),
    (110, 31),
    (339, 25),
    (288, 16),
    (281, 14),
    (29, 33),
    (287, 14),
    (108, 11),
    (0, 0),
];

type Legacy = (ContestId, ScoringFn);
const LEGACY: &[Legacy] = &[
    (ContestId::SpDx, score_sp_dx),
    (ContestId::CqWwCw, score_cqww_cw),
    (ContestId::CqWwSsb, score_cqww_ssb),
    (ContestId::CqWwRtty, score_cqww_rtty),
    (ContestId::CqWpxCw, score_wpx_cw),
    (ContestId::CqWpxSsb, score_wpx_ssb),
    (ContestId::CqWpxRtty, score_wpx_rtty),
    (ContestId::ArrlDxCw, score_arrl_dx_cw),
    (ContestId::ArrlDxSsb, score_arrl_dx_ssb),
    (ContestId::Cq160Cw, score_cq160_cw),
    (ContestId::Cq160Ssb, score_cq160_ssb),
    (ContestId::Wag, score_wag),
    (ContestId::EuHf, score_eu_hf),
    (ContestId::KingOfSpainCw, score_king_spain_cw),
    (ContestId::KingOfSpainSsb, score_king_spain_ssb),
    (ContestId::Helvetia, score_helvetia),
    (ContestId::MarconiMemorial, score_marconi_memorial),
    (ContestId::AllAsianCw, score_all_asian_cw),
    (ContestId::AllAsianSsb, score_all_asian_ssb),
    (ContestId::UkrainianDx, score_ukrainian),
];

/// Świadoma zmiana punktacji stacji `/MM` i `/AM` (`1D.1`).
struct MobileRule {
    contests: &'static [ContestId],
    /// Zapis w regulaminie organizatora.
    why: &'static str,
    suffixes: &'static [&'static str],
    /// Czyich wyników dotyczy (kraj, strefa CQ).
    applies: fn(u32, u8) -> bool,
    /// Kontynent, według którego liczą się punkty; `None` — punkty bez zmian.
    points_as: Option<&'static str>,
}

const MOBILE_RULES: &[MobileRule] = &[
    MobileRule {
        contests: &[ContestId::CqWwCw, ContestId::CqWwSsb],
        why: "cqww.com/rules, IV.C.2: maritime mobile counts only for a zone multiplier",
        suffixes: &["/MM"],
        applies: |_, _| true,
        points_as: None,
    },
    MobileRule {
        contests: &[ContestId::CqWwRtty],
        why: "cqwwrtty.com, rules 2025, IV.C.2: maritime mobile counts only for a zone multiplier",
        suffixes: &["/MM"],
        applies: |_, _| true,
        points_as: None,
    },
    MobileRule {
        contests: &[ContestId::ArrlDxCw, ContestId::ArrlDxSsb],
        why: "ARRL DX rules, OPRG.5.1: contact credit only for a W/VE station",
        suffixes: &["/MM", "/AM"],
        applies: |dxcc, _| dxcc == 291 || dxcc == 1,
        points_as: None,
    },
    MobileRule {
        contests: &[ContestId::AllAsianCw, ContestId::AllAsianSsb],
        why: "JARL rules 2025, 7(4): points as between Asian stations, no multiplier",
        suffixes: &["/MM"],
        applies: |dxcc, zone| station_continent(dxcc, zone) == "AS",
        points_as: Some("AS"),
    },
    MobileRule {
        contests: &[ContestId::AllAsianCw, ContestId::AllAsianSsb],
        why: "JARL rules 2025, 7(4): no multiplier",
        suffixes: &["/MM"],
        applies: |dxcc, zone| station_continent(dxcc, zone) != "AS",
        points_as: None,
    },
];

/// Wynik według poprzedniej punktacji ze świadomymi wyjątkami: mnożniki liczą się tak, jakby
/// stacja `/MM` nie należała do kraju swojego znaku.
fn expected(
    (id, legacy): &Legacy,
    log: &[QsoRecord],
    dxcc: u32,
    zone: u8,
    used: &mut HashSet<&'static str>,
) -> (u32, u32, u32) {
    // `20M` z obcego pliku to to samo pasmo co `20m`; dawna punktacja liczyła je osobno.
    let mut log = log.to_vec();
    for q in &mut log {
        q.band = crate::core::bandplan::band_key(&q.band).to_string();
    }
    let log = log.as_slice();
    let before = legacy(log, dxcc, zone);
    let rule = MOBILE_RULES
        .iter()
        .find(|rule| rule.contests.contains(id) && (rule.applies)(dxcc, zone));
    let Some(rule) = rule else {
        return before;
    };
    // Znak bez kraju, inny dla każdej stacji, więc powtórzenia zostają powtórzeniami.
    let without_place = |keep_place_for_points: bool| -> Vec<QsoRecord> {
        let mut log = log.to_vec();
        for q in &mut log {
            if !rule.suffixes.iter().any(|s| q.callsign.ends_with(s)) {
                continue;
            }
            if let Some(continent) = rule.points_as {
                q.dxcc = None;
                q.continent = Some(continent.to_string());
                q.callsign = format!("QQ1{}", q.callsign);
            } else if !keep_place_for_points {
                q.dxcc = None;
                q.continent = Some("EU".to_string());
                q.callsign = format!("QQ1{}", q.callsign.replace('/', ""));
            }
        }
        log
    };
    let points = legacy(&without_place(true), dxcc, zone).0;
    let mults = legacy(&without_place(false), dxcc, zone).1;
    if (points, mults) != (before.0, before.1) {
        used.insert(rule.why);
    }
    (points, mults, points * mults)
}

/// Punktacja zmieniła się tylko tam, gdzie wymienia to [`MOBILE_RULES`].
#[test]
fn v160_1c3_every_profile_scores_exactly_as_before() {
    let mut used = HashSet::new();
    for contest @ (id, _) in LEGACY {
        let profile = ContestProfile::for_id(*id);
        assert!(score_rule_verified(profile.name), "{}", profile.name);
        let mut random = Random(0x1C3_5EED ^ (*id as u64 + 1));
        let mut scored = 0;
        for round in 0..60 {
            let log = random_log(&mut random, 5 + round * 5);
            for (dxcc, zone) in OWN {
                let before = expected(contest, &log, *dxcc, *zone, &mut used);
                let after = profile.score_qsos(&log, *dxcc, *zone).unwrap();
                assert_eq!(after, before, "{} from {dxcc}/{zone}", profile.name);
                scored += u32::from(before.2 > 0);
            }
        }
        assert!(scored > 100, "{}: only {scored} logs score", profile.name);
    }
    for rule in MOBILE_RULES {
        assert!(used.contains(rule.why), "unused: {}", rule.why);
    }
}

/// Lista zawodów testu obejmuje każdy zweryfikowany profil z tablicy reguł; IARU HF ma własny
/// test niżej.
#[test]
fn v160_1c3_no_verified_contest_is_left_out_of_the_comparison() {
    for rule in RULES.iter().filter(|rule| score_rule_verified(rule.name)) {
        let covered = ContestProfile::from_name(rule.name)
            .is_some_and(|profile| LEGACY.iter().any(|(id, _)| *id == profile.id));
        assert!(
            covered || rule.name == "IARU HF Championship",
            "{}",
            rule.name
        );
    }
}

#[test]
fn v160_1c3_iaru_hf_scores_exactly_as_before() {
    let mut random = Random(0x1C3_1A40);
    let continent = |q: &QsoRecord| q.continent.clone().filter(|c| c != "XX");
    let mut scored = 0;
    for round in 0..200 {
        let log = random_log(&mut random, 5 + round);
        for (zone, own) in [(28, "EU"), (8, "NA"), (45, "AS"), (0, ""), (28, "")] {
            let before = legacy_iaru_hf(&log, zone, own, continent);
            assert_eq!(super::score_iaru_hf(&log, zone, own, continent), before);
            scored += u32::from(before.2 > 0);
        }
    }
    assert!(scored > 900, "only {scored} logs score");
}

fn score_sp_dx(qsos: &[QsoRecord], my_dxcc: u32, _my_cqzone: u8) -> (u32, u32, u32) {
    let is_my_sp = my_dxcc == 269;
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();
    let profile = ContestProfile::for_id(ContestId::SpDx);

    for q in qsos {
        if validate_mode(&profile, &q.mode).is_err() {
            continue;
        }
        if validate_band(&profile, &q.band, q.freq).is_err() {
            continue;
        }

        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let their_is_sp = is_polish_station(q);

        if is_my_sp {
            if their_is_sp {
                continue; // Łączności SP-SP nie dają punktów ani mnożników w SP DX Contest
            }

            if qso_continent(q) == "EU" {
                pts += 1;
            } else {
                pts += 3;
            }

            if let Some(dxcc) = q.dxcc.filter(|&d| d > 0 && d != 269) {
                mults.insert(format!("{}:D{}", q.band, dxcc));
            }
        } else {
            if !their_is_sp {
                continue; // Stacje zagraniczne pracują wyłącznie ze stacjami SP
            }

            pts += 3;

            if let Some(voiv) = extract_sp_voivodeship(q) {
                mults.insert(format!("{}:V_{}", q.band, voiv));
            }
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

/// Pierwsza liczba 1–40 z odebranej wymiany, potem strefa z rekordu.
fn zone_from_exchange(q: &QsoRecord) -> Option<u32> {
    for word in q.srx_string.as_deref().unwrap_or("").split(' ') {
        if let Ok(zone @ 1..=40) = word.parse() {
            return Some(zone);
        }
    }
    match (q.cqz, q.srx) {
        (Some(zone @ 1..=40), _) | (_, Some(zone @ 1..=40)) => Some(zone),
        _ => None,
    }
}

fn score_cqww_cw(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::CqWwCw);
    score_cqww_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_cqww_ssb(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::CqWwSsb);
    score_cqww_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_cqww_for_profile(
    profile: &ContestProfile,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    my_cqzone: u8,
) -> (u32, u32, u32) {
    let my_cont = station_continent(my_dxcc, my_cqzone);

    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(profile, &q.band, q.freq).is_err()
            || validate_mode(profile, &q.mode).is_err()
        {
            continue;
        }

        let dedup = contest_dedup_key(profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let band = q.band.trim().to_ascii_lowercase();
        let their_cont = qso_continent(q);

        if q.dxcc == Some(my_dxcc) {
            pts += 0;
        } else if their_cont == my_cont {
            if my_cont == "NA" {
                pts += 2;
            } else {
                pts += 1;
            }
        } else {
            pts += 3;
        }

        if let Some(z) = zone_from_exchange(q) {
            mults.insert(format!("{band}:Z{z:02}"));
        }
        if let Some(country_key) = country_mult_key(q, true) {
            mults.insert(format!("{band}:{country_key}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_arrl_dx_cw(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::ArrlDxCw);
    score_arrl_dx_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_arrl_dx_ssb(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::ArrlDxSsb);
    score_arrl_dx_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_arrl_dx_for_profile(
    profile: &ContestProfile,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    _my_cqzone: u8,
) -> (u32, u32, u32) {
    let my_is_wve = is_w_ve_dxcc(my_dxcc);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(profile, &q.band, q.freq).is_err()
            || validate_mode(profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let their_is_wve = is_w_ve_station(q);
        if my_is_wve == their_is_wve {
            continue;
        }
        pts += 3;
        let band = q.band.trim().to_ascii_lowercase();
        if my_is_wve {
            if let Some(country_key) = country_mult_key(q, false) {
                mults.insert(format!("{band}:{country_key}"));
            }
        } else if let Some(st) = extract_exchange_token(q, is_w_ve_station(q), normalize_us_ve_mult)
        {
            mults.insert(format!("{band}:S:{st}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_cqww_rtty(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::CqWwRtty);
    let my_cont = station_continent(my_dxcc, my_cqzone);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let band = q.band.trim().to_ascii_lowercase();
        let their_cont = qso_continent(q);

        if q.dxcc == Some(my_dxcc) {
            pts += 1;
        } else if their_cont == my_cont {
            pts += 2;
        } else {
            pts += 3;
        }

        if let Some(z) = zone_from_exchange(q) {
            mults.insert(format!("{band}:Z{z:02}"));
        }
        if let Some(country_key) = country_mult_key(q, true) {
            mults.insert(format!("{band}:C:{country_key}"));
        }
        if is_w_ve_station(q)
            && let Some(st) = extract_exchange_token(q, is_w_ve_station(q), normalize_us_ve_mult)
        {
            mults.insert(format!("{band}:S:{st}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_cq160_cw(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::Cq160Cw);
    score_cq160_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_cq160_ssb(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::Cq160Ssb);
    score_cq160_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_cq160_for_profile(
    profile: &ContestProfile,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    my_cqzone: u8,
) -> (u32, u32, u32) {
    let my_cont = station_continent(my_dxcc, my_cqzone);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(profile, &q.band, q.freq).is_err()
            || validate_mode(profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }

        let is_mm = q.callsign.trim().to_ascii_uppercase().ends_with("/MM");
        if is_mm {
            pts += 5;
            continue;
        }

        let their_cont = qso_continent(q);
        if q.dxcc == Some(my_dxcc) {
            pts += 2;
        } else if their_cont == my_cont {
            pts += 5;
        } else {
            pts += 10;
        }

        if is_w_ve_station(q) {
            if let Some(st) = extract_exchange_token(q, is_w_ve_station(q), normalize_us_ve_mult) {
                mults.insert(format!("S:{st}"));
            }
        } else if let Some(country_key) = country_mult_key(q, true) {
            mults.insert(format!("C:{country_key}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_wpx_rtty(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::CqWpxRtty);
    let my_cont = station_continent(my_dxcc, my_cqzone);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let band = q.band.trim().to_ascii_lowercase();
        let low = band == "80m" || band == "40m";
        let their_cont = qso_continent(q);

        if q.dxcc == Some(my_dxcc) {
            pts += if low { 2 } else { 1 };
        } else if their_cont == my_cont {
            pts += if low { 4 } else { 2 };
        } else {
            pts += if low { 6 } else { 3 };
        }

        let prefix = crate::core::prefix::extract_wpx_prefix(&q.callsign);
        if !prefix.is_empty() {
            mults.insert(prefix);
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_wpx_cw(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::CqWpxCw);
    score_wpx_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_wpx_ssb(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::CqWpxSsb);
    score_wpx_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_wpx_for_profile(
    profile: &ContestProfile,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    my_cqzone: u8,
) -> (u32, u32, u32) {
    let my_cont = station_continent(my_dxcc, my_cqzone);

    let mut pts = 0;
    let mut mults = HashSet::new();

    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(profile, &q.band, q.freq).is_err()
            || validate_mode(profile, &q.mode).is_err()
        {
            continue;
        }

        let dedup = contest_dedup_key(profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }

        let low = is_low_band(&q.band);
        let their_cont = qso_continent(q);

        if !is_valid_wpx_band(&q.band) {
            continue;
        }

        if q.dxcc == Some(my_dxcc) {
            pts += 1;
        } else if their_cont == my_cont {
            if my_cont == "NA" {
                pts += if low { 4 } else { 2 };
            } else {
                pts += if low { 2 } else { 1 };
            }
        } else {
            pts += if low { 6 } else { 3 };
        }

        let prefix = crate::core::prefix::extract_wpx_prefix(&q.callsign);
        if !prefix.is_empty() {
            mults.insert(prefix);
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn legacy_iaru_hf(
    qsos: &[QsoRecord],
    my_ituz: u32,
    my_continent: &str,
    continent_of: impl Fn(&QsoRecord) -> Option<String>,
) -> (u32, u32, u32) {
    if my_ituz == 0 {
        log::warn!("IARU HF scoring called with itu_zone == 0; own-zone 1-pt rule cannot match");
    }
    // Kolejność kanoniczna (B-12): przy powtórzonej stacji liczy się najwcześniejsze QSO,
    // niezależnie od kolejności bufora (okno zawodów sortuje od najnowszego).
    let mut ordered: Vec<&QsoRecord> = qsos.iter().collect();
    ordered.sort_by(|a, b| {
        crate::core::cabrillo::canonical_qso_sort_key(a)
            .cmp(&crate::core::cabrillo::canonical_qso_sort_key(b))
            .then_with(|| a.callsign.cmp(&b.callsign))
    });
    let mut seen = HashSet::new();
    let mut mults = HashSet::new();
    let mut points = 0u32;
    for q in ordered {
        let band = q.band.trim().to_ascii_lowercase();
        if !IARU_HF_BANDS.contains(&band.as_str()) {
            continue;
        }
        let Some(mode_group) = iaru_mode_group(&q.mode) else {
            continue;
        };
        let key = (
            q.callsign.trim().to_ascii_uppercase(),
            band.clone(),
            mode_group,
        );
        if !seen.insert(key) {
            continue;
        }
        let Some(mult) = iaru_mult(q) else {
            continue;
        };
        points += match &mult {
            IaruMult::Hq(_) => 1,
            IaruMult::Zone(z) if *z == my_ituz => 1,
            IaruMult::Zone(_) => match continent_of(q) {
                Some(cont)
                    if !my_continent.is_empty() && !cont.eq_ignore_ascii_case(my_continent) =>
                {
                    5
                }
                _ => 3,
            },
        };
        mults.insert((band, mult));
    }
    let mult_count = mults.len() as u32;
    (points, mult_count, points * mult_count)
}

fn score_wag(qsos: &[QsoRecord], my_dxcc: u32, _my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::Wag);
    let my_is_dl = my_dxcc == 230;
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let cw = q.mode.trim().to_ascii_uppercase().starts_with("CW");
        let band = format!("{}/{cw}", q.band.trim().to_ascii_lowercase());
        let their_is_dl = is_dl_station(q);

        if my_is_dl {
            if their_is_dl {
                pts += 1;
            } else if qso_continent(q) == "EU" {
                pts += 3;
            } else {
                pts += 5;
            }
            if let Some(country_key) = country_mult_key(q, true) {
                mults.insert(format!("{band}:{country_key}"));
            }
        } else {
            if !their_is_dl {
                continue;
            }
            pts += 3;
            if let Some(dok_letter) = extract_exchange_token(q, false, extract_wag_dok_district) {
                mults.insert(format!("{band}:DOK:{dok_letter}"));
            }
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_eu_hf(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let my_cont = station_continent(my_dxcc, my_cqzone);
    if my_cont != "EU" {
        return (0, 0, 0);
    }
    let profile = ContestProfile::for_id(ContestId::EuHf);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        if qso_continent(q) != "EU" {
            continue;
        }
        pts += 1;
        let band = q.band.trim().to_ascii_lowercase();
        if let Some(yy) = extract_two_digit_year(q) {
            mults.insert(format!("{band}:Y:{yy}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_king_spain_cw(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::KingOfSpainCw);
    score_king_spain_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_king_spain_ssb(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::KingOfSpainSsb);
    score_king_spain_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_king_spain_for_profile(
    profile: &ContestProfile,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    _my_cqzone: u8,
) -> (u32, u32, u32) {
    let my_is_ea = is_ea_dxcc(my_dxcc);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(profile, &q.band, q.freq).is_err()
            || validate_mode(profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let their_is_ea = is_ea_station(q);
        pts += match (my_is_ea, their_is_ea) {
            (true, true) => 2,
            (false, true) => 3,
            (_, false) => 1,
        };
        let band = q.band.trim().to_ascii_lowercase();
        if let Some(country_key) = country_mult_key(q, false) {
            mults.insert(format!("{band}:C:{country_key}"));
        }
        if let Some(prov) = extract_exchange_token(q, is_ea_station(q), normalize_ea_province) {
            mults.insert(format!("{band}:P:{prov}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_helvetia(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::Helvetia);
    let my_cont = station_continent(my_dxcc, my_cqzone);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let liechtenstein =
            q.dxcc == Some(251) || (q.dxcc.is_none() && q.callsign.starts_with("HB0"));
        let from_state = is_hb_station(q) && !liechtenstein;
        let canton = extract_exchange_token(q, from_state, normalize_hb_canton);
        let their_is_hb = is_hb_station(q) || canton.is_some();
        if their_is_hb {
            pts += 10;
        } else if qso_continent(q) == my_cont {
            pts += 1;
        } else {
            pts += 3;
        }
        let band = q.band.trim().to_ascii_lowercase();
        if let Some(country_key) = country_mult_key(q, false) {
            mults.insert(format!("{band}:C:{country_key}"));
        }
        if let Some(k) = canton {
            mults.insert(format!("{band}:K:{k}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_marconi_memorial(qsos: &[QsoRecord], _my_dxcc: u32, _my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::MarconiMemorial);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        pts += 1;
        let band = q.band.trim().to_ascii_lowercase();
        if let Some(country_key) = country_mult_key(q, false) {
            mults.insert(format!("{band}:C:{country_key}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_all_asian_cw(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::AllAsianCw);
    score_all_asian_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_all_asian_ssb(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::AllAsianSsb);
    score_all_asian_for_profile(&profile, qsos, my_dxcc, my_cqzone)
}

fn score_all_asian_for_profile(
    profile: &ContestProfile,
    qsos: &[QsoRecord],
    my_dxcc: u32,
    my_cqzone: u8,
) -> (u32, u32, u32) {
    let my_is_as = station_continent(my_dxcc, my_cqzone) == "AS";
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(profile, &q.band, q.freq).is_err()
            || validate_mode(profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let their_cont = qso_continent(q);
        let band = q.band.trim().to_ascii_lowercase();
        let weight: u32 = match band.as_str() {
            "160m" => 3,
            "80m" | "10m" => 2,
            _ => 1,
        };

        if my_is_as {
            if q.dxcc == Some(my_dxcc) {
                continue;
            }
            if their_cont == "AS" {
                pts += weight;
            } else {
                pts += weight * 3;
            }
            if let Some(country_key) = country_mult_key(q, false) {
                mults.insert(format!("{band}:C:{country_key}"));
            }
        } else {
            if their_cont != "AS" {
                continue;
            }
            pts += weight;
            let pfx = crate::core::prefix::extract_wpx_prefix(&q.callsign);
            if !pfx.is_empty() {
                mults.insert(format!("{band}:P:{pfx}"));
            }
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}

fn score_ukrainian(qsos: &[QsoRecord], my_dxcc: u32, my_cqzone: u8) -> (u32, u32, u32) {
    let profile = ContestProfile::for_id(ContestId::UkrainianDx);
    let my_is_ur = my_dxcc == 288;
    let my_cont = station_continent(my_dxcc, my_cqzone);
    let mut pts = 0;
    let mut mults = HashSet::new();
    let mut seen_qsos = HashSet::new();

    for q in qsos {
        if validate_band(&profile, &q.band, q.freq).is_err()
            || validate_mode(&profile, &q.mode).is_err()
        {
            continue;
        }
        let dedup = contest_dedup_key(&profile, q);
        if !seen_qsos.insert(dedup) {
            continue;
        }
        let their_is_ur = is_ur_station(q);
        let their_cont = qso_continent(q);

        if !my_is_ur && their_is_ur {
            pts += 10;
        } else if q.dxcc == Some(my_dxcc) {
            pts += 1;
        } else if their_cont == my_cont {
            pts += 2;
        } else {
            pts += 3;
        }

        let band = q.band.trim().to_ascii_lowercase();
        if let Some(country_key) = country_mult_key(q, true) {
            mults.insert(format!("{band}:C:{country_key}"));
        }
        if !my_is_ur
            && their_is_ur
            && let Some(oblast) = extract_exchange_token(q, is_ur_station(q), normalize_ur_oblast)
        {
            mults.insert(format!("{band}:O:{oblast}"));
        }
    }

    let mult_count = mults.len() as u32;
    (pts, mult_count, pts * mult_count)
}
