// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odbiór z PSK Reporter: odczyt odpowiedzi, treść i częstość zapytań na sztucznym zegarze,
//! serwer na `127.0.0.1`. Odpowiedź ma kształt prawdziwej, a znaki są wymyślone.

use super::*;
use crate::core::feed::testing::{LocalServer, ManualClock, Reply, SAMPLE_TIME};
use crate::core::feed::{FeedClock as _, FeedGate};
use std::sync::Arc;

const CALL: &str = "SP0TST/P";

fn sample(sequence: u64) -> String {
    format!(
        r#"<?xml version="1.0"?>
<receptionReports >
  <lastSequenceNumber value="{sequence}"/>
  <maxFlowStartSeconds value="1798167388"/>
  <receptionReport receiverCallsign="EA0TST" receiverLocator="IM76he" senderCallsign="SP0TST/P" senderLocator="JO80AA" frequency="7040079" flowStartSeconds="1798166760" mode="WSPR" isSender="1" receiverRegion="Provincia de C&#225;diz, Andalusia" receiverDXCC="Spain" receiverDXCCCode="EA" sNR="-22" />
  <receptionReport receiverCallsign="ei0tst" receiverLocator="IO51uu43ab" senderCallsign="sp0tst/p" frequency="14025000" flowStartSeconds="1798166640" mode="CW" />
  <receptionReport receiverCallsign="DL0&#84;ST" receiverLocator="?" senderCallsign="SP0TST/P" frequency="14025010" flowStartSeconds="1798166640" mode="CW" sNR="loud" />
  <receptionReport receiverCallsign="G0TST" receiverLocator="IO91" senderCallsign="SP0TST" frequency="14025010" flowStartSeconds="1798166640" mode="CW" sNR="3" />
  <receptionReport receiverCallsign="G0TST" receiverLocator="IO91" senderCallsign="SP0TST/P" frequency="" flowStartSeconds="1798166640" mode="CW" sNR="3" />
  <receptionReport receiverLocator="IO91" senderCallsign="SP0TST/P" frequency="14025010" flowStartSeconds="1798166640" mode="CW" sNR="3" />
</receptionReports>
"#
    )
}

const EMPTY: &str = "<?xml version=\"1.0\"?>\n<receptionReports >\n  <lastSequenceNumber value=\"76313388385\"/>\n  <maxFlowStartSeconds value=\"1798167080\"/>\n</receptionReports>\n";

#[test]
fn v160_3a_reports_are_read_with_entities_and_without_a_locator_or_snr() {
    let Parsed { value, skipped } = parse_reply(sample(77).as_bytes(), CALL).unwrap();
    assert_eq!(skipped, 3, "another call, no frequency, no receiver");
    assert_eq!(value.last_sequence, Some(77));
    let [spain, ireland, germany] = value.reports.as_slice() else {
        panic!("{:?}", value.reports);
    };
    assert_eq!(
        *spain,
        Heard {
            receiver: "EA0TST".to_string(),
            locator: Some("IM76he".to_string()),
            sender: CALL.to_string(),
            frequency_hz: 7_040_079,
            at: 1_798_166_760,
            mode: "WSPR".to_string(),
            snr_db: Some(-22),
            source: HeardSource::PskReporter,
        }
    );
    assert_eq!(ireland.receiver, "EI0TST");
    assert_eq!(ireland.locator.as_deref(), Some("IO51uu43ab"));
    assert_eq!(ireland.snr_db, None, "a missing SNR is not zero");
    assert_eq!(germany.receiver, "DL0TST", "a character reference");
    assert_eq!((germany.locator.as_ref(), germany.snr_db), (None, None));
}

#[test]
fn v160_3a_a_cut_or_foreign_reply_is_an_error_and_an_empty_one_is_not() {
    let whole = sample(77);
    for cut in [0, 30, 200, whole.len() / 2, whole.len() - 12] {
        let read = parse_reply(&whole.as_bytes()[..cut], CALL);
        assert_eq!(read, Err(FeedError::Format), "{cut}");
    }
    for bad in ["{}", "<html><body>busy</body></html>", "too many requests"] {
        assert_eq!(parse_reply(bad.as_bytes(), CALL), Err(FeedError::Format));
    }
    assert_eq!(parse_reply(b"\xff\xfe", CALL), Err(FeedError::Format));
    let empty = parse_reply(EMPTY.as_bytes(), CALL).unwrap();
    assert_eq!(empty.skipped, 0);
    assert_eq!(empty.value.last_sequence, Some(76_313_388_385));
    assert_eq!(empty.value.reports, []);
}

/// Serwis w próbce zwrócił więcej, niż proszono: limit narzuca program.
#[test]
fn v160_3a_the_program_limits_the_number_of_reports() {
    let line = r#"<receptionReport receiverCallsign="EA0TST" senderCallsign="SP0TST/P" frequency="7040079" flowStartSeconds="1798166760" mode="CW"/>"#;
    let body = format!(
        "<receptionReports>{}</receptionReports>",
        line.repeat(MAX_REPORTS + 5)
    );
    let parsed = parse_reply(body.as_bytes(), CALL).unwrap();
    assert_eq!(parsed.value.reports.len(), MAX_REPORTS);
    assert_eq!(parsed.skipped, 5);
}

#[test]
fn v160_3a_only_a_real_call_is_sent() {
    assert_eq!(query_call(" sp0tst/p "), Some(CALL.to_string()));
    for bad in [
        "",
        "N0CALL",
        "SP",
        "SPTEST",
        "12345",
        "SP0 TST",
        "SP0TST&x=1",
    ] {
        assert_eq!(query_call(bad), None, "{bad}");
    }
    let long = format!("SP0{}", "A".repeat(30));
    assert_eq!(query_call(&long), None);
}

/// W zapytaniu są tylko znak, stałe parametry i adres programu.
#[test]
fn v160_3a_the_query_carries_the_call_and_the_program_address_only() {
    let url = query_url(PSK_QUERY_URL, CALL, None).unwrap();
    assert_eq!(
        url,
        "https://retrieve.pskreporter.info/query?senderCallsign=SP0TST%2FP&rronly=1\
         &flowStartSeconds=-86400&appcontact=contact%40splogbook.org"
    );
    let next = query_url(PSK_QUERY_URL, CALL, Some(77)).unwrap();
    assert_eq!(next, format!("{url}&lastseqno=77"));
}

fn wanted(call: &str, activity: Option<Activity>, checks: u64) -> Wanted {
    Wanted {
        call: query_call(call),
        activity,
        checks,
    }
}

fn worker(server: &LocalServer, gate: &Arc<FeedGate>, clock: &Arc<ManualClock>) -> Worker {
    let fetcher = FeedFetcher::new(gate.clone(), clock.clone()).with_jitter(|_| 0);
    Worker::new(fetcher, &server.url, 0)
}

/// Następne zapytanie prosi o zgłoszenia od ostatniego numeru, a po zmianie znaku zaczyna od
/// nowa: numer jednego znaku nie ucina zgłoszeń drugiego.
#[tokio::test]
async fn v160_3a_the_sequence_number_belongs_to_one_call() {
    let server = LocalServer::start(|_| Reply::ok(sample(77)));
    let clock = ManualClock::at(SAMPLE_TIME);
    let mut worker = worker(&server, &FeedGate::in_memory(), &clock);
    for (checks, call) in [(1, CALL), (2, CALL), (3, "SP0NEW"), (4, "SP0NEW")] {
        let event = worker.step(&wanted(call, None, checks)).await;
        let Some(QueryEvent::Reports {
            call: asked,
            reports,
        }) = event
        else {
            panic!("{event:?}");
        };
        assert_eq!(asked, call);
        assert_eq!(reports.len(), if call == CALL { 3 } else { 0 });
        clock.advance(QUERY_INTERVAL_SECS);
    }
    let asked: Vec<bool> = server
        .requests()
        .iter()
        .map(|head| head.contains("lastseqno=77"))
        .collect();
    assert_eq!(asked, [false, true, false, true]);
}

/// Bez nadawania program sam nie pyta; po nadawaniu pyta najwcześniej po 5 minutach, potem nie
/// częściej niż co 5 minut i kończy pół godziny po ostatnim nadawaniu.
#[tokio::test]
async fn v160_3a_automatic_queries_follow_the_transmissions() {
    let server = LocalServer::start(|_| Reply::ok(EMPTY));
    let clock = ManualClock::at(SAMPLE_TIME);
    let mut worker = worker(&server, &FeedGate::in_memory(), &clock);
    for _ in 0..60 {
        assert_eq!(worker.step(&wanted(CALL, None, 0)).await, None);
        clock.advance(60);
    }
    // 20 minut łączności (nadawanie co minutę), potem dwie godziny ciszy.
    let started = clock.now().mono;
    let mut activity = None;
    let mut at = Vec::new();
    for minute in 0..140 {
        let now = clock.now().mono;
        if minute <= 20 {
            activity = Some(Activity::heard(activity, now));
        }
        for _ in 0..3 {
            if worker.step(&wanted(CALL, activity, 0)).await.is_some() {
                at.push(now.saturating_sub(started).as_secs() / 60);
            }
        }
        clock.advance(60);
    }
    assert_eq!(at, [5, 10, 15, 20, 25, 30, 35, 40, 45, 50]);
    // Nowe nadawanie po przerwie znowu czeka 5 minut.
    let again = Activity::heard(activity, clock.now().mono);
    assert_eq!(again.since, again.last);
    assert_eq!(worker.step(&wanted(CALL, Some(again), 0)).await, None);
    clock.advance(AFTER_TX_SECS);
    assert!(worker.step(&wanted(CALL, Some(again), 0)).await.is_some());
}

/// Tydzień nadawania bez przerwy z klikaniem „Sprawdź teraz”, zmianami znaku, ponownym
/// uruchamianiem i cofaniem zegara: nigdy dwa zapytania w ciągu 5 minut.
#[tokio::test]
async fn v160_3a_a_week_of_clicking_never_asks_more_than_every_five_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queries.json");
    let server = LocalServer::start(|_| Reply::ok(EMPTY));
    let clock = ManualClock::at(SAMPLE_TIME);
    let mut running = worker(&server, &FeedGate::open(state.clone(), clock.now()), &clock);
    let mut activity = None;
    let mut real: u64 = 0;
    let mut last: Option<u64> = None;
    let mut asked = 0;
    for step in 0..7 * 24 * 60_u64 {
        match step % 97 {
            11 => running = worker(&server, &FeedGate::open(state.clone(), clock.now()), &clock),
            37 => clock.set_wall(clock.now().unix - 7200),
            59 => clock.set_wall(clock.now().unix + 7200),
            _ => {}
        }
        activity = Some(Activity::heard(activity, clock.now().mono));
        let call = if step % 3 == 0 { CALL } else { "SP0NEW" };
        if running.step(&wanted(call, activity, step)).await.is_some() {
            assert!(last.is_none_or(|last| real - last >= QUERY_INTERVAL_SECS));
            last = Some(real);
            asked += 1;
        }
        clock.advance(60);
        real += 60;
    }
    assert_eq!(server.requests().len(), asked);
    assert!((1500..=2016).contains(&asked), "{asked}");
}

/// Prośba serwisu o przerwę wstrzymuje też kliknięcia, a błąd nie jest pustą odpowiedzią.
#[tokio::test]
async fn v160_3a_a_busy_service_is_left_alone() {
    let server = LocalServer::start(|_| {
        Reply::status("503 Service Unavailable", "").header("Retry-After", "3600")
    });
    let clock = ManualClock::at(SAMPLE_TIME);
    let mut worker = worker(&server, &FeedGate::in_memory(), &clock);
    let failed = worker.step(&wanted(CALL, None, 1)).await;
    assert_eq!(failed, Some(QueryEvent::Failed(FeedError::Status(503))));
    for click in 2..60 {
        clock.advance(60);
        assert_eq!(worker.step(&wanted(CALL, None, click)).await, None);
    }
    assert_eq!(server.requests().len(), 1);
    clock.advance(180);
    assert!(worker.step(&wanted(CALL, None, 99)).await.is_some());
}

/// Zadanie w tle: samo nie pyta, po kliknięciu pyta raz, a znaku nie da się podmienić na pusty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_3a_the_background_task_asks_once_per_click() {
    let server = LocalServer::start(|_| Reply::ok(sample(77)));
    let clock = ManualClock::at(SAMPLE_TIME);
    let fetcher = FeedFetcher::new(FeedGate::in_memory(), clock.clone()).with_jitter(|_| 0);
    let query = PskQuery::spawn(fetcher, &server.url, wanted(CALL, None, 4), || {});
    tokio::time::sleep(Duration::from_millis(50)).await;
    query.set(&wanted("", None, 5));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.requests().len(), 0);
    query.set(&wanted(CALL, None, 6));
    let mut events = Vec::new();
    for _ in 0..500 {
        events.extend(query.drain());
        if !events.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(matches!(&events[..], [QueryEvent::Reports { reports, .. }] if reports.len() == 3));
    query.set(&wanted(CALL, None, 7));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.requests().len(), 1, "too early for another query");
}
