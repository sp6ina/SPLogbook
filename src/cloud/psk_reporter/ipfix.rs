// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pakiet zgłoszeń PSK Reporter: IPFIX (RFC 5101) w uproszczonej postaci opisanej na
//! <https://pskreporter.info/pskdev.html>.
//!
//! Przykłady fragmentów na tej stronie mają w emisji bajty `50 53 4C` („PSL”), a kompletny
//! pakiet poprawne `50 53 4B` („PSK”); wzorcem jest kompletny pakiet.

/// Pola tekstowe mają jednobajtową długość; 255 zapowiada długość dwubajtową.
const MAX_TEXT_BYTES: usize = 254;
/// Pakiet mieści się w jednej ramce Ethernet, więc nie jest dzielony po drodze.
pub const MAX_PACKET_BYTES: usize = 1400;
const HEADER_BYTES: usize = 16;

const RECEIVER_LINK: u16 = 0x9992;
const SENDER_LINK: u16 = 0x9993;
/// Zgłoszenia z lokatorem mają inny opis pól, więc i inny numer.
const LOCATED_SENDER_LINK: u16 = 0x9994;

const CALLSIGN: u16 = 0x8001;
const RECEIVER_CALLSIGN: u16 = 0x8002;
const LOCATOR: u16 = 0x8003;
const RECEIVER_LOCATOR: u16 = 0x8004;
const FREQUENCY: u16 = 0x8005;
const SOFTWARE: u16 = 0x8008;
const MODE: u16 = 0x800A;
const SOURCE: u16 = 0x800B;
/// Jedyne pole ze zwykłej listy IANA, bez numeru organizacji.
const START_SECONDS: u16 = 0x0096;
const VARIABLE: u16 = 0xFFFF;
/// Numer organizacji przyznany autorowi PSK Reporter.
const ENTERPRISE: u32 = 30351;

/// Stacja zgłaszająca.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Station {
    pub callsign: String,
    pub locator: String,
    pub software: String,
}

/// Jedno zgłoszenie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderRecord {
    pub callsign: String,
    pub frequency_hz: u32,
    pub mode: String,
    pub information_source: u8,
    pub locator: Option<String>,
    pub at: u32,
}

/// Które opisy pól dołączyć; serwis je zapamiętuje, więc nie są potrzebne w każdym pakiecie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Descriptors {
    pub receiver: bool,
    pub plain: bool,
    pub located: bool,
}

/// Numeracja pakietu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub sent_at: u32,
    pub sequence: u32,
    pub session: u32,
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// Tekst z bajtem długości, ucięty na granicy znaku.
fn put_text(out: &mut Vec<u8>, text: &str) {
    let mut end = text.len().min(MAX_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push(u8::try_from(end).unwrap_or(0));
    out.extend_from_slice(&text.as_bytes()[..end]);
}

/// Dopisuje blok: numer, długość z nagłówkiem i dopełnieniem, treść, zera do 4 bajtów.
fn put_block(out: &mut Vec<u8>, link: u16, content: &[u8]) {
    let length = (content.len() + 4).next_multiple_of(4);
    put_u16(out, link);
    put_u16(out, u16::try_from(length).unwrap_or(u16::MAX));
    out.extend_from_slice(content);
    out.resize(out.len() + length - 4 - content.len(), 0);
}

fn put_descriptor(out: &mut Vec<u8>, link: u16, fields: &[(u16, u16)]) {
    // Opis stacji zgłaszającej jest „opisem z opcjami”: ma jeszcze liczbę pól zakresu.
    let receiver = link == RECEIVER_LINK;
    let mut content = Vec::new();
    put_u16(&mut content, link);
    put_u16(&mut content, u16::try_from(fields.len()).unwrap_or(0));
    if receiver {
        put_u16(&mut content, 1);
    }
    for (field, size) in fields {
        put_u16(&mut content, *field);
        put_u16(&mut content, *size);
        if *field != START_SECONDS {
            put_u32(&mut content, ENTERPRISE);
        }
    }
    put_block(out, if receiver { 3 } else { 2 }, &content);
}

fn sender_bytes(record: &SenderRecord) -> Vec<u8> {
    let mut out = Vec::new();
    put_text(&mut out, &record.callsign);
    put_u32(&mut out, record.frequency_hz);
    put_text(&mut out, &record.mode);
    out.push(record.information_source);
    if let Some(locator) = &record.locator {
        put_text(&mut out, locator);
    }
    put_u32(&mut out, record.at);
    out
}

/// Składa pakiet z tylu pierwszych zgłoszeń, ile się mieści, i mówi, ile ich weszło.
#[must_use]
pub fn encode(
    header: Header,
    descriptors: Descriptors,
    station: &Station,
    records: &[SenderRecord],
) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(MAX_PACKET_BYTES);
    put_u16(&mut out, 10);
    put_u16(&mut out, 0);
    put_u32(&mut out, header.sent_at);
    put_u32(&mut out, header.sequence);
    put_u32(&mut out, header.session);
    debug_assert_eq!(out.len(), HEADER_BYTES);

    if descriptors.receiver {
        let fields = [
            (RECEIVER_CALLSIGN, VARIABLE),
            (RECEIVER_LOCATOR, VARIABLE),
            (SOFTWARE, VARIABLE),
        ];
        put_descriptor(&mut out, RECEIVER_LINK, &fields);
    }
    if descriptors.plain {
        let fields = [
            (CALLSIGN, VARIABLE),
            (FREQUENCY, 4),
            (MODE, VARIABLE),
            (SOURCE, 1),
            (START_SECONDS, 4),
        ];
        put_descriptor(&mut out, SENDER_LINK, &fields);
    }
    if descriptors.located {
        let fields = [
            (CALLSIGN, VARIABLE),
            (FREQUENCY, 4),
            (MODE, VARIABLE),
            (SOURCE, 1),
            (LOCATOR, VARIABLE),
            (START_SECONDS, 4),
        ];
        put_descriptor(&mut out, LOCATED_SENDER_LINK, &fields);
    }

    let mut receiver = Vec::new();
    for text in [&station.callsign, &station.locator, &station.software] {
        put_text(&mut receiver, text);
    }
    put_block(&mut out, RECEIVER_LINK, &receiver);

    // Dwa bloki zgłoszeń: nagłówek i dopełnienie każdego zajmują najwyżej 7 bajtów.
    let mut room = MAX_PACKET_BYTES.saturating_sub(out.len() + 2 * 7);
    let (mut plain, mut located) = (Vec::new(), Vec::new());
    let mut taken = 0;
    for record in records {
        let bytes = sender_bytes(record);
        if bytes.len() > room {
            break;
        }
        room -= bytes.len();
        taken += 1;
        match record.locator {
            Some(_) => located.extend(bytes),
            None => plain.extend(bytes),
        }
    }
    for (link, content) in [(SENDER_LINK, plain), (LOCATED_SENDER_LINK, located)] {
        if !content.is_empty() {
            put_block(&mut out, link, &content);
        }
    }
    let length = u16::try_from(out.len()).unwrap_or(u16::MAX);
    out[2..4].copy_from_slice(&length.to_be_bytes());
    (out, taken)
}

#[cfg(test)]
#[path = "ipfix_tests.rs"]
mod tests;
