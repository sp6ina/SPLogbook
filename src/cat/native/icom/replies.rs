// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Przypisanie odpowiedzi CI-V do poleceń (`v1.6.0` 5A, `3.8`).
//!
//! `FB` (przyjęte) i `FA` (odrzucone) nie mówią, którego polecenia dotyczą. Radio odpowiada
//! jednak po kolei, a na każdą ramkę daje jedną odpowiedź: dane na odczyt, `FB` na zapis albo
//! `FA`. Dlatego każde wysłane polecenie dostaje tu wpis, a odpowiedź należy do najstarszego
//! wpisu, który może ją dostać. Odpowiedź dla wpisu porzuconego (limit czasu, przerwanie przez
//! `PTT OFF`) jest pomijana, zamiast potwierdzać następne polecenie.
//!
//! **Kiedy odpowiedź jest uznana za straconą** (żeby liczenie nie przesunęło się na zawsze):
//!
//! 1. przyszła odpowiedź na nowsze polecenie,
//! 2. minęło [`LOST_AFTER`] od porzucenia polecenia,
//! 3. sterownik zapytał o wartość i dostał ją: dane zawsze niosą numer polecenia, więc
//!    odpowiedź na odczyt rozlicza wszystko, co było przed nim.
//!
//! **Echo.** Gdy w tej sesji widać było echo własnej ramki, odpowiedź może należeć tylko do
//! polecenia, którego echo już przyszło.

use std::collections::VecDeque;
use std::time::Duration;
use tokio::time::Instant;

use crate::cat::native::icom::codec::IcomCiVFrame;

/// Po tym czasie nikt już nie czeka na odpowiedź porzuconego polecenia. Radio odpowiada w
/// kilkadziesiąt milisekund, więc sekunda obejmuje także zajętą magistralę.
pub(crate) const LOST_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Sent {
    frame: IcomCiVFrame,
    is_read: bool,
    /// Ramka wyszła w całości albo zostanie dokończona przed następną.
    written: bool,
    echoed: bool,
    abandoned_at: Option<Instant>,
    /// Następny wpis to ten sam odczyt, zadany jeszcze raz: każda odpowiedź jest właściwa.
    repeated: bool,
}

/// Czyja jest odebrana odpowiedź.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    /// Polecenia, na które czekamy.
    Current,
    /// Wcześniejszego, porzuconego polecenia.
    Earlier,
    /// Żadnego znanego: podwójna albo spóźniona ponad [`LOST_AFTER`].
    Nobody,
}

/// Polecenia bez odpowiedzi, od najstarszego.
#[derive(Debug, Default)]
pub(crate) struct CivReplies {
    sent: VecDeque<Sent>,
    /// W tej sesji widać echo własnych ramek (ustawienie radia lub przewodu).
    echo: bool,
}

impl CivReplies {
    /// Zaczyna nowe polecenie; poprzednie bez odpowiedzi zostaje porzucone.
    ///
    /// Powtórkę tego samego odczytu zaczyna [`CivReplies::repeat_read`].
    pub(crate) fn begin(&mut self, frame: IcomCiVFrame, is_read: bool) {
        let now = Instant::now();
        if let Some(last) = self.sent.back_mut() {
            last.abandoned_at.get_or_insert(now);
        }
        self.forget_lost(now);
        self.sent.push_back(Sent {
            frame,
            is_read,
            written: false,
            echoed: false,
            abandoned_at: None,
            repeated: false,
        });
    }

    /// Zadaje bieżący odczyt jeszcze raz. Odpowiedź na poprzednie zadanie też jest właściwa.
    pub(crate) fn repeat_read(&mut self) {
        if let Some(last) = self.sent.back_mut() {
            last.repeated = true;
            let frame = last.frame.clone();
            self.begin(frame, true);
        }
    }

    /// Kolizja na magistrali: radio porzuciło ostatnią ramkę, więc odpowiedzi na nią nie będzie.
    pub(crate) fn collided(&mut self) {
        self.sent.pop_back();
    }

    pub(crate) fn written(&mut self) {
        if let Some(last) = self.sent.back_mut() {
            last.written = true;
        }
    }

    /// Ostatnia ramka nie zaczęła wychodzić i nie wyjdzie: odpowiedzi na nią nie będzie.
    pub(crate) fn forget_unwritten(&mut self) {
        if self.sent.back().is_some_and(|last| !last.written) {
            self.sent.pop_back();
        }
    }

    pub(crate) fn echo(&mut self, frame: &IcomCiVFrame) {
        self.echo = true;
        if let Some(sent) = self
            .sent
            .iter_mut()
            .find(|sent| !sent.echoed && sent.frame == *frame)
        {
            sent.echoed = true;
        }
    }

    /// Limit czasu bieżącego polecenia. Brak echa znaczy, że radio przestało je odsyłać.
    pub(crate) fn timed_out(&mut self) {
        if self.sent.back().is_some_and(|last| !last.echoed) {
            self.echo = false;
        }
    }

    /// Rozlicza odpowiedź radia skierowaną do programu.
    pub(crate) fn claim(&mut self, reply: &IcomCiVFrame) -> Owner {
        self.forget_lost(Instant::now());
        let echo = self.echo;
        let Some(index) = self.sent.iter().position(|sent| {
            let answers = if reply.is_nak() {
                true
            } else if reply.is_ack() {
                !sent.is_read
            } else {
                sent.is_read
                    && sent.frame.command == reply.command
                    && sent.frame.subcommand == reply.subcommand
            };
            answers && (sent.echoed || !echo)
        }) else {
            return Owner::Nobody;
        };
        let current = self.sent.back().is_some_and(|s| s.abandoned_at.is_none())
            && self
                .sent
                .iter()
                .skip(index)
                .rev()
                .skip(1)
                .all(|sent| sent.repeated);
        self.sent.drain(..=index);
        if current {
            Owner::Current
        } else {
            Owner::Earlier
        }
    }

    fn forget_lost(&mut self, now: Instant) {
        self.sent.retain(|sent| {
            sent.abandoned_at
                .is_none_or(|since| now.saturating_duration_since(since) < LOST_AFTER)
        });
    }
}
