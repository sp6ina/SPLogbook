// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy pracy w tle z FLDigi; atrapa stoi na wolnym porcie pętli zwrotnej.

use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Nazwy wywołanych metod.
pub(crate) type Asked = Arc<Mutex<Vec<String>>>;

/// Atrapa XML-RPC FLDigi; `answer` daje tekst albo `None` (błąd metody).
pub(crate) async fn fake_fldigi(answer: fn(&str) -> Option<&'static str>) -> (u16, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Asked::default();
    let log = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 2048];
                while let Ok(length @ 1..) = socket.read(&mut buffer).await {
                    request.extend_from_slice(&buffer[..length]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if !text.contains("</methodCall>") {
                        continue;
                    }
                    request.clear();
                    let method = text.split("<methodName>").nth(1).unwrap();
                    let method = method.split('<').next().unwrap().to_string();
                    let body = match answer(&method) {
                        Some(text) => format!(
                            "<methodResponse><params><param><value><string>{text}</string></value></param></params></methodResponse>"
                        ),
                        None => "<methodResponse><fault><value></value></fault></methodResponse>"
                            .to_string(),
                    };
                    log.lock().unwrap().push(method);
                    let length = body.len();
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {length}\r\n\r\n{body}"
                    );
                    if socket.write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, asked)
}

fn in_a_qso(method: &str) -> Option<&'static str> {
    Some(match method {
        "fldigi.version" => "4.2.13",
        "main.get_frequency" => "14070000.000",
        "modem.get_name" => "BPSK31",
        "main.get_trx_status" => "tx",
        "log.get_call" => "K1ABC",
        "log.get_name" => "Ann &amp; Bob",
        "log.get_qth" | "log.get_rst_in" => "",
        "log.get_rst_out" => "579",
        // Także `log.get_locator`: starsza wersja nie zna wszystkich pól.
        _ => return None,
    })
}

#[tokio::test]
async fn v160_4a_fldigi_state_is_read_and_a_failed_field_is_missing() {
    let (port, _) = fake_fldigi(in_a_qso).await;
    let client = FldigiClient::with_timeout_millis("127.0.0.1", port, 5_000);
    let reading = read(&client, None).await;
    assert!(reading.connected);
    assert_eq!(reading.version.as_deref(), Some("4.2.13"));
    assert_eq!(reading.frequency_hz, Some(14_070_000));
    assert_eq!(reading.mode.as_deref(), Some("BPSK31"));
    assert_eq!(reading.trx, Some(FldigiTrx::Transmitting));
    let expected = FldigiLog {
        call: Some("K1ABC".to_string()),
        name: Some("Ann & Bob".to_string()),
        rst_sent: Some("579".to_string()),
        ..FldigiLog::default()
    };
    assert_eq!(reading.log, expected, "no report is ever made up");
}

#[tokio::test]
async fn v160_4a_fldigi_reading_never_asks_for_transmission() {
    let (port, asked) = fake_fldigi(in_a_qso).await;
    let client = FldigiClient::with_timeout_millis("127.0.0.1", port, 5_000);
    let reader = FldigiReader::start(client);
    let mut readings = reader.readings.clone();
    readings
        .wait_for(|reading| reading.connected)
        .await
        .unwrap();
    let asked = asked.lock().unwrap().clone();
    assert_ne!(asked.len(), 0);
    for method in asked {
        assert!(
            method == "fldigi.version" || method.contains(".get_"),
            "{method}"
        );
    }
}

#[tokio::test]
async fn v160_4a_a_stopped_fldigi_ends_the_reading_at_the_first_field() {
    let port = {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap().port()
    };
    let client = FldigiClient::with_timeout_millis("127.0.0.1", port, 500);
    let reading = read(&client, None).await;
    assert!(!reading.connected && reading.problem.is_some());
}

#[test]
fn v160_4a_the_break_between_attempts_grows() {
    let breaks: Vec<_> = (0..6).map(retry_after).collect();
    assert!(breaks.is_sorted());
    assert_eq!(
        (breaks[0], breaks[5]),
        (READ_EVERY, Duration::from_secs(30))
    );
}

const RECORD: &str = "<FREQ:9>14.070500<CALL:5>K1ABC<MODE:3>PSK<SUBMODE:5>PSK31<QSO_DATE:8>20260102<TIME_ON:4>1015<TIME_OFF:4>1015<BAND:3>20m<EOR>";

#[test]
fn v160_4a_a_fldigi_datagram_becomes_a_qso_without_made_up_data() {
    let qso = qso_from_datagram(RECORD).unwrap();
    assert_eq!((qso.callsign.as_str(), qso.band.as_str()), ("K1ABC", "20m"));
    assert_eq!(
        (qso.mode.as_str(), qso.submode.as_deref()),
        ("PSK", Some("PSK31"))
    );
    assert_eq!((qso.rst_sent.as_str(), qso.rst_rcvd.as_str()), ("", ""));
    assert_eq!(qso.time_off, None, "FLDigi repeats the start there");
    let later = RECORD.replace("<TIME_OFF:4>1015", "<TIME_OFF:4>1021");
    assert!(qso_from_datagram(&later).unwrap().time_off.is_some());
}

#[tokio::test]
async fn v160_4a_only_whole_records_reach_the_log() {
    let mut listener = FldigiLogListener::start(0).unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let test = "<FLDIGI_TEST:4>Test<STATION_CALLSIGN:5>W1HKJ<EOR>";
    let undated = RECORD.replace("<QSO_DATE:8>20260102", "");
    for text in [
        test.as_bytes(),
        b"\xff\xfe\x00",
        b"",
        undated.as_bytes(),
        RECORD.as_bytes(),
    ] {
        sender.send_to(text, listener.address).await.unwrap();
    }
    let mut next = async || {
        let qso = tokio::time::timeout(Duration::from_secs(10), listener.qsos.recv()).await;
        qso.unwrap().unwrap()
    };
    // Próba z ustawień i śmieci nic nie znaczą, a o QSO bez daty operator musi się dowiedzieć.
    assert!(next().await.is_none());
    assert_eq!(next().await.unwrap().callsign, "K1ABC");
    assert!(listener.qsos.try_recv().is_err());
}

#[tokio::test]
async fn v160_4a_a_busy_port_is_an_error() {
    let first = FldigiLogListener::start(0).unwrap();
    assert!(FldigiLogListener::start(first.address.port()).is_err());
}

/// `G-09-MED-02`: gdy na porcie odpowiada coś innego, połączenia z FLDigi nie ma, także po
/// wcześniejszym udanym odczycie.
#[tokio::test]
async fn v160_7b_another_server_on_the_port_is_not_fldigi() {
    for reply in [
        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        "",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let client = FldigiClient::new("127.0.0.1", port);
        let reading = read(&client, Some("4.2.13".to_string())).await;
        assert!(!reading.connected && reading.problem.is_some(), "{reply}");
        server.abort();
    }
}
