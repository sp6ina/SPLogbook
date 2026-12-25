// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pobieranie NOAA z serwera na `127.0.0.1`, na próbkach z 2026-12-25.

use super::*;
use crate::core::feed::testing::{LocalServer, ManualClock, Reply, SAMPLE_TIME};
use crate::core::feed::{FeedClock as _, FeedGate};
use crate::core::space_weather::MissingIndices;
use std::sync::atomic::{AtomicBool, Ordering};

fn sample(path: &str) -> &'static [u8] {
    match path {
        "/products/summary/10cm-flux.json" => {
            include_bytes!("../../tests/fixtures/noaa/10cm_flux.json")
        }
        "/json/planetary_k_index_1m.json" => {
            include_bytes!("../../tests/fixtures/noaa/planetary_k_index_1m.json")
        }
        "/products/noaa-planetary-k-index-forecast.json" => {
            include_bytes!("../../tests/fixtures/noaa/planetary_k_index_forecast.json")
        }
        "/products/noaa-scales.json" => include_bytes!("../../tests/fixtures/noaa/scales.json"),
        "/json/goes/primary/xray-flares-latest.json" => {
            include_bytes!("../../tests/fixtures/noaa/xray_flares_latest.json")
        }
        "/text/daily-solar-indices.txt" => {
            include_bytes!("../../tests/fixtures/noaa/daily_solar_indices.txt")
        }
        "/text/daily-geomagnetic-indices.txt" => {
            include_bytes!("../../tests/fixtures/noaa/daily_geomagnetic_indices.txt")
        }
        other => panic!("unexpected path {other}"),
    }
}

fn path_of(head: &str) -> &str {
    head.split_whitespace().nth(1).unwrap()
}

fn worker(dir: &std::path::Path, clock: &Arc<ManualClock>, server: &LocalServer) -> Worker {
    let gate = FeedGate::open(dir.join("queries.json"), clock.now());
    let fetcher = FeedFetcher::new(gate, clock.clone())
        .with_jitter(|_| 0)
        .with_cache(dir.join("copies"));
    let mut worker = Worker::new(fetcher, server.url.clone());
    worker.load_cached();
    worker
}

#[tokio::test]
async fn v160_3a_noaa_files_become_values_with_their_own_time() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::at(SAMPLE_TIME);
    let server = LocalServer::start(|head| Reply::ok(sample(path_of(head))));
    let mut noaa = worker(dir.path(), &clock, &server);
    assert!(noaa.state.weather.is_empty());
    assert_eq!(noaa.round(|_| {}).await, 900);
    let weather = &noaa.state.weather;
    assert_eq!(noaa.state.error, None);
    let indices = weather.indices(SAMPLE_TIME).unwrap();
    assert_eq!((indices.sfi, indices.k_index), (92, 2));
    assert_eq!(weather.a_index().unwrap().1, 44);
    assert_eq!(weather.sunspots().unwrap().1, 24);
    assert_eq!(weather.xray.as_ref().unwrap().value.0, "B2.8");

    // Znak i lokator nie wychodzą; każdy plik był pytany raz.
    let requests = server.requests();
    assert_eq!(requests.len(), NoaaFile::ALL.len());
    assert!(requests.iter().all(|r| !path_of(r).contains('?')));
    let _ = noaa.round(|_| {}).await;
    assert_eq!(server.requests().len(), NoaaFile::ALL.len());

    // Po kwadransie tylko pliki bieżące, dobowe co trzy godziny.
    clock.advance(900);
    let _ = noaa.round(|_| {}).await;
    assert_eq!(server.requests().len(), NoaaFile::ALL.len() + 5);
}

#[tokio::test]
async fn v160_3a_lost_network_keeps_old_values_until_they_expire() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::at(SAMPLE_TIME);
    let broken = Arc::new(AtomicBool::new(false));
    let fails = Arc::clone(&broken);
    let server = LocalServer::start(move |head| {
        if fails.load(Ordering::SeqCst) {
            Reply::status("500 Error", "")
        } else {
            Reply::ok(sample(path_of(head)))
        }
    });
    let mut noaa = worker(dir.path(), &clock, &server);
    let _ = noaa.round(|_| {}).await;
    broken.store(true, Ordering::SeqCst);

    // Ponowne uruchomienie: dane z kopii, bez zapytania.
    clock.advance(600);
    clock.restart();
    let mut noaa = worker(dir.path(), &clock, &server);
    assert!(noaa.state.weather.indices(clock.now().unix).is_ok());
    let asked = server.requests().len();
    let _ = noaa.round(|_| {}).await;
    assert_eq!(server.requests().len(), asked, "the interval survives");

    clock.advance(4 * 3600);
    let _ = noaa.round(|_| {}).await;
    let now = clock.now().unix;
    assert_eq!(noaa.state.error, Some(FeedError::Status(500)));
    let weather = &noaa.state.weather;
    assert_eq!(weather.indices(now), Err(MissingIndices::Kp));
    // Wartość zostaje do pokazania, z czasem pomiaru.
    assert_eq!(weather.kp.unwrap().value.index, 2);
    assert!(weather.flux_now(now).is_some());
    clock.advance(40 * 3600);
    let now = clock.now().unix;
    assert_eq!(noaa.state.weather.indices(now), Err(MissingIndices::Both));
}

/// Pusta, ucięta i zmieniona treść każdego pliku: błąd, a poprzednie dane zostają.
#[tokio::test]
async fn v160_3a_bad_noaa_files_never_give_a_value() {
    for bad in ["", "[]", "{}", "[{\"flux\":", "<html>moved</html>", "null"] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ManualClock::at(SAMPLE_TIME);
        let server = LocalServer::start(move |_| Reply::ok(bad));
        let mut noaa = worker(dir.path(), &clock, &server);
        let _ = noaa.round(|_| {}).await;
        assert!(noaa.state.weather.is_empty(), "{bad}");
        assert_eq!(noaa.errors, [const { Some(FeedError::Format) }; 7], "{bad}");
    }
    for file in NoaaFile::ALL {
        let body = sample(file.path());
        let half = &body[..body.len() / 2];
        if matches!(file, NoaaFile::DailySolar | NoaaFile::DailyGeomagnetic) {
            continue; // ucięty wiersz tekstu ma własny test w `space_weather`
        }
        assert!(matches!(file.parse(half), Err(FeedError::Format)));
    }
}

/// Zadanie w tle: dane dochodzą, prośba o odświeżenie nie skraca odstępu, a upuszczenie kończy
/// zapytania.
#[tokio::test]
async fn v160_3a_refresh_clicks_do_not_query_noaa_more_often() {
    let clock = ManualClock::at(SAMPLE_TIME);
    let server = LocalServer::start(|head| Reply::ok(sample(path_of(head))));
    let fetcher = FeedFetcher::new(FeedGate::in_memory(), clock.clone()).with_jitter(|_| 0);
    let mut feed = NoaaFeed::spawn(fetcher, &server.url, || {});
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        assert!(std::time::Instant::now() < deadline);
        if let Some(state) = feed.take_changed()
            && !state.loading
            && !state.weather.daily_geomagnetic.is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for _ in 0..50 {
        feed.check_now();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(server.requests().len(), NoaaFile::ALL.len());
}

#[test]
fn v160_3a_noaa_is_asked_over_https_without_operator_data() {
    assert!(NOAA_URL.starts_with("https://"));
    for file in NoaaFile::ALL {
        assert!(file.path().starts_with('/') && !file.path().contains(['?', '#']));
        assert!(file.spec().min_interval_secs >= 900);
    }
}
