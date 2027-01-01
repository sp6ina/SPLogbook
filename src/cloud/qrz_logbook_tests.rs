// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use std::sync::{Arc, Mutex};

const KEY: &str = "TEST-QRZ-KEY-4B";

/// Rekord tak, jak go oddaje QRZ: zakodowane są tylko znaczniki, długość liczy znaki.
fn encoded(fields: &[(&str, &str)]) -> String {
    let mut text = String::new();
    for (name, value) in fields {
        let _ = writeln!(text, "&lt;{name}:{}&gt;{value}", value.chars().count());
    }
    text.push_str("&lt;eor&gt;\n");
    text
}

fn qso(call: &str, id: u64, status: &str, comment: &str) -> String {
    encoded(&[
        ("call", call),
        ("band", "20m"),
        ("mode", "CW"),
        ("qso_date", "20261201"),
        ("time_on", "1200"),
        ("comment", comment),
        ("app_qrzlog_logid", &id.to_string()),
        ("app_qrzlog_status", status),
        ("app_qrzlog_qsldate", "20261203"),
    ])
}

/// `&`, `=`, `%`, polskie litery, nowa linia i `&amp;` w uwagach nie psują rekordu ani następnego.
#[test]
fn v160_4b_qrz_values_may_contain_anything() {
    let comments = [
        "73 & GL",
        "A=B&C=D&ADIF=E",
        "100% RST=599&COUNT=9",
        "Zażółć gęślą jaźń",
        "dwie\nlinie & dalej",
        "AT&amp;T i R&D",
        "a < b > c &lt; d",
        "koniec &",
    ];
    let mut body = format!("RESULT=OK&COUNT={}&LOGIDS=1,2&ADIF=", comments.len());
    for (n, comment) in comments.iter().enumerate() {
        body.push_str(&qso(&format!("K{n}AA"), 100 + n as u64, "C", comment));
    }
    let page = parse_fetch(&body).unwrap();
    assert_eq!(page.received, comments.len());
    for (n, (record, comment)) in page.records.iter().zip(comments).enumerate() {
        assert_eq!(record.qso.callsign, format!("K{n}AA"));
        assert_eq!(record.qso.comment.as_deref(), Some(comment));
        assert_eq!(record.log_id, Some(100 + n as u64));
        assert!(record.confirmed);
        assert_eq!(record.confirmed_on.as_deref(), Some("20261203"));
        assert_eq!(record.qso.extra_fields.len(), 0);
    }
    assert_eq!(page.records.len(), comments.len());
}

#[test]
fn v160_4b_qrz_lengths_and_plain_tags_are_accepted() {
    // Znaczniki niezakodowane, długość w bajtach.
    let plain = "RESULT=OK&COUNT=1&ADIF=<call:4>K1AA<band:3>20m<mode:2>CW<qso_date:8>20261201\
        <time_on:4>1200<name:5>Józi<app_qrzlog_status:1>N<eor>";
    let page = parse_fetch(plain).unwrap();
    assert_eq!(page.records[0].qso.name.as_deref(), Some("Józi"));
    assert!(!page.records[0].confirmed);
    assert_eq!(page.records[0].confirmation(), None);
    // Długość liczona po rozkodowaniu encji.
    let decoded = "RESULT=OK&ADIF=&lt;call:4&gt;K1AA&lt;band:3&gt;20m&lt;mode:2&gt;CW\
        &lt;qso_date:8&gt;20261201&lt;time_on:4&gt;1200&lt;name:4&gt;AT&amp;T&lt;eor&gt;";
    let page = parse_fetch(decoded).unwrap();
    assert_eq!(page.records[0].qso.name.as_deref(), Some("AT&T"));
    // Nagłówek przed rekordami.
    let header = format!(
        "RESULT=OK&COUNT=1&ADIF=QRZ log&lt;adif_ver:5&gt;3.1.4&lt;eoh&gt;\n{}",
        qso("K1AA", 1, "2", "")
    );
    assert_eq!(parse_fetch(&header).unwrap().records.len(), 1);
}

/// Brak abonamentu, zły klucz, odmowa i pusty wynik to różne rzeczy.
#[test]
fn v160_4b_qrz_refusals_are_told_apart() {
    let cases = [
        (
            "RESULT=FAIL&REASON=user does not have a valid QRZ subscription",
            QrzError::NoSubscription,
        ),
        (
            "STATUS=AUTH&RESULT=AUTH&REASON=insufficient privileges",
            QrzError::NoSubscription,
        ),
        ("RESULT=FAIL&REASON=invalid+api+key+ABC", QrzError::BadKey),
        ("RESULT=AUTH", QrzError::Refused("RESULT=AUTH".into())),
        (
            "RESULT=FAIL&REASON=wrong option",
            QrzError::Refused("wrong option".into()),
        ),
    ];
    for (body, error) in cases {
        assert_eq!(parse_fetch(body), Err(error.clone()), "{body}");
    }
    let texts: std::collections::HashSet<String> = [
        QrzError::NoSubscription,
        QrzError::BadKey,
        QrzError::Refused("x".into()),
        QrzError::TooLong,
    ]
    .iter()
    .map(|error| error.msg().text(crate::core::i18n::Language::Pl))
    .collect();
    assert_eq!(texts.len(), 4);
    for empty in [
        "RESULT=OK&COUNT=0",
        "RESULT=OK&COUNT=0&ADIF=",
        "RESULT=FAIL&COUNT=0&REASON=no result found",
    ] {
        assert_eq!(parse_fetch(empty), Ok(Page::default()), "{empty}");
    }
}

#[test]
fn v160_4b_a_cut_or_foreign_qrz_answer_is_never_an_empty_log() {
    let whole = format!(
        "RESULT=OK&COUNT=2&ADIF={}{}",
        qso("K1AA", 1, "C", "ok"),
        qso("K2BB", 2, "C", "ok")
    );
    assert_eq!(parse_fetch(&whole).unwrap().received, 2);
    let second = whole.rfind("&lt;call").unwrap();
    for cut in [second, second + 20, whole.len() - 8, whole.len() - 30] {
        let result = parse_fetch(&whole[..cut]);
        assert!(
            matches!(result, Err(QrzError::Unreadable(_))),
            "{cut}: {result:?}"
        );
    }
    for body in ["", "<html>Down</html>", "RESULT=OK&COUNT=5", "RESULT=OK"] {
        let result = parse_fetch(body);
        assert!(
            matches!(result, Err(QrzError::Unreadable(_))),
            "{body}: {result:?}"
        );
    }
}

/// Atrapa QRZ: `answer` dostaje numer z `AFTERLOGID` i treść żądania.
async fn server(
    answer: impl Fn(u64, &str) -> (u16, String) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut text = String::new();
            let mut chunk = [0_u8; 4096];
            while let Ok(n) = stream.read(&mut chunk).await {
                text.push_str(&String::from_utf8_lossy(&chunk[..n]));
                if n == 0 || text.contains("OPTION=") && text.contains("AFTERLOGID%3A") {
                    break;
                }
            }
            let after = text.rsplit("AFTERLOGID%3A").next().unwrap_or_default();
            let after = after.trim().parse().unwrap_or_default();
            let (status, body) = answer(after, &text);
            requests.lock().unwrap().push(text);
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (url, seen)
}

fn page_of(ids: impl Iterator<Item = u64>) -> String {
    let records: Vec<String> = ids.map(|id| qso(&format!("K{id}A"), id, "C", "")).collect();
    format!(
        "RESULT=OK&COUNT={}&ADIF={}",
        records.len(),
        records.concat()
    )
}

/// Obie możliwe granice `AFTERLOGID` (większe albo także równe): żaden rekord nie ginie i żaden
/// nie jest policzony dwa razy.
#[tokio::test]
async fn v160_4b_qrz_pages_are_joined_without_gaps_or_repeats() {
    for inclusive in [false, true] {
        let (url, seen) = server(move |after, _| {
            let from = if inclusive { after.max(1) } else { after + 1 };
            (200, page_of((from..=620).take(250)))
        })
        .await;
        let mut ids = Vec::new();
        let stop = AtomicBool::new(false);
        let count = fetch_all(&url, KEY, Which::Confirmed, &stop, |page| {
            ids.extend(page.into_iter().filter_map(|record| record.log_id));
        })
        .await
        .unwrap();
        assert_eq!(ids, (1..=620).collect::<Vec<u64>>(), "{inclusive}");
        assert_eq!(count, 620);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen[0].contains("OPTION=STATUS%3ACONFIRMED%2CMAX%3A250%2CAFTERLOGID%3A0"));
        assert!(!seen[0].lines().next().unwrap().contains(KEY));
    }
}

/// Numery, które nie rosną, kończą pobór błędem zamiast pętli; odmowa to jedno pytanie.
#[tokio::test]
async fn v160_4b_qrz_loops_refusals_and_stops_end_the_download() {
    let run = |url: String, stop: bool| async move {
        let stop = AtomicBool::new(stop);
        fetch_all(&url, KEY, Which::Everything, &stop, |_| {}).await
    };
    let (url, seen) = server(|_, _| (200, page_of(1..=250))).await;
    assert_eq!(run(url.clone(), false).await, Err(QrzError::TooLong));
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert_eq!(run(url, true).await, Err(QrzError::Stopped));
    assert_eq!(seen.lock().unwrap().len(), 2, "a stop asks nothing");
    for (status, error) in [
        (401, QrzError::BadKey),
        (403, QrzError::BadKey),
        (429, QrzError::HttpStatus(429)),
        (444, QrzError::HttpStatus(444)),
        (500, QrzError::HttpStatus(500)),
    ] {
        let (url, seen) = server(move |_, _| (status, String::new())).await;
        assert_eq!(run(url, false).await, Err(error));
        assert_eq!(seen.lock().unwrap().len(), 1, "{status}");
    }
    let (url, _) = server(|_, _| (200, format!("<html>{KEY}</html>"))).await;
    let error = run(url, false).await.unwrap_err();
    assert!(!format!("{error:?}").contains(KEY), "{error:?}");
}

/// `COUNT=0` z powodem to odmowa, a nie pusty dziennik: inaczej porównanie uznałoby wszystkie QSO
/// za brakujące w QRZ.
#[test]
fn v160_7b_a_refusal_with_count_zero_is_not_an_empty_log() {
    assert_eq!(
        parse_fetch("RESULT=FAIL&COUNT=0&REASON=Invalid+option"),
        Err(QrzError::Refused("Invalid option".into()))
    );
    for empty in [
        "RESULT=FAIL&COUNT=0",
        "RESULT=FAIL&COUNT=0&REASON=",
        "RESULT=FAIL&REASON=no+result+found",
    ] {
        assert_eq!(parse_fetch(empty), Ok(Page::default()), "{empty}");
    }
}
