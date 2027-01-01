// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Klucz CW działający w tle: K1EL WinKeyer, linia DTR/RTS portu szeregowego, polecenie
//! `send_morse` demona rigctld (Hamlib) albo enkoder CW radia SDR przez aktywne połączenie
//! CAT (TCI `cw_macros`, FlexRadio SmartSDR `cwx`), zawsze przez arbiter TX.
//!
//! Każdy rodzaj klucza to zadanie tokio, które przyjmuje polecenia [`CwCommand`]
//! i zgłasza zdarzenia [`CwEvent`]. Postęp nadawania jest liczony w znakach tekstu
//! przekazanego w [`CwCommand::Send`], więc terminal CW może pokazać, co już poszło
//! w eter. Zamknięcie uchwytu kończy zadanie i zawsze zwalnia klucz.

use crate::cat::config::{CatStationConfig, RigBackendConfig, RigConfig};
use crate::cat::hub::{RigHubError, RigHubSnapshot};
use crate::cat::morse::{self, KeyingClock};
use crate::cat::rig::RigCommand;
use crate::cat::routing::RigId;
use crate::cat::runtime::{CatRuntime, CatRuntimeError};
use crate::cat::tx_arbiter::TxArbiterError;
use crate::cat::winkeyer::{WinkeyerByte, WinkeyerProtocol};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc};

/// Najwięcej tekstów czekających w kanale klucza (STAGE-V141 #4). Pełny kanał odrzuca nowy
/// tekst bez blokowania wywołującego; przerwanie i prędkość nie zajmują miejsca w kanale.
pub const CW_TEXT_CAPACITY: usize = 32;
/// Najwięcej znaków przyjętych przez klucz i jeszcze nienadanych (kanał i bufor zadania
/// razem). Przy 24 WPM to kilka minut nadawania; makra wysyłane seriami nie powiększają
/// pamięci bez końca.
pub const MAX_PENDING_CHARS: usize = 1024;

/// Czas na odpowiedź WinKeyera po `Host Open` (bajt wersji firmware).
const WINKEYER_OPEN_TIMEOUT: Duration = Duration::from_secs(2);
/// Tyle po wysłaniu nowego tekstu WinKeyer może jeszcze odsyłać stan „wolny” poprzedniego:
/// 16 znaków i odpowiedź przy 1200 Bd razem z opóźnieniem portu USB.
const WINKEYER_LATE_STATUS: Duration = Duration::from_millis(500);
/// Brak jakiejkolwiek odpowiedzi WinKeyera przy niepustym buforze przez ten czas = awaria.
const WINKEYER_STALL_TIMEOUT: Duration = Duration::from_secs(10);

pub use crate::core::cw_keyer_settings::{
    CwKeyerKind, CwKeyerSettings, MAX_PTT_LEAD_MS, MAX_PTT_TAIL_MS,
};

/// Polecenie dla klucza.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwCommand {
    Send(String),
    /// Natychmiastowe przerwanie: bufor klucza jest czyszczony, klucz zwolniony.
    Abort,
    SetSpeed(u8),
}

/// Zdarzenie zgłaszane przez klucz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwEvent {
    /// Klucz gotowy; opis (np. wersja firmware WinKeyera).
    Ready(String),
    /// Nadano kolejne `n` znaków tekstu z [`CwCommand::Send`].
    Sent(usize),
    /// Bufor pusty, klucz zwolniony.
    Idle,
    Error(CwKeyerError),
    /// Klucz przerwał nadawanie po tym limicie czasu ([`CwKeyerHandle::set_limit`]).
    LimitReached(Duration),
    /// Zadanie klucza zakończyło się (po zamknięciu uchwytu albo błędzie połączenia).
    Closed,
}

/// Błąd klucza.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwKeyerError {
    /// Nie udało się otworzyć portu.
    Open { port: String, detail: String },
    /// WinKeyer nie odpowiedział na `Host Open`.
    NoAnswer,
    /// WinKeyer przestał odpowiadać w trakcie nadawania.
    Stalled,
    /// Błąd odczytu lub zapisu.
    Io(String),
    /// rigctld odrzucił polecenie (`RPRT <kod>`).
    Rejected(i32),
    /// Arbiter TX nie pozwolił nadać tekstu (inne radio nadaje, trwa żądanie albo stan TX
    /// jest nieznany).
    TxRefused(String),
    /// Tekst razem z tym, co jeszcze czeka, trwałby dłużej, niż program pozwala nadawać.
    TooLong,
    /// Brak połączonego radia wymaganego rodzaju jako aktywnego celu CAT.
    NoCatRig,
}

impl std::fmt::Display for CwKeyerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open { port, detail } => write!(f, "{port}: {detail}"),
            Self::NoAnswer => write!(f, "no answer to Host Open"),
            Self::Stalled => write!(f, "the keyer stopped answering"),
            Self::Io(detail) => write!(f, "{detail}"),
            Self::Rejected(code) => write!(f, "RPRT {code}"),
            Self::TxRefused(detail) => write!(f, "TX refused by the arbiter: {detail}"),
            Self::TooLong => write!(f, "the text is longer than the allowed keying time"),
            Self::NoCatRig => write!(
                f,
                "no connected radio of this kind is the active CAT target"
            ),
        }
    }
}

impl std::error::Error for CwKeyerError {}

/// Dlaczego klucz nie przyjął polecenia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CwSendError {
    /// Kolejka tekstu jest pełna ([`CW_TEXT_CAPACITY`] tekstów albo
    /// [`MAX_PENDING_CHARS`] znaków); tekst odrzucono, nic nie zostało nadane.
    Full,
    /// Zadanie klucza już się zakończyło.
    Closed,
}

/// Sygnały, które omijają kolejkę tekstu. Przerwanie musi dotrzeć do zadania klucza
/// natychmiast, nawet gdy kanał tekstu jest w całości zapełniony (STAGE-V141 #4).
struct CwControl {
    /// Numer przerwania: każde `Abort` go zwiększa. Tekst wstawiony do kanału przed
    /// przerwaniem (z mniejszym numerem) jest odrzucany bez nadawania.
    abort_epoch: AtomicU64,
    /// Ostatnia żądana prędkość (0 = bez zmiany); wygrywa najnowsza wartość.
    speed: AtomicU8,
    /// Uchwyt został zamknięty: zadanie kończy się bez nadawania zaległego tekstu.
    closed: AtomicBool,
    /// Numer ostatniego tekstu wysłanego do klucza.
    sent: AtomicU64,
    /// Numer ostatniego tekstu, który zadanie klucza podjęło albo odrzuciło.
    taken: AtomicU64,
    /// Tempo, którym urządzenie na pewno nadaje najwolniej: ostatnie potwierdzone albo
    /// wolniejsze, o które program je poprosił.
    paced: AtomicU8,
    wake: Notify,
    /// Limit czasu nadawania kluczem, który nie nadaje przez polecenia CAT programu.
    limit: Mutex<KeyingLimit>,
}

/// Limit czasu nadawania bez przerwy: od pierwszego tekstu do [`CwEvent::Idle`].
#[derive(Default)]
struct KeyingLimit {
    limit: Option<Duration>,
    /// Zadanie, które przerwie trwające nadawanie; `None`, gdy klucz nie nadaje.
    alarm: Option<tokio::task::AbortHandle>,
    /// Nadawanie przerwane przez limit, o którym okno jeszcze nie wie, i numer ostatniego
    /// tekstu, którego dotyczy.
    reached: Option<(Duration, u64)>,
}

impl CwControl {
    fn limit(&self) -> MutexGuard<'_, KeyingLimit> {
        self.limit.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Klucz dostaje tekst: czas liczy się od pierwszego tekstu nadawania.
    fn keying_starts(self: &Arc<Self>) {
        let mut state = self.limit();
        let Some(limit) = state.limit.filter(|_| state.alarm.is_none()) else {
            return;
        };
        let control = Arc::clone(self);
        let alarm = tokio::spawn(async move {
            tokio::time::sleep(limit).await;
            {
                let mut state = control.limit();
                state.alarm = None;
                // Pod tą samą blokadą tekst dostaje numer: nowy jest albo przerwany, albo nie.
                state.reached = Some((limit, control.sent.load(Ordering::Acquire)));
                control.abort_epoch.fetch_add(1, Ordering::AcqRel);
            }
            control.signal();
        });
        state.alarm = Some(alarm.abort_handle());
    }

    fn keying_ends(&self) {
        if let Some(alarm) = self.limit().alarm.take() {
            alarm.abort();
        }
    }

    fn signal(&self) {
        self.wake.notify_one();
    }
}

/// Tekst w kanale klucza razem z numerem przerwania z chwili wysłania i własnym numerem.
struct QueuedText {
    epoch: u64,
    number: u64,
    text: String,
}

/// Sygnał spoza kolejki tekstu.
enum Signal {
    /// Uchwyt zamknięty: zadanie kończy się.
    Closed,
    /// Przerwanie albo zmiana prędkości.
    Command(CwCommand),
}

impl Signal {
    fn into_command(self) -> Option<CwCommand> {
        match self {
            Self::Closed => None,
            Self::Command(command) => Some(command),
        }
    }
}

/// Odbiór poleceń przez zadanie klucza: przerwanie, zamknięcie i prędkość mają
/// pierwszeństwo przed tekstem czekającym w kanale.
struct CwCommands {
    texts: mpsc::Receiver<QueuedText>,
    control: Arc<CwControl>,
    seen_epoch: u64,
    /// Pierwszy aktualny tekst odebrany przy usuwaniu zaległych (kanał nie ma `peek`).
    carry: Option<QueuedText>,
}

impl CwCommands {
    /// Zamknięcie, przerwanie albo zmiana prędkości, jeśli czekają.
    fn priority(&mut self) -> Option<Signal> {
        if self.control.closed.load(Ordering::Acquire) {
            return Some(Signal::Closed);
        }
        let epoch = self.control.abort_epoch.load(Ordering::Acquire);
        if epoch != self.seen_epoch {
            self.seen_epoch = epoch;
            self.discard_stale();
            return Some(Signal::Command(CwCommand::Abort));
        }
        match self.control.speed.swap(0, Ordering::AcqRel) {
            0 => None,
            wpm => Some(Signal::Command(CwCommand::SetSpeed(wpm))),
        }
    }

    /// Usuwa z kanału tekst sprzed bieżącego przerwania. Kanał ma jednego nadawcę, więc
    /// numery przerwań rosną w kolejności tekstów: pierwszy aktualny kończy czyszczenie.
    fn discard_stale(&mut self) {
        let epoch = self.seen_epoch;
        if self
            .carry
            .as_ref()
            .is_some_and(|queued| queued.epoch < epoch)
            && let Some(queued) = self.carry.take()
        {
            self.control.taken.store(queued.number, Ordering::Release);
        }
        if self.carry.is_some() {
            return;
        }
        while let Ok(queued) = self.texts.try_recv() {
            if queued.epoch >= epoch {
                self.carry = Some(queued);
                break;
            }
            self.control.taken.store(queued.number, Ordering::Release);
        }
    }

    /// Tekst, jeśli nie został unieważniony przez późniejsze przerwanie.
    fn current(&self, queued: QueuedText) -> Option<CwCommand> {
        self.control.taken.store(queued.number, Ordering::Release);
        (queued.epoch >= self.control.abort_epoch.load(Ordering::Acquire))
            .then_some(CwCommand::Send(queued.text))
    }

    /// Następne polecenie; `None`, gdy uchwyt został zamknięty.
    async fn recv(&mut self) -> Option<CwCommand> {
        let command = self.next().await;
        if matches!(command, Some(CwCommand::Send(_))) {
            self.control.keying_starts();
        }
        command
    }

    async fn next(&mut self) -> Option<CwCommand> {
        loop {
            if let Some(signal) = self.priority() {
                return signal.into_command();
            }
            if let Some(queued) = self.carry.take() {
                if let Some(command) = self.current(queued) {
                    return Some(command);
                }
                continue;
            }
            tokio::select! {
                biased;
                () = self.control.wake.notified() => {}
                queued = self.texts.recv() => match queued {
                    Some(queued) => {
                        if let Some(command) = self.current(queued) {
                            return Some(command);
                        }
                    }
                    // Nadawca zniknął: jeszcze raz sprawdź sygnały, potem koniec.
                    None => return self.priority().and_then(Signal::into_command),
                },
            }
        }
    }

    /// Czeka na przerwanie albo zamknięcie, nie zużywając go: następne [`Self::recv`] je zwróci.
    async fn interrupted(&self) {
        while self.control.abort_epoch.load(Ordering::Acquire) == self.seen_epoch
            && !self.control.closed.load(Ordering::Acquire)
        {
            self.control.wake.notified().await;
        }
    }

    /// Polecenie gotowe od razu (bez czekania; używane w testach kolejki).
    #[cfg(test)]
    fn try_recv(&mut self) -> Option<CwCommand> {
        loop {
            if let Some(signal) = self.priority() {
                return signal.into_command();
            }
            let queued = match self.carry.take() {
                Some(queued) => queued,
                None => self.texts.try_recv().ok()?,
            };
            if let Some(command) = self.current(queued) {
                return Some(command);
            }
        }
    }
}

/// Uchwyt działającego klucza. Upuszczenie uchwytu zamyka klucz bez nadawania tekstu,
/// który jeszcze czekał w kolejce.
pub struct CwKeyerHandle {
    texts: mpsc::Sender<QueuedText>,
    control: Arc<CwControl>,
    /// Teksty przyjęte i jeszcze nienadane (według zdarzeń z [`Self::drain_events`]): numer
    /// i liczba znaków.
    waiting: RefCell<VecDeque<(u64, usize)>>,
    /// Numer ostatniego tekstu, którego koniec klucz zgłosił.
    ended: Cell<u64>,
    events: std::sync::mpsc::Receiver<CwReport>,
}

/// Zdarzenie i numer ostatniego tekstu, który zadanie klucza podjęło albo odrzuciło do tej
/// chwili. Koniec, błąd i przerwanie dotyczą tylko tekstów do tego numeru.
struct CwReport {
    text: u64,
    event: CwEvent,
}

impl CwKeyerHandle {
    /// Wysyła polecenie; `false`, gdy klucz go nie przyjął (zob. [`Self::try_send`]).
    pub fn send(&self, command: CwCommand) -> bool {
        self.try_send(command).is_ok()
    }

    /// Wysyła polecenie bez blokowania.
    ///
    /// `Abort` ma bezwzględne pierwszeństwo: nie zajmuje miejsca w kanale, dociera do
    /// zadania przed każdym czekającym tekstem i unieważnia cały tekst wysłany przed nim.
    /// `SetSpeed` też omija kanał (wygrywa najnowsza prędkość). Tekst przy pełnej kolejce
    /// jest odrzucany z [`CwSendError::Full`].
    pub fn try_send(&self, command: CwCommand) -> Result<(), CwSendError> {
        if self.texts.is_closed() {
            return Err(CwSendError::Closed);
        }
        match command {
            CwCommand::Abort => {
                self.control.abort_epoch.fetch_add(1, Ordering::AcqRel);
                self.waiting.borrow_mut().clear();
                self.control.signal();
                Ok(())
            }
            CwCommand::SetSpeed(wpm) => {
                let wpm = wpm.max(1);
                self.control.paced.fetch_min(wpm, Ordering::AcqRel);
                self.control.speed.store(wpm, Ordering::Release);
                self.control.signal();
                Ok(())
            }
            CwCommand::Send(text) => {
                let count = text.chars().count();
                if self.pending_chars().saturating_add(count) > MAX_PENDING_CHARS {
                    return Err(CwSendError::Full);
                }
                let _numbering = self.control.limit();
                let epoch = self.control.abort_epoch.load(Ordering::Acquire);
                let number = self.control.sent.load(Ordering::Acquire) + 1;
                match self.texts.try_send(QueuedText {
                    epoch,
                    number,
                    text,
                }) {
                    Ok(()) => {
                        self.control.sent.store(number, Ordering::Release);
                        self.waiting.borrow_mut().push_back((number, count));
                        Ok(())
                    }
                    Err(mpsc::error::TrySendError::Full(_)) => Err(CwSendError::Full),
                    Err(mpsc::error::TrySendError::Closed(_)) => Err(CwSendError::Closed),
                }
            }
        }
    }

    /// Ustawia limit czasu nadawania bez przerwy. Po nim klucz sam przerywa nadawanie i zgłasza
    /// [`CwEvent::LimitReached`].
    ///
    /// Dla kluczy, które nadają poza poleceniami CAT programu. Tekst przez TCI i SmartSDR
    /// zatrzymuje usługa radia.
    pub fn set_limit(&self, limit: Duration) {
        self.control.limit().limit = Some(limit);
    }

    /// Czy klucz może jeszcze nadawać przyjęty tekst (według zdarzeń z [`Self::drain_events`]).
    pub fn is_keying(&self) -> bool {
        self.control.sent.load(Ordering::Acquire) > self.ended.get()
    }

    /// Czy klucz przyjmie teraz tekst o tylu znakach.
    pub fn has_room(&self, chars: usize) -> bool {
        self.texts.capacity() > 0 && self.pending_chars().saturating_add(chars) <= MAX_PENDING_CHARS
    }

    /// Tempo, według którego trzeba liczyć czas nowego tekstu: urządzenie mogło nie przyjąć
    /// szybszego.
    pub fn pace(&self) -> u8 {
        self.control.paced.load(Ordering::Acquire)
    }

    /// Znaki przyjęte przez klucz i jeszcze nienadane.
    pub fn pending_chars(&self) -> usize {
        self.waiting.borrow().iter().map(|(_, count)| count).sum()
    }

    /// Zdarzenia zebrane od ostatniego wywołania.
    ///
    /// Każde dotyczy tekstów, które zadanie klucza znało, gdy je zgłosiło. [`CwEvent::Idle`]
    /// starszego tekstu, po którym czeka już następny, nie jest końcem nadawania i nie wychodzi.
    pub fn drain_events(&self) -> Vec<CwEvent> {
        let mut reports: Vec<CwReport> = self.events.try_iter().collect();
        if let Some((limit, text)) = self.control.limit().reached.take() {
            let event = CwEvent::LimitReached(limit);
            reports.insert(0, CwReport { text, event });
        }
        let last = self.control.sent.load(Ordering::Acquire);
        let mut waiting = self.waiting.borrow_mut();
        let mut events = Vec::with_capacity(reports.len());
        for CwReport { text, event } in reports {
            match event {
                CwEvent::Sent(count) => {
                    let sent = take_sent(&mut waiting, text, count);
                    if sent > 0 {
                        events.push(CwEvent::Sent(sent));
                    }
                    continue;
                }
                CwEvent::Idle | CwEvent::Error(_) | CwEvent::LimitReached(_) => {
                    waiting.retain(|(number, _)| *number > text);
                }
                CwEvent::Closed => waiting.clear(),
                CwEvent::Ready(_) => {}
            }
            if matches!(event, CwEvent::Idle | CwEvent::Closed) {
                self.ended.set(self.ended.get().max(text));
            }
            if event != CwEvent::Idle || text >= last {
                events.push(event);
            }
        }
        events
    }

    /// Zamyka klucz przy wyjściu z programu: zamyka kolejkę poleceń (co przerywa każde
    /// opóźnienie nadawania i porzuca zaległy tekst) i czeka (najwyżej `timeout`) na
    /// [`CwEvent::Closed`], czyli na zwolnienie klucza i PTT przez zadanie. Zwraca `true`,
    /// gdy zamknięcie zostało potwierdzone i klucz nie zgłosił błędu.
    ///
    /// Funkcja blokuje bieżący wątek; nie wolno jej wołać z wątku roboczego tokio.
    pub fn shutdown(self, timeout: Duration) -> bool {
        self.close();
        let deadline = std::time::Instant::now() + timeout;
        let mut clean = true;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.events.recv_timeout(left).map(|report| report.event) {
                Ok(CwEvent::Closed) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return clean;
                }
                Ok(CwEvent::Error(_)) => clean = false,
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return false,
            }
        }
    }

    /// Każe zadaniu klucza przerwać nadawanie i się skończyć. Nie czeka na to.
    pub fn close(&self) {
        self.control.closed.store(true, Ordering::Release);
        self.control.signal();
    }
}

impl Drop for CwKeyerHandle {
    fn drop(&mut self) {
        self.close();
    }
}

/// Odlicza `count` nadanych znaków od najstarszych tekstów do numeru `text` i zwraca, ile
/// z nich jeszcze czekało. Znaki przerwanego tekstu nie liczą się następnemu.
fn take_sent(waiting: &mut VecDeque<(u64, usize)>, text: u64, count: usize) -> usize {
    let mut left = count;
    while left > 0
        && let Some((_, chars)) = waiting.front_mut().filter(|(number, _)| *number <= text)
    {
        let sent = left.min(*chars);
        left -= sent;
        *chars -= sent;
        if *chars == 0 {
            waiting.pop_front();
        }
    }
    count - left
}

/// Zdarzenia zadania klucza. Koniec nadawania zatrzymuje też liczenie limitu czasu.
struct EventSink {
    events: std::sync::mpsc::Sender<CwReport>,
    control: Arc<CwControl>,
}

impl EventSink {
    fn send(&self, event: CwEvent) -> Result<(), std::sync::mpsc::SendError<CwReport>> {
        if matches!(event, CwEvent::Idle | CwEvent::Closed) {
            self.control.keying_ends();
        }
        let text = self.control.taken.load(Ordering::Acquire);
        self.events.send(CwReport { text, event })
    }
}

fn channels(wpm: u8) -> (CwKeyerHandle, CwCommands, EventSink) {
    let (text_tx, text_rx) = mpsc::channel(CW_TEXT_CAPACITY);
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let control = Arc::new(CwControl {
        abort_epoch: AtomicU64::new(0),
        speed: AtomicU8::new(0),
        closed: AtomicBool::new(false),
        sent: AtomicU64::new(0),
        taken: AtomicU64::new(0),
        paced: AtomicU8::new(wpm),
        wake: Notify::new(),
        limit: Mutex::default(),
    });
    let handle = CwKeyerHandle {
        texts: text_tx,
        control: Arc::clone(&control),
        waiting: RefCell::default(),
        ended: Cell::new(0),
        events: ev_rx,
    };
    let commands = CwCommands {
        texts: text_rx,
        control: Arc::clone(&control),
        seen_epoch: 0,
        carry: None,
    };
    let sink = EventSink {
        events: ev_tx,
        control,
    };
    (handle, commands, sink)
}

// ---------------------------------------------------------------------------------------------
// Tekst → bajty WinKeyera ze śledzeniem znaków źródłowych
// ---------------------------------------------------------------------------------------------

/// Bajty dla WinKeyera wraz z liczbą znaków tekstu źródłowego, którą każdy z nich
/// „pokrywa”. Znaki odrzucone (bez odpowiednika w WinKeyerze) doliczają się do
/// następnego bajtu, a na końcu tekstu — do ostatniego. `leftover` to znaki, którym
/// nie odpowiada żaden bajt (tekst bez znaków do nadania).
fn encode_with_spans(text: &str) -> (Vec<(u8, usize)>, usize) {
    let mut out: Vec<(u8, usize)> = Vec::new();
    let mut pending = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        if c == '<'
            && let Some(rel_end) = text[idx..].find('>')
        {
            let token = &text[idx..=idx + rel_end];
            let encoded = WinkeyerProtocol::encode_text(token);
            if encoded.len() == 1 {
                let span = token.chars().count();
                for _ in 1..span {
                    chars.next();
                }
                out.push((encoded[0], pending + span));
                pending = 0;
                continue;
            }
        }
        let mut buf = [0u8; 4];
        let encoded = WinkeyerProtocol::encode_text(c.encode_utf8(&mut buf));
        match encoded.first() {
            Some(&b) => {
                out.push((b, pending + 1));
                pending = 0;
            }
            None => pending += 1,
        }
    }
    match out.last_mut() {
        Some(last) => {
            last.1 += pending;
            (out, 0)
        }
        None => (out, pending),
    }
}

// ---------------------------------------------------------------------------------------------
// WinKeyer
// ---------------------------------------------------------------------------------------------

/// Otwiera WinKeyera na porcie szeregowym (1200 Bd, 8N2) i uruchamia jego zadanie.
pub fn open_winkeyer(settings: &CwKeyerSettings) -> Result<CwKeyerHandle, CwKeyerError> {
    use tokio_serial::SerialPortBuilderExt;
    let stream = tokio_serial::new(&settings.port, 1200)
        .data_bits(tokio_serial::DataBits::Eight)
        .stop_bits(tokio_serial::StopBits::Two)
        .parity(tokio_serial::Parity::None)
        .flow_control(tokio_serial::FlowControl::None)
        .open_native_async()
        .map_err(|e| CwKeyerError::Open {
            port: settings.port.clone(),
            detail: e.to_string(),
        })?;
    Ok(spawn_winkeyer(stream, settings.clone()))
}

/// Uruchamia zadanie WinKeyera na dowolnym strumieniu (port szeregowy albo, w testach,
/// wirtualny port w pamięci).
pub fn spawn_winkeyer<S>(stream: S, settings: CwKeyerSettings) -> CwKeyerHandle
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (handle, cmd_rx, ev_tx) = channels(settings.wpm);
    tokio::spawn(async move {
        if let Err(e) = run_winkeyer(stream, settings, cmd_rx, &ev_tx).await {
            let _ = ev_tx.send(CwEvent::Error(e));
        }
        let _ = ev_tx.send(CwEvent::Closed);
    });
    handle
}

async fn write_all<S: AsyncWrite + Unpin>(
    stream: &mut S,
    bytes: &[u8],
) -> Result<(), CwKeyerError> {
    stream
        .write_all(bytes)
        .await
        .map_err(|e| CwKeyerError::Io(e.to_string()))?;
    stream
        .flush()
        .await
        .map_err(|e| CwKeyerError::Io(e.to_string()))
}

/// Odbiera numer wersji po Host Open i ustawia tryb, prędkość i sidetone.
async fn initialise_winkeyer<S>(
    stream: &mut S,
    settings: &CwKeyerSettings,
) -> Result<u8, CwKeyerError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut first = [0u8; 1];
    let version = match tokio::time::timeout(WINKEYER_OPEN_TIMEOUT, stream.read(&mut first)).await {
        Ok(Ok(1)) => first[0],
        Ok(Ok(_)) | Err(_) => return Err(CwKeyerError::NoAnswer),
        Ok(Err(e)) => return Err(CwKeyerError::Io(e.to_string())),
    };
    // Po Host Open WinKeyer (WK2 i WK3) pracuje w trybie zgodności WK1, więc sidetone
    // ustawia się z tabeli WK1/WK2.
    write_all(stream, &WinkeyerProtocol::set_mode_serial_echo()).await?;
    write_all(stream, &WinkeyerProtocol::set_speed(settings.wpm)).await?;
    write_all(
        stream,
        &WinkeyerProtocol::set_sidetone(settings.sidetone_hz, false),
    )
    .await?;
    write_all(
        stream,
        &WinkeyerProtocol::set_pin_config(settings.line_ptt, settings.sidetone_hz > 0),
    )
    .await?;
    write_all(
        stream,
        &WinkeyerProtocol::set_ptt_timing(settings.ptt_lead_ms, settings.ptt_tail_ms),
    )
    .await?;
    Ok(version)
}

async fn run_winkeyer<S>(
    mut stream: S,
    settings: CwKeyerSettings,
    mut commands: CwCommands,
    events: &EventSink,
) -> Result<(), CwKeyerError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Host Open: WinKeyer odsyła numer wersji firmware; dopiero potem przyjmuje polecenia.
    write_all(&mut stream, &WinkeyerProtocol::host_open()).await?;
    // Inicjalizacja, która się nie powiodła, kończy się Host Close: WinKeyer nie zostaje
    // w trybie hosta po odłączeniu programu (H-05).
    let version = match initialise_winkeyer(&mut stream, &settings).await {
        Ok(version) => version,
        Err(e) => {
            let _ = write_all(&mut stream, &WinkeyerProtocol::host_close()).await;
            return Err(e);
        }
    };
    let _ = events.send(CwEvent::Ready(format!("WinKeyer v{version}")));

    // Każdy bajt: ile znaków tekstu pokrywa i z którego tekstu pochodzi.
    let mut queued: VecDeque<(u8, usize, u64)> = VecDeque::new();
    let mut in_flight: VecDeque<(usize, u64)> = VecDeque::new();
    let mut newest = 0u64;
    // Kiedy wyszedł pierwszy bajt najnowszego tekstu, na który nie ma jeszcze echa, a WinKeyer
    // nadawał wtedy poprzedni.
    let mut unheard: Option<tokio::time::Instant> = None;
    let mut unsent = false;
    let mut xoff = false;
    let mut busy = false;
    let mut buf = [0u8; 64];

    let result = loop {
        // Bajty do bufora WinKeyera, dopóki nie ma XOFF i jest miejsce.
        let mut chunk = Vec::new();
        while !xoff && in_flight.len() < WinkeyerProtocol::MAX_IN_FLIGHT {
            let Some((byte, span, text)) = queued.pop_front() else {
                break;
            };
            if text == newest && std::mem::take(&mut unsent) {
                unheard = busy.then(tokio::time::Instant::now);
            }
            chunk.push(byte);
            in_flight.push_back((span, text));
        }
        if !chunk.is_empty()
            && let Err(e) = write_all(&mut stream, &chunk).await
        {
            break Err(e);
        }

        let waiting = !in_flight.is_empty();
        tokio::select! {
            command = commands.recv() => match command {
                Some(CwCommand::Send(text)) => {
                    let (bytes, leftover) = encode_with_spans(&text);
                    if leftover > 0 {
                        let _ = events.send(CwEvent::Sent(leftover));
                    }
                    if bytes.is_empty() {
                        // Nie ma czego nadać, więc urządzenie nie zgłosi końca.
                        if !busy && queued.is_empty() && in_flight.is_empty() {
                            let _ = events.send(CwEvent::Idle);
                        }
                    } else {
                        newest += 1;
                        (unsent, unheard) = (true, None);
                        queued.extend(bytes.into_iter().map(|(byte, span)| (byte, span, newest)));
                    }
                }
                Some(CwCommand::Abort) => {
                    queued.clear();
                    in_flight.clear();
                    if let Err(e) = write_all(&mut stream, &WinkeyerProtocol::abort_buffer()).await {
                        break Err(e);
                    }
                    let _ = events.send(CwEvent::Idle);
                }
                Some(CwCommand::SetSpeed(wpm)) => {
                    if let Err(e) = write_all(&mut stream, &WinkeyerProtocol::set_speed(wpm)).await {
                        break Err(e);
                    }
                    events.control.paced.store(wpm, Ordering::Release);
                }
                None => break Ok(()),
            },
            read = tokio::time::timeout(WINKEYER_STALL_TIMEOUT, stream.read(&mut buf)) => match read {
                Ok(Ok(0)) => break Err(CwKeyerError::Io("port closed".to_string())),
                Ok(Ok(n)) => {
                    for &byte in &buf[..n] {
                        match WinkeyerProtocol::classify(byte) {
                            WinkeyerByte::Echo(_) => {
                                if let Some((span, text)) = in_flight.pop_front() {
                                    if text == newest {
                                        unheard = None;
                                    }
                                    let _ = events.send(CwEvent::Sent(span));
                                }
                            }
                            // Sesja pracuje w trybie zgodności WK1 (bez <00><0B> WK2 mode),
                            // gdzie bit 3 (0x08) to KEYDOWN, a nie bajt stanu przycisków.
                            WinkeyerByte::Status(status) if !status.is_pushbutton(false) => {
                                xoff = status.xoff();
                                let was_busy = busy;
                                busy = status.busy();
                                // Koniec nadawania: znaki bez echa (np. odstępy) też poszły.
                                if was_busy && !busy && queued.is_empty() {
                                    // Stan wysłany, zanim doszedł nowy tekst, kończy tylko
                                    // poprzedni.
                                    let late = unheard
                                        .take()
                                        .is_some_and(|at| at.elapsed() < WINKEYER_LATE_STATUS);
                                    let ended = |text: u64| !late || text != newest;
                                    let rest: usize = in_flight
                                        .iter()
                                        .filter(|(_, text)| ended(*text))
                                        .map(|(span, _)| span)
                                        .sum();
                                    in_flight.retain(|(_, text)| !ended(*text));
                                    if rest > 0 {
                                        let _ = events.send(CwEvent::Sent(rest));
                                    }
                                    if !late {
                                        let _ = events.send(CwEvent::Idle);
                                    }
                                }
                            }
                            WinkeyerByte::Status(_) | WinkeyerByte::SpeedPot(_) => {}
                        }
                    }
                }
                Ok(Err(e)) => break Err(CwKeyerError::Io(e.to_string())),
                Err(_) if waiting => break Err(CwKeyerError::Stalled),
                Err(_) => {}
            },
        }
    };

    // Zawsze: przerwij bufor i oddaj WinKeyera do trybu samodzielnego.
    let _ = write_all(&mut stream, &WinkeyerProtocol::abort_buffer()).await;
    let _ = write_all(&mut stream, &WinkeyerProtocol::host_close()).await;
    result
}

// ---------------------------------------------------------------------------------------------
// Kluczowanie linią DTR/RTS
// ---------------------------------------------------------------------------------------------

/// Linie portu szeregowego używane do kluczowania i PTT.
pub trait KeyLines: Send + 'static {
    fn set_key(&mut self, down: bool) -> std::io::Result<()>;
    fn set_ptt(&mut self, on: bool) -> std::io::Result<()>;
}

struct SerialKeyLines {
    port: tokio_serial::SerialStream,
    key_on_dtr: bool,
    line_ptt: bool,
}

impl KeyLines for SerialKeyLines {
    fn set_key(&mut self, down: bool) -> std::io::Result<()> {
        use tokio_serial::SerialPort;
        let result = if self.key_on_dtr {
            self.port.write_data_terminal_ready(down)
        } else {
            self.port.write_request_to_send(down)
        };
        result.map_err(std::io::Error::other)
    }

    fn set_ptt(&mut self, on: bool) -> std::io::Result<()> {
        use tokio_serial::SerialPort;
        if !self.line_ptt {
            return Ok(());
        }
        let result = if self.key_on_dtr {
            self.port.write_request_to_send(on)
        } else {
            self.port.write_data_terminal_ready(on)
        };
        result.map_err(std::io::Error::other)
    }
}

impl Drop for SerialKeyLines {
    /// Zadanie klucza może zostać anulowane bez dojścia do końcowego zwolnienia linii
    /// (np. przy zamykaniu runtime tokio). Upuszczenie linii zawsze zwalnia klucz i PTT.
    fn drop(&mut self) {
        use tokio_serial::SerialPort;
        let _ = self.port.write_data_terminal_ready(false);
        let _ = self.port.write_request_to_send(false);
    }
}

/// Otwiera port szeregowy do kluczowania linią DTR albo RTS.
pub fn open_serial_line(settings: &CwKeyerSettings) -> Result<CwKeyerHandle, CwKeyerError> {
    use tokio_serial::{SerialPort, SerialPortBuilderExt};
    let mut port = tokio_serial::new(&settings.port, 9600)
        .open_native_async()
        .map_err(|e| CwKeyerError::Open {
            port: settings.port.clone(),
            detail: e.to_string(),
        })?;
    // Port otwiera się z liniami w stanie zależnym od sterownika — najpierw je zwolnij.
    // Port, którego linii nie da się zwolnić, nie nadaje się do kluczowania (fail-closed).
    let released = port
        .write_data_terminal_ready(false)
        .and_then(|()| port.write_request_to_send(false));
    if let Err(e) = released {
        return Err(CwKeyerError::Open {
            port: settings.port.clone(),
            detail: e.to_string(),
        });
    }
    let lines = SerialKeyLines {
        port,
        key_on_dtr: settings.kind != CwKeyerKind::SerialRts,
        line_ptt: settings.line_ptt,
    };
    Ok(spawn_line_keyer(lines, settings.clone()))
}

/// Uruchamia kluczowanie dowolnymi liniami (port szeregowy albo, w testach, atrapa).
pub fn spawn_line_keyer<L: KeyLines>(lines: L, settings: CwKeyerSettings) -> CwKeyerHandle {
    let (handle, cmd_rx, ev_tx) = channels(settings.wpm);
    tokio::spawn(async move {
        let _ = ev_tx.send(CwEvent::Ready(String::new()));
        if let Err(e) = run_line_keyer(lines, settings, cmd_rx, &ev_tx).await {
            let _ = ev_tx.send(CwEvent::Error(e));
        }
        let _ = ev_tx.send(CwEvent::Closed);
    });
    handle
}

/// Znak (albo prosign) do zakluczowania razem z liczbą znaków źródłowych.
fn line_tokens(text: &str) -> VecDeque<(String, usize)> {
    let mut out = VecDeque::new();
    let mut chars = text.char_indices().peekable();
    while let Some((idx, c)) = chars.next() {
        if c == '<'
            && let Some(rel_end) = text[idx..].find('>')
        {
            let token = &text[idx..=idx + rel_end];
            for _ in 1..token.chars().count() {
                chars.next();
            }
            out.push_back((token.to_string(), token.chars().count()));
            continue;
        }
        out.push_back((c.to_string(), 1));
    }
    out
}

async fn run_line_keyer<L: KeyLines>(
    mut lines: L,
    settings: CwKeyerSettings,
    mut commands: CwCommands,
    events: &EventSink,
) -> Result<(), CwKeyerError> {
    let io = |e: std::io::Error| CwKeyerError::Io(e.to_string());
    let tail = Duration::from_millis(settings.ptt_tail_ms.min(MAX_PTT_TAIL_MS).into());
    let mut keying = LineKeying {
        lead: Duration::from_millis(settings.ptt_lead_ms.min(MAX_PTT_LEAD_MS).into()),
        line_ptt: settings.line_ptt,
        wpm: settings.wpm,
        queue: VecDeque::new(),
        transmitting: false,
        previous_was_char: false,
    };

    let result: Result<(), CwKeyerError> = 'run: loop {
        if keying.queue.is_empty() {
            if keying.transmitting {
                // Ogon PTT; nowy tekst w tym czasie podtrzymuje nadawanie, Abort kończy je
                // natychmiast (bez ogona i bez ponownego odliczania).
                match pause_with_commands(tail, true, &mut commands, &mut keying).await {
                    PauseEnd::Elapsed => {
                        if let Err(e) = lines.set_ptt(false) {
                            break 'run Err(io(e));
                        }
                        keying.transmitting = false;
                        keying.previous_was_char = false;
                        let _ = events.send(CwEvent::Idle);
                    }
                    PauseEnd::NewText => {}
                    PauseEnd::Aborted => {
                        if let Err(e) = keying.abort(&mut lines, events) {
                            break 'run Err(io(e));
                        }
                    }
                    PauseEnd::Closed => break 'run Ok(()),
                }
                continue 'run;
            }
            match commands.recv().await {
                Some(command) => {
                    apply_line_command(command, &mut keying.queue, &mut keying.wpm, events);
                    continue 'run;
                }
                None => break 'run Ok(()),
            }
        }

        match keying
            .transmit_next(&mut lines, &mut commands, events)
            .await
        {
            Ok(PauseEnd::Elapsed | PauseEnd::NewText) => {}
            Ok(PauseEnd::Aborted) => {
                if let Err(e) = keying.abort(&mut lines, events) {
                    break 'run Err(io(e));
                }
            }
            Ok(PauseEnd::Closed) => break 'run Ok(()),
            Err(e) => break 'run Err(io(e)),
        }
    };

    // Zawsze zwolnij klucz i PTT.
    let _ = lines.set_key(false);
    let _ = lines.set_ptt(false);
    result
}

/// Stan kluczowania linią portu między kolejnymi znakami.
struct LineKeying {
    lead: Duration,
    line_ptt: bool,
    wpm: u8,
    queue: VecDeque<(String, usize)>,
    /// Trwa nadawanie (PTT linią albo sam klucz): po ostatnim znaku czekamy ogon PTT.
    transmitting: bool,
    previous_was_char: bool,
}

/// Jak skończyła się przerwa (wyprzedzenie, odstęp albo element znaku).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PauseEnd {
    /// Minął pełny czas.
    Elapsed,
    /// Do kolejki doszedł nowy tekst (tylko przy `wake_on_text`).
    NewText,
    /// Przyszło `Abort`: nadawanie trzeba przerwać natychmiast.
    Aborted,
    /// Uchwyt klucza został zamknięty.
    Closed,
}

/// Czeka `duration`, obsługując w tym czasie polecenia. Każde opóźnienie nadawania
/// (wyprzedzenie PTT, odstępy, elementy znaku, ogon) jest przerywane przez `Abort` (B-06).
async fn pause_with_commands(
    duration: Duration,
    wake_on_text: bool,
    commands: &mut CwCommands,
    keying: &mut LineKeying,
) -> PauseEnd {
    let pause = tokio::time::sleep(duration);
    tokio::pin!(pause);
    loop {
        tokio::select! {
            () = &mut pause => return PauseEnd::Elapsed,
            command = commands.recv() => match command {
                Some(CwCommand::Abort) => return PauseEnd::Aborted,
                Some(CwCommand::Send(text)) => {
                    keying.queue.extend(line_tokens(&text));
                    if wake_on_text {
                        return PauseEnd::NewText;
                    }
                }
                Some(CwCommand::SetSpeed(new)) => {
                    keying.wpm = new.clamp(morse::MIN_WPM, morse::MAX_WPM);
                    commands.control.paced.store(keying.wpm, Ordering::Release);
                }
                None => return PauseEnd::Closed,
            },
        }
    }
}

impl LineKeying {
    /// Przerwanie nadawania: klucz w górę, potem PTT, bez ogona (B-06).
    fn abort<L: KeyLines>(&mut self, lines: &mut L, events: &EventSink) -> std::io::Result<()> {
        self.queue.clear();
        self.transmitting = false;
        self.previous_was_char = false;
        lines.set_key(false)?;
        if self.line_ptt {
            lines.set_ptt(false)?;
        }
        let _ = events.send(CwEvent::Idle);
        Ok(())
    }

    /// Nadaje następny znak z kolejki (z wyprzedzeniem PTT przy pierwszym znaku).
    async fn transmit_next<L: KeyLines>(
        &mut self,
        lines: &mut L,
        commands: &mut CwCommands,
        events: &EventSink,
    ) -> std::io::Result<PauseEnd> {
        if !self.transmitting {
            self.transmitting = true;
            if self.line_ptt {
                lines.set_ptt(true)?;
                let end = pause_with_commands(self.lead, false, commands, self).await;
                if matches!(end, PauseEnd::Aborted | PauseEnd::Closed) {
                    return Ok(end);
                }
            }
        }

        let Some((token, span)) = self.queue.pop_front() else {
            return Ok(PauseEnd::Elapsed);
        };
        let steps = morse::keying_steps(&token);
        // Odstęp słów: 7 jednostek po znaku; między znakami 3. Znak bez kodu Morse'a jest
        // pomijany.
        let word_gap = steps.is_empty() && token.trim().is_empty() && self.previous_was_char;
        let gap_units: u32 = if word_gap {
            7
        } else if !steps.is_empty() && self.previous_was_char {
            3
        } else {
            0
        };
        if gap_units > 0 {
            let end =
                pause_with_commands(morse::unit(self.wpm) * gap_units, false, commands, self).await;
            if matches!(end, PauseEnd::Aborted | PauseEnd::Closed) {
                return Ok(end);
            }
        }
        if steps.is_empty() {
            if word_gap {
                self.previous_was_char = false;
            }
            let _ = events.send(CwEvent::Sent(span));
            return Ok(PauseEnd::Elapsed);
        }
        for step in steps {
            lines.set_key(step.key_down)?;
            let end =
                pause_with_commands(morse::unit(self.wpm) * step.units, false, commands, self)
                    .await;
            if matches!(end, PauseEnd::Aborted | PauseEnd::Closed) {
                return Ok(end);
            }
        }
        lines.set_key(false)?;
        self.previous_was_char = true;
        let _ = events.send(CwEvent::Sent(span));
        Ok(PauseEnd::Elapsed)
    }
}

fn apply_line_command(
    command: CwCommand,
    queue: &mut VecDeque<(String, usize)>,
    wpm: &mut u8,
    events: &EventSink,
) {
    match command {
        CwCommand::Send(text) => queue.extend(line_tokens(&text)),
        CwCommand::Abort => {
            queue.clear();
            let _ = events.send(CwEvent::Idle);
        }
        CwCommand::SetSpeed(new) => {
            *wpm = new.clamp(morse::MIN_WPM, morse::MAX_WPM);
            events.control.paced.store(*wpm, Ordering::Release);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// rigctld (Hamlib) send_morse
// ---------------------------------------------------------------------------------------------

/// Tekst dla enkodera CW radia (rigctld `send_morse`, TCI `cw_macros`, SmartSDR `cwx`):
/// wielkie litery, tylko znaki z kodem Morse'a i pojedyncze spacje; prosigny są zapisywane
/// literami (`<SK>` → `SK`), bo żaden z tych protokołów nie zna nawiasów.
pub(crate) fn morse_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_uppercase();
        if c == ' ' || (morse::code(c).is_some() && c != ';') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Tekst dla TCI `cw_macros`: jak [`morse_text`], ale zachowuje znaczniki prosignów TCI (`|SK|`, `|AR|`, itd.).
pub fn tci_morse_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_uppercase();
        if c == '|' || c == ' ' || (morse::code(c).is_some() && c != ';') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Uruchamia klucz nadający przez rigctld pod adresem `host:port`.
pub fn spawn_hamlib(host: String, port: u16, wpm: u8) -> CwKeyerHandle {
    let (handle, mut cmd_rx, ev_tx) = channels(wpm);
    tokio::spawn(async move {
        let addr = format!("{host}:{port}");
        let send = |cmd: String| {
            let addr = addr.clone();
            async move {
                let reply = crate::cat::tcp::send_cmd_read_reply(&addr, &cmd, "rigctld")
                    .await
                    .map_err(|e| CwKeyerError::Io(e.to_string()))?;
                match reply.as_deref().and_then(rprt_code) {
                    Some(0) => Ok(()),
                    Some(code) => Err(CwKeyerError::Rejected(code)),
                    // Brak odpowiedzi nie jest zgodą: nie wiadomo, co zrobiło radio.
                    None => Err(CwKeyerError::Stalled),
                }
            }
        };
        let speed = send(format!("L KEYSPD {wpm}\n")).await;
        match speed {
            Ok(()) => {
                let _ = ev_tx.send(CwEvent::Ready(addr.clone()));
            }
            Err(e) => {
                let _ = ev_tx.send(CwEvent::Error(e));
                let _ = ev_tx.send(CwEvent::Closed);
                return;
            }
        }
        // rigctld potwierdza `b` po przyjęciu tekstu do bufora radia, a nie po jego nadaniu:
        // `Idle` (koniec nadawania) przychodzi dopiero po szacowanym czasie kluczowania.
        let mut clock = KeyingClock::new(wpm);
        loop {
            let command = tokio::select! {
                command = cmd_rx.recv() => match command {
                    Some(command) => command,
                    None => break,
                },
                () = sleep_until_some(clock.until()) => {
                    clock.clear();
                    let _ = ev_tx.send(CwEvent::Idle);
                    continue;
                }
            };
            // Zatrzymaj radio; radio już nie nadaje.
            let (mut stop_requested, mut stopped) = (false, false);
            let outcome = match command {
                CwCommand::Send(text) => {
                    let total = text.chars().count();
                    let morse = morse_text(&text);
                    let result = if morse.is_empty() {
                        Ok(())
                    } else {
                        send(format!("b {morse}\n")).await
                    };
                    match result {
                        Ok(()) => {
                            let _ = ev_tx.send(CwEvent::Sent(total));
                            if !morse.is_empty() {
                                clock.add(&morse);
                            }
                            stopped = clock.until().is_none();
                            Ok(())
                        }
                        Err(e @ CwKeyerError::Rejected(_)) => {
                            stopped = clock.until().is_none();
                            Err(e)
                        }
                        // Tekst mógł dojść do radia: zatrzymaj je. Dopóki się to nie uda, klucz
                        // uznaje, że radio nadaje cały tekst.
                        Err(e) => {
                            let _ = ev_tx.send(CwEvent::Error(e));
                            clock.add(&morse);
                            stop_requested = true;
                            Ok(())
                        }
                    }
                }
                CwCommand::Abort => {
                    stop_requested = true;
                    Ok(())
                }
                CwCommand::SetSpeed(new_wpm) => {
                    let asked = send(format!("L KEYSPD {new_wpm}\n"));
                    change_pace(&mut clock, &ev_tx, new_wpm, asked).await
                }
            };
            let mut outcome = outcome;
            if stop_requested {
                outcome = send("\\stop_morse\n".to_string()).await;
                if outcome.is_ok() {
                    clock.clear();
                }
                stopped = clock.until().is_none();
            }
            if let Err(e) = outcome {
                let _ = ev_tx.send(CwEvent::Error(e));
            }
            if stopped {
                let _ = ev_tx.send(CwEvent::Idle);
            }
        }
        // Zamknięcie uchwytu przerywa nadawanie, które radio może jeszcze mieć w kolejce
        // `send_morse` (H-05).
        if let Err(e) = send("\\stop_morse\n".to_string()).await {
            let _ = ev_tx.send(CwEvent::Error(e));
        }
        let _ = ev_tx.send(CwEvent::Closed);
    });
    handle
}

fn rprt_code(reply: &str) -> Option<i32> {
    reply.trim().strip_prefix("RPRT")?.trim().parse().ok()
}

/// Czeka do `deadline`; bez terminu nigdy się nie kończy.
async fn sleep_until_some(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Zmienia tempo poleceniem `asked` i liczy czas według wolniejszego, dopóki radio nie
/// potwierdzi nowego.
async fn change_pace(
    clock: &mut KeyingClock,
    events: &EventSink,
    wpm: u8,
    asked: impl Future<Output = Result<(), CwKeyerError>>,
) -> Result<(), CwKeyerError> {
    clock.ask_wpm(wpm);
    asked.await?;
    clock.set_wpm(wpm);
    events.control.paced.store(wpm, Ordering::Release);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Enkoder CW radia przez CAT (TCI `cw_macros`, SmartSDR `cwx`)
// ---------------------------------------------------------------------------------------------

/// Czas na przyjęcie jednego polecenia CW przez radio.
const CAT_CW_TIMEOUT: Duration = Duration::from_millis(1500);

/// Radio dla klucza `kind` nadającego przez CAT: aktywny cel TX (albo RX, gdy TX nie jest
/// ustawiony), zarejestrowany w hubie i skonfigurowany jako radio tego rodzaju (TCI dla
/// [`CwKeyerKind::Tci`], FlexRadio dla [`CwKeyerKind::FlexCwx`]). Inne radio nie dostaje
/// poleceń CW, nawet gdy jest aktywne.
pub fn cat_keyer_rig(
    station: Option<&CatStationConfig>,
    snapshot: &RigHubSnapshot,
    kind: CwKeyerKind,
) -> Option<RigId> {
    active_keyer_rig(station, snapshot, kind).map(|rig| rig.id.clone())
}

/// Adres `rigctld` radia dla klucza [`CwKeyerKind::Hamlib`]: to samo radio, dla którego arbiter
/// daje dzierżawę. Adres z dawnych pól konfiguracji mógł należeć do innego radia stacji.
pub fn hamlib_keyer_rig(
    station: Option<&CatStationConfig>,
    snapshot: &RigHubSnapshot,
) -> Option<(RigId, String, u16)> {
    let rig = active_keyer_rig(station, snapshot, CwKeyerKind::Hamlib)?;
    let RigBackendConfig::Hamlib(rigctld) = &rig.backend else {
        return None;
    };
    Some((rig.id.clone(), rigctld.host.clone(), rigctld.port))
}

fn active_keyer_rig<'a>(
    station: Option<&'a CatStationConfig>,
    snapshot: &RigHubSnapshot,
    kind: CwKeyerKind,
) -> Option<&'a RigConfig> {
    let target = snapshot
        .active_tx
        .as_ref()
        .or(snapshot.active_rx.as_ref())?;
    if !snapshot.rigs.contains_key(&target.rig_id) {
        return None;
    }
    let rig = station?
        .rigs
        .iter()
        .find(|rig| rig.enabled && rig.id == target.rig_id)?;
    let matching = matches!(
        (&rig.backend, kind),
        (RigBackendConfig::Tci(_), CwKeyerKind::Tci)
            | (RigBackendConfig::FlexRadio(_), CwKeyerKind::FlexCwx)
            | (RigBackendConfig::Hamlib(_), CwKeyerKind::Hamlib)
    );
    matching.then_some(rig)
}

fn cat_cw_error(error: CatRuntimeError) -> CwKeyerError {
    match error {
        CatRuntimeError::Hub(RigHubError::TxArbiter(TxArbiterError::CwTooLong { .. })) => {
            CwKeyerError::TooLong
        }
        CatRuntimeError::Hub(RigHubError::TxArbiter(reason)) => {
            CwKeyerError::TxRefused(reason.to_string())
        }
        CatRuntimeError::Hub(reason @ RigHubError::CancelledByPttOff) => {
            CwKeyerError::TxRefused(reason.to_string())
        }
        other => CwKeyerError::Io(other.to_string()),
    }
}

/// Uruchamia klucz, który nadaje tekst enkoderem CW radia `rig_id` przez aktywne
/// połączenie CAT (TCI albo SmartSDR, zależnie od `kind`).
///
/// Każde polecenie idzie przez [`crate::cat::hub::RigHub`]: tekst (`SendCw`) przechodzi
/// tylko wtedy, gdy arbiter TX przyjąłby żądanie nadawania tego radia, a przerwanie
/// (`StopCw`) nigdy nie jest blokowane. Zamknięcie uchwytu zatrzymuje nadawanie w radiu.
pub fn spawn_cat_keyer(
    runtime: CatRuntime,
    rig_id: RigId,
    kind: CwKeyerKind,
    wpm: u8,
) -> CwKeyerHandle {
    let (handle, mut cmd_rx, ev_tx) = channels(wpm);
    tokio::spawn(async move {
        let label = match kind {
            CwKeyerKind::FlexCwx => "SmartSDR CWX",
            _ => "TCI cw_macros",
        };
        let send = |command: RigCommand| {
            let runtime = runtime.clone();
            let rig_id = rig_id.clone();
            async move {
                runtime
                    .execute_cmd_for_rig(rig_id, command, CAT_CW_TIMEOUT)
                    .await
                    .map_err(cat_cw_error)
            }
        };
        match send(RigCommand::SetCwSpeed(wpm)).await {
            Ok(()) => {
                let _ = ev_tx.send(CwEvent::Ready(format!("{label} · {rig_id}")));
            }
            Err(e) => {
                let _ = ev_tx.send(CwEvent::Error(e));
                let _ = ev_tx.send(CwEvent::Closed);
                return;
            }
        }
        // Radio potwierdza przyjęcie tekstu do bufora enkodera, a nie jego nadanie: `Idle`
        // (koniec nadawania) przychodzi dopiero po szacowanym czasie kluczowania.
        let mut clock = KeyingClock::new(wpm);
        // Jedno polecenie na iterację (jak w `spawn_hamlib`): `Abort` z kanału priorytetowego
        // (`CwCommands::recv`) dociera zaraz po bieżącym poleceniu i unieważnia cały tekst, który
        // jeszcze czeka — bez zbierania kolejki w porcję, którą trzeba by najpierw nadać
        // (audyt HIGH-01: TCI i SmartSDR CWX przy zakolejkowanych makrach).
        loop {
            let command = tokio::select! {
                command = cmd_rx.recv() => match command {
                    Some(command) => command,
                    None => break,
                },
                () = sleep_until_some(clock.until()) => {
                    clock.clear();
                    let _ = ev_tx.send(CwEvent::Idle);
                    continue;
                }
            };
            let outcome = match command {
                CwCommand::Send(text) => {
                    let total = text.chars().count();
                    let morse = match kind {
                        CwKeyerKind::Tci => tci_morse_text(&text),
                        _ => morse_text(&text),
                    };
                    let result = if morse.is_empty() {
                        Ok(())
                    } else {
                        // Przerwanie nie czeka, aż radio przyjmie tekst: `StopCw` w następnym
                        // obrocie pętli zatrzymuje także to polecenie w sesji radia.
                        tokio::select! {
                            biased;
                            () = cmd_rx.interrupted() => continue,
                            result = send(RigCommand::SendCw(morse.clone())) => result,
                        }
                    };
                    if result.is_ok() {
                        let _ = ev_tx.send(CwEvent::Sent(total));
                        if !morse.is_empty() {
                            clock.add(&morse);
                        } else if clock.until().is_none() {
                            let _ = ev_tx.send(CwEvent::Idle);
                        }
                    }
                    result
                }
                CwCommand::Abort => {
                    clock.clear();
                    let result = send(RigCommand::StopCw).await;
                    let _ = ev_tx.send(CwEvent::Idle);
                    result
                }
                CwCommand::SetSpeed(new_wpm) => {
                    let asked = send(RigCommand::SetCwSpeed(new_wpm));
                    change_pace(&mut clock, &ev_tx, new_wpm, asked).await
                }
            };
            if let Err(e) = outcome {
                let _ = ev_tx.send(CwEvent::Error(e));
            }
        }
        // Zamknięcie uchwytu przerywa tekst, który radio może jeszcze nadawać.
        let _ = send(RigCommand::StopCw).await;
        let _ = ev_tx.send(CwEvent::Closed);
    });
    handle
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::DuplexStream;

    /// Odbiór zdarzeń klucza po kolei (bez gubienia zdarzeń zebranych naraz).
    struct Events<'a> {
        handle: &'a CwKeyerHandle,
        pending: VecDeque<CwEvent>,
    }

    impl<'a> Events<'a> {
        fn new(handle: &'a CwKeyerHandle) -> Self {
            Self {
                handle,
                pending: VecDeque::new(),
            }
        }

        async fn next(&mut self) -> CwEvent {
            for _ in 0..20_000 {
                self.pending.extend(self.handle.drain_events());
                if let Some(event) = self.pending.pop_front() {
                    return event;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            panic!("no keyer event");
        }

        /// Zdarzenia aż do `until` włącznie.
        async fn until(&mut self, until: &CwEvent) -> Vec<CwEvent> {
            let mut seen = Vec::new();
            loop {
                let event = self.next().await;
                let done = event == *until;
                seen.push(event);
                if done {
                    return seen;
                }
            }
        }
    }

    async fn read_exact(device: &mut DuplexStream, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        device.read_exact(&mut buf).await.unwrap();
        buf
    }

    #[test]
    fn text_spans_cover_every_source_character() {
        let (bytes, leftover) = encode_with_spans("TU <SK>");
        assert_eq!(bytes, vec![(b'T', 1), (b'U', 1), (b' ', 1), (b'>', 4)]);
        assert_eq!(leftover, 0);
        // Znaki odrzucone doliczają się do następnego bajtu, a na końcu do ostatniego.
        let (bytes, _) = encode_with_spans("Ł5NN#");
        assert_eq!(bytes, vec![(b'5', 2), (b'N', 1), (b'N', 2)]);
        let (bytes, leftover) = encode_with_spans("ŁÓ");
        assert_eq!((bytes, leftover), (Vec::new(), 2));
    }

    #[tokio::test]
    async fn winkeyer_opens_sends_reports_echo_and_closes_cleanly() {
        let (host, mut device) = tokio::io::duplex(256);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);

        assert_eq!(
            read_exact(&mut device, 2).await,
            vec![0x00, 0x02],
            "Host Open"
        );
        device.write_all(&[31]).await.unwrap();
        // Tryb z echem, prędkość 24 WPM, sidetone 700 Hz (tabela WK1/WK2: n = 6),
        // PinConfig (Key Out 1 + sidetone, bez PTT = 0x06), PTT Lead/Tail (50/150 ms = 5/15).
        assert_eq!(
            read_exact(&mut device, 11).await,
            vec![0x0E, 0x04, 0x02, 24, 0x01, 6, 0x09, 0x06, 0x04, 5, 15]
        );
        assert_eq!(ev.next().await, CwEvent::Ready("WinKeyer v31".into()));

        assert!(handle.send(CwCommand::Send("CQ <SK>".to_string())));
        assert_eq!(read_exact(&mut device, 4).await, b"CQ >".to_vec());
        device
            .write_all(&[0xC4, b'C', b'Q', b'>', 0xC0])
            .await
            .unwrap();
        let events = ev.until(&CwEvent::Idle).await;
        assert_eq!(
            events,
            vec![
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Sent(4),
                CwEvent::Idle
            ],
            "the space has no echo and is accounted for when the keyer goes idle"
        );

        drop(ev);
        drop(handle);
        assert_eq!(
            read_exact(&mut device, 3).await,
            vec![0x0A, 0x00, 0x03],
            "Clear Buffer and Host Close on shutdown"
        );
    }

    #[tokio::test]
    async fn winkeyer_abort_clears_the_buffer_immediately() {
        let (host, mut device) = tokio::io::duplex(256);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        device.write_all(&[23]).await.unwrap();
        read_exact(&mut device, 11).await;
        ev.next().await;

        handle.send(CwCommand::Send("TEST".to_string()));
        assert_eq!(read_exact(&mut device, 4).await, b"TEST".to_vec());
        handle.send(CwCommand::Abort);
        assert_eq!(read_exact(&mut device, 1).await, vec![0x0A]);
        assert_eq!(ev.next().await, CwEvent::Idle);
    }

    #[tokio::test]
    async fn winkeyer_respects_xoff_and_the_in_flight_limit() {
        let (host, mut device) = tokio::io::duplex(1024);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        device.write_all(&[31]).await.unwrap();
        read_exact(&mut device, 11).await;
        ev.next().await;

        handle.send(CwCommand::Send("E".repeat(100)));
        let first = read_exact(&mut device, WinkeyerProtocol::MAX_IN_FLIGHT).await;
        assert_eq!(first.len(), WinkeyerProtocol::MAX_IN_FLIGHT);
        // Nic więcej, dopóki nic nie zostało nadane.
        let mut probe = [0u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(50), device.read(&mut probe))
                .await
                .is_err()
        );
        // XOFF, potem echo jednego znaku: wciąż wstrzymane.
        device.write_all(&[0xC5, b'E']).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), device.read(&mut probe))
                .await
                .is_err()
        );
        // Zdjęcie XOFF: host dosyła jeden bajt w miejsce nadanego.
        device.write_all(&[0xC4]).await.unwrap();
        assert_eq!(read_exact(&mut device, 1).await, b"E".to_vec());
    }

    #[tokio::test(start_paused = true)]
    async fn winkeyer_that_does_not_answer_is_reported() {
        let (host, mut device) = tokio::io::duplex(64);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        assert_eq!(ev.next().await, CwEvent::Error(CwKeyerError::NoAnswer));
        assert_eq!(ev.next().await, CwEvent::Closed);
    }

    /// Atrapa linii portu: zapisuje zmiany stanu z czasem od startu.
    #[derive(Clone, Default)]
    struct RecordingLines {
        log: Arc<Mutex<Vec<(Duration, &'static str, bool)>>>,
        start: Arc<Mutex<Option<tokio::time::Instant>>>,
    }

    impl RecordingLines {
        fn record(&self, line: &'static str, state: bool) {
            let now = tokio::time::Instant::now();
            let start = *self.start.lock().unwrap().get_or_insert(now);
            self.log.lock().unwrap().push((now - start, line, state));
        }
        fn entries(&self) -> Vec<(Duration, &'static str, bool)> {
            self.log.lock().unwrap().clone()
        }
    }

    impl KeyLines for RecordingLines {
        fn set_key(&mut self, down: bool) -> std::io::Result<()> {
            self.record("key", down);
            Ok(())
        }
        fn set_ptt(&mut self, on: bool) -> std::io::Result<()> {
            self.record("ptt", on);
            Ok(())
        }
    }

    fn key_downs(entries: &[(Duration, &'static str, bool)]) -> Vec<(u128, u128)> {
        let mut out = Vec::new();
        let mut down_at = None;
        for &(t, line, state) in entries {
            if line != "key" {
                continue;
            }
            match (state, down_at) {
                (true, None) => down_at = Some(t),
                (false, Some(d)) => {
                    out.push((d.as_millis(), t.saturating_sub(d).as_millis()));
                    down_at = None;
                }
                _ => {}
            }
        }
        out
    }

    #[tokio::test(start_paused = true)]
    async fn line_keying_uses_paris_timing_and_ptt_lead_and_tail() {
        let lines = RecordingLines::default();
        let settings = CwKeyerSettings {
            kind: CwKeyerKind::SerialDtr,
            wpm: 20, // kropka = 60 ms
            line_ptt: true,
            ptt_lead_ms: 50,
            ptt_tail_ms: 150,
            ..CwKeyerSettings::default()
        };
        let handle = spawn_line_keyer(lines.clone(), settings);
        let mut ev = Events::new(&handle);
        assert_eq!(ev.next().await, CwEvent::Ready(String::new()));
        handle.send(CwCommand::Send("A E".to_string()));
        let events = ev.until(&CwEvent::Idle).await;
        assert_eq!(
            events,
            vec![
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Sent(1),
                CwEvent::Idle
            ]
        );

        let entries = lines.entries();
        assert_eq!(entries.first(), Some(&(Duration::ZERO, "ptt", true)));
        // A = kropka (60) + przerwa (60) + kreska (180); po 7 jednostkach odstępu E.
        assert_eq!(key_downs(&entries), vec![(50, 60), (170, 180), (770, 60)]);
        let ptt_off = entries
            .iter()
            .find(|(_, line, state)| *line == "ptt" && !*state)
            .unwrap();
        assert_eq!(
            ptt_off.0.as_millis(),
            830 + 150,
            "PTT tail after the last element"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_releases_the_key_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(
            lines.clone(),
            CwKeyerSettings {
                kind: CwKeyerKind::SerialRts,
                wpm: 12,
                ..CwKeyerSettings::default()
            },
        );
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TTTTTTTT".to_string()));
        tokio::time::sleep(Duration::from_millis(150)).await;
        handle.send(CwCommand::Abort);
        let events = ev.until(&CwEvent::Idle).await;
        assert!(events.len() <= 2, "{events:?}");
        let entries = lines.entries();
        let (t, line, state) = *entries.last().unwrap();
        assert_eq!((line, state), ("key", false));
        assert!(t.as_millis() <= 200, "released {t:?} after start");
    }

    /// `v1.6.0` 7A: limit czasu przerywa nadawanie kluczem na linii portu i liczy się od nowa po
    /// zakończonym nadawaniu.
    #[tokio::test(start_paused = true)]
    async fn v160_the_time_limit_stops_a_line_keyer() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), CwKeyerSettings::default());
        let limit = Duration::from_secs(30);
        handle.set_limit(limit);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        // Dwa krótkie nadawania z przerwą nie sumują się.
        for _ in 0..2 {
            handle.send(CwCommand::Send("CQ CQ CQ DE SP6INA SP6INA".to_string()));
            let seen = ev.until(&CwEvent::Idle).await;
            assert!(!seen.contains(&CwEvent::LimitReached(limit)));
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        // Teksty bez przerwy liczą się razem.
        let started = tokio::time::Instant::now();
        for _ in 0..5 {
            handle.send(CwCommand::Send("CQ CQ CQ DE SP6INA SP6INA ".to_string()));
        }
        let seen = ev.until(&CwEvent::LimitReached(limit)).await;
        assert!(!seen.contains(&CwEvent::Idle));
        assert!(started.elapsed() >= limit && started.elapsed() < limit * 2);
        tokio::time::sleep(Duration::from_secs(1)).await;
        let keyed = lines.entries();
        assert!(!last_state(&keyed, "key").1);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(lines.entries().len(), keyed.len(), "nothing more is keyed");
    }

    #[tokio::test(start_paused = true)]
    async fn closing_the_line_keyer_always_releases_key_and_ptt() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(
            lines.clone(),
            CwKeyerSettings {
                line_ptt: true,
                ..CwKeyerSettings::default()
            },
        );
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TEST".to_string()));
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(ev);
        drop(handle);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let entries = lines.entries();
        let last_key = entries.iter().rev().find(|e| e.1 == "key").unwrap();
        let last_ptt = entries.iter().rev().find(|e| e.1 == "ptt").unwrap();
        assert!(!last_key.2 && !last_ptt.2, "{entries:?}");
    }

    /// Line keying with a PTT line and a long tail, so that a delayed release is visible.
    fn line_ptt_settings(wpm: u8, lead_ms: u16) -> CwKeyerSettings {
        CwKeyerSettings {
            kind: CwKeyerKind::SerialDtr,
            wpm,
            line_ptt: true,
            ptt_lead_ms: lead_ms,
            ptt_tail_ms: 2000,
            ..CwKeyerSettings::default()
        }
    }

    fn last_state(entries: &[(Duration, &'static str, bool)], line: &str) -> (Duration, bool) {
        let entry = entries
            .iter()
            .rev()
            .find(|e| e.1 == line)
            .unwrap_or_else(|| panic!("no {line} entry in {entries:?}"));
        (entry.0, entry.2)
    }

    /// B-06: Abort while a character is keyed releases the key and the PTT line at once;
    /// the PTT tail applies only to a transmission that ended normally.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_while_keying_drops_ptt_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 50));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TTTTTTTT".to_string()));
        tokio::time::sleep(Duration::from_millis(150)).await;
        handle.send(CwCommand::Abort);
        ev.until(&CwEvent::Idle).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        let entries = lines.entries();
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on, "PTT must be released after Abort: {entries:?}");
        assert!(t.as_millis() <= 200, "PTT released {t:?} after start");
        assert!(!last_state(&entries, "key").1);
    }

    /// B-06: Abort during the PTT tail drops PTT at once, and a second Abort neither keys
    /// the line again nor extends the tail.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_during_ptt_tail_drops_ptt_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 50));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("E".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(1));
        tokio::time::sleep(Duration::from_millis(100)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_millis(10)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let entries = lines.entries();
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on, "{entries:?}");
        assert!(t.as_millis() <= 300, "PTT released {t:?} after start");
        let ptt_on_count = entries.iter().filter(|e| e.1 == "ptt" && e.2).count();
        assert_eq!(
            ptt_on_count, 1,
            "Abort must never key PTT again: {entries:?}"
        );
    }

    /// B-06: Abort during the PTT lead time keys nothing and drops PTT at once.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_during_ptt_lead_keys_nothing() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 500));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("TEST".to_string()));
        tokio::time::sleep(Duration::from_millis(100)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let entries = lines.entries();
        assert!(
            key_downs(&entries).is_empty(),
            "nothing may be keyed after Abort: {entries:?}"
        );
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on && t.as_millis() <= 150, "{entries:?}");
    }

    /// B-06: Abort during the gap between words stops at once; the next word is never keyed.
    #[tokio::test(start_paused = true)]
    async fn line_keying_abort_during_word_gap_keys_nothing_more() {
        let lines = RecordingLines::default();
        // 5 WPM: one unit is 240 ms, the word gap 1680 ms.
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(5, 0));
        let mut ev = Events::new(&handle);
        ev.next().await;
        handle.send(CwCommand::Send("E E".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(1));
        tokio::time::sleep(Duration::from_millis(200)).await;
        handle.send(CwCommand::Abort);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let entries = lines.entries();
        assert_eq!(key_downs(&entries).len(), 1, "{entries:?}");
        let (t, on) = last_state(&entries, "ptt");
        assert!(!on && t.as_millis() <= 500, "{entries:?}");
    }

    /// B-06: wartości lead/tail z pliku konfiguracji są ograniczane przy wczytaniu.
    #[test]
    fn ptt_lead_and_tail_are_clamped_when_the_config_is_loaded() {
        let loaded: CwKeyerSettings =
            serde_json::from_str(r#"{"ptt_lead_ms":65000,"ptt_tail_ms":65535}"#).unwrap();
        assert_eq!(loaded.ptt_lead_ms, MAX_PTT_LEAD_MS);
        assert_eq!(loaded.ptt_tail_ms, MAX_PTT_TAIL_MS);
        let kept: CwKeyerSettings =
            serde_json::from_str(r#"{"ptt_lead_ms":40,"ptt_tail_ms":300}"#).unwrap();
        assert_eq!((kept.ptt_lead_ms, kept.ptt_tail_ms), (40, 300));
    }

    /// B-06: zamknięcie przy wyjściu przerywa nadawanie i czeka, aż linie są zwolnione.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_aborts_and_confirms_that_key_and_ptt_are_released() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(20, 50));
        handle.send(CwCommand::Send("TEST TEST".to_string()));
        tokio::time::sleep(Duration::from_millis(120)).await;
        let confirmed =
            tokio::task::spawn_blocking(move || handle.shutdown(Duration::from_secs(2)))
                .await
                .unwrap();
        assert!(confirmed, "the keyer task must confirm shutdown");
        let entries = lines.entries();
        assert!(!last_state(&entries, "key").1, "{entries:?}");
        assert!(!last_state(&entries, "ptt").1, "{entries:?}");
    }

    async fn fake_rigctld(replies: Vec<&'static str>) -> (u16, Arc<Mutex<Vec<String>>>) {
        use tokio::io::AsyncBufReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for reply in replies {
                let (stream, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                tokio::io::BufReader::new(reader)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                log.lock().unwrap().push(line);
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (port, seen)
    }

    /// H-05: zamknięcie klucza rigctld przerywa nadawanie w radiu (`\stop_morse`).
    #[tokio::test]
    async fn hamlib_keyer_stops_morse_when_it_is_closed() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT 0\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 24);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        drop(ev);
        drop(handle);
        for _ in 0..100 {
            if seen.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 24\n", "\\stop_morse\n"]
        );
    }

    /// `v1.6.0` 7A: `rigctld`, który nie odpowiedział na tekst, mógł go nadać: to nie sukces, a
    /// radio dostaje `\stop_morse`. Dopiero zatrzymanie kończy nadawanie.
    #[tokio::test]
    async fn v160_hamlib_keyer_stops_a_text_that_got_no_answer() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "", "RPRT 0\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 24);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        handle.send(CwCommand::Send("CQ TEST".to_string()));
        assert!(matches!(ev.next().await, CwEvent::Error(_)));
        assert_eq!(ev.next().await, CwEvent::Idle);
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 24\n", "b CQ TEST\n", "\\stop_morse\n"]
        );
    }

    /// Bez odpowiedzi na prędkość klucz nie jest gotowy.
    #[tokio::test]
    async fn v160_hamlib_keyer_is_not_ready_without_an_answer() {
        let (port, _seen) = fake_rigctld(vec![""]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 24);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Error(_)));
        assert_eq!(ev.next().await, CwEvent::Closed);
    }

    /// H-05: WinKeyer, który nie dokończył inicjalizacji, dostaje Host Close, żeby nie
    /// został w trybie hosta.
    #[tokio::test(start_paused = true)]
    async fn winkeyer_that_fails_to_initialise_gets_host_close() {
        let (host, mut device) = tokio::io::duplex(64);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        assert_eq!(read_exact(&mut device, 2).await, vec![0x00, 0x02]);
        assert_eq!(ev.next().await, CwEvent::Error(CwKeyerError::NoAnswer));
        let mut close = [0u8; 2];
        let read =
            tokio::time::timeout(Duration::from_secs(1), device.read_exact(&mut close)).await;
        assert!(
            matches!(read, Ok(Ok(_))),
            "Host Close expected after a failed initialisation, got {read:?}"
        );
        assert_eq!(close, [0x00, 0x03]);
    }

    // -----------------------------------------------------------------------------------------
    // F-06: enkoder CW radia przez CAT (TCI `cw_macros`, SmartSDR `cwx`) i arbiter TX
    // -----------------------------------------------------------------------------------------

    fn rig_config(id: &str, backend: RigBackendConfig) -> crate::cat::config::RigConfig {
        crate::cat::config::RigConfig {
            id: RigId::new(id).unwrap(),
            enabled: true,
            display_name: id.to_string(),
            backend,
            poll_interval_ms: 200,
            command_timeout_ms: 1500,
        }
    }

    fn snapshot_with(
        ids: &[&str],
        active_tx: Option<&str>,
        active_rx: Option<&str>,
    ) -> RigHubSnapshot {
        let target = |id: &str| crate::cat::routing::RigTarget::rig_only(RigId::new(id).unwrap());
        RigHubSnapshot {
            rigs: ids
                .iter()
                .map(|id| {
                    let rig_id = RigId::new(*id).unwrap();
                    (
                        rig_id.clone(),
                        crate::cat::service::RigServiceSnapshot::initial(
                            rig_id,
                            crate::cat::rig::RigCapabilities::ALL,
                        ),
                    )
                })
                .collect(),
            active_rx: active_rx.map(target),
            active_tx: active_tx.map(target),
            tx_state: crate::cat::tx_arbiter::TxArbiterState::Idle,
            shutting_down: false,
            tx: crate::cat::tx_insight::TxInsight::default(),
        }
    }

    #[test]
    fn cat_keyer_uses_only_the_active_radio_of_its_kind() {
        let mut station = CatStationConfig::default();
        station.rigs = vec![
            rig_config(
                "sdr",
                RigBackendConfig::Tci(crate::cat::config::TciConfig::default()),
            ),
            rig_config(
                "flex",
                RigBackendConfig::FlexRadio(crate::cat::config::FlexRadioConfig::default()),
            ),
            rig_config(
                "ft",
                RigBackendConfig::Hamlib(crate::cat::config::HamlibConfig::default()),
            ),
        ];
        let all = ["sdr", "flex", "ft"];
        let id = |s: &str| Some(RigId::new(s).unwrap());

        let tx_sdr = snapshot_with(&all, Some("sdr"), Some("ft"));
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_sdr, CwKeyerKind::Tci),
            id("sdr")
        );
        // Aktywny TX to radio TCI: klucz FlexCwx go nie użyje.
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_sdr, CwKeyerKind::FlexCwx),
            None
        );
        // Bez celu TX klucz bierze aktywny RX.
        let rx_flex = snapshot_with(&all, None, Some("flex"));
        assert_eq!(
            cat_keyer_rig(Some(&station), &rx_flex, CwKeyerKind::FlexCwx),
            id("flex")
        );
        // Radio Hamlib nie ma enkodera CW przez CAT.
        let tx_ft = snapshot_with(&all, Some("ft"), None);
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_ft, CwKeyerKind::Tci),
            None
        );
        // Brak celu, brak radia w hubie, brak konfiguracji albo radio wyłączone.
        assert_eq!(
            cat_keyer_rig(
                Some(&station),
                &snapshot_with(&all, None, None),
                CwKeyerKind::Tci
            ),
            None
        );
        let not_running = snapshot_with(&["flex"], Some("sdr"), None);
        assert_eq!(
            cat_keyer_rig(Some(&station), &not_running, CwKeyerKind::Tci),
            None
        );
        assert_eq!(cat_keyer_rig(None, &tx_sdr, CwKeyerKind::Tci), None);
        station.rigs[0].enabled = false;
        assert_eq!(
            cat_keyer_rig(Some(&station), &tx_sdr, CwKeyerKind::Tci),
            None
        );
    }

    #[test]
    fn cat_keyer_kinds_use_the_cat_runtime_and_port_keyers_need_a_port() {
        assert!(CwKeyerKind::Tci.uses_cat_runtime() && !CwKeyerKind::Tci.needs_port());
        assert!(CwKeyerKind::FlexCwx.uses_cat_runtime() && !CwKeyerKind::Hamlib.needs_port());
        assert!(CwKeyerKind::WinKeyer.needs_port() && !CwKeyerKind::WinKeyer.uses_cat_runtime());
    }

    /// Serwer TCI zapisujący każdą ramkę tekstową od klienta (po `ready;`).
    async fn recording_tci_server() -> (u16, Arc<Mutex<Vec<String>>>) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let seen = frames.clone();
        tokio::spawn(async move {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                return;
            };
            let _ = ws.send(Message::Text("ready;".into())).await;
            while let Some(Ok(message)) = ws.next().await {
                if let Message::Text(text) = message {
                    seen.lock().unwrap().push(text.to_string());
                }
            }
        });
        (port, frames)
    }

    async fn wait_count(frames: &Arc<Mutex<Vec<String>>>, frame: &str, count: usize) -> bool {
        for _ in 0..300 {
            if frames
                .lock()
                .unwrap()
                .iter()
                .filter(|f| *f == frame)
                .count()
                >= count
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    async fn wait_ready(runtime: &CatRuntime, rig_id: &RigId) {
        for _ in 0..300 {
            let lifecycle = runtime
                .hub()
                .lock()
                .await
                .snapshot()
                .rigs
                .get(rig_id)
                .map(|rig| rig.lifecycle);
            if lifecycle == Some(crate::cat::service::RigServiceState::Ready) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the TCI session did not become ready");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tci_keyer_sends_speed_macros_and_stop_through_the_hub() {
        let (port, frames) = recording_tci_server().await;
        let rig_id = RigId::new("sdr-1").unwrap();
        let mut hub = crate::cat::hub::RigHub::new();
        let backend = crate::cat::tci::TciBackend::with_timeout(
            "127.0.0.1",
            port,
            Duration::from_millis(500),
        );
        let (service, mut handle) = crate::cat::service::RigService::spawn(
            rig_id.clone(),
            Box::new(backend),
            Duration::from_millis(50),
        );
        let worker = tokio::spawn(service.run());
        handle.attach_join_handle(worker);
        hub.register_rig(rig_id.clone(), handle).unwrap();
        hub.set_active_tx_target(crate::cat::routing::RigTarget::rig_only(rig_id.clone()))
            .unwrap();
        let runtime = CatRuntime::with_hub(hub);
        wait_ready(&runtime, &rig_id).await;

        let keyer = spawn_cat_keyer(runtime.clone(), rig_id.clone(), CwKeyerKind::Tci, 22);
        let mut events = Events::new(&keyer);
        assert_eq!(
            events.next().await,
            CwEvent::Ready("TCI cw_macros · sdr-1".to_string())
        );
        assert!(wait_count(&frames, "cw_macros_speed:22;", 1).await);

        // Tekst: wielkie litery, tylko znaki Morse'a; `,` zakodowany według TCI 1.6.
        assert!(keyer.send(CwCommand::Send("cq test, 5nn".into())));
        assert_eq!(
            events.until(&CwEvent::Idle).await,
            vec![CwEvent::Sent(12), CwEvent::Idle]
        );
        assert!(wait_count(&frames, "cw_macros:0,CQ TEST~ 5NN;", 1).await);

        assert!(keyer.send(CwCommand::SetSpeed(30)));
        assert!(wait_count(&frames, "cw_macros_speed:30;", 1).await);
        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_count(&frames, "cw_macros_stop;", 1).await);

        // Arbiter TX w stanie Unknown: tekst nie trafia do radia, przerwanie tak.
        runtime
            .hub()
            .lock()
            .await
            .tx_arbiter_mut_for_test()
            .set_unknown(
                None,
                crate::cat::tx_arbiter::TxUnknownReason::ManualResyncRequired,
            );
        assert!(keyer.send(CwCommand::Send("TEST".into())));
        match events.next().await {
            CwEvent::Error(CwKeyerError::TxRefused(_)) => {}
            other => panic!("expected TxRefused, got {other:?}"),
        }
        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_count(&frames, "cw_macros_stop;", 2).await);
        assert!(
            !frames
                .lock()
                .unwrap()
                .iter()
                .any(|f| f == "cw_macros:0,TEST;"),
            "text reached the radio while the TX state was unknown"
        );

        // Zamknięcie uchwytu zatrzymuje nadawanie w radiu.
        drop(events);
        drop(keyer);
        assert!(wait_count(&frames, "cw_macros_stop;", 3).await);
    }

    /// Audyt HIGH-01: przy pełnej kolejce makr `Abort` dociera do radia zaraz po tekście, który
    /// jest właśnie w drodze — zaległe makra nie są już nadawane (TCI i SmartSDR CWX).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn v141_audit_cat_keyer_abort_cuts_a_full_queue_of_macros() {
        use crate::cat::test_support::{slow_cw_runtime, wait_for_entry};
        for kind in [CwKeyerKind::Tci, CwKeyerKind::FlexCwx] {
            let delay = Duration::from_millis(150);
            let (runtime, rig_id, log) = slow_cw_runtime(delay).await;
            let keyer = spawn_cat_keyer(runtime.clone(), rig_id.clone(), kind, 25);
            let mut events = Events::new(&keyer);
            assert!(matches!(events.next().await, CwEvent::Ready(_)), "{kind:?}");

            let mut queued = 0;
            for index in 0..CW_TEXT_CAPACITY + 8 {
                if keyer.try_send(CwCommand::Send(format!("M{index}"))).is_ok() {
                    queued += 1;
                }
            }
            assert!(
                queued >= CW_TEXT_CAPACITY,
                "{kind:?}: the queue is full ({queued})"
            );
            assert!(wait_for_entry(&log, "SendCw(\"M0\")").await, "{kind:?}");

            let aborted = std::time::Instant::now();
            assert!(keyer.send(CwCommand::Abort));
            assert!(wait_for_entry(&log, "StopCw").await, "{kind:?}");
            assert!(
                aborted.elapsed() < delay * 4,
                "{kind:?}: Abort waited {:?} behind queued macros",
                aborted.elapsed()
            );
            // Chwila na ewentualne zaległe polecenia: żadne nie może już dotrzeć do radia.
            tokio::time::sleep(delay * 3).await;
            let entries = log.lock().unwrap().clone();
            let sent = entries.iter().filter(|e| e.starts_with("SendCw")).count();
            assert!(
                sent <= 2,
                "{kind:?}: {sent} macros reached the radio: {entries:?}"
            );
            let stop = entries.iter().position(|e| e == "StopCw").unwrap();
            assert!(
                entries[stop..].iter().all(|e| !e.starts_with("SendCw")),
                "{kind:?}: a macro was sent after Abort: {entries:?}"
            );
            drop(events);
            drop(keyer);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cat_keyer_text_waits_for_the_tx_arbiter_but_abort_never_does() {
        use crate::cat::test_support::{counting_station, wait_for_entry};
        let (runtime, rigs) = counting_station(&["rig-a", "rig-b"]).await;
        let (rig_a, log_a) = rigs[0].clone();
        let (rig_b, _) = rigs[1].clone();

        let keyer = spawn_cat_keyer(runtime.clone(), rig_a.clone(), CwKeyerKind::FlexCwx, 25);
        let mut events = Events::new(&keyer);
        assert_eq!(
            events.next().await,
            CwEvent::Ready("SmartSDR CWX · rig-a".to_string())
        );
        assert!(wait_for_entry(&log_a, "SetCwSpeed(25)").await);

        // Radio B nadaje: tekst dla A jest odrzucony i nie dociera do backendu A.
        runtime
            .request_tx_confirmed(rig_b.clone(), Duration::from_millis(1500))
            .await
            .expect("rig B on TX");
        assert!(keyer.send(CwCommand::Send("CQ TEST".into())));
        match events.next().await {
            CwEvent::Error(CwKeyerError::TxRefused(_)) => {}
            other => panic!("expected TxRefused, got {other:?}"),
        }
        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_for_entry(&log_a, "StopCw").await);
        assert!(
            !log_a
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.starts_with("SendCw")),
            "CW text reached rig A while rig B owned TX"
        );

        // Po zwolnieniu TX przez B tekst przechodzi.
        runtime
            .release_tx_confirmed(rig_b, Duration::from_millis(1500))
            .await
            .expect("rig B off TX");
        assert!(keyer.send(CwCommand::Send("cq test".into())));
        assert_eq!(
            events.until(&CwEvent::Idle).await,
            vec![CwEvent::Sent(7), CwEvent::Idle]
        );
        assert!(wait_for_entry(&log_a, "SendCw(\"CQ TEST\")").await);

        // Radio A samo jest właścicielem TX: jego tekst też przechodzi.
        runtime
            .request_tx_confirmed(rig_a.clone(), Duration::from_millis(1500))
            .await
            .expect("rig A on TX");
        assert!(keyer.send(CwCommand::Send("tu".into())));
        assert_eq!(
            events.until(&CwEvent::Idle).await,
            vec![CwEvent::Sent(2), CwEvent::Idle]
        );
        assert!(wait_for_entry(&log_a, "SendCw(\"TU\")").await);
        runtime
            .release_tx_confirmed(rig_a, Duration::from_millis(1500))
            .await
            .expect("rig A off TX");
    }

    #[test]
    fn hamlib_text_keeps_only_morse_characters() {
        assert_eq!(morse_text("cq  de sp6ina <SK>\t#%"), "CQ DE SP6INA SK");
    }

    #[tokio::test]
    async fn hamlib_keyer_sets_speed_sends_morse_and_reports_rejections() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT 0\n", "RPRT -11\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 24);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        handle.send(CwCommand::Send("cq test".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(7));
        assert_eq!(ev.next().await, CwEvent::Idle);
        handle.send(CwCommand::Send("tu".to_string()));
        assert_eq!(ev.next().await, CwEvent::Error(CwKeyerError::Rejected(-11)));
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 24\n", "b CQ TEST\n", "b TU\n"]
        );
    }

    /// Brak `Idle` przez `window`: klucz nie zgłasza końca nadawania.
    async fn no_idle_within(events: &mut Events<'_>, window: Duration) {
        let deadline = tokio::time::Instant::now() + window;
        while tokio::time::Instant::now() < deadline {
            events.pending.extend(events.handle.drain_events());
            assert!(
                !events.pending.contains(&CwEvent::Idle),
                "Idle reported while the radio is still keying: {:?}",
                events.pending
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn hamlib_keyer_reports_idle_only_after_the_text_is_keyed() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT 0\n", "RPRT 0\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 5);
        let mut ev = Events::new(&handle);
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));

        // "CQ" przy 5 WPM trwa kilka sekund; potwierdzenie `b` nie jest końcem nadawania.
        assert!(crate::cat::morse::estimated_duration("CQ", 5) > Duration::from_secs(4));
        handle.send(CwCommand::Send("cq".to_string()));
        assert_eq!(ev.next().await, CwEvent::Sent(2));
        no_idle_within(&mut ev, Duration::from_millis(1500)).await;

        // Jawne przerwanie kończy nadawanie od razu.
        handle.send(CwCommand::Abort);
        assert_eq!(ev.next().await, CwEvent::Idle);
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["L KEYSPD 5\n", "b CQ\n", "\\stop_morse\n"]
        );
    }

    /// Tempo, którego radio nie przyjęło, nie liczy się jako szybsze; o wolniejsze wystarczy
    /// poprosić.
    #[tokio::test]
    async fn v160_7c_the_pace_follows_what_the_radio_confirmed() {
        let (port, seen) = fake_rigctld(vec!["RPRT 0\n", "RPRT -1\n", "RPRT 0\n"]).await;
        let handle = spawn_hamlib("127.0.0.1".to_string(), port, 20);
        let mut events = Events::new(&handle);
        assert!(matches!(events.next().await, CwEvent::Ready(_)));
        handle.send(CwCommand::SetSpeed(40));
        assert!(matches!(events.next().await, CwEvent::Error(_)));
        assert_eq!(handle.pace(), 20);
        handle.send(CwCommand::SetSpeed(10));
        assert_eq!(handle.pace(), 10);
        while seen.lock().unwrap().len() < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(handle.pace(), 10);
    }

    /// Szybsze tempo nie skraca tekstu, który radio ma już w buforze (`RG-1-HIGH-02`).
    #[tokio::test]
    async fn v160_7c_a_faster_speed_does_not_end_the_text_early() {
        let (port, _seen) = fake_rigctld(vec!["RPRT 0\n"; 5]).await;
        let (runtime, rigs) = crate::cat::test_support::counting_station(&["rig-a"]).await;
        let cat = spawn_cat_keyer(runtime, rigs[0].0.clone(), CwKeyerKind::Tci, 5);
        let hamlib = spawn_hamlib("127.0.0.1".to_string(), port, 5);
        for handle in [&hamlib, &cat] {
            let mut events = Events::new(handle);
            assert!(matches!(events.next().await, CwEvent::Ready(_)));
            handle.send(CwCommand::Send("cq".to_string()));
            assert_eq!(events.next().await, CwEvent::Sent(2));
            handle.send(CwCommand::SetSpeed(40));
            no_idle_within(&mut events, Duration::from_millis(1500)).await;
            handle.send(CwCommand::Abort);
            assert_eq!(events.next().await, CwEvent::Idle);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cat_keyer_keeps_the_cw_lease_until_the_text_is_keyed() {
        use crate::cat::test_support::{counting_station, wait_for_entry};
        let (runtime, rigs) = counting_station(&["rig-a", "rig-b"]).await;
        let (rig_a, log_a) = rigs[0].clone();
        let (rig_b, log_b) = rigs[1].clone();

        let keyer = spawn_cat_keyer(runtime.clone(), rig_a.clone(), CwKeyerKind::FlexCwx, 5);
        let mut events = Events::new(&keyer);
        assert!(matches!(events.next().await, CwEvent::Ready(_)));
        assert!(wait_for_entry(&log_a, "SetCwSpeed(5)").await);

        assert!(keyer.send(CwCommand::Send("cq".into())));
        assert_eq!(events.next().await, CwEvent::Sent(2));
        assert!(wait_for_entry(&log_a, "SendCw(\"CQ\")").await);
        no_idle_within(&mut events, Duration::from_millis(1500)).await;

        // Radio A wciąż kluczuje: PTT radia B jest odrzucone.
        assert_eq!(
            runtime.hub().lock().await.tx_arbiter().cw_lease_rig(),
            Some(&rig_a)
        );
        assert!(
            runtime
                .request_tx_confirmed(rig_b.clone(), Duration::from_millis(500))
                .await
                .is_err()
        );
        assert!(!log_b.lock().unwrap().iter().any(|l| l == "SetPtt(true)"));

        assert!(keyer.send(CwCommand::Abort));
        assert_eq!(events.next().await, CwEvent::Idle);
        assert!(wait_for_entry(&log_a, "StopCw").await);
        assert_eq!(runtime.hub().lock().await.tx_arbiter().cw_lease_rig(), None);
    }

    // -----------------------------------------------------------------------------------------
    // STAGE-V141 #4: kanał ograniczony z pierwszeństwem przerwania
    // -----------------------------------------------------------------------------------------

    /// Zadanie, które nie czyta kanału (np. czeka na radio): kanał tekstu zapełnia się do
    /// limitu, kolejne teksty są odrzucane od razu, a pamięć nie rośnie.
    #[tokio::test]
    async fn v141_full_text_channel_rejects_at_once_and_stays_bounded() {
        let (handle, commands, _events) = channels(20);
        let started = std::time::Instant::now();
        let mut accepted = 0usize;
        let mut full = 0usize;
        for _ in 0..10_000 {
            match handle.try_send(CwCommand::Send("CQ ".to_string())) {
                Ok(()) => accepted += 1,
                Err(CwSendError::Full) => full += 1,
                Err(CwSendError::Closed) => panic!("the keyer task is alive"),
            }
        }
        let elapsed = started.elapsed();
        assert_eq!(accepted, CW_TEXT_CAPACITY);
        assert_eq!(full, 10_000 - CW_TEXT_CAPACITY);
        assert_eq!(
            commands.texts.len(),
            CW_TEXT_CAPACITY,
            "nothing beyond the limit is kept"
        );
        assert_eq!(handle.pending_chars(), CW_TEXT_CAPACITY * 3);
        assert!(
            elapsed < Duration::from_millis(250),
            "10 000 sends on a full queue took {elapsed:?}"
        );
        assert!(!handle.send(CwCommand::Send("E".to_string())));
    }

    /// Zadanie, które przenosi tekst do własnego bufora (kluczowanie linią): limit znaków
    /// obejmuje kanał i bufor zadania razem, więc seria makr nie rośnie bez końca.
    #[tokio::test(start_paused = true)]
    async fn v141_pending_text_is_limited_in_characters_across_channel_and_task() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(
            lines,
            CwKeyerSettings {
                kind: CwKeyerKind::SerialDtr,
                wpm: 5,
                ..CwKeyerSettings::default()
            },
        );
        let mut ev = Events::new(&handle);
        assert_eq!(ev.next().await, CwEvent::Ready(String::new()));
        let text = "T".repeat(100);
        let mut accepted = 0usize;
        for _ in 0..50 {
            match handle.try_send(CwCommand::Send(text.clone())) {
                Ok(()) => accepted += 1,
                Err(CwSendError::Full) => {}
                Err(CwSendError::Closed) => panic!("the keyer task is alive"),
            }
            // Zadanie odbiera tekst z kanału na bieżąco.
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(accepted, MAX_PENDING_CHARS / 100);
        assert!(handle.pending_chars() <= MAX_PENDING_CHARS);
        // Tekst dłuższy niż cały limit nigdy nie jest przyjmowany.
        handle.send(CwCommand::Abort);
        ev.until(&CwEvent::Idle).await;
        assert_eq!(
            handle.try_send(CwCommand::Send("E".repeat(MAX_PENDING_CHARS + 1))),
            Err(CwSendError::Full)
        );
        assert_eq!(handle.try_send(CwCommand::Send("E".to_string())), Ok(()));
    }

    /// Przerwanie przy kanale zapełnionym w 100%: dociera przed zaległym tekstem, zaległy
    /// tekst znika z kanału bez nadania, a tekst wysłany po przerwaniu jest zachowany.
    #[tokio::test]
    async fn v141_abort_overtakes_a_full_queue_and_discards_the_backlog() {
        let (handle, mut commands, _events) = channels(20);
        for n in 0..CW_TEXT_CAPACITY {
            assert!(handle.send(CwCommand::Send(format!("OLD{n} "))));
        }
        assert_eq!(
            handle.try_send(CwCommand::Send("X".to_string())),
            Err(CwSendError::Full)
        );

        let started = std::time::Instant::now();
        assert_eq!(
            handle.try_send(CwCommand::Abort),
            Ok(()),
            "Abort needs no room"
        );
        assert_eq!(
            handle.try_send(CwCommand::SetSpeed(30)),
            Ok(()),
            "speed needs no room"
        );
        assert_eq!(handle.pending_chars(), 0);
        let first = tokio::time::timeout(Duration::from_millis(100), commands.recv())
            .await
            .expect("Abort arrives at once");
        assert_eq!(first, Some(CwCommand::Abort));
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(commands.texts.len(), 0, "the backlog is cleared at once");

        assert!(handle.send(CwCommand::Send("NEW ".to_string())));
        assert_eq!(commands.recv().await, Some(CwCommand::SetSpeed(30)));
        assert_eq!(commands.recv().await, Some(CwCommand::Send("NEW ".into())));
        assert_eq!(commands.try_recv(), None);
    }

    /// Tekst wysłany po przerwaniu, ale zanim zadanie je odebrało, nie jest gubiony; tekst
    /// sprzed przerwania nigdy nie dociera do zadania (także przez odbiór bez czekania).
    #[tokio::test]
    async fn v141_abort_drops_only_the_text_sent_before_it() {
        let (handle, mut commands, _events) = channels(20);
        assert!(handle.send(CwCommand::Send("A".to_string())));
        assert!(handle.send(CwCommand::Send("B".to_string())));
        assert!(handle.send(CwCommand::Abort));
        assert!(handle.send(CwCommand::Send("C".to_string())));
        assert!(handle.send(CwCommand::Abort));
        assert!(handle.send(CwCommand::Send("D".to_string())));
        let mut seen = Vec::new();
        while let Some(command) = commands.try_recv() {
            seen.push(command);
        }
        assert_eq!(
            seen,
            vec![CwCommand::Abort, CwCommand::Send("D".to_string())],
            "both aborts collapse into one; only the text after the last one remains"
        );
    }

    /// Najnowsza prędkość wygrywa i nie zajmuje miejsca w kanale (suwak WPM przy pełnej
    /// kolejce nie gubi ostatniej wartości).
    #[tokio::test]
    async fn v141_latest_speed_wins_even_when_the_queue_is_full() {
        let (handle, mut commands, _events) = channels(20);
        for _ in 0..CW_TEXT_CAPACITY {
            assert!(handle.send(CwCommand::Send("E".to_string())));
        }
        for wpm in 20..=32 {
            assert!(handle.send(CwCommand::SetSpeed(wpm)));
        }
        assert_eq!(commands.recv().await, Some(CwCommand::SetSpeed(32)));
        assert_eq!(commands.recv().await, Some(CwCommand::Send("E".into())));
    }

    /// Zamknięcie uchwytu przy pełnym kanale: zadanie kończy się od razu i nie dostaje
    /// zaległego tekstu do nadania.
    #[tokio::test]
    async fn v141_closing_a_full_queue_sends_nothing_more() {
        let (handle, mut commands, _events) = channels(20);
        for _ in 0..CW_TEXT_CAPACITY {
            assert!(handle.send(CwCommand::Send("TEST ".to_string())));
        }
        drop(handle);
        let next = tokio::time::timeout(Duration::from_millis(100), commands.recv())
            .await
            .expect("closing is noticed at once");
        assert_eq!(next, None);
        assert_eq!(commands.try_recv(), None);
    }

    /// Kluczowanie linią z kolejką zapełnioną do limitu: przerwanie zwalnia klucz i PTT od
    /// razu, a zaległy tekst nie jest już nadawany.
    #[tokio::test(start_paused = true)]
    async fn v141_line_keyer_abort_with_a_full_queue_stops_at_once() {
        let lines = RecordingLines::default();
        let handle = spawn_line_keyer(lines.clone(), line_ptt_settings(12, 0));
        let mut ev = Events::new(&handle);
        assert_eq!(ev.next().await, CwEvent::Ready(String::new()));
        let mut accepted = 0usize;
        while handle.send(CwCommand::Send("TTTTTTTT ".to_string())) {
            accepted += 1;
        }
        assert!(accepted > 0);
        assert_eq!(
            handle.try_send(CwCommand::Send("E".to_string())),
            Err(CwSendError::Full)
        );
        tokio::time::sleep(Duration::from_millis(150)).await;

        assert!(handle.send(CwCommand::Abort));
        ev.until(&CwEvent::Idle).await;
        let entries = lines.entries();
        let (t_key, key_down) = last_state(&entries, "key");
        let (t_ptt, ptt_on) = last_state(&entries, "ptt");
        assert!(!key_down && !ptt_on, "{entries:?}");
        assert!(
            t_key.max(t_ptt) <= Duration::from_millis(200),
            "{entries:?}"
        );

        // Po przerwaniu nic z zaległego tekstu nie jest kluczowane.
        let keyed = entries.len();
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(lines.entries().len(), keyed, "{:?}", lines.entries());
        assert_eq!(handle.pending_chars(), 0);
    }

    /// Losowe teksty i przerwania klucza na linii portu, ze zdarzeniami odbieranymi z opóźnieniem:
    /// dopóki klucz albo PTT jest włączone, okno trzyma dzierżawę ostatniego tekstu.
    #[test]
    fn v160_7c_random_texts_and_stops_never_end_the_lease_while_keying() {
        const RUNS: u64 = 2_000;
        for seed in 0..RUNS {
            let mut state = seed;
            let mut dice = move |sides: u64| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) % sides
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .unwrap();
            runtime.block_on(async {
                let lines = Arc::new(Mutex::new((false, false)));
                let keyer =
                    spawn_line_keyer(StateLines(Arc::clone(&lines)), line_ptt_settings(40, 5));
                let mut leased = false;
                for step in 0..30 {
                    match dice(4) {
                        0 => leased |= keyer.send(CwCommand::Send("E ".into())),
                        1 => leased |= keyer.send(CwCommand::Send("TEST".into())),
                        2 => drop(keyer.send(CwCommand::Abort)),
                        _ => {}
                    }
                    if dice(3) > 0 {
                        tokio::time::sleep(Duration::from_millis(dice(400))).await;
                    }
                    if dice(2) == 0 {
                        leased &= !keyer.drain_events().contains(&CwEvent::Idle);
                    }
                    let keying = *lines.lock().unwrap();
                    assert!(
                        leased || keying == (false, false),
                        "seed {seed}, step {step}"
                    );
                }
                keyer.send(CwCommand::Abort);
                tokio::time::sleep(Duration::from_millis(50)).await;
                leased &= !keyer.drain_events().contains(&CwEvent::Idle);
                assert!(!leased, "seed {seed}: the lease never ends");
                assert_eq!(keyer.pending_chars(), 0);
            });
        }
    }

    struct StateLines(Arc<Mutex<(bool, bool)>>);

    impl KeyLines for StateLines {
        fn set_key(&mut self, down: bool) -> std::io::Result<()> {
            self.0.lock().unwrap().0 = down;
            Ok(())
        }
        fn set_ptt(&mut self, on: bool) -> std::io::Result<()> {
            self.0.lock().unwrap().1 = on;
            Ok(())
        }
    }

    /// Stan „wolny” po przerwanym tekście, który minął się na łączu z nowym tekstem, nie kończy
    /// nowego. Jego własny koniec kończy.
    #[tokio::test(start_paused = true)]
    async fn v160_7c_a_late_winkeyer_status_does_not_end_the_next_text() {
        let (host, mut device) = tokio::io::duplex(256);
        let handle = spawn_winkeyer(host, CwKeyerSettings::default());
        let mut ev = Events::new(&handle);
        read_exact(&mut device, 2).await;
        device.write_all(&[31]).await.unwrap();
        assert!(matches!(ev.next().await, CwEvent::Ready(_)));
        handle.send(CwCommand::Send("CQ".into()));
        tokio::time::sleep(Duration::from_millis(50)).await;
        device.write_all(&[0xC4, b'C']).await.unwrap();
        assert_eq!(ev.next().await, CwEvent::Sent(1));
        handle.send(CwCommand::Abort);
        handle.send(CwCommand::Send("TEST".into()));
        tokio::time::sleep(Duration::from_millis(20)).await;
        device.write_all(&[0xC0]).await.unwrap();
        no_idle_within(&mut ev, Duration::from_millis(300)).await;
        assert_eq!(handle.pending_chars(), 4);
        device
            .write_all(&[0xC4, b'T', b'E', b'S', b'T', 0xC0])
            .await
            .unwrap();
        let end = ev.until(&CwEvent::Idle).await;
        assert_eq!(end.len(), 5, "{end:?}");
        assert_eq!(handle.pending_chars(), 0);
    }
}
