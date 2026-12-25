// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zegar podaje test, a pakiety idą tylko na gniazda na `127.0.0.1`.

use super::super::ipfix::SenderRecord;
use super::super::report::reporting_station;
use super::*;
use crate::core::feed::testing::{ManualClock, SAMPLE_TIME};

struct Desk {
    worker: Worker,
    clock: Arc<ManualClock>,
    service: std::net::UdpSocket,
    test_port: std::net::UdpSocket,
}

fn local() -> (std::net::UdpSocket, String) {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.set_nonblocking(true).unwrap();
    let address = socket.local_addr().unwrap().to_string();
    (socket, address)
}

fn desk() -> Desk {
    let (service, report) = local();
    let (test_port, test) = local();
    let clock = ManualClock::at(SAMPLE_TIME);
    let targets = Targets { report, test };
    Desk {
        worker: Worker::new(FeedGate::in_memory(), clock.clone(), targets),
        clock,
        service,
        test_port,
    }
}

fn station(call: &str) -> Station {
    reporting_station(call, "JO81", false).unwrap()
}

fn on(call: &str) -> SendWanted {
    SendWanted {
        rules: PskSendSettings {
            enabled: true,
            ..PskSendSettings::default()
        },
        station: Some(station(call)),
    }
}

/// Ta sama stacja z wyłączonym wysyłaniem.
fn off(call: &str) -> SendWanted {
    SendWanted {
        rules: PskSendSettings::default(),
        ..on(call)
    }
}

impl Desk {
    fn report(&self, reporter: &str, call: &str) -> Report {
        Report {
            qso_id: None,
            station: station(reporter),
            band: "20m".to_string(),
            record: SenderRecord {
                callsign: call.to_string(),
                frequency_hz: 14_025_000,
                mode: "CW".to_string(),
                information_source: 2,
                locator: None,
                at: u32::try_from(self.clock.now().unix).unwrap(),
            },
        }
    }

    async fn add(&mut self, wanted: &SendWanted, call: &str) {
        let report = Box::new(self.report("SP6INA", call));
        self.worker.apply(Command::Report(report), wanted).await;
        self.worker.step(wanted).await;
    }

    /// Pakiety, które doszły, z portem nadawcy.
    fn received(&self) -> Vec<(u16, Vec<u8>)> {
        received(&self.service)
    }
}

/// Na `127.0.0.1` pakiet jest w buforze odbiorcy, zanim `send_to` wróci.
fn received(socket: &std::net::UdpSocket) -> Vec<(u16, Vec<u8>)> {
    let mut buffer = [0; 2048];
    let mut packets = Vec::new();
    while let Ok((length, from)) = socket.recv_from(&mut buffer) {
        packets.push((from.port(), buffer[..length].to_vec()));
    }
    packets
}

fn holds(packet: &[u8], text: &str) -> bool {
    packet
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

#[tokio::test]
async fn v160_3a_packets_leave_no_more_often_than_every_five_minutes() {
    let mut desk = desk();
    let wanted = on("SP6INA");
    desk.worker.step(&wanted).await;
    let mut packets = Vec::new();
    // Cztery godziny pracy: nowe QSO co minutę, kroki co 10 sekund.
    for tick in 0..4 * 360_u64 {
        if tick % 6 == 0 {
            desk.add(&wanted, &format!("DL{}TST", tick / 6)).await;
        }
        desk.worker.step(&wanted).await;
        for packet in desk.received() {
            packets.push((tick * 10, packet));
        }
        desk.clock.advance(10);
    }
    assert!((40..=48).contains(&packets.len()), "{}", packets.len());
    for pair in packets.windows(2) {
        assert!(pair[1].0 - pair[0].0 >= 300, "{} {}", pair[0].0, pair[1].0);
        assert_eq!(pair[1].1.0, pair[0].1.0, "one UDP port for the session");
        assert_eq!(pair[1].1.1[12..16], pair[0].1.1[12..16]);
    }
    let offsets: std::collections::HashSet<u64> = packets.iter().map(|p| p.0 % 60).collect();
    assert!(offsets.len() > 1, "not tied to a full minute");
}

#[tokio::test]
async fn v160_3a_switched_off_nothing_leaves_and_the_queue_is_dropped() {
    let mut desk = desk();
    let off = off("SP6INA");
    desk.add(&off, "DL8TST").await;
    assert_eq!(desk.worker.status.queue.len(), 0);

    let wanted = on("SP6INA");
    desk.worker.step(&wanted).await;
    desk.add(&wanted, "DL8TST").await;
    assert_eq!(desk.worker.status.queue.len(), 1);
    assert!(desk.worker.status.next_at.is_some());
    desk.worker.step(&off).await;
    assert_eq!(desk.worker.status, SendStatus::default());
    desk.worker.step(&wanted).await;
    desk.clock.advance(3600);
    desk.worker.step(&wanted).await;
    assert_eq!(desk.received().len(), 0);
}

#[tokio::test]
async fn v160_3a_a_new_station_call_does_not_inherit_reports() {
    let mut desk = desk();
    desk.worker.step(&on("SP6INA")).await;
    desk.add(&on("SP6INA"), "DL8TST").await;
    desk.worker.step(&on("SP9ZZZ")).await;
    assert_eq!(desk.worker.status.queue.len(), 0);
    // Spóźnione zgłoszenie poprzedniego znaku.
    desk.add(&on("SP9ZZZ"), "G4TST").await;
    assert_eq!(desk.worker.status.queue.len(), 0);
}

/// Ponowne uruchomienie i cofnięty zegar nie skracają odstępu.
#[tokio::test]
async fn v160_3a_a_restart_does_not_shorten_the_sending_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    let mut desk = desk();
    let wanted = on("SP6INA");
    desk.worker.gate = FeedGate::open(path.clone(), desk.clock.now());
    desk.worker.step(&wanted).await;
    desk.add(&wanted, "DL8TST").await;
    desk.clock.advance(120);
    desk.worker.step(&wanted).await;
    assert_eq!(desk.received().len(), 1);
    assert_eq!(desk.worker.status.last_sent, Some((SAMPLE_TIME + 120, 1)));

    desk.clock.restart();
    desk.clock.set_wall(SAMPLE_TIME - 86_400);
    let gate = FeedGate::open(path, desk.clock.now());
    desk.worker = Worker::new(gate, desk.clock.clone(), desk.worker.targets.clone());
    desk.worker.step(&wanted).await;
    desk.add(&wanted, "G4TST").await;
    desk.clock.advance(299);
    desk.worker.step(&wanted).await;
    assert_eq!(desk.received().len(), 0);
    desk.clock.advance(PSK_REPORT.jitter_secs + 1);
    desk.worker.step(&wanted).await;
    let packets = desk.received();
    assert_eq!(packets.len(), 1);
    assert!(holds(&packets[0].1, "G4TST") && holds(&packets[0].1, "SP6INA"));
}

/// Pakiet próbny idzie tylko na port testowy i tylko po kliknięciu.
#[tokio::test]
async fn v160_3a_a_test_packet_goes_only_to_the_test_port() {
    let mut desk = desk();
    let off = SendWanted::default();
    desk.worker.step(&off).await;
    assert_eq!(received(&desk.test_port).len(), 0);
    desk.worker
        .apply(Command::Test(station("SP6INA")), &off)
        .await;
    // Drugie kliknięcie od razu nie wysyła drugiego pakietu.
    desk.worker
        .apply(Command::Test(station("SP6INA")), &off)
        .await;
    assert_eq!(received(&desk.test_port).len(), 1);
    assert_eq!(desk.received().len(), 0);
    assert_eq!(desk.worker.status.test, Some(Ok(SAMPLE_TIME)));
}

/// Nieudane wysłanie zostawia zgłoszenia i nie twierdzi, że coś wyszło.
#[tokio::test]
async fn v160_3a_a_failed_packet_is_not_reported_as_sent() {
    let mut desk = desk();
    desk.worker.targets.report = "127.0.0.1:notaport".to_string();
    let wanted = on("SP6INA");
    desk.worker.step(&wanted).await;
    desk.add(&wanted, "DL8TST").await;
    desk.clock.advance(120);
    desk.worker.step(&wanted).await;
    let status = &desk.worker.status;
    assert_eq!((status.last_sent, status.queue.len()), (None, 1));
    assert_eq!(status.error, Some(FeedError::Network));
}

/// Wyłączenie zatrzymuje także pakiet, dla którego program dopiero ustala adres serwisu.
#[tokio::test]
async fn v160_3a_switching_off_stops_a_packet_in_preparation() {
    let desk = desk();
    let gate = FeedGate::in_memory();
    // Nazwa zamiast adresu: ustalanie adresu trwa, tak jak przy prawdziwym serwisie.
    let port = desk.service.local_addr().unwrap().port();
    let targets = Targets {
        report: format!("localhost:{port}"),
        ..desk.worker.targets.clone()
    };
    let (clock, wanted) = (desk.clock.clone(), on("SP6INA"));
    let sender = PskSender::spawn(
        Arc::clone(&gate),
        clock.clone(),
        targets,
        wanted.clone(),
        || {},
    );
    sender.report(desk.report("SP6INA", "DL8TST"));
    let work = async {
        while sender.status().queue.is_empty() {
            tokio::task::yield_now().await;
        }
        clock.advance(300);
        // Każde polecenie budzi zadanie.
        sender.withdraw(0);
        while !gate.status(&PSK_REPORT, 0, clock.now()).in_flight {
            tokio::task::yield_now().await;
        }
        sender.set(&off("SP6INA"));
        while !sender.status().queue.is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, work).await.unwrap();
    assert_eq!(desk.received().len(), 0);
}

/// Wycofana zgoda na jedną emisję usuwa z kolejki tylko tę emisję, także zgłoszenie, które
/// dopiero idzie do zadania.
#[tokio::test]
async fn v160_3b_a_withdrawn_mode_leaves_the_queue_and_the_rest_stays() {
    let modes = [("FM", 0), ("RTTY", 1), ("PSK", 2)];
    for (mode, switch) in modes {
        let mut desk = desk();
        let mut wanted = on("SP6INA");
        (wanted.rules.fm, wanted.rules.rtty, wanted.rules.psk) = (true, true, true);
        desk.worker.step(&wanted).await;
        for (n, name) in ["CW", "SSB", "FM", "RTTY", "PSK"].into_iter().enumerate() {
            let mut report = desk.report("SP6INA", &format!("DL{n}TST"));
            report.record.mode = name.to_string();
            let report = Command::Report(Box::new(report));
            desk.worker.apply(report, &wanted).await;
        }
        let rules = &mut wanted.rules;
        *[&mut rules.fm, &mut rules.rtty, &mut rules.psk][switch] = false;
        desk.worker.step(&wanted).await;
        let mut late = desk.report("SP6INA", "G4TST");
        late.record.mode = mode.to_string();
        let late = Command::Report(Box::new(late));
        desk.worker.apply(late, &wanted).await;
        desk.worker.step(&wanted).await;
        let left: Vec<&str> = (desk.worker.status.queue.iter())
            .map(|report| report.record.mode.as_str())
            .collect();
        let expected: Vec<&str> = (["CW", "SSB", "FM", "RTTY", "PSK"].into_iter())
            .filter(|name| *name != mode)
            .collect();
        assert_eq!(left, expected, "{mode} switched off");
        desk.clock.advance(300);
        desk.worker.step(&wanted).await;
        let packets = desk.received();
        assert_eq!(packets.len(), 1);
        assert!(!holds(&packets[0].1, mode), "{mode} left the station");
    }
}
