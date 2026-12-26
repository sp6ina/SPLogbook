// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Data i czas zaległego QSO przepisywanego z papieru (`v1.6.0` `2C`): skrócony zapis, następny
//! dzień i granica przyszłości. Czyste funkcje bez zegara; wszystko w UTC.

use crate::core::i18n::{Key, key};
use crate::core::qso::utc_epoch_seconds;
use jiff::ToSpan;
use jiff::civil::{Date, DateTime, Time};

/// Tyle może się spieszyć zegar komputera albo zegarek operatora.
pub const FUTURE_TOLERANCE_SECS: i64 = 5 * 60;

/// QSO z tą samą stacją, pasmem i emisją w tym odstępie to prawie na pewno to samo QSO.
pub const TWIN_SECS: i64 = 5 * 60;

/// Chwila QSO. Sekundy są zapisywane tylko wtedy, gdy podał je operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QsoMoment {
    pub at: DateTime,
    pub seconds: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MomentIssue {
    Date,
    Time,
    Future,
}

impl MomentIssue {
    #[must_use]
    pub const fn text(self) -> Key {
        match self {
            Self::Date => key::MANUAL_TIME_BAD_DATE,
            Self::Time => key::MANUAL_TIME_BAD_TIME,
            Self::Future => key::MANUAL_TIME_FUTURE,
        }
    }
}

impl QsoMoment {
    /// Chwila z dokładnością do minuty.
    #[must_use]
    pub fn from_unix(unix: i64) -> Option<Self> {
        let at = jiff::Timestamp::from_second(unix - unix.rem_euclid(60)).ok()?;
        Some(Self {
            at: jiff::tz::TimeZone::UTC.to_datetime(at),
            seconds: false,
        })
    }

    /// Chwila zapisana w QSO (`YYYYMMDD` i `HHMM` albo `HHMMSS`).
    #[must_use]
    pub fn from_adif(date: &str, time: &str) -> Option<Self> {
        let unix = utc_epoch_seconds(date, time)?;
        let at = jiff::Timestamp::from_second(unix).ok()?;
        Some(Self {
            at: jiff::tz::TimeZone::UTC.to_datetime(at),
            seconds: time.chars().filter(char::is_ascii_digit).count() == 6,
        })
    }

    #[must_use]
    pub fn unix(self) -> i64 {
        let at = jiff::tz::TimeZone::UTC.to_timestamp(self.at);
        at.map_or(i64::MAX, jiff::Timestamp::as_second)
    }

    /// `QSO_DATE`.
    #[must_use]
    pub fn adif_date(self) -> String {
        self.at.strftime("%Y%m%d").to_string()
    }

    /// `TIME_ON` albo `TIME_OFF`.
    #[must_use]
    pub fn adif_time(self) -> String {
        let format = if self.seconds { "%H%M%S" } else { "%H%M" };
        self.at.strftime(format).to_string()
    }

    /// `2026-12-24`.
    #[must_use]
    pub fn date_text(self) -> String {
        self.at.strftime("%Y-%m-%d").to_string()
    }

    /// `14:13` albo `14:13:05`.
    #[must_use]
    pub fn time_text(self) -> String {
        let format = if self.seconds { "%H:%M:%S" } else { "%H:%M" };
        self.at.strftime(format).to_string()
    }

    /// Przesunięcie o minuty, także przez północ.
    #[must_use]
    pub fn plus_minutes(self, minutes: i64) -> Self {
        let at = self.at.checked_add(minutes.minutes()).unwrap_or(self.at);
        Self { at, ..self }
    }

    #[must_use]
    pub fn is_future(self, now_unix: i64) -> bool {
        self.unix() > now_unix + FUTURE_TOLERANCE_SECS
    }

    /// Ta sama data co w poprzednim wpisie, ale wcześniejszy czas: pewnie minęła północ.
    #[must_use]
    pub fn is_before_on_same_day(self, previous: Self) -> bool {
        self.at.date() == previous.at.date() && self.at < previous.at
    }
}

/// Odcina końcowe `+` i liczy je: każdy oznacza następny dzień.
fn split_pluses(text: &str) -> (&str, i64) {
    let rest = text.trim_end_matches('+');
    (rest.trim(), (text.len() - rest.len()) as i64)
}

fn number(text: &str, len: std::ops::RangeInclusive<usize>) -> Option<i16> {
    let digits = len.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// Data: `20261224`, `2026-12-24`, `24` (dzień miesiąca z `base`), `+` (następny dzień).
pub fn read_date(text: &str, base: Date) -> Result<Date, MomentIssue> {
    let (text, days) = split_pluses(text.trim());
    let date = if text.is_empty() && days > 0 {
        Some(base)
    } else if let Some(day) = number(text, 1..=2) {
        i8::try_from(day)
            .ok()
            .and_then(|day| Date::new(base.year(), base.month(), day).ok())
    } else {
        let mut parts = text.split('-');
        let ymd = match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(all), None, None, None) if all.len() == 8 && all.is_ascii() => {
                Some((&all[..4], &all[4..6], &all[6..]))
            }
            (Some(y), Some(m), Some(d), None) => Some((y, m, d)),
            _ => None,
        };
        ymd.and_then(|(y, m, d)| {
            let (y, m, d) = (number(y, 4..=4)?, number(m, 2..=2)?, number(d, 2..=2)?);
            Date::new(y, i8::try_from(m).ok()?, i8::try_from(d).ok()?).ok()
        })
    };
    date.and_then(|date| date.checked_add(days.days()).ok())
        .ok_or(MomentIssue::Date)
}

/// Czas: `1413`, `14:13`, `141305`, `14:13:05` albo sama minuta (`7`, `07`) godziny z `base`.
/// Zwraca też, czy podano sekundy i ile dni dodają końcowe `+`.
pub fn read_time(text: &str, base: Time) -> Result<(Time, bool, i64), MomentIssue> {
    let (text, days) = split_pluses(text.trim());
    if text.is_empty() && days > 0 {
        return Ok((base, base.second() != 0, days));
    }
    let part = |text: &str| number(text, 2..=2).and_then(|v| i8::try_from(v).ok());
    let new = |h: Option<i8>, m: Option<i8>, s: Option<i8>| Time::new(h?, m?, s?, 0).ok();
    let mut parts = text.split(':');
    let time = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(all), None, None, None) if all.is_ascii() => match all.len() {
            1 | 2 => {
                let minute = number(all, 1..=2).and_then(|v| i8::try_from(v).ok());
                new(Some(base.hour()), minute, Some(0)).map(|time| (time, false))
            }
            4 => new(part(&all[..2]), part(&all[2..]), Some(0)).map(|time| (time, false)),
            6 => new(part(&all[..2]), part(&all[2..4]), part(&all[4..])).map(|time| (time, true)),
            _ => None,
        },
        (Some(h), Some(m), None, None) => {
            let hour = number(h, 1..=2).and_then(|v| i8::try_from(v).ok());
            new(hour, part(m), Some(0)).map(|time| (time, false))
        }
        (Some(h), Some(m), Some(s), None) => {
            let hour = number(h, 1..=2).and_then(|v| i8::try_from(v).ok());
            new(hour, part(m), part(s)).map(|time| (time, true))
        }
        _ => None,
    };
    let (time, seconds) = time.ok_or(MomentIssue::Time)?;
    Ok((time, seconds, days))
}

/// Data i czas QSO z obu pól; skróty odnoszą się do `base`.
pub fn read_moment(date: &str, time: &str, base: QsoMoment) -> Result<QsoMoment, MomentIssue> {
    let date = read_date(date, base.at.date())?;
    let (time, seconds, days) = read_time(time, base.at.time())?;
    let date = date
        .checked_add(days.days())
        .map_err(|_| MomentIssue::Date)?;
    Ok(QsoMoment {
        at: date.to_datetime(time),
        seconds,
    })
}

/// Czas zakończenia; `None`, gdy pole jest puste. Czas wcześniejszy niż początek należy do
/// następnego dnia, bo QSO trwa krócej niż dobę.
pub fn read_end(text: &str, start: QsoMoment) -> Result<Option<QsoMoment>, MomentIssue> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let (time, seconds, days) = read_time(text, start.at.time())?;
    let same_day = start.at.date().to_datetime(time);
    // Bez sekund koniec w minucie początku to ta sama minuta, a nie następna doba.
    let begun = if seconds {
        start.at
    } else {
        let minute = Time::new(start.at.hour(), start.at.minute(), 0, 0);
        minute.map_or(start.at, |minute| start.at.date().to_datetime(minute))
    };
    let days = if days > 0 {
        1
    } else {
        i64::from(same_day < begun)
    };
    let at = same_day
        .checked_add(days.days())
        .map_err(|_| MomentIssue::Time)?;
    Ok(Some(QsoMoment { at, seconds }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment(date: &str, time: &str) -> QsoMoment {
        QsoMoment::from_adif(date, time).unwrap()
    }

    fn read(date: &str, time: &str) -> Result<String, MomentIssue> {
        let read = read_moment(date, time, moment("20261224", "1413"))?;
        Ok(format!("{} {}", read.adif_date(), read.adif_time()))
    }

    #[test]
    fn v160_2c_short_dates_and_times_are_read_like_on_paper() {
        for (date, time, expected) in [
            ("2026-12-24", "1413", "20261224 1413"),
            ("20261224", "14:13", "20261224 1413"),
            ("2026-12-24", "141305", "20261224 141305"),
            ("2026-12-24", "14:13:05", "20261224 141305"),
            ("2026-12-24", "9:05", "20261224 0905"),
            // Ta sama godzina, inna minuta.
            ("2026-12-24", "7", "20261224 1407"),
            ("2026-12-24", " 07 ", "20261224 1407"),
            ("2026-12-24", "59", "20261224 1459"),
            // Dzień tego miesiąca.
            ("3", "1413", "20261203 1413"),
            ("31", "0000", "20261231 0000"),
            // Każdy `+` to następny dzień, także przez koniec roku.
            ("+", "1413", "20261225 1413"),
            ("++", "1413", "20261226 1413"),
            ("31+", "0010", "20270101 0010"),
            ("2026-12-24", "0005+", "20261225 0005"),
            ("2026-12-24", "+", "20261225 1413"),
            ("2024-02-28+", "1200", "20240229 1200"),
        ] {
            assert_eq!(read(date, time).as_deref(), Ok(expected), "{date} {time}");
        }
    }

    #[test]
    fn v160_2c_a_date_or_time_that_does_not_exist_is_an_error() {
        for date in [
            "",
            "0",
            "32",
            "2026-02-30",
            "20261301",
            "2026-1-2",
            "24.12.2026",
            "abc",
            "2026",
            "ąę",
            "2026-12-24-1",
        ] {
            assert_eq!(read(date, "1413"), Err(MomentIssue::Date), "{date:?}");
        }
        for time in [
            "", "60", "2400", "1460", "141360", "714", "14131", "14:1", "1:2:3:4", "25:00", "-7",
            "ą", "ąą", "1x13",
        ] {
            assert_eq!(read("24", time), Err(MomentIssue::Time), "{time:?}");
        }
        assert_eq!(
            read_date("30", moment("20260215", "0000").at.date()),
            Err(MomentIssue::Date)
        );
    }

    #[test]
    fn v160_2c_the_end_belongs_to_the_next_day_only_past_midnight() {
        let end = |start: QsoMoment, text: &str| {
            let end = read_end(text, start).unwrap();
            end.map(|end| format!("{} {}", end.adif_date(), end.adif_time()))
        };
        let evening = moment("20261224", "2358");
        assert_eq!(end(evening, ""), None);
        assert_eq!(end(evening, " "), None);
        assert_eq!(end(evening, "2359").as_deref(), Some("20261224 2359"));
        assert_eq!(end(evening, "58").as_deref(), Some("20261224 2358"));
        assert_eq!(end(evening, "0004").as_deref(), Some("20261225 0004"));
        assert_eq!(end(evening, "0004+").as_deref(), Some("20261225 0004"));
        let precise = moment("20261224", "141330");
        assert_eq!(end(precise, "13").as_deref(), Some("20261224 1413"));
        assert_eq!(end(precise, "141329").as_deref(), Some("20261225 141329"));
        assert_eq!(read_end("99", evening), Err(MomentIssue::Time));
    }

    #[test]
    fn v160_2c_the_future_starts_after_five_minutes() {
        let now = moment("20261224", "1413");
        assert!(!moment("20261224", "1418").is_future(now.unix()));
        assert!(moment("20261224", "1419").is_future(now.unix()));
        assert!(!moment("19991231", "2359").is_future(now.unix()));
    }

    #[test]
    fn v160_2c_steps_cross_midnight_and_an_earlier_time_is_noticed() {
        let late = moment("20261231", "2359");
        let text = |m: QsoMoment| (m.date_text(), m.time_text());
        assert_eq!(
            text(late.plus_minutes(1)),
            ("2027-01-01".to_string(), "00:00".to_string())
        );
        assert_eq!(late.plus_minutes(1).plus_minutes(-1), late);
        let earlier = moment("20261231", "0004");
        assert!(earlier.is_before_on_same_day(late));
        assert!(!late.is_before_on_same_day(late));
        assert!(!moment("20270101", "0004").is_before_on_same_day(late));
        assert!(!moment("20261230", "0004").is_before_on_same_day(late));
        assert_eq!(moment("20261224", "141305").time_text(), "14:13:05");
        assert_eq!(
            QsoMoment::from_unix(moment("20261224", "141305").unix()),
            Some(moment("20261224", "1413"))
        );
    }
}
