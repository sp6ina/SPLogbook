// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Skutek polecenia `Reply` i `HaltTx`, odczytany ze stanu tej samej instancji.
//!
//! WSJT-X i JTDX nie potwierdzają poleceń. O tym, co zrobiły, mówi tylko ich następny `Status`.

use super::wsjtx::WsjtxStatus;
use std::time::{Duration, Instant};

/// Po takim czasie bez zmiany stanu wiadomo, że program nic nie zrobił.
const REACTION: Duration = Duration::from_secs(4);
/// Stacja i włączenie nadawania przychodzą w osobnych pakietach; tyle czekamy na drugi.
const SECOND_STATUS: Duration = Duration::from_millis(1500);

/// Co zrobił program po `Reply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyOutcome {
    Waiting,
    /// Stacja ustawiona, nadawanie włączone; program czeka na swój okres.
    Accepted,
    Transmitting,
    /// Stacja ustawiona, ale nadawanie wyłączone.
    SetOnly,
    NoReaction,
}

/// Ten sam znak, bez względu na wielkość liter i nawiasy skrótu.
pub fn same_call(a: &str, b: &str) -> bool {
    let clean = |s: &str| s.trim().trim_matches(['<', '>']).to_ascii_uppercase();
    let (a, b) = (clean(a), clean(b));
    !a.is_empty() && a == b
}

/// Obserwacja jednej odpowiedzi.
#[derive(Debug, Clone)]
pub struct ReplyWatch {
    pub client_id: String,
    pub call: String,
    pub outcome: ReplyOutcome,
    sent: Instant,
    set_at: Option<Instant>,
}

impl ReplyWatch {
    /// `last` to stan instancji sprzed polecenia. Gdy ta stacja jest już wołana, program nie
    /// musi wysłać nowego stanu.
    pub fn new(client_id: &str, call: &str, last: Option<&WsjtxStatus>, now: Instant) -> Self {
        let mut watch = Self {
            client_id: client_id.to_string(),
            call: call.to_string(),
            outcome: ReplyOutcome::Waiting,
            sent: now,
            set_at: None,
        };
        if let Some(last) = last {
            watch.observe(last, now);
        }
        watch
    }

    /// Kolejny stan; stany innych instancji nic nie znaczą.
    pub fn observe(&mut self, status: &WsjtxStatus, now: Instant) {
        if status.id != self.client_id || !same_call(&status.dx_call, &self.call) {
            return;
        }
        let calling = status.tx_message.is_empty()
            || status
                .tx_message
                .split_whitespace()
                .any(|word| same_call(word, &self.call));
        self.outcome = if status.transmitting && calling {
            ReplyOutcome::Transmitting
        } else if status.tx_enabled {
            ReplyOutcome::Accepted
        } else if matches!(
            self.outcome,
            ReplyOutcome::Accepted | ReplyOutcome::Transmitting
        ) {
            // Operator sam wyłączył nadawanie; polecenie zadziałało wcześniej.
            self.outcome
        } else {
            self.set_at.get_or_insert(now);
            self.outcome
        };
    }

    /// Upływ czasu; zwraca wynik, gdy właśnie stał się wiadomy.
    pub fn tick(&mut self, now: Instant) -> Option<ReplyOutcome> {
        if self.outcome != ReplyOutcome::Waiting {
            return None;
        }
        let since = |at: Instant| now.saturating_duration_since(at);
        if self.set_at.is_some_and(|at| since(at) >= SECOND_STATUS) {
            self.outcome = ReplyOutcome::SetOnly;
        } else if since(self.sent) >= REACTION && self.set_at.is_none() {
            self.outcome = ReplyOutcome::NoReaction;
        } else {
            return None;
        }
        Some(self.outcome)
    }
}

/// Obserwacja zatrzymania nadawania.
#[derive(Debug, Clone)]
pub struct HaltWatch {
    pub client_id: String,
    /// `HaltTx` z `true`: trwające nadawanie dobiega końca, wyłącza się tylko „Enable Tx”.
    finish: bool,
    sent: Instant,
    /// Czy program powiedział, że nie nadaje; `None`: jeszcze nic nie powiedział.
    stopped: Option<bool>,
}

/// Wynik zatrzymania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HaltResult {
    Stopped,
    /// Program dalej ma włączone nadawanie.
    StillOn,
    /// Program nie podał, czy nadaje.
    Unknown,
}

impl HaltWatch {
    pub fn new(client_id: &str, finish: bool, last: Option<&WsjtxStatus>, now: Instant) -> Self {
        let mut watch = Self {
            client_id: client_id.to_string(),
            finish,
            sent: now,
            stopped: None,
        };
        if let Some(last) = last {
            watch.observe(last);
        }
        watch
    }

    pub fn observe(&mut self, status: &WsjtxStatus) {
        if status.id != self.client_id {
            return;
        }
        if status.tx_unknown {
            // Stan sprzed polecenia już nic nie mówi; potwierdzonego zatrzymania to nie odwołuje.
            self.stopped = self.stopped.filter(|stopped| *stopped);
        } else {
            self.stopped = Some(!status.tx_enabled && (self.finish || !status.transmitting));
        }
    }

    /// `None`: program ma jeszcze czas na odpowiedź.
    pub fn result(&self, now: Instant) -> Option<HaltResult> {
        if self.stopped == Some(true) {
            return Some(HaltResult::Stopped);
        }
        (now.saturating_duration_since(self.sent) >= REACTION).then_some(match self.stopped {
            Some(_) => HaltResult::StillOn,
            None => HaltResult::Unknown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(dx_call: &str, tx_enabled: bool, transmitting: bool) -> WsjtxStatus {
        WsjtxStatus {
            id: "WSJT-X".to_string(),
            dx_call: dx_call.to_string(),
            tx_enabled,
            transmitting,
            ..WsjtxStatus::default()
        }
    }

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn watch(start: Instant) -> ReplyWatch {
        ReplyWatch::new("WSJT-X", "K1ABC", Some(&status("", false, false)), start)
    }

    #[test]
    fn an_accepted_reply_is_followed_until_the_transmission() {
        let start = Instant::now();
        let mut w = watch(start);
        w.observe(&status("K1ABC", false, false), at(start, 50));
        assert_eq!(w.tick(at(start, 60)), None);
        w.observe(&status("K1ABC", true, false), at(start, 80));
        assert_eq!(w.outcome, ReplyOutcome::Accepted);
        w.observe(
            &WsjtxStatus {
                tx_message: "CQ SP6INA JO81".to_string(),
                ..status("K1ABC", true, true)
            },
            at(start, 90),
        );
        assert_eq!(w.outcome, ReplyOutcome::Accepted, "still the old message");
        w.observe(
            &WsjtxStatus {
                tx_message: "K1ABC SP6INA JO81".to_string(),
                ..status("k1abc", true, true)
            },
            at(start, 9_000),
        );
        assert_eq!(w.outcome, ReplyOutcome::Transmitting);
        w.observe(&status("K1ABC", false, false), at(start, 20_000));
        assert_eq!(w.tick(at(start, 60_000)), None);
        assert_eq!(w.outcome, ReplyOutcome::Transmitting);
    }

    #[test]
    fn a_station_set_without_transmitting_is_said_plainly() {
        let start = Instant::now();
        let mut w = watch(start);
        w.observe(&status("K1ABC", false, false), at(start, 100));
        assert_eq!(w.tick(at(start, 1_000)), None);
        assert_eq!(w.tick(at(start, 1_700)), Some(ReplyOutcome::SetOnly));
        assert_eq!(w.tick(at(start, 1_800)), None, "said once");
        // Operator włączył nadawanie sam.
        w.observe(&status("K1ABC", true, false), at(start, 3_000));
        assert_eq!(w.outcome, ReplyOutcome::Accepted);
    }

    #[test]
    fn silence_and_other_stations_are_no_reaction() {
        let start = Instant::now();
        let mut w = watch(start);
        let mut other = status("K1ABC", true, true);
        other.id = "JTDX".to_string();
        w.observe(&other, at(start, 100));
        w.observe(&status("K9XYZ", true, true), at(start, 200));
        w.observe(&status("K1ABC/P", true, true), at(start, 300));
        assert_eq!(w.tick(at(start, 3_900)), None);
        assert_eq!(w.tick(at(start, 4_000)), Some(ReplyOutcome::NoReaction));
    }

    #[test]
    fn a_station_already_being_called_counts_at_once() {
        let start = Instant::now();
        let last = status("K1ABC", true, false);
        let w = ReplyWatch::new("WSJT-X", "K1ABC", Some(&last), start);
        assert_eq!(w.outcome, ReplyOutcome::Accepted);
    }

    #[test]
    fn a_halt_that_did_nothing_is_reported() {
        let start = Instant::now();
        let on = status("K1ABC", true, true);
        let mut now = HaltWatch::new("WSJT-X", false, Some(&on), start);
        assert_eq!(now.result(at(start, 500)), None);
        assert_eq!(now.result(at(start, 4_000)), Some(HaltResult::StillOn));
        now.observe(&status("K1ABC", false, true));
        assert_eq!(now.result(at(start, 600)), None, "still on the air");
        now.observe(&status("K1ABC", false, false));
        assert_eq!(now.result(at(start, 700)), Some(HaltResult::Stopped));

        let mut finish = HaltWatch::new("WSJT-X", true, Some(&on), start);
        finish.observe(&status("K1ABC", false, true));
        assert_eq!(
            finish.result(at(start, 100)),
            Some(HaltResult::Stopped),
            "the message ends by itself"
        );
    }
}
