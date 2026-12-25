// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lista użytkowników LoTW z pliku ARRL `lotw-user-activity.csv` (`v1.6.0` #1, `1D`).
//!
//! Format według <https://lotw.arrl.org/lotw-help/developer-query-lotw-users/>: wiersze
//! `znak,RRRR-MM-DD,GG:MM:SS` w UTC, bez nagłówka. Plik jest czytany strumieniowo, a w pamięci
//! zostaje 12 bajtów na znak: sam znak i dzień ostatniego wysłania. Uszkodzone wiersze są
//! pomijane i liczone.

use crate::core::prefix::PrefixMatcher;
use jiff::civil::Date;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Read};
use std::path::Path;

/// Nazwa pliku w katalogu baz.
pub const FILE_NAME: &str = "lotw-user-activity.csv";
/// Największy przyjmowany plik.
pub const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Największa liczba wierszy.
pub const MAX_LINES: usize = 1_000_000;
/// Dłuższy wiersz jest uszkodzony; jego reszta jest pomijana.
const MAX_LINE_BYTES: usize = 64;
/// Najkrótszy wiersz: znak z trzech liter, data, godzina, przecinki i LF.
const MIN_LINE_BYTES: u64 = 24;
/// Najdłuższy znak, który mieści się w kluczu ([`pack`]).
const PACKED_CHARS: usize = 12;
const MAX_CALL_CHARS: usize = 20;
const EPOCH: Date = jiff::civil::date(2000, 1, 1);

/// Dlaczego nie ma listy z pliku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotwListError {
    Missing,
    Io(String),
    /// Plik większy niż [`MAX_FILE_BYTES`] albo z większą liczbą wierszy niż [`MAX_LINES`].
    TooLarge,
    /// Mniej dobrych wierszy niż uszkodzonych (np. strona HTML zamiast listy).
    NotAList,
}

impl From<io::Error> for LotwListError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            _ => Self::Io(error.to_string()),
        }
    }
}

/// Odpowiedź na pytanie o znak. Lista ARRL nie opisuje znaków z dodatkami, więc `SP6INA` z
/// listy nie znaczy, że `SP6INA/P` też wysyła do LoTW.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LotwUser {
    /// Dokładnie ten znak jest na liście.
    Exact(Date),
    /// Na liście jest tylko znak bez `/P`, `/M` itp.
    BaseCall(Date),
}

impl LotwUser {
    /// Dzień ostatniego wysłania.
    #[must_use]
    pub const fn last_upload(self) -> Date {
        match self {
            Self::Exact(date) | Self::BaseCall(date) => date,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    /// Znak z [`pack`]; dwie połowy, żeby wpis miał 12 bajtów zamiast 16.
    call: [u32; 2],
    /// Dni od [`EPOCH`].
    day: u16,
}

/// Lista użytkowników LoTW w pamięci, tylko do odczytu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LotwUsers {
    /// Posortowane po znaku, każdy znak raz.
    entries: Vec<Entry>,
    /// Znaki dłuższe niż [`PACKED_CHARS`].
    long: BTreeMap<String, u16>,
    /// Ile wierszy pominięto jako uszkodzone.
    skipped: usize,
}

/// Znak jako liczba w systemie o podstawie 38 (A–Z, 0–9, `/`); `None` dla innych znaków i dla
/// znaków dłuższych niż [`PACKED_CHARS`].
fn pack(call: &str) -> Option<[u32; 2]> {
    if call.is_empty() || call.len() > PACKED_CHARS {
        return None;
    }
    let packed = call.bytes().try_fold(0u64, |packed, byte| {
        let digit = match byte.to_ascii_uppercase() {
            letter @ b'A'..=b'Z' => letter - b'A' + 1,
            digit @ b'0'..=b'9' => digit - b'0' + 27,
            b'/' => 37,
            _ => return None,
        };
        Some(packed * 38 + u64::from(digit))
    })?;
    Some([(packed >> 32) as u32, packed as u32])
}

/// Czy tekst wygląda na znak stacji.
pub(super) fn is_call(call: &str) -> bool {
    (3..=MAX_CALL_CHARS).contains(&call.len())
        && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
        && call.bytes().any(|b| b.is_ascii_digit())
}

/// Dni od [`EPOCH`]; `None` dla wcześniejszych.
pub(super) fn day_number(date: Date) -> Option<u16> {
    u16::try_from((date - EPOCH).get_days()).ok()
}

/// Znak i dzień z jednego wiersza.
fn parse_line(line: &str) -> Option<(&str, u16)> {
    let mut fields = line.split(',');
    let (call, date, time) = (fields.next()?, fields.next()?, fields.next()?);
    let call = call.trim();
    let time = time.trim().parse::<jiff::civil::Time>();
    if !is_call(call) || fields.next().is_some() || time.is_err() {
        return None;
    }
    Some((call, day_number(date.trim().parse().ok()?)?))
}

impl LotwUsers {
    /// Wczytuje plik; `Missing`, gdy go nie ma.
    pub fn load(path: &Path) -> Result<Self, LotwListError> {
        let file = std::fs::File::open(path)?;
        let bytes = file.metadata()?.len();
        if bytes > MAX_FILE_BYTES {
            return Err(LotwListError::TooLarge);
        }
        Self::read(io::BufReader::with_capacity(64 * 1024, file), bytes)
    }

    /// Czyta listę ze strumienia. `size_hint` to rozmiar w bajtach: miejsce jest rezerwowane raz,
    /// żeby rosnąca tablica nie podwajała szczytu pamięci.
    pub fn read(input: impl BufRead, size_hint: u64) -> Result<Self, LotwListError> {
        Self::read_with(input, size_hint, parse_line)
    }

    /// Jak [`Self::read`], z wierszami czytanymi przez `parse`.
    pub(super) fn read_with(
        mut input: impl BufRead,
        size_hint: u64,
        parse: fn(&str) -> Option<(&str, u16)>,
    ) -> Result<Self, LotwListError> {
        let expected = (size_hint.min(MAX_FILE_BYTES) / MIN_LINE_BYTES) as usize;
        let mut users = Self {
            entries: Vec::with_capacity(expected.min(MAX_LINES)),
            ..Self::default()
        };
        let mut line = Vec::with_capacity(MAX_LINE_BYTES);
        let (mut bytes, mut lines) = (0u64, 0usize);
        loop {
            line.clear();
            let limit = MAX_LINE_BYTES as u64;
            let read = input.by_ref().take(limit).read_until(b'\n', &mut line)?;
            if read == 0 {
                break;
            }
            bytes += read as u64;
            lines += 1;
            let complete = line.ends_with(b"\n") || (read as u64) < limit;
            if !complete {
                bytes += input.skip_until(b'\n')? as u64;
            }
            if bytes > MAX_FILE_BYTES || lines > MAX_LINES {
                return Err(LotwListError::TooLarge);
            }
            let text = std::str::from_utf8(&line).unwrap_or_default().trim_end();
            if text.is_empty() && complete && line.len() <= 2 {
                continue;
            }
            match parse(text).filter(|_| complete) {
                Some((call, day)) => users.add(call, day),
                None => users.skipped += 1,
            }
        }
        // Ten sam znak kilka razy: zostaje najpóźniejszy dzień.
        users.entries.sort_unstable_by(|a, b| b.cmp(a));
        users.entries.dedup_by_key(|entry| entry.call);
        users.entries.reverse();
        users.entries.shrink_to_fit();
        if users.is_empty() || users.skipped > users.len() {
            return Err(LotwListError::NotAList);
        }
        Ok(users)
    }

    fn add(&mut self, call: &str, day: u16) {
        if let Some(call) = pack(call) {
            self.entries.push(Entry { call, day });
        } else {
            let known = self.long.entry(call.to_ascii_uppercase()).or_default();
            *known = day.max(*known);
        }
    }

    /// Liczba znaków na liście.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len() + self.long.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Ile wierszy pominięto jako uszkodzone.
    #[must_use]
    pub const fn skipped(&self) -> usize {
        self.skipped
    }

    fn exact(&self, call: &str) -> Option<Date> {
        let day = match pack(call) {
            Some(call) => {
                let index = self.entries.binary_search_by_key(&call, |entry| entry.call);
                self.entries[index.ok()?].day
            }
            None => *self.long.get(&call.to_ascii_uppercase())?,
        };
        EPOCH.checked_add(jiff::Span::new().days(day)).ok()
    }

    /// Szuka dokładnego znaku, a gdy go nie ma — znaku bez `/P`, `/M` itp.
    #[must_use]
    pub fn find(&self, call: &str) -> Option<LotwUser> {
        let call = call.trim();
        if let Some(date) = self.exact(call) {
            return Some(LotwUser::Exact(date));
        }
        let upper = call.to_ascii_uppercase();
        let base = PrefixMatcher::strip_operational_suffixes(&upper);
        if base.len() == upper.len() {
            return None;
        }
        self.exact(base).map(LotwUser::BaseCall)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use std::fmt::Write as _;

    fn read(text: &str) -> Result<LotwUsers, LotwListError> {
        LotwUsers::read(text.as_bytes(), text.len() as u64)
    }

    #[test]
    fn v160_1d_the_arrl_format_is_read() {
        let users = read("SP6INA,2026-12-20,10:11:12\nW1AW,2013-02-25,00:00:01\n").unwrap();
        assert_eq!((users.len(), users.skipped()), (2, 0));
        assert_eq!(
            users.find("sp6ina "),
            Some(LotwUser::Exact(date(2026, 12, 20)))
        );
        assert_eq!(users.find("W1AW"), Some(LotwUser::Exact(date(2013, 2, 25))));
        assert_eq!(users.find("W1A"), None);
        assert_eq!(users.find("W1AWW"), None);
        assert_eq!(users.find(""), None);
    }

    /// Znak z dodatkiem i znak podstawowy to dwie różne odpowiedzi.
    #[test]
    fn v160_1d_a_portable_call_is_a_separate_answer() {
        let users = read("SP6INA,2026-12-20,10:11:12\nK1ABC/P,2020-01-02,00:00:00\n").unwrap();
        let base = date(2026, 12, 20);
        assert_eq!(users.find("SP6INA/P"), Some(LotwUser::BaseCall(base)));
        assert_eq!(users.find("SP6INA/QRP/P"), Some(LotwUser::BaseCall(base)));
        assert_eq!(
            users.find("K1ABC/P"),
            Some(LotwUser::Exact(date(2020, 1, 2)))
        );
        assert_eq!(users.find("K1ABC"), None, "tylko /P jest na liście");
        assert_eq!(users.find("DL/SP6INA"), None, "inny kraj to nie dodatek");
    }

    #[test]
    fn v160_1d_damaged_lines_are_skipped_and_counted() {
        let long_line = "X".repeat(500);
        let text = format!(
            "SP6INA,2026-12-20,10:11:12\r\nSP1,2026-13-01,00:00:00\n\n{long_line}\n\
             SP2AB,1999-12-31,00:00:00\nSP3AB,2026-01-01\nK1ABC,2024-02-29,23:59:59\n\
             NOCALL,2024-02-29,23:59:59\nSP4AB,2026-01-01,00:00:00,1\nSP5AB,2026-01-01,00:00:00\n\
             \u{17c}1ABC,2026-01-01,00:00:00\nW1AW,2026-01-01,00:00:00\nW2AW,2026-01-01,00:00:00\n\
             W3AW,2026-01-01,00:00:00\nVP2E/SP6INA/QRP,2026-05-06,00:00:00"
        );
        let users = read(&text).unwrap();
        assert_eq!((users.len(), users.skipped()), (7, 7));
        assert_eq!(
            users.find("VP2E/SP6INA/QRP"),
            Some(LotwUser::Exact(date(2026, 5, 6))),
            "długi znak i ostatni wiersz bez LF"
        );
        assert_eq!(
            users.find("K1ABC"),
            Some(LotwUser::Exact(date(2024, 2, 29)))
        );
    }

    #[test]
    fn v160_1d_the_latest_upload_of_a_call_wins() {
        let users = read(
            "SP6INA,2026-12-20,10:11:12\nSP6INA,2026-12-23,00:00:00\nSP6INA,2020-01-01,00:00:00\n",
        )
        .unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(
            users.find("SP6INA"),
            Some(LotwUser::Exact(date(2026, 12, 23)))
        );
    }

    #[test]
    fn v160_1d_a_wrong_file_is_refused() {
        assert_eq!(read(""), Err(LotwListError::NotAList));
        assert_eq!(
            read("<html>\n<body>\nSP6INA,2026-12-20,10:11:12\n</body>\n"),
            Err(LotwListError::NotAList)
        );
        let too_many = "SP6INA,2026-12-20,10:11:12\n".repeat(MAX_LINES + 1);
        assert_eq!(read(&too_many), Err(LotwListError::TooLarge));
        let missing = std::env::temp_dir().join("splogbook-no-such-lotw-list.csv");
        assert_eq!(LotwUsers::load(&missing), Err(LotwListError::Missing));
    }

    /// Różne znaki mają różne klucze, a kolejność w pliku nie ma znaczenia.
    #[test]
    fn v160_1d_every_call_of_a_large_list_is_found() {
        let call = |i: usize| {
            let letters: String = [i / 676 % 26, i / 26 % 26, i % 26]
                .map(|n| char::from(b'A' + n as u8))
                .iter()
                .collect();
            format!("K{}{letters}", i / 17_576)
        };
        let mut text = String::new();
        for i in (0..50_000).rev() {
            let (month, day) = (i % 12 + 1, i % 28 + 1);
            let _ = writeln!(text, "{},2025-{month:02}-{day:02},00:00:00", call(i));
        }
        let users = read(&text).unwrap();
        assert_eq!((users.len(), users.skipped()), (50_000, 0));
        assert_eq!(std::mem::size_of::<Entry>(), 12);
        for i in 0..50_000 {
            let day = date(2025, (i % 12 + 1) as i8, (i % 28 + 1) as i8);
            assert_eq!(
                users.find(&call(i)),
                Some(LotwUser::Exact(day)),
                "{}",
                call(i)
            );
        }
    }
}
