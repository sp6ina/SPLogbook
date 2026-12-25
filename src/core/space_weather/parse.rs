// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt odpowiedzi NOAA SWPC. Każdy kształt sprawdzony na prawdziwych plikach z 2026-12-25
//! (`tests/fixtures/noaa/`). Nieznany kształt jest błędem, nie pustymi danymi; pojedynczy błędny
//! wpis jest pomijany i liczony.

use super::{
    DailyGeomagnetic, DailySolar, Kp, KpKind, KpPeriod, Reading, Scales, ScalesForecast, XrayClass,
};
use crate::core::feed::{FeedError, Parsed};
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use serde_json::Value;

/// Najwięcej okresów i dni, które program trzyma (plik ma ok. 90 okresów i 30 dni).
const MAX_PERIODS: usize = 200;
const MAX_DAYS: usize = 40;

fn json(body: &[u8]) -> Result<Value, FeedError> {
    serde_json::from_slice(body).map_err(|_| FeedError::Format)
}

fn list(body: &[u8]) -> Result<Vec<Value>, FeedError> {
    match json(body)? {
        Value::Array(items) => Ok(items),
        _ => Err(FeedError::Format),
    }
}

/// Czas NOAA: UTC z `Z` na końcu albo bez.
fn utc(value: &Value) -> Option<i64> {
    let text = value.as_str()?.trim();
    let civil: DateTime = text.strip_suffix('Z').unwrap_or(text).parse().ok()?;
    let at = TimeZone::UTC.to_timestamp(civil).ok()?.as_second();
    Some(at)
}

fn kp_value(value: &Value) -> Option<f64> {
    value.as_f64().filter(|kp| (0.0..=9.0).contains(kp))
}

/// `products/summary/10cm-flux.json`.
pub fn flux(body: &[u8]) -> Result<Reading<f64>, FeedError> {
    let items = list(body)?;
    let readings = items.iter().filter_map(|item| {
        let flux = item["flux"].as_f64()?;
        let valid = (50.0..=1000.0).contains(&flux);
        valid.then_some(Reading::noaa(flux, utc(&item["time_tag"])?))
    });
    readings.max_by_key(|r| r.at).ok_or(FeedError::Format)
}

/// `json/planetary_k_index_1m.json`: najnowsza wartość. `kp` jest tam tekstem (`6M`), więc liczą
/// się `estimated_kp` i `kp_index`.
pub fn kp_now(body: &[u8]) -> Result<Parsed<Reading<Kp>>, FeedError> {
    let items = list(body)?;
    let readings: Vec<_> = items.iter().filter_map(kp_minute).collect();
    let skipped = items.len() - readings.len();
    let value = readings.into_iter().max_by_key(|r| r.at);
    let value = value.ok_or(FeedError::Format)?;
    Ok(Parsed { value, skipped })
}

fn kp_minute(item: &Value) -> Option<Reading<Kp>> {
    let index = item["kp_index"].as_u64().filter(|k| *k <= 9)?;
    let kp = Kp {
        estimated: kp_value(&item["estimated_kp"])?,
        index: index as u8,
    };
    Some(Reading::noaa(kp, utc(&item["time_tag"])?))
}

/// `products/noaa-planetary-k-index-forecast.json`: zmierzone i przewidywane Kp co 3 godziny.
pub fn kp_periods(body: &[u8]) -> Result<Parsed<Vec<KpPeriod>>, FeedError> {
    let items = list(body)?;
    let mut value: Vec<_> = items.iter().filter_map(kp_period).collect();
    let skipped = items.len() - value.len();
    if value.is_empty() {
        return Err(FeedError::Format);
    }
    value.sort_by_key(|p| p.start);
    value.dedup_by_key(|p| p.start);
    let surplus = value.len().saturating_sub(MAX_PERIODS);
    value.drain(..surplus);
    Ok(Parsed { value, skipped })
}

fn kp_period(item: &Value) -> Option<KpPeriod> {
    let kind = match item["observed"].as_str()? {
        "observed" => KpKind::Observed,
        "estimated" => KpKind::Estimated,
        "predicted" => KpKind::Predicted,
        _ => return None,
    };
    Some(KpPeriod {
        start: utc(&item["time_tag"])?,
        kp: kp_value(&item["kp"])?,
        kind,
    })
}

/// Bieżące skale i zapowiedź na kolejne dni.
#[derive(Debug, Clone, PartialEq)]
pub struct ScalesReport {
    pub now: Reading<Scales>,
    pub forecast: Vec<ScalesForecast>,
}

/// `products/noaa-scales.json`: `"0"` to teraz, `"1"`–`"3"` kolejne dni, `"-1"` wczoraj.
pub fn scales(body: &[u8]) -> Result<ScalesReport, FeedError> {
    let json = json(body)?;
    let now = &json["0"];
    let at = scales_time(now).ok_or(FeedError::Format)?;
    let level = |day: &Value, scale: &str| small_number(&day[scale]["Scale"], 5);
    let value = Scales {
        r: level(now, "R"),
        s: level(now, "S"),
        g: level(now, "G"),
    };
    if value == Scales::default() {
        return Err(FeedError::Format);
    }
    let days = ["1", "2", "3"].iter().filter_map(|key| {
        let day = &json[*key];
        Some(ScalesForecast {
            date: day["DateStamp"].as_str()?.parse().ok()?,
            g: level(day, "G"),
            r_minor_pct: small_number(&day["R"]["MinorProb"], 100),
            r_major_pct: small_number(&day["R"]["MajorProb"], 100),
            s_pct: small_number(&day["S"]["Prob"], 100),
        })
    });
    Ok(ScalesReport {
        now: Reading::noaa(value, at),
        forecast: days.collect(),
    })
}

fn scales_time(day: &Value) -> Option<i64> {
    let (date, time) = (day["DateStamp"].as_str()?, day["TimeStamp"].as_str()?);
    utc(&Value::String(format!("{date}T{time}")))
}

/// Liczba zapisana jako tekst; brak to `null`.
fn small_number(value: &Value, max: u8) -> Option<u8> {
    let number: u8 = match value {
        Value::String(text) => text.trim().parse().ok()?,
        Value::Number(number) => u8::try_from(number.as_u64()?).ok()?,
        _ => return None,
    };
    (number <= max).then_some(number)
}

/// Promieniowanie rentgenowskie teraz i ostatni rozbłysk.
#[derive(Debug, Clone, PartialEq)]
pub struct XrayReport {
    pub now: Reading<XrayClass>,
    pub flare: Option<Reading<XrayClass>>,
}

/// `json/goes/primary/xray-flares-latest.json`: `current_class` to teraz, `max_class` ostatni
/// rozbłysk.
pub fn xray(body: &[u8]) -> Result<XrayReport, FeedError> {
    let items = list(body)?;
    let reports = items.iter().filter_map(|item| {
        let class = |field: &str| xray_class(item[field].as_str()?);
        let reading = |class_field: &str, time_field: &str| {
            Some(Reading::noaa(class(class_field)?, utc(&item[time_field])?))
        };
        Some(XrayReport {
            now: reading("current_class", "time_tag")?,
            flare: reading("max_class", "max_time"),
        })
    });
    reports.max_by_key(|r| r.now.at).ok_or(FeedError::Format)
}

/// Klasa `A`–`X` z liczbą, np. `B2.8`, `X12.3`.
fn xray_class(text: &str) -> Option<XrayClass> {
    let text = text.trim();
    let number = text.strip_prefix(['A', 'B', 'C', 'M', 'X'])?;
    let valid = number.len() <= 5
        && number.starts_with(|c: char| c.is_ascii_digit())
        && number.parse::<f64>().is_ok();
    valid.then(|| XrayClass(text.to_string()))
}

/// `text/daily-solar-indices.txt`: SFI i liczba plam z 30 dni.
pub fn daily_solar(body: &[u8]) -> Result<Parsed<Vec<DailySolar>>, FeedError> {
    daily_rows(body, |date, rest| {
        let columns: Vec<&str> = rest.split_whitespace().collect();
        // Inna liczba kolumn to ucięty wiersz albo nowy układ: ostatnia liczba może być częścią
        // dłuższej, więc cały wiersz odpada.
        if columns.len() != 13 {
            return None;
        }
        let number = |text: &str| match text {
            "*" | "-999" | "-1" => Some(None),
            _ => text.parse::<u16>().ok().map(Some),
        };
        Some(DailySolar {
            date,
            flux: number(columns[0])?.filter(|flux| (50..=1000).contains(flux)),
            sunspots: number(columns[1])?.filter(|spots| *spots <= 1000),
        })
    })
}

/// `text/daily-geomagnetic-indices.txt`: planetarny A z 30 dni. Kolumny K bywają sklejone
/// (`-1-1-1`), więc liczby rozdziela też znak minus.
pub fn daily_geomagnetic(body: &[u8]) -> Result<Parsed<Vec<DailyGeomagnetic>>, FeedError> {
    /// Fredericksburg i College: A i osiem K; planetarne: A i osiem Kp.
    const COLUMNS: usize = 27;
    const PLANETARY_A: usize = 18;
    daily_rows(body, |date, rest| {
        let spaced = rest.replace('-', " -");
        let columns: Vec<&str> = spaced.split_whitespace().collect();
        let (stations, planetary) = columns.split_at_checked(PLANETARY_A)?;
        let complete = columns.len() == COLUMNS
            && stations.iter().all(|c| c.parse::<i16>().is_ok())
            && planetary[1..]
                .iter()
                .all(|c| c.parse::<f64>().is_ok() && c.rsplit('.').next().unwrap_or("").len() == 2);
        if !complete {
            return None;
        }
        let a = planetary[0].parse::<i16>().ok()?;
        let a = u16::try_from(a).ok().filter(|a| *a <= 400);
        Some(DailyGeomagnetic { date, a })
    })
}

fn daily_rows<T>(
    body: &[u8],
    row: impl Fn(Date, &str) -> Option<T>,
) -> Result<Parsed<Vec<T>>, FeedError> {
    let text = std::str::from_utf8(body).map_err(|_| FeedError::Format)?;
    if !text.trim_start().starts_with(":Product:") {
        return Err(FeedError::Format);
    }
    let mut parsed: Parsed<Vec<T>> = Parsed {
        value: Vec::new(),
        skipped: 0,
    };
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with(['#', ':']) {
            continue;
        }
        match row_date(line).and_then(|(date, rest)| row(date, rest)) {
            Some(day) => parsed.value.push(day),
            None => parsed.skipped += 1,
        }
    }
    if parsed.value.is_empty() {
        return Err(FeedError::Format);
    }
    let surplus = parsed.value.len().saturating_sub(MAX_DAYS);
    parsed.value.drain(..surplus);
    Ok(parsed)
}

/// Data `RRRR MM DD` z początku wiersza i jego reszta.
fn row_date(line: &str) -> Option<(Date, &str)> {
    let (date, rest) = line.split_at_checked(10)?;
    let mut parts = date.split(' ');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let date = Date::new(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?).ok()?;
    rest.starts_with([' ', '-']).then_some((date, rest))
}
