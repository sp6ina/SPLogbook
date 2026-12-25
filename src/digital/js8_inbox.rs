// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wiadomości i stacje słyszane przez JS8Call. Czysta logika, bez sieci, zegara i dysku: lista
//! żyje do końca pracy programu.

use crate::core::worked_squares::Square;
use crate::digital::js8_protocol::{Js8Message, int_of, value_as_u64_hz};
use std::collections::VecDeque;

/// Najwięcej wiadomości na liście; najstarsza znika.
pub const MAX_MESSAGES: usize = 300;
/// Najwięcej słyszanych stacji; znika ta, która milczy najdłużej.
pub const MAX_STATIONS: usize = 300;
/// Najdłuższa przechowywana treść (znaki); dalszy ciąg jest ucięty i oznaczony.
pub const MAX_TEXT: usize = 1_000;
/// Najdłuższy znak albo grupa; dłuższy tekst nie jest nadawcą.
const MAX_CALL: usize = 20;

/// Dokąd należy wiadomość.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Audience {
    Me,
    MyGroup,
    Other,
}

/// Wiadomość złożona przez JS8Call (`RX.DIRECTED`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directed {
    pub from: String,
    pub to: String,
    /// Polecenie JS8 bez spacji (`SNR?`, `MSG`); puste dla zwykłego tekstu.
    pub command: String,
    /// Treść bez nadawcy, adresata i znaku końca.
    pub text: String,
    /// JS8Call odebrał koniec wiadomości.
    pub complete: bool,
    /// Treść dłuższa niż [`MAX_TEXT`].
    pub cut: bool,
    pub snr: Option<i32>,
    pub grid: Option<String>,
    /// Częstotliwość sygnału (wybierana i przesunięcie).
    pub freq_hz: u64,
    /// Chwila odbioru (s, UTC).
    pub at: i64,
}

/// Stacja słyszana przez JS8Call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub call: String,
    /// Tylko naprawdę odebrany lokator.
    pub grid: Option<String>,
    pub snr: Option<i32>,
    pub freq_hz: u64,
    pub at: i64,
}

fn call_of(message: &Js8Message, name: &str) -> Option<String> {
    message
        .text(name)
        .map(|call| call.to_uppercase())
        .filter(|call| call.len() <= MAX_CALL && !call.contains(['<', '.', ' ']))
}

fn grid_of(message: &Js8Message) -> Option<String> {
    message
        .text("GRID")
        .filter(|grid| Square::of(grid).is_some())
}

fn snr_of(message: &Js8Message) -> Option<i32> {
    let snr = message.param("SNR").and_then(int_of)?;
    i32::try_from(snr)
        .ok()
        .filter(|snr| (-60..=60).contains(snr))
}

fn freq_of(message: &Js8Message) -> u64 {
    let hz = |name| message.param(name).and_then(value_as_u64_hz);
    let summed = || {
        let offset = message.param("OFFSET").and_then(int_of).unwrap_or(0);
        hz("DIAL")?.checked_add_signed(offset)
    };
    hz("FREQ").or_else(summed).unwrap_or(0)
}

impl Heard {
    /// Stacja z `RX.SPOT` (`CALL`) albo `RX.DIRECTED` (`FROM`).
    #[must_use]
    pub fn of(message: &Js8Message, at: i64) -> Option<Self> {
        let name = match message.msg_type.as_str() {
            "RX.SPOT" => "CALL",
            "RX.DIRECTED" => "FROM",
            _ => return None,
        };
        Some(Self {
            call: call_of(message, name)?,
            grid: grid_of(message),
            snr: snr_of(message),
            freq_hz: freq_of(message),
            at,
        })
    }
}

impl Directed {
    /// Wiadomość z `RX.DIRECTED`; heartbeat to tylko znak życia stacji, a nie wiadomość.
    #[must_use]
    pub fn of(message: &Js8Message, at: i64) -> Option<Self> {
        if message.msg_type != "RX.DIRECTED" {
            return None;
        }
        let (from, to) = (call_of(message, "FROM")?, call_of(message, "TO")?);
        let command = message.text("CMD").unwrap_or_default();
        if matches!(command.as_str(), "HB" | "HEARTBEAT") {
            return None;
        }
        let whole = message
            .text("TEXT")
            .or_else(|| Some(message.value.as_str()?.trim().to_string()))
            .unwrap_or_default();
        // Starsza wersja powtarza nagłówek „NADAWCA: ADRESAT POLECENIE” w treści.
        let header = format!("{from}: ");
        let body = whole.strip_prefix(&header).map_or(whole.as_str(), |rest| {
            let rest = rest.strip_prefix(to.as_str()).unwrap_or(rest).trim_start();
            rest.strip_prefix(command.as_str()).unwrap_or(rest)
        });
        let ended = body.trim_end().trim_end_matches('♢');
        let complete = ended.len() != body.trim_end().len();
        let text: String = ended.trim().chars().take(MAX_TEXT).collect();
        Some(Self {
            cut: text.len() < ended.trim().len(),
            text,
            complete,
            snr: snr_of(message),
            grid: grid_of(message),
            freq_hz: freq_of(message),
            at,
            from,
            to,
            command,
        })
    }
}

/// Bez dopisków: `SP6INA/P` i `DL/SP6INA` to ta sama stacja co `SP6INA`.
fn same_station(a: &str, b: &str) -> bool {
    let base = |call: &str| {
        let parts = call.trim().split('/');
        let base = parts.max_by_key(|part| part.len());
        base.unwrap_or_default().to_ascii_uppercase()
    };
    !base(a).is_empty() && base(a) == base(b)
}

/// Do kogo jest wiadomość wysłana do `to`.
#[must_use]
pub fn audience(to: &str, my_calls: &[&str], my_groups: &[String]) -> Audience {
    if my_calls.iter().any(|mine| same_station(to, mine)) {
        return Audience::Me;
    }
    let bare = |group: &str| group.trim().trim_start_matches('@').to_uppercase();
    let group = to.starts_with('@') && my_groups.iter().any(|mine| bare(mine) == bare(to));
    if group {
        Audience::MyGroup
    } else {
        Audience::Other
    }
}

/// Pozycja listy wiadomości.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub message: Directed,
    pub audience: Audience,
    pub read: bool,
}

/// Wiadomości od najnowszej i stacje.
#[derive(Debug, Clone, Default)]
pub struct Inbox {
    items: VecDeque<Item>,
    stations: Vec<Heard>,
    next_number: u64,
    /// Rośnie po każdej zmianie.
    version: u64,
}

impl Inbox {
    #[must_use]
    pub const fn items(&self) -> &VecDeque<Item> {
        &self.items
    }

    #[must_use]
    pub fn stations(&self) -> &[Heard] {
        &self.stations
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Ile wiadomości do operatora czeka na przeczytanie.
    #[must_use]
    pub fn unread(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    /// Dodaje wiadomość; nieprzeczytana jest tylko ta do operatora.
    pub fn add(&mut self, message: Directed, audience: Audience) -> u64 {
        self.next_number += 1;
        self.version += 1;
        self.items.push_front(Item {
            number: self.next_number,
            message,
            audience,
            read: audience != Audience::Me,
        });
        self.items.truncate(MAX_MESSAGES);
        self.next_number
    }

    /// Operator widzi listę.
    pub fn mark_read(&mut self) {
        for item in &mut self.items {
            self.version += u64::from(!item.read);
            item.read = true;
        }
    }

    /// Ostatni sygnał stacji; lokator i raport zostają, gdy nowy sygnał ich nie ma.
    pub fn hear(&mut self, mut heard: Heard) {
        self.version += 1;
        let known = self.stations.iter().position(|old| old.call == heard.call);
        if let Some(at) = known {
            let old = self.stations.remove(at);
            heard.grid = heard.grid.or(old.grid);
            heard.snr = heard.snr.or(old.snr);
        }
        self.stations.insert(0, heard);
        self.stations.truncate(MAX_STATIONS);
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.stations.clear();
        self.version += 1;
    }
}

#[cfg(test)]
#[path = "js8_inbox_tests.rs"]
mod tests;
