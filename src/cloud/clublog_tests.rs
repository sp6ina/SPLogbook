// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Club Log na atrapie na `127.0.0.1`. Odpowiedzi są ułożone według opisu serwisu, a nie nagrane.

use super::*;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

pub(crate) const TOKEN: &str = "cl_TEST_SECRET_DO_NOT_USE";

/// Atrapa: `answer` dostaje pierwszy wiersz żądania, a całe żądania są w `seen`.
pub(crate) struct FakeApi {
    pub base: String,
    pub seen: Receiver<String>,
}

impl FakeApi {
    pub(crate) fn start(
        answer: impl Fn(&str) -> (u16, &'static str, String) + Send + 'static,
    ) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
        let (tx, seen) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut data = Vec::new();
                let mut chunk = [0_u8; 8192];
                let text = loop {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    if let Some((head, _)) = text.split_once("\r\n\r\n") {
                        let head_length = head.len() + 4;
                        let length = head
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|line| {
                                line.strip_prefix("content-length:")?.trim().parse().ok()
                            })
                            .unwrap_or(0);
                        if data.len() >= head_length + length {
                            break text;
                        }
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break text,
                        Ok(n) => data.extend_from_slice(&chunk[..n]),
                    }
                };
                let (status, headers, body) = answer(text.lines().next().unwrap_or(""));
                if tx.send(text).is_err() {
                    return;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { base, seen }
    }

    pub(crate) fn requests(&self) -> Vec<String> {
        self.seen.try_iter().collect()
    }
}

pub(crate) fn access() -> Access {
    Access::new(TOKEN, "sp6ina", "sp6ina/p").unwrap()
}

fn qso(id: i64, call: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.id = Some(id);
    qso.qso_date = "20261225".into();
    qso.time_on = "120000".into();
    qso
}

struct Bench {
    fake: FakeApi,
    budget: Budget,
    access: Access,
}

impl Bench {
    fn new(answer: impl Fn(&str) -> (u16, &'static str, String) + Send + 'static) -> Self {
        Self {
            fake: FakeApi::start(answer),
            budget: Budget::default(),
            access: access(),
        }
    }

    fn api(&self) -> ClubLogApi<'_> {
        ClubLogApi {
            base: &self.fake.base,
            budget: &self.budget,
            access: &self.access,
        }
    }
}

#[test]
fn v160_4b_clublog_addresses_are_the_official_ones() {
    assert_eq!(CLUBLOG_UPLOAD_URL, "https://clublog.org/putlogs.php");
    assert_eq!(CLUBLOG_API_URL, "https://clublog.org/api/v1");
}

#[test]
fn v160_4b_clublog_needs_a_token_and_both_callsigns() {
    for (token, account, log) in [
        ("", "SP6INA", "SP6INA"),
        (TOKEN, "", "SP6INA"),
        (TOKEN, "SP6INA", " "),
        (TOKEN, "Mariusz", "SP6INA"),
        (TOKEN, "SP6INA)\r\nX: 1", "SP6INA"),
        ("cl_a b", "SP6INA", "SP6INA"),
        ("cl_ą", "SP6INA", "SP6INA"),
    ] {
        assert_eq!(Access::new(token, account, log), None, "{account:?}");
    }
    let access = access();
    assert_eq!(access.log_call(), "SP6INA/P");
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(access.user_agent(), format!("SPLogbook/{version} (SP6INA)"));
    assert!(!format!("{access:?}").contains("SECRET"));
}

/// Jedno QSO idzie przez `/qso`, paczka przez `/qso/batch` i każde QSO ma własny wynik.
#[tokio::test]
async fn v160_4b_clublog_answers_for_each_qso() {
    let bench = Bench::new(|line| {
        if line.contains("/qso/batch") {
            let results = r#"{"results":[{"status":"created","qsoid":5},{"status":"duplicate"},
                {"status":"updated","qsoid":6},{"status":"rejected","message":"Bad band"},{}]}"#;
            (200, "", results.into())
        } else {
            (201, "", r#"{"status":"created","qsoid":4}"#.into())
        }
    });
    let one = bench.api().insert(&[qso(7, "K1AA")]).await;
    assert_eq!(one, [(7, SendOutcome::Accepted)]);
    let request = bench.fake.requests().remove(0);
    assert!(
        request.starts_with("POST /api/v1/qso HTTP/1.1"),
        "{request}"
    );
    let lower = request.to_lowercase();
    assert!(lower.contains(&format!("authorization: bearer {}", TOKEN.to_lowercase())));
    let agent = format!(
        "user-agent: splogbook/{} (sp6ina)",
        env!("CARGO_PKG_VERSION")
    );
    assert!(lower.contains(&agent), "{request}");
    let body = request.split_once("\r\n\r\n").unwrap().1;
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["call"], "SP6INA/P");
    let adif = body["adif"].as_str().unwrap();
    assert!(adif.contains("<CALL:4>K1AA") && adif.ends_with("<EOR>"));

    let many: Vec<_> = (1..=5).map(|id| qso(id, "K1AA")).collect();
    let outcomes = bench.api().insert(&many).await;
    assert_eq!(
        outcomes.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    let outcomes: Vec<_> = outcomes.into_iter().map(|(_, outcome)| outcome).collect();
    assert_eq!(outcomes[0], SendOutcome::Accepted);
    assert_eq!(outcomes[1], SendOutcome::AlreadyThere);
    assert_eq!(outcomes[2], SendOutcome::Accepted);
    assert_eq!(outcomes[3], SendOutcome::Rejected("Bad band".into()));
    assert!(matches!(outcomes[4], SendOutcome::Unknown(_)));
    assert_eq!(bench.fake.requests().len(), 1);
}

/// Odpowiedzi, które nie mówią, co stało się z QSO, i token testowy nigdy nie są sukcesem.
#[test]
fn v160_4b_clublog_never_takes_a_strange_answer_for_success() {
    let reply = |status, body: &str| Reply {
        status,
        retry_after: None,
        body: Some(body.to_string()),
    };
    for body in [
        "",
        "<html>ok</html>",
        "{}",
        r#"{"status":"stored"}"#,
        "[]",
        r#"{"status""#,
    ] {
        let one = one_outcome(&reply(200, body));
        assert!(matches!(one, SendOutcome::Unknown(_)), "{body}: {one:?}");
        let batch = batch_outcomes(&reply(200, body), 2);
        assert_eq!(batch.len(), 2);
        assert!(
            batch
                .iter()
                .all(|one| matches!(one, SendOutcome::Unknown(_)))
        );
    }
    let short = r#"{"results":[{"status":"created"}]}"#;
    assert!(matches!(
        batch_outcomes(&reply(200, short), 2)[0],
        SendOutcome::Unknown(_)
    ));
    let test = r#"{"status":"created","qsoid":null,"test_mode":true}"#;
    assert!(matches!(
        one_outcome(&reply(201, test)),
        SendOutcome::Suspend(_)
    ));
    let refused = r#"{"error":{"code":"unprocessable","message":"No band"}}"#;
    assert_eq!(
        one_outcome(&reply(422, refused)),
        SendOutcome::Rejected("HTTP 422: No band".into())
    );
    // Odmowa całej paczki nie zamienia się w serię mniejszych odmów.
    assert_eq!(
        batch_outcomes(&reply(422, refused), 2),
        vec![SendOutcome::Suspend("HTTP 422: No band".into()); 2]
    );
}

/// Po odmowie nie wychodzi już nic, aż operator zmieni dane albo zapyta świadomie.
#[tokio::test]
async fn v160_4b_a_clublog_refusal_stops_every_kind_of_request() {
    for status in [401, 403, 444] {
        let bench = Bench::new(move |_| {
            let body = format!(r#"{{"error":{{"message":"no {TOKEN}"}}}}"#);
            (status, "", body)
        });
        let refused = bench.api().page(List::Matches, None).await.unwrap_err();
        assert!(matches!(refused, ClubLogError::Refused(_)), "{refused:?}");
        assert!(!format!("{refused:?}").contains("SECRET"), "{refused:?}");
        let sent = bench.api().insert(&[qso(1, "K1AA")]).await;
        assert!(matches!(sent[0].1, SendOutcome::Suspend(_)));
        assert!(!sent[0].1.reason().contains("SECRET"));
        assert!(bench.api().test().await.is_err());
        assert_eq!(bench.fake.requests().len(), 1, "{status}");
        bench.budget.allow_again();
        assert!(bench.api().test().await.is_err());
        assert_eq!(bench.fake.requests().len(), 1, "{status}");
        // Inny token to inne konto.
        let other = Access::new("cl_other", "SP6INA", "SP6INA").unwrap();
        let api = ClubLogApi {
            access: &other,
            ..bench.api()
        };
        assert!(api.test().await.is_err());
        assert_eq!(bench.fake.requests().len(), 1);
    }
}

#[test]
fn v160_4b_the_clublog_budget_keeps_the_documented_limits() {
    let budget = Budget::default();
    let access = access();
    let wait = |result: Result<(), SendOutcome>| match result {
        Err(SendOutcome::TooEarly { retry_after, .. }) => retry_after.unwrap(),
        other => panic!("{other:?}"),
    };
    let midnight = 20_000 * DAY_SECS;
    for n in 0..PER_MINUTE {
        budget
            .admit(Kind::Upload, &access, midnight + n % 30)
            .unwrap();
    }
    assert_eq!(
        wait(budget.admit(Kind::General, &access, midnight + 30)),
        30
    );
    // Pięćset zapytań ogólnych na dobę; wysyłka QSO ma osobny limit.
    let mut now = midnight + 60;
    for n in 0..GENERAL_PER_DAY {
        now = midnight + 60 + n * 2;
        budget.admit(Kind::General, &access, now).unwrap();
    }
    let left = midnight + DAY_SECS - now;
    assert_eq!(wait(budget.admit(Kind::General, &access, now)), left);
    budget.admit(Kind::Upload, &access, now).unwrap();
    budget
        .admit(Kind::General, &access, midnight + DAY_SECS)
        .unwrap();
}

#[test]
fn v160_4b_the_clublog_budget_learns_from_the_answers() {
    let access = access();
    let reply = |status, retry_after| Reply {
        status,
        retry_after,
        body: None,
    };
    let now = 20_000 * DAY_SECS + 5;
    let asks_to_wait = |budget: &Budget, kind, at| match budget.admit(kind, &access, at) {
        Ok(()) => None,
        Err(SendOutcome::TooEarly { retry_after, .. }) => retry_after,
        Err(other) => panic!("{other:?}"),
    };
    // Inny program na tym samym koncie zużył limit doby.
    let budget = Budget::default();
    budget.admit(Kind::General, &access, now).unwrap();
    let rate = RateHeaders {
        remaining: Some(20),
        remaining_day: Some(0),
        scope: Some(Kind::General),
    };
    budget.note(Kind::General, &access, &reply(200, None), &rate, now);
    assert_eq!(
        asks_to_wait(&budget, Kind::General, now),
        Some(DAY_SECS - 5)
    );
    for _ in 0..20 {
        assert_eq!(asks_to_wait(&budget, Kind::Upload, now), None);
    }
    assert_eq!(asks_to_wait(&budget, Kind::Upload, now), Some(55));
    // 429: pełny czas z odpowiedzi, dla wszystkich zapytań.
    let budget = Budget::default();
    let none = RateHeaders::default();
    budget.note(Kind::Upload, &access, &reply(429, Some(300)), &none, now);
    assert_eq!(asks_to_wait(&budget, Kind::General, now + 100), Some(200));
    assert_eq!(asks_to_wait(&budget, Kind::General, now + 300), None);

    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in [
        ("x-ratelimit-remaining", "7"),
        ("x-ratelimit-remaining-day", " 9 "),
        ("x-ratelimit-scope", "qso-uploads"),
    ] {
        headers.insert(name, value.parse().unwrap());
    }
    let read = RateHeaders {
        remaining: Some(7),
        remaining_day: Some(9),
        scope: Some(Kind::Upload),
    };
    assert_eq!(RateHeaders::read(&headers), read);
    let strange = reqwest::header::HeaderMap::from_iter([(
        reqwest::header::HeaderName::from_static("x-ratelimit-remaining"),
        reqwest::header::HeaderValue::from_static("many"),
    )]);
    assert_eq!(RateHeaders::read(&strange), RateHeaders::default());
}

/// Nazw pól serwis nie opisuje, więc czytane są różne zapisy tego samego.
#[test]
fn v160_4b_clublog_rows_are_read_in_several_shapes() {
    let expected = RemoteConfirmation {
        callsign: "K1AA".into(),
        band: "20m".into(),
        mode: "CW".into(),
        qso_date: "20261225".into(),
        time_on: Some("120300".into()),
        own_call: Some("SP6INA".into()),
        ..RemoteConfirmation::default()
    };
    for row in [
        json!({"call":"SP6INA","dxcall":"k1aa","datetime":"2026-12-25T12:03:00Z","band":"20","mode":"CW"}),
        json!({"callsign":"K1AA","datetime":"2026-12-25 12:03:00","band":20,"mode":"C"}),
        json!({"call":"K1AA","qso_date":"20261225","time_on":"1203","band":"20M","mode":"cw"}),
        json!({"station":"K1AA","date":"2026-12-25","time":"12:03","band":"20m","mode":"CW"}),
        json!({"from":"K1AA","timestamp":1_798_200_180,"band":"20m","mode":"CW"}),
        json!({"with":"K1AA","datetime":"2026-12-25T13:03:00+01:00","band":"20m","mode":"CW"}),
    ] {
        for json in [
            json!({"matches":[row.clone()]}),
            json!([row.clone()]),
            json!({"x":[row.clone()]}),
        ] {
            let page = read_rows(&json, "SP6INA").unwrap_or_else(|| panic!("{json}"));
            assert_eq!(page.rows, std::slice::from_ref(&expected), "{json}");
        }
    }
    for (sent, band) in [
        ("70", "70cm"),
        ("23", "23cm"),
        ("6", "6m"),
        ("1.25m", "1.25m"),
    ] {
        assert_eq!(read_band(&json!(sent)).as_deref(), Some(band));
    }
    assert_eq!(read_mode("PHONE").as_deref(), Some("SSB"));
    assert_eq!(read_mode("digital").as_deref(), Some("DATA"));
}

/// Nieznany kształt to komunikat, a nie zero trafień.
#[test]
fn v160_4b_an_unknown_clublog_answer_is_not_zero_matches() {
    for json in [
        json!({}),
        json!({"ok": true}),
        json!({"errors": []}),
        json!({"a": [], "b": []}),
        json!({"matches": [{"who": "K1AA"}]}),
        json!("text"),
        json!({"matches": {"K1AA": 1}}),
    ] {
        assert_eq!(read_rows(&json, "SP6INA"), None, "{json}");
    }
    assert_eq!(
        read_rows(&json!({"matches": []}), "SP6INA"),
        Some(RowsPage::default())
    );
    let good = json!({"dxcall":"K1AA","datetime":"2026-12-25T12:03:00Z","band":"20","mode":"CW"});
    let page = json!({"matches":[good, {"dxcall":"K1AA"}], "next_cursor":"abc"});
    let page = read_rows(&page, "SP6INA").unwrap();
    assert_eq!((page.rows.len(), page.unreadable), (1, 1));
    assert_eq!(page.next.as_deref(), Some("abc"));
}

#[tokio::test]
async fn v160_4b_clublog_reads_say_what_went_wrong() {
    for (status, headers, body, expected) in [
        (200, "", "<html></html>", ClubLogError::Shape),
        (429, "Retry-After: 90\r\n", "{}", ClubLogError::Later(90)),
        (500, "", "{}", ClubLogError::Failed("HTTP 500: {}".into())),
        (
            404,
            "",
            r#"{"error":{"message":"gone"}}"#,
            ClubLogError::Failed("HTTP 404: gone".into()),
        ),
    ] {
        let bench = Bench::new(move |_| (status, headers, body.to_string()));
        assert_eq!(bench.api().page(List::Matches, None).await, Err(expected));
    }
    let bench = Bench::new(|_| (422, "", "{}".into()));
    let cursor = bench.api().page(List::Oqrs, Some("old")).await;
    assert_eq!(cursor, Err(ClubLogError::Cursor));
    let line = bench.fake.requests().remove(0);
    let path = "GET /api/v1/logs/SP6INA%2FP/oqrs-matches?since=2000-01-01&cursor=old ";
    assert!(line.starts_with(path), "{line}");
    let bench = Bench::new(|_| (200, "", r#"{"dxcc":269}"#.into()));
    assert_eq!(bench.api().test().await, Ok(()));
    let line = bench.fake.requests().remove(0);
    assert!(
        line.starts_with("GET /api/v1/dxcc/lookup?call=SP6INA%2FP "),
        "{line}"
    );
}

/// Dwa zadania naraz nie przekroczą limitu: licznik jest wspólny.
#[test]
fn v160_4b_the_clublog_budget_is_shared_between_threads() {
    let budget = Arc::new(Budget::default());
    let sent: usize = std::thread::scope(|scope| {
        let work: Vec<_> = (0..4)
            .map(|_| {
                let budget = Arc::clone(&budget);
                scope.spawn(move || {
                    let access = access();
                    let ask = || budget.admit(Kind::Upload, &access, 1_000).is_ok();
                    (0..50).filter(|_| ask()).count()
                })
            })
            .collect();
        work.into_iter().map(|work| work.join().unwrap()).sum()
    });
    assert_eq!(sent as u64, PER_MINUTE);
}
