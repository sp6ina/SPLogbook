// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Proste powtórzenia `RRULE`: co kilka dni, tygodni, miesięcy albo lat.
//!
//! Reguła z częścią, której program nie zna, nie jest rozumiana w ogóle: pominięcie warunku
//! dałoby zmyślone terminy.

use super::ics::When;
use jiff::ToSpan;
use jiff::civil::{Date, Weekday};
use std::collections::HashSet;

/// Najwięcej terminów jednego zdarzenia na liście.
pub const MAX_OCCURRENCES: usize = 200;
/// Tyle okresów reguły program najwyżej przejdzie, szukając terminów.
const MAX_STEPS: i64 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Który dzień miesiąca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MonthDay {
    Number(i8),
    /// N-ty dzień tygodnia; ujemny liczy od końca miesiąca.
    Nth(i8, Weekday),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Until {
    Date(Date),
    Moment(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recurrence {
    frequency: Frequency,
    interval: i64,
    count: Option<usize>,
    until: Option<Until>,
    /// Dni tygodnia reguły tygodniowej.
    weekdays: Vec<Weekday>,
    month_day: MonthDay,
    excluded: HashSet<(Date, Option<i64>)>,
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// `2SA`, `-1SU`.
fn nth_weekday(text: &str) -> Option<(i8, Weekday)> {
    let split = text.len().checked_sub(2)?;
    let day = weekday(text.get(split..)?)?;
    let nth: i8 = text.get(..split)?.parse().ok()?;
    (nth != 0 && (-5..=5).contains(&nth)).then_some((nth, day))
}

impl Recurrence {
    /// Reguła zdarzenia zaczynającego się w `start`; `None` = program jej nie rozumie.
    pub(super) fn parse(rule: &str, start: &When) -> Option<Self> {
        let first = start.own_date();
        let mut frequency = None;
        let (mut interval, mut count, mut until) = (1, None, None);
        let (mut by_day, mut by_month_day, mut by_month) = (None, None, None);
        for part in rule.trim().split(';').filter(|part| !part.is_empty()) {
            let (name, value) = part.split_once('=')?;
            let value = value.trim().to_ascii_uppercase();
            match name.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    frequency = Some(match value.as_str() {
                        "DAILY" => Frequency::Daily,
                        "WEEKLY" => Frequency::Weekly,
                        "MONTHLY" => Frequency::Monthly,
                        "YEARLY" => Frequency::Yearly,
                        _ => return None,
                    });
                }
                "INTERVAL" => interval = value.parse().ok().filter(|n| (1..=1000).contains(n))?,
                "COUNT" => count = Some(value.parse().ok().filter(|n| *n > 0)?),
                "UNTIL" => until = Some(until_of(&value, start)?),
                "BYDAY" => by_day = Some(value),
                "BYMONTHDAY" => by_month_day = Some(value.parse::<i8>().ok()?),
                "BYMONTH" => by_month = Some(value.parse::<i8>().ok()?),
                // Zmienia tylko tygodnie liczone co kilka.
                "WKST" if value == "MO" => {}
                _ => return None,
            }
        }
        let frequency = frequency?;
        let mut weekdays = Vec::new();
        let mut month_day = MonthDay::Number(first.day());
        match (frequency, by_day) {
            (_, None) => {}
            (Frequency::Weekly, Some(days)) => {
                weekdays = days.split(',').map(weekday).collect::<Option<_>>()?;
                weekdays.sort_unstable_by_key(|day| day.to_monday_zero_offset());
                weekdays.dedup();
            }
            (Frequency::Monthly | Frequency::Yearly, Some(day)) => {
                let (nth, day) = nth_weekday(&day)?;
                month_day = MonthDay::Nth(nth, day);
            }
            (Frequency::Daily, Some(_)) => return None,
        }
        // Rok z dniem tygodnia bez miesiąca liczy tygodnie całego roku.
        let nth = matches!(month_day, MonthDay::Nth(..));
        if frequency == Frequency::Yearly && nth && by_month.is_none() {
            return None;
        }
        // Zawężenie inne niż pierwszy termin oznacza regułę, której ten opis nie wyraża.
        let own_day = by_month_day.is_none_or(|day| day == first.day() && !nth);
        let own_month =
            by_month.is_none_or(|month| month == first.month() && frequency == Frequency::Yearly);
        let monthly = matches!(frequency, Frequency::Monthly | Frequency::Yearly);
        if !own_day || !own_month || (by_month_day.is_some() && !monthly) {
            return None;
        }
        if weekdays.is_empty() {
            weekdays.push(first.weekday());
        }
        let rule = Self {
            frequency,
            interval,
            count,
            until,
            weekdays,
            month_day,
            excluded: HashSet::new(),
        };
        // Pierwszy termin musi pasować do reguły; inaczej plik mówi dwie różne rzeczy.
        rule.dates(first, 0).contains(&first).then_some(rule)
    }

    /// Wyjmuje termin (`EXDATE`, zmieniony albo odwołany).
    pub(super) fn exclude(&mut self, at: &When) {
        self.excluded.insert((at.date(), at.unix()));
    }

    /// Dni okresu numer `step` od pierwszego terminu.
    fn dates(&self, first: Date, step: i64) -> Vec<Date> {
        let offset = step * self.interval;
        match self.frequency {
            Frequency::Daily => first.checked_add(offset.days()).into_iter().collect(),
            Frequency::Weekly => {
                let monday = i64::from(first.weekday().to_monday_zero_offset());
                let days = self.weekdays.iter().map(|day| {
                    let day = i64::from(day.to_monday_zero_offset());
                    first.checked_add((offset * 7 - monday + day).days())
                });
                days.flatten().collect()
            }
            Frequency::Monthly => self.in_month(first, offset.months()),
            Frequency::Yearly => self.in_month(first, offset.years()),
        }
    }

    fn in_month(&self, first: Date, span: jiff::Span) -> Vec<Date> {
        let Ok(month) = first.first_of_month().checked_add(span) else {
            return Vec::new();
        };
        let found = match self.month_day {
            // Miesiąc bez takiego dnia nie ma terminu (RFC 5545, 3.3.10).
            MonthDay::Number(day) => Date::new(month.year(), month.month(), day),
            MonthDay::Nth(nth, weekday) => month.nth_weekday_of_month(nth, weekday),
        };
        found.into_iter().collect()
    }

    /// Terminy kończące się po `from` i zaczynające przed `to` (sekundy UTC), najwyżej
    /// [`MAX_OCCURRENCES`].
    pub fn occurrences(&self, start: &When, end: &When, from: i64, to: i64) -> Vec<(When, When)> {
        let first = start.own_date();
        let days = days_between(start.own_date(), end.own_date());
        let mut found = Vec::new();
        let mut number = 0;
        for step in 0..MAX_STEPS {
            let dates = self.dates(first, step);
            // Miesiąc bez takiego dnia pomija się, a dat za końcem kalendarza już nie będzie.
            if dates.is_empty() && matches!(self.frequency, Frequency::Daily | Frequency::Weekly) {
                break;
            }
            for date in dates.into_iter().filter(|date| *date >= first) {
                number += 1;
                if self.count.is_some_and(|count| number > count) {
                    return found;
                }
                let moved = start.on(date).and_then(|begins| {
                    let ends = end.on(date.checked_add(days.days()).ok()?)?;
                    Some((begins, ends))
                });
                let Some((begins, ends)) = moved else {
                    return found;
                };
                if self.is_after_end(&begins) || rough(&begins) >= to {
                    return found;
                }
                let excluded = (self.excluded).contains(&(begins.date(), begins.unix()))
                    // `EXDATE` z samą datą dotyczy całego dnia.
                    || self.excluded.contains(&(begins.date(), day_start(begins.date())));
                if rough(&ends) > from && !excluded {
                    found.push((begins, ends));
                    if found.len() >= MAX_OCCURRENCES {
                        return found;
                    }
                }
            }
        }
        found
    }

    fn is_after_end(&self, begins: &When) -> bool {
        match &self.until {
            None => false,
            Some(Until::Date(last)) => begins.own_date() > *last,
            Some(Until::Moment(last)) => rough(begins) > *last,
        }
    }
}

/// `UNTIL`: dzień albo chwila UTC. Czas miejscowy pasuje tylko do zdarzenia bez strefy.
fn until_of(value: &str, start: &When) -> Option<Until> {
    if value.len() == 8 {
        return Date::strptime("%Y%m%d", value).ok().map(Until::Date);
    }
    let local = value.strip_suffix('Z');
    if local.is_none() && !matches!(start, When::Local(_)) {
        return None;
    }
    let time = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%S", local.unwrap_or(value)).ok()?;
    let zoned = time.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?;
    Some(Until::Moment(zoned.timestamp().as_second()))
}

fn day_start(date: Date) -> Option<i64> {
    When::Day(date).unix()
}

/// Chwila do porządkowania; godzina bez strefy jest tu liczona jak UTC i tylko do tego służy.
pub(super) fn rough(when: &When) -> i64 {
    match when {
        When::Local(time) => (time.to_zoned_datetime(jiff::tz::TimeZone::UTC))
            .map_or(0, |zoned| zoned.timestamp().as_second()),
        known => known.unix().unwrap_or(0),
    }
}

fn days_between(a: Date, b: Date) -> i64 {
    a.until(b).map_or(0, |span| i64::from(span.get_days()))
}
