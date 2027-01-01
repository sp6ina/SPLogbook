// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy drogi poleceń i zdarzeń JS8Call. Atrapa odpowiada według kodu źródłowego JS8Call
//! (`docs/DIGITAL_MODES_CONTRACT.md`) i stoi na wolnym porcie pętli zwrotnej.

use super::*;
use crate::core::qso::QsoRecord;
use crate::digital::js8call::{Js8CallClient, Js8CallState, Js8ListenerHandle};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::channel;

/// Które JS8Call udaje atrapa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    Older,
    Newer,
}

/// Odpowiedź JS8Call na linię; starsza wersja milczy na nieznane pytania.
fn answer(version: Version, line: &Value) -> Option<Value> {
    let id = line["params"]["_ID"].clone();
    let newer = version == Version::Newer;
    let reply = |name: &str, value: Value, params: Value| {
        let mut params = params;
        params["_ID"] = id.clone();
        Some(json!({ "type": name, "value": value, "params": params }))
    };
    match line["type"].as_str().unwrap() {
        "STATION.GET_CALLSIGN" => reply("STATION.CALLSIGN", json!("SP6INA"), json!({})),
        "STATION.GET_GRID" => reply("STATION.GRID", json!("JO81WA"), json!({})),
        "RIG.GET_FREQ" => reply(
            "RIG.FREQ",
            json!(""),
            json!({ "DIAL": 7_078_000, "OFFSET": 1500, "FREQ": 7_079_500 }),
        ),
        "STATION.GET_INFO" => reply("STATION.INFO", json!("20W DIPOLE"), json!({})),
        "STATION.GET_STATUS" => reply("STATION.STATUS", json!("5"), json!({})),
        "TX.SET_TEXT" => reply("TX.TEXT", line["value"].clone(), json!({})),
        "STATION.VERSION" if newer => {
            reply("STATION.VERSION", json!(""), json!({ "VERSION": "3.0.1" }))
        }
        "STATION.GET_CONFIG" if newer => reply(
            "STATION.CONFIG",
            json!(""),
            json!({ "AUTO_REPLY": false, "HB_TIMER_ACTIVE": true, "HBACK": true, "CAN_HB": true,
                "TX_ENABLED": true, "MY_GROUPS": ["@SPNET", 7] }),
        ),
        "RIG.GET_PTT" if newer => reply(
            "RIG.PTT_STATUS",
            json!(""),
            json!({ "PTT": false, "MESSAGE": "" }),
        ),
        "RIG.TX_HALT" if newer => reply("RIG.TX_HALT", json!(""), json!({ "value": true })),
        _ => None,
    }
}

struct Fake {
    port: u16,
    /// Każda linia od programu.
    lines: Receiver<Value>,
    /// Połączenia, żeby atrapa mogła wysłać własną wiadomość albo się rozłączyć.
    peers: Receiver<TcpStream>,
}

fn fake(version: Version) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (line_tx, lines) = channel();
    let (peer_tx, peers) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            if peer_tx.send(stream.try_clone().unwrap()).is_err() {
                return;
            }
            let line_tx = line_tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let Ok(line) = line else { return };
                    let line: Value = serde_json::from_str(&line).unwrap();
                    if let Some(answer) = answer(version, &line) {
                        let _ = stream.write_all(format!("{answer}\n").as_bytes());
                    }
                    if line_tx.send(line).is_err() {
                        return;
                    }
                }
            });
        }
    });
    Fake { port, lines, peers }
}

struct Program {
    remote: Js8Remote,
    seen: Vec<Js8Event>,
    handle: Js8ListenerHandle,
    /// Bez odbiorców wątek kończy pracę.
    _receivers: (Receiver<Js8CallState>, Receiver<QsoRecord>),
}

const WAIT: Duration = Duration::from_secs(20);

impl Program {
    fn start(port: u16) -> Self {
        let (remote, link) = js8_link();
        let client = Js8CallClient::new("127.0.0.1", port).with_link(link);
        let ((state_tx, states), (qso_tx, qsos)) = (sync_channel(1_000), sync_channel(1_000));
        Self {
            remote,
            seen: Vec::new(),
            handle: client.start_managed_listener(state_tx, qso_tx),
            _receivers: (states, qsos),
        }
    }

    /// Czeka na zdarzenie i zostawia w `seen` wszystkie wcześniejsze.
    fn until(&mut self, wanted: impl Fn(&Js8Event) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self.remote.events.recv_timeout(left);
            let event = event.unwrap_or_else(|_| panic!("no event, seen {:?}", self.seen));
            let found = wanted(&event);
            self.seen.push(event);
            if found {
                return;
            }
        }
    }
}

fn transmit_lines(lines: &Receiver<Value>) -> Vec<Value> {
    let transmits = [
        "TX.SEND_MESSAGE",
        "STATION.SEND_HB",
        "RIG.SET_TUNE",
        "INBOX.STORE_MESSAGE",
    ];
    let lines = lines.try_iter();
    lines
        .filter(|line| transmits.contains(&line["type"].as_str().unwrap()))
        .collect()
}

fn passed(number: u64) -> impl Fn(&Js8Event) -> bool {
    move |event| *event == Js8Event::Delivery(number, Delivery::Passed)
}

/// Setki odebranych ramek, pytania i odpowiedzi: żadnego polecenia nadawania. Jedno kliknięcie
/// daje dokładnie jedno polecenie.
#[test]
fn v160_4a_js8call_gets_one_transmit_command_per_order() {
    for version in [Version::Older, Version::Newer] {
        let fake = fake(version);
        let mut program = Program::start(fake.port);
        program.until(|event| *event == Js8Event::Connected);
        let mut peer = fake.peers.recv_timeout(WAIT).unwrap();
        for n in 0..300 {
            let frame = json!({ "type": "RX.DIRECTED", "value": "", "params": {
                "_ID": -1, "FROM": format!("K{n}ABC"), "TO": "SP6INA", "CMD": " SNR?",
                "TEXT": "", "SNR": -3, "DIAL": 7_078_000, "OFFSET": 1500, "FREQ": 7_079_500 } });
            peer.write_all(format!("{frame}\n").as_bytes()).unwrap();
        }
        program.until(|event| matches!(event, Js8Event::Directed(d) if d.from == "K299ABC"));
        assert_eq!(transmit_lines(&fake.lines), [] as [Value; 0], "{version:?}");

        let text = "K1ABC TNX 73".to_string();
        assert!(program.remote.order(1, Js8Command::Send(text.clone())));
        assert!(
            program
                .remote
                .order(2, Js8Command::SetText("K1ABC HI".to_string()))
        );
        program.until(passed(2));
        program.until(|event| *event == Js8Event::Box("K1ABC HI".to_string()));
        let sent = transmit_lines(&fake.lines);
        assert_eq!(sent.len(), 1, "{version:?}: {sent:?}");
        assert_eq!(sent[0]["type"], "TX.SEND_MESSAGE");
        assert_eq!(sent[0]["value"], text);
        program.handle.stop();
    }
}

/// Rozłączenie: polecenie przepada z wynikiem i nie wychodzi po ponownym połączeniu.
#[test]
fn v160_4a_nothing_is_sent_after_a_reconnection() {
    let fake = fake(Version::Newer);
    let mut program = Program::start(fake.port);
    for number in 1..=3 {
        program.until(|event| *event == Js8Event::Connected);
        let peer = fake.peers.recv_timeout(WAIT).unwrap();
        peer.shutdown(std::net::Shutdown::Both).unwrap();
        program.until(|event| *event == Js8Event::Disconnected);
        assert!(
            program
                .remote
                .order(number, Js8Command::Send("K1ABC HI".to_string()))
        );
        let not_sent = Js8Event::Delivery(number, Delivery::NotSent);
        program.until(|event| *event == not_sent);
    }
    program.until(|event| *event == Js8Event::Connected);
    program.until(|event| matches!(event, Js8Event::Config(_)));
    assert_eq!(transmit_lines(&fake.lines), [] as [Value; 0]);
    program.handle.stop();
}

#[test]
fn v160_4a_both_versions_tell_what_they_know() {
    let facts = |version| {
        let fake = fake(version);
        let mut program = Program::start(fake.port);
        program.until(|event| *event == Js8Event::Status("5".to_string()));
        if version == Version::Newer {
            program.until(|event| matches!(event, Js8Event::Transmits(_)));
        }
        let mut peer = fake.peers.recv_timeout(WAIT).unwrap();
        let ptt = json!({ "type": "RIG.PTT", "value": "on", "params": { "_ID": -1, "PTT": true } });
        peer.write_all(format!("{ptt}\n").as_bytes()).unwrap();
        program.until(|event| *event == Js8Event::Transmits(true));
        program.handle.stop();
        program.seen
    };
    let older = facts(Version::Older);
    assert!(older.contains(&Js8Event::Info("20W DIPOLE".to_string())));
    assert!(
        !older
            .iter()
            .any(|event| matches!(event, Js8Event::Config(_)))
    );
    let config = Js8Config {
        auto_reply: Some(false),
        heartbeat_repeats: Some(true),
        heartbeat_acks: Some(true),
        tx_enabled: Some(true),
        can_heartbeat: Some(true),
        groups: vec!["@SPNET".to_string()],
    };
    assert!(facts(Version::Newer).contains(&Js8Event::Config(config)));
}

/// Gniazdo, które zrywa się przy zapisie.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn v160_4a_every_order_ends_with_a_true_result() {
    let send = || Js8Command::Send("K1ABC HI".to_string());
    let (remote, link) = js8_link();
    let deliveries = |remote: &Js8Remote| {
        let events = remote.events.try_iter();
        events
            .filter_map(|event| match event {
                Js8Event::Delivery(number, delivery) => Some((number, delivery)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // Nadawanie tylko na tym komputerze; wypełnienie pola i zatrzymanie wszędzie.
    let orders = [
        send(),
        Js8Command::Heartbeat,
        Js8Command::SetText(String::new()),
        Js8Command::Halt,
    ];
    for (number, command) in (1..).zip(orders) {
        assert!(remote.order(number, command));
    }
    let mut written = Vec::new();
    assert!(link.write_orders(&mut written, false, || 7));
    let written = String::from_utf8(written).unwrap();
    assert!(!written.contains("SEND"), "{written}");
    assert_eq!(written.lines().count(), 2);
    let expected = [
        (1, Delivery::NotLocal),
        (2, Delivery::NotLocal),
        (3, Delivery::Passed),
        (4, Delivery::Passed),
    ];
    assert_eq!(deliveries(&remote), expected);

    // Zerwane połączenie: nie wiadomo, a następne polecenie już nie wychodzi.
    assert!(remote.order(5, send()) && remote.order(6, send()));
    assert!(!link.write_orders(&mut Broken, true, || 8));
    link.drop_orders();
    assert_eq!(
        deliveries(&remote),
        [(5, Delivery::Unknown), (6, Delivery::NotSent)]
    );

    // Spóźnione polecenie nie wychodzi, a pełna kolejka odmawia od razu.
    let late = Js8Order {
        number: 7,
        command: send(),
        at: Instant::now().checked_sub(COMMAND_LIFE * 2).unwrap(),
    };
    remote.orders.try_send(late).unwrap();
    let mut written = Vec::new();
    assert!(link.write_orders(&mut written, true, || 9));
    assert_eq!(
        (written, deliveries(&remote)),
        (Vec::new(), vec![(7, Delivery::NotSent)])
    );
    let taken = (0..100).filter(|n| remote.order(*n, send())).count();
    assert_eq!(taken, MAX_COMMANDS);
}

#[test]
fn v160_4a_an_overfull_window_queue_drops_events_and_never_blocks() {
    let (remote, link) = js8_link();
    for _ in 0..MAX_EVENTS + 100 {
        link.tell(Js8Event::Connected);
    }
    assert_eq!(remote.events.try_iter().count(), MAX_EVENTS);
}
