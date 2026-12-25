// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Droga między programem a wątkiem JS8Call: polecenia operatora w jedną stronę, zdarzenia
//! w drugą. Polecenia nie czekają na połączenie: czego nie da się przekazać od razu, to
//! przepada z jasnym wynikiem i nigdy nie wychodzi później samo.

use super::js8_inbox::{Directed, Heard};
use super::js8_protocol::{Js8Command, Js8Config, Js8Message, config_of, encode_command};
use std::io::Write;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

/// Najwięcej poleceń w drodze; następne są odrzucane od razu.
const MAX_COMMANDS: usize = 8;
/// Najwięcej zdarzeń czekających na okno; nadmiar przepada z wpisem w logu.
const MAX_EVENTS: usize = 1_000;
/// Polecenie starsze niż tyle nie wychodzi.
const COMMAND_LIFE: Duration = Duration::from_secs(3);

/// Polecenie z numerem i chwilą kliknięcia.
#[derive(Debug, Clone)]
pub struct Js8Order {
    pub number: u64,
    pub command: Js8Command,
    pub at: Instant,
}

/// Co stało się z poleceniem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Zapisane w całości do połączenia.
    Passed,
    /// Nie wyszło: brak połączenia albo za późno.
    NotSent,
    /// Adres JS8Call jest poza tym komputerem, a polecenie mogłoby nadać.
    NotLocal,
    /// Połączenie zerwało się przy zapisie: nie wiadomo, czy JS8Call je dostał.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Js8Event {
    Directed(Directed),
    Heard(Heard),
    Config(Js8Config),
    /// Czy JS8Call nadaje.
    Transmits(bool),
    /// Zawartość pola nadawania JS8Call.
    Box(String),
    Info(String),
    Status(String),
    Delivery(u64, Delivery),
    Connected,
    Disconnected,
}

/// Strona programu.
#[derive(Debug)]
pub struct Js8Remote {
    orders: SyncSender<Js8Order>,
    pub events: Receiver<Js8Event>,
}

impl Js8Remote {
    /// `false`, gdy kolejka jest pełna albo wątek się skończył; polecenie wtedy przepadło.
    #[must_use]
    pub fn order(&self, number: u64, command: Js8Command) -> bool {
        let at = Instant::now();
        let order = Js8Order {
            number,
            command,
            at,
        };
        self.orders.try_send(order).is_ok()
    }
}

/// Strona wątku.
#[derive(Debug)]
pub struct Js8Link {
    orders: Receiver<Js8Order>,
    events: SyncSender<Js8Event>,
}

#[must_use]
pub fn js8_link() -> (Js8Remote, Js8Link) {
    let (orders, taken) = sync_channel(MAX_COMMANDS);
    let (sent, events) = sync_channel(MAX_EVENTS);
    let link = Js8Link {
        orders: taken,
        events: sent,
    };
    (Js8Remote { orders, events }, link)
}

impl Js8Link {
    pub(super) fn tell(&self, event: Js8Event) {
        if matches!(self.events.try_send(event), Err(TrySendError::Full(_))) {
            log::warn!("JS8Call: an event was dropped, {MAX_EVENTS} are waiting");
        }
    }

    /// Odrzuca polecenia sprzed połączenia: nic nie wychodzi z opóźnieniem.
    pub(super) fn drop_orders(&self) {
        for order in self.orders.try_iter() {
            self.tell(Js8Event::Delivery(order.number, Delivery::NotSent));
        }
    }

    /// Zapisuje czekające polecenia, każde najwyżej raz. `false`: połączenie się zerwało.
    pub(crate) fn write_orders(
        &self,
        writer: &mut impl Write,
        local: bool,
        mut next_id: impl FnMut() -> i64,
    ) -> bool {
        for order in self.orders.try_iter() {
            let (delivery, alive) = if order.at.elapsed() > COMMAND_LIFE {
                (Delivery::NotSent, true)
            } else if order.command.transmits() && !local {
                (Delivery::NotLocal, true)
            } else {
                let line = encode_command(&order.command, next_id());
                let written = writer.write_all(line.as_bytes()).is_ok();
                let delivery = if written {
                    Delivery::Passed
                } else {
                    Delivery::Unknown
                };
                (delivery, written)
            };
            self.tell(Js8Event::Delivery(order.number, delivery));
            if !alive {
                return false;
            }
        }
        true
    }

    /// Zdarzenia z odebranej wiadomości.
    pub(super) fn received(&self, message: &Js8Message, at: i64) {
        if let Some(heard) = Heard::of(message, at) {
            self.tell(Js8Event::Heard(heard));
        }
        if let Some(directed) = Directed::of(message, at) {
            self.tell(Js8Event::Directed(directed));
        }
        if let Some(config) = config_of(message) {
            self.tell(Js8Event::Config(config));
        }
        let value = || {
            let text = message.value.as_str().unwrap_or_default();
            text.chars().take(2_000).collect::<String>()
        };
        let flag = |name| message.param(name).and_then(serde_json::Value::as_bool);
        match message.msg_type.as_str() {
            "TX.TEXT" => self.tell(Js8Event::Box(value())),
            "STATION.INFO" => self.tell(Js8Event::Info(value())),
            // Bez zapytania `STATION.STATUS` niesie częstotliwość, a nie tekst operatora.
            "STATION.STATUS" if message.id().is_some_and(|id| id > 0) => {
                self.tell(Js8Event::Status(value()));
            }
            // `RIG.PTT` wysyła każda wersja, a odpowiedź na pytanie tylko nowsza.
            "RIG.PTT" | "RIG.PTT_STATUS" => {
                if let Some(on) = flag("PTT") {
                    self.tell(Js8Event::Transmits(on));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "js8_link_tests.rs"]
mod tests;
