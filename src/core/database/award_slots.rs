// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Odczyt liczników `agg_journal_slot` pod widoki dyplomów (`v1.5.0` #6, 6B.2, O12): DXCC
//! Challenge, 5BDXCC, 5BWAZ, CQ DX Marathon i macierz encja × pasmo × emisja. Każde zapytanie
//! idzie po prefiksie klucza głównego `(journal_id, award, …)` — bez `SCAN qso_records`
//! (strażnik `EXPLAIN QUERY PLAN`).
//!
//! Encja `0` jest pomijana w każdym odczycie: `DXCC = 0` w ADIF to brak podmiotu (np. `/MM`), a
//! triggery liczą każdy rekord z wypełnionym `dxcc` (`A-LOW-02`).

use super::LogDatabase;
use crate::core::awards::Counters;
use crate::core::log_index::CANCEL_CHECK_ROWS;
use crate::core::spot_need::{NeedSnapshot, StationKeys, WorkedStations};
use crate::core::worked_squares::WorkedSquares;
use rusqlite::{Result, Row, params};

/// Dyplom DXCC w `agg_journal_slot` (encja = numer DXCC jako tekst).
pub const AWARD_DXCC: &str = "DXCC";
/// Dyplom WAZ w `agg_journal_slot` (encja = strefa CQ `1..=40` jako tekst).
pub const AWARD_WAZ: &str = "WAZ";

/// Wszystkie sloty dyplomu w dzienniku.
pub const AWARD_SLOTS_SQL: &str = "SELECT entity, band, mode, year, worked, conf_paper, \
     conf_lotw, conf_eqsl FROM agg_journal_slot WHERE journal_id = ?1 AND award = ?2 \
     AND entity <> '0'";

/// Lata z QSO dyplomu w dzienniku (od najnowszego).
pub const AWARD_YEARS_SQL: &str = "SELECT DISTINCT year FROM agg_journal_slot \
     WHERE journal_id = ?1 AND award = ?2 AND entity <> '0' ORDER BY year DESC";

/// CQ DX Marathon: liczba różnych encji dyplomu „zrobionych” w roku.
pub const MARATHON_SQL: &str = "SELECT COUNT(DISTINCT entity) FROM agg_journal_slot \
     WHERE journal_id = ?1 AND award = ?2 AND year = ?3 AND worked > 0 AND entity <> '0'";

/// Ocena spotów (`v1.6.0` #1): liczniki DXCC sumowane po latach. Grupowanie idzie w porządku
/// klucza głównego, więc bez sortowania.
pub const NEEDED_SLOTS_SQL: &str = "SELECT entity, band, mode, SUM(worked), SUM(conf_paper), \
     SUM(conf_lotw), SUM(conf_eqsl) FROM agg_journal_slot WHERE journal_id = ?1 AND award = ?2 \
     AND entity <> '0' GROUP BY entity, band, mode";

/// Ocena spotów: znak, pasmo, emisja, `SUBMODE`, lokator i potwierdzenia każdego QSO dziennika.
pub const NEEDED_STATIONS_SQL: &str = "SELECT callsign, band, mode, submode, gridsquare, \
     qsl_rcvd, lotw_qsl_rcvd, eqsl_qsl_rcvd FROM qso_records WHERE journal_id = ?1";

/// Liczniki kraju na paśmie i emisji (wielkimi literami), ze wszystkich lat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeededSlot {
    pub dxcc: u32,
    pub band: String,
    pub mode: String,
    pub counters: Counters,
}

fn count(row: &Row<'_>, column: usize) -> Result<u32> {
    Ok(u32::try_from(row.get::<_, i64>(column)?.max(0)).unwrap_or(u32::MAX))
}

/// Jeden wiersz `agg_journal_slot`: encja, pasmo (bez zmian), emisja (wielkimi literami), rok
/// i liczniki (zrobione, potwierdzone kartą / LoTW / eQSL — dokładnie `'Y'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggSlot {
    pub entity: String,
    pub band: String,
    pub mode: String,
    pub year: i64,
    pub worked: u32,
    pub paper: u32,
    pub lotw: u32,
    pub eqsl: u32,
}

impl LogDatabase {
    /// Sloty dyplomu `award` ([`AWARD_DXCC`], [`AWARD_WAZ`]) w dzienniku.
    pub fn award_slots(&self, journal_id: &str, award: &str) -> Result<Vec<AggSlot>> {
        let mut stmt = self.conn.prepare_cached(AWARD_SLOTS_SQL)?;
        let rows = stmt.query_map(params![journal_id, award], |r| {
            Ok(AggSlot {
                entity: r.get(0)?,
                band: r.get(1)?,
                mode: r.get(2)?,
                year: r.get(3)?,
                worked: count(r, 4)?,
                paper: count(r, 5)?,
                lotw: count(r, 6)?,
                eqsl: count(r, 7)?,
            })
        })?;
        rows.collect()
    }

    /// Liczniki DXCC dziennika do oceny spotów, bez podziału na lata.
    pub fn needed_slots(&self, journal_id: &str) -> Result<Vec<NeededSlot>> {
        let mut stmt = self.conn.prepare_cached(NEEDED_SLOTS_SQL)?;
        let mut rows = stmt.query(params![journal_id, AWARD_DXCC])?;
        let mut slots = Vec::new();
        while let Some(r) = rows.next()? {
            // Numer DXCC pochodzi z kolumny całkowitej; inny tekst nie jest krajem.
            let Ok(dxcc) = r.get::<_, String>(0)?.parse() else {
                continue;
            };
            slots.push(NeededSlot {
                dxcc,
                band: r.get(1)?,
                mode: r.get(2)?,
                counters: Counters {
                    worked: count(r, 3)?,
                    paper: count(r, 4)?,
                    lotw: count(r, 5)?,
                    eqsl: count(r, 6)?,
                },
            });
        }
        Ok(slots)
    }

    /// Znak, pasmo, emisja, `SUBMODE`, lokator (bez wartości: puste) i potwierdzenia każdego
    /// QSO dziennika, bez gromadzenia ich w pamięci. `visit` zwraca `false`, żeby przerwać.
    fn for_each_station(
        &self,
        journal_id: &str,
        mut visit: impl FnMut([&str; 5], Counters) -> bool,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(NEEDED_STATIONS_SQL)?;
        let mut rows = stmt.query(params![journal_id])?;
        while let Some(r) = rows.next()? {
            let text = |column| r.get_ref(column)?.as_str().map_err(rusqlite::Error::from);
            let optional = |column| {
                let text = r.get_ref(column)?.as_str_or_null();
                text.map(Option::unwrap_or_default)
                    .map_err(rusqlite::Error::from)
            };
            // Jak triggery `agg_slot_*`: potwierdza dokładnie `Y`.
            let confirmed = |column| optional(column).map(|text| u32::from(text == "Y"));
            let counters = Counters {
                worked: 1,
                paper: confirmed(5)?,
                lotw: confirmed(6)?,
                eqsl: confirmed(7)?,
            };
            let texts = [text(0)?, text(1)?, text(2)?, optional(3)?, optional(4)?];
            if !visit(texts, counters) {
                break;
            }
        }
        Ok(())
    }

    /// Pełna migawka oceny spotów dziennika i jej `qso_history.seq`, w jednej migawce odczytu;
    /// `None` — anulowano.
    pub fn need_snapshot(
        &self,
        journal_id: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(i64, NeedSnapshot)>> {
        self.read_snapshot(|db| {
            let seq = db.history_seq()?;
            let slots = db.needed_slots(journal_id)?;
            let mut keys = StationKeys::default();
            let mut squares = WorkedSquares::default();
            let mut stopped = false;
            db.for_each_station(journal_id, |[call, band, mode, submode, grid], counters| {
                keys.push(call, band, mode, submode);
                squares.add(band, grid, counters);
                stopped = keys.len().is_multiple_of(CANCEL_CHECK_ROWS) && cancelled();
                !stopped
            })?;
            if stopped || cancelled() {
                return Ok(None);
            }
            let stations = WorkedStations::from_keys(keys);
            let snapshot = NeedSnapshot::new(journal_id, &slots, stations, squares);
            Ok(Some((seq, snapshot)))
        })
    }

    /// Lata z QSO dyplomu w dzienniku, od najnowszego.
    pub fn award_years(&self, journal_id: &str, award: &str) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(AWARD_YEARS_SQL)?;
        let rows = stmt.query_map(params![journal_id, award], |r| r.get(0))?;
        rows.collect()
    }

    /// Lata, kraje i znaki stacji z krajów, które regulamin Marathonu dzieli na dwie encje.
    pub fn marathon_split_calls(
        &self,
        journal_id: &str,
        countries: &str,
    ) -> Result<Vec<(i64, u32, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT CAST(substr(qso_date, 1, 4) AS INTEGER), dxcc, callsign \
             FROM qso_records WHERE journal_id = ?1 AND instr(?2, ',' || dxcc || ',') > 0",
        )?;
        let rows = stmt.query_map(params![journal_id, countries], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        rows.collect()
    }

    /// QSO z DOK-iem: DOK, pasmo, liczniki potwierdzeń i `id`, od najnowszego. Potwierdzenie
    /// z DCL liczy się razem z kartą. DOK ma tylko stacja z Niemiec.
    pub fn dok_contacts(&self, journal_id: &str) -> Result<Vec<(AggSlot, i64)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT upper(trim(e.value)), r.band, r.qsl_rcvd IS 'Y' OR EXISTS (\
                 SELECT 1 FROM qso_extra d WHERE d.qso_id = r.id \
                 AND d.field = 'DCL_QSL_RCVD' AND d.value IN ('Y', 'V')), \
                 r.lotw_qsl_rcvd IS 'Y', r.eqsl_qsl_rcvd IS 'Y', r.id \
             FROM qso_extra e JOIN qso_records r ON r.id = e.qso_id \
             WHERE e.field = 'DARC_DOK' AND trim(e.value) <> '' AND r.journal_id = ?1 \
                 AND COALESCE(r.dxcc, 230) IN (0, 230) \
             ORDER BY r.chrono_utc DESC, r.id DESC",
        )?;
        let rows = stmt.query_map([journal_id], |r| {
            let mark =
                |column: usize| Ok::<_, rusqlite::Error>(u32::from(r.get::<_, bool>(column)?));
            let slot = AggSlot {
                entity: r.get(0)?,
                band: r.get(1)?,
                mode: String::new(),
                year: 0,
                worked: 1,
                paper: mark(2)?,
                lotw: mark(3)?,
                eqsl: mark(4)?,
            };
            Ok((slot, r.get(5)?))
        })?;
        rows.collect()
    }

    /// CQ DX Marathon: `COUNT(DISTINCT entity)` dyplomu w roku (tylko „zrobione”).
    pub fn marathon_count(&self, journal_id: &str, award: &str, year: i64) -> Result<usize> {
        let mut stmt = self.conn.prepare_cached(MARATHON_SQL)?;
        let count: i64 = stmt.query_row(params![journal_id, award, year], |r| r.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}
