// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Co mogę jeszcze potwierdzić” (`v1.6.0` #4, `4B`): QSO, których potwierdzenie dałoby nowy kraj
//! albo nowe pasmo w DXCC. Liczone z `LogIndex` poza wątkiem okna.

use crate::core::awards::views::CHALLENGE_BANDS;
use crate::core::log_index::{LogIndex, NO_DXCC, flags};
use std::collections::{BTreeMap, HashSet};

/// Ile braków pokazuje lista; resztę podaje liczbą.
pub const LISTED_SLOTS: usize = 300;
/// Ile QSO sprawdzić na jeden brak: im więcej stacji, tym większa szansa na dobrą drogę.
const PER_SLOT: usize = 8;

/// Co da potwierdzenie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GapKind {
    Country,
    Band,
}

/// Jeden brak: kraj na paśmie i najnowsze QSO różnych stacji, które by go zamknęły.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub kind: GapKind,
    pub dxcc: u16,
    pub band: String,
    pub candidates: Vec<i64>,
    /// Ile QSO pasuje razem z tymi, których nie ma w `candidates`.
    pub total: usize,
}

/// Wszystkie braki, najpierw nowe kraje; `left` mówi, ilu lista nie zmieściła.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gaps {
    pub gaps: Vec<Gap>,
    pub left: usize,
}

/// Braki dziennika. Do DXCC liczą się karta papierowa i LoTW, tak jak w tabelach dyplomów;
/// potwierdzenie z eQSL i QRZ oraz trafienie w Club Log braku nie zamyka.
#[must_use]
pub fn find_gaps(index: &LogIndex, limit: usize) -> Gaps {
    let bands = CHALLENGE_BANDS.map(|band| {
        let band = index.interners().band.lookup(band)?;
        u8::try_from(band).ok()
    });
    let column = |band: u8| bands.iter().position(|known| *known == Some(band));
    let counted = || {
        index
            .entries()
            .filter(|entry| entry.dxcc != NO_DXCC && entry.dxcc != 0)
    };
    let mut countries = HashSet::new();
    let mut slots = HashSet::new();
    for entry in counted() {
        if entry.flags & (flags::QSL_Y | flags::LOTW_Y | flags::LOTW_V) != 0 {
            countries.insert(entry.dxcc);
            slots.insert((entry.dxcc, entry.band));
        }
    }
    // Indeks idzie od najnowszego QSO, więc pierwsze wzięte są najnowsze.
    let mut open: BTreeMap<(GapKind, u16, usize), (Vec<(u32, i64)>, usize)> = BTreeMap::new();
    for entry in counted() {
        let Some(column) = column(entry.band) else {
            continue;
        };
        if slots.contains(&(entry.dxcc, entry.band)) {
            continue;
        }
        let kind = if countries.contains(&entry.dxcc) {
            GapKind::Band
        } else {
            GapKind::Country
        };
        let (found, total) = open.entry((kind, entry.dxcc, column)).or_default();
        *total += 1;
        if found.len() < PER_SLOT && found.iter().all(|(call, _)| *call != entry.call) {
            found.push((entry.call, entry.id));
        }
    }
    let left = open.len().saturating_sub(limit);
    let gaps = open
        .into_iter()
        .take(limit)
        .map(|((kind, dxcc, column), (found, total))| Gap {
            kind,
            dxcc,
            band: CHALLENGE_BANDS[column].to_string(),
            candidates: found.into_iter().map(|(_, id)| id).collect(),
            total,
        })
        .collect();
    Gaps { gaps, left }
}

/// Którędy druga stacja może potwierdzić QSO.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Routes {
    /// Dzień ostatniej wysyłki stacji do LoTW.
    pub lotw: Option<String>,
    pub eqsl_ag: bool,
    pub other_log: bool,
    pub manager: Option<String>,
}

impl Routes {
    /// Im więcej, tym pewniejsza droga do DXCC: LoTW, menedżer, wpis w logu drugiej stacji.
    /// eQSL jest na końcu, bo ARRL go nie uznaje.
    #[must_use]
    pub fn weight(&self) -> u8 {
        u8::from(self.lotw.is_some()) * 8
            + u8::from(self.manager.is_some()) * 4
            + u8::from(self.other_log) * 2
            + u8::from(self.eqsl_ag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::database::LogDatabase;
    use crate::core::qso::QsoRecord;

    fn log(qsos: &[(&str, u32, &str, &str, &str)]) -> (LogIndex, Vec<i64>) {
        let db = LogDatabase::open_in_memory().unwrap();
        let ids = qsos
            .iter()
            .enumerate()
            .map(|(n, (call, dxcc, band, lotw, eqsl))| {
                let mut qso = QsoRecord::new(*call, *band, "CW");
                qso.qso_date = "20261201".into();
                qso.time_on = format!("12{n:02}");
                qso.dxcc = Some(*dxcc);
                qso.lotw_qsl_rcvd = (*lotw).into();
                qso.eqsl_qsl_rcvd = (*eqsl).into();
                db.insert_qso(&qso).unwrap()
            })
            .collect();
        (LogIndex::build(&db, "DEFAULT").unwrap(), ids)
    }

    #[test]
    fn v160_4b_gaps_are_new_countries_first_and_ignore_what_does_not_count() {
        let (index, ids) = log(&[
            // USA: 20 m potwierdzone, 40 m tylko w eQSL, więc pasmo nadal brakuje.
            ("K1AA", 291, "20m", "Y", ""),
            ("K2BB", 291, "20m", "", ""),
            ("K3CC", 291, "40m", "", "Y"),
            // Japonia bez potwierdzeń: nowy kraj; ta sama stacja jest na liście raz.
            ("JA1AA", 339, "15m", "", ""),
            ("JA1AA", 339, "15m", "", ""),
            ("JA2BB", 339, "15m", "", ""),
            // 60 m nie liczy się do DXCC, a DXCC 0 to nie kraj.
            ("G4AA", 223, "60m", "", ""),
            ("X1X/MM", 0, "20m", "", ""),
        ]);
        let found = find_gaps(&index, 10);
        assert_eq!(found.left, 0);
        let short: Vec<_> = found
            .gaps
            .iter()
            .map(|gap| (gap.kind, gap.dxcc, gap.band.as_str(), gap.total))
            .collect();
        assert_eq!(
            short,
            [
                (GapKind::Country, 339, "15m", 3),
                (GapKind::Band, 291, "40m", 1),
            ]
        );
        assert_eq!(found.gaps[0].candidates, [ids[5], ids[4]]);
        let short = find_gaps(&index, 1);
        assert_eq!((short.gaps.len(), short.left), (1, 1));
        assert_eq!(find_gaps(&LogIndex::empty("DEFAULT"), 5), Gaps::default());
    }

    #[test]
    fn v160_4b_a_route_that_counts_for_dxcc_wins() {
        let eqsl = Routes {
            eqsl_ag: true,
            other_log: true,
            ..Routes::default()
        };
        let lotw = Routes {
            lotw: Some("2026-12-01".into()),
            ..Routes::default()
        };
        assert!(lotw.weight() > eqsl.weight());
        assert!(eqsl.weight() > Routes::default().weight());
    }
}
