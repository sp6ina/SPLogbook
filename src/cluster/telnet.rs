// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::time::Instant;

/// Maksymalna długość pojedynczej linii tekstowej odbieranej z serwera DX Cluster
/// (Telnet). Chroni przed wyczerpaniem pamięci, gdyby serwer (lub ktoś
/// podszywający się pod niego / MITM) wysłał dane bez znaku nowej linii.
const MAX_LINE_LEN: usize = 16 * 1024;

/// Pojedynczy spot radiowy z DX Cluster z flagami FT8/Skimmer
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DxSpot {
    pub spotter: String,
    pub frequency_khz: f64,
    pub dx_call: String,
    pub comment: String,
    pub time_utc: String,
    pub band: String,
    pub is_ft8: bool,
    pub is_skimmer: bool,
    /// Czas odebrania spotu jako uniksowy znacznik (sekundy), używany do pokazywania wieku
    /// oraz do usuwania przestarzałych spotów.
    #[serde(default)]
    pub received_at: i64,
    /// Szerokość i długość stacji DX z bazy prefiksów, liczone raz przy przyjęciu spotu (F-03).
    /// Nie są częścią formatu spotu (REST, zapis), stąd `serde(skip)`.
    #[serde(skip)]
    pub coords: Option<[f64; 2]>,
    /// Referencje aktywacji zgłoszone przez serwisy POTA, SOTA i WWFF (F-08). Nie są częścią
    /// formatu spotu (REST, zapis), stąd `serde(skip)`.
    #[serde(skip)]
    pub awards: crate::cluster::spot_awards::SpotAwards,
    /// Źródło spotu i informacja o scaleniu zgłoszeń z wielu źródeł (agregator spotów).
    /// Nie jest częścią formatu spotu (REST, zapis), stąd `serde(skip)`.
    #[serde(skip)]
    pub origin: crate::cluster::aggregator::SpotOrigin,
    /// Dane skimmera RBN (SNR, prędkość, liczba skimmerów), gdy stację zgłosił skimmer.
    /// Nie są częścią formatu spotu (REST, zapis), stąd `serde(skip)`.
    #[serde(skip)]
    pub rbn: Option<Box<crate::cluster::rbn::RbnInfo>>,
}

#[derive(Debug, Clone)]
pub enum ClusterEvent {
    /// Połączenie nawiązane: adres serwera i znak użyty do logowania.
    Connected {
        addr: String,
        login: String,
    },
    Disconnected(String),
    Spot(DxSpot),
    RawLine(String),
    /// Wskaźniki słoneczne z linii `WWV de …`.
    Wwv(crate::core::space_weather::wwv::WwvReport),
    /// Własny spot operatora: zapisany do gniazda albo odrzucony, bo nie było połączenia.
    OwnSpot {
        spot: Box<DxSpot>,
        sent: bool,
    },
}

/// Najwięcej linii i spotów, które czekają na okno programu. Okno odbiera je w każdej klatce, więc
/// tyle zbiera się tylko wtedy, gdy program długo nie rysuje albo węzeł zasypuje go danymi.
pub const MAX_WAITING_EVENTS: usize = 10_000;

/// Ile zdarzeń czeka na okno i ile spotów przepadło, bo kolejka była pełna (`B21`).
#[derive(Debug, Default)]
pub struct ClusterBacklog {
    waiting: AtomicUsize,
    lost_spots: AtomicU64,
}

impl ClusterBacklog {
    /// Okno odebrało `count` zdarzeń.
    pub fn received(&self, count: usize) {
        let less = |waiting: usize| Some(waiting.saturating_sub(count));
        let _ = self
            .waiting
            .try_update(Ordering::AcqRel, Ordering::Acquire, less);
    }

    /// Spoty pominięte od początku połączeń.
    #[must_use]
    pub fn lost_spots(&self) -> u64 {
        self.lost_spots.load(Ordering::Relaxed)
    }
}

/// Nikt już nie odbiera zdarzeń.
#[derive(Debug)]
pub struct NobodyListens;

/// Nadawca zdarzeń klastra: treść od węzła ma limit, a zmiana stanu połączenia przechodzi zawsze.
#[derive(Debug, Clone)]
pub struct ClusterEvents {
    sender: std::sync::mpsc::Sender<ClusterEvent>,
    backlog: Arc<ClusterBacklog>,
}

impl ClusterEvents {
    #[must_use]
    pub fn new(
        sender: std::sync::mpsc::Sender<ClusterEvent>,
        backlog: Arc<ClusterBacklog>,
    ) -> Self {
        Self { sender, backlog }
    }

    pub fn send(&self, event: ClusterEvent) -> Result<(), NobodyListens> {
        let content = matches!(
            event,
            ClusterEvent::Spot(_) | ClusterEvent::RawLine(_) | ClusterEvent::Wwv(_)
        );
        if content && self.backlog.waiting.load(Ordering::Acquire) >= MAX_WAITING_EVENTS {
            let lost = u64::from(matches!(event, ClusterEvent::Spot(_)));
            self.backlog.lost_spots.fetch_add(lost, Ordering::Relaxed);
            return Ok(());
        }
        self.backlog.waiting.fetch_add(1, Ordering::AcqRel);
        self.sender.send(event).map_err(|_| NobodyListens)
    }
}

/// Logowanie do węzła (`RG-3-MED-06`). Znak idzie raz na połączenie (`G-09-MED-01`): po zachęcie
/// węzła, a gdy jej nie ma, po chwili ciszy. Linia z „call:” w środku to rozmowa innych stacji.
struct Greeting {
    stage: Stage,
    started: Instant,
    /// Kiedy ostatnio coś przyszło i ile bajtów miała wtedy niedokończona linia.
    heard: Instant,
    partial: usize,
    /// Długość niedokończonej linii w chwili wysłania znaku.
    asked: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Węzeł nie dostał jeszcze znaku.
    Waiting,
    /// Znak poszedł; `answered` to pierwsza linia odpowiedzi węzła.
    Sent {
        at: Instant,
        answered: Option<Instant>,
    },
    /// Po zalogowaniu: polecenia i spoty idą od razu.
    Ready,
}

impl Greeting {
    /// Zachęta stoi na końcu, bez nowej linii. Tyle ciszy odróżnia ją od uciętej linii.
    const PROMPT_PAUSE: Duration = Duration::from_millis(300);
    /// Tyle ciszy bez zachęty wystarcza, żeby wysłać znak.
    const SILENCE: Duration = Duration::from_secs(5);
    /// Dłużej nie czeka nawet na węzeł, który ciągle coś wysyła.
    const LONGEST: Duration = Duration::from_secs(30);
    /// Po pierwszej linii odpowiedzi reszta powitania ma chwilę, żeby dojść.
    const WELCOME: Duration = Duration::from_secs(1);

    fn new(now: Instant) -> Self {
        Self {
            stage: Stage::Waiting,
            started: now,
            heard: now,
            partial: 0,
            asked: 0,
        }
    }

    /// Przyszła cała linia.
    fn line(&mut self, now: Instant) {
        (self.heard, self.partial, self.asked) = (now, 0, 0);
        if let Stage::Sent { answered, .. } = &mut self.stage {
            answered.get_or_insert(now);
        }
    }

    /// Co wysłać teraz; `tail` to początek linii, która jeszcze nie ma końca.
    fn next(&mut self, tail: &[u8], now: Instant) -> Option<Turn> {
        if tail.len() != self.partial {
            (self.heard, self.partial) = (now, tail.len());
        }
        let quiet = now.saturating_duration_since(self.heard);
        let asks = quiet >= Self::PROMPT_PAUSE && question(tail);
        match self.stage {
            Stage::Waiting => {
                let waited = now.saturating_duration_since(self.started);
                if !asks && quiet < Self::SILENCE && waited < Self::LONGEST {
                    return None;
                }
                self.stage = Stage::Sent {
                    at: now,
                    answered: None,
                };
                self.asked = tail.len();
                Some(Turn::Login)
            }
            Stage::Sent { at, answered } => {
                let wait = answered.map_or((at, Self::SILENCE), |line| (line, Self::WELCOME));
                let over = now.saturating_duration_since(wait.0) >= wait.1;
                // Węzeł pyta jeszcze raz albo o hasło: polecenie byłoby złą odpowiedzią.
                if !over || self.asks_again(tail) {
                    return None;
                }
                self.stage = Stage::Ready;
                Some(Turn::LastSpots)
            }
            Stage::Ready => None,
        }
    }

    fn ready(&self) -> bool {
        self.stage == Stage::Ready
    }

    /// Operator może wpisać hasło, o które pyta węzeł.
    fn takes_commands(&self, tail: &[u8]) -> bool {
        self.ready() || (matches!(self.stage, Stage::Sent { .. }) && self.asks_again(tail))
    }

    /// Nowe pytanie, a nie zachęta, na którą znak już odpowiedział.
    fn asks_again(&self, tail: &[u8]) -> bool {
        tail.len() > self.asked && question(tail)
    }
}

/// Następny krok logowania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Login,
    /// Ostatnie 25 spotów, aby tabela od razu się zapełniła.
    LastSpots,
}

/// Czy niedokończona linia to pytanie węzła o znak albo hasło: `login:`, `Please enter your call:`.
fn question(tail: &[u8]) -> bool {
    let cleaned = strip_telnet_iac(tail);
    let text = String::from_utf8_lossy(&cleaned).to_ascii_lowercase();
    let text = text.trim();
    text.ends_with([':', '?', '>'])
        && !text.starts_with("dx de")
        && ["login", "call", "user", "sign", "password"]
            .iter()
            .any(|word| text.contains(word))
}

/// Połączenie okna programu z klientem klastra.
pub struct ClusterLink {
    pub events: ClusterEvents,
    /// Polecenia dla węzła, np. `SET/SKIMMER`.
    pub commands: tokio::sync::mpsc::UnboundedReceiver<String>,
    /// Własne spoty operatora; o każdym wraca [`ClusterEvent::OwnSpot`].
    pub spots: tokio::sync::mpsc::UnboundedReceiver<DxSpot>,
}

/// Czym skończyło się połączenie.
enum Ended {
    /// Operator się rozłączył albo okno już nie odbiera.
    Stopped,
    Lost(String),
}

impl From<NobodyListens> for Ended {
    fn from(_: NobodyListens) -> Self {
        Self::Stopped
    }
}

impl ClusterLink {
    /// Jedno połączenie: logowanie, ostatnie spoty i odbiór do zerwania.
    async fn session(
        &mut self,
        stream: TcpStream,
        addr: &str,
        login: &str,
        stop: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Ended {
        let ended = tokio::select! {
            ended = self.talk(stream, addr, login) => ended,
            _ = stop.changed() => Err(Ended::Stopped),
        };
        match ended {
            Ok(never) => match never {},
            Err(ended) => ended,
        }
    }

    async fn talk(
        &mut self,
        stream: TcpStream,
        addr: &str,
        login: &str,
    ) -> Result<std::convert::Infallible, Ended> {
        // Polecenia i spoty z czasu bez połączenia są nieaktualne.
        while self.commands.try_recv().is_ok() {}
        self.refuse_spots();
        self.events.send(ClusterEvent::Connected {
            addr: addr.to_string(),
            login: login.to_string(),
        })?;
        let lost = |what: &str, e: std::io::Error| Ended::Lost(format!("{what} ({addr}): {e}"));
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);

        let mut greeting = Greeting::new(Instant::now());
        // Kiedy ostatnio przeszła cała linia w którąkolwiek stronę.
        let mut active = Instant::now();
        // Przerwany odczyt zostawia tu początek linii (`G-09-MED-05`); znika dopiero po całej.
        let mut raw_line = Vec::with_capacity(256);
        loop {
            if let Some(turn) = greeting.next(&raw_line, Instant::now()) {
                let line = match turn {
                    Turn::Login => login,
                    Turn::LastSpots => "sh/dx 25",
                };
                let sent = writer.write_all(telnet_line(line).as_bytes()).await;
                sent.map_err(|e| lost("Write error", e))?;
            }
            let (ready, commands) = (greeting.ready(), greeting.takes_commands(&raw_line));
            let room = (MAX_LINE_LEN + 1).saturating_sub(raw_line.len());
            let mut limited = (&mut reader).take(room as u64);
            let read = tokio::select! {
                read = tokio::time::timeout_at(
                    active + Duration::from_secs(300),
                    limited.read_until(b'\n', &mut raw_line),
                ) => read,
                () = tokio::time::sleep(Duration::from_millis(100)), if !ready => continue,
                Some(command) = self.commands.recv(), if commands => {
                    active = Instant::now();
                    let sent = writer.write_all(telnet_line(&command).as_bytes()).await;
                    sent.map_err(|e| lost("Write error", e))?;
                    continue;
                }
                Some(spot) = self.spots.recv(), if ready => {
                    active = Instant::now();
                    let sent = writer.write_all(own_spot_line(&spot).as_bytes()).await;
                    let spot = Box::new(spot);
                    self.events.send(ClusterEvent::OwnSpot { spot, sent: sent.is_ok() })?;
                    sent.map_err(|e| lost("Write error", e))?;
                    continue;
                }
            };
            match read {
                Err(_) => return Err(Ended::Lost(format!("Read timeout ({addr}, 300s)"))),
                Ok(Err(e)) => return Err(lost("Transmission error", e)),
                Ok(Ok(0)) => return Err(Ended::Lost(format!("Disconnected by server {addr}"))),
                Ok(Ok(_)) if raw_line.len() > MAX_LINE_LEN => {
                    return Err(Ended::Lost(format!(
                        "Server {addr} sent line exceeding {MAX_LINE_LEN} B, disconnected."
                    )));
                }
                Ok(Ok(_)) => self.receive(&raw_line)?,
            }
            raw_line.clear();
            active = Instant::now();
            greeting.line(active);
        }
    }

    fn receive(&self, raw_line: &[u8]) -> Result<(), NobodyListens> {
        let cleaned = strip_telnet_iac(raw_line);
        let line = String::from_utf8_lossy(&cleaned);
        let line = line.trim();
        if line.is_empty() {
            return Ok(());
        }
        self.events.send(ClusterEvent::RawLine(line.to_string()))?;
        let now = jiff::Timestamp::now().as_second();
        if let Some(report) = crate::core::space_weather::wwv::parse_line(line, now) {
            self.events.send(ClusterEvent::Wwv(report))?;
        }
        if let Some(spot) = parse_dx_spot(line) {
            self.events.send(ClusterEvent::Spot(spot))?;
        }
        Ok(())
    }

    /// Spoty, których nie ma jak wysłać: operator dowiaduje się od razu, a nic nie idzie później.
    fn refuse_spots(&mut self) {
        while let Ok(spot) = self.spots.try_recv() {
            let spot = Box::new(spot);
            let _ = self
                .events
                .send(ClusterEvent::OwnSpot { spot, sent: false });
        }
    }
}

/// Polecenie `DX` z własnym spotem.
fn own_spot_line(spot: &DxSpot) -> String {
    telnet_line(&format!(
        "DX {:.1} {} {}",
        spot.frequency_khz,
        spot.dx_call.trim().to_uppercase(),
        spot.comment.trim()
    ))
}

pub const CLUSTER_PRESETS: &[(&str, &str, u16)] = &[
    ("Polska - DXCluster.pl (SP)", "dxcluster.pl", 8000),
    ("Europa - DXFun (ES)", "dxfun.com", 8000),
    ("Europa - DB0SUE (DL)", "db0sue.de", 8000),
    ("Europa - PI4CC (PA)", "dxc.pi4cc.nl", 8000),
    ("Europa - DXSpider (G)", "dxspider.co.uk", 7300),
    ("Europa - OK0DXI (OK)", "ok0dxi.nagano.cz", 41112),
    ("Europa - EA4URE (ES)", "ea4ure.com", 7300),
    ("Ameryka - W3LPL (USA)", "w3lpl.net", 7373),
    ("Ameryka - NC7J (USA)", "dxc.nc7j.com", 7373),
    ("Ameryka - K3LR (USA)", "dx.k3lr.com", 23),
];

/// Sprawdza czy host należy do historycznych, nieaktywnych już serwerów domyślnych.
pub fn is_dead_legacy_cluster_host(host: &str) -> bool {
    let normalized_host = host.trim().to_ascii_lowercase();
    normalized_host.is_empty()
        || normalized_host == "cluster.sp7pka.ampr.org"
        || normalized_host == "sr5dxc.ampr.org"
        || normalized_host == "gb7dxm.shacknet.nu"
        || normalized_host == "ve7cc.net"
}

/// Normalizuje znak wywoławczy do logowania w klastrze Telnet (węzły DXSpider/AR-Cluster
/// odrzucają pusty znak, "N0CALL" oraz czasem sufiksy łamane `/P`).
pub fn sanitize_login_call(raw_call: &str) -> String {
    let trimmed = raw_call.trim().to_ascii_uppercase();
    if trimmed.is_empty() || trimmed == "N0CALL" || trimmed == "NOCALL" {
        return "SP0LOG".to_string();
    }
    let base = trimmed
        .split('/')
        .max_by_key(|part| part.len())
        .unwrap_or(&trimmed);
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if clean.len() >= 3 && clean.chars().any(|c| c.is_ascii_digit()) {
        clean
    } else {
        "SP0LOG".to_string()
    }
}

/// Usuwa polecenia Telnet (0xFF + 1 lub 2 bajty, także całe opcje od `SB` do `SE`) oraz znaki
/// BELL (0x07) i NUL.
fn strip_telnet_iac(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0xFF {
            if i + 1 < bytes.len() {
                let cmd = bytes[i + 1];
                if (251..=254).contains(&cmd) {
                    i += 3;
                    continue;
                }
                if cmd == 250 {
                    let end = bytes[i + 2..]
                        .windows(2)
                        .position(|pair| pair == [0xFF, 240]);
                    i = end.map_or(bytes.len(), |end| i + 2 + end + 2);
                    continue;
                }
                i += 2;
                continue;
            }
            break;
        }
        if bytes[i] != 0x07 && bytes[i] != 0x00 {
            out.push(bytes[i]);
        }
        i += 1;
    }
    out
}

/// Asynchroniczny klient do węzłów DX Cluster (Telnet) z pętlą automatycznego wznawiania (Auto-Reconnect)
pub struct DxClusterClient {
    host: String,
    port: u16,
    my_call: String,
    spot_sender: broadcast::Sender<DxSpot>,
}

impl DxClusterClient {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        my_call: impl Into<String>,
    ) -> (Self, broadcast::Receiver<DxSpot>) {
        let (tx, rx) = broadcast::channel(256);
        (
            Self {
                host: host.into(),
                port,
                my_call: my_call.into(),
                spot_sender: tx,
            },
            rx,
        )
    }

    /// Utrzymuje połączenie z węzłem: łączy ponownie po zerwaniu, a zdarzenia i polecenia
    /// przekazuje przez `link`. Kończy się po sygnale `stop` albo gdy nikt nie odbiera zdarzeń.
    pub async fn run_with_events_and_commands(
        host: String,
        port: u16,
        my_call: String,
        mut link: ClusterLink,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) {
        let (host, port) = if is_dead_legacy_cluster_host(&host) {
            ("dxcluster.pl".to_string(), 8000)
        } else {
            (host.trim().to_string(), if port == 0 { 8000 } else { port })
        };
        let addr = format!("{host}:{port}");
        let login = sanitize_login_call(&my_call);

        while !*stop.borrow() {
            let connected = tokio::select! {
                res = tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    TcpStream::connect(&addr),
                ) => res,
                _ = stop.changed() => break,
            };
            let (lost, pause) = match connected {
                Ok(Ok(stream)) => match link.session(stream, &addr, &login, &mut stop).await {
                    Ended::Stopped => break,
                    Ended::Lost(reason) => (reason, 4),
                },
                Ok(Err(e)) => (format!("Connection error ({addr}): {e}"), 5),
                Err(_) => (format!("Connection timeout ({addr}, 10s)"), 5),
            };
            link.refuse_spots();
            if link.events.send(ClusterEvent::Disconnected(lost)).is_err() {
                break;
            }
            tokio::select! {
                () = tokio::time::sleep(std::time::Duration::from_secs(pause)) => {}
                _ = stop.changed() => break,
            }
        }

        link.refuse_spots();
        let _ = link.events.send(ClusterEvent::Disconnected(
            "Disconnected from DX Cluster.".to_string(),
        ));
    }

    /// Łączy się z klastrem DX i transmituje odebrane spoty przez kanał broadcast
    pub async fn run(&self) {
        let addr = format!("{}:{}", self.host, self.port);
        let login_call = sanitize_login_call(&self.my_call);

        loop {
            if let Ok(Ok(stream)) = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                TcpStream::connect(&addr),
            )
            .await
            {
                let (reader, mut writer) = stream.into_split();
                let mut buf_reader = BufReader::new(reader);

                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                let _ = writer.write_all(telnet_line(&login_call).as_bytes()).await;

                let mut raw_line = Vec::with_capacity(256);
                loop {
                    let mut limited = (&mut buf_reader).take((MAX_LINE_LEN + 1) as u64);
                    let Ok(Ok(n)) = tokio::time::timeout(
                        std::time::Duration::from_secs(300),
                        limited.read_until(b'\n', &mut raw_line),
                    )
                    .await
                    else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    if raw_line.len() > MAX_LINE_LEN {
                        raw_line.clear();
                        break;
                    }
                    let cleaned = strip_telnet_iac(&raw_line);
                    let line_cow = String::from_utf8_lossy(&cleaned);
                    let trimmed = line_cow.trim();
                    if let Some(spot) = parse_dx_spot(trimmed) {
                        let _ = self.spot_sender.send(spot);
                    }
                    raw_line.clear();
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    }
}

/// Zwraca skompilowane wyrażenie regularne dla linii spotów DX z sufiksem `Z` (raz, współdzielone).
fn spot_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^DX de\s+([A-Z0-9/\-#]+):\s+([0-9.]+)\s+([A-Z0-9/]+)\s+(.*)\s+([0-9]{4})Z\s*$",
        )
        .expect("spot regex musi być poprawny")
    })
}

/// Zwraca zapasowe wyrażenie regularne dla linii spotów DX, w których pominięto literę `Z` na końcu.
fn spot_regex_no_z() -> &'static Regex {
    static RE_NO_Z: OnceLock<Regex> = OnceLock::new();
    RE_NO_Z.get_or_init(|| {
        Regex::new(
            r"(?i)^DX de\s+([A-Z0-9/\-#]+):\s+([0-9.]+)\s+([A-Z0-9/]+)\s+(.*)\s+([0-9]{4})\s*$",
        )
        .expect("spot fallback regex musi być poprawny")
    })
}

/// Wyrażenie regularne dla wierszy historii `sh/dx` zwracanych przez węzły DXSpider / AR-Cluster:
/// np. ` 14074.0  JA1ABC      29-Sep-2026 1420Z  FT8 -10 dB                    <SP6INA>`
fn sh_dx_regex() -> &'static Regex {
    static RE_SH_DX: OnceLock<Regex> = OnceLock::new();
    RE_SH_DX.get_or_init(|| {
        Regex::new(r"(?i)^\s*([0-9]+\.[0-9]+)\s+([A-Z0-9/]+)\s+[0-9]{1,2}-[A-Z]{3}-[0-9]{2,4}\s+([0-9]{4})Z?\s+(.*?)\s*<([A-Z0-9/\-#]+)>\s*$")
            .expect("sh/dx regex musi być poprawny")
    })
}

/// Parsuje pojedynczą linię spotu DX Cluster na `DxSpot`. Zwraca `None` dla linii,
/// które nie są spotami (powitania, informacje serwera, pusta linia itd.) oraz dla spotu
/// z częstotliwością nieskończoną, `NaN` albo spoza zakresu pasm amatorskich (`F-LOW-10`).
///
/// Sekwencje ANSI (np. kolory węzła) i znaki sterujące znikają przed dopasowaniem, więc nie
/// trafiają do pól spotu, interfejsu ani JSON API.
pub fn parse_dx_spot(line: &str) -> Option<DxSpot> {
    let clean = crate::cluster::aggregator::strip_control_sequences(line);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (spotter, freq_str, dx_call, comment, time_utc, history) = if let Some(caps) = spot_regex()
        .captures(trimmed)
        .or_else(|| spot_regex_no_z().captures(trimmed))
    {
        (
            caps.get(1)?.as_str().to_uppercase(),
            caps.get(2)?.as_str(),
            caps.get(3)?.as_str().to_uppercase(),
            caps.get(4)?.as_str().trim().to_string(),
            caps.get(5)?.as_str().to_string(),
            false,
        )
    } else {
        let caps = sh_dx_regex().captures(trimmed)?;
        (
            caps.get(5)?.as_str().to_uppercase(),
            caps.get(1)?.as_str(),
            caps.get(2)?.as_str().to_uppercase(),
            caps.get(4)?.as_str().trim().to_string(),
            caps.get(3)?.as_str().to_string(),
            true,
        )
    };

    let frequency_khz: f64 = freq_str.parse().ok()?;
    if !crate::cluster::aggregator::is_valid_spot_frequency(frequency_khz) {
        return None;
    }
    let band = band_for_freq_khz(frequency_khz);

    let comment_upper = comment.to_uppercase();
    let is_ft8 = comment_upper.contains("FT8")
        || comment_upper.contains("FT4")
        || comment_upper.contains("JS8");

    // Skimmer poznaje się po sufiksie `-#`; prędkość w komentarzu może podać też człowiek.
    let rbn = crate::cluster::rbn::RbnInfo::from_spot(&spotter, &comment).map(Box::new);
    let is_skimmer = rbn.is_some();
    let source = if is_skimmer {
        crate::cluster::aggregator::SpotSource::Rbn
    } else {
        crate::cluster::aggregator::SpotSource::Telnet
    };

    Some(DxSpot {
        spotter,
        frequency_khz,
        dx_call,
        comment,
        time_utc,
        band,
        is_ft8,
        is_skimmer,
        received_at: jiff::Timestamp::now().as_second(),
        coords: None,
        awards: crate::cluster::spot_awards::SpotAwards::default(),
        origin: crate::cluster::aggregator::SpotOrigin {
            history,
            ..crate::cluster::aggregator::SpotOrigin::new(source)
        },
        rbn,
    })
}

/// Mapuje częstotliwość (w kHz) na nazwę pasma amatorskiego z pełnego bandplanu IARU.
pub fn band_for_freq_khz(khz: f64) -> String {
    crate::core::bandplan::freq_khz_to_band(khz)
        .unwrap_or("OTHER")
        .to_string()
}

/// Jedna linia polecenia Telnet: bez znaków sterujących (CR, LF, NUL, ESC, znaki C1) wewnątrz,
/// z jednym `\r\n` na końcu — tekst spotu nie może dopisać drugiego polecenia (`10B.1h`,
/// `F-MED-19`). Napis Rusta jest w UTF-8, więc nie zawiera bajtu `0xFF` (IAC).
pub fn telnet_line(command: &str) -> String {
    let clean: String = command.chars().filter(|c| !c.is_control()).collect();
    format!("{}\r\n", clean.trim_end())
}

#[cfg(test)]
#[path = "telnet_tests.rs"]
mod v160_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_dx_spot_standard() {
        let spot = parse_dx_spot("DX de SP7PKA: 14074.0  K1ABC     FT8 -12 dB  1415Z").unwrap();
        assert_eq!(spot.dx_call, "K1ABC");
        assert_eq!(spot.frequency_khz, 14074.0);
        assert_eq!(spot.band, "20m");
        assert!(spot.is_ft8);
        assert!(!spot.is_skimmer);
    }

    #[test]
    fn test_parse_dx_spot_with_four_digit_number_in_comment() {
        let spot = parse_dx_spot("DX de SP6INA: 7025.0 JA1ABC QSX 7150 UP 1420Z").unwrap();
        assert_eq!(spot.spotter, "SP6INA");
        assert_eq!(spot.dx_call, "JA1ABC");
        assert_eq!(spot.frequency_khz, 7025.0);
        assert_eq!(spot.band, "40m");
        assert_eq!(spot.comment, "QSX 7150 UP");
        assert_eq!(spot.time_utc, "1420");
    }

    #[test]
    fn test_parse_dx_spot_skimmer() {
        let spot = parse_dx_spot("DX de SK1MMR-#: 21074.0  DL1ABC     CW 25 dB  0800Z").unwrap();
        assert!(spot.is_skimmer);
        assert_eq!(spot.band, "15m");
    }

    /// `v1.6.0` `1B`: sufiks `-#` zgłaszającego to pewny znacznik skimmera RBN. Człowiek, który
    /// podał prędkość (`WPM`, `BPS`), zostaje człowiekiem (`A-LOW-02`).
    #[test]
    fn v160_a_skimmer_suffix_marks_the_rbn_source() {
        use crate::cluster::aggregator::SpotSource;
        for (line, source, is_skimmer) in [
            (
                "DX de DK0TST-#: 14025.1 K0TST CW 25 dB 22 WPM CQ 1415Z",
                SpotSource::Rbn,
                true,
            ),
            (
                "DX de W0TST-2-#: 14025.1 K0TST CW 9 dB 22 WPM CQ 1415Z",
                SpotSource::Rbn,
                true,
            ),
            (
                "DX de W0TST: 14025.1 K0TST CW 25 dB 22 WPM CQ 1415Z",
                SpotSource::Telnet,
                false,
            ),
            (
                "DX de W0TST: 14085.1 K0TST RTTY 45 BPS 1415Z",
                SpotSource::Telnet,
                false,
            ),
            (
                "DX de W0TST-2: 14025.1 K0TST tnx QSO 1415Z",
                SpotSource::Telnet,
                false,
            ),
        ] {
            let spot = parse_dx_spot(line).expect(line);
            assert_eq!(spot.origin.source, source, "{line}");
            assert_eq!(spot.is_skimmer, is_skimmer, "{line}");
        }
    }

    #[test]
    fn test_parse_dx_spot_ignores_non_spot() {
        assert!(parse_dx_spot("Please enter your callsign: ").is_none());
        assert!(parse_dx_spot("").is_none());
        assert!(parse_dx_spot("Hello from DX cluster").is_none());
    }

    #[test]
    fn test_parse_dx_spot_lossy_non_utf8() {
        // Symulacja surowego strumienia z węzła DXSpider w kodowaniu Latin-1 (np. 'ü' = 0xfc)
        let raw_bytes: &[u8] =
            b"DX de DL1ABC: 14195.0  SP6INA    Gr\xfc\xdfe aus M\xfcnchen  1420Z\r\n";
        let lossy = String::from_utf8_lossy(raw_bytes);
        let spot = parse_dx_spot(lossy.trim())
            .expect("Spot ze znakami spoza UTF-8 powinien zostać sparsowany");
        assert_eq!(spot.dx_call, "SP6INA");
        assert_eq!(spot.band, "20m");
        assert!(spot.comment.contains("Gr"));
    }

    #[test]
    fn test_band_for_freq_khz_boundaries() {
        assert_eq!(band_for_freq_khz(1800.0), "160m");
        assert_eq!(band_for_freq_khz(1809.0), "160m");
        assert_eq!(band_for_freq_khz(1810.0), "160m");
        assert_eq!(band_for_freq_khz(2000.0), "160m");
        assert_eq!(band_for_freq_khz(2001.0), "OTHER");
        assert_eq!(band_for_freq_khz(14000.0), "20m");
        assert_eq!(band_for_freq_khz(14350.0), "20m");
        assert_eq!(band_for_freq_khz(10_489_500.0), "3cm");
        assert_eq!(band_for_freq_khz(0.0), "OTHER");
    }

    /// `F-LOW-10`: częstotliwość `INFINITY` / `NaN` / spoza zakresu nie daje spotu, a ANSI
    /// i znaki sterujące nie trafiają do pól spotu.
    #[test]
    fn f_low_10_invalid_frequencies_and_ansi_never_reach_a_spot() {
        let infinite = format!("DX de SP7PKA: {} K1ABC CW 1415Z", "9".repeat(400));
        assert!("9".repeat(400).parse::<f64>().unwrap().is_infinite());
        for line in [
            infinite.as_str(),
            "DX de SP7PKA: 0.0 K1ABC CW 1415Z",
            "DX de SP7PKA: 99.9 K1ABC CW 1415Z",
            "DX de SP7PKA: 300000000.1 K1ABC CW 1415Z",
            "DX de SP7PKA: 1.2.3 K1ABC CW 1415Z",
            "DX de SP7PKA: . K1ABC CW 1415Z",
            " 0.0  JA1ABC      29-Sep-2026 1420Z  FT8 -10 dB      <SP6INA>",
        ] {
            assert_eq!(parse_dx_spot(line), None, "{line}");
        }

        let colored = "\u{1b}[1;33mDX de SP7PKA:\u{1b}[0m 14025.0 K1ABC \u{1b}[31mCQ\u{1b}]0;x\u{7} UP\u{9b}2J\u{1}\u{1b}[0m 1415Z";
        let spot = parse_dx_spot(colored).expect("colored spot");
        assert_eq!(spot.spotter, "SP7PKA");
        assert_eq!(spot.dx_call, "K1ABC");
        assert_eq!(spot.frequency_khz, 14_025.0);
        assert_eq!(spot.comment, "CQ UP");
        assert_eq!(spot.time_utc, "1415");
        assert_eq!(
            spot.origin.source,
            crate::cluster::aggregator::SpotSource::Telnet
        );
        let json = serde_json::to_string(&spot).unwrap();
        assert!(
            !json.contains("\\u001b") && !json.contains("null"),
            "{json}"
        );
    }

    /// `10B.1h` (`F-MED-19`): pola spotu nie dopisują poleceń do DX Clustera.
    #[test]
    fn f_med_19_outgoing_lines_carry_one_command() {
        assert_eq!(
            telnet_line("DX 14025.0 SP1ABC tnx"),
            "DX 14025.0 SP1ABC tnx\r\n"
        );
        assert_eq!(telnet_line("sh/dx 25\r\n"), "sh/dx 25\r\n");
        for injected in [
            "DX 14025.0 SP1ABC hi\r\nset/password x",
            "DX 14025.0 SP1ABC hi\nbye",
            "DX 14025.0 SP1ABC hi\rbye",
            "DX 14025.0 SP1ABC \u{0}hi\u{1b}[2J\u{85}bye",
        ] {
            let line = telnet_line(injected);
            assert!(line.ends_with("\r\n"), "{injected:?}");
            let body = &line[..line.len() - 2];
            assert!(
                !body.chars().any(char::is_control),
                "{injected:?} -> {line:?}"
            );
        }
    }
}
