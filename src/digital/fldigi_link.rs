// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Praca w tle z FLDigi (`v1.6.0` #4, `4A`): odczyt stanu przez XML-RPC najwyżej raz na sekundę
//! i odbiór QSO zapisanych w FLDigi (UDP z rekordem ADIF). Nic tu nie nadaje.

use crate::core::qso::QsoRecord;
use crate::digital::fldigi::{FldigiClient, FldigiError, FldigiMethod};
use crate::digital::fldigi_modes;
use crate::digital::program_adif::{MAX_RECORD_LEN, qso_from_record};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// Odstęp między odczytami stanu.
pub const READ_EVERY: Duration = Duration::from_secs(1);
/// Najwięcej QSO czekających na zapis; gdy jest ich więcej, następne czekają w gnieździe.
const MAX_WAITING: usize = 256;

/// Czy FLDigi nadaje.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FldigiTrx {
    Receiving,
    Transmitting,
    Tuning,
}

/// Pola okna wpisu FLDigi. `None`: FLDigi nie podał pola albo jest puste.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FldigiLog {
    pub call: Option<String>,
    pub name: Option<String>,
    pub qth: Option<String>,
    pub locator: Option<String>,
    pub rst_sent: Option<String>,
    pub rst_rcvd: Option<String>,
}

/// Ostatni odczyt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FldigiReading {
    pub connected: bool,
    pub problem: Option<FldigiError>,
    pub version: Option<String>,
    /// Częstotliwość radia według FLDigi.
    pub frequency_hz: Option<u64>,
    /// Nazwa emisji w FLDigi, np. `BPSK31`.
    pub mode: Option<String>,
    pub trx: Option<FldigiTrx>,
    pub log: FldigiLog,
}

/// Przerwa przed następnym odczytem po `failures` nieudanych pod rząd.
#[must_use]
pub fn retry_after(failures: u32) -> Duration {
    match failures {
        0 => READ_EVERY,
        1 => Duration::from_secs(2),
        2 => Duration::from_secs(5),
        3 => Duration::from_secs(10),
        _ => Duration::from_secs(30),
    }
}

/// Jeden odczyt. Pole, którego nie udało się odczytać, zostaje `None`; brak połączenia przerywa
/// odczyt, żeby nie czekać na każde pole osobno.
pub async fn read(client: &FldigiClient, version: Option<String>) -> FldigiReading {
    let failed = |problem| FldigiReading {
        problem: Some(problem),
        ..FldigiReading::default()
    };
    let version = match version {
        Some(version) => version,
        None => match client.get_version().await {
            Ok(version) => version,
            Err(problem) => return failed(problem),
        },
    };
    let mut reading = FldigiReading {
        connected: true,
        version: Some(version),
        ..FldigiReading::default()
    };
    let mut fields = [
        (FldigiMethod::Frequency, None),
        (FldigiMethod::Modem, None),
        (FldigiMethod::TrxStatus, None),
        (FldigiMethod::Call, None),
        (FldigiMethod::Name, None),
        (FldigiMethod::Qth, None),
        (FldigiMethod::Locator, None),
        (FldigiMethod::RstSent, None),
        (FldigiMethod::RstRcvd, None),
    ];
    let (mut answered, mut unreadable) = (false, None);
    for (method, value) in &mut fields {
        match client.ask(*method).await {
            Ok(text) => {
                answered = true;
                *value = Some(text.trim().to_string()).filter(|text| !text.is_empty());
            }
            Err(
                problem @ (FldigiError::Timeout
                | FldigiError::ConnectionRefused
                | FldigiError::Http(_)),
            ) => {
                return failed(problem);
            }
            Err(problem) => {
                log::debug!("FLDigi {}: {problem}", method.name());
                // Odmowa jednej metody to też odpowiedź FLDigi.
                answered |= matches!(problem, FldigiError::RpcFault);
                unreadable = Some(problem);
            }
        }
    }
    // Na tym porcie odpowiada coś innego niż FLDigi.
    if let Some(problem) = unreadable.filter(|_| !answered) {
        return failed(problem);
    }
    let [frequency, modem, trx, call, name, qth, locator, sent, rcvd] =
        fields.map(|(_, value)| value);
    reading.frequency_hz = frequency
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|hz| hz.is_finite() && (1.0..1e12).contains(hz))
        .map(|hz| hz.round() as u64);
    reading.mode = modem;
    reading.trx = trx.and_then(|text| match text.to_ascii_lowercase().as_str() {
        "rx" => Some(FldigiTrx::Receiving),
        "tx" => Some(FldigiTrx::Transmitting),
        "tune" => Some(FldigiTrx::Tuning),
        _ => None,
    });
    reading.log = FldigiLog {
        call,
        name,
        qth,
        locator,
        rst_sent: sent,
        rst_rcvd: rcvd,
    };
    reading
}

/// Zadanie odczytu; kończy się z upuszczeniem uchwytu.
#[derive(Debug)]
pub struct FldigiReader {
    pub readings: watch::Receiver<FldigiReading>,
    task: JoinHandle<()>,
}

impl FldigiReader {
    /// Startuje odczyt; wymaga działającego środowiska `tokio`.
    #[must_use]
    pub fn start(client: FldigiClient) -> Self {
        let (sender, readings) = watch::channel(FldigiReading::default());
        let task = tokio::spawn(async move {
            let (mut failures, mut version) = (0_u32, None);
            loop {
                let reading = read(&client, version.take()).await;
                version.clone_from(&reading.version);
                failures = if reading.connected {
                    0
                } else {
                    failures.saturating_add(1)
                };
                sender.send_if_modified(|last| {
                    let changed = *last != reading;
                    *last = reading;
                    changed
                });
                tokio::time::sleep(retry_after(failures)).await;
            }
        });
        Self { readings, task }
    }
}

impl Drop for FldigiReader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Odbiór QSO zapisanych w FLDigi.
#[derive(Debug)]
pub struct FldigiLogListener {
    /// `None`: rekord ze znakiem, ale bez danych, z których da się zapisać QSO.
    pub qsos: mpsc::Receiver<Option<QsoRecord>>,
    pub address: SocketAddr,
    task: JoinHandle<()>,
}

impl FldigiLogListener {
    /// Zajmuje port na pętli zwrotnej (`0`: dowolny wolny).
    ///
    /// # Errors
    /// Port jest zajęty albo zabroniony.
    pub fn start(port: u16) -> std::io::Result<Self> {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port))?;
        socket.set_nonblocking(true)?;
        let address = socket.local_addr()?;
        let socket = UdpSocket::from_std(socket)?;
        let (sender, qsos) = mpsc::channel(MAX_WAITING);
        let task = tokio::spawn(async move {
            let mut buffer = vec![0_u8; MAX_RECORD_LEN];
            loop {
                let Ok((length, _)) = socket.recv_from(&mut buffer).await else {
                    // Windows zgłasza tu odrzucony pakiet wysłany wcześniej; gniazdo działa dalej.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let text = String::from_utf8_lossy(&buffer[..length]);
                let qso = qso_from_datagram(&text);
                let refused = qso.is_none() && text.to_ascii_lowercase().contains("<call:");
                if (qso.is_some() || refused) && sender.send(qso).await.is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            qsos,
            address,
            task,
        })
    }
}

impl Drop for FldigiLogListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// QSO z datagramu FLDigi; próba z ustawień FLDigi (`FLDIGI_TEST`) nie ma znaku i nim nie jest.
#[must_use]
pub fn qso_from_datagram(text: &str) -> Option<QsoRecord> {
    let mut qso = qso_from_record(text)?;
    fldigi_modes::fix_mode(&mut qso);
    // FLDigi 4.2.13 wpisuje w `TIME_OFF` czas początku, więc to nie jest czas końca.
    if qso.time_off.as_deref().is_some_and(|off| {
        let digits = |time: &str| time.replace(':', "").chars().take(4).collect::<String>();
        digits(off) == digits(&qso.time_on)
    }) {
        qso.time_off = None;
    }
    Some(qso)
}

#[cfg(test)]
#[path = "fldigi_link_tests.rs"]
mod tests;
