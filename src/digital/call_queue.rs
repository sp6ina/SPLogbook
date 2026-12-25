// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolejka „Do zawołania” (`v1.6.0` #4, `4A`): stacje wybrane przez operatora i odpowiedź, czy da
//! się je zawołać teraz. Czysta logika: niczego nie nadaje, a czas podaje wywołujący.

use super::callers::{Caller, Doing, decode_moment};
use super::wsjtx::{SpecialOperation, WsjtxDecode, WsjtxStatus};
use super::wsjtx_effect::same_call;

/// Najwięcej stacji w kolejce; następnej program nie przyjmuje i mówi o tym.
pub const MAX_QUEUED: usize = 100;
/// Na CQ odpowiada się najwyżej z tylu ostatnich okresów T/R.
const FRESH_PERIODS: i64 = 2;
/// Po tylu okresach bez dekodu stacja ucichła.
const SILENT_PERIODS: i64 = 4;

/// Okres T/R w milisekundach: podany przez program albo znany z emisji.
#[must_use]
pub fn period_ms(status: Option<&WsjtxStatus>, mode: &str) -> i64 {
    if let Some(secs) = status.and_then(|status| status.tr_period)
        && (1..=3600).contains(&secs)
        // FT4 ma 7,5 s, a pole mieści tylko pełne sekundy.
        && !mode.eq_ignore_ascii_case("FT4")
    {
        return i64::from(secs) * 1000;
    }
    match mode.trim().to_ascii_uppercase().as_str() {
        "FT4" => 7_500,
        "FT2" => 3_750,
        "JT65" | "JT9" | "JT4" | "Q65" | "FST4" | "T10" => 60_000,
        _ => 15_000,
    }
}

/// Ile okresów temu zaczął się okres z chwili `at` (s); 0 to bieżący.
fn periods_ago(at: i64, now: i64, period_ms: i64) -> i64 {
    (now * 1000).div_euclid(period_ms) - (at * 1000).div_euclid(period_ms)
}

/// Ostatni odbiór stacji z kolejki.
#[derive(Debug, Clone)]
pub struct LastHeard {
    pub client: String,
    pub band: String,
    pub mode: String,
    pub at: i64,
    pub doing: Doing,
    /// Najnowsze CQ albo QRZ, na które można odpowiedzieć.
    pub cq: Option<WsjtxDecode>,
}

/// Stacja w kolejce. Puste pasmo i emisja (wpis z klawiatury) pasują do każdych.
#[derive(Debug, Clone)]
pub struct Queued {
    /// Stały numer: kliknięcie nigdy nie zależy od miejsca w kolejce.
    pub number: u64,
    pub call: String,
    pub band: String,
    pub mode: String,
    pub added_at: i64,
    pub heard: Option<LastHeard>,
}

impl Queued {
    fn is_on(&self, band: &str, mode: &str) -> bool {
        let same =
            |mine: &str, other: &str| mine.is_empty() || mine.eq_ignore_ascii_case(other.trim());
        same(&self.band, band) && same(&self.mode, mode)
    }
}

/// Czy stację da się zawołać teraz, a jeśli nie — dlaczego.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// Od dodania do kolejki nie było żadnego dekodu tej stacji.
    NeverHeard,
    /// Stacja ucichła.
    Silent,
    /// Pracuje z inną stacją.
    Busy {
        with: String,
    },
    /// Stacja woła operatora: QSO prowadzi się w programie, a nie odpowiedzią na CQ.
    CallsMe,
    /// Nie woła CQ albo jej CQ jest za stare.
    NoFreshCq,
    /// Program, który ją słyszy, nie jest już połączony.
    NoProgram,
    /// Program pracuje jako Fox i ma własną kolejkę.
    Fox,
}

impl Readiness {
    #[must_use]
    pub fn is_ready(&self) -> bool {
        *self == Self::Ready
    }
}

/// Stan stacji w chwili `now`; `status` to stan programu, który ją słyszał.
#[must_use]
pub fn readiness(item: &Queued, status: Option<&WsjtxStatus>, now: i64) -> Readiness {
    let Some(heard) = &item.heard else {
        return Readiness::NeverHeard;
    };
    let Some(status) = status else {
        return Readiness::NoProgram;
    };
    if status.special == Some(SpecialOperation::Fox) {
        return Readiness::Fox;
    }
    let period = period_ms(Some(status), &heard.mode);
    if periods_ago(heard.at, now, period) > SILENT_PERIODS {
        return Readiness::Silent;
    }
    match &heard.doing {
        Doing::Cq { .. } => {}
        Doing::CallsMe => return Readiness::CallsMe,
        Doing::InQso { with } | Doing::Finishing { with } => {
            return Readiness::Busy { with: with.clone() };
        }
    }
    let fresh = heard.cq.as_ref().is_some_and(|cq| {
        periods_ago(decode_moment(cq.time_ms, now), now, period) <= FRESH_PERIODS
    });
    if fresh {
        Readiness::Ready
    } else {
        Readiness::NoFreshCq
    }
}

/// Z kim program właśnie pracuje albo komu nadaje; `None`, gdy nic nie trwa. `calls_me` mówi, czy
/// podana stacja woła operatora.
#[must_use]
pub fn running_qso(status: &WsjtxStatus, calls_me: impl Fn(&str) -> bool) -> Option<String> {
    let dx = status.dx_call.trim();
    let busy = status.transmitting || (!dx.is_empty() && (status.tx_enabled || calls_me(dx)));
    busy.then(|| dx.to_string())
}

/// Dlaczego stacji nie dodano.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAdded {
    /// To nie jest znak.
    NotACall,
    Already,
    Full,
}

#[derive(Debug, Clone, Default)]
pub struct CallQueue {
    items: Vec<Queued>,
    next_number: u64,
}

impl CallQueue {
    #[must_use]
    pub fn items(&self) -> &[Queued] {
        &self.items
    }

    #[must_use]
    pub fn find(&self, number: u64) -> Option<&Queued> {
        self.items.iter().find(|item| item.number == number)
    }

    #[must_use]
    pub fn contains(&self, call: &str, band: &str, mode: &str) -> bool {
        self.items
            .iter()
            .any(|item| same_call(&item.call, call) && item.is_on(band, mode))
    }

    /// Dodaje stację na koniec. Zwraca jej numer.
    pub fn add(&mut self, call: &str, band: &str, mode: &str, now: i64) -> Result<u64, NotAdded> {
        let call = call.trim().to_ascii_uppercase();
        let valid = (3..=20).contains(&call.len())
            && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
            && call.bytes().any(|b| b.is_ascii_digit())
            && call.bytes().any(|b| b.is_ascii_alphabetic());
        if !valid {
            return Err(NotAdded::NotACall);
        }
        let (band, mode) = (band.trim(), mode.trim());
        if self.contains(&call, band, mode) {
            return Err(NotAdded::Already);
        }
        if self.items.len() >= MAX_QUEUED {
            return Err(NotAdded::Full);
        }
        self.next_number += 1;
        self.items.push(Queued {
            number: self.next_number,
            call,
            band: band.to_string(),
            mode: mode.to_ascii_uppercase(),
            added_at: now,
            heard: None,
        });
        Ok(self.next_number)
    }

    pub fn remove(&mut self, number: u64) {
        self.items.retain(|item| item.number != number);
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Przesuwa stację o jedno miejsce.
    pub fn shift(&mut self, number: u64, later: bool) {
        if let Some(at) = self.items.iter().position(|item| item.number == number) {
            let to = if later { at + 1 } else { at.wrapping_sub(1) };
            if to < self.items.len() {
                self.items.swap(at, to);
            }
        }
    }

    /// Najnowszy odbiór stacji z listy. Kolejka zapamiętuje go, choć stacja zniknie z listy.
    pub fn observe<T>(&mut self, row: &Caller<T>) {
        for item in &mut self.items {
            if !same_call(&item.call, &row.call) || !item.is_on(&row.band, &row.mode) {
                continue;
            }
            if item
                .heard
                .as_ref()
                .is_some_and(|known| known.at > row.last_at)
            {
                continue;
            }
            item.heard = Some(LastHeard {
                client: row.client.clone(),
                band: row.band.clone(),
                mode: row.mode.clone(),
                at: row.last_at,
                doing: row.doing.clone(),
                cq: row.last_cq.as_ref().map(|(decode, _)| decode.clone()),
            });
        }
    }

    /// Zapisane QSO: stacja znika z kolejki dla tego pasma i emisji. `counts` mówi, czy QSO liczy
    /// się dla stacji dodanej w podanej chwili (dawne QSO z importu nie).
    pub fn worked(&mut self, call: &str, band: &str, mode: &str, counts: impl Fn(i64) -> bool) {
        self.items.retain(|item| {
            !same_call(&item.call, call) || !item.is_on(band, mode) || !counts(item.added_at)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::callers::CallerList;
    use super::*;

    /// Początek pełnej godziny i okresu FT8.
    const NOON: i64 = 1_798_113_600;

    fn decode(message: &str, at: i64) -> WsjtxDecode {
        WsjtxDecode {
            id: "WSJT-X".to_string(),
            is_new: true,
            time_ms: u32::try_from(at.rem_euclid(86_400) * 1000).unwrap(),
            snr: -5,
            delta_time: 0.1,
            delta_freq: 900,
            mode: "~".to_string(),
            message: message.to_string(),
            low_confidence: false,
            off_air: false,
        }
    }

    fn status() -> WsjtxStatus {
        WsjtxStatus {
            id: "WSJT-X".to_string(),
            mode: "FT8".to_string(),
            ..WsjtxStatus::default()
        }
    }

    /// Kolejka z JA1XX po podanych komunikatach.
    fn after(messages: &[(&str, i64)]) -> CallQueue {
        let mut list = CallerList::<()>::default();
        let mut queue = CallQueue::default();
        queue.add("ja1xx", "20m", "FT8", NOON).unwrap();
        for (message, at) in messages {
            let added = list.add(&decode(message, *at), "20m", "FT8", "SP6INA", *at);
            queue.observe(&list.rows()[added.unwrap().index]);
        }
        queue
    }

    #[test]
    fn a_station_is_ready_only_right_after_its_cq() {
        let ready = |messages: &[(&str, i64)], now| {
            readiness(&after(messages).items[0], Some(&status()), now)
        };
        let cq = [("CQ JA1XX PM95", NOON)];
        assert_eq!(ready(&[], NOON), Readiness::NeverHeard);
        assert_eq!(ready(&cq, NOON + 14), Readiness::Ready);
        assert_eq!(ready(&cq, NOON + 44), Readiness::Ready, "two periods ago");
        assert_eq!(ready(&cq, NOON + 45), Readiness::NoFreshCq);
        assert_eq!(ready(&cq, NOON + 80), Readiness::Silent);
        let busy = [cq[0], ("K2XX JA1XX -05", NOON + 15)];
        let with = "K2XX".to_string();
        assert_eq!(ready(&busy, NOON + 29), Readiness::Busy { with });
        let me = [cq[0], ("SP6INA JA1XX -05", NOON + 15)];
        assert_eq!(ready(&me, NOON + 29), Readiness::CallsMe);
        let item = &after(&cq).items[0];
        assert_eq!(readiness(item, None, NOON), Readiness::NoProgram);
        let fox = WsjtxStatus {
            special: Some(SpecialOperation::Fox),
            ..status()
        };
        assert_eq!(readiness(item, Some(&fox), NOON), Readiness::Fox);
    }

    #[test]
    fn the_period_comes_from_the_program_or_the_mode() {
        let long = WsjtxStatus {
            tr_period: Some(60),
            ..status()
        };
        assert_eq!(period_ms(Some(&long), "Q65"), 60_000);
        assert_eq!(period_ms(Some(&status()), "FT8"), 15_000);
        assert_eq!(period_ms(None, "ft4"), 7_500);
        let odd = WsjtxStatus {
            tr_period: Some(0),
            ..status()
        };
        assert_eq!(period_ms(Some(&odd), "JT65"), 60_000);
    }

    #[test]
    fn a_running_contact_is_recognised() {
        let nobody = |_: &str| false;
        assert_eq!(running_qso(&status(), nobody), None);
        let set = WsjtxStatus {
            dx_call: "K2XX".to_string(),
            ..status()
        };
        assert_eq!(running_qso(&set, nobody), None, "only a leftover call");
        assert_eq!(
            running_qso(&set, |call| call == "K2XX").as_deref(),
            Some("K2XX")
        );
        let enabled = WsjtxStatus {
            tx_enabled: true,
            ..set
        };
        assert_eq!(running_qso(&enabled, nobody).as_deref(), Some("K2XX"));
        let sending = WsjtxStatus {
            transmitting: true,
            ..status()
        };
        assert_eq!(running_qso(&sending, nobody).as_deref(), Some(""));
    }

    #[test]
    fn stations_are_added_moved_and_removed_after_a_contact() {
        let mut queue = CallQueue::default();
        let first = queue.add("JA1XX", "20m", "FT8", NOON).unwrap();
        let second = queue.add("K2XX", "", "", NOON).unwrap();
        assert_eq!(
            queue.add("ja1xx", "20m", "ft8", NOON),
            Err(NotAdded::Already)
        );
        assert_eq!(
            queue.add("K2XX", "40m", "FT4", NOON),
            Err(NotAdded::Already)
        );
        assert!(
            queue.add("JA1XX", "40m", "FT8", NOON).is_ok(),
            "another band"
        );
        for bad in ["", "ABC", "12", "SP6 INA", "ŻÓŁ1"] {
            assert_eq!(
                queue.add(bad, "", "", NOON),
                Err(NotAdded::NotACall),
                "{bad}"
            );
        }
        queue.shift(second, false);
        queue.shift(second, false);
        assert_eq!(queue.items[0].number, second);
        queue.worked("JA1XX", "15m", "FT8", |_| true);
        assert_eq!(queue.items.len(), 3);
        queue.worked("JA1XX", "20m", "FT8", |added| added < NOON);
        assert_eq!(queue.items.len(), 3, "an old contact from an import");
        queue.worked("JA1XX", "20m", "FT8", |_| true);
        assert!(queue.find(first).is_none());
        queue.worked("K2XX", "80m", "CW", |_| true);
        assert_eq!(queue.items.len(), 1, "a typed call means any band");
        for n in 0..200 {
            let _ = queue.add(&format!("DL{n}A"), "", "", NOON);
        }
        assert_eq!(queue.items.len(), MAX_QUEUED);
        assert_eq!(queue.add("DL999A", "", "", NOON), Err(NotAdded::Full));
    }
}
