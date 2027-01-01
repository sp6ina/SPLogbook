// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ramki API JS8Call (`v1.6.0` #4, `4A`). Złożone według kodu źródłowego JS8Call
//! (`docs/DIGITAL_MODES_CONTRACT.md`), nie nagrane z prawdziwego programu.

use super::*;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, sync_channel};

/// `LOG.QSO` tak, jak składa je JS8Call: raporty w `RPT.*`, czas w ms, ADIF w `value`.
fn log_qso_frame() -> Value {
    json!({
        "type": "LOG.QSO",
        "value": "<call:5>K1ABC <gridsquare:4>FN42 <mode:4>MFSK <submode:3>JS8 <rst_sent:3>-07 \
                  <rst_rcvd:3>-12 <qso_date:8>20260102 <time_on:6>101500 <qso_date_off:8>20260102 \
                  <time_off:6>103000 <band:3>20m <freq:9>14.079500 <station_callsign:6>SP6INA \
                  <my_gridsquare:6>JO81WA <comment:5>hello <name:4>John <operator:6>SP6ABC",
        "params": {
            "_ID": -1,
            "UTC.ON": 1_767_348_900_000_i64,
            "UTC.OFF": 1_767_349_800_000_i64,
            "CALL": "K1ABC", "GRID": "FN42", "FREQ": 14_079_500,
            "MODE": "MFSK", "SUBMODE": "JS8",
            "RPT.SENT": "-07", "RPT.RECV": "-12",
            "NAME": "John", "COMMENTS": "hello",
            "STATION.OP": "SP6ABC", "STATION.CALL": "SP6INA", "STATION.GRID": "JO81WA",
            "EXTRA": {}
        }
    })
}

/// Chwila odbioru: inna data i godzina niż w ramce.
fn received_at() -> jiff::Timestamp {
    "2026-12-25T20:21:22Z".parse().unwrap()
}

fn build(params: &Value, adif: &str) -> Option<QsoRecord> {
    build_qso_from_js8(params, adif, 14_078_000, "JO81", received_at())
}

fn assert_real_data(qso: &QsoRecord) {
    assert_eq!(qso.callsign, "K1ABC");
    assert_eq!(
        (qso.rst_sent.as_str(), qso.rst_rcvd.as_str()),
        ("-07", "-12")
    );
    assert_eq!(
        (qso.qso_date.as_str(), qso.time_on.as_str()),
        ("20260102", "101500")
    );
    assert_eq!(qso.time_off.as_deref(), Some("103000"));
    assert_eq!((qso.band.as_str(), qso.mode.as_str()), ("20m", "JS8"));
    assert_eq!(qso.submode, None);
    assert_eq!(qso.freq, Some(14.0795));
    assert_eq!(qso.gridsquare.as_deref(), Some("FN42"));
    assert_eq!(qso.name.as_deref(), Some("John"));
    assert_eq!(qso.comment.as_deref(), Some("hello"));
    assert_eq!(qso.operator.as_deref(), Some("SP6ABC"));
    assert_eq!(qso.station_callsign.as_deref(), Some("SP6INA"));
    assert_eq!(qso.my_gridsquare.as_deref(), Some("JO81WA"));
}

#[test]
fn v160_4a_a_logged_qso_keeps_its_reports_and_times() {
    let frame = log_qso_frame();
    let adif = frame["value"].as_str().unwrap();
    assert_real_data(&build(&frame["params"], adif).unwrap());
    // Każde ze źródeł wystarcza samo.
    assert_real_data(&build(&frame["params"], "").unwrap());
    assert_real_data(&build(&Value::Null, adif).unwrap());
}

#[test]
fn v160_4a_missing_reports_stay_empty_and_the_record_fills_missing_fields() {
    let bare = json!({ "CALL": "k1abc", "RPT.SENT": "", "UTC.ON": 0 });
    let qso = build(&bare, "").unwrap();
    assert_eq!((qso.rst_sent.as_str(), qso.rst_rcvd.as_str()), ("", ""));
    // JS8Call wysyła `LOG.QSO` przy zapisie, więc bez czasu zostaje chwila odbioru.
    assert_eq!(
        (qso.qso_date.as_str(), qso.time_on.as_str()),
        ("20261225", "202122")
    );
    assert_eq!((qso.freq, qso.band.as_str()), (Some(14.078), "20m"));
    assert_eq!(qso.my_gridsquare.as_deref(), Some("JO81"));

    let mut frame = log_qso_frame();
    let params = frame["params"].as_object_mut().unwrap();
    for name in ["RPT.SENT", "UTC.ON", "UTC.OFF", "NAME", "FREQ"] {
        params.remove(name);
    }
    assert_real_data(&build(&frame["params"], frame["value"].as_str().unwrap()).unwrap());

    // Rekord innej stacji nie uzupełnia tego QSO.
    let other = frame["value"].as_str().unwrap().replace("K1ABC", "K9XYZ");
    let qso = build(&json!({ "CALL": "K1ABC" }), &other).unwrap();
    assert_eq!((qso.rst_sent.as_str(), qso.name), ("", None));
}

#[test]
fn v160_4a_earlier_field_names_still_work() {
    let params = json!({
        "CALL": "K1ABC", "GRID": " FN31pr", "SNR": -12, "RST_SENT": 5,
        "QSO_DATE": "20260103", "TIME_ON": "0915", "DIAL": 7_078_000,
    });
    let qso = build(&params, "").unwrap();
    assert_eq!(
        (qso.rst_sent.as_str(), qso.rst_rcvd.as_str()),
        ("+05", "-12")
    );
    assert_eq!(
        (qso.qso_date.as_str(), qso.time_on.as_str()),
        ("20260103", "0915")
    );
    assert_eq!((qso.band.as_str(), qso.freq), ("40m", Some(7.078)));
    assert_eq!(qso.gridsquare.as_deref(), Some("FN31pr"));
}

#[test]
fn v160_4a_a_message_without_a_callsign_is_not_a_qso() {
    for (params, adif) in [
        (Value::Null, ""),
        (json!({ "CALL": "  " }), "<freq:6>14.078"),
        (
            json!({ "CALL": 7, "UTC.ON": "x", "FREQ": [1] }),
            "\u{0}<call:99>K1",
        ),
        (json!([1, 2]), "<call:-1>K1ABC"),
    ] {
        assert!(build(&params, adif).is_none(), "{params} {adif}");
    }
    // Czas spoza zakresu i dziwne typy nie psują reszty.
    let odd = json!({
        "CALL": "K1ABC", "UTC.ON": i64::MAX, "UTC.OFF": -5, "FREQ": -1.0, "RPT.RECV": null,
        "EXTRA": "x", "NAME": {}
    });
    let qso = build(&odd, "").unwrap();
    assert_eq!(qso.qso_date, "20261225");
    assert_eq!((qso.rst_rcvd.as_str(), qso.name), ("", None));
}

/// Stan po kolejnych wiadomościach i wynik ostatniej.
fn after(messages: &[Value]) -> (Js8CallState, Flow, usize) {
    let mut logged = Vec::new();
    let mut state = Js8CallState::default();
    let mut flow = Flow::Continue;
    for message in messages {
        let message = serde_json::from_value(message.clone()).unwrap();
        flow = process_message(&message, &mut state, &mut logged, received_at());
    }
    (state, flow, logged.len())
}

#[test]
fn v160_4a_the_dial_frequency_is_not_the_transmit_frequency() {
    let rig = json!({ "type": "RIG.FREQ", "value": "",
        "params": { "_ID": 7, "FREQ": 14_079_500, "DIAL": 14_078_000, "OFFSET": 1500 } });
    let (state, ..) = after(std::slice::from_ref(&rig));
    assert_eq!((state.dial_freq_hz, state.offset_hz), (14_078_000, 1500));
    let no_dial = json!({ "type": "RIG.FREQ", "value": "",
        "params": { "FREQ": 14_079_500, "OFFSET": 1500 } });
    assert_eq!(after(&[no_dial]).0.dial_freq_hz, 14_078_000);
    let status = json!({ "type": "STATION.STATUS", "value": "", "params":
        { "FREQ": 7_079_000, "DIAL": 7_078_000, "OFFSET": 1000, "SPEED": 1, "SELECTED": "" } });
    let (state, ..) = after(&[rig.clone(), status]);
    assert_eq!((state.dial_freq_hz, state.speed), (7_078_000, 1));
    let heard = json!({ "type": "RX.SPOT", "value": "", "params":
        { "CALL": "K1ABC", "GRID": " FN42", "DIAL": 10_130_000, "FREQ": 10_131_200 } });
    let (state, ..) = after(&[rig, heard]);
    assert_eq!(state.dial_freq_hz, 10_130_000);
    assert_eq!(state.last_heard[0].grid, "FN42");
    assert_eq!(state.last_heard[0].snr, None, "a missing SNR is not 0 dB");
}

#[test]
fn v160_4a_errors_closing_and_junk_are_understood() {
    let full = json!({ "type": "API.ERROR", "value": "Connections Full", "params": {"_ID": -1} });
    let (state, flow, _) = after(&[full]);
    assert_eq!(
        (state.problem, flow),
        (Some(Js8Problem::ConnectionsFull), Flow::Disconnect)
    );
    let closing = json!({ "type": "STATION.CLOSING", "value": "", "params": {"REASON": "x"} });
    let (state, flow, _) = after(&[closing]);
    assert_eq!(
        (state.problem, flow),
        (Some(Js8Problem::Closing), Flow::Disconnect)
    );
    let junk = [
        json!({ "type": "API.ERROR", "value": "bad json" }),
        json!({ "type": "RIG.FREQ", "value": {}, "params": [] }),
        json!({ "type": "STATION.CALLSIGN", "value": 5 }),
        json!({ "type": "STATION.VERSION" }),
        json!({ "type": "LOG.QSO", "value": 1 }),
        json!({ "type": "RX.SPOT", "params": { "SNR": 1e300, "CALL": "" } }),
        json!({ "type": "" }),
    ];
    let (state, flow, qsos) = after(&junk);
    assert_eq!(
        (state, flow, qsos),
        (Js8CallState::default(), Flow::Continue, 0)
    );
}

#[test]
fn v160_4a_retries_slow_down_and_a_full_server_waits_longer() {
    let steps: Vec<u128> = (1..=6).map(|n| retry_after(n, None).as_millis()).collect();
    assert_eq!(steps, [500, 1_000, 2_000, 5_000, 10_000, 10_000]);
    assert_eq!(
        retry_after(1, Some(Js8Problem::ConnectionsFull)),
        FULL_RETRY
    );
}

#[test]
fn v160_4a_an_unanswered_query_ends_as_unknown() {
    let start = Instant::now();
    let mut queries = Js8Queries::new(1000);
    let lines = queries.due(start, false);
    let asked: Vec<Js8Message> = lines
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let types: Vec<&str> = asked.iter().map(|m| m.msg_type.as_str()).collect();
    assert_eq!(
        types,
        [
            "STATION.GET_CALLSIGN",
            "STATION.GET_GRID",
            "RIG.GET_FREQ",
            "STATION.VERSION"
        ]
    );
    assert!(lines.iter().all(|line| line.ends_with('\n')));
    assert!(queries.due(start, false).is_empty(), "asked once");
    for (id, answer) in [
        (1000, json!(1000)),
        (1001, json!("1001")),
        (1002, json!(1002)),
    ] {
        assert_eq!(asked[usize::try_from(id - 1000).unwrap()].id(), Some(id));
        let answer = json!({ "type": "x", "params": { "_ID": answer } });
        queries.answered(&serde_json::from_value(answer).unwrap());
    }
    assert!(queries.waiting(start), "the version has no answer yet");
    assert!(!queries.waiting(start + ANSWER_TIMEOUT));
    let again = queries.due(start + FREQUENCY_POLL, false);
    assert_eq!(again.len(), 1, "the frequency is asked again");
    assert!(again[0].contains("RIG.GET_FREQ"));
}

fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// Pierwszy stan spełniający warunek, najwyżej po 10 s.
fn state_when(rx: &Receiver<Js8CallState>, wanted: impl Fn(&Js8CallState) -> bool) -> Js8CallState {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let state = rx.recv_timeout(left).expect("the expected state arrives");
        if wanted(&state) {
            return state;
        }
    }
}

/// Atrapa JS8Call: odpowiada na zapytania; `newer` zna też wersję.
fn mock_js8call(listener: TcpListener, newer: bool) -> std::thread::JoinHandle<Vec<String>> {
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut asked = Vec::new();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let message: Js8Message = serde_json::from_str(&line).unwrap();
            let id = message.id().unwrap();
            let answer = match message.msg_type.as_str() {
                "STATION.GET_CALLSIGN" => json!({ "type": "STATION.CALLSIGN", "value": "SP6INA",
                    "params": { "_ID": id } }),
                "STATION.GET_GRID" => json!({ "type": "STATION.GRID", "value": "JO81WA",
                    "params": { "_ID": id } }),
                "RIG.GET_FREQ" => json!({ "type": "RIG.FREQ", "value": "", "params":
                    { "_ID": id, "FREQ": 14_079_500, "DIAL": 14_078_000, "OFFSET": 1500 } }),
                "STATION.VERSION" if newer => json!({ "type": "STATION.VERSION", "value": "",
                    "params": { "_ID": id, "VERSION": "3.0.1" } }),
                _ => Value::Null,
            };
            asked.push(message.msg_type);
            if !answer.is_null() {
                writeln!(out, "{answer}").unwrap();
            }
        }
        asked
    })
}

#[test]
fn v160_4a_the_client_asks_a_newer_and_an_older_js8call() {
    for newer in [true, false] {
        let (listener, port) = listen();
        let server = mock_js8call(listener, newer);
        let (state_tx, state_rx) = sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = sync_channel(MAX_WAITING_STATES);
        let mut handle =
            Js8CallClient::new("127.0.0.1", port).start_managed_listener(state_tx, qso_tx);
        let first = state_when(&state_rx, |state| state.connected);
        assert!(first.asking);
        let state = state_when(&state_rx, |state| !state.asking);
        assert!(state.connected);
        assert_eq!(
            (state.callsign.as_str(), state.grid.as_str()),
            ("SP6INA", "JO81WA")
        );
        assert_eq!(state.dial_freq_hz, 14_078_000);
        assert_eq!(state.version.as_deref(), newer.then_some("3.0.1"));
        handle.stop();
        let asked = server.join().unwrap();
        assert!(
            asked
                .iter()
                .all(|kind| kind.contains("GET") || kind == "STATION.VERSION"),
            "only questions are sent: {asked:?}"
        );
    }
}

#[test]
fn v160_4a_a_full_server_is_not_asked_again_at_once() {
    let (listener, port) = listen();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        writeln!(
            stream,
            r#"{{"type":"API.ERROR","value":"Connections Full","params":{{"_ID":-1}}}}"#
        )
        .unwrap();
        drop(stream);
        listener.set_nonblocking(true).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        listener.accept().is_ok()
    });
    let (state_tx, state_rx) = sync_channel(MAX_WAITING_STATES);
    let (qso_tx, _qso_rx) = sync_channel(MAX_WAITING_STATES);
    let mut handle = Js8CallClient::new("127.0.0.1", port).start_managed_listener(state_tx, qso_tx);
    let state = state_when(&state_rx, |state| state.problem.is_some());
    assert_eq!(state.problem, Some(Js8Problem::ConnectionsFull));
    assert!(!state.connected && !state.asking);
    assert!(!server.join().unwrap(), "no second connection within 1.5 s");
    let started = Instant::now();
    handle.stop();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the pause does not delay stop()"
    );
}

/// Nazwa bez adresu to błąd. Na porcie, który dawniej dostałby połączenie, nikt go nie widzi.
#[test]
fn v160_4a_an_unknown_host_never_connects_to_this_computer() {
    let (listener, port) = listen();
    listener.set_nonblocking(true).unwrap();
    let (state_tx, state_rx) = sync_channel(MAX_WAITING_STATES);
    let (qso_tx, _qso_rx) = sync_channel(MAX_WAITING_STATES);
    // Za długa nazwa: resolver odmawia od razu, bez pytania sieci.
    let name = "x".repeat(300);
    let mut handle = Js8CallClient::new(name, port).start_managed_listener(state_tx, qso_tx);
    let state = state_when(&state_rx, |_| true);
    assert_eq!(state.problem, Some(Js8Problem::UnknownHost));
    assert!(!state.connected);
    std::thread::sleep(Duration::from_millis(700));
    assert!(listener.accept().is_err(), "nothing connected to 127.0.0.1");
    handle.stop();
}

#[test]
fn v160_4a_broken_bytes_cost_one_line_not_the_connection() {
    let (listener, port) = listen();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .write_all(b"\xff\xfe{\"type\":\"X\"}\n\n{}\n[1]\n{\"type\":null}\n")
            .unwrap();
        stream
            .write_all(b"{\"type\":\"STATION.GRID\",\"value\":\"JO81\"}\n")
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
    });
    let (state_tx, state_rx) = sync_channel(MAX_WAITING_STATES);
    let (qso_tx, qso_rx) = sync_channel(MAX_WAITING_STATES);
    let mut handle = Js8CallClient::new("127.0.0.1", port).start_managed_listener(state_tx, qso_tx);
    assert!(state_when(&state_rx, |state| !state.grid.is_empty()).connected);
    handle.stop();
    server.join().unwrap();
    assert_eq!(qso_rx.iter().count(), 0);
}

/// `D-09-MED-04`: zalew wiadomości z serwera nie rośnie w pamięci, QSO nie giną, a ostatni stan
/// dociera, gdy okno znów czyta.
#[test]
fn v160_7b_a_flood_of_messages_is_limited_and_loses_no_qso() {
    const QSOS: usize = 40;
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let sender = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        for number in 0..QSOS {
            for heard in 0..20 {
                let dial = 14_000_000 + number * 100 + heard;
                writeln!(
                    stream,
                    r#"{{"type":"RIG.FREQ","value":"","params":{{"DIAL":{dial}}}}}"#
                )
                .unwrap();
            }
            writeln!(
                stream,
                r#"{{"type":"LOG.QSO","value":"","params":{{"CALL":"K{number}ABC"}}}}"#
            )
            .unwrap();
        }
        stream
    });
    let (state_tx, state_rx) = sync_channel(4);
    let (qso_tx, qso_rx) = sync_channel(2);
    let client = Js8CallClient::new("127.0.0.1", port);
    let mut handle = client.start_managed_listener(state_tx, qso_tx);
    let calls: Vec<String> = (0..QSOS)
        .map(|_| {
            qso_rx
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
                .qso
                .callsign
        })
        .collect();
    let expected: Vec<String> = (0..QSOS).map(|n| format!("K{n}ABC")).collect();
    assert_eq!(calls, expected);
    let last = 14_000_000 + (QSOS as u64 - 1) * 100 + 19;
    let asked = Instant::now();
    let state = state_when(&state_rx, |state| state.dial_freq_hz == last);
    // Od razu, a nie z następną zmianą stanu.
    assert!(asked.elapsed() < Duration::from_secs(3), "{asked:?}");
    assert_eq!(state.remote, None);
    // Kanał pełny QSO nie blokuje zatrzymania.
    drop(sender.join().unwrap());
    handle.stop();
}

#[test]
fn v160_7b_too_long_fields_from_the_server_are_refused() {
    let long = "A".repeat(5_000);
    let messages = [
        json!({ "type": "STATION.CALLSIGN", "value": long }),
        json!({ "type": "STATION.GRID", "value": long }),
        json!({ "type": "RX.SPOT", "params": { "CALL": long } }),
        json!({ "type": "RX.SPOT", "params": { "CALL": "K1ABC", "GRID": long } }),
        json!({ "type": "LOG.QSO", "value": "", "params": { "CALL": long } }),
    ];
    let (state, _, qsos) = after(&messages);
    assert_eq!(
        (state.callsign.as_str(), state.grid.as_str(), qsos),
        ("", "", 0)
    );
    let heard: Vec<_> = (state.last_heard.iter())
        .map(|heard| (heard.callsign.as_str(), heard.grid.as_str()))
        .collect();
    assert_eq!(heard, [("K1ABC", "")]);
}
