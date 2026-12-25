// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::cluster::aggregator::{SpotAggregator, SpotLimits, SpotOrigin};
use crate::gui::bandmap::{Label, stack_labels};
use crate::gui::state::SpotBadgeKind;
use crate::gui::state::SpotBadgeKind::{NewBand, NewDxcc, NewMode, Standard, Worked};
use crate::gui::theme::ThemePreset;

const NOW: i64 = 1_800_000_000;
const MAX_AGE: i64 = 40 * 60;

fn spot(first_seen: i64, received_at: i64) -> DxSpot {
    let mut origin = SpotOrigin::default();
    origin.first_seen = first_seen;
    DxSpot {
        spotter: "SP6INA".into(),
        frequency_khz: 14_010.0,
        dx_call: "JA1XX".into(),
        comment: "CW".into(),
        time_utc: "1200".into(),
        band: "20m".into(),
        is_ft8: false,
        is_skimmer: false,
        received_at,
        coords: None,
        awards: crate::cluster::spot_awards::SpotAwards::default(),
        origin,
        rbn: None,
    }
}

/// „Nowy” znika po trzech minutach od pierwszego zgłoszenia; kolor blednie co ćwierć wieku
/// listy. Następna zmiana jest znana z góry, więc okno odświeża się dopiero wtedy.
#[test]
fn v160_spot_age_has_a_new_phase_and_four_levels() {
    let age = |first: i64, last: i64| spot_age(&spot(NOW - first, NOW - last), MAX_AGE, NOW);
    for (first, last, is_new, level, changes_in) in [
        (0, 0, true, 0, Some(180)),
        (179, 179, true, 0, Some(1)),
        (180, 180, false, 0, Some(420)),
        (180, 0, false, 0, Some(600)),
        (599, 599, false, 0, Some(1)),
        (600, 600, false, 1, Some(600)),
        (1_799, 1_250, false, 2, Some(550)),
        (2_000, 1_800, false, 3, None),
        (9_000, 9_000, false, 3, None),
        (-30, -30, true, 0, Some(210)),
    ] {
        assert_eq!(
            age(first, last),
            SpotAge {
                is_new,
                level,
                changes_in
            },
            "first {first} s, last {last} s ago"
        );
    }
    let unknown = spot_age(&spot(0, NOW), MAX_AGE, NOW);
    assert!(!unknown.is_new, "an unknown first report is not new");
}

/// Ponowne zgłoszenie stacji, która jest jeszcze na liście, nie robi z niej nowości — także po
/// oknie deduplikacji.
#[test]
fn v160_a_repeated_report_is_not_a_new_spot() {
    let limits = SpotLimits {
        max_spots: 500,
        max_age_secs: MAX_AGE,
    };
    let mut list = SpotAggregator::new();
    for (minutes, is_new) in [(0, true), (5, false), (25, false)] {
        let at = NOW + minutes * 60;
        list.ingest(spot(0, at), limits);
        assert_eq!(list.len(), 1);
        assert_eq!(
            spot_age(&list[0], MAX_AGE, at).is_new,
            is_new,
            "after {minutes} minutes"
        );
        assert_eq!(list[0].received_at, at);
    }
}

/// Każdy status na każdym poziomie jest czytelny na skali we wszystkich motywach, a najstarszy
/// spot jest bliżej tła niż świeży.
#[test]
fn v160_faded_status_colours_stay_readable_in_every_theme() {
    for theme in ThemePreset::ALL {
        let palette = theme.palette();
        let background = palette.surface_bg;
        for kind in SpotBadgeKind::ALL {
            let base = kind.color(&palette);
            assert_eq!(faded(base, background, 0), base, "{theme:?} {kind:?}");
            let mut previous = f32::MAX;
            for level in 0..FADE_LEVELS {
                let ratio = contrast_ratio(faded(base, background, level), background);
                assert!(
                    ratio >= MIN_CONTRAST,
                    "{theme:?} {kind:?} level {level}: {ratio:.2}:1"
                );
                assert!(ratio <= previous, "{theme:?} {kind:?} level {level}");
                previous = ratio;
            }
        }
        let atno = NewDxcc.color(&palette);
        assert_ne!(
            faded(atno, background, FADE_LEVELS - 1),
            atno,
            "{theme:?}: an old spot is dimmed"
        );
    }
}

#[test]
fn v160_jump_target_goes_both_ways_and_wraps() {
    use JumpDirection::{Next, Previous};
    let stations = [
        (14_010_000, "AA"),
        (14_074_000, "BB"),
        (14_074_000, "CC"),
        (14_200_000, "DD"),
    ];
    let jump = |vfo, last, direction| jump_target(&stations, vfo, last, direction).map(|s| s.1);
    assert_eq!(jump(14_050_000, None, Next), Some("BB"));
    assert_eq!(jump(14_050_000, None, Previous), Some("AA"));
    assert_eq!(
        jump(14_300_000, None, Next),
        Some("AA"),
        "wraps to the start"
    );
    assert_eq!(
        jump(14_000_000, None, Previous),
        Some("DD"),
        "wraps to the end"
    );
    // VFO stoi na stacji: skok idzie dalej, także gdy radio zaokrągliło częstotliwość.
    assert_eq!(jump(14_010_000, None, Next), Some("BB"));
    assert_eq!(jump(14_010_050, None, Previous), Some("DD"));
    // Kilka stacji na jednej częstotliwości: po kolei.
    let on_bb = Some((14_074_000, "BB"));
    assert_eq!(jump(14_074_000, on_bb, Next), Some("CC"));
    assert_eq!(jump(14_074_000, Some((14_074_000, "CC")), Next), Some("DD"));
    assert_eq!(
        jump(14_074_000, Some((14_074_000, "CC")), Previous),
        Some("BB")
    );
    // Po ręcznym przestrojeniu poprzedni cel się nie liczy.
    assert_eq!(jump(14_150_000, on_bb, Next), Some("DD"));
    // Zrobiona stacja zniknęła z listy potrzebnych: dalej jest jej sąsiad.
    let without_bb = [stations[0], stations[2], stations[3]];
    assert_eq!(
        jump_target(&without_bb, 14_074_000, on_bb, Next).map(|s| s.1),
        Some("CC")
    );
    assert_eq!(jump_target(&[], 14_050_000, None, Next), None);
    assert_eq!(
        jump_target(&stations[..1], 14_010_000, None, Next).map(|s| s.1),
        Some("AA"),
        "the only station"
    );
}

fn label(x: f32, kind: SpotBadgeKind) -> Label {
    Label {
        x,
        half_width: 20.0,
        rank: kind.rank(),
    }
}

/// Nowy kraj na końcu długiego stosu ma etykietę, a w `+N` są stacje mniej ważne.
#[test]
fn v160_the_most_important_labels_stay_visible() {
    let mut labels: Vec<Label> = (0..20).map(|_| label(100.0, Worked)).collect();
    labels.push(label(100.0, NewBand));
    labels.push(label(104.0, NewDxcc));
    let stack = stack_labels(&labels, 3, 6.0);
    assert_eq!(stack.lanes[21], Some(0), "ATNO first");
    assert_eq!(stack.lanes[20], Some(1));
    assert_eq!(stack.overflow.len(), 1);
    assert_eq!(stack.overflow[0].members, (0..20).collect::<Vec<_>>());
}

/// Podpowiedź `+N` jest uporządkowana od najważniejszych.
#[test]
fn v160_overflow_members_are_sorted_by_importance() {
    let mut labels = vec![label(100.0, Worked), label(100.0, Standard)];
    labels.extend((0..3).map(|_| label(100.0, NewDxcc)));
    labels.push(label(100.0, NewMode));
    let stack = stack_labels(&labels, 3, 6.0);
    assert_eq!(stack.lanes[2..4], [Some(0), Some(1)]);
    assert_eq!(stack.overflow[0].members, [4, 5, 1, 0]);
}

/// Losowe układy: etykiety i znaczniki się nie nakładają, każda etykieta jest widoczna albo
/// policzona, a ukryta zawsze przegrywa miejsce z etykietą co najmniej tak samo ważną.
#[test]
fn v160_random_label_stacks_never_overlap_or_hide_the_important_ones() {
    let gap = 6.0;
    let mut seed = 0x5EED_u64;
    let mut next = |limit: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % limit
    };
    for round in 0..300 {
        let count = 1 + next(80) as usize;
        let mut labels: Vec<Label> = (0..count)
            .map(|_| Label {
                x: next(600) as f32,
                half_width: 19.0 + next(20) as f32,
                rank: next(7) as u8,
            })
            .collect();
        labels.sort_by(|a, b| a.x.total_cmp(&b.x));
        let lanes = 2 + next(3) as usize;
        let stack = stack_labels(&labels, lanes, gap);
        let overlap =
            |a: &Label, b: &Label| (a.x - b.x).abs() + 0.001 < a.half_width + b.half_width + gap;
        for (n, lane) in stack.lanes.iter().enumerate() {
            let Some(lane) = lane else { continue };
            assert!(*lane < lanes);
            for (m, other) in stack.lanes.iter().enumerate().skip(n + 1) {
                assert!(
                    *other != Some(*lane) || !overlap(&labels[n], &labels[m]),
                    "round {round}: labels {n} and {m} overlap"
                );
            }
        }
        let mut hidden: Vec<usize> = stack
            .overflow
            .iter()
            .flat_map(|o| o.members.iter().copied())
            .collect();
        hidden.sort_unstable();
        let expected: Vec<usize> = (0..count).filter(|n| stack.lanes[*n].is_none()).collect();
        assert_eq!(
            hidden, expected,
            "round {round}: every label is counted once"
        );
        for n in hidden {
            for lane in 0..lanes - 1 {
                assert!(
                    stack.lanes.iter().enumerate().any(|(m, l)| *l == Some(lane)
                        && labels[m].rank <= labels[n].rank
                        && overlap(&labels[n], &labels[m])),
                    "round {round}: label {n} was hidden by a less important one"
                );
            }
        }
    }
}
