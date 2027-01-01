// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Spoty POTA, SOTA i WWFF: odczyt odpowiedzi i pobieranie z serwera na `127.0.0.1`.

use super::*;
use crate::core::feed::testing::{LocalServer, ManualClock, Reply, SAMPLE_TIME};
use crate::core::feed::{FeedClock as _, FeedGate};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const POTA_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/award_spots/pota_activator.json"
));
const SOTA_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/award_spots/sota_spots.json"
));
const NOW: i64 = 1_800_000_000;

fn reference(spot: &DxSpot) -> &str {
    &spot.awards.iter().next().unwrap().reference
}

#[test]
fn pota_fixture_maps_to_tagged_dx_spots_and_drops_invalid_entries() {
    let Parsed {
        value: spots,
        skipped,
    } = parse_pota_spots(POTA_FIXTURE.as_bytes(), NOW).unwrap();
    assert_eq!(skipped, 3);
    let calls: Vec<&str> = spots.iter().map(|s| s.dx_call.as_str()).collect();
    // Poza pasmem (16 MHz), zły znak i zła referencja są odrzucone.
    assert_eq!(calls, ["K0TST", "VE9TST", "SP9TST/P"]);

    let first = &spots[0];
    assert_eq!(first.frequency_khz, 14_062.0);
    assert_eq!(first.band, "20m");
    assert_eq!(first.spotter, "N0TST");
    assert_eq!(first.time_utc, "1421");
    // Wiek liczy się od zgłoszenia: 2026-11-29T14:21:05Z.
    let spotted = 1_795_962_065;
    assert_eq!(first.received_at, spotted);
    assert!(!first.is_ft8 && !first.is_skimmer);
    assert_eq!(
        first.awards,
        SpotAwards::one(AwardProgram::Pota, "US-0001", spotted)
    );
    assert_eq!(
        first.comment,
        "POTA US-0001 CW Synthetic Test Park QRP 5W tnx"
    );

    // Częstotliwość z ułamkiem kHz, 40 m do 7,3 MHz (Region 2).
    assert_eq!(spots[1].frequency_khz, 7_255.5);
    assert_eq!(spots[1].band, "40m");
    // Częstotliwość jako liczba, FT8 ze skimmera RBN.
    assert_eq!(spots[2].frequency_khz, 14_074.0);
    assert!(spots[2].is_ft8 && spots[2].is_skimmer);
    assert_eq!(reference(&spots[2]), "PL-0003");
    // Komentarz wskazuje program i referencję także dla filtrów klastra.
    for spot in &spots {
        assert!(spot.comment.starts_with("POTA "), "{}", spot.comment);
        assert!(spot.coords.is_none());
    }
}

#[test]
fn sota_fixture_maps_summit_references_and_mhz_frequencies() {
    let spots = parse_sota_spots(SOTA_FIXTURE.as_bytes(), NOW).unwrap();
    assert_eq!(spots.len(), 2, "the spot without a frequency is dropped");
    let first = &spots[0];
    assert_eq!(first.dx_call, "W7TST/P");
    assert_eq!(first.frequency_khz, 14_062.0);
    assert_eq!(first.band, "20m");
    assert_eq!(first.time_utc, "1305");
    assert_eq!(
        first.awards,
        SpotAwards::one(AwardProgram::Sota, "W7O/CN-001", NOW)
    );
    assert_eq!(first.comment, "SOTA W7O/CN-001 CW QRV now, 2 S2S welcome");
    assert_eq!(spots[1].band, "2m");
    assert_eq!(spots[1].frequency_khz, 145_500.0);
    assert_eq!(reference(&spots[1]), "SP/BZ-001");
}

#[test]
fn malformed_responses_are_errors_not_spots() {
    let whole = POTA_FIXTURE.as_bytes();
    for bad in [
        &b"<html>maintenance</html>"[..],
        b"",
        b"{}",
        &whole[..whole.len() / 2],
    ] {
        assert_eq!(parse_pota_spots(bad, NOW), Err(FeedError::Format));
    }
    assert_eq!(
        parse_sota_spots(br#"{"error":"busy"}"#, NOW),
        Err(AwardSpotError::Feed(FeedError::Format))
    );
    assert_eq!(parse_pota_spots(b"[]", NOW), Ok(Parsed::default()));
    // Pola innego typu albo puste nie dają spotu, ale nie psują listy.
    let mixed = br#"[{"activator":42,"reference":"US-0001","frequency":"14062"},
        {"activator":"K0TST","reference":"US-0001","frequency":"abc"},
        {"activator":"K0TST","reference":"US-0001","frequency":"14062","comments":"a\u0007b\nc"}]"#;
    let spots = parse_pota_spots(mixed, NOW).unwrap().value;
    assert_eq!(spots.len(), 1);
    assert_eq!(spots[0].comment, "POTA US-0001 a b c");
    // Długi komentarz jest przycinany.
    let long = format!(
        r#"[{{"activator":"K0TST","reference":"US-0001","frequency":"14062","comments":"{}"}}]"#,
        "x".repeat(500)
    );
    let spots = parse_pota_spots(long.as_bytes(), NOW).unwrap().value;
    assert_eq!(spots[0].comment.chars().count(), MAX_COMMENT_CHARS);
}

#[test]
fn validators_accept_real_reference_shapes_only() {
    assert_eq!(pota_reference(" us-1234 "), Some("US-1234".to_string()));
    assert_eq!(pota_reference("K-12345"), Some("K-12345".to_string()));
    for bad in [
        "US1234",
        "US-12",
        "US-123456",
        "-1234",
        "12-1234",
        "US-12a4",
    ] {
        assert_eq!(pota_reference(bad), None, "{bad}");
    }
    assert_eq!(
        sota_reference("vk3", "vc-001"),
        Some("VK3/VC-001".to_string())
    );
    assert_eq!(sota_reference("SP", "BZ-01"), None);
    assert_eq!(sota_reference("SP", "BZ001"), None);
    assert_eq!(callsign("sp9tst/p"), Some("SP9TST/P".to_string()));
    for bad in ["AB", "ABCDEF", "123456", "SP9 TST", "SP9TST;X"] {
        assert_eq!(callsign(bad), None, "{bad}");
    }
    assert_eq!(time_hhmm(Some("2026-11-29T07:05:00Z".into())), "0705");
    assert_eq!(time_hhmm(Some("garbage".into())), "");
}

#[test]
fn the_poll_interval_is_never_shorter_than_a_minute() {
    let config = |interval_secs| AwardSpotConfig {
        pota: true,
        sota: false,
        wwff: false,
        interval_secs,
    };
    assert_eq!(config(0).interval(), Duration::from_secs(60));
    assert_eq!(config(59).interval(), Duration::from_secs(60));
    assert_eq!(config(120).interval(), Duration::from_secs(120));
    assert_eq!(config(u32::MAX).interval(), Duration::from_secs(3600));
    assert!(config(60).is_enabled());
    let off = AwardSpotConfig {
        pota: false,
        sota: false,
        wwff: false,
        interval_secs: 60,
    };
    assert!(!off.is_enabled());
    assert!(AwardSpotConfig { wwff: true, ..off }.is_enabled());
    assert_eq!(AwardFeed::WwffAgendas.interval_secs(config(60)), 900);
    assert!(POTA_SPOTS_URL.starts_with("https://api.pota.app/"));
}

#[test]
fn deprecated_sota_endpoint_is_an_explicit_retired_error() {
    let error = parse_sota_spots(br#"{"status":"DEPRECATED"}"#, NOW)
        .expect_err("retired endpoint must not become an empty list");
    assert_eq!(error, AwardSpotError::Retired);
}

fn path_of(head: &str) -> &str {
    head.split_whitespace().nth(1).unwrap()
}

fn fetcher(gate: &Arc<FeedGate>, clock: &Arc<ManualClock>) -> FeedFetcher {
    FeedFetcher::new(gate.clone(), clock.clone()).with_jitter(|_| 0)
}

const ALL_ON: AwardSpotConfig = AwardSpotConfig {
    pota: true,
    sota: true,
    wwff: true,
    interval_secs: 60,
};

async fn wait_events(poller: &AwardSpotPoller, count: usize) -> Vec<AwardSpotEvent> {
    let mut events = Vec::new();
    for _ in 0..500 {
        events.extend(poller.drain());
        if events.len() >= count {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("got {} of {count} poller events: {events:?}", events.len());
}

fn wwff_spots(at: i64, calls: &[&str]) -> String {
    let items: Vec<String> = calls
        .iter()
        .map(|call| {
            format!(
                r#"{{"activator":"{call}","frequency_khz":14044,"mode":"CW","reference":"SPFF-0001","spotter":"SP0TST","spot_time":{at}}}"#
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// Każda usługa dostaje jedno zapytanie, błąd jednej nie zatrzymuje drugiej, a SOTA żadnego.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_3a_one_failing_service_does_not_stop_the_other_and_sota_is_never_asked() {
    let server = LocalServer::start(|head| match path_of(head) {
        "/PotaSpots" => Reply::status("500 Internal Server Error", ""),
        "/WwffSpots" => Reply::ok(wwff_spots(SAMPLE_TIME - 60, &["SP0AAA"])),
        "/WwffAgendas" => Reply::ok("[]"),
        other => panic!("unexpected path {other}"),
    });
    let clock = ManualClock::at(SAMPLE_TIME);
    let base = server.url.clone();
    let poller = AwardSpotPoller::spawn_from(
        ALL_ON,
        move |feed| format!("{base}/{feed:?}"),
        fetcher(&FeedGate::in_memory(), &clock),
        || {},
    );
    assert_eq!(poller.config(), ALL_ON);
    let events = wait_events(&poller, 4).await;
    assert_eq!(
        events[0],
        AwardSpotEvent::Failed {
            program: AwardProgram::Sota,
            error: AwardSpotError::Retired
        }
    );
    assert_eq!(
        events[1],
        AwardSpotEvent::Failed {
            program: AwardProgram::Pota,
            error: FeedError::Status(500).into()
        }
    );
    let AwardSpotEvent::Spots { program, spots } = &events[2] else {
        panic!("{events:?}");
    };
    assert_eq!((*program, spots.len()), (AwardProgram::Wwff, 1));
    assert_eq!(events[3], AwardSpotEvent::Agendas(Vec::new()));
    assert_eq!(server.requests().len(), 3);
}

/// Odstęp trzyma ogranicznik: nowe zadanie (zmiana ustawień, ponowne uruchomienie) nie pyta
/// wcześniej, a tydzień pracy nie przekracza limitu.
#[tokio::test]
async fn v160_3a_award_feeds_keep_their_interval_for_a_week_and_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queries.json");
    let clock = ManualClock::at(SAMPLE_TIME);
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let server = LocalServer::start(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        Reply::ok("[]")
    });
    let config = AwardSpotConfig {
        interval_secs: 3600,
        ..ALL_ON
    };
    let worker = |gate: &Arc<FeedGate>| Worker {
        config,
        fetcher: fetcher(gate, &clock),
        shown: HashMap::new(),
    };
    let mut running = worker(&FeedGate::open(state.clone(), clock.now()));
    for quarter in 0..7 * 24 * 4 {
        if quarter % 100 == 99 {
            running = worker(&FeedGate::open(state.clone(), clock.now()));
        }
        for _ in 0..2 {
            let _ = running.fetch(AwardFeed::WwffSpots, &server.url).await;
        }
        clock.advance(900);
    }
    assert_eq!(hits.load(Ordering::SeqCst), 7 * 24, "one query an hour");
}

/// WWFF trzyma spoty w pliku przez wiele godzin: na listę idzie tylko to, co doszło.
#[tokio::test]
async fn v160_3a_a_wwff_spot_is_reported_once() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let round = AtomicUsize::new(0);
    let server = LocalServer::start(move |_| {
        let old = wwff_spots(SAMPLE_TIME - 3600, &["SP0AAA"]);
        if round.fetch_add(1, Ordering::SeqCst) == 0 {
            return Reply::ok(old);
        }
        let new = wwff_spots(SAMPLE_TIME, &["SP0BBB"]);
        let (new, old) = (new.trim_end_matches(']'), old.trim_start_matches('['));
        Reply::ok(format!("{new},{old}"))
    });
    let mut worker = Worker {
        config: ALL_ON,
        fetcher: fetcher(&FeedGate::in_memory(), &clock),
        shown: HashMap::new(),
    };
    let mut calls = Vec::new();
    for _ in 0..3 {
        let event = worker.fetch(AwardFeed::WwffSpots, &server.url).await;
        let Some(AwardSpotEvent::Spots { spots, .. }) = event else {
            panic!("{event:?}");
        };
        calls.push(spots.into_iter().map(|s| s.dx_call).collect::<Vec<_>>());
        clock.advance(60);
    }
    assert_eq!(calls, [vec!["SP0AAA"], vec!["SP0BBB"], vec![]]);
}

/// Zapowiedzi są od razu po uruchomieniu, z kopii na dysku; spoty nie mają kopii.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_3a_agendas_come_from_the_copy_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::at(SAMPLE_TIME);
    let server = LocalServer::start(|head| match path_of(head) {
        "/WwffAgendas" => Reply::ok(
            r#"[{"activator_call":"SP0AAA/P","reference":"SPFF-0001","utc_start":"2026-12-26 10:00:00","utc_end":"2026-12-26 12:00:00","band":"40m","mode":"CW"}]"#,
        ),
        _ => Reply::ok(wwff_spots(SAMPLE_TIME, &["SP0BBB"])),
    });
    let gate = FeedGate::in_memory();
    let config = AwardSpotConfig {
        pota: false,
        sota: false,
        ..ALL_ON
    };
    let start = || {
        let base = server.url.clone();
        AwardSpotPoller::spawn_from(
            config,
            move |feed| format!("{base}/{feed:?}"),
            fetcher(&gate, &clock).with_cache(dir.path().to_path_buf()),
            || {},
        )
    };
    let first = start();
    let events = wait_events(&first, 2).await;
    drop(first);
    let again = start();
    let cached = wait_events(&again, 1).await;
    assert_eq!(cached, events[1..]);
    assert!(matches!(&cached[0], AwardSpotEvent::Agendas(list) if list.len() == 1));
    assert_eq!(server.requests().len(), 2, "the restart asked nothing");
    assert!(dir.path().join("wwff_agendas.json").exists());
    assert!(!dir.path().join("wwff_spots.json").exists());
}

#[test]
fn v160_3a_award_addresses_are_fixed_https_without_operator_data() {
    for feed in AwardFeed::ALL {
        assert!(feed.url().starts_with("https://"), "{feed:?}");
        assert!(!feed.url().contains('?'), "{feed:?}");
        assert!(!feed.url().contains("sota"), "{feed:?}");
    }
}

/// `G-09-MED-04`: wiek spotu POTA liczy się od zgłoszenia, a to samo zgłoszenie nie wraca na
/// górę listy po każdym zapytaniu.
#[test]
fn v160_7b_a_pota_spot_keeps_its_age_and_comes_once() {
    let now = 1_798_732_800; // 2026-12-31T16:00:00Z
    let body = |time: &str| {
        format!(
            r#"[{{"activator":"K1ABC","reference":"US-1234","frequency":"14074","mode":"FT8","spotTime":"{time}"}}]"#
        )
    };
    let parse = |time: &str| parse_pota_spots(body(time).as_bytes(), now).unwrap().value;
    for (time, age) in [
        ("2026-12-31T15:40:00", 1200),
        ("2026-12-31T15:40:00Z", 1200),
        ("2026-12-31T16:05:00", 0),
        ("", 0),
    ] {
        assert_eq!(now - parse(time)[0].received_at, age, "{time}");
    }
    assert_eq!(
        parse("2026-12-31T19:00:00").len(),
        0,
        "a time in the future"
    );

    let mut worker = Worker {
        config: ALL_ON,
        fetcher: fetcher(&FeedGate::in_memory(), &ManualClock::at(SAMPLE_TIME)),
        shown: HashMap::new(),
    };
    let mut new = |feed, time| worker.new_spots(feed, parse(time)).len();
    assert_eq!(new(AwardFeed::PotaSpots, "2026-12-31T15:40:00"), 1);
    assert_eq!(new(AwardFeed::WwffSpots, "2026-12-31T15:40:00"), 1);
    assert_eq!(new(AwardFeed::PotaSpots, "2026-12-31T15:40:00"), 0);
    assert_eq!(new(AwardFeed::PotaSpots, "2026-12-31T15:55:00"), 1);
}
