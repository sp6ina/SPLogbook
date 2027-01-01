// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wspólny ogranicznik i pobieranie: zegar i serwer są sztuczne.

use super::fetch::gunzip_capped;
use super::gate::{Refusal, retry_after_secs};
use super::testing::{LocalServer, ManualClock, Reply, SAMPLE_TIME};
use super::*;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const FEED: FeedSpec = FeedSpec {
    id: "test_feed",
    service: "test",
    min_interval_secs: 300,
    jitter_secs: 30,
    max_backoff_secs: 3600,
};
const SIBLING: FeedSpec = FeedSpec {
    id: "test_sibling",
    ..FEED
};
const OTHER: FeedSpec = FeedSpec {
    id: "other_feed",
    service: "other",
    ..FEED
};

fn ask(gate: &Arc<FeedGate>, clock: &ManualClock) -> Result<Permit, Refusal> {
    gate.begin(&FEED, 0, clock.now(), |_| 0)
}

fn succeed(gate: &Arc<FeedGate>, clock: &ManualClock) {
    ask(gate, clock).unwrap().finish(Ok(()), clock.now());
}

#[test]
fn v160_3a_clicking_never_shortens_the_interval() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::in_memory();
    succeed(&gate, &clock);
    for _ in 0..1000 {
        assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(300));
    }
    clock.advance(299);
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(1));
    clock.advance(1);
    succeed(&gate, &clock);
}

#[test]
fn v160_3a_settings_only_lengthen_the_interval() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::in_memory();
    succeed(&gate, &clock);
    let wait = |interval| gate.status(&FEED, interval, clock.now()).wait_secs;
    assert_eq!((wait(1), wait(300), wait(900)), (300, 300, 900));
}

#[test]
fn v160_3a_a_restart_keeps_the_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    let clock = ManualClock::at(SAMPLE_TIME);
    // Program zamknięty w trakcie zapytania: pozwolenie nigdy nie dostało wyniku.
    drop(ask(&FeedGate::open(path.clone(), clock.now()), &clock).unwrap());
    clock.advance(100);
    clock.restart();
    let gate = FeedGate::open(path, clock.now());
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(200));
    clock.advance(200);
    succeed(&gate, &clock);
}

#[test]
fn v160_3a_moving_the_clock_never_shortens_the_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::open(path.clone(), clock.now());
    succeed(&gate, &clock);
    // W trakcie pracy zegar komputera nic nie zmienia, w żadną stronę.
    clock.set_wall(SAMPLE_TIME + 86_400);
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(300));
    clock.set_wall(SAMPLE_TIME - 86_400);
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(300));
    // Po ponownym uruchomieniu z cofniętym zegarem: pełny odstęp, ale nie cała doba.
    clock.restart();
    let gate = FeedGate::open(path, clock.now());
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(300));
    clock.advance(300);
    succeed(&gate, &clock);
}

#[test]
fn v160_3a_errors_lengthen_the_pause_up_to_a_limit() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::in_memory();
    let mut pauses = Vec::new();
    for _ in 0..6 {
        let permit = ask(&gate, &clock).unwrap();
        permit.finish(Err(FeedError::Network.into()), clock.now());
        let Err(Refusal::Wait(wait)) = ask(&gate, &clock) else {
            panic!("a pause is due");
        };
        pauses.push(wait);
        clock.advance(wait);
    }
    assert_eq!(pauses, [300, 600, 1200, 2400, 3600, 3600]);
    succeed(&gate, &clock);
    let status = gate.status(&FEED, 0, clock.now());
    assert_eq!((status.wait_secs, status.last_error), (300, None));
}

#[test]
fn v160_3a_retry_after_holds_the_whole_service_also_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::open(path.clone(), clock.now());
    let failure = gate::Failure {
        error: FeedError::Status(429),
        service_pause_secs: Some(5000),
    };
    ask(&gate, &clock)
        .unwrap()
        .finish(Err(failure), clock.now());
    clock.advance(1000);
    clock.restart();
    let gate = FeedGate::open(path, clock.now());
    let wait = |spec| gate.status(spec, 0, clock.now()).wait_secs;
    assert_eq!((wait(&FEED), wait(&SIBLING), wait(&OTHER)), (4000, 4000, 0));
}

#[test]
fn v160_3a_retry_after_is_seconds_or_a_date() {
    assert_eq!(retry_after_secs("120", SAMPLE_TIME), Some(120));
    let date = "Fri, 25 Dec 2026 02:58:00 GMT";
    assert_eq!(retry_after_secs(date, SAMPLE_TIME), Some(600));
    let past = "Fri, 25 Dec 2026 02:40:00 GMT";
    assert_eq!(retry_after_secs(past, SAMPLE_TIME), Some(0));
    assert_eq!(retry_after_secs("soon", SAMPLE_TIME), None);
    assert_eq!(retry_after_secs("99999999", SAMPLE_TIME), Some(86_400));
}

#[test]
fn v160_3a_one_query_at_a_time_per_service() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::in_memory();
    let permit = ask(&gate, &clock).unwrap();
    let begin = |spec| gate.begin(spec, 0, clock.now(), |_| 0);
    assert_eq!(begin(&SIBLING).unwrap_err(), Refusal::Busy);
    assert!(begin(&OTHER).is_ok(), "another service is not held");
    // Przerwane zadanie zwalnia serwis, ale nie skraca odstępu.
    drop(permit);
    assert!(begin(&SIBLING).is_ok());
    assert_eq!(begin(&FEED).unwrap_err(), Refusal::Wait(300));
}

#[test]
fn v160_3a_a_damaged_state_file_waits_a_full_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    std::fs::write(&path, b"{ damaged").unwrap();
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::open(path, clock.now());
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::Wait(330));
    clock.advance(330);
    succeed(&gate, &clock);
}

#[test]
fn v160_3a_no_query_when_its_time_cannot_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("file");
    std::fs::write(&blocked, b"x").unwrap();
    let clock = ManualClock::at(SAMPLE_TIME);
    let gate = FeedGate::open(blocked.join("queries.json"), clock.now());
    clock.advance(10_000);
    assert_eq!(ask(&gate, &clock).unwrap_err(), Refusal::State);
    let error = gate.status(&FEED, 0, clock.now()).last_error;
    assert_eq!(error, Some(FeedError::State));
}

/// Tydzień pracy bez przerwy, z ponownym uruchomieniem co kilka godzin i zegarem cofanym co dobę.
#[test]
fn v160_3a_a_week_of_work_keeps_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    let clock = ManualClock::at(SAMPLE_TIME);
    let mut gate = FeedGate::open(path.clone(), clock.now());
    let (mut queries, mut last) = (0u64, None);
    for second in (0..7 * 86_400u64).step_by(20) {
        if second % 20_000 == 0 && second > 0 {
            clock.restart();
            gate = FeedGate::open(path.clone(), clock.now());
        }
        if second % 86_400 == 0 {
            clock.set_wall(clock.now().unix - 7200);
        }
        if let Ok(permit) = gate.begin(&FEED, 0, clock.now(), |max| second % (max + 1)) {
            assert!(last.is_none_or(|before| second - before >= 300));
            last = Some(second);
            queries += 1;
            permit.finish(Ok(()), clock.now());
        }
        clock.advance(20);
    }
    assert!((1700..=2016).contains(&queries), "{queries} queries");
}

fn request(url: &str) -> FeedRequest<'_> {
    FeedRequest {
        spec: &FEED,
        interval_secs: 0,
        url,
        accept: "application/json",
        limit: 1000,
        keep_copy: true,
    }
}

fn fetcher(clock: &Arc<ManualClock>) -> FeedFetcher {
    FeedFetcher::new(FeedGate::in_memory(), clock.clone()).with_jitter(|_| 0)
}

fn parse_text(body: &[u8]) -> Result<String, FeedError> {
    let text = String::from_utf8(body.to_vec()).map_err(|_| FeedError::Format)?;
    if text.starts_with("data") {
        Ok(text)
    } else {
        Err(FeedError::Format)
    }
}

fn gzip(body: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(body).unwrap();
    encoder.finish().unwrap()
}

#[tokio::test]
async fn v160_3a_every_bad_answer_is_an_error_not_data() {
    let mut cut = Reply::ok("data");
    cut.announced = Some(100);
    let cases = [
        (
            Reply::status("500 Error", "data"),
            FeedError::Status(500),
            300,
        ),
        (Reply::status("404 No", "data"), FeedError::Status(404), 300),
        (
            Reply::status("429 Slow", "").header("Retry-After", "900"),
            FeedError::Status(429),
            900,
        ),
        (
            Reply::status("503 Busy", "").header("Retry-After", "Fri, 25 Dec 2026 03:48:00 GMT"),
            FeedError::Status(503),
            3600,
        ),
        (
            Reply::status("302 Found", "data").header("Location", "http://127.0.0.2/"),
            FeedError::Redirect,
            300,
        ),
        // `304`, o które program nie pytał, nie jest potwierdzeniem danych.
        (
            Reply::status("304 Not Modified", ""),
            FeedError::Redirect,
            300,
        ),
        (Reply::ok("data".repeat(300)), FeedError::TooLarge, 300),
        (
            Reply::ok(gzip("data".repeat(5000).as_bytes())).header("Content-Encoding", "gzip"),
            FeedError::TooLarge,
            300,
        ),
        (
            Reply::ok("data").header("Content-Encoding", "br"),
            FeedError::Format,
            300,
        ),
        (
            Reply::ok("data").header("Content-Encoding", "gzip"),
            FeedError::Format,
            300,
        ),
        (Reply::ok("<html>changed</html>"), FeedError::Format, 300),
        (Reply::ok(""), FeedError::Format, 300),
        (cut, FeedError::Network, 300),
    ];
    for (reply, error, wait_secs) in cases {
        let clock = ManualClock::at(SAMPLE_TIME);
        let fetcher = fetcher(&clock);
        let shown = format!("{reply:?}");
        let server = LocalServer::start(move |_| reply.clone());
        let outcome = fetcher.fetch(&request(&server.url), parse_text).await;
        assert_eq!(outcome, FeedOutcome::Failed(error.clone()), "{shown}");
        let status = fetcher.gate.status(&FEED, 0, clock.now());
        assert_eq!(
            (status.last_error, status.last_success, status.wait_secs),
            (Some(error), None, wait_secs),
            "{shown}"
        );
        assert_eq!(server.requests().len(), 1);
    }
    let clock = ManualClock::at(SAMPLE_TIME);
    let closed = LocalServer::closed_port();
    let outcome = fetcher(&clock).fetch(&request(&closed), parse_text).await;
    assert_eq!(outcome, FeedOutcome::Failed(FeedError::Network));
}

#[tokio::test]
async fn v160_3a_etag_is_used_only_with_data_that_was_read() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let fetcher = fetcher(&clock);
    let count = AtomicUsize::new(0);
    let server = LocalServer::start(move |head| {
        let head = head.to_ascii_lowercase();
        match count.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::ok("changed shape").header("ETag", "\"bad\""),
            1 => {
                assert!(!head.contains("if-none-match"), "{head}");
                Reply::ok(gzip(b"data 1"))
                    .header("ETag", "\"one\"")
                    .header("Content-Encoding", "gzip")
            }
            _ => {
                assert!(head.contains("if-none-match: \"one\""), "{head}");
                Reply::status("304 Not Modified", "")
            }
        }
    });
    let request = request(&server.url);
    assert_eq!(
        fetcher.fetch(&request, parse_text).await,
        FeedOutcome::Failed(FeedError::Format)
    );
    clock.advance(300);
    assert_eq!(
        fetcher.fetch(&request, parse_text).await,
        FeedOutcome::Fresh("data 1".to_string())
    );
    assert_eq!(
        fetcher.fetch(&request, parse_text).await,
        FeedOutcome::NotDue { wait_secs: 300 }
    );
    clock.advance(300);
    assert_eq!(
        fetcher.fetch(&request, parse_text).await,
        FeedOutcome::Unchanged
    );
    assert_eq!(server.requests().len(), 3);
    let first = &server.requests()[0].to_ascii_lowercase();
    assert!(first.contains(&crate::core::http::USER_AGENT.to_ascii_lowercase()));
}

#[tokio::test]
async fn v160_3a_the_last_good_answer_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::at(SAMPLE_TIME);
    let open = || {
        let gate = FeedGate::open(dir.path().join("queries.json"), clock.now());
        FeedFetcher::new(gate, clock.clone())
            .with_jitter(|_| 0)
            .with_cache(dir.path().to_path_buf())
    };
    let server = LocalServer::start(|head| {
        if head.to_ascii_lowercase().contains("if-none-match") {
            Reply::status("304 Not Modified", "")
        } else {
            Reply::ok("data ą").header("ETag", "\"one\"")
        }
    });
    let request = request(&server.url);
    let first = open();
    assert_eq!(first.cached(&FEED, 1000, parse_text), None);
    assert_eq!(
        first.fetch(&request, parse_text).await,
        FeedOutcome::Fresh("data ą".to_string())
    );
    let second = open();
    assert_eq!(
        second.cached(&FEED, 1000, parse_text).as_deref(),
        Some("data ą")
    );
    clock.advance(300);
    assert_eq!(
        second.fetch(&request, parse_text).await,
        FeedOutcome::Unchanged
    );
    // Uszkodzona kopia nie zostawia po sobie `ETag`, więc serwis odda pełną treść.
    std::fs::write(dir.path().join("test_feed.json"), b"{\"etag\":\"x\"").unwrap();
    let third = open();
    assert_eq!(third.cached(&FEED, 1000, parse_text), None);
    clock.advance(300);
    assert!(matches!(
        third.fetch(&request, parse_text).await,
        FeedOutcome::Fresh(_)
    ));
}

#[test]
fn v160_3a_unpacking_stops_at_the_limit() {
    let bomb = gzip(&vec![b'a'; 1_000_000]);
    assert!(bomb.len() < 5000);
    assert_eq!(gunzip_capped(&bomb, 5000), Err(FeedError::TooLarge));
    assert_eq!(gunzip_capped(&bomb, 1_000_000).unwrap().len(), 1_000_000);
    assert_eq!(
        gunzip_capped(&bomb[..bomb.len() / 2], 1_000_000),
        Err(FeedError::Format)
    );
}

/// `D-10-LOW-06`: czas z uszkodzonego pliku nie kończy programu i nie skraca przerwy.
#[test]
fn v160_7c_a_damaged_query_time_waits_the_full_interval() {
    let clock = ManualClock::at(SAMPLE_TIME);
    for time in [i64::MIN, -1, i64::MAX] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feeds.json");
        let text = format!(r#"{{"feeds":{{"{}":{{"last_attempt":{time}}}}}}}"#, FEED.id);
        std::fs::write(&path, text).unwrap();
        let gate = FeedGate::open(path, clock.now());
        assert_eq!(
            ask(&gate, &clock).unwrap_err(),
            Refusal::Wait(300),
            "{time}"
        );
    }
}
