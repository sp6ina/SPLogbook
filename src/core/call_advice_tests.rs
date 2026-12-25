// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Punkty i wybór stacji „Gdzie teraz zawołać?”.

use super::*;
use crate::core::hearing::{Heard, HeardPlace, HeardSource};

const NOW: i64 = 1_798_160_000;
const MAX_AGE: i64 = 900;

fn need(award: SpotNeed) -> Need {
    Need {
        award,
        contest: None,
        reference: None,
    }
}

fn facts(award: SpotNeed) -> Facts {
    Facts {
        need: need(award),
        heard_here: None,
        heard_there: None,
        model_pct: None,
        twilight: None,
        at: NOW - MAX_AGE,
    }
}

fn heard_here(km: Option<u32>) -> HeardHere {
    HeardHere {
        by: "SP7VV".to_string(),
        km,
        at: NOW - 60,
    }
}

fn score(facts: &Facts) -> Score {
    Score::of(facts, NOW, MAX_AGE)
}

fn candidate(index: usize, call: &str, facts: Facts) -> Candidate {
    Candidate {
        index,
        call: call.to_string(),
        score: score(&facts),
        facts,
    }
}

/// Suma składników to wynik, każdy składnik jest na liście i ma swój najwyższy wynik.
#[test]
fn v160_3b_the_score_is_the_sum_of_parts_and_none_is_hidden() {
    let best = Facts {
        need: need(SpotNeed::Atno),
        heard_here: Some(heard_here(Some(180))),
        heard_there: Some(HeardThere { near: 9, all: 20 }),
        model_pct: Some(100),
        twilight: Some(Twilight::Both),
        at: NOW,
    };
    let result = score(&best);
    let parts: Vec<(Part, u16)> = result.parts().collect();
    assert_eq!(parts, Part::ALL.map(|part| (part, part.max())));
    assert_eq!(parts.iter().map(|(_, points)| points).sum::<u16>(), 185);
    assert_eq!(result.total(), 185);
    for model in 0..=100 {
        let facts = Facts {
            model_pct: Some(model),
            heard_there: Some(HeardThere { near: 1, all: 1 }),
            at: NOW - i64::from(model) * 9,
            ..facts(SpotNeed::NewSlot)
        };
        let result = score(&facts);
        let sum: u16 = result.parts().map(|(_, points)| points).sum();
        assert_eq!(result.total(), sum);
    }
}

/// Potrzeba waży najwięcej, a każdy pomiar więcej niż model ze zmierzchem. Brak danych to zero.
#[test]
fn v160_3b_a_measurement_weighs_more_than_the_model() {
    let others = Part::ALL.into_iter().filter(|part| *part != Part::Need);
    assert!(others.clone().all(|part| part.max() < Part::Need.max()));
    let model = Part::Model.max() + Part::Twilight.max();
    for (_, points) in HEARD_HERE {
        assert!(points > model);
    }
    for (_, points) in HEARD_THERE {
        assert!(points > model);
    }
    let nothing = score(&facts(SpotNeed::NewBand));
    assert_eq!(nothing.total(), 85, "only the need");
    let bad = Facts {
        heard_here: Some(heard_here(Some(9000))),
        heard_there: Some(HeardThere { near: 0, all: 7 }),
        model_pct: Some(0),
        twilight: Some(Twilight::None),
        ..facts(SpotNeed::NewBand)
    };
    assert_eq!(score(&bad).total(), 85, "missing data is no penalty");
}

#[test]
fn v160_3b_every_part_has_its_steps() {
    let of = |change: &dyn Fn(&mut Facts)| {
        let mut facts = facts(SpotNeed::Standard);
        change(&mut facts);
        score(&facts).total()
    };
    for (km, points) in [
        (None, 30),
        (Some(500), 30),
        (Some(501), 25),
        (Some(2000), 20),
        (Some(2001), 0),
    ] {
        assert_eq!(
            of(&|f| f.heard_here = Some(heard_here(km))),
            points,
            "{km:?}"
        );
    }
    for (near, points) in [(0, 0), (1, 20), (2, 25), (3, 25), (4, 30), (99, 30)] {
        let heard = HeardThere { near, all: 99 };
        assert_eq!(of(&|f| f.heard_there = Some(heard)), points, "{near}");
    }
    for (percent, points) in [(0, 0), (4, 0), (5, 1), (64, 6), (100, 10), (900, 10)] {
        assert_eq!(of(&|f| f.model_pct = Some(percent)), points, "{percent}%");
    }
    for (age, points) in [(-60, 10), (0, 10), (90, 9), (450, 5), (900, 0), (9000, 0)] {
        assert_eq!(of(&|f| f.at = NOW - age), points, "{age} s");
    }
}

/// Zrobiona stacja, duplikat i stacja bez powodu odpadają; każda jest raz, na lepszym paśmie.
#[test]
fn v160_3b_a_station_is_listed_once_and_only_when_needed() {
    let mut mult = facts(SpotNeed::Standard);
    mult.need.contest = Some(ContestNeed::Mult);
    let mut dupe = facts(SpotNeed::Atno);
    dupe.need.contest = Some(ContestNeed::Dupe);
    dupe.need.reference = Some("SP-0001".to_string());
    let mut park = facts(SpotNeed::Unconfirmed);
    park.need.reference = Some("SP-0001".to_string());
    let mut worked = park.clone();
    worked.need.award = SpotNeed::Worked;
    let mut old_mult = mult.clone();
    old_mult.need.award = SpotNeed::Worked;
    let mut fresher = facts(SpotNeed::NewBand);
    fresher.at = NOW;
    let found = best(vec![
        candidate(0, "JA1XX", facts(SpotNeed::NewSlot)),
        candidate(1, "JA1XX", fresher),
        candidate(2, "K1XX", facts(SpotNeed::Unconfirmed)),
        candidate(3, "DL1XX", mult),
        candidate(4, "DL2XX", dupe),
        candidate(5, "SP5XX", park),
        candidate(6, "SP6XX", worked),
        candidate(7, "OK1XX", facts(SpotNeed::Standard)),
        candidate(8, "OK2XX", old_mult),
    ]);
    let shown: Vec<(usize, u16)> = (found.iter())
        .map(|candidate| (candidate.index, candidate.score.total()))
        .collect();
    assert_eq!(shown, [(1, 95), (3, 85), (8, 85), (5, 60)]);
    let many = (0..40).map(|i| candidate(i, &format!("K{i}XX"), facts(SpotNeed::Atno)));
    let mut many: Vec<Candidate> = many.collect();
    let expected = best(many.clone());
    assert_eq!(expected.len(), MAX_ADVICE);
    many.reverse();
    assert_eq!(
        best(many),
        expected,
        "the order of the data does not matter"
    );
}

#[test]
fn v160_3b_the_most_important_reason_counts() {
    let need = Need {
        award: SpotNeed::NewSlot,
        contest: Some(ContestNeed::DoubleMult),
        reference: Some("POTA SP-0001".to_string()),
    };
    let reasons = need.reasons();
    let expected = [
        (Reason::Contest(ContestNeed::DoubleMult), 95),
        (Reason::Award(SpotNeed::NewSlot), 65),
        (Reason::Reference("POTA SP-0001"), 60),
    ];
    assert_eq!(reasons, expected);
    assert_eq!(need.points(), 95);
}

fn row(receiver: &str, band: &'static str, country: &str, minutes: i64) -> HeardRow {
    HeardRow {
        heard: Heard {
            receiver: receiver.to_string(),
            locator: None,
            sender: "SP0TST".to_string(),
            frequency_hz: 14_025_000,
            at: NOW - minutes * 60,
            mode: "CW".to_string(),
            snr_db: None,
            source: HeardSource::Rbn,
        },
        band,
        country: country.to_string(),
        distance_km: None,
        azimuth_deg: None,
        place: None,
    }
}

/// To samo pasmo, ostatnia godzina, ten sam kraj albo dokładne miejsce blisko stacji.
#[test]
fn v160_3b_who_hears_me_near_the_station() {
    let at = |lat, lon| Coordinates::new(lat, lon);
    let place = |lat, lon, approximate| {
        Some(HeardPlace {
            at: at(lat, lon),
            approximate,
        })
    };
    let mut korea = row("HL1XX", "20m", "South Korea", 5);
    korea.place = place(37.0, 135.0, false);
    let mut centre = row("HL2XX", "20m", "South Korea", 5);
    centre.place = place(37.0, 135.0, true);
    let rows = [
        row("JA1XX", "20m", "Japan", 5),
        row("JA1XX", "20m", "Japan", 9),
        row("JA2XX", "20m", "Japan", 61),
        row("JA3XX", "15m", "Japan", 5),
        korea,
        centre,
        row("K1XX", "20m", "United States", 5),
        row("X1XX", "20m", "", 5),
    ];
    let mine = MyReports::new(&rows, NOW);
    let japan = Some(at(36.0, 138.0));
    let found = |band, country, there| {
        let heard = mine.near(band, country, there);
        heard.map(|heard| (heard.near, heard.all))
    };
    assert_eq!(found("20m", "Japan", japan), Some((2, 5)));
    assert_eq!(found("20m", "Japan", None), Some((1, 5)));
    assert_eq!(found("15m", "Japan", japan), Some((1, 1)));
    assert_eq!(found("20m", "", None), Some((0, 5)), "unknown country");
    assert_eq!(found("40m", "Japan", japan), None, "no data on this band");
}

#[test]
fn v160_3b_twilight_counts_on_low_bands_only() {
    let (warsaw, tokyo) = (Coordinates::new(52.0, 21.0), Coordinates::new(36.0, 140.0));
    let mut found = HashSet::new();
    for half_hour in 0..48 {
        let time = (80, f64::from(half_hour) / 2.0);
        found.insert(format!("{:?}", twilight(warsaw, tokyo, 7.0, time)));
        assert_eq!(twilight(warsaw, tokyo, 14.0, time), Twilight::HighBand);
    }
    for expected in ["None", "Here", "There"] {
        assert!(found.contains(expected), "{expected}: {found:?}");
    }
    let night = twilight(warsaw, warsaw, 3.5, (80, 23.0));
    assert_eq!(night, Twilight::None);
}
