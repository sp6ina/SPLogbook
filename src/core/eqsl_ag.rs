// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lista stacji eQSL z „Authenticity Guaranteed” z pliku `AGMemberListDated.txt`
//! (`v1.6.0` #4, `4A`): tylko ich potwierdzenia liczą się do dyplomów eQSL.
//!
//! Pierwszy wiersz podaje datę listy (`List of AG members as of 25-Dec-2026 11:15 UTC - Dated`),
//! a każdy następny znak i dzień ostatniego wysłania (`SP6INA, 2026-12-20`); `0000-00-00`
//! znaczy, że dzień jest nieznany. eQSL ogłasza też listę bez dat, ale odświeża ją rzadziej.

use super::lotw_users::{LotwListError, LotwUser, LotwUsers, MAX_FILE_BYTES, day_number, is_call};
use jiff::civil::Date;
use std::io::{self, BufRead, Read};
use std::path::Path;

/// Nazwa pliku w katalogu baz.
pub const FILE_NAME: &str = "AGMemberListDated.txt";
const TITLE: &str = "List of AG members";
/// Wysłanie w nieznanym dniu.
const NO_DATE: &str = "0000-00-00";

/// Stacja z listy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgMember {
    /// Na liście jest tylko znak bez `/P`, `/M` itp. Każdy znak ma w eQSL osobne konto, więc to
    /// nie to samo.
    pub base_call: bool,
    /// Dzień ostatniego wysłania, jeśli eQSL go podaje.
    pub last_upload: Option<Date>,
}

/// Lista w pamięci, tylko do odczytu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgMembers {
    calls: LotwUsers,
    as_of: Option<Date>,
}

fn parse_line(line: &str) -> Option<(&str, u16)> {
    let (call, date) = line.split_once(',')?;
    let (call, date) = (call.trim(), date.trim());
    let day = if date == NO_DATE {
        0
    } else {
        // Dzień sprzed 2000 r. to błąd zegara stacji, a nie powód, by zgubić znak.
        day_number(date.parse().ok()?).unwrap_or(0)
    };
    is_call(call).then_some((call, day))
}

fn title_date(line: &str) -> Option<Date> {
    let rest = line.trim().strip_prefix(TITLE)?;
    let date = rest.split_whitespace().find(|word| word.contains('-'))?;
    Date::strptime("%d-%b-%Y", date).ok()
}

impl AgMembers {
    /// Wczytuje plik; `Missing`, gdy go nie ma.
    pub fn load(path: &Path) -> Result<Self, LotwListError> {
        let file = std::fs::File::open(path)?;
        let bytes = file.metadata()?.len();
        if bytes > MAX_FILE_BYTES {
            return Err(LotwListError::TooLarge);
        }
        Self::read(io::BufReader::with_capacity(64 * 1024, file), bytes)
    }

    /// Czyta listę ze strumienia o rozmiarze `size_hint` bajtów. Bez wiersza z tytułem to nie
    /// jest ta lista.
    pub fn read(mut input: impl BufRead, size_hint: u64) -> Result<Self, LotwListError> {
        let mut title = Vec::new();
        input.by_ref().take(256).read_until(b'\n', &mut title)?;
        let title = String::from_utf8_lossy(&title);
        if !title.trim_start_matches('\u{feff}').starts_with(TITLE) {
            return Err(LotwListError::NotAList);
        }
        Ok(Self {
            calls: LotwUsers::read_with(input, size_hint, parse_line)?,
            as_of: title_date(title.trim_start_matches('\u{feff}')),
        })
    }

    /// Dzień, z którego jest lista, według jej pierwszego wiersza.
    #[must_use]
    pub const fn as_of(&self) -> Option<Date> {
        self.as_of
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.calls.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    /// Ile wierszy pominięto jako uszkodzone.
    #[must_use]
    pub const fn skipped(&self) -> usize {
        self.calls.skipped()
    }

    /// Szuka dokładnego znaku, a gdy go nie ma — znaku bez `/P`, `/M` itp.
    #[must_use]
    pub fn find(&self, call: &str) -> Option<AgMember> {
        let found = self.calls.find(call)?;
        let day = found.last_upload();
        Some(AgMember {
            base_call: matches!(found, LotwUser::BaseCall(_)),
            last_upload: (day_number(day) != Some(0)).then_some(day),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn read(text: &str) -> Result<AgMembers, LotwListError> {
        AgMembers::read(text.as_bytes(), text.len() as u64)
    }

    const LIST: &str = "List of AG members as of 25-Dec-2026 11:15 UTC - Dated\r\n\
        1B/DF8AN, 2016-10-20\r\nsp6ina, 2026-12-20\r\nK1ABC, 0000-00-00\r\nK2ABC/P, 1999-01-01\r\n";

    #[test]
    fn v160_4a_the_dated_list_is_read() {
        let list = read(LIST).unwrap();
        assert_eq!((list.len(), list.skipped()), (4, 0));
        assert_eq!(list.as_of(), Some(date(2026, 12, 25)));
        let member = |base_call, last_upload| {
            Some(AgMember {
                base_call,
                last_upload,
            })
        };
        let day = Some(date(2026, 12, 20));
        assert_eq!(list.find("SP6INA"), member(false, day));
        assert_eq!(list.find("SP6INA/P"), member(true, day));
        assert_eq!(list.find("K1ABC"), member(false, None), "no known day");
        assert_eq!(list.find("K2ABC/P"), member(false, None));
        assert_eq!(list.find("K2ABC"), None);
    }

    #[test]
    fn v160_4a_a_page_or_a_damaged_file_is_not_the_list() {
        for text in [
            "",
            "<html>\nSP6INA, 2026-12-20\n</html>\n",
            "SP6INA,2026-12-20,10:11:12\n",
            "List of AG members as of 25-Dec-2026 11:15 UTC\n",
            "List of AG members as of 25-Dec-2026\n<p>error</p>\n<p>SP6INA, 2026-12-20</p>\n",
        ] {
            assert_eq!(read(text), Err(LotwListError::NotAList), "{text}");
        }
        let undated = read("List of AG members\nSP6INA, 2026-12-20\n").unwrap();
        assert_eq!(undated.as_of(), None);
        let damaged = [LIST, "\u{0}\u{1}, 2026-01-01\nK3ABC, tomorrow\nK4ABC\n"].concat();
        let damaged = read(&damaged).unwrap();
        assert_eq!((damaged.len(), damaged.skipped()), (4, 3));
    }
}
