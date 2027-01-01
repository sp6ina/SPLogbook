// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Połączenie z węzłem (`v1.6.0` #7B); węzeł udaje gniazdo na pętli zwrotnej.

use super::*;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

const WAIT: Duration = Duration::from_secs(10);
const LINE: &str = "DX de SP0TST: 14025.0 K1ABC CW 1415Z";

/// Klient połączony z atrapą węzła.
struct Session {
    events: std::sync::mpsc::Receiver<ClusterEvent>,
    commands: UnboundedSender<String>,
    spots: UnboundedSender<DxSpot>,
    stop: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    node: BufReader<TcpStream>,
}

impl Session {
    async fn start() -> (TcpListener, Self) {
        let (listener, mut session) = Self::connect().await;
        session.say("login: ").await;
        assert_eq!(session.heard().await, "SP0TST");
        session.say("\r\nHello SP0TST\r\n").await;
        assert_eq!(session.heard().await, "sh/dx 25");
        (listener, session)
    }

    /// Połączenie, w którym węzeł jeszcze nic nie powiedział.
    async fn connect() -> (TcpListener, Self) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (event_tx, events) = std::sync::mpsc::channel();
        let (commands, command_rx) = unbounded_channel();
        let (spots, spot_rx) = unbounded_channel();
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let link = ClusterLink {
            events: ClusterEvents::new(event_tx, Arc::default()),
            commands: command_rx,
            spots: spot_rx,
        };
        let task = tokio::spawn(DxClusterClient::run_with_events_and_commands(
            "127.0.0.1".to_string(),
            port,
            "SP0TST".to_string(),
            link,
            stop_rx,
        ));
        let (stream, _) = listener.accept().await.unwrap();
        let session = Self {
            events,
            commands,
            spots,
            stop,
            task,
            node: BufReader::new(stream),
        };
        (listener, session)
    }

    /// Węzeł przez chwilę nic nie dostaje.
    async fn hears_nothing(&mut self, wait: Duration) {
        let mut line = String::new();
        let read = tokio::time::timeout(wait, self.node.read_line(&mut line)).await;
        assert!(read.is_err(), "sent too early: {line:?}");
    }

    async fn say(&mut self, text: &str) {
        self.node.write_all(text.as_bytes()).await.unwrap();
    }

    /// Następna linia, którą dostał węzeł.
    async fn heard(&mut self) -> String {
        let mut line = String::new();
        let read = tokio::time::timeout(WAIT, self.node.read_line(&mut line));
        read.await.unwrap().unwrap();
        line.trim_end().to_string()
    }

    async fn event(&mut self, wanted: impl Fn(&ClusterEvent) -> bool) -> ClusterEvent {
        tokio::time::timeout(WAIT, async {
            loop {
                match self.events.try_recv() {
                    Ok(event) if wanted(&event) => return event,
                    Ok(_) => {}
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            }
        })
        .await
        .unwrap()
    }

    async fn end(self) {
        self.stop.send(true).unwrap();
        tokio::time::timeout(WAIT, self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

fn own_spot() -> DxSpot {
    parse_dx_spot(LINE).unwrap()
}

/// `G-09-MED-01`: linia z „call:” w środku sesji to rozmowa, a nie prośba o znak.
#[tokio::test]
async fn v160_7b_the_callsign_goes_out_once() {
    let (_listener, mut session) = Session::start().await;
    session
        .say("To ALL de K9XYZ: please check call:\r\nlogin:\r\nenter your callsign:\r\n")
        .await;
    let last = |event: &ClusterEvent| matches!(event, ClusterEvent::RawLine(line) if line.starts_with("enter"));
    session.event(last).await;
    session.commands.send("SH/WWV".to_string()).unwrap();
    assert_eq!(
        session.heard().await,
        "SH/WWV",
        "nothing before the command"
    );
    session.end().await;
}

/// `G-09-MED-05`: polecenie w połowie linii nie kasuje jej początku.
#[tokio::test]
async fn v160_7b_a_command_in_the_middle_of_a_line_keeps_the_line() {
    let (_listener, mut session) = Session::start().await;
    let (first, rest) = LINE.split_at(20);
    session.say(first).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    session.commands.send("SET/SKIMMER".to_string()).unwrap();
    assert_eq!(session.heard().await, "SET/SKIMMER");
    session.say(&format!("{rest}\r\n")).await;
    let spot = session.event(|e| matches!(e, ClusterEvent::Spot(_))).await;
    assert!(matches!(spot, ClusterEvent::Spot(spot) if spot.dx_call == "K1ABC"));
    session.end().await;
}

/// `D-09-MED-05`: spot jest wysłany dopiero po zapisie do gniazda; bez połączenia przepada od
/// razu i nie idzie do węzła po ponownym połączeniu.
#[tokio::test]
async fn v160_7b_an_own_spot_is_sent_or_refused_at_once() {
    let (listener, mut session) = Session::start().await;
    let own = |event: &ClusterEvent| matches!(event, ClusterEvent::OwnSpot { .. });
    session.spots.send(own_spot()).unwrap();
    assert_eq!(session.heard().await, "DX 14025.0 K1ABC CW");
    let sent = session.event(own).await;
    assert!(matches!(sent, ClusterEvent::OwnSpot { sent: true, .. }));

    session.node.shutdown().await.unwrap();
    session
        .event(|event| matches!(event, ClusterEvent::Disconnected(_)))
        .await;
    session.spots.send(own_spot()).unwrap();
    session.commands.send("SET/SKIMMER".to_string()).unwrap();
    let (stream, _) = tokio::time::timeout(WAIT, listener.accept())
        .await
        .unwrap()
        .unwrap();
    session.node = BufReader::new(stream);
    session.say("login: ").await;
    let refused = session.event(own).await;
    assert!(matches!(refused, ClusterEvent::OwnSpot { sent: false, .. }));
    assert_eq!(session.heard().await, "SP0TST");
    assert_eq!(session.heard().await, "sh/dx 25");
    session.commands.send("SH/WWV".to_string()).unwrap();
    assert_eq!(session.heard().await, "SH/WWV", "old commands are gone");
    session.end().await;
}

/// `B21`: gdy okno nie odbiera, przepadają spoty (z licznikiem), a nie stan połączenia.
#[test]
fn v160_7b_the_waiting_queue_has_a_limit_and_keeps_the_state() {
    let (sender, receiver) = std::sync::mpsc::channel();
    let backlog = Arc::new(ClusterBacklog::default());
    let events = ClusterEvents::new(sender, backlog.clone());
    for _ in 0..MAX_WAITING_EVENTS + 30 {
        events.send(ClusterEvent::Spot(own_spot())).unwrap();
    }
    events.send(ClusterEvent::RawLine(String::new())).unwrap();
    events
        .send(ClusterEvent::Disconnected("lost".to_string()))
        .unwrap();
    let received: Vec<ClusterEvent> = receiver.try_iter().collect();
    assert_eq!(received.len(), MAX_WAITING_EVENTS + 1);
    assert!(matches!(
        received.last(),
        Some(ClusterEvent::Disconnected(_))
    ));
    assert_eq!(backlog.lost_spots(), 30);
    backlog.received(received.len());
    events.send(ClusterEvent::Spot(own_spot())).unwrap();
    assert_eq!(receiver.try_iter().count(), 1, "there is room again");
    drop(receiver);
    assert!(events.send(ClusterEvent::Spot(own_spot())).is_err());
}

/// `RG-3-MED-06`: znak idzie dopiero po zachęcie, także po poleceniach Telnet, wolnym banerze i
/// zachęcie podzielonej na pakiety; `call:` w zwykłej linii nią nie jest. `sh/dx` idzie po
/// odpowiedzi węzła.
#[tokio::test]
async fn v160_7c_the_callsign_waits_for_the_prompt() {
    let (_listener, mut session) = Session::connect().await;
    let telnet = [0xFF, 0xFD, 0x01, 0xFF, 0xFA, 0x18, 0x01, 0xFF, 0xF0];
    session.node.write_all(&telnet).await.unwrap();
    session.hears_nothing(Duration::from_millis(900)).await;
    session.say("Welcome to SP0XYZ\r\n").await;
    session.hears_nothing(Duration::from_millis(900)).await;
    session.say("Rules for every call: be kind\r\n").await;
    session.hears_nothing(Duration::from_millis(900)).await;
    session.say("Please enter ").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    session.say("your call: ").await;
    assert_eq!(session.heard().await, "SP0TST");
    session.hears_nothing(Duration::from_millis(900)).await;
    session.say("Hello SP0TST\r\n").await;
    assert_eq!(session.heard().await, "sh/dx 25");
    session.end().await;
}

/// `RG-3-MED-06`: węzeł bez zachęty dostaje znak po chwili ciszy, a pytanie o hasło nie dostaje
/// polecenia jako odpowiedzi.
#[tokio::test]
async fn v160_7c_a_node_without_a_prompt_gets_the_callsign_after_a_while() {
    let (_listener, mut session) = Session::connect().await;
    session.say("SP0XYZ cluster\r\n").await;
    session.hears_nothing(Duration::from_secs(3)).await;
    assert_eq!(session.heard().await, "SP0TST");
    session.say("Known station\r\npassword: ").await;
    session.hears_nothing(Duration::from_secs(2)).await;
    session.commands.send("secret".to_string()).unwrap();
    assert_eq!(session.heard().await, "secret");
    session.say("\r\nHello SP0TST\r\n").await;
    assert_eq!(session.heard().await, "sh/dx 25");
    session.end().await;
}
