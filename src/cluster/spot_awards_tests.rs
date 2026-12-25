// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kilka programów na jednym spocie.

use super::*;
use AwardProgram::{Pota, Sota, Wwff};

const NOW: i64 = 1_800_000_000;

fn merged(parts: &[SpotAwards]) -> SpotAwards {
    let mut all = SpotAwards::default();
    for part in parts {
        all.merge(part.clone());
    }
    all
}

fn spot(comment: &str, awards: SpotAwards) -> DxSpot {
    let line = "DX de SP0TST:     14062.0  K0TST        x                              1421Z";
    let mut spot = crate::cluster::telnet::parse_dx_spot(line).unwrap();
    spot.comment = comment.to_string();
    spot.awards = awards;
    spot
}

fn listed(refs: &SpotRefs) -> Vec<(AwardProgram, &str)> {
    refs.iter()
        .map(|a| (a.program, a.reference.as_str()))
        .collect()
}

/// Scalenie w każdej kolejności daje ten sam zbiór ze wszystkimi programami.
#[test]
fn v160_3a_every_merge_order_keeps_all_programmes() {
    let parts = [
        SpotAwards::one(Pota, "US-0001", NOW),
        SpotAwards::one(Wwff, "KFF-0001", NOW + 60),
        SpotAwards::one(Sota, "W7O/CN-001", NOW - 5000),
        SpotAwards::one(Pota, "US-0002", NOW + 30),
    ];
    let expected = merged(&parts);
    let names: Vec<_> = expected.iter().map(|a| a.reference.as_str()).collect();
    assert_eq!(names, ["US-0002", "US-0001", "W7O/CN-001", "KFF-0001"]);
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                let order = [a, b, c, (6 - (a + b + c).min(6))];
                let mut sorted = order;
                sorted.sort_unstable();
                if sorted == [0, 1, 2, 3] {
                    let parts = order.map(|i| parts[i].clone());
                    assert_eq!(merged(&parts), expected, "{order:?}");
                }
            }
        }
    }
}

/// Stacja, która przeniosła się do innego parku, nie zabiera starej referencji.
#[test]
fn v160_3a_a_reference_not_reported_any_more_gives_way() {
    let old = SpotAwards::one(Pota, "US-0001", NOW);
    let other_programme = SpotAwards::one(Wwff, "KFF-0001", NOW);
    let moved = SpotAwards::one(Pota, "US-0009", NOW + DEDUP_WINDOW_SECS + 1);
    for parts in [
        [old.clone(), other_programme.clone(), moved.clone()],
        [moved, other_programme, old],
    ] {
        let kept = merged(&parts);
        let names: Vec<_> = kept.iter().map(|a| a.reference.as_str()).collect();
        assert_eq!(names, ["US-0009", "KFF-0001"]);
    }
    let many: Vec<_> = (0..9)
        .map(|n| SpotAwards::one(Pota, &format!("US-000{n}"), NOW + n))
        .collect();
    assert_eq!(merged(&many).iter().count(), SpotAwards::MAX_PER_PROGRAM);
}

#[test]
fn award_tag_wins_over_the_comment_and_dual_activations_keep_both() {
    // Tag z API POTA ma pierwszeństwo przed komentarzem.
    let tagged = spot("POTA US-9999 typo", SpotAwards::one(Pota, "US-0001", NOW));
    assert_eq!(listed(&SpotRefs::of(&tagged)), [(Pota, "US-0001")]);
    // Podwójna aktywacja: SOTA z tagu, POTA z komentarza.
    let dual = spot("also POTA K-1234", SpotAwards::one(Sota, "W7O/CN-001", NOW));
    let refs = SpotRefs::of(&dual);
    assert_eq!(listed(&refs), [(Pota, "K-1234"), (Sota, "W7O/CN-001")]);
    assert_eq!(refs.first(Sota), Some("W7O/CN-001"));
    assert_eq!(refs.first(Wwff), None);
    // Spot z Telnetu: wyłącznie komentarz.
    let plain = spot("CQ POTA SP-0123", SpotAwards::default());
    assert_eq!(listed(&SpotRefs::of(&plain)), [(Pota, "SP-0123")]);
    assert!(SpotRefs::of(&spot("599 tu", SpotAwards::default())).is_empty());
}

/// Uwagi WWFF z trzema programami.
#[test]
fn v160_3a_three_programmes_are_read_from_one_comment() {
    let all = spot(
        "WWFF SPFF-0001 CW also POTA SP-0123, SOTA SP/BZ-001",
        SpotAwards::one(Wwff, "SPFF-0002", NOW),
    );
    assert_eq!(
        listed(&SpotRefs::of(&all)),
        [(Pota, "SP-0123"), (Sota, "SP/BZ-001"), (Wwff, "SPFF-0002")]
    );
}

#[test]
fn comment_references_are_told_from_radio_names() {
    let read = |comment: &str| {
        let refs = CommentRefs::read(comment);
        (refs.pota, refs.sota, refs.wwff)
    };
    let some = |text: &str| Some(text.to_string());
    assert_eq!(
        read("CQ POTA SP-0123 from park"),
        (some("SP-0123"), None, None)
    );
    assert_eq!(
        read("QRV SOTA SP/BZ-001 atop peak"),
        (None, some("SP/BZ-001"), None)
    );
    assert_eq!(
        read("Dual act: POTA K-1234 & SOTA W6/NC-421 good sig"),
        (some("K-1234"), some("W6/NC-421"), None)
    );
    assert_eq!(read("Just regular 599 tu 73"), (None, None, None));
    // Nazwy radiostacji nie są referencjami POTA.
    assert_eq!(read("RIG IC-7300 FT-891 TS-590 100W"), (None, None, None));
    assert_eq!(read("cq (dlff-0413)"), (None, None, some("DLFF-0413")));
}
