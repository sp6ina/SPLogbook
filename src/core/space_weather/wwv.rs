// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Linia `WWV de …` z klastra DX jako zapas, gdy NOAA jest niedostępna.
//!
//! Układ wysyła DXSpider (`perl/DXCommandmode.pm`):
//! `WWV de VE7CC <18>:   SFI=92, A=44, K=2, No Storms -> No Storms`.
//! `WCY de DK0WCY …` podaje lokalne K z Kilonii, które nie zastępuje Kp, więc jest pomijane.

use super::{Kp, Reading, Source, WWV_VALID_SECS};

const HOUR: i64 = super::HOUR;
const DAY: i64 = 24 * HOUR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WwvReport {
    /// Pełna godzina UTC podana w linii.
    pub at: i64,
    pub sfi: u16,
    pub a: u16,
    pub k: u8,
}

impl WwvReport {
    pub fn fresh(&self, now: i64) -> Option<&Self> {
        self.kp_reading()
            .is_fresh(WWV_VALID_SECS, now)
            .then_some(self)
    }

    pub fn flux_reading(&self) -> Reading<f64> {
        Reading {
            value: f64::from(self.sfi),
            at: self.at,
            source: Source::ClusterWwv,
        }
    }

    pub fn kp_reading(&self) -> Reading<Kp> {
        Reading {
            value: Kp {
                estimated: f64::from(self.k),
                index: self.k,
            },
            at: self.at,
            source: Source::ClusterWwv,
        }
    }
}

/// Odczytuje linię WWV odebraną w chwili `now`; `None`, gdy to inna linia albo brakuje liczb.
pub fn parse_line(line: &str, now: i64) -> Option<WwvReport> {
    let rest = line.trim_start().strip_prefix("WWV de ")?;
    let (_, rest) = rest.split_once('<')?;
    let (hour, rest) = rest.split_once('>')?;
    let hour: i64 = hour.trim_end_matches(['Z', 'z']).trim().parse().ok()?;
    if !(0..24).contains(&hour) {
        return None;
    }
    let mut values = rest.trim_start_matches([' ', ':']).split(',');
    let mut value = |name: &str| -> Option<u16> {
        let (found, number) = values.next()?.split_once('=')?;
        (found.trim() == name).then(|| number.trim().parse().ok())?
    };
    let (sfi, a, k) = (value("SFI")?, value("A")?, value("K")?);
    // Węzeł bez danych wysyła same zera; to brak danych, nie wartości.
    if !(50..=1000).contains(&sfi) || a > 400 || k > 9 {
        return None;
    }
    // Godzina bez daty: ostatnia taka, najwyżej godzinę w przyszłość (różnica zegarów).
    let midnight = now.div_euclid(DAY) * DAY;
    let mut at = midnight + hour * HOUR;
    if at > now + HOUR {
        at -= DAY;
    } else if at + DAY <= now + HOUR {
        at += DAY;
    }
    Some(WwvReport {
        at,
        sfi,
        a,
        k: k as u8,
    })
}
