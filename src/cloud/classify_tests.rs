// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odpowiedzi w tych testach są ułożone według opisów serwisów, nie nagrane z serwisów.

use super::*;

fn reply(status: u16, body: &str) -> Reply {
    Reply {
        status,
        retry_after: None,
        body: Some(body.to_string()),
    }
}

type Classifier = fn(&Reply) -> SendOutcome;

/// Wszystkie serwisy HTTP z dobrą odpowiedzią dla jednego QSO.
fn services() -> [(&'static str, Classifier, u16, &'static str); 6] {
    [
        ("clublog", clublog_file, 200, "OK"),
        (
            "qrz",
            |r| qrz_insert(r, false),
            200,
            "RESULT=OK&LOGID=7&COUNT=1",
        ),
        ("hamqth", hamqth, 200, "QSO inserted"),
        (
            "hrdlog",
            hrdlog,
            200,
            "<?xml version=\"1.0\"?><HrdLog><NewEntry><insert>1</insert></NewEntry></HrdLog>",
        ),
        (
            "cloudlog",
            |r| cloudlog(r, 1),
            201,
            r#"{"status":"created","type":"adif","messages":[]}"#,
        ),
        (
            "eqsl",
            |r| eqsl(r, 1),
            200,
            "<!-- Reply form eQSL.cc ADIF Real-time Interface --><BR>Result: 1 out of 1 records added<BR>",
        ),
    ]
}

#[test]
fn v160_4b_shared_status_rules_hold_for_every_service() {
    for (name, classify, ok_status, ok_body) in services() {
        assert_eq!(
            classify(&reply(ok_status, ok_body)),
            SendOutcome::Accepted,
            "{name}"
        );
        for status in [301, 302, 401, 403, 404, 405, 444] {
            // Nawet treść wyglądająca na sukces nie zmienia odmowy.
            for body in ["", ok_body, "<html><h1>Forbidden</h1></html>"] {
                let outcome = classify(&reply(status, body));
                assert!(
                    matches!(outcome, SendOutcome::Suspend(_)),
                    "{name} {status} {body:?}: {outcome:?}"
                );
            }
        }
        for status in [408, 500, 502, 503, 504, 520] {
            let outcome = classify(&reply(status, ok_body));
            assert!(
                matches!(outcome, SendOutcome::Unknown(_)),
                "{name} {status}: {outcome:?}"
            );
        }
        for status in [400, 413, 422] {
            let outcome = classify(&reply(status, "Bad request"));
            assert!(
                matches!(outcome, SendOutcome::Rejected(_)),
                "{name} {status}: {outcome:?}"
            );
        }
        let early = classify(&Reply {
            status: 429,
            retry_after: Some(77),
            body: None,
        });
        assert!(
            matches!(
                early,
                SendOutcome::TooEarly {
                    retry_after: Some(77),
                    ..
                }
            ),
            "{name}: {early:?}"
        );
        // Ucięta treść i strona HTML zamiast odpowiedzi to nie sukces.
        for body in [
            None,
            Some("<!DOCTYPE html><html><body>Maintenance</body></html>".to_string()),
        ] {
            let outcome = classify(&Reply {
                status: 200,
                retry_after: None,
                body,
            });
            assert!(
                matches!(outcome, SendOutcome::Unknown(_)),
                "{name}: {outcome:?}"
            );
        }
    }
}

#[test]
fn v160_4b_qrz_answers() {
    let duplicate = "RESULT=FAIL&COUNT=0&REASON=Unable to add QSO to database: duplicate";
    assert_eq!(
        qrz_insert(&reply(200, duplicate), false),
        SendOutcome::AlreadyThere
    );
    assert_eq!(
        qrz_insert(&reply(200, "REASON=x+duplicate&RESULT=FAIL"), false),
        SendOutcome::AlreadyThere
    );
    for (body, replace, accepted) in [
        ("RESULT=REPLACE&COUNT=1&LOGID=5", true, true),
        ("RESULT=REPLACE&COUNT=1&LOGID=5", false, false),
        ("RESULT=OK&COUNT=10", false, false),
        ("RESULT=OK&COUNT=0", false, false),
        ("STATUS=OK", false, false),
        ("", false, false),
    ] {
        let outcome = qrz_insert(&reply(200, body), replace);
        assert_eq!(outcome.is_there(), accepted, "{body}: {outcome:?}");
        assert!(accepted || matches!(outcome, SendOutcome::Unknown(_)));
    }
    for body in [
        "RESULT=AUTH&REASON=no",
        "RESULT=FAIL&REASON=invalid api key 1234",
        "RESULT=FAIL&REASON=invalid+api+key",
    ] {
        let outcome = qrz_insert(&reply(200, body), false);
        assert!(
            matches!(outcome, SendOutcome::Suspend(_)),
            "{body}: {outcome:?}"
        );
    }
    let outcome = qrz_insert(
        &reply(200, "RESULT=FAIL&REASON=wrong station_callsign"),
        false,
    );
    assert_eq!(
        outcome,
        SendOutcome::Rejected("wrong station_callsign".into())
    );
}

#[test]
fn v160_4b_hrdlog_and_hamqth_answers() {
    let hrd = |body: &str| hrdlog(&reply(200, body));
    assert_eq!(hrd("<insert>0</insert>"), SendOutcome::AlreadyThere);
    for error in ["Unknown user", "Invalid token"] {
        assert!(matches!(
            hrd(&format!("<HrdLog><error>{error}</error></HrdLog>")),
            SendOutcome::Suspend(_)
        ));
    }
    assert_eq!(
        hrd("<error>Bad band</error>"),
        SendOutcome::Rejected("Bad band".into())
    );
    assert!(matches!(
        hrd("<insert>yes</insert>"),
        SendOutcome::Unknown(_)
    ));
    assert_eq!(
        hamqth(&reply(400, "QSO rejected: duplicate")),
        SendOutcome::AlreadyThere
    );
}

#[test]
fn v160_4b_cloudlog_messages_mean_check_not_success() {
    let created = |messages: &str| {
        reply(
            201,
            &format!(r#"{{"status":"created","messages":[{messages}]}}"#),
        )
    };
    let duplicate = r#""Duplicate for SP6AAA""#;
    assert_eq!(cloudlog(&created(duplicate), 1), SendOutcome::AlreadyThere);
    assert_eq!(cloudlog(&created(duplicate), 5), SendOutcome::Accepted);
    assert_eq!(cloudlog(&created(r#""""#), 5), SendOutcome::Accepted);
    assert!(matches!(
        cloudlog(&created(r#""Band missing""#), 1),
        SendOutcome::Unknown(reason) if reason.contains("Band missing")
    ));
    assert!(matches!(
        cloudlog(&created(r#""Duplicate", "Band missing""#), 2),
        SendOutcome::Mixed(_)
    ));
    assert!(matches!(
        cloudlog(&reply(201, "created"), 1),
        SendOutcome::Unknown(_)
    ));
}

#[test]
fn v160_4b_eqsl_duplicates_are_already_there() {
    let duplicate = "Warning: Y=2026 M=12 D=25 SP6AAA 20M CW Bad record: Duplicate<BR>";
    let bad = "Warning: Y=2026 M=12 D=25 SP6BBB 20M CW Bad record: Bad mode<BR>";
    let result =
        |added: usize, total: usize| format!("Result: {added} out of {total} records added<BR>");
    let of = |body: &str, records| eqsl(&reply(200, body), records);
    assert_eq!(
        of(&format!("{duplicate}{}", result(0, 1)), 1),
        SendOutcome::AlreadyThere
    );
    assert_eq!(
        of(&format!("{duplicate}{duplicate}{}", result(1, 3)), 3),
        SendOutcome::Accepted
    );
    assert!(matches!(
        of(&format!("{bad}{}", result(0, 1)), 1),
        SendOutcome::Rejected(reason) if reason.contains("Bad mode")
    ));
    assert!(matches!(
        of(&format!("{duplicate}{bad}{}", result(1, 3)), 3),
        SendOutcome::Mixed(_)
    ));
    assert!(matches!(of(&result(2, 2), 3), SendOutcome::Unknown(_)));
    assert!(matches!(of(&result(4, 3), 3), SendOutcome::Unknown(_)));
    assert!(matches!(
        of("Error: No match on eQSL_User/eQSL_Pswd<BR>", 1),
        SendOutcome::Suspend(_)
    ));
    assert!(matches!(
        of("Error: The system is down for maintenance", 1),
        SendOutcome::TooEarly { .. }
    ));
}

#[test]
fn v160_4b_tqsl_exit_codes() {
    use crate::cloud::lotw::{TqslRun, TqslStatus, classify_tqsl_exit};
    for code in 0..=12 {
        let status = classify_tqsl_exit(Some(code));
        let run = TqslRun {
            status,
            exit_code: Some(code),
            stderr_excerpt: String::new(),
            stdout_excerpt: String::new(),
        };
        let outcome = lotw(&run, None);
        // Odmowa paczki z innym znakiem niż dziennik nie wstrzymuje serwisu.
        let other = OtherCall {
            own: "SP6INA/P".into(),
            journal: "SP6INA".into(),
        };
        let for_other = lotw(&run, Some(&other));
        if matches!(code, 2 | 4 | 5 | 8) {
            assert!(matches!(for_other, SendOutcome::Rejected(_)), "{code}");
        } else {
            assert_eq!(for_other, outcome, "{code}");
        }
        let expected = match code {
            0 => "Accepted",
            1 | 2 | 4 | 5 | 10 => "Suspend",
            6 | 7 | 11 => "NotSent",
            8 => "Rejected",
            9 => "Mixed",
            _ => "Unknown",
        };
        assert!(
            format!("{outcome:?}").starts_with(expected),
            "{code}: {outcome:?}"
        );
        assert_eq!(outcome.is_there(), status == TqslStatus::Success);
    }
}

#[test]
fn v160_4b_retry_after_is_seconds_or_a_date() {
    let now = 1_798_200_000;
    assert_eq!(parse_retry_after(" 120 ", now), Some(120));
    let at = jiff::Timestamp::from_second(now + 90).unwrap();
    let date = jiff::fmt::rfc2822::DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&at)
        .unwrap();
    assert_eq!(parse_retry_after(&date, now), Some(90), "{date}");
    assert_eq!(parse_retry_after(&date, now + 500), Some(0));
    assert_eq!(
        parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT", now),
        Some(0)
    );
    assert_eq!(parse_retry_after("soon", now), None);
}

#[test]
fn v160_4b_reasons_are_short_and_without_markup_or_secrets() {
    let long = format!("<b>No</b>\r\n{}", "x".repeat(5000));
    let SendOutcome::Rejected(reason) = clublog_file(&reply(400, &long)) else {
        panic!("rejected");
    };
    assert!(reason.starts_with("HTTP 400: No xxx"), "{reason}");
    assert!(reason.chars().count() < 230);
    assert_eq!(
        redact("key=TEST_SECRET&x", &["TEST_SECRET", "", " "]),
        "key=<redacted>&x"
    );
}

/// Atrapa na `127.0.0.1`: po żądaniu robi to, co każe scenariusz.
fn fake(answer: Option<Vec<u8>>) -> (String, std::thread::JoinHandle<usize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buffer = [0; 4096];
        let read = stream.read(&mut buffer).unwrap();
        if let Some(answer) = answer {
            stream.write_all(&answer).unwrap();
        }
        read
    });
    (url, served)
}

#[tokio::test]
async fn v160_4b_exchange_tells_unsent_from_unknown() {
    let client = crate::core::http::http_client_no_redirect(2);
    // Port bez serwera: serwis nic nie dostał.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/", listener.local_addr().unwrap())
    };
    let outcome = exchange(client.post(closed), &[]).await.unwrap_err();
    assert!(matches!(outcome, SendOutcome::NotSent(_)), "{outcome:?}");

    // Serwis odebrał żądanie i zerwał połączenie: wynik nieznany.
    let (url, served) = fake(None);
    let outcome = exchange(client.post(url).body("qso"), &[])
        .await
        .unwrap_err();
    assert!(matches!(outcome, SendOutcome::Unknown(_)), "{outcome:?}");
    assert!(served.join().unwrap() > 0);

    // Ucięta treść: kod jest znany, treść nie.
    let (url, served) = fake(Some(
        b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nRESULT=OK".to_vec(),
    ));
    let reply = exchange(client.post(url), &[]).await.unwrap();
    assert_eq!((reply.status, reply.body.clone()), (200, None));
    assert!(matches!(qrz_insert(&reply, false), SendOutcome::Unknown(_)));
    served.join().unwrap();

    let (url, served) = fake(Some(
        b"HTTP/1.1 429 Slow\r\nRetry-After: 33\r\nContent-Length: 11\r\n\r\nSECRET slow".to_vec(),
    ));
    let reply = exchange(client.post(url), &["SECRET"]).await.unwrap();
    assert_eq!(
        reply,
        Reply {
            status: 429,
            retry_after: Some(33),
            body: Some("<redacted> slow".into()),
        }
    );
    served.join().unwrap();
}

/// Wavelog odrzuca paczkę kodem 400 `abort`, choć dobre QSO z niej zapisał. Wynik paczki nie jest
/// więc odrzuceniem wszystkich, a pojedynczy duplikat to „już było”.
#[test]
fn v160_4b_a_wavelog_abort_is_not_a_refusal_of_the_whole_batch() {
    let body = r#"{"status":"abort","type":"adif","string":"x","adif_count":3,"adif_errors":1,
        "messages":["Date/Time: 2026-12-25 12:00 Callsign: K1AA Band: 20m Mode: CW Duplicate for SP6INA<br>"]}"#;
    // Reszta paczki jest zapisana, a duplikat już tam był: w serwisie są wszystkie.
    assert_eq!(cloudlog(&reply(400, body), 3), SendOutcome::Accepted);
    assert_eq!(cloudlog(&reply(400, body), 1), SendOutcome::AlreadyThere);
    let both = body.replace("SP6INA<br>", "SP6INA<br>K2BB: band is missing<br>");
    assert!(matches!(
        cloudlog(&reply(400, &both), 3),
        SendOutcome::Mixed(_)
    ));
    let silent = r#"{"status":"abort","messages":[""]}"#;
    assert!(matches!(
        cloudlog(&reply(400, silent), 3),
        SendOutcome::Mixed(_)
    ));
    let bad = r#"{"status":"abort","messages":["K1AA: band is missing<br>"]}"#;
    assert!(matches!(
        cloudlog(&reply(400, bad), 1),
        SendOutcome::Rejected(_)
    ));
    // Klucz tylko do odczytu albo cudzy profil wstrzymuje serwis.
    for status in [401, 403] {
        let refused = reply(status, r#"{"status":"failed","reason":"wrong key"}"#);
        assert!(matches!(cloudlog(&refused, 3), SendOutcome::Suspend(_)));
    }
    // Pusta treść ze stanem 200 nie jest sukcesem.
    assert!(matches!(
        cloudlog(&reply(200, ""), 3),
        SendOutcome::Unknown(_)
    ));
}

/// Hasło odesłane przez serwis znika w każdym zapisie: wprost, jak w adresie, w HTML i w JSON.
#[test]
fn v160_4b_a_secret_is_hidden_in_every_spelling() {
    let secret = "a+b/ ż&<%\"";
    for text in [
        "x=a+b/ ż&<%\";",
        "x=a%2Bb%2F+%C5%BC%26%3C%25%22;",
        "x=a%2bb%2f%20%c5%bc%26%3c%25%22;",
        "x=a+b/ ż&amp;&lt;%&quot;;",
        "x=a+b\\/ ż\\u0026\\u003C%\\\";",
    ] {
        assert_eq!(redact(text, &[secret]), "x=<redacted>;", "{text}");
    }
    let innocent = "Łódź 100%2 a%2";
    assert_eq!(redact(innocent, &[secret, "", "zz"]), innocent);
}

/// Błąd z datą dotyczy jednego QSO: paczkę trzeba podzielić, a nie odrzucić ani powtarzać w
/// całości.
#[test]
fn v160_7b_an_eqsl_error_about_one_qso_splits_the_batch() {
    let body = "<!-- Reply form eQSL.cc ADIF Real-time Interface -->Error: Bad or missing Call \
                for date 2026-12-25 12:00<BR>";
    assert!(matches!(
        eqsl(&reply(200, body), 3),
        SendOutcome::Mixed(reason) if reason.contains("for date")
    ));
    assert!(matches!(
        eqsl(&reply(200, body), 1),
        SendOutcome::Rejected(_)
    ));
    let login = "Error: No match on eQSL_User/eQSL_Pswd<BR>";
    assert!(matches!(
        eqsl(&reply(200, login), 3),
        SendOutcome::Suspend(_)
    ));
}
