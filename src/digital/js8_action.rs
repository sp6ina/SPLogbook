// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Los jednego działania operatora w JS8Call: co naprawdę się z nim stało. Czysta logika, zegar
//! podaje wołający. Nic tu nie ponawia polecenia.

use super::js8_link::{Delivery, Js8Event};
use super::js8_protocol::Js8Command;
use super::js8_text::normalized;
use std::time::{Duration, Instant};

/// Po jakim czasie od wysłania wiadomości sprawdzić pole nadawania JS8Call.
const CHECK_AFTER: Duration = Duration::from_secs(2);
/// Jak długo czekać na odpowiedź.
const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// Jak długo po poleceniu JS8Call może jeszcze zacząć nadawać: najdłuższy okres JS8 z zapasem.
const START_WAIT: Duration = Duration::from_secs(45);

/// Co operator wie o swoim działaniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Polecenie jest w drodze.
    Waiting,
    /// Tekst jest w polu nadawania JS8Call.
    Filled,
    /// JS8Call nie przyjął tekstu: w polu zostało co innego.
    Occupied(String),
    /// Wiadomość jest w polu nadawania JS8Call, ale JS8Call jeszcze nie nadaje.
    InBox,
    /// JS8Call dostał wiadomość i nie pokazuje jej w polu: czeka za inną albo została pominięta.
    Queued,
    /// JS8Call zaczął nadawać po tym poleceniu.
    Transmitting,
    /// Heartbeat przekazany.
    HeartbeatPassed,
    /// Polecenie zatrzymania przekazane.
    HaltPassed,
    /// Po poleceniu zatrzymania JS8Call podał, że nie nadaje.
    Halted,
    /// Mimo polecenia zatrzymania JS8Call nadaje.
    StillTransmits,
    /// Nie wyszło z programu.
    NotSent,
    /// JS8Call działa na innym komputerze, a polecenie mogłoby nadać.
    NotLocal,
    /// Połączenie zerwało się: nie wiadomo, czy JS8Call dostał polecenie.
    Unknown,
    /// JS8Call nie odpowiedział.
    NoAnswer,
}

impl Outcome {
    /// Czy operator musi coś zrobić albo sprawdzić.
    #[must_use]
    pub const fn is_problem(&self) -> bool {
        matches!(
            self,
            Self::Occupied(_)
                | Self::StillTransmits
                | Self::NotSent
                | Self::NotLocal
                | Self::Unknown
                | Self::NoAnswer
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Js8Action {
    pub number: u64,
    pub command: Js8Command,
    pub outcome: Outcome,
    passed: Option<Instant>,
    asked: bool,
}

impl Js8Action {
    #[must_use]
    pub const fn new(number: u64, command: Js8Command) -> Self {
        Self {
            number,
            command,
            outcome: Outcome::Waiting,
            passed: None,
            asked: false,
        }
    }

    fn text(&self) -> &str {
        match &self.command {
            Js8Command::SetText(text) | Js8Command::Send(text) => text,
            _ => "",
        }
    }

    /// Zdarzenie z JS8Call po tym działaniu.
    pub fn observe(&mut self, event: &Js8Event, now: Instant) {
        match event {
            Js8Event::Delivery(number, delivery) if *number == self.number => match delivery {
                Delivery::NotSent => self.outcome = Outcome::NotSent,
                Delivery::NotLocal => self.outcome = Outcome::NotLocal,
                Delivery::Unknown => self.outcome = Outcome::Unknown,
                Delivery::Passed => {
                    self.passed = Some(now);
                    match self.command {
                        Js8Command::Heartbeat => self.outcome = Outcome::HeartbeatPassed,
                        Js8Command::Halt => self.outcome = Outcome::HaltPassed,
                        _ => {}
                    }
                }
            },
            // Zapis do gniazda to jeszcze nie dowód, że JS8Call go przeczytał.
            Js8Event::Disconnected if self.is_open() => self.outcome = Outcome::Unknown,
            Js8Event::Box(content) if self.passed.is_some() => self.observe_box(content),
            Js8Event::Transmits(on) => self.observe_transmission(*on, now),
            _ => {}
        }
    }

    const fn is_open(&self) -> bool {
        matches!(
            self.outcome,
            Outcome::Waiting | Outcome::HeartbeatPassed | Outcome::HaltPassed
        )
    }

    fn observe_box(&mut self, content: &str) {
        if self.outcome != Outcome::Waiting {
            return;
        }
        let same = normalized(content) == normalized(self.text());
        match self.command {
            Js8Command::SetText(_) if same => self.outcome = Outcome::Filled,
            Js8Command::SetText(_) => {
                let content = content.trim().chars().take(200).collect();
                self.outcome = Outcome::Occupied(content);
            }
            Js8Command::Send(_) if self.asked => {
                self.outcome = if same {
                    Outcome::InBox
                } else {
                    Outcome::Queued
                };
            }
            _ => {}
        }
    }

    fn observe_transmission(&mut self, on: bool, now: Instant) {
        let Some(passed) = self.passed else { return };
        match (&self.command, on) {
            (Js8Command::Send(_) | Js8Command::Heartbeat, true)
                if !self.outcome.is_problem() && now.duration_since(passed) <= START_WAIT =>
            {
                self.outcome = Outcome::Transmitting;
            }
            (Js8Command::Halt, false) => self.outcome = Outcome::Halted,
            (Js8Command::Halt, true) if now.duration_since(passed) >= ANSWER_WAIT => {
                self.outcome = Outcome::StillTransmits;
            }
            _ => {}
        }
    }

    /// Upływ czasu. `true`: pora raz zapytać o zawartość pola nadawania.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(passed) = self.passed else {
            return false;
        };
        let waited = now.duration_since(passed);
        // Milczenie po poleceniu zatrzymania to nie jest potwierdzenie.
        if self.outcome == Outcome::HaltPassed && waited >= ANSWER_WAIT * 2 {
            self.outcome = Outcome::NoAnswer;
        }
        if self.outcome != Outcome::Waiting {
            return false;
        }
        if matches!(self.command, Js8Command::Send(_)) && !self.asked {
            self.asked = waited >= CHECK_AFTER;
            return self.asked;
        }
        let limit = if self.asked {
            CHECK_AFTER + ANSWER_WAIT
        } else {
            ANSWER_WAIT
        };
        if waited >= limit {
            self.outcome = Outcome::NoAnswer;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passed(command: Js8Command, now: Instant) -> Js8Action {
        let mut action = Js8Action::new(4, command);
        action.observe(&Js8Event::Delivery(3, Delivery::NotSent), now);
        assert_eq!(action.outcome, Outcome::Waiting, "another command");
        action.observe(&Js8Event::Delivery(4, Delivery::Passed), now);
        action
    }

    fn content(text: &str) -> Js8Event {
        Js8Event::Box(text.to_string())
    }

    #[test]
    fn v160_4a_filling_the_box_is_confirmed_by_its_content() {
        let now = Instant::now();
        let set = || passed(Js8Command::SetText("K1ABC HI".to_string()), now);
        let mut filled = set();
        filled.observe(&content("K1ABC HI "), now);
        assert_eq!(filled.outcome, Outcome::Filled);

        // JS8Call ma już wiadomość: odpowiada, ale starym tekstem.
        let mut busy = set();
        busy.observe(&content("DL1XX SNR -05"), now);
        assert_eq!(busy.outcome, Outcome::Occupied("DL1XX SNR -05".to_string()));

        let mut silent = set();
        assert!(!silent.tick(now + ANSWER_WAIT / 2));
        assert_eq!(silent.outcome, Outcome::Waiting);
        assert!(!silent.tick(now + ANSWER_WAIT));
        assert_eq!(silent.outcome, Outcome::NoAnswer);
    }

    #[test]
    fn v160_4a_a_sent_message_is_checked_once_and_never_repeated() {
        let now = Instant::now();
        let send = || passed(Js8Command::Send("K1ABC HI".to_string()), now);
        let mut action = send();
        assert!(!action.tick(now));
        assert!(action.tick(now + CHECK_AFTER), "asks about the box");
        assert!(!action.tick(now + CHECK_AFTER), "only once");
        action.observe(&content("K1ABC HI"), now + CHECK_AFTER);
        assert_eq!(action.outcome, Outcome::InBox);
        action.observe(&Js8Event::Transmits(false), now);
        assert_eq!(action.outcome, Outcome::InBox);
        action.observe(&Js8Event::Transmits(true), now + START_WAIT);
        assert_eq!(action.outcome, Outcome::Transmitting);

        let mut queued = send();
        queued.tick(now + CHECK_AFTER);
        queued.observe(&content("DL1XX SNR -05"), now);
        assert_eq!(queued.outcome, Outcome::Queued);
        // Nadawanie długo po poleceniu to już nie ta wiadomość.
        queued.observe(&Js8Event::Transmits(true), now + START_WAIT * 2);
        assert_eq!(queued.outcome, Outcome::Queued);
    }

    #[test]
    fn v160_4a_a_broken_connection_means_unknown() {
        let now = Instant::now();
        for command in [
            Js8Command::Send("K1ABC HI".to_string()),
            Js8Command::Heartbeat,
        ] {
            let mut action = passed(command.clone(), now);
            action.observe(&Js8Event::Disconnected, now);
            assert_eq!(action.outcome, Outcome::Unknown);
            action.observe(&Js8Event::Connected, now);
            action.observe(&Js8Event::Transmits(true), now);
            assert!(!action.tick(now + START_WAIT));
            assert_eq!(action.outcome, Outcome::Unknown, "nothing is repeated");

            let mut waiting = Js8Action::new(4, command);
            waiting.observe(&Js8Event::Delivery(4, Delivery::Unknown), now);
            assert_eq!(waiting.outcome, Outcome::Unknown);
        }
    }

    #[test]
    fn v160_4a_stopping_is_confirmed_by_the_state() {
        let now = Instant::now();
        let mut action = passed(Js8Command::Halt, now);
        assert_eq!(action.outcome, Outcome::HaltPassed);
        action.observe(&Js8Event::Transmits(true), now);
        assert_eq!(
            action.outcome,
            Outcome::HaltPassed,
            "it may still be ending"
        );
        action.observe(&Js8Event::Transmits(true), now + ANSWER_WAIT);
        assert_eq!(action.outcome, Outcome::StillTransmits);
        action.observe(&Js8Event::Transmits(false), now + ANSWER_WAIT);
        assert_eq!(action.outcome, Outcome::Halted);
    }
}
