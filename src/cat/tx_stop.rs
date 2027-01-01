// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Droga pierwszeństwa zatrzymania nadawania (`v1.6.0` 5A, `3.1`).
//!
//! `PTT OFF` i `StopCw` nie stoją w kolejce huba ani w kolejce poleceń radia. Każde radio ma
//! własny zatrzask ([`TxStopLine`]): żądanie ustawia go od razu, bez czekania na cokolwiek,
//! a aktor sesji obsługuje go przed każdym innym poleceniem. Zatrzask nie może się przepełnić,
//! wiele oczekujących żądań łączy się w jedno, a termin wywołującego ogranicza tylko jego
//! czekanie na wynik.
//!
//! Każde `PTT OFF` zwiększa też numer unieważnień radia. Żądanie `PTT ON` (i tekst CW)
//! zapamiętuje ten numer w chwili zgłoszenia ([`TxPermit`]), a hub i aktor sprawdzają go tuż
//! przed wysłaniem. Dzięki temu po OFF do radia nie trafi żadne starsze ON.
//!
//! Zatrzask **nie jest stanem nadawania**. Jedynym miejscem stanu pozostaje
//! [`crate::cat::tx_arbiter::TxArbiter`]; [`TxStopBoard`] trzyma tylko jego ostatnią
//! opublikowaną kopię, żeby bez blokady huba rozstrzygnąć, czy OFF dotyczy tego radia.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use crate::cat::rig::RigCommand;
use crate::cat::routing::{RigCommandId, RigId};
use crate::cat::service::RigServiceError;
use crate::cat::tx_arbiter::TxArbiterState;

/// Najdłuższy czas jednej próby OFF w sterowniku radia. Nie zależy od wywołującego.
pub const TX_STOP_SEND_LIMIT: Duration = Duration::from_millis(1500);
/// Najdłuższy czas odczytu potwierdzającego po ON i OFF.
pub const TX_STOP_VERIFY_LIMIT: Duration = Duration::from_millis(500);
/// Tyle hub czeka na wynik OFF, które już wyszło: wysłanie, odczyt i zapas na przełączenie.
pub const TX_STOP_SETTLE_LIMIT: Duration = Duration::from_millis(2500);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wynik jednego obsłużonego `PTT OFF`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PttOffReport {
    /// Czy sterownik radia wykonał polecenie. `Ok` nie znaczy jeszcze, że radio odbiera.
    pub result: Result<(), RigServiceError>,
    /// Chwila świeżego odczytu RX wykonanego **po** OFF; `None`, gdy go nie było.
    pub rx_confirmed_at: Option<Instant>,
}

/// Ostatni i najdłuższy z mierzonych czasów.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxStopTime {
    pub last: Duration,
    pub worst: Duration,
}

impl TxStopTime {
    fn note(slot: &mut Option<Self>, value: Duration) {
        let worst = slot.map_or(value, |time| time.worst.max(value));
        *slot = Some(Self { last: value, worst });
    }
}

/// Liczby zatrzaska do diagnostyki, od startu sesji radia.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxStopFigures {
    /// Ile żądań ON straciło ważność przez późniejsze `PTT OFF`.
    pub cancelled_on: u64,
    /// Od żądania OFF do chwili, w której sterownik radia je zapisał.
    pub off_written: Option<TxStopTime>,
    /// Od żądania OFF do świeżego odczytu RX.
    pub off_confirmed: Option<TxStopTime>,
}

/// Jeden rodzaj żądania zatrzymania: numery kolejnych żądań i wynik ostatniego obsłużonego.
#[derive(Debug)]
struct Lane<T> {
    /// Numer ostatniego zgłoszonego żądania.
    requested: u64,
    /// Do którego numeru aktor już podjął żądania.
    taken: u64,
    /// Do którego numeru żądania są rozliczone.
    settled: u64,
    outcome: Option<T>,
}

impl<T> Default for Lane<T> {
    fn default() -> Self {
        Self {
            requested: 0,
            taken: 0,
            settled: 0,
            outcome: None,
        }
    }
}

impl<T: Clone> Lane<T> {
    fn request(&mut self) -> u64 {
        self.requested += 1;
        self.requested
    }

    fn is_waiting(&self) -> bool {
        self.requested > self.taken
    }

    /// Podejmuje wszystkie czekające żądania jako jedno.
    fn take(&mut self) -> bool {
        let waiting = self.is_waiting();
        self.taken = self.requested;
        waiting
    }

    fn settle(&mut self, outcome: T) {
        self.settled = self.taken;
        self.outcome = Some(outcome);
    }

    fn outcome_for(&self, ticket: u64) -> Option<T> {
        (self.settled >= ticket)
            .then(|| self.outcome.clone())
            .flatten()
    }
}

#[derive(Debug, Default)]
struct LineState {
    /// Numer unieważnień ON: rośnie z każdym `PTT OFF` tego radia.
    ptt_epoch: u64,
    /// Numer unieważnień tekstu CW: rośnie z każdym `StopCw` i z każdym `PTT OFF`.
    cw_epoch: u64,
    /// Żądania ON zgłoszone i jeszcze niezakończone.
    pending_on: usize,
    /// Numery unieważnień poleceń nadawczych czekających w kolejce aktora.
    queued: BTreeMap<RigCommandId, TxPermitKind>,
    /// Ostatnie polecenie nadawcze, które aktor przekazał sterownikowi radia.
    dispatched: Option<RigCommandId>,
    /// Kiedy sterownik radia ostatnio wykonał `PTT OFF`.
    off_done_at: Option<Instant>,
    /// Aktor przekazał radiu tekst CW i nie wiadomo, żeby się skończył.
    cw_open: bool,
    /// Nadawanie tekstu CW skończyło się przed czasem; hub jeszcze tego nie odebrał.
    cw_over: bool,
    off: Lane<PttOffReport>,
    stop_cw: Lane<Result<(), RigServiceError>>,
    /// Kiedy watchdog TX sam zgłosi OFF (`None`: nie czuwa).
    alarm: Option<Instant>,
    /// Czekające OFF zgłosił watchdog.
    rung: bool,
    /// Aktor sesji już nie działa: nikt nie obsłuży zatrzasku.
    closed: bool,
    /// Od kiedy czeka najstarsze niepodjęte OFF.
    off_waits_since: Option<Instant>,
    /// Kiedy zgłoszono OFF, które aktor właśnie wykonuje.
    off_served_since: Option<Instant>,
    figures: TxStopFigures,
}

impl LineState {
    /// Zgłoszenie OFF: unieważnia wcześniejsze ON i teksty CW.
    fn request_off(&mut self) -> u64 {
        self.ptt_epoch += 1;
        self.cw_epoch += 1;
        self.off_waits_since.get_or_insert_with(Instant::now);
        self.off.request()
    }

    fn take_off(&mut self) -> bool {
        let since = self.off_waits_since.take();
        let waiting = self.off.take();
        if waiting {
            self.off_served_since = since;
        }
        waiting
    }
}

/// Rodzaj polecenia nadawczego i numer unieważnień z chwili zgłoszenia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxPermitKind {
    Ptt(u64),
    Cw(u64),
    /// Zgłaszający przestał czekać, zanim aktor podjął polecenie: nie może już wyjść.
    Withdrawn,
}

/// Zatrzask zatrzymania nadawania jednego radia.
#[derive(Debug)]
pub struct TxStopLine {
    state: Mutex<LineState>,
    /// Budzi aktora sesji.
    wake: Notify,
    /// Budzi czekających na wynik.
    settled: watch::Sender<u64>,
}

impl Default for TxStopLine {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            wake: Notify::new(),
            settled: watch::Sender::new(0),
        }
    }
}

/// Zatrzymania podjęte przez aktora w jednym przebiegu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TxStopWork {
    pub(crate) ptt_off: bool,
    pub(crate) stop_cw: bool,
    /// Wśród żądań OFF jest zgłoszone przez watchdoga TX.
    pub(crate) watchdog: bool,
}

impl TxStopLine {
    /// Ustawia zatrzask OFF i unieważnia wszystkie wcześniejsze ON oraz tekst CW.
    pub(crate) fn latch_off(self: &Arc<Self>) -> u64 {
        let ticket = { lock(&self.state).request_off() };
        self.wake.notify_one();
        ticket
    }

    /// Ustawia zatrzask `StopCw` i unieważnia wcześniejszy tekst CW.
    pub(crate) fn latch_stop_cw(self: &Arc<Self>) -> u64 {
        self.request_stop_cw().latched
    }

    /// Jak [`Self::latch_stop_cw`], z numerem, po którym hub pozna teksty zgłoszone później.
    fn request_stop_cw(self: &Arc<Self>) -> StopCwTicket {
        let ticket = {
            let mut state = lock(&self.state);
            state.cw_epoch += 1;
            StopCwTicket {
                line: Arc::clone(self),
                latched: state.stop_cw.request(),
                epoch: state.cw_epoch,
            }
        };
        self.wake.notify_one();
        ticket
    }

    /// Unieważnia czekające ON bez wysyłania OFF: radio nie nadaje i nie jest w `Unknown`.
    /// Zwraca `true`, jeżeli jakieś ON było w toku.
    fn invalidate(&self) -> bool {
        let mut state = lock(&self.state);
        state.ptt_epoch += 1;
        state.cw_epoch += 1;
        state.pending_on > 0
    }

    /// Zapamiętuje w kolejce aktora numer unieważnień polecenia nadawczego.
    pub(crate) fn tag(&self, command_id: RigCommandId, permit: &TxPermit) {
        lock(&self.state).queued.insert(command_id, permit.kind);
    }

    /// Zapomina polecenie, które nie weszło do kolejki albo zostało już sprawdzone.
    pub(crate) fn untag(&self, command_id: RigCommandId) {
        lock(&self.state).queued.remove(&command_id);
    }

    /// Wycofuje polecenie, na które nikt już nie czeka. `true`: nie doszło do sterownika radia
    /// i już nie dojdzie; `false`: mogło dojść.
    pub(crate) fn withdraw(&self, command_id: RigCommandId) -> bool {
        let mut state = lock(&self.state);
        if let Some(kind) = state.queued.get_mut(&command_id) {
            *kind = TxPermitKind::Withdrawn;
        }
        state.dispatched != Some(command_id)
    }

    /// Ostatnie sprawdzenie przed wysłaniem ON albo tekstu CW: `false`, gdy po zgłoszeniu
    /// przyszło OFF (albo `StopCw` dla tekstu), zatrzask właśnie czeka albo zgłaszający
    /// wycofał polecenie. `true` zapamiętuje polecenie jako przekazane do radia.
    pub(crate) fn may_key(&self, command_id: RigCommandId) -> bool {
        let mut state = lock(&self.state);
        let queued = state.queued.remove(&command_id);
        let current = match queued {
            Some(TxPermitKind::Ptt(epoch)) => epoch == state.ptt_epoch,
            Some(TxPermitKind::Cw(epoch)) => epoch == state.cw_epoch,
            Some(TxPermitKind::Withdrawn) => false,
            None => true,
        };
        let may_key = current && !state.off.is_waiting();
        if may_key {
            state.dispatched = Some(command_id);
            if matches!(queued, Some(TxPermitKind::Cw(_))) {
                state.cw_open = true;
                state.cw_over = false;
            }
        }
        may_key
    }

    /// Radio nie nadaje już tekstu CW: wykonało `StopCw` albo od dłuższej chwili odbiera.
    pub(crate) fn note_cw_over(&self) {
        let mut state = lock(&self.state);
        state.cw_over |= std::mem::take(&mut state.cw_open);
    }

    /// Czy od ostatniego pytania nadawanie tekstu CW skończyło się przed czasem.
    pub(crate) fn take_cw_over(&self) -> bool {
        std::mem::take(&mut lock(&self.state).cw_over)
    }

    /// Czeka, aż zatrzask będzie ustawiony. Bezpieczne do przerwania.
    pub(crate) async fn requested(&self) {
        self.wait_for(|state| state.off.is_waiting() || state.stop_cw.is_waiting())
            .await;
    }

    /// Czeka na żądanie, które przerywa trwające `command`: OFF przerywa każde polecenie,
    /// a `StopCw` każde poza ON (nie kończy nadawania włączonego przez PTT).
    pub(crate) async fn interrupts(&self, command: &RigCommand) {
        let keys_ptt = matches!(command, RigCommand::SetPtt(true));
        self.wait_for(|state| state.off.is_waiting() || (!keys_ptt && state.stop_cw.is_waiting()))
            .await;
    }

    async fn wait_for(&self, set: impl Fn(&LineState) -> bool) {
        loop {
            let alarm = {
                let state = lock(&self.state);
                if set(&state) {
                    return;
                }
                state.alarm
            };
            match alarm {
                None => self.wake.notified().await,
                Some(at) => tokio::select! {
                    () = self.wake.notified() => {}
                    () = tokio::time::sleep_until(at) => self.ring(),
                },
            }
        }
    }

    /// Ustawia chwilę, w której watchdog TX zgłosi OFF. Woła tylko aktor sesji; alarm działa
    /// w każdym miejscu, w którym aktor czeka na zatrzymanie nadawania, więc także podczas
    /// odczytu, łączenia i w stanie `Degraded`.
    pub(crate) fn set_alarm(&self, at: Option<Instant>) {
        lock(&self.state).alarm = at;
    }

    /// Watchdog zgłasza OFF: jak [`Self::latch_off`], z zaznaczeniem, kto je zgłosił.
    fn ring(&self) {
        let mut state = lock(&self.state);
        if state.alarm.take_if(|at| *at <= Instant::now()).is_some() {
            state.rung = true;
            state.request_off();
        }
    }

    pub(crate) fn is_requested(&self) -> bool {
        let state = lock(&self.state);
        state.off.is_waiting() || state.stop_cw.is_waiting()
    }

    /// Podejmuje wszystkie czekające zatrzymania.
    pub(crate) fn take(&self) -> TxStopWork {
        let mut state = lock(&self.state);
        TxStopWork {
            ptt_off: state.take_off(),
            stop_cw: state.stop_cw.take(),
            watchdog: std::mem::take(&mut state.rung),
        }
    }

    /// OFF jest już zapisane: żądania, które przyszły w trakcie zapisu, dotyczą tego samego.
    pub(crate) fn absorb_off(&self) {
        let mut state = lock(&self.state);
        state.off_done_at = Some(Instant::now());
        state.off.take();
        state.off_waits_since = None;
        if let Some(since) = state.off_served_since {
            TxStopTime::note(&mut state.figures.off_written, since.elapsed());
        }
    }

    /// Zaległe OFF wyszło po ponownym połączeniu, poza zatrzaskiem.
    pub(crate) fn note_off_done(&self) {
        lock(&self.state).off_done_at = Some(Instant::now());
    }

    /// Kiedy sterownik radia ostatnio wykonał `PTT OFF`. Odczyt późniejszy niż ta chwila mówi,
    /// co radio zrobiło po OFF.
    pub(crate) fn off_done_at(&self) -> Option<Instant> {
        lock(&self.state).off_done_at
    }

    pub(crate) fn settle_off(&self, report: PttOffReport) {
        {
            let mut state = lock(&self.state);
            if let (Some(since), Some(at)) = (state.off_served_since.take(), report.rx_confirmed_at)
            {
                let took = at.saturating_duration_since(since);
                TxStopTime::note(&mut state.figures.off_confirmed, took);
            }
            state.off.settle(report);
        }
        self.publish();
    }

    pub(crate) fn settle_stop_cw(&self, result: Result<(), RigServiceError>) {
        lock(&self.state).stop_cw.settle(result);
        self.publish();
    }

    /// Aktor kończy pracę: nikt więcej nie obsłuży zatrzasku.
    pub(crate) fn close(&self) {
        lock(&self.state).closed = true;
        self.publish();
    }

    pub(crate) fn figures(&self) -> TxStopFigures {
        lock(&self.state).figures
    }

    fn publish(&self) {
        self.settled.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Czeka na wynik do `deadline`. Zatrzask pozostaje ustawiony także po terminie.
    async fn wait<T>(
        &self,
        deadline: Instant,
        outcome: impl Fn(&LineState) -> Option<T>,
    ) -> Result<T, RigServiceError> {
        let mut changes = self.settled.subscribe();
        loop {
            changes.borrow_and_update();
            {
                let state = lock(&self.state);
                if let Some(value) = outcome(&state) {
                    return Ok(value);
                }
                if state.closed {
                    return Err(RigServiceError::ServiceShuttingDown);
                }
            }
            match tokio::time::timeout_at(deadline, changes.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(RigServiceError::ResponseChannelClosed),
                Err(_) => return Err(RigServiceError::DeadlineExceeded),
            }
        }
    }

    pub(crate) async fn wait_off(
        &self,
        ticket: u64,
        deadline: Instant,
    ) -> Result<PttOffReport, RigServiceError> {
        self.wait(deadline, |state| state.off.outcome_for(ticket))
            .await
    }

    pub(crate) async fn wait_stop_cw(
        &self,
        ticket: u64,
        deadline: Instant,
    ) -> Result<(), RigServiceError> {
        self.wait(deadline, |state| state.stop_cw.outcome_for(ticket))
            .await?
    }

    /// Czeka na wynik ostatniego zgłoszonego OFF.
    pub(crate) async fn wait_last_off(
        &self,
        deadline: Instant,
    ) -> Result<PttOffReport, RigServiceError> {
        let ticket = lock(&self.state).off.requested;
        self.wait_off(ticket, deadline).await
    }

    /// Prawo do ON zgłoszonego teraz.
    pub(crate) fn permit_ptt(self: &Arc<Self>) -> TxPermit {
        let mut state = lock(&self.state);
        state.pending_on += 1;
        TxPermit {
            line: Some(Arc::clone(self)),
            kind: TxPermitKind::Ptt(state.ptt_epoch),
        }
    }

    /// Czy jakieś ON czeka na hub albo na radio.
    fn has_pending_on(&self) -> bool {
        lock(&self.state).pending_on > 0
    }

    /// Prawo do tekstu CW zgłoszonego teraz.
    pub(crate) fn permit_cw(self: &Arc<Self>) -> TxPermit {
        let state = lock(&self.state);
        TxPermit {
            line: Some(Arc::clone(self)),
            kind: TxPermitKind::Cw(state.cw_epoch),
        }
    }
}

/// Prawo do wysłania jednego ON (albo tekstu CW), zapamiętane w chwili zgłoszenia.
///
/// Traci ważność, gdy dla tego radia przyjdzie późniejsze `PTT OFF` (dla tekstu także
/// `StopCw`). Nie da się go odnowić: nowe ON wymaga nowej akcji.
#[derive(Debug)]
pub struct TxPermit {
    line: Option<Arc<TxStopLine>>,
    kind: TxPermitKind,
}

impl TxPermit {
    /// Prawo dla radia spoza rejestru: hub i tak odrzuci takie polecenie.
    fn unknown_rig(kind: TxPermitKind) -> Self {
        Self { line: None, kind }
    }

    /// Czy od zgłoszenia nie przyszło OFF.
    pub(crate) fn is_current(&self) -> bool {
        self.line.as_ref().is_none_or(|line| {
            let state = lock(&line.state);
            match self.kind {
                TxPermitKind::Ptt(epoch) => epoch == state.ptt_epoch,
                TxPermitKind::Cw(epoch) => epoch == state.cw_epoch,
                TxPermitKind::Withdrawn => false,
            }
        })
    }
}

impl TxPermit {
    /// Numer unieważnień tekstu CW z chwili zgłoszenia.
    pub(crate) fn cw_epoch(&self) -> u64 {
        match self.kind {
            TxPermitKind::Cw(epoch) => epoch,
            TxPermitKind::Ptt(_) | TxPermitKind::Withdrawn => 0,
        }
    }
}

impl Drop for TxPermit {
    fn drop(&mut self) {
        if let (Some(line), TxPermitKind::Ptt(epoch)) = (&self.line, self.kind) {
            let mut state = lock(&line.state);
            state.pending_on = state.pending_on.saturating_sub(1);
            if epoch != state.ptt_epoch {
                state.figures.cancelled_on += 1;
            }
        }
    }
}

/// Co wyszło z ON zgłoszonego przez sesję, która może się skończyć (klient proxy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TxClaim {
    /// Na pewno nic nie zostało do wyłączenia: hub był zajęty, radio nie ma nadajnika albo ON
    /// zostało anulowane i radio odbiera.
    NotSent,
    /// ON mogło dotrzeć do radia, ale nikt tego nie potwierdził.
    Unconfirmed,
    /// Nadawanie tej sesji, z numerem polecenia w arbitrze.
    Owned(RigCommandId),
}

/// Zgłoszone `PTT OFF`: zatrzask już jest ustawiony, zostało uzgodnienie stanu arbitra.
#[derive(Debug, Clone)]
pub struct PttOffTicket {
    line: Option<Arc<TxStopLine>>,
    /// Numer żądania w zatrzasku; `None`, gdy radio nie nadawało i nic nie zostało wysłane.
    latched: Option<u64>,
    /// OFF unieważniło ON, które jeszcze czekało.
    cancelled_on: bool,
    /// Ile ON zaczęło się w stacji do chwili zgłoszenia OFF.
    on_serial: u64,
    requested_at: Instant,
}

impl PttOffTicket {
    /// Chwila zgłoszenia OFF.
    pub(crate) fn requested_at(&self) -> Instant {
        self.requested_at
    }

    /// Czy OFF zostało przekazane do radia.
    pub(crate) fn is_latched(&self) -> bool {
        self.latched.is_some()
    }

    /// Czy OFF cokolwiek zmieniło: poszło do radia albo unieważniło czekające ON.
    pub(crate) fn had_effect(&self) -> bool {
        self.is_latched() || self.cancelled_on
    }

    pub(crate) async fn wait(&self, deadline: Instant) -> Result<PttOffReport, RigServiceError> {
        match (&self.line, self.latched) {
            (Some(line), Some(ticket)) => line.wait_off(ticket, deadline).await,
            _ => Err(RigServiceError::Disconnected),
        }
    }
}

/// Zgłoszone `StopCw`: zatrzask już jest ustawiony, zostało oddanie dzierżawy tekstu.
#[derive(Debug, Clone)]
pub(crate) struct StopCwTicket {
    line: Arc<TxStopLine>,
    /// Numer żądania w zatrzasku.
    latched: u64,
    /// Numer unieważnień po tym żądaniu: tekst z tym numerem albo wyższym jest późniejszy.
    epoch: u64,
}

impl StopCwTicket {
    /// Czy żądanie dotyczy tekstu, który zapamiętał przy zgłoszeniu numer `text_epoch`.
    pub(crate) fn covers(&self, text_epoch: u64) -> bool {
        text_epoch < self.epoch
    }

    /// Czy żądanie poszło do tego samego połączenia z radiem, które stacja ma teraz.
    pub(crate) fn is_for(&self, line: &Arc<TxStopLine>) -> bool {
        Arc::ptr_eq(&self.line, line)
    }

    pub(crate) async fn wait(&self, deadline: Instant) -> Result<(), RigServiceError> {
        self.line.wait_stop_cw(self.latched, deadline).await
    }

    /// Wynik bez czekania; `None`, dopóki sesja radia nie obsłużyła żądania.
    pub(crate) fn outcome(&self) -> Option<Result<(), RigServiceError>> {
        let state = lock(&self.line.state);
        let closed = || {
            state
                .closed
                .then_some(Err(RigServiceError::ServiceShuttingDown))
        };
        state.stop_cw.outcome_for(self.latched).or_else(closed)
    }
}

/// Zatrzask radia i to, czy ma ono w ogóle nadajnik.
#[derive(Debug, Clone)]
struct BoardLine {
    line: Arc<TxStopLine>,
    has_transmitter: bool,
}

/// OFF i `StopCw` zgłoszone naraz dla całej stacji ([`TxStopBoard::stop_all`]).
#[derive(Debug, Default)]
pub(crate) struct StationStop {
    /// Radia, do których poszło OFF.
    pub(crate) off: BTreeMap<RigId, PttOffTicket>,
    /// Radio kluczujące CW i jego `StopCw`.
    pub(crate) stop_cw: Option<(RigId, StopCwTicket)>,
}

#[derive(Debug, Default)]
struct BoardState {
    lines: BTreeMap<RigId, BoardLine>,
    /// Kopia stanu arbitra opublikowana przez hub (`None` = `Idle`).
    tx: Option<TxArbiterState>,
    /// Radio kluczujące CW według arbitra.
    cw_rig: Option<RigId>,
    /// Ile razy arbiter przyjął żądanie ON.
    on_serial: u64,
}

impl BoardState {
    /// Czy radio może nadawać: bierze udział w nadawaniu albo jego stan jest nieznany.
    fn may_transmit(&self, rig_id: &RigId, has_transmitter: bool) -> bool {
        match &self.tx {
            None | Some(TxArbiterState::Idle) => false,
            Some(
                TxArbiterState::Requesting { rig_id: rig, .. }
                | TxArbiterState::Owned { rig_id: rig, .. }
                | TxArbiterState::Releasing { rig_id: rig, .. },
            ) => rig == rig_id,
            Some(TxArbiterState::Unknown { rig_id: rig, .. }) => {
                rig.as_ref().map_or(has_transmitter, |rig| rig == rig_id)
            }
        }
    }
}

/// Zatrzaski wszystkich radii stacji, dostępne bez blokady huba.
#[derive(Debug, Default)]
pub struct TxStopBoard {
    state: Mutex<BoardState>,
    /// Ile razy klucz lokalny wziął dzierżawę CW.
    local_cw: AtomicU64,
}

impl TxStopBoard {
    pub(crate) fn add(&self, rig_id: RigId, line: Arc<TxStopLine>, has_transmitter: bool) {
        lock(&self.state).lines.insert(
            rig_id,
            BoardLine {
                line,
                has_transmitter,
            },
        );
    }

    pub(crate) fn remove(&self, rig_id: &RigId) {
        lock(&self.state).lines.remove(rig_id);
    }

    pub(crate) fn line(&self, rig_id: &RigId) -> Option<Arc<TxStopLine>> {
        let state = lock(&self.state);
        state.lines.get(rig_id).map(|rig| Arc::clone(&rig.line))
    }

    /// Publikuje stan arbitra. Woła hub po każdej zmianie.
    pub(crate) fn publish(&self, tx: &TxArbiterState, cw_rig: Option<&RigId>) {
        let mut state = lock(&self.state);
        state.tx = Some(tx.clone());
        state.cw_rig = cw_rig.cloned();
    }

    /// Prawo do ON zapamiętane w chwili zgłoszenia.
    pub fn permit_ptt(&self, rig_id: &RigId) -> TxPermit {
        self.line(rig_id).map_or_else(
            || TxPermit::unknown_rig(TxPermitKind::Ptt(0)),
            |line| line.permit_ptt(),
        )
    }

    /// Prawo do tekstu CW zapamiętane w chwili zgłoszenia.
    pub fn permit_cw(&self, rig_id: &RigId) -> TxPermit {
        self.line(rig_id).map_or_else(
            || TxPermit::unknown_rig(TxPermitKind::Cw(0)),
            |line| line.permit_cw(),
        )
    }

    /// Ogłasza początek ON (`Requesting`), o ile prawo jest nadal ważne.
    ///
    /// Sprawdzenie i publikacja dzieją się pod jedną blokadą: OFF, które przyjdzie później,
    /// na pewno zobaczy to radio jako nadające i ustawi jego zatrzask.
    pub(crate) fn begin_on(&self, permit: &TxPermit, requesting: &TxArbiterState) -> bool {
        let mut state = lock(&self.state);
        if !permit.is_current() {
            return false;
        }
        state.tx = Some(requesting.clone());
        state.on_serial += 1;
        true
    }

    /// Zgłasza `PTT OFF` bez czekania na cokolwiek.
    ///
    /// Unieważnia wszystkie wcześniejsze ON tego radia. Do radia trafia tylko wtedy, gdy może
    /// ono nadawać; radio bez nadawania i spoza `Unknown` nie dostaje nic.
    pub fn request_off(&self, rig_id: &RigId) -> PttOffTicket {
        self.off(rig_id, false)
    }

    /// Jak [`Self::request_off`], ale zawsze ustawia zatrzask. Tylko dla huba, który pod
    /// własną blokadą sprawdził w arbitrze, że OFF jest dozwolone.
    pub(crate) fn force_off(&self, rig_id: &RigId) -> PttOffTicket {
        self.off(rig_id, true)
    }

    /// OFF zlecone przez strażnika sesji, a nie przez człowieka: tylko dla nadawania, które ta
    /// sesja zaczęła. `None`, gdy radio nadaje dla kogoś innego albo nie nadaje wcale.
    pub(crate) fn request_off_for(&self, rig_id: &RigId, claim: TxClaim) -> Option<PttOffTicket> {
        let state = lock(&self.state);
        let ours = match (&state.tx, claim) {
            (Some(TxArbiterState::Owned { command_id, .. }), TxClaim::Owned(own)) => {
                *command_id == own
            }
            (
                Some(TxArbiterState::Releasing { .. } | TxArbiterState::Unknown { .. }),
                TxClaim::Owned(_) | TxClaim::Unconfirmed,
            ) => true,
            _ => false,
        };
        let has_transmitter = state
            .lines
            .get(rig_id)
            .is_some_and(|rig| rig.has_transmitter);
        (ours && state.may_transmit(rig_id, has_transmitter))
            .then(|| Self::off_locked(&state, rig_id, false))
    }

    fn off(&self, rig_id: &RigId, force: bool) -> PttOffTicket {
        Self::off_locked(&lock(&self.state), rig_id, force)
    }

    fn off_locked(state: &BoardState, rig_id: &RigId, force: bool) -> PttOffTicket {
        let rig = state.lines.get(rig_id);
        let (mut latched, mut cancelled_on) = (None, false);
        if let Some(rig) = rig {
            if force || state.may_transmit(rig_id, rig.has_transmitter) {
                latched = Some(rig.line.latch_off());
            } else {
                cancelled_on = rig.line.invalidate();
            }
        }
        PttOffTicket {
            line: rig.map(|rig| Arc::clone(&rig.line)),
            latched,
            cancelled_on,
            on_serial: state.on_serial,
            requested_at: Instant::now(),
        }
    }

    /// Ustawia zatrzask `StopCw` radia; `None`, gdy radia nie ma w stacji.
    pub(crate) fn request_stop_cw(&self, rig_id: &RigId) -> Option<StopCwTicket> {
        self.line(rig_id).map(|line| line.request_stop_cw())
    }

    /// Klucz lokalny wziął dzierżawę: numer tego tekstu.
    pub(crate) fn next_local_cw(&self) -> u64 {
        self.local_cw.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Numer ostatniego tekstu klucza lokalnego. Oddanie dzierżawy zgłoszone teraz nie dotyczy
    /// późniejszych.
    pub fn last_local_cw(&self) -> u64 {
        self.local_cw.load(Ordering::SeqCst)
    }

    /// Czy ostatnio opublikowany stan arbitra to `Idle`.
    pub(crate) fn is_idle(&self) -> bool {
        matches!(lock(&self.state).tx, None | Some(TxArbiterState::Idle))
    }

    /// Czy po zgłoszeniu tego OFF zaczęło się nowe ON.
    pub(crate) fn newer_on_started(&self, ticket: &PttOffTicket) -> bool {
        lock(&self.state).on_serial != ticket.on_serial
    }

    /// Radia, które mogą nadawać albo mają ON, które jeszcze czeka.
    pub(crate) fn keyed_rigs(&self) -> Vec<RigId> {
        let state = lock(&self.state);
        state
            .lines
            .iter()
            .filter(|(rig_id, rig)| {
                state.may_transmit(rig_id, rig.has_transmitter) || rig.line.has_pending_on()
            })
            .map(|(rig_id, _)| rig_id.clone())
            .collect()
    }

    /// Zatrzymanie stacji: OFF i `StopCw` dla każdego radia, które może nadawać, oraz OFF dla
    /// radii z `reporting`, które same zgłaszają nadawanie. Wszystkie czekające ON i teksty
    /// tracą ważność.
    pub(crate) fn stop_all(&self, reporting: &[RigId]) -> StationStop {
        self.stop_rigs(&StationStop::default(), reporting)
    }

    /// Jak [`Self::stop_all`], z pominięciem radii, które `done` już zatrzymało.
    pub(crate) fn stop_unless(&self, done: &StationStop) -> StationStop {
        self.stop_rigs(done, &[])
    }

    fn stop_rigs(&self, done: &StationStop, reporting: &[RigId]) -> StationStop {
        let (rigs, cw_rig) = {
            let state = lock(&self.state);
            (
                state.lines.keys().cloned().collect::<Vec<_>>(),
                state.cw_rig.clone(),
            )
        };
        let mut stop = StationStop::default();
        for rig in rigs {
            if done
                .off
                .get(&rig)
                .is_some_and(|ticket| !self.newer_on_started(ticket))
            {
                continue;
            }
            let transmits = cw_rig.as_ref() == Some(&rig) || reporting.contains(&rig);
            let ticket = self.off(&rig, transmits);
            if ticket.is_latched() {
                stop.off.insert(rig, ticket);
            }
        }
        if let Some(rig) = cw_rig
            && done
                .stop_cw
                .as_ref()
                .is_none_or(|(stopped, _)| stopped != &rig)
            && let Some(line) = self.line(&rig)
        {
            stop.stop_cw = Some((rig, line.request_stop_cw()));
        }
        stop
    }
}
