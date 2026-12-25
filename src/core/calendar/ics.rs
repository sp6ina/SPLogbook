// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt pliku kalendarza `.ics` (RFC 5545), bez sieci i bez zegara.
//!
//! Czego plik nie mówi wprost, tego program nie zgaduje: czas bez strefy, nieznana strefa
//! i nieobsłużone powtórzenie dostają [`Doubt`], a zdarzenie zostaje na liście.

use super::recurrence::Recurrence;
use crate::core::i18n::{Msg, key};
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ToSpan};
use std::collections::HashSet;

pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_EVENTS: usize = 5000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_TEXT_CHARS: usize = 2000;
/// Najwięcej pominiętych dat jednego powtórzenia.
const MAX_EXCLUDED: usize = 1000;

/// Dlaczego pliku nie da się wczytać.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IcsError {
    /// Pliku nie da się otworzyć albo zapisać jego kopii.
    Io,
    TooLarge,
    /// To nie jest kalendarz.
    NotCalendar,
    /// Plik kończy się przed `END:VCALENDAR`.
    Truncated,
    TooManyEvents,
}

impl IcsError {
    #[must_use]
    pub fn msg(self) -> Msg {
        Msg::new(match self {
            Self::Io => key::CALENDAR_ERROR_IO,
            Self::TooLarge => key::CALENDAR_ERROR_TOO_LARGE,
            Self::NotCalendar => key::CALENDAR_ERROR_NOT_CALENDAR,
            Self::Truncated => key::CALENDAR_ERROR_TRUNCATED,
            Self::TooManyEvents => key::CALENDAR_ERROR_TOO_MANY,
        })
    }
}

/// Czego nie wiadomo o czasie zdarzenia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Doubt {
    /// Godzina bez strefy czasowej.
    NoZone,
    /// Strefa, której program nie zna.
    UnknownZone,
    /// Powtórzenie, którego program nie rozumie: widać tylko pierwszy termin.
    Recurrence,
}

/// Początek albo koniec zdarzenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    /// Cały dzień; koniec jest wyłączny.
    Day(Date),
    /// Znana chwila i strefa, w której powtarza się godzina.
    At(Timestamp, TimeZone),
    /// Godzina w nieznanej strefie.
    Local(DateTime),
}

impl When {
    /// Dzień według pliku.
    #[must_use]
    pub fn date(&self) -> Date {
        match self {
            Self::Day(date) => *date,
            Self::At(at, _) => at.to_zoned_datetime(TimeZone::UTC).date(),
            Self::Local(time) => time.date(),
        }
    }

    /// Sekundy UTC. Dni liczą się w UTC, jak w dziennikach krótkofalarskich; godzina
    /// w nieznanej strefie nie ma chwili.
    #[must_use]
    pub fn unix(&self) -> Option<i64> {
        match self {
            Self::Day(date) => utc(date.to_datetime(Time::midnight())),
            Self::At(at, _) => Some(at.as_second()),
            Self::Local(_) => None,
        }
    }

    /// Przesuwa o tyle dni kalendarza, zachowując godzinę w strefie zdarzenia.
    pub(super) fn on(&self, date: Date) -> Option<Self> {
        Some(match self {
            Self::Day(_) => Self::Day(date),
            Self::At(at, zone) => {
                let time = at.to_zoned_datetime(zone.clone()).time();
                let moved = date
                    .to_datetime(time)
                    .to_zoned_datetime(zone.clone())
                    .ok()?;
                Self::At(moved.timestamp(), zone.clone())
            }
            Self::Local(time) => Self::Local(date.to_datetime(time.time())),
        })
    }

    /// Dzień w strefie zdarzenia.
    pub(super) fn own_date(&self) -> Date {
        match self {
            Self::At(at, zone) => at.to_zoned_datetime(zone.clone()).date(),
            _ => self.date(),
        }
    }

    fn plus(&self, span: Span) -> Option<Self> {
        Some(match self {
            Self::Day(date) => Self::Day(date.checked_add(span).ok()?),
            Self::At(at, zone) => {
                let moved = at.to_zoned_datetime(zone.clone()).checked_add(span).ok()?;
                Self::At(moved.timestamp(), zone.clone())
            }
            Self::Local(time) => Self::Local(time.checked_add(span).ok()?),
        })
    }
}

fn utc(time: DateTime) -> Option<i64> {
    let zoned = time.to_zoned_datetime(TimeZone::UTC).ok()?;
    Some(zoned.timestamp().as_second())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// `UID` z pliku; niektóre kalendarze go nie mają.
    pub uid: Option<String>,
    pub title: String,
    pub description: String,
    pub url: Option<String>,
    pub start: When,
    /// Koniec wyłączny.
    pub end: When,
    pub doubt: Option<Doubt>,
    pub recurrence: Option<Recurrence>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Calendar {
    /// Nazwa z pliku albo pusta.
    pub name: String,
    pub product: String,
    pub events: Vec<Event>,
    /// Zdarzenia bez tytułu albo poprawnego początku.
    pub skipped: usize,
}

/// Jedna linia: nazwa, parametry i nieprzetworzona wartość.
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, name: &str) -> Option<&str> {
        let found = self.params.iter().find(|(param, _)| param == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// Skleja linie złamane przez `CRLF` i odstęp. Działa na bajtach, bo plik może łamać linię
/// w środku słowa, a nawet w środku znaku UTF-8.
fn unfold(body: &[u8]) -> Vec<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = Vec::new();
    for raw in body.split(|byte| *byte == b'\n') {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        match (raw.first(), lines.last_mut()) {
            (Some(b' ' | b'\t'), Some(line)) => line.extend_from_slice(&raw[1..]),
            _ => lines.push(raw.to_vec()),
        }
    }
    lines
}

fn line(raw: &[u8]) -> Option<Line> {
    let text = String::from_utf8_lossy(raw);
    let mut quoted = false;
    let mut parts: Vec<String> = vec![String::new()];
    let mut value = None;
    for (at, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(String::new()),
            ':' if !quoted => {
                value = Some(text[at + 1..].to_string());
                break;
            }
            _ => {
                if let Some(part) = parts.last_mut() {
                    part.push(c);
                }
            }
        }
    }
    let mut parts = parts.into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts.filter_map(|part| {
        let (name, value) = part.split_once('=')?;
        Some((name.trim().to_ascii_uppercase(), value.trim().to_string()))
    });
    Some(Line {
        name,
        params: params.collect(),
        value: value?,
    })
}

/// Tekst bez ucieczek i znaków sterujących.
fn unescape(value: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out.trim().chars().take(max_chars).collect()
}

/// Czas z linii `DTSTART`, `DTEND`, `EXDATE` albo `RECURRENCE-ID`.
fn when(line: &Line, value: &str) -> Option<(When, Option<Doubt>)> {
    let value = value.trim();
    let digits = |text: &str| text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit());
    if digits(value) {
        return Some((When::Day(Date::strptime("%Y%m%d", value).ok()?), None));
    }
    let (local, utc_mark) = match value.strip_suffix(['Z', 'z']) {
        Some(local) => (local, true),
        None => (value, false),
    };
    let time = DateTime::strptime("%Y%m%dT%H%M%S", local).ok()?;
    if utc_mark {
        let at = time.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp();
        return Some((When::At(at, TimeZone::UTC), None));
    }
    let Some(name) = line.param("TZID") else {
        return Some((When::Local(time), Some(Doubt::NoZone)));
    };
    // Tylko nazwy z bazy IANA. Definicje `VTIMEZONE` i nazwy systemu Windows są niepewne.
    match TimeZone::get(name.trim_start_matches('/')) {
        Ok(zone) => {
            let at = time.to_zoned_datetime(zone.clone()).ok()?.timestamp();
            Some((When::At(at, zone), None))
        }
        Err(_) => Some((When::Local(time), Some(Doubt::UnknownZone))),
    }
}

/// `DURATION`, np. `P1D`, `PT1H30M`, `P2W`. Ujemny czas trwania jest błędem.
fn duration(value: &str) -> Option<Span> {
    let text = value.trim().trim_start_matches('+');
    let (date, time) = match text.strip_prefix('P')?.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (text.strip_prefix('P')?, None),
    };
    let parts = |text: &str, units: &str| -> Option<Vec<(char, i64)>> {
        let mut found = Vec::new();
        let mut number = String::new();
        for c in text.chars() {
            if c.is_ascii_digit() {
                number.push(c);
            } else if units.contains(c) {
                found.push((c, number.parse().ok()?));
                number.clear();
            } else {
                return None;
            }
        }
        number.is_empty().then_some(found)
    };
    let mut span = Span::new();
    let mut any = false;
    let mut add = |unit: char, count: i64| -> Option<()> {
        any = true;
        span = match unit {
            'W' => span.try_days(count.checked_mul(7)?),
            'D' => span.try_days(count.checked_add(i64::from(span.get_days()))?),
            'H' => span.try_hours(count),
            'M' => span.try_minutes(count),
            _ => span.try_seconds(count),
        }
        .ok()?;
        Some(())
    };
    for (unit, count) in parts(date, "WD")? {
        add(unit, count)?;
    }
    for (unit, count) in parts(time.unwrap_or_default(), "HMS")? {
        add(unit, count)?;
    }
    any.then_some(span)
}

/// Czyta kalendarz. Złe zdarzenie jest liczone i pominięte; ucięty plik jest błędem.
pub fn parse(body: &[u8]) -> Result<Calendar, IcsError> {
    if body.len() > MAX_FILE_BYTES {
        return Err(IcsError::TooLarge);
    }
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let mut calendar = Calendar {
        name: String::new(),
        product: String::new(),
        events: Vec::new(),
        skipped: 0,
    };
    let mut open: Vec<String> = Vec::new();
    let mut event: Vec<Line> = Vec::new();
    let mut summary = String::new();
    let mut overrides: Vec<(String, When)> = Vec::new();
    let mut closed = false;
    for raw in unfold(body) {
        let Some(line) = line(&raw) else {
            if open.is_empty() && !raw.iter().all(u8::is_ascii_whitespace) {
                return Err(IcsError::NotCalendar);
            }
            continue;
        };
        let component = line.value.trim().to_ascii_uppercase();
        match line.name.as_str() {
            "BEGIN" => {
                if open.is_empty() && component != "VCALENDAR" {
                    return Err(IcsError::NotCalendar);
                }
                if component == "VEVENT" {
                    event.clear();
                }
                open.push(component);
            }
            _ if open.is_empty() => return Err(IcsError::NotCalendar),
            "END" => {
                if open.pop().as_deref() != Some(component.as_str()) {
                    return Err(IcsError::Truncated);
                }
                if component == "VEVENT" && open.len() == 1 {
                    add_event(&mut calendar, &std::mem::take(&mut event), &mut overrides);
                    if calendar.events.len() > MAX_EVENTS {
                        return Err(IcsError::TooManyEvents);
                    }
                }
                closed = open.is_empty();
            }
            // Tylko pola samego zdarzenia: `VALARM` w środku ma własne.
            _ if open.len() == 2 && open[1] == "VEVENT" => event.push(line),
            "X-WR-CALNAME" | "NAME" if open.len() == 1 => {
                calendar.name = unescape(&line.value, MAX_TITLE_CHARS);
            }
            "SUMMARY" if open.len() == 1 => summary = unescape(&line.value, MAX_TITLE_CHARS),
            "PRODID" if open.len() == 1 => {
                calendar.product = unescape(&line.value, MAX_TITLE_CHARS);
            }
            _ => {}
        }
    }
    if !closed || !open.is_empty() {
        let started = !open.is_empty();
        return Err(if started {
            IcsError::Truncated
        } else {
            IcsError::NotCalendar
        });
    }
    if calendar.name.is_empty() {
        calendar.name = summary;
    }
    // Zmieniony albo odwołany termin zastępuje ten z powtórzenia.
    for (uid, at) in overrides {
        let same = |event: &&mut Event| event.uid.as_ref() == Some(&uid);
        for event in calendar.events.iter_mut().filter(same) {
            if let Some(recurrence) = &mut event.recurrence {
                recurrence.exclude(&at);
            }
        }
    }
    remove_repeats(&mut calendar.events);
    Ok(calendar)
}

fn add_event(calendar: &mut Calendar, lines: &[Line], overrides: &mut Vec<(String, When)>) {
    let find = |name: &str| lines.iter().find(|line| line.name == name);
    let text = |name: &str, max| find(name).map(|line| unescape(&line.value, max));
    let uid = text("UID", MAX_TITLE_CHARS).filter(|uid| !uid.is_empty());
    if let (Some(uid), Some(line)) = (&uid, find("RECURRENCE-ID"))
        && let Some((at, _)) = when(line, &line.value)
    {
        overrides.push((uid.clone(), at));
    }
    let status = text("STATUS", 20).unwrap_or_default();
    if status.eq_ignore_ascii_case("CANCELLED") {
        return;
    }
    let made = || {
        let title = text("SUMMARY", MAX_TITLE_CHARS).filter(|title| !title.is_empty())?;
        let (start, mut doubt) = find("DTSTART").and_then(|line| when(line, &line.value))?;
        let (end, end_doubt) = match (find("DTEND"), find("DURATION")) {
            (Some(line), _) => when(line, &line.value)?,
            (None, Some(line)) => (start.plus(duration(&line.value)?)?, None),
            // Bez końca: cały dzień albo sama chwila (RFC 5545, 3.6.1).
            (None, None) if matches!(start, When::Day(_)) => (start.plus(1.day())?, None),
            (None, None) => (start.clone(), None),
        };
        doubt = doubt.or(end_doubt);
        let ordered = match (&start, &end) {
            (When::Day(a), When::Day(b)) => a < b,
            (When::Local(a), When::Local(b)) => a <= b,
            _ => match (start.unix(), end.unix()) {
                (Some(a), Some(b)) => a <= b,
                _ => true,
            },
        };
        if !ordered {
            return None;
        }
        let mut recurrence = None;
        if let Some(line) = find("RRULE") {
            recurrence = Recurrence::parse(&line.value, &start);
            if recurrence.is_none() {
                doubt = doubt.or(Some(Doubt::Recurrence));
            }
        }
        if find("RDATE").is_some() {
            doubt = doubt.or(Some(Doubt::Recurrence));
        }
        if let Some(recurrence) = &mut recurrence {
            let excluded = lines.iter().filter(|line| line.name == "EXDATE");
            let dates = excluded.flat_map(|line| {
                let values = line.value.split(',');
                values.filter_map(move |value| when(line, value))
            });
            for (at, _) in dates.take(MAX_EXCLUDED) {
                recurrence.exclude(&at);
            }
        }
        let url = text("URL", MAX_TEXT_CHARS);
        Some(Event {
            uid: uid.clone(),
            title: title.replace('\n', " "),
            description: text("DESCRIPTION", MAX_TEXT_CHARS).unwrap_or_default(),
            // Inny adres niż strona WWW mógłby uruchomić program na komputerze operatora.
            url: url.filter(|url| url.starts_with("https://") || url.starts_with("http://")),
            start,
            end,
            doubt,
            recurrence,
        })
    };
    match made() {
        Some(event) => calendar.events.push(event),
        None => calendar.skipped += 1,
    }
}

/// To samo zdarzenie zapisane w pliku dwa razy.
fn remove_repeats(events: &mut Vec<Event>) {
    let mut seen = HashSet::new();
    events.retain(|event| {
        let times = (event.start.date(), event.start.unix(), event.end.date());
        seen.insert((event.uid.clone(), event.title.clone(), times))
    });
}

#[cfg(test)]
#[path = "ics_tests.rs"]
mod tests;
