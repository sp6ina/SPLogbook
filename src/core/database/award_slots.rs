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
use rusqlite::{Result, params};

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
            let count = |i: usize| -> Result<u32> {
                Ok(u32::try_from(r.get::<_, i64>(i)?.max(0)).unwrap_or(u32::MAX))
            };
            Ok(AggSlot {
                entity: r.get(0)?,
                band: r.get(1)?,
                mode: r.get(2)?,
                year: r.get(3)?,
                worked: count(4)?,
                paper: count(5)?,
                lotw: count(6)?,
                eqsl: count(7)?,
            })
        })?;
        rows.collect()
    }

    /// Lata z QSO dyplomu w dzienniku, od najnowszego.
    pub fn award_years(&self, journal_id: &str, award: &str) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(AWARD_YEARS_SQL)?;
        let rows = stmt.query_map(params![journal_id, award], |r| r.get(0))?;
        rows.collect()
    }

    /// CQ DX Marathon: `COUNT(DISTINCT entity)` dyplomu w roku (tylko „zrobione”).
    pub fn marathon_count(&self, journal_id: &str, award: &str, year: i64) -> Result<usize> {
        let mut stmt = self.conn.prepare_cached(MARATHON_SQL)?;
        let count: i64 = stmt.query_row(params![journal_id, award, year], |r| r.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}
