// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Wozniak (SP6INA)

//! Integracja z JS8Call przez TCP API (domyślny port 2442)
//!
//! Wiadomości opisuje [`crate::digital::js8_protocol`], a źródła
//! `docs/DIGITAL_MODES_CONTRACT.md`.

use crate::core::qso::QsoRecord;
use crate::digital::js8_link::{Js8Event, Js8Link};
pub use crate::digital::js8_protocol::{Js8Message, build_qso_from_js8, value_as_u64_hz};
use crate::digital::js8_protocol::{Js8Query, dial_of, encode_query, int_of};
pub use crate::digital::qso_source::is_this_computer;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Okres odczytu gniazda (sprawdzanie sygnału zatrzymania między odczytami).
const READ_POLL: Duration = Duration::from_millis(150);

/// Gniazdo aktywnego połączenia (kopia z `try_clone`): `stop()` zamyka je, przerywając
/// trwające `read_line` od razu.
type ActiveSocket = Arc<Mutex<Option<TcpStream>>>;

/// Ile czasu JS8Call ma na odpowiedź na zapytania po połączeniu; potem dane są nieznane.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Co ile pytać o częstotliwość: JS8Call nie wysyła klientom TCP wiadomości o jej zmianie.
const FREQUENCY_POLL: Duration = Duration::from_secs(10);

/// Co ile nowsza wersja jest pytana, czy nadaje.
const PTT_POLL: Duration = Duration::from_secs(2);

/// Przerwa po „Connections Full”: miejsce zwalnia dopiero inny program albo ustawienie.
const FULL_RETRY: Duration = Duration::from_secs(30);

/// Najwięcej ostatnio słyszanych stacji w stanie.
const MAX_HEARD: usize = 50;

/// Dlaczego nie ma połączenia z JS8Call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Js8Problem {
    /// Nazwa komputera nie ma adresu; program nie łączy się wtedy nigdzie.
    UnknownHost,
    /// Pod adresem nikt nie przyjmuje połączeń.
    Refused,
    /// JS8Call obsługuje już tyle połączeń, na ile pozwalają jego ustawienia.
    ConnectionsFull,
    /// JS8Call zakończył pracę.
    Closing,
}

/// Stan połączenia z JS8Call
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Js8CallState {
    pub connected: bool,
    /// Czekamy na odpowiedzi po połączeniu; później puste pole znaczy „nieznane”.
    pub asking: bool,
    pub problem: Option<Js8Problem>,
    /// Wersja z `STATION.VERSION`; starsze JS8Call nie odpowiada na to zapytanie.
    pub version: Option<String>,
    pub dial_freq_hz: u64,
    pub offset_hz: i32,
    pub speed: i32,
    pub callsign: String,
    pub grid: String,
    pub last_heard: Vec<Js8HeardStation>,
    /// JS8Call działa na innym komputerze: jego QSO wymagają zgody operatora.
    pub remote: Option<IpAddr>,
}

/// Zakończone QSO z JS8Call.
#[derive(Debug, Clone)]
pub struct Js8Qso {
    /// Adres innego komputera, na którym działa JS8Call. Jedzie z QSO, bo połączenie mogło się
    /// skończyć, zanim program je odbierze.
    pub from: Option<IpAddr>,
    pub qso: QsoRecord,
}

/// Najwięcej stanów czekających na okno programu.
pub const MAX_WAITING_STATES: usize = 256;
/// Najwięcej QSO czekających na zapis.
pub const MAX_WAITING_QSOS: usize = 1_000;
/// Najdłuższy znak i najdłuższy lokator z serwera (bajty).
const MAX_CALL_LEN: usize = 32;
const MAX_GRID_LEN: usize = 16;

/// Stacja ostatnio słyszana przez JS8Call
#[derive(Debug, Clone, PartialEq)]
pub struct Js8HeardStation {
    pub callsign: String,
    pub grid: String,
    /// `None`, gdy JS8Call nie podał siły sygnału.
    pub snr: Option<i32>,
    pub freq_hz: i64,
    pub utc: String,
}

/// Przerwa przed kolejną próbą: rośnie do 10 s, a odebrane dane ją zerują.
fn retry_after(failures: u32, problem: Option<Js8Problem>) -> Duration {
    if problem == Some(Js8Problem::ConnectionsFull) {
        return FULL_RETRY;
    }
    Duration::from_millis(match failures {
        0 | 1 => 500,
        2 => 1_000,
        3 => 2_000,
        4 => 5_000,
        _ => 10_000,
    })
}

/// Klient TCP API JS8Call
pub struct Js8CallClient {
    host: String,
    port: u16,
    /// Droga poleceń i zdarzeń; zabiera ją pierwszy uruchomiony nasłuch.
    link: std::cell::Cell<Option<Js8Link>>,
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
            link: std::cell::Cell::new(None),
        }
    }

    /// Dodaje polecenia operatora i zdarzenia do okna JS8Call.
    #[must_use]
    pub fn with_link(self, link: Js8Link) -> Self {
        self.link.set(Some(link));
        self
    }

    /// Łączy się z JS8Call i odbiera wiadomości w osobnym wątku: stan przez `state_sender`,
    /// zakończone QSO przez `qso_sender`. Zwracany uchwyt zatrzymuje i dołącza wątek
    /// ([`Js8ListenerHandle::stop`], także w `Drop`); wątku bez uchwytu nie da się zatrzymać,
    /// więc innej ścieżki uruchomienia nie ma (STAGE-V141 #6).
    pub fn start_managed_listener(
        &self,
        state_sender: SyncSender<Js8CallState>,
        qso_sender: SyncSender<Js8Qso>,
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
        state_sender: SyncSender<Js8CallState>,
        qso_sender: SyncSender<Js8Qso>,
        shutdown: Arc<AtomicBool>,
        active_socket: ActiveSocket,
    ) -> std::thread::JoinHandle<()> {
        let worker = Js8Worker {
            host: self.host.clone(),
            port: if self.port == 0 { 2442 } else { self.port },
            state_sender,
            qso_sender,
            shutdown,
            active_socket,
            link: self.link.take(),
            behind: std::cell::Cell::new(false),
        };
        std::thread::spawn(move || {
            worker.run();
            // Każde wyjście z pętli zamyka i zwalnia gniazdo — nie czeka ono na `stop()` ani
            // `Drop` uchwytu (re-audyt LOW-R2-02).
            if let Some(socket) = worker
                .active_socket
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                let _ = socket.shutdown(Shutdown::Both);
            }
        })
    }
}

/// Praca wątku JS8Call.
struct Js8Worker {
    host: String,
    port: u16,
    state_sender: SyncSender<Js8CallState>,
    qso_sender: SyncSender<Js8Qso>,
    shutdown: Arc<AtomicBool>,
    active_socket: ActiveSocket,
    link: Option<Js8Link>,
    /// Aplikacja nie dostała najnowszego stanu, bo kanał był pełny.
    behind: std::cell::Cell<bool>,
}

/// Aplikacja zamknęła kanał albo zatrzymuje wątek: koniec pracy.
struct Stopped;

impl Js8Worker {
    fn stopping(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    /// Bez połączenia polecenia operatora nie czekają na lepszą chwilę.
    fn drop_orders(&self) {
        if let Some(link) = &self.link {
            link.drop_orders();
        }
    }

    fn tell(&self, event: Js8Event) {
        if let Some(link) = &self.link {
            link.tell(event);
        }
    }

    /// Podaje aplikacji stan. Gdy nie nadąża ona czytać, starsze stany przepadają, a najnowszy
    /// idzie, gdy zwolni się miejsce ([`Self::catch_up`]).
    fn send(&self, state: &Js8CallState) -> Result<(), Stopped> {
        match self.state_sender.try_send(state.clone()) {
            Ok(()) => self.behind.set(false),
            Err(TrySendError::Full(_)) => self.behind.set(true),
            Err(TrySendError::Disconnected(_)) => return Err(Stopped),
        }
        Ok(())
    }

    fn catch_up(&self, state: &Js8CallState) -> Result<(), Stopped> {
        if self.behind.get() {
            self.send(state)?;
        }
        Ok(())
    }

    /// QSO nie przepada: gdy nie ma miejsca, odbiór z gniazda czeka.
    fn hand_over(&self, mut qso: Js8Qso) -> Result<(), Stopped> {
        loop {
            qso = match self.qso_sender.try_send(qso) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Full(qso)) => qso,
                Err(TrySendError::Disconnected(_)) => return Err(Stopped),
            };
            if self.stopping() {
                return Err(Stopped);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn run(&self) {
        let mut state = Js8CallState::default();
        let mut failures = 0_u32;
        while !self.stopping() {
            let Ok(got_data) = self.session(&mut state) else {
                return;
            };
            failures = if got_data {
                1
            } else {
                failures.saturating_add(1)
            };
            // Odcinki po 50 ms, żeby zatrzymanie nie czekało na koniec przerwy.
            let until = Instant::now() + retry_after(failures, state.problem);
            while Instant::now() < until {
                if self.stopping() {
                    return;
                }
                self.drop_orders();
                if self.catch_up(&state).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Brak połączenia z podanego powodu; aplikacja dostaje go tylko przy zmianie.
    fn report(&self, state: &mut Js8CallState, problem: Js8Problem) -> Result<bool, Stopped> {
        if state.problem != Some(problem) || state.connected {
            *state = Js8CallState {
                problem: Some(problem),
                ..Js8CallState::default()
            };
            self.send(state)?;
        }
        Ok(false)
    }

    /// Jedno połączenie, od rozwiązania nazwy do rozłączenia. `true`, gdy przyszły dane.
    fn session(&self, state: &mut Js8CallState) -> Result<bool, Stopped> {
        let resolved = resolve_address(&self.host, self.port, &self.shutdown);
        if self.stopping() {
            return Err(Stopped);
        }
        let Some(address) = resolved else {
            return self.report(state, Js8Problem::UnknownHost);
        };
        let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(300)) else {
            return self.report(state, Js8Problem::Refused);
        };
        // Bez limitu czasu odczytu worker nie reagowałby na zatrzymanie: taki błąd jest
        // rozłączeniem (audyt MED-07), nie ignorowanym ostrzeżeniem.
        if stream.set_read_timeout(Some(READ_POLL)).is_err()
            || stream
                .set_write_timeout(Some(Duration::from_millis(300)))
                .is_err()
        {
            return self.report(state, Js8Problem::Refused);
        }
        let Ok(writer) = stream.try_clone() else {
            return self.report(state, Js8Problem::Refused);
        };
        // Sygnał zatrzymania sprawdzany pod blokadą gniazda: `stop()` ustawia go przed zabraniem
        // gniazda, więc klon nigdy nie trafia do uchwytu po `stop()` (re-audyt LOW-R2-02).
        {
            let mut slot = self
                .active_socket
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.shutdown.load(Ordering::SeqCst) {
                return Err(Stopped);
            }
            *slot = stream.try_clone().ok();
        }
        *state = Js8CallState {
            connected: true,
            asking: true,
            remote: (!is_this_computer(address.ip())).then(|| address.ip().to_canonical()),
            ..Js8CallState::default()
        };
        self.send(state)?;
        self.drop_orders();
        self.tell(Js8Event::Connected);
        let result = self.exchange(stream, writer, state, address.ip().is_loopback());
        self.tell(Js8Event::Disconnected);
        self.active_socket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let got_data = result?;
        state.connected = false;
        state.asking = false;
        self.send(state)?;
        Ok(got_data)
    }

    /// Zapytania i odbiór linii JSON do rozłączenia.
    fn exchange(
        &self,
        stream: TcpStream,
        mut writer: TcpStream,
        state: &mut Js8CallState,
        local: bool,
    ) -> Result<bool, Stopped> {
        const MAX_LINE_LEN: usize = 64 * 1024;
        let mut reader = BufReader::new(stream);
        let mut queries = Js8Queries::new(jiff::Timestamp::now().as_millisecond());
        queries.linked = self.link.is_some();
        let mut got_data = false;
        // Bufor jest czyszczony dopiero po pełnej linii: część ramki odebrana przed upływem
        // limitu czasu odczytu zostaje i jest uzupełniana kolejnym odczytem (audyt MED-07).
        let mut buf = Vec::new();
        // Najpierw chwila słuchania: pełny JS8Call mówi „Connections Full” i zamyka połączenie,
        // a zapytanie wysłane do zamkniętego gniazda skasowałoby ten nieodebrany jeszcze tekst.
        let mut listened = false;
        while !self.stopping() {
            self.catch_up(state)?;
            if std::mem::replace(&mut listened, true) {
                let link = self.link.as_ref();
                let alive = link
                    .is_none_or(|link| link.write_orders(&mut writer, local, || queries.take_id()));
                if !alive {
                    return Ok(got_data);
                }
                for line in queries.due(Instant::now(), state.version.is_some()) {
                    if writer.write_all(line.as_bytes()).is_err() {
                        return Ok(got_data);
                    }
                }
            }
            if state.asking && !queries.waiting(Instant::now()) {
                state.asking = false;
                self.send(state)?;
            }
            let limit = (MAX_LINE_LEN + 1).saturating_sub(buf.len()) as u64;
            match (&mut reader).take(limit).read_until(b'\n', &mut buf) {
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    if buf.len() > MAX_LINE_LEN {
                        break;
                    }
                    continue;
                }
                Ok(0) | Err(_) => break,
                Ok(_) if buf.len() > MAX_LINE_LEN => break,
                Ok(_) => {}
            }
            // Zły UTF-8 psuje jedną linię, nie połączenie.
            let message = serde_json::from_slice::<Js8Message>(&buf);
            buf.clear();
            let Ok(message) = message else {
                continue;
            };
            queries.answered(&message);
            if let Some(link) = &self.link {
                link.received(&message, jiff::Timestamp::now().as_second());
            }
            let before = state.clone();
            let mut logged = Vec::new();
            let from = state.remote;
            let flow = process_message(&message, state, &mut logged, jiff::Timestamp::now());
            for qso in logged {
                self.hand_over(Js8Qso { from, qso })?;
            }
            if flow == Flow::Continue && *state != before {
                self.send(state)?;
            }
            match flow {
                Flow::Continue => got_data = true,
                Flow::Disconnect => return Ok(false),
            }
        }
        Ok(got_data)
    }
}

/// Zapytania po połączeniu i okresowe pytanie o częstotliwość.
struct Js8Queries {
    next_id: i64,
    started: Option<Instant>,
    waiting: Vec<i64>,
    next_frequency: Option<Instant>,
    /// Okno JS8Call czeka na zdarzenia.
    linked: bool,
    /// Następne pytanie nowszej wersji o ustawienia i o nadawanie.
    next_config: Option<Instant>,
    next_ptt: Option<Instant>,
}

impl Js8Queries {
    fn new(first_id: i64) -> Self {
        Self {
            next_id: first_id.max(1),
            started: None,
            waiting: Vec::new(),
            next_frequency: None,
            linked: false,
            next_config: None,
            next_ptt: None,
        }
    }

    fn take_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn encode(&mut self, query: Js8Query) -> (i64, String) {
        let id = self.take_id();
        (id, encode_query(query, id))
    }

    /// Linie do wysłania teraz.
    /// `modern`: JS8Call podał wersję, więc zna też pytania API 3.0.
    fn due(&mut self, now: Instant, modern: bool) -> Vec<String> {
        if self.started.is_none() {
            self.started = Some(now);
            self.next_frequency = Some(now + FREQUENCY_POLL);
            let queries = Js8Query::AFTER_CONNECT.map(|query| self.encode(query));
            self.waiting = queries.iter().map(|(id, _)| *id).collect();
            let mut lines: Vec<String> = queries.into_iter().map(|(_, line)| line).collect();
            if self.linked {
                lines.push(self.encode(Js8Query::Info).1);
                lines.push(self.encode(Js8Query::Status).1);
            }
            return lines;
        }
        let mut lines = Vec::new();
        if self.next_frequency.is_some_and(|at| now >= at) {
            self.next_frequency = Some(now + FREQUENCY_POLL);
            lines.push(self.encode(Js8Query::Frequency).1);
        }
        if self.linked && modern {
            if self.next_config.is_none_or(|at| now >= at) {
                self.next_config = Some(now + FREQUENCY_POLL);
                lines.push(self.encode(Js8Query::Config).1);
            }
            if self.next_ptt.is_none_or(|at| now >= at) {
                self.next_ptt = Some(now + PTT_POLL);
                lines.push(self.encode(Js8Query::Ptt).1);
            }
        }
        lines
    }

    fn answered(&mut self, message: &Js8Message) {
        if let Some(id) = message.id() {
            self.waiting.retain(|&waiting| waiting != id);
        }
    }

    /// `true`, dopóki na któreś z pierwszych zapytań może jeszcze przyjść odpowiedź.
    fn waiting(&self, now: Instant) -> bool {
        self.started.is_none_or(|at| {
            !self.waiting.is_empty() && now.saturating_duration_since(at) < ANSWER_TIMEOUT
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

/// Co dalej z połączeniem po wiadomości.
#[derive(Debug, PartialEq, Eq)]
enum Flow {
    Continue,
    /// JS8Call sam kończy połączenie; powód jest w [`Js8CallState::problem`].
    Disconnect,
}

/// Tekst z serwera do `limit` bajtów; dłuższy nie jest znakiem ani lokatorem.
fn short(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.len() > limit {
        return String::new();
    }
    text.to_string()
}

/// Przetwarza pojedynczą wiadomość JS8Call: zmienia `state`, a zapisane QSO dodaje do `logged`.
fn process_message(
    msg: &Js8Message,
    state: &mut Js8CallState,
    logged: &mut Vec<QsoRecord>,
    now: jiff::Timestamp,
) -> Flow {
    match msg.msg_type.as_str() {
        "STATION.CALLSIGN" => {
            if let Some(v) = msg.value.as_str() {
                state.callsign = short(v, MAX_CALL_LEN);
            }
        }
        "STATION.GRID" => {
            if let Some(v) = msg.value.as_str() {
                state.grid = short(v, MAX_GRID_LEN);
            }
        }
        "STATION.VERSION" => {
            let version = msg
                .text("VERSION")
                .or_else(|| msg.value.as_str().map(|v| v.trim().to_string()));
            let version = version.map(|v| short(&v, MAX_CALL_LEN));
            state.version = version.filter(|v| !v.is_empty());
        }
        // Odpowiedź na `STATION.GET_STATUS` to tekst operatora, a nie częstotliwość.
        "STATION.STATUS" if msg.param("DIAL").or_else(|| msg.param("FREQ")).is_none() => {}
        "DIAL.FREQ" | "RIG.FREQ" | "STATION.STATUS" => {
            if let Some(dial) = dial_of(msg) {
                state.dial_freq_hz = dial;
            }
            let number = |name| msg.param(name).and_then(int_of);
            if let Some(offset) = number("OFFSET").and_then(|v| i32::try_from(v).ok()) {
                state.offset_hz = offset;
            }
            if let Some(speed) = number("SPEED").and_then(|v| i32::try_from(v).ok()) {
                state.speed = speed;
            }
        }
        "STATION.CLOSING" => {
            state.problem = Some(Js8Problem::Closing);
            return Flow::Disconnect;
        }
        "API.ERROR" => {
            let text = msg.value.as_str().unwrap_or_default();
            if text.to_ascii_lowercase().contains("connections full") {
                state.problem = Some(Js8Problem::ConnectionsFull);
                return Flow::Disconnect;
            }
            log::warn!("JS8Call: API.ERROR");
        }
        "LOG.QSO" => {
            let qso = build_qso_from_js8(
                msg.params.as_ref().unwrap_or(&serde_json::Value::Null),
                msg.value.as_str().unwrap_or_default(),
                state.dial_freq_hz,
                &state.grid,
                now,
            );
            match qso {
                Some(qso) if qso.callsign.len() <= MAX_CALL_LEN => logged.push(qso),
                _ => log::warn!("JS8Call: LOG.QSO without a callsign ignored"),
            }
        }
        "RX.SPOT" => {
            if let Some(callsign) = msg.text("CALL").filter(|call| call.len() <= MAX_CALL_LEN) {
                let heard = Js8HeardStation {
                    callsign,
                    grid: short(&msg.text("GRID").unwrap_or_default(), MAX_GRID_LEN),
                    snr: msg
                        .param("SNR")
                        .and_then(int_of)
                        .and_then(|v| i32::try_from(v).ok()),
                    freq_hz: msg
                        .param("FREQ")
                        .and_then(value_as_u64_hz)
                        .and_then(|hz| i64::try_from(hz).ok())
                        .unwrap_or(0),
                    utc: now.strftime("%H:%M:%S").to_string(),
                };
                state.last_heard.insert(0, heard);
                state.last_heard.truncate(MAX_HEARD);
            }
        }
        _ => {}
    }
    // Odebrane wiadomości też podają częstotliwość wybierania.
    if msg.msg_type.starts_with("RX.")
        && let Some(dial) = msg.param("DIAL").and_then(value_as_u64_hz)
    {
        state.dial_freq_hz = dial;
    }
    Flow::Continue
}

#[cfg(test)]
#[path = "js8call_tests.rs"]
mod v160_tests;

#[cfg(test)]
mod tests {
    use super::*;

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
    fn js8call_listener_start_is_idempotent() {
        let (state_tx1, _state_rx1) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx1, _qso_rx1) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (state_tx2, _state_rx2) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx2, _qso_rx2) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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

        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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

        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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

        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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

        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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

        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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
        let (state_tx, _state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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
        let (state_tx, _state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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
        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);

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
        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        drop(state_rx);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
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
        let (state_tx, state_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
        let (qso_tx, _qso_rx) = std::sync::mpsc::sync_channel(MAX_WAITING_STATES);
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
