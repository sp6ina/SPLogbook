// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Rejestracja ramek CAT dla diagnostyki w GUI (D-17/D-18, `v1.5.0` #9).
//!
//! * Bufor kołowy per [`RigId`] (najwyżej [`FRAME_LOG_CAPACITY`] wpisów, najstarsze są
//!   nadpisywane z licznikiem odrzuconych), ramka przycinana do [`MAX_FRAME_BYTES`] bajtów
//!   ze znacznikiem `…(+N B)`.
//! * **Zero kosztu przy wyłączonej rejestracji:** [`FrameTap::record`] najpierw czyta jeden
//!   `AtomicBool` i wraca — bez alokacji i bez blokad. Rejestracja jest wyłączona przy
//!   starcie i nie jest zapisywana między uruchomieniami.
//! * Przechwytywanie odbywa się w transportach backendów ([`RigBackend::attach_frame_tap`]);
//!   aktor [`RigService`] dopisuje zdarzenia cyklu życia (`EVENT`) i błędy (`ERR`).
//! * Ramka logowania Kenwood LAN `##ID…;` (konto i hasło KNS) nigdy nie trafia do bufora:
//!   transport rejestruje w jej miejscu [`KNS_ID_REDACTED`], a każda ramka tekstowa z `##ID`
//!   i więcej niż jednym znakiem argumentu jest redagowana także tutaj (D-18, O7).
//! * Cała synchronizacja jest wewnątrz `src/cat/**`; GUI czyta migawkę z licznikiem
//!   generacji ([`FrameLogRegistry::snapshot`]) — bez własnych blokad.
//!
//! [`RigBackend::attach_frame_tap`]: crate::cat::backend::RigBackend::attach_frame_tap
//! [`RigService`]: crate::cat::service::RigService

use crate::cat::routing::RigId;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Najwięcej wpisów w buforze jednego radia (O2).
pub const FRAME_LOG_CAPACITY: usize = 4000;
/// Najwięcej bajtów ramki zachowywanych w buforze (O2); reszta jest opisana `…(+N B)`.
pub const MAX_FRAME_BYTES: usize = 256;
/// Zastępnik ramki logowania KNS (O7).
pub const KNS_ID_REDACTED: &str = "##ID[REDACTED];";

/// Kierunek wpisu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameDirection {
    /// Ramka wysłana do radia.
    Tx,
    /// Ramka odebrana z radia.
    Rx,
    /// Zredagowany błąd transportu lub sesji.
    Err,
    /// Zdarzenie cyklu życia sesji (połączenie, generacja, reconnect, timeout polla).
    Event,
}

impl FrameDirection {
    /// Wszystkie kierunki w kolejności prezentacji.
    pub const ALL: [Self; 4] = [Self::Tx, Self::Rx, Self::Err, Self::Event];

    /// Znacznik kierunku w raporcie i widoku (stały, nietłumaczony).
    #[must_use]
    pub fn tag(self) -> &'static str {
        match self {
            Self::Tx => "TX",
            Self::Rx => "RX",
            Self::Err => "ERR",
            Self::Event => "EVENT",
        }
    }
}

/// Sposób prezentacji bajtów ramki, deklarowany przez backend (O6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrameEncoding {
    /// Protokół tekstowy: ASCII, znaki sterujące i spoza ASCII jako ucieczki.
    #[default]
    Text,
    /// Protokół binarny (Icom CI-V): bajty szesnastkowo, `FE FE 94 E0 03 FD`.
    Binary,
    /// Tekst UTF-16LE (Kenwood LAN TS-990S) dekodowany do znaków.
    Utf16Le,
}

/// Jeden wpis bufora.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameEntry {
    /// Czas od startu rejestracji (zegar monotoniczny).
    pub since_start: Duration,
    /// Czas UTC: chwila startu rejestracji + `since_start`.
    pub utc: jiff::Timestamp,
    pub direction: FrameDirection,
    /// Pełna długość ramki w bajtach (przed przycięciem).
    pub len: usize,
    /// Treść gotowa do prezentacji (hex / ASCII z ucieczkami / UTF-16 zdekodowany).
    pub text: String,
}

/// Liczniki bufora jednego radia.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub tx: u64,
    pub rx: u64,
    pub err: u64,
    pub event: u64,
    /// Przekroczenia czasu polla zgłoszone przez aktora.
    pub timeouts: u64,
    /// Próby ponownego połączenia zgłoszone przez aktora.
    pub reconnects: u64,
    /// Wpisy nadpisane po zapełnieniu bufora.
    pub dropped: u64,
    /// Ramki przycięte do [`MAX_FRAME_BYTES`].
    pub truncated: u64,
}

/// Migawka bufora jednego radia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigFrames {
    pub rig_id: RigId,
    pub entries: Vec<FrameEntry>,
    pub stats: FrameStats,
}

/// Migawka całego rejestru (wszystkie radia, kolejność `RigId`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FrameLogSnapshot {
    pub generation: u64,
    pub enabled: bool,
    /// Chwila pierwszego włączenia rejestracji (UTC), jeśli nastąpiło.
    pub started_utc: Option<jiff::Timestamp>,
    pub rigs: Vec<RigFrames>,
    /// Hosty zapamiętane przez rejestr do redakcji raportu (`C-03`).
    pub hidden_hosts: Vec<String>,
}

/// Stan wspólny rejestru: przełącznik, licznik generacji i początek rejestracji.
#[derive(Debug, Default)]
struct Shared {
    enabled: AtomicBool,
    generation: AtomicU64,
    /// Liczba renderów treści (test „zero kosztu przy wyłączonej rejestracji”).
    renders: AtomicU64,
    epoch: Mutex<Option<(Instant, jiff::Timestamp)>>,
}

impl Shared {
    fn epoch(&self) -> (Instant, jiff::Timestamp) {
        let mut epoch = self.epoch.lock().unwrap_or_else(PoisonError::into_inner);
        *epoch.get_or_insert_with(|| (Instant::now(), jiff::Timestamp::now()))
    }

    fn bump(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Default)]
struct Ring {
    entries: VecDeque<FrameEntry>,
    stats: FrameStats,
}

/// Bufor ramek jednego radia.
#[derive(Debug)]
pub struct FrameLog {
    rig_id: RigId,
    shared: Arc<Shared>,
    ring: Mutex<Ring>,
}

impl FrameLog {
    fn new(rig_id: RigId, shared: Arc<Shared>) -> Self {
        Self {
            rig_id,
            shared,
            ring: Mutex::new(Ring::default()),
        }
    }

    /// Bufor poza rejestrem (np. usługa uruchomiona bez [`FrameLogRegistry`]): rejestracja
    /// pozostaje wyłączona, więc kosztuje jedno odczytanie flagi.
    #[must_use]
    pub fn detached(rig_id: RigId) -> Arc<Self> {
        Arc::new(Self::new(rig_id, Arc::new(Shared::default())))
    }

    #[must_use]
    pub fn rig_id(&self) -> &RigId {
        &self.rig_id
    }

    /// Czy rejestracja jest włączona (jedno odczytanie flagi).
    #[inline]
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Relaxed)
    }

    /// Zdarzenie cyklu życia sesji (`EVENT`); treść składana tylko przy włączonej rejestracji.
    pub fn event(&self, text: impl FnOnce() -> String) {
        if self.is_enabled() {
            let text = text();
            self.push(FrameDirection::Event, text.len(), text);
        }
    }

    /// Zredagowany błąd sesji (`ERR`): ogólna redakcja i logowanie KNS (`10B.1a`, `C-01`).
    pub fn error(&self, text: impl FnOnce() -> String) {
        if self.is_enabled() {
            let text = redact_kns_login(crate::core::redact::redact_sensitive_info(&text()));
            self.push(FrameDirection::Err, text.len(), text);
        }
    }

    /// Licznik przekroczeń czasu polla (zawsze — bez alokacji) i wpis `EVENT`.
    pub fn poll_timeout(&self, generation: u64) {
        if self.is_enabled() {
            self.with_ring(|ring| ring.stats.timeouts += 1);
            self.event(|| format!("poll timeout (session {generation})"));
        }
    }

    /// Próba ponownego połączenia (licznik i wpis `EVENT`).
    pub fn reconnect(&self, attempt: u32, generation: u64) {
        if self.is_enabled() {
            self.with_ring(|ring| ring.stats.reconnects += 1);
            self.event(|| format!("reconnect attempt #{attempt} (session {generation})"));
        }
    }

    fn with_ring<R>(&self, f: impl FnOnce(&mut Ring) -> R) -> R {
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut ring)
    }

    fn push(&self, direction: FrameDirection, len: usize, text: String) {
        self.shared.renders.fetch_add(1, Ordering::Relaxed);
        let (start, start_utc) = self.shared.epoch();
        let since_start = start.elapsed();
        let utc = start_utc
            .checked_add(
                jiff::SignedDuration::try_from(since_start).unwrap_or(jiff::SignedDuration::ZERO),
            )
            .unwrap_or(start_utc);
        self.with_ring(|ring| {
            if ring.entries.len() >= FRAME_LOG_CAPACITY {
                ring.entries.pop_front();
                ring.stats.dropped += 1;
            }
            match direction {
                FrameDirection::Tx => ring.stats.tx += 1,
                FrameDirection::Rx => ring.stats.rx += 1,
                FrameDirection::Err => ring.stats.err += 1,
                FrameDirection::Event => ring.stats.event += 1,
            }
            if len > MAX_FRAME_BYTES && matches!(direction, FrameDirection::Tx | FrameDirection::Rx)
            {
                ring.stats.truncated += 1;
            }
            ring.entries.push_back(FrameEntry {
                since_start,
                utc,
                direction,
                len,
                text,
            });
        });
        self.shared.bump();
    }

    fn snapshot(&self) -> RigFrames {
        self.with_ring(|ring| RigFrames {
            rig_id: self.rig_id.clone(),
            entries: ring.entries.iter().cloned().collect(),
            stats: ring.stats,
        })
    }

    fn clear(&self) {
        self.with_ring(|ring| *ring = Ring::default());
    }
}

/// Uchwyt przekazywany backendowi: bufor radia + sposób prezentacji bajtów.
#[derive(Debug, Clone)]
pub struct FrameTap {
    log: Arc<FrameLog>,
    encoding: FrameEncoding,
}

impl FrameTap {
    #[must_use]
    pub fn new(log: Arc<FrameLog>) -> Self {
        Self {
            log,
            encoding: FrameEncoding::Text,
        }
    }

    /// Ten sam bufor z innym sposobem prezentacji (deklaruje backend).
    #[must_use]
    pub fn with_encoding(&self, encoding: FrameEncoding) -> Self {
        Self {
            log: Arc::clone(&self.log),
            encoding,
        }
    }

    #[must_use]
    pub fn encoding(&self) -> FrameEncoding {
        self.encoding
    }

    /// Rejestruje ramkę. Przy wyłączonej rejestracji: jedno odczytanie flagi, nic więcej.
    #[inline]
    pub fn record(&self, direction: FrameDirection, bytes: &[u8]) {
        if !self.log.is_enabled() {
            return;
        }
        self.record_enabled(direction, bytes);
    }

    #[cold]
    fn record_enabled(&self, direction: FrameDirection, bytes: &[u8]) {
        let text = redact_kns_login(render(bytes, self.encoding));
        self.log.push(direction, bytes.len(), text);
    }

    /// Ramka tekstowa podzielona na linie (Flex, Hamlib): każda niepusta linia osobno.
    pub fn record_lines(&self, direction: FrameDirection, bytes: &[u8]) {
        if !self.log.is_enabled() {
            return;
        }
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if line.iter().any(|b| !b.is_ascii_whitespace()) {
                self.record_enabled(direction, line);
            }
        }
    }

    /// W miejscu ramki z danymi poufnymi rejestruje stały zastępnik (np. logowanie KNS).
    pub fn record_redacted(&self, direction: FrameDirection, len: usize, placeholder: &str) {
        if self.log.is_enabled() {
            self.log.push(direction, len, placeholder.to_string());
        }
    }

    /// Ramka binarna protokołu tekstowego (np. strumień audio/IQ TCI): tylko długość.
    pub fn record_binary_len(&self, direction: FrameDirection, len: usize) {
        if self.log.is_enabled() {
            self.log.push(direction, len, format!("[binary {len} B]"));
        }
    }

    /// Zredagowany błąd transportu (`ERR`).
    pub fn record_error(&self, detail: impl FnOnce() -> String) {
        self.log.error(detail);
    }
}

/// Prezentacja bajtów ramki z przycięciem do [`MAX_FRAME_BYTES`].
#[must_use]
pub fn render(bytes: &[u8], encoding: FrameEncoding) -> String {
    let kept = match encoding {
        // Parzysta liczba bajtów: nie rozcinamy znaku UTF-16.
        FrameEncoding::Utf16Le => &bytes[..bytes.len().min(MAX_FRAME_BYTES) & !1],
        FrameEncoding::Text | FrameEncoding::Binary => &bytes[..bytes.len().min(MAX_FRAME_BYTES)],
    };
    let mut out = String::with_capacity(kept.len() * 3);
    match encoding {
        FrameEncoding::Binary => {
            for (i, b) in kept.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                let _ = write!(out, "{b:02X}");
            }
        }
        FrameEncoding::Text => {
            for &b in kept {
                push_escaped(&mut out, char::from(b), b.is_ascii());
            }
        }
        FrameEncoding::Utf16Le => {
            let units = kept
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair));
            for ch in char::decode_utf16(units) {
                match ch {
                    Ok(c) => push_escaped(&mut out, c, true),
                    Err(_) => out.push('\u{FFFD}'),
                }
            }
        }
    }
    let rest = bytes.len() - kept.len();
    if rest > 0 {
        let _ = write!(out, "…(+{rest} B)");
    }
    out
}

fn push_escaped(out: &mut String, c: char, ascii_or_decoded: bool) {
    match c {
        '\r' => out.push_str("\\r"),
        '\n' => out.push_str("\\n"),
        '\t' => out.push_str("\\t"),
        '\\' => out.push_str("\\\\"),
        c if c.is_control() || (!ascii_or_decoded) => {
            let _ = write!(out, "\\x{:02X}", u32::from(c));
        }
        c => out.push(c),
    }
}

/// Ramka logowania KNS `##ID<konto><hasło>;` (dowolna wielkość liter, więcej niż jeden
/// znak argumentu) → [`KNS_ID_REDACTED`]. Odpowiedzi `##ID0;`/`##ID1;` zostają.
///
/// Argument kończy `;` albo koniec linii (komunikat błędu bez `;`). `10B.1a` (`C-01`): krótka
/// odpowiedź (`##ID0;`) nie przerywa skanowania — każde kolejne `##ID…` w tekście (ramka,
/// komunikat błędu, cały raport) jest sprawdzane; pętla bez rekursji.
#[must_use]
pub fn redact_kns_login(text: String) -> String {
    // `to_ascii_uppercase` nie zmienia długości bajtowej, więc indeksy są wspólne.
    let upper = text.to_ascii_uppercase();
    if !upper.contains("##ID") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(found) = upper[pos..].find("##ID") {
        let start = pos + found;
        let arg_start = start + 4;
        let end = upper[arg_start..]
            .find([';', '\n'])
            .map_or(text.len(), |i| {
                let at = arg_start + i;
                if upper.as_bytes()[at] == b';' {
                    at + 1
                } else {
                    at
                }
            });
        let argument = text[arg_start..end].trim_end_matches(';').trim_end();
        if argument.chars().count() <= 1 {
            out.push_str(&text[pos..end]);
        } else {
            out.push_str(&text[pos..start]);
            out.push_str(KNS_ID_REDACTED);
        }
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Rejestr buforów wszystkich radiów stacji. Żyje w stanie aplikacji i jest przekazywany
/// do każdego uruchomienia [`CatRuntime`](crate::cat::runtime::CatRuntime), więc bufor
/// przetrwa reconnect i restart usługi (O4); czyszczony tylko przez [`Self::clear`].
#[derive(Debug, Clone, Default)]
pub struct FrameLogRegistry {
    shared: Arc<Shared>,
    logs: Arc<Mutex<BTreeMap<RigId, Arc<FrameLog>>>>,
    /// Hosty sieciowe niewidoczne według O8 ze wszystkich konfiguracji użytych z tym rejestrem
    /// (`10B.1a`, `C-03`): bufor przeżywa zmianę konfiguracji (O4), więc raport redaguje też
    /// nazwy, których w bieżącej konfiguracji już nie ma.
    hidden_hosts: Arc<Mutex<BTreeSet<String>>>,
}

impl FrameLogRegistry {
    /// Bufor radia (tworzony przy pierwszym użyciu, potem zawsze ten sam).
    #[must_use]
    pub fn log_for(&self, rig_id: &RigId) -> Arc<FrameLog> {
        let mut logs = self.logs.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            logs.entry(rig_id.clone()).or_insert_with(|| {
                Arc::new(FrameLog::new(rig_id.clone(), Arc::clone(&self.shared)))
            }),
        )
    }

    /// Zapamiętuje hosty do redakcji raportu (`C-03`); puste wpisy są pomijane.
    pub fn remember_hidden_hosts(&self, hosts: impl IntoIterator<Item = String>) {
        let mut known = self
            .hidden_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        known.extend(hosts.into_iter().filter(|h| !h.is_empty()));
    }

    /// Włącza / wstrzymuje rejestrację (bufor zostaje).
    pub fn set_enabled(&self, enabled: bool) {
        if enabled {
            let _ = self.shared.epoch();
        }
        self.shared.enabled.store(enabled, Ordering::Relaxed);
        self.shared.bump();
    }

    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Relaxed)
    }

    /// Opróżnia bufory wszystkich radiów (liczniki od zera, nowy początek rejestracji).
    pub fn clear(&self) {
        let logs: Vec<Arc<FrameLog>> = self
            .logs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for log in logs {
            log.clear();
        }
        *self
            .shared
            .epoch
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        if self.is_enabled() {
            let _ = self.shared.epoch();
        }
        self.shared.bump();
    }

    /// Licznik zmian (wpis, czyszczenie, przełącznik) — GUI kopiuje migawkę tylko po zmianie.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::Acquire)
    }

    /// Liczba renderów treści ramek (diagnostyka „zero kosztu”).
    #[must_use]
    pub fn renders(&self) -> u64 {
        self.shared.renders.load(Ordering::Relaxed)
    }

    /// Kopia wszystkich buforów.
    #[must_use]
    pub fn snapshot(&self) -> FrameLogSnapshot {
        let generation = self.generation();
        let logs: Vec<Arc<FrameLog>> = self
            .logs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        let started_utc = self
            .shared
            .epoch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map(|(_, utc)| utc);
        FrameLogSnapshot {
            generation,
            enabled: self.is_enabled(),
            started_utc,
            rigs: logs.iter().map(|log| log.snapshot()).collect(),
            hidden_hosts: self
                .hidden_hosts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .cloned()
                .collect(),
        }
    }
}

#[cfg(test)]
#[path = "frame_log_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "frame_log_capture_tests.rs"]
mod capture_tests;
