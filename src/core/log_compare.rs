// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Porównanie dziennika z dziennikiem w serwisie (`v1.6.0` #4, `4B`): co jest tylko tu, co tylko
//! tam, a co w obu miejscach wygląda inaczej. Czyste reguły, bez sieci i bazy.
//!
//! To samo QSO: ten sam znak, pasmo i grupa emisji, a czas różny najwyżej o 30 minut, jak przy
//! potwierdzeniach. QSO tego samego czasu z innym pasmem albo emisją jest „różne”.

use crate::core::qso::QsoRecord;
use std::collections::{HashMap, HashSet};

const WINDOW_SECS: i64 = 30 * 60;

/// Ile pełnych rekordów „tylko tam” trzymać do podglądu i importu.
pub const MAX_ONLY_THERE: usize = 20_000;

/// Ile różnic pokazać z nazwy.
const MAX_DIFFERENT: usize = 5_000;

/// QSO z dziennika, tyle ile trzeba do porównania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalQso {
    pub id: i64,
    pub callsign: String,
    pub band: String,
    pub mode: String,
    /// Sekundy od 1970-01-01; `None`, gdy data jest niepoprawna.
    pub at: Option<i64>,
}

/// To samo QSO zapisane w dwóch miejscach inaczej.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Different {
    pub qso_id: i64,
    pub callsign: String,
    /// `pasmo emisja` tu i tam.
    pub here: String,
    pub there: String,
}

/// Wynik porównania.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Comparison {
    pub same: usize,
    pub only_here: Vec<LocalQso>,
    pub only_there: Vec<QsoRecord>,
    /// Wszystkie „tylko tam”, także te, które się nie zmieściły w `only_there`.
    pub only_there_count: usize,
    pub different: Vec<Different>,
    pub different_count: usize,
    /// Rekordy bez poprawnej daty i godziny.
    pub unreadable: usize,
    /// Rekordy pod własnym znakiem, którego nie ma w tym dzienniku.
    pub other_call: usize,
}

/// Porównuje dziennik z rekordami przychodzącymi porcjami.
#[derive(Debug)]
pub struct Comparer {
    local: Vec<LocalQso>,
    own_calls: HashSet<String>,
    by_call: HashMap<String, Vec<usize>>,
    taken: Vec<bool>,
    /// Rekordy bez dokładnej pary; czekają do końca, bo ich QSO może pasować do późniejszego.
    left: Vec<(i64, QsoRecord)>,
    result: Comparison,
}

fn same_mode(a: &str, b: &str) -> bool {
    crate::core::database::qsl::modes_match(a, b)
}

impl Comparer {
    #[must_use]
    pub fn new(local: Vec<LocalQso>, mut own_calls: HashSet<String>) -> Self {
        own_calls.remove("");
        let mut by_call: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, qso) in local.iter().enumerate() {
            by_call
                .entry(qso.callsign.to_uppercase())
                .or_default()
                .push(index);
        }
        Self {
            taken: vec![false; local.len()],
            local,
            own_calls,
            by_call,
            left: Vec::new(),
            result: Comparison::default(),
        }
    }

    /// Najbliższe wolne QSO z tym znakiem, które spełnia `fits`.
    fn nearest(&self, call: &str, at: i64, fits: impl Fn(&LocalQso) -> bool) -> Option<usize> {
        let candidates = self.by_call.get(&call.trim().to_uppercase())?.iter();
        candidates
            .filter(|index| !self.taken[**index])
            .filter_map(|index| {
                let qso = &self.local[*index];
                let distance = (qso.at? - at).abs();
                (distance <= WINDOW_SECS && fits(qso)).then_some((distance, *index))
            })
            .min()
            .map(|(_, index)| index)
    }

    /// Ile rekordów czeka bez dokładnej pary.
    #[must_use]
    pub fn unmatched(&self) -> usize {
        self.left.len()
    }

    pub fn push(&mut self, qso: QsoRecord) {
        let own = qso.station_callsign.as_deref().unwrap_or_default().trim();
        if !own.is_empty()
            && !self.own_calls.is_empty()
            && !self.own_calls.contains(&own.to_uppercase())
        {
            self.result.other_call += 1;
            return;
        }
        let at = crate::core::database::qsl::epoch_seconds(&qso.qso_date, &qso.time_on);
        let Some(at) = at else {
            self.result.unreadable += 1;
            return;
        };
        let found = self.nearest(&qso.callsign, at, |local| {
            local.band.eq_ignore_ascii_case(qso.band.trim()) && same_mode(&local.mode, &qso.mode)
        });
        if let Some(index) = found {
            self.taken[index] = true;
            self.result.same += 1;
        } else if self.left.len() < MAX_ONLY_THERE {
            self.left.push((at, qso));
        } else {
            self.result.only_there_count += 1;
        }
    }

    #[must_use]
    pub fn finish(mut self) -> Comparison {
        for (at, qso) in std::mem::take(&mut self.left) {
            let Some(index) = self.nearest(&qso.callsign, at, |_| true) else {
                self.result.only_there_count += 1;
                self.result.only_there.push(qso);
                continue;
            };
            self.taken[index] = true;
            self.result.different_count += 1;
            if self.result.different.len() < MAX_DIFFERENT {
                let local = &self.local[index];
                self.result.different.push(Different {
                    qso_id: local.id,
                    callsign: local.callsign.clone(),
                    here: format!("{} {}", local.band, local.mode),
                    there: format!("{} {}", qso.band.to_lowercase(), qso.mode),
                });
            }
        }
        let locals = self.local.into_iter().zip(self.taken);
        self.result.only_here = locals
            .filter(|(_, taken)| !taken)
            .map(|(qso, _)| qso)
            .collect();
        self.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: i64, call: &str, band: &str, mode: &str, time: &str) -> LocalQso {
        LocalQso {
            id,
            callsign: call.into(),
            band: band.into(),
            mode: mode.into(),
            at: crate::core::database::qsl::epoch_seconds("20261201", time),
        }
    }

    fn remote(call: &str, band: &str, mode: &str, time: &str) -> QsoRecord {
        let mut qso = QsoRecord::new(call, band, mode);
        qso.qso_date = "20261201".into();
        qso.time_on = time.into();
        qso
    }

    #[test]
    fn v160_4b_comparison_finds_missing_and_different_qsos() {
        let rows = vec![
            local(1, "K1AA", "20m", "SSB", "1200"),
            local(2, "K1AA", "20m", "SSB", "1210"),
            local(3, "K2BB", "40m", "CW", "1200"),
            local(4, "K3CC", "20m", "CW", "1200"),
        ];
        let mut comparer = Comparer::new(rows, HashSet::from(["SP6INA".to_string()]));
        let mut foreign = remote("K3CC", "20m", "CW", "1200");
        foreign.station_callsign = Some("SN6A".into());
        comparer.push(foreign);
        // Różne przychodzi przed dokładną parą i nie zabiera jej QSO.
        for qso in [
            remote("K1AA", "80m", "SSB", "1201"),
            remote("k1aa", "20M", "USB", "1200"),
            remote("K2BB", "40m", "CW", "1329"),
            remote("K9ZZ", "20m", "CW", "1200"),
            remote("K9ZZ", "20m", "CW", "bad"),
        ] {
            comparer.push(qso);
        }
        let result = comparer.finish();
        assert_eq!(result.same, 1);
        let here: Vec<_> = result.only_here.iter().map(|qso| qso.id).collect();
        assert_eq!(here, [3, 4]);
        assert_eq!(result.other_call, 1);
        let there: Vec<_> = result
            .only_there
            .iter()
            .map(|q| q.callsign.as_str())
            .collect();
        assert_eq!(there, ["K2BB", "K9ZZ"]);
        assert_eq!(result.different.len(), 1);
        assert_eq!(result.different[0].qso_id, 2);
        assert_eq!(result.different[0].there, "80m SSB");
        assert_eq!(result.unreadable, 1);
    }

    #[test]
    fn v160_4b_comparison_counts_what_does_not_fit() {
        let mut comparer = Comparer::new(Vec::new(), HashSet::new());
        for n in 0..MAX_ONLY_THERE + 7 {
            comparer.push(remote(&format!("K{n}"), "20m", "CW", "1200"));
        }
        let result = comparer.finish();
        assert_eq!(result.only_there.len(), MAX_ONLY_THERE);
        assert_eq!(result.only_there_count, MAX_ONLY_THERE + 7);
    }
}
