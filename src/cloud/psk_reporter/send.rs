// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wysyłanie zgłoszeń do PSK Reporter w tle (`v1.6.0` #3, `3A`).
//!
//! UDP nie ma potwierdzeń: udane wysłanie znaczy tylko, że pakiet opuścił komputer.

use super::ipfix::Station;
use super::report::{Report, Reporter};
use crate::core::feed::{FeedClock, FeedError, FeedGate, FeedSpec, Refusal};
use crate::core::station::PskSendSettings;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

pub const REPORT_TARGET: &str = "report.pskreporter.info:4739";
/// Port, na którym serwis tylko analizuje pakiety.
pub const TEST_TARGET: &str = "pskreporter.info:14739";
/// Strona serwisu z analizą ostatnich pakietów próbnych.
pub const TEST_RESULT_URL: &str = "https://pskreporter.info/cgi-bin/psk-analysis.pl";

pub const PSK_REPORT: FeedSpec = FeedSpec {
    id: "psk_reporter_report",
    service: "psk_reporter_report",
    min_interval_secs: 5 * 60,
    jitter_secs: 45,
    max_backoff_secs: 3600,
};

pub const PSK_TEST: FeedSpec = FeedSpec {
    id: "psk_reporter_test",
    service: "psk_reporter_test",
    ..PSK_REPORT
};

const MAX_COMMANDS: usize = 64;
const MAX_SLEEP_SECS: u64 = 60;
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(15);

/// Dokąd idą pakiety: `host:port`.
#[derive(Debug, Clone)]
pub struct Targets {
    pub report: String,
    pub test: String,
}

impl Default for Targets {
    fn default() -> Self {
        Self {
            report: REPORT_TARGET.to_string(),
            test: TEST_TARGET.to_string(),
        }
    }
}

/// Czego chce ekran. Wyłączenie i zmiana stacji czyszczą kolejkę, a wycofanie zgody na jedną
/// emisję usuwa z niej tylko tę emisję.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendWanted {
    pub rules: PskSendSettings,
    pub station: Option<Station>,
}

#[derive(Debug)]
enum Command {
    Report(Box<Report>),
    Withdraw(i64),
    Test(Station),
}

/// Stan pokazywany w oknie.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendStatus {
    pub queue: Vec<Report>,
    /// Najbliższa wysyłka według zegara, który się nie cofa.
    pub next_at: Option<Duration>,
    /// Czas i liczba zgłoszeń ostatniego wysłanego pakietu.
    pub last_sent: Option<(i64, usize)>,
    pub error: Option<FeedError>,
    /// Wynik ostatniego pakietu próbnego: czas wysłania albo błąd.
    pub test: Option<Result<i64, FeedError>>,
}

/// Zadanie w tle. Raz uruchomione zostaje do końca programu, żeby port, identyfikator
/// i numeracja były stałe; wyłączone nie wysyła zgłoszeń. Zamknięcie programu porzuca kolejkę.
#[derive(Debug)]
pub struct PskSender {
    wanted: watch::Sender<SendWanted>,
    commands: mpsc::Sender<Command>,
    status: watch::Receiver<SendStatus>,
    task: tokio::task::JoinHandle<()>,
}

impl PskSender {
    pub fn spawn(
        gate: Arc<FeedGate>,
        clock: Arc<dyn FeedClock>,
        targets: Targets,
        wanted: SendWanted,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (commands, mut inbox) = mpsc::channel(MAX_COMMANDS);
        let (publish, status) = watch::channel(SendStatus::default());
        let (wanted, mut changes) = watch::channel(wanted);
        let mut worker = Worker::new(gate, clock, targets);
        let task = tokio::spawn(async move {
            loop {
                let now_wanted = changes.borrow_and_update().clone();
                // Wyłączenie i zmiana stacji przerywają także pakiet w przygotowaniu.
                tokio::select! {
                    biased;
                    changed = changes.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        continue;
                    }
                    () = worker.step(&now_wanted) => {}
                }
                let changed = publish.send_if_modified(|status| {
                    let changed = *status != worker.status;
                    if changed {
                        status.clone_from(&worker.status);
                    }
                    changed
                });
                if changed {
                    wake();
                }
                let wait = worker.wait_secs().unwrap_or(MAX_SLEEP_SECS);
                let sleep = Duration::from_secs(wait.clamp(1, MAX_SLEEP_SECS));
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return },
                    command = inbox.recv() => match command {
                        Some(command) => {
                            let now_wanted = changes.borrow_and_update().clone();
                            worker.apply(command, &now_wanted).await;
                        }
                        None => return,
                    },
                    () = tokio::time::sleep(sleep) => {}
                }
            }
        });
        Self {
            wanted,
            commands,
            status,
            task,
        }
    }

    pub fn set(&self, wanted: &SendWanted) {
        self.wanted.send_if_modified(|current| {
            let changed = current != wanted;
            if changed {
                current.clone_from(wanted);
            }
            changed
        });
    }

    /// Dopisuje zgłoszenie do kolejki; przy pełnej kolejce zgłoszenie przepada.
    pub fn report(&self, report: Report) {
        self.command(Command::Report(Box::new(report)));
    }

    pub fn withdraw(&self, qso_id: i64) {
        self.command(Command::Withdraw(qso_id));
    }

    /// Jeden pakiet na port testowy, tylko po kliknięciu.
    pub fn send_test(&self, station: Station) {
        self.command(Command::Test(station));
    }

    fn command(&self, command: Command) {
        if self.commands.try_send(command).is_err() {
            log::warn!("PSK Reporter queue is full, a request was dropped");
        }
    }

    pub fn status(&self) -> watch::Ref<'_, SendStatus> {
        self.status.borrow()
    }
}

impl Drop for PskSender {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Worker {
    gate: Arc<FeedGate>,
    clock: Arc<dyn FeedClock>,
    targets: Targets,
    /// Jedno gniazdo na całą sesję: serwis rozpoznaje nadawcę także po porcie.
    socket: Option<UdpSocket>,
    reporter: Reporter,
    station: Option<Station>,
    status: SendStatus,
}

impl Worker {
    fn new(gate: Arc<FeedGate>, clock: Arc<dyn FeedClock>, targets: Targets) -> Self {
        Self {
            gate,
            clock,
            targets,
            socket: None,
            reporter: Reporter::new(rand::random()),
            station: None,
            status: SendStatus::default(),
        }
    }

    fn wait_secs(&self) -> Option<u64> {
        let now = self.clock.now();
        let gate = self.gate.status(&PSK_REPORT, 0, now).wait_secs;
        Some(self.reporter.wait_secs(now.mono)?.max(gate))
    }

    async fn apply(&mut self, command: Command, wanted: &SendWanted) {
        match command {
            // Zgłoszenie z chwili sprzed wycofania zgody albo zmiany stacji przepada.
            Command::Report(report) => {
                if report.is_allowed(&wanted.rules)
                    && wanted.station.as_ref() == Some(&report.station)
                {
                    let offset = rand::random_range(0..=PSK_REPORT.jitter_secs);
                    self.reporter.add(*report, self.clock.now().mono, offset);
                }
            }
            Command::Withdraw(id) => self.reporter.withdraw(id),
            Command::Test(station) => self.send_test(&station).await,
        }
    }

    async fn step(&mut self, wanted: &SendWanted) {
        if self.station != wanted.station {
            self.reporter.clear();
            self.station.clone_from(&wanted.station);
        }
        self.reporter.keep_allowed(&wanted.rules);
        if self.wait_secs() == Some(0) {
            self.send_reports().await;
        }
        let now = self.clock.now().mono;
        self.status.next_at = self.wait_secs().map(|wait| now + Duration::from_secs(wait));
        self.status.queue = self.reporter.queue().to_vec();
    }

    async fn send_reports(&mut self) {
        let now = self.clock.now();
        let Some(packet) = self.reporter.packet(now) else {
            return;
        };
        let target = self.targets.report.clone();
        match self.send(&PSK_REPORT, &target, &packet.bytes).await {
            Ok(true) => {
                self.reporter.sent(&packet, self.clock.now().mono);
                self.status.last_sent = Some((now.unix, packet.reports));
                self.status.error = None;
            }
            Ok(false) => {}
            Err(error) => {
                log::warn!("PSK Reporter reports not sent: {error}");
                self.status.error = Some(error);
            }
        }
    }

    async fn send_test(&mut self, station: &Station) {
        let now = self.clock.now();
        let Some(bytes) = self.reporter.test_packet(station, now) else {
            return;
        };
        let target = self.targets.test.clone();
        match self.send(&PSK_TEST, &target, &bytes).await {
            Ok(true) => self.status.test = Some(Ok(now.unix)),
            Ok(false) => {}
            Err(error) => self.status.test = Some(Err(error)),
        }
    }

    /// Wysyła pakiet, jeżeli ogranicznik pozwala (`false` = jeszcze nie).
    async fn send(&mut self, spec: &FeedSpec, to: &str, bytes: &[u8]) -> Result<bool, FeedError> {
        let jitter = |max| rand::random_range(0..=max);
        let permit = match self.gate.begin(spec, 0, self.clock.now(), jitter) {
            Ok(permit) => permit,
            Err(Refusal::Wait(_) | Refusal::Busy) => return Ok(false),
            Err(Refusal::State) => return Err(FeedError::State),
        };
        let sent = self.transmit(to, bytes).await;
        let result = sent.clone().map_err(Into::into);
        permit.finish(result, self.clock.now());
        sent.map(|()| true)
    }

    async fn transmit(&mut self, to: &str, bytes: &[u8]) -> Result<(), FeedError> {
        let found = tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host(to)).await;
        let found: Vec<SocketAddr> = found
            .map_err(|_| FeedError::Timeout)?
            .map_err(|_| FeedError::Network)?
            .collect();
        let v4 = found.iter().find(|address| address.is_ipv4());
        let address = *v4.or(found.first()).ok_or(FeedError::Network)?;
        let kept = self.socket.take().filter(|socket| {
            (socket.local_addr()).is_ok_and(|local| local.is_ipv4() == address.is_ipv4())
        });
        let socket = match kept {
            Some(socket) => socket,
            None if address.is_ipv4() => bind((Ipv4Addr::UNSPECIFIED, 0).into()).await?,
            None => bind((Ipv6Addr::UNSPECIFIED, 0).into()).await?,
        };
        let sent = socket.send_to(bytes, address).await;
        self.socket = Some(socket);
        match sent {
            Ok(length) if length == bytes.len() => Ok(()),
            _ => Err(FeedError::Network),
        }
    }
}

async fn bind(address: SocketAddr) -> Result<UdpSocket, FeedError> {
    UdpSocket::bind(address)
        .await
        .map_err(|_| FeedError::Network)
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
