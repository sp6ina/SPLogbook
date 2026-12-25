// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wavelog i Cloudlog na atrapie na `127.0.0.1`. Odpowiedzi są ułożone według publicznego kodu
//! obu programów, a nie nagrane.

use super::*;
use crate::cloud::clublog::tests::FakeApi;
use std::sync::Arc;

const KEY: &str = "wl_TEST_SECRET_DO_NOT_USE";

pub(crate) fn record(call: &str, time: &str, more: &str) -> String {
    format!(
        "<CALL:{}>{call}<QSO_DATE:8>20261225<TIME_ON:4>{time}<BAND:3>20m<MODE:2>CW\
         <STATION_CALLSIGN:6>SP6INA{more}<EOR>\n",
        call.len()
    )
}

pub(crate) fn log_page(records: &[String], last: i64) -> String {
    json!({
        "status": "successful",
        "message": "Export successful",
        "lastfetchedid": last,
        "exported_qsos": records.len(),
        "adif": format!("Wavelog ADIF export\n<ADIF_VER:5>3.1.4<EOH>\n{}", records.concat()),
    })
    .to_string()
}

pub(crate) const NOTHING: &str = r#"{"status":"successful","message":"No new QSOs available.",
    "lastfetchedid":7,"exported_qsos":0,"adif":null}"#;

fn stations() -> String {
    r#"[{"station_id":"1","station_profile_name":"Home","station_callsign":"sp6ina",
         "station_gridsquare":"JO80","station_active":"1"},
        {"station_id":2,"station_profile_name":"Portable","station_callsign":"SP6INA/P",
         "station_gridsquare":"JO81","station_active":null}]"#
        .into()
}

fn server(fake: &FakeApi) -> Server {
    Server::new(fake.base.trim_end_matches("/api/v1"), KEY, "1").unwrap()
}

#[test]
fn v160_4b_the_wavelog_address_works_with_and_without_index_php() {
    for (address, base) in [
        (
            "https://log.example.com",
            "https://log.example.com/index.php/api",
        ),
        (
            "https://log.example.com/ ",
            "https://log.example.com/index.php/api",
        ),
        (
            "https://log.example.com/index.php",
            "https://log.example.com/index.php/api",
        ),
        (
            "https://log.example.com/index.php/",
            "https://log.example.com/index.php/api",
        ),
        (
            "https://log.example.com/index.php/api",
            "https://log.example.com/index.php/api",
        ),
        (
            "https://example.com/wavelog/api",
            "https://example.com/wavelog/api",
        ),
    ] {
        assert_eq!(api_base(address), base, "{address}");
        assert_eq!(api_base(&api_base(address)), base);
    }
    assert_eq!(Server::new(" ", KEY, "1"), None);
    assert_eq!(Server::new("https://log.example.com", "", "1"), None);
}

#[tokio::test]
async fn v160_4b_the_check_tells_wavelog_from_cloudlog() {
    let fake = FakeApi::start(|line| {
        if line.contains("/station_info/") {
            (200, "", stations())
        } else if line.contains("/version") {
            (200, "", r#"{"status":"ok","version":"2.1.1"}"#.into())
        } else {
            let xml = "<auth><status>Valid</status><rights>r</rights></auth>";
            (200, "", xml.into())
        }
    });
    let info = server(&fake).check().await.unwrap();
    assert_eq!(info.wavelog.as_deref(), Some("2.1.1"));
    assert_eq!(info.can_write, Some(false));
    assert!(info.base.ends_with("/index.php/api"));
    assert_eq!(info.stations.len(), 2);
    assert_eq!(info.stations[0].callsign, "SP6INA");
    assert!(info.stations[0].active && !info.stations[1].active);
    assert_eq!(info.stations[1].id, "2");
    assert!(!format!("{info:?} {:?}", server(&fake)).contains("SECRET"));

    // Cloudlog nie zna pytania o wersję, a adres bez `index.php` też bywa jedynym dobrym.
    let fake = FakeApi::start(|line| {
        if line.contains("index.php") || line.contains("/version") {
            (404, "", "<html>404 Page Not Found</html>".into())
        } else if line.contains("/station_info/") {
            (200, "", stations())
        } else {
            let xml = "<auth><status>Valid</status><rights>rw</rights></auth>";
            (200, "", xml.into())
        }
    });
    let info = server(&fake).check().await.unwrap();
    assert_eq!((info.wavelog, info.can_write), (None, Some(true)));
    assert!(info.base.ends_with("/api") && !info.base.contains("index.php"));
}

/// Odmowa to jedno żądanie, a klucz ze ścieżki adresu nie trafia do żadnego komunikatu.
#[tokio::test]
async fn v160_4b_a_wavelog_refusal_is_one_request_without_the_key() {
    for status in [401, 403] {
        let fake = FakeApi::start(move |_| {
            let body = format!(r#"{{"status":"failed","reason":"wrong api key {KEY}"}}"#);
            (status, "", body)
        });
        let error = server(&fake).check().await.unwrap_err();
        assert!(matches!(error, WavelogError::Refused(_)), "{error:?}");
        let shown = format!(
            "{error:?} {}",
            error.msg().text(crate::core::i18n::Language::En)
        );
        assert!(!shown.contains("SECRET"), "{shown}");
        assert_eq!(fake.requests().len(), 1);
        let stop = AtomicBool::new(false);
        let error = server(&fake).read_log(0, &stop, |_| true).await;
        assert!(matches!(error, Err(WavelogError::Refused(_))));
        assert_eq!(fake.requests().len(), 1);
    }
    let gone = Server::new("http://127.0.0.1:1", KEY, "1").unwrap();
    let error = gone.check().await.unwrap_err();
    assert!(!format!("{error:?}").contains("SECRET"), "{error:?}");
    let public = Server::new("http://log.example.com", KEY, "1").unwrap();
    assert_eq!(public.check().await, Err(WavelogError::Cleartext));
    let stop = AtomicBool::new(false);
    let read = public.read_log(0, &stop, |_| true).await;
    assert_eq!(read, Err(WavelogError::Cleartext));
}

#[tokio::test]
async fn v160_4b_a_page_without_an_api_is_said_so() {
    for body in ["<html>Welcome</html>", "{}", r#"[{"id":1}]"#] {
        let fake = FakeApi::start(move |_| (200, "", body.into()));
        assert_eq!(server(&fake).check().await, Err(WavelogError::NoApi));
        assert_eq!(fake.requests().len(), 2);
    }
    let fake = FakeApi::start(|_| (429, "Retry-After: 120\r\n", "{}".into()));
    assert_eq!(server(&fake).check().await, Err(WavelogError::Later(120)));
    let fake = FakeApi::start(|_| (500, "", "oops".into()));
    assert_eq!(
        server(&fake).check().await,
        Err(WavelogError::Failed("HTTP 500: oops".into()))
    );
}

/// Strony idą po numerach do końca; numer, który nie rośnie, kończy odczyt błędem.
#[tokio::test]
async fn v160_4b_the_wavelog_log_is_read_page_by_page() {
    let full: Vec<String> = (0..PAGE)
        .map(|n| record("K1AA", &format!("{:04}", n % 60), ""))
        .collect();
    let pages = Arc::new([
        log_page(&full, 5000),
        log_page(&[record("K2BB", "1200", "")], 5007),
    ]);
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let answers = Arc::clone(&pages);
    let fake = FakeApi::start(move |_| {
        (
            200,
            "",
            answers[asked.fetch_add(1, Ordering::SeqCst).min(1)].clone(),
        )
    });
    let stop = AtomicBool::new(false);
    let mut sizes = Vec::new();
    let wavelog = server(&fake);
    let read = wavelog.read_log(4, &stop, |page| {
        sizes.push(page.len());
        true
    });
    assert_eq!(read.await, Ok(5007));
    assert_eq!(sizes, [PAGE, 1]);
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    for (request, after) in requests.iter().zip([4, 5000]) {
        assert!(request.starts_with("POST /index.php/api/get_contacts_adif "));
        let body = request.split_once("\r\n\r\n").unwrap().1;
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["fetchfromid"], after);
        assert_eq!(
            (&body["station_id"], &body["limit"]),
            (&json!("1"), &json!(PAGE))
        );
    }

    let same = Arc::clone(&pages);
    let fake = FakeApi::start(move |_| (200, "", same[0].clone()));
    let read = server(&fake).read_log(0, &stop, |_| true).await;
    assert_eq!(read, Err(WavelogError::Shape));
    assert_eq!(fake.requests().len(), 2);
    // Odbiorca może zatrzymać odczyt; numer mówi, od czego zacząć następnym razem.
    let fake = FakeApi::start(move |_| (200, "", pages[0].clone()));
    assert_eq!(server(&fake).read_log(0, &stop, |_| false).await, Ok(5000));
    let fake = FakeApi::start(|_| (200, "", NOTHING.into()));
    assert_eq!(server(&fake).read_log(7, &stop, |_| true).await, Ok(7));
}

#[test]
fn v160_4b_a_cut_or_strange_page_is_not_an_empty_log() {
    let good = log_page(&[record("K1AA", "1200", "")], 9);
    assert_eq!(read_page(&good).unwrap().records.len(), 1);
    let declared_more = good.replace(r#""exported_qsos":1"#, r#""exported_qsos":2"#);
    for body in [
        &good[..good.len() / 2],
        declared_more.as_str(),
        "",
        "{}",
        "<html></html>",
        r#"{"status":"failed","reason":"wrong JSON"}"#,
        r#"{"status":"successful","lastfetchedid":3,"exported_qsos":1,"adif":null}"#,
        r#"{"status":"successful","exported_qsos":0}"#,
    ] {
        assert_eq!(read_page(body), None, "{body}");
    }
    let text = good.replace(r#""lastfetchedid":9"#, r#""lastfetchedid":"9""#);
    assert_eq!(read_page(&text).unwrap().last, 9);
}

/// Każde potwierdzenie trafia do swojego serwisu, nigdy do wspólnego pola.
#[test]
fn v160_4b_wavelog_confirmations_keep_their_own_service() {
    let more = "<LOTW_QSL_RCVD:1>Y<LOTW_QSLRDATE:8>20261226<EQSL_QSL_RCVD:1>N<QSL_RCVD:1>Y\
                <QRZCOM_QSO_DOWNLOAD_STATUS:1>Y<QRZCOM_QSO_DOWNLOAD_DATE:8>20261227";
    let page = read_page(&log_page(&[record("K1AA", "1200", more)], 1)).unwrap();
    let found = page.records[0].confirmations();
    let services: Vec<_> = found
        .iter()
        .map(|(service, item)| (*service, item.rdate.as_deref()))
        .collect();
    assert_eq!(
        services,
        [
            (ConfirmService::Lotw, Some("20261226")),
            (ConfirmService::Wavelog, None),
            (ConfirmService::Qrz, Some("20261227")),
        ]
    );
    assert_eq!(found[0].1.own_call.as_deref(), Some("SP6INA"));
    let qso = page.records.into_iter().next().unwrap().into_qso();
    let sent = crate::core::upload_state::upload_status(&qso, UploadTarget::Cloudlog);
    assert_eq!(sent, Some("Y"), "it never returns to the server");
}
