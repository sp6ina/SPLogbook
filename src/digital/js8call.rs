// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Wozniak (SP6INA)

//! Integracja z JS8Call przez TCP API (domyślny port 2442)
//! JS8Call implementuje prosty protokół JSON przez TCP
//! API: https://github.com/jsherer/js8call/blob/master/TCPAPI.md

use crate::core::qso::QsoRecord;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Okres odczytu gniazda (sprawdzanie sygnału zatrzymania między odczytami).
const READ_POLL: Duration = Duration::from_millis(150);

/// Gniazdo aktywnego połączenia (kopia z `try_clone`): `stop()` zamyka je, przerywając
/// trwające `read_line` od razu.
type ActiveSocket = Arc<Mutex<Option<TcpStream>>>;

/// Wiadomość API JS8Call (JSON)
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Js8Message {
    #[serde(rename = "type")]
    pub msg_type: String,
    #[serde(default)]
    pub value: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

/// Stan połączenia z JS8Call
#[derive(Debug, Clone, Default)]
pub struct Js8CallState {
    pub connected: bool,
    pub dial_freq_hz: u64,
    pub offset_hz: i32,
    pub speed: i32,
    pub callsign: String,
    pub grid: String,
    pub last_heard: Vec<Js8HeardStation>,
}

/// Stacja ostatnio słyszana przez JS8Call
#[derive(Debug, Clone)]
pub struct Js8HeardStation {
    pub callsign: String,
    pub grid: String,
    pub snr: i32,
    pub freq_hz: i64,
    pub utc: String,
}

/// Klient TCP API JS8Call
pub struct Js8CallClient {
    host: String,
    port: u16,
}

/// Uchwyt do zarządzania cyklem życia workera nasłuchującego JS8Call
#[derive(Debug)]
pub struct Js8ListenerHandle {
    shutdown: Arc<AtomicBool>,
    socket: ActiveSocket,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Js8ListenerHandle {
    /// Zatrzymuje worker nasłuchujący w sposób deterministyczny i ograniczony czasowo:
    /// zamyka aktywne gniazdo (`shutdown(Both)` przerywa trwający odczyt), a rozwiązywanie
    /// nazwy hosta odbywa się poza wątkiem workera, więc `join` nie czeka na DNS (audyt
    /// HIGH-04).
    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(socket) = self
            .socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = socket.shutdown(Shutdown::Both);
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }

    /// Czy worker trzyma otwarte połączenie z JS8Call (do testów zatrzymania).
    #[cfg(test)]
    fn has_active_socket(&self) -> bool {
        self.socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Sprawdza czy wątek workera wciąż działa
    pub fn is_running(&self) -> bool {
        !self.shutdown.load(Ordering::SeqCst)
            && self.handle.as_ref().is_some_and(|h| !h.is_finished())
    }
}

impl Drop for Js8ListenerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Js8CallClient {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
        }
    }

    /// Łączy się z JS8Call i odbiera wiadomości w osobnym wątku: stan przez `state_sender`,
    /// zakończone QSO przez `qso_sender`. Zwracany uchwyt zatrzymuje i dołącza wątek
    /// ([`Js8ListenerHandle::stop`], także w `Drop`); wątku bez uchwytu nie da się zatrzymać,
    /// więc innej ścieżki uruchomienia nie ma (STAGE-V141 #6).
    pub fn start_managed_listener(
        &self,
        state_sender: std::sync::mpsc::Sender<Js8CallState>,
        qso_sender: std::sync::mpsc::Sender<QsoRecord>,
    ) -> Js8ListenerHandle {
        let shutdown = Arc::new(AtomicBool::new(false));
        let socket: ActiveSocket = Arc::new(Mutex::new(None));
        let handle = self.start_listener_internal(
            state_sender,
            qso_sender,
            shutdown.clone(),
            socket.clone(),
        );
        Js8ListenerHandle {
            shutdown,
            socket,
            handle: Some(handle),
        }
    }

    fn start_listener_internal(
        &self,
        state_sender: std::sync::mpsc::Sender<Js8CallState>,
        qso_sender: std::sync::mpsc::Sender<QsoRecord>,
        shutdown: Arc<AtomicBool>,
        active_socket: ActiveSocket,
    ) -> std::thread::JoinHandle<()> {
        let host = self.host.clone();
        let port = if self.port == 0 { 2442 } else { self.port };
        std::thread::spawn(move || {
            const MAX_LINE_LEN: usize = 64 * 1024;
            'listener: while !shutdown.load(Ordering::Relaxed) {
                // Próba nawiązania połączenia TCP z JS8Call
                let resolved = resolve_address(&host, port, &shutdown);
                if shutdown.load(Ordering::Relaxed) {
                    break 'listener;
                }
                let parsed_addr =
                    resolved.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], port)));

                if let Ok(stream) =
                    TcpStream::connect_timeout(&parsed_addr, Duration::from_millis(300))
                    // Bez limitu czasu odczytu worker nie reagowałby na zatrzymanie: taki błąd
                    // jest rozłączeniem (audyt MED-07), nie ignorowanym ostrzeżeniem.
                    && stream.set_read_timeout(Some(READ_POLL)).is_ok()
                {
                    // Sygnał zatrzymania sprawdzany pod blokadą gniazda: `stop()` ustawia go przed
                    // zabraniem gniazda, więc klon nigdy nie trafia do uchwytu po `stop()`
                    // (re-audyt LOW-R2-02).
                    {
                        let mut slot = active_socket.lock().unwrap_or_else(PoisonError::into_inner);
                        if shutdown.load(Ordering::SeqCst) {
                            break 'listener;
                        }
                        *slot = stream.try_clone().ok();
                    }
                    let mut reader = BufReader::new(stream);
                    let mut state = Js8CallState {
                        connected: true,
                        ..Default::default()
                    };
                    // Powiadom aplikację o podłączeniu
                    if state_sender.send(state.clone()).is_err() {
                        break 'listener;
                    }

                    // Przetwarzanie linii JSON ze strumienia TCP. Bufor jest czyszczony dopiero
                    // po pełnej linii: część ramki odebrana przed upływem limitu czasu odczytu
                    // zostaje i jest uzupełniana kolejnym odczytem (audyt MED-07).
                    let mut buf = String::new();
                    while !shutdown.load(Ordering::Relaxed) {
                        let limit = (MAX_LINE_LEN + 1).saturating_sub(buf.len()) as u64;
                        match (&mut reader).take(limit).read_line(&mut buf) {
                            Err(ref e)
                                if e.kind() == std::io::ErrorKind::TimedOut
                                    || e.kind() == std::io::ErrorKind::WouldBlock =>
                            {
                                if buf.len() > MAX_LINE_LEN {
                                    break; // zbyt długa linia
                                }
                            }
                            Ok(0) | Err(_) => break,
                            Ok(_) if buf.len() > MAX_LINE_LEN => break, // zbyt długa linia
                            Ok(_) => {
                                let text = buf.trim();
                                let keep_running = text.is_empty()
                                    || serde_json::from_str::<Js8Message>(text).map_or(
                                        true,
                                        |msg| {
                                            process_message(
                                                msg,
                                                &mut state,
                                                &state_sender,
                                                &qso_sender,
                                            )
                                        },
                                    );
                                buf.clear();
                                if !keep_running {
                                    break 'listener;
                                }
                            }
                        }
                    }
                    active_socket
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    // Utrata połączenia - powiadom aplikację
                    state.connected = false;
                    if state_sender.send(state).is_err() {
                        break 'listener;
                    }
                }

                // Sprawdzaj co 50ms czy nie nadszedł sygnał shutdown przed reconnect
                for _ in 0..10 {
                    if shutdown.load(Ordering::Relaxed) {
                        break 'listener;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            // Każde wyjście z pętli (także wczesne `break 'listener`) zamyka i zwalnia gniazdo —
            // nie czeka ono na `stop()` ani `Drop` uchwytu (re-audyt LOW-R2-02).
            if let Some(socket) = active_socket
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                let _ = socket.shutdown(Shutdown::Both);
            }
        })
    }
}

/// Adres JS8Call: literał IP bez DNS; nazwa hosta rozwiązywana w osobnym, krótkotrwałym
/// wątku, na który worker czeka w odcinkach po 50 ms ze sprawdzaniem sygnału zatrzymania —
/// `stop()` nigdy nie czeka na resolver systemu (5–30 s; audyt HIGH-04). `None` — nazwa nie
/// rozwiązała się albo nadszedł sygnał zatrzymania.
fn resolve_address(host: &str, port: u16, shutdown: &AtomicBool) -> Option<SocketAddr> {
    if let Ok(ip) = host.trim().parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, port));
    }
    if shutdown.load(Ordering::Relaxed) {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let name = host.trim().to_string();
    std::thread::Builder::new()
        .name("splog-js8-dns".to_string())
        .spawn(move || {
            let address = (name.as_str(), port)
                .to_socket_addrs()
                .ok()
                .and_then(|mut it| it.next());
            let _ = tx.send(address);
        })
        .ok()?;
    loop {
        if shutdown.load(Ordering::Relaxed) {
            return None;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(address) => return address,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

pub fn value_as_u64_hz(val: &serde_json::Value) -> Option<u64> {
    let hz = val
        .as_u64()
        .or_else(|| {
            val.as_f64().filter(|f| f.is_finite() && *f > 0.0).map(|f| {
                if f < 1000.0 {
                    (f * 1_000_000.0).round() as u64
                } else {
                    f.round() as u64
                }
            })
        })
        .or_else(|| {
            val.as_str()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(|f| {
                    if f < 1000.0 {
                        (f * 1_000_000.0).round() as u64
                    } else {
                        f.round() as u64
                    }
                })
        })?;
    (hz > 0).then_some(hz)
}

/// Przetwarza pojedyncza wiadomość JSON odebrana z API JS8Call.
/// Zwraca `false`, gdy odbiorca kanału został zamknięty.
fn process_message(
    msg: Js8Message,
    state: &mut Js8CallState,
    state_sender: &std::sync::mpsc::Sender<Js8CallState>,
    qso_sender: &std::sync::mpsc::Sender<QsoRecord>,
) -> bool {
    match msg.msg_type.as_str() {
        "STATION.CALLSIGN" => {
            // Odebrano znak wywoławczy naszej stacji z JS8Call
            if let Some(v) = msg.value.as_str() {
                state.callsign = v.to_string();
                if state_sender.send(state.clone()).is_err() {
                    return false;
                }
            }
        }
        "STATION.GRID" => {
            // Odebrano lokator naszej stacji z JS8Call
            if let Some(v) = msg.value.as_str() {
                state.grid = v.to_string();
                if state_sender.send(state.clone()).is_err() {
                    return false;
                }
            }
        }
        "DIAL.FREQ" | "RIG.FREQ" => {
            // Aktualizacja częstotliwości nośnej (dial frequency)
            let freq_opt = value_as_u64_hz(&msg.value).or_else(|| {
                msg.params.as_ref().and_then(|p| {
                    p.get("FREQ")
                        .or_else(|| p.get("DIAL"))
                        .and_then(value_as_u64_hz)
                })
            });
            if let Some(v) = freq_opt {
                state.dial_freq_hz = v;
                if state_sender.send(state.clone()).is_err() {
                    return false;
                }
            }
        }
        "LOG.QSO" => {
            // JS8Call zakończył QSO - auto-import do SPLogbook
            if let Some(params) = msg.params {
                let qso = build_qso_from_js8(&params, state);
                if qso_sender.send(qso).is_err() {
                    return false;
                }
            }
        }
        "RX.SPOT" => {
            // Aktualizacja listy słyszanych stacji
            if let Some(params) = &msg.params {
                let callsign = params
                    .get("CALL")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !callsign.is_empty() {
                    let heard = Js8HeardStation {
                        callsign,
                        grid: params
                            .get("GRID")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        snr: params
                            .get("SNR")
                            .and_then(|v| {
                                v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64))
                            })
                            .unwrap_or(0) as i32,
                        freq_hz: params.get("FREQ").and_then(value_as_u64_hz).unwrap_or(0) as i64,
                        utc: jiff::Timestamp::now().strftime("%H:%M:%S").to_string(),
                    };
                    // Limit listy do 50 ostatnio słyszanych stacji
                    state.last_heard.insert(0, heard);
                    state.last_heard.truncate(50);
                    if state_sender.send(state.clone()).is_err() {
                        return false;
                    }
                }
            }
        }
        // Wiadomości skierowane (RX.DIRECTED) i inne nieobsługiwane typy są ignorowane.
        _ => {}
    }
    true
}

/// Buduje rekord QSO z parametrów wiadomości LOG.QSO z JS8Call
pub fn build_qso_from_js8(params: &serde_json::Value, state: &Js8CallState) -> QsoRecord {
    let now = jiff::Timestamp::now();
    let freq_hz = params
        .get("FREQ")
        .or_else(|| params.get("DIAL"))
        .and_then(value_as_u64_hz)
        .filter(|&f| f > 0)
        .unwrap_or(state.dial_freq_hz);

    let band = params
        .get("BAND")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || freq_hz_to_band(freq_hz).to_string(),
            std::string::ToString::to_string,
        );

    let qso_date = params
        .get("QSO_DATE")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || now.strftime("%Y%m%d").to_string(),
            std::string::ToString::to_string,
        );

    let time_on = params
        .get("TIME_ON")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || now.strftime("%H%M").to_string(),
            std::string::ToString::to_string,
        );

    let rst_sent = params
        .get("RST_SENT")
        .and_then(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::string::ToString::to_string)
                .or_else(|| {
                    v.as_i64()
                        .or_else(|| v.as_f64().map(|f| f.round() as i64))
                        .map(|s| format!("{s:+}"))
                })
        })
        .unwrap_or_else(|| "+0".to_string());

    let rst_rcvd = params
        .get("RST_RCVD")
        .and_then(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(std::string::ToString::to_string)
                .or_else(|| {
                    v.as_i64()
                        .or_else(|| v.as_f64().map(|f| f.round() as i64))
                        .map(|s| format!("{s:+}"))
                })
        })
        .or_else(|| {
            params
                .get("SNR")
                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)))
                .map(|s| format!("{s:+}"))
        })
        .unwrap_or_else(|| "+0".to_string());

    let name = params
        .get("NAME")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::string::ToString::to_string);

    let comment = params
        .get("COMMENTS")
        .or_else(|| params.get("COMMENT"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::string::ToString::to_string);

    QsoRecord {
        callsign: params
            .get("CALL")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_uppercase(),
        band,
        mode: "JS8".to_string(),
        qso_date,
        time_on,
        freq: (freq_hz > 0).then(|| freq_hz as f64 / 1_000_000.0),
        gridsquare: params
            .get("GRID")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(std::string::ToString::to_string),
        rst_sent,
        rst_rcvd,
        name,
        comment,
        my_gridsquare: if state.grid.is_empty() {
            None
        } else {
            Some(state.grid.clone())
        },
        ..QsoRecord::default()
    }
}

/// Zamienia częstotliwość w Hz na nazwę pasma amatorskiego
fn freq_hz_to_band(hz: u64) -> &'static str {
    match hz {
        1_800_000..=2_000_000 => "160m",
        3_500_000..=4_000_000 => "80m",
        5_250_000..=5_450_000 => "60m",
        7_000_000..=7_300_000 => "40m",
        10_100_000..=10_150_000 => "30m",
        14_000_000..=14_350_000 => "20m",
        18_068_000..=18_168_000 => "17m",
        21_000_000..=21_450_000 => "15m",
        24_890_000..=24_990_000 => "12m",
        28_000_000..=29_700_000 => "10m",
        50_000_000..=54_000_000 => "6m",
        144_000_000..=148_000_000 => "2m",
        430_000_000..=440_000_000 => "70cm",
        _ => "Other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_freq_to_band() {
        assert_eq!(freq_hz_to_band(14_074_000), "20m");
        assert_eq!(freq_hz_to_band(7_074_000), "40m");
        assert_eq!(freq_hz_to_band(3_578_000), "80m");
        assert_eq!(freq_hz_to_band(144_174_000), "2m");
        assert_eq!(freq_hz_to_band(999_999), "Other");
    }

    #[test]
    fn test_js8_message_parse() {
        let json = r#"{"type":"STATION.CALLSIGN","value":"SP6INA"}"#;
        let msg: Js8Message = serde_json::from_str(json).unwrap();
        assert_eq!(msg.msg_type, "STATION.CALLSIGN");
        assert_eq!(msg.value.as_str(), Some("SP6INA"));
    }

    #[test]
    fn test_js8_message_parse_with_params() {
        let json =
            r#"{"type":"LOG.QSO","value":"","params":{"CALL":"K1ABC","GRID":"FN31","SNR":-10}}"#;
        let msg: Js8Message = serde_json::from_str(json).unwrap();
        assert_eq!(msg.msg_type, "LOG.QSO");
        let params = msg.params.unwrap();
        assert_eq!(params.get("CALL").and_then(|v| v.as_str()), Some("K1ABC"));
    }

    #[test]
    fn test_build_qso_from_js8() {
        let state = Js8CallState {
            connected: true,
            dial_freq_hz: 14_078_000,
            grid: "JO81WA".to_string(),
            callsign: "SP6INA".to_string(),
            ..Default::default()
        };
        let params = serde_json::json!({
            "CALL": "K1ABC",
            "GRID": "FN31pr",
            "SNR": -12
        });
        let qso = build_qso_from_js8(&params, &state);
        assert_eq!(qso.callsign, "K1ABC");
        assert_eq!(qso.band, "20m");
        assert_eq!(qso.mode, "JS8");
        assert_eq!(qso.rst_rcvd, "-12");
        assert_eq!(qso.gridsquare, Some("FN31pr".to_string()));
        assert_eq!(qso.my_gridsquare, Some("JO81WA".to_string()));
    }

    #[test]
    fn js8call_listener_start_is_idempotent() {
        let (state_tx1, _state_rx1) = std::sync::mpsc::channel();
        let (qso_tx1, _qso_rx1) = std::sync::mpsc::channel();
        let (state_tx2, _state_rx2) = std::sync::mpsc::channel();
        let (qso_tx2, _qso_rx2) = std::sync::mpsc::channel();

        let client = Js8CallClient::new("127.0.0.1", 1);
        let mut handle1 = client.start_managed_listener(state_tx1, qso_tx1);
        let mut handle2 = client.start_managed_listener(state_tx2, qso_tx2);

        assert!(handle1.is_running());
        assert!(handle2.is_running());

        handle1.stop();
        handle2.stop();
        assert!(!handle1.is_running());
        assert!(!handle2.is_running());
    }

    #[test]
    fn js8call_listener_receives_mock_json() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"{\"type\":\"STATION.CALLSIGN\",\"value\":\"SP6INA\"}\n");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(100));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);

        // 1. Initial connect event: connected = true
        let state1 = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(state1.connected);

        // 2. Parsed callsign update
        let state2 = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(state2.callsign, "SP6INA");

        handle.stop();
        let _ = server_thread.join();
    }

    #[test]
    fn js8call_listener_handles_partial_frame() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"{\"type\":\"STATION.GRID\",\"val");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(50));
                let _ = stream.write_all(b"ue\":\"JO81WA\"}\n");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(100));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);

        let _ = state_rx.recv_timeout(Duration::from_secs(1)).unwrap(); // connected
        let state = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(state.grid, "JO81WA");

        handle.stop();
        let _ = server_thread.join();
    }

    #[test]
    fn js8call_listener_handles_multiple_messages() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let batch = b"{\"type\":\"STATION.CALLSIGN\",\"value\":\"SP6INA\"}\n{\"type\":\"STATION.GRID\",\"value\":\"JO81WA\"}\n";
                let _ = stream.write_all(batch);
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(100));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);

        let _ = state_rx.recv_timeout(Duration::from_secs(1)).unwrap(); // connected
        let state1 = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(state1.callsign, "SP6INA");
        let state2 = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(state2.grid, "JO81WA");

        handle.stop();
        let _ = server_thread.join();
    }

    #[test]
    fn js8call_malformed_json_does_not_stop_listener() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(
                    b"GARBAGE_NOT_JSON\n{\"type\":\"STATION.CALLSIGN\",\"value\":\"SP6INA\"}\n",
                );
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(100));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);

        let _ = state_rx.recv_timeout(Duration::from_secs(1)).unwrap(); // connected
        let state = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(state.callsign, "SP6INA");

        handle.stop();
        let _ = server_thread.join();
    }

    #[test]
    fn js8call_disconnect_does_not_crash_worker() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                // Natychmiastowe rozłączenie zamykające gniazdo
                drop(stream);
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);

        let state1 = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(state1.connected);

        let state2 = state_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!state2.connected);

        // Worker nie powinien wyjść awaryjnie - nadal żyje w pętli ponawiania
        assert!(handle.is_running());

        handle.stop();
        let _ = server_thread.join();
    }

    #[test]
    fn js8call_listener_shutdown_is_bounded() {
        let (state_tx, _state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let client = Js8CallClient::new("127.0.0.1", 1);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);

        let start = std::time::Instant::now();
        handle.stop();
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "Shutdown took too long: {elapsed:?}"
        );
        assert!(!handle.is_running());
    }

    #[test]
    fn js8call_listener_does_not_block_gui_thread() {
        let (state_tx, _state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let start = std::time::Instant::now();
        let client = Js8CallClient::new("127.0.0.1", 1);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);
        let spawn_duration = start.elapsed();

        assert!(
            spawn_duration < Duration::from_millis(50),
            "Listener spawn blocked GUI thread for {spawn_duration:?}"
        );
        handle.stop();
    }

    /// Audyt MED-07: ramka JSON rozbita ponad limit czasu odczytu (150 ms) nie jest gubiona.
    #[test]
    fn v141_audit_js8call_keeps_a_partial_frame_across_the_read_timeout() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"{\"type\":\"STATION.GRID\",\"val");
                let _ = stream.flush();
                std::thread::sleep(READ_POLL * 3);
                let _ = stream.write_all(b"ue\":\"JO81WA\"}\n");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(200));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);
        assert!(
            state_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .connected
        );
        let state = state_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(state.grid, "JO81WA", "the frame survives the read timeout");
        handle.stop();
        let _ = server_thread.join();
    }

    /// Re-audyt LOW-R2-02: wczesne wyjście workera (aplikacja zamknęła kanał stanu tuż po
    /// połączeniu) zamyka gniazdo bez `stop()` — uchwyt nie trzyma otwartego połączenia, a serwer
    /// widzi jego zamknięcie.
    #[test]
    fn v141_reaudit_js8call_early_exit_releases_the_socket_without_stop() {
        use std::io::Read as _;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        drop(state_rx);
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut byte = [0u8; 1];
                let _ = closed_tx.send(stream.read(&mut byte).is_ok_and(|n| n == 0));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);
        assert_eq!(
            closed_rx.recv_timeout(Duration::from_secs(5)).ok(),
            Some(true),
            "the server sees the connection closed without stop()"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while handle.handle.as_ref().is_some_and(|h| !h.is_finished()) {
            assert!(std::time::Instant::now() < deadline, "the worker exits");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !handle.has_active_socket(),
            "the handle does not keep the socket after the worker exited"
        );
        handle.stop();
        let _ = server_thread.join();
    }

    /// Audyt HIGH-04: `stop()` przy otwartym, bezczynnym połączeniu zamyka gniazdo od razu
    /// (`shutdown(Both)`), a serwer widzi zamknięcie bez czekania na swój limit.
    #[test]
    fn v141_audit_js8call_stop_closes_an_open_idle_socket_promptly() {
        use std::io::Read as _;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let (qso_tx, _qso_rx) = std::sync::mpsc::channel();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut byte = [0u8; 1];
                let _ = closed_tx.send(stream.read(&mut byte).is_ok_and(|n| n == 0));
            }
        });

        let client = Js8CallClient::new("127.0.0.1", port);
        let mut handle = client.start_managed_listener(state_tx, qso_tx);
        assert!(
            state_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .connected
        );
        assert!(
            handle.has_active_socket(),
            "the open socket is reachable for stop()"
        );

        let started = std::time::Instant::now();
        handle.stop();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "stop took {:?}",
            started.elapsed()
        );
        assert!(!handle.has_active_socket());
        assert!(!handle.is_running());
        assert_eq!(
            closed_rx.recv_timeout(Duration::from_secs(2)).ok(),
            Some(true),
            "the server sees the connection closed"
        );
        let _ = server_thread.join();
    }

    /// Audyt HIGH-04: literał IP nie przechodzi przez DNS, a zatrzymanie przerywa czekanie
    /// na rozwiązanie nazwy hosta bez czekania na resolver.
    #[test]
    fn v141_audit_js8call_address_resolution_never_blocks_stop() {
        let running = AtomicBool::new(false);
        assert_eq!(
            resolve_address("127.0.0.1", 2442, &running),
            Some(SocketAddr::from(([127, 0, 0, 1], 2442)))
        );
        assert_eq!(
            resolve_address(" ::1 ", 2442, &running),
            Some(SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 2442)))
        );
        let stopped = AtomicBool::new(true);
        let started = std::time::Instant::now();
        assert_eq!(resolve_address("js8call.invalid", 2442, &stopped), None);
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn js8call_test_uses_loopback_only() {
        let client = Js8CallClient::new("127.0.0.1", 2442);
        assert_eq!(client.host, "127.0.0.1");
        assert_eq!(client.port, 2442);
    }
}
