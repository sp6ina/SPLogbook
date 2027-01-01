// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zapytania SQL pod `core::log_index` (`v1.5.0` #5, roadmapa v3 §5.3). Każde zapytanie jest
//! ograniczone do dziennika (`journal_id = ?`) albo do `rowid` z FTS i objęte strażnikiem
//! `EXPLAIN QUERY PLAN`; listy `id` są dzielone na porcje [`ID_CHUNK`] (dużo poniżej
//! `SQLITE_MAX_VARIABLE_NUMBER`).

use super::LogDatabase;
use super::qso_store::{fts_phrase, sanitize_search_text};
use super::schema::{ORDER_CHRONO_DESC, QSO_SQL, collect_qsos};
use crate::core::qso::QsoRecord;
use crate::core::text::escape_like;
use rusqlite::{Result, params_from_iter};

/// Najwięcej `id` w jednym `IN (...)`.
pub const ID_CHUNK: usize = 200;

/// Wąski wiersz pod `LogIndex` (bez pełnego `QsoRecord`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRow {
    pub id: i64,
    pub chrono_utc: Option<i64>,
    pub callsign: String,
    pub gridsquare: Option<String>,
    pub dxcc: Option<u32>,
    pub country: Option<String>,
    pub band: String,
    pub mode: String,
    pub cqz: Option<u32>,
    pub qsl_rcvd: String,
    pub lotw_qsl_rcvd: String,
    pub eqsl_qsl_rcvd: String,
    pub qso_date: String,
    pub time_on: String,
}

impl IndexRow {
    /// Wąski wiersz z zapisanego rekordu (gdy odczyt po zapisie zawiódł, indeks dostaje
    /// zapisany rekord, a nie stary — audyt MED-08). `None` dla rekordu bez `id`.
    #[must_use]
    pub fn from_qso(qso: &QsoRecord) -> Option<Self> {
        Some(Self {
            id: qso.id?,
            chrono_utc: super::schema::chrono_utc(&qso.qso_date, &qso.time_on),
            callsign: qso.callsign.clone(),
            gridsquare: qso.gridsquare.clone(),
            dxcc: qso.dxcc,
            country: qso.country.clone(),
            band: qso.band.clone(),
            mode: qso.mode.clone(),
            cqz: qso.cqz,
            qsl_rcvd: qso.qsl_rcvd.clone(),
            lotw_qsl_rcvd: qso.lotw_qsl_rcvd.clone(),
            eqsl_qsl_rcvd: qso.eqsl_qsl_rcvd.clone(),
            qso_date: qso.qso_date.clone(),
            time_on: qso.time_on.clone(),
        })
    }
}

/// Kolumny [`IndexRow`] w kolejności odczytu.
pub(crate) const INDEX_ROW_COLUMNS: &str = "id, chrono_utc, callsign, gridsquare, dxcc, country, \
     band, mode, cqz, COALESCE(qsl_rcvd, ''), COALESCE(lotw_qsl_rcvd, ''), \
     COALESCE(eqsl_qsl_rcvd, ''), qso_date, time_on";

/// Strumień dziennika pod budowę indeksu (`ORDER_CHRONO_DESC`, indeks dziennika).
pub(crate) fn index_rows_sql() -> String {
    format!(
        "SELECT {INDEX_ROW_COLUMNS} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_DESC}"
    )
}

fn index_row(row: &rusqlite::Row<'_>) -> Result<IndexRow> {
    Ok(IndexRow {
        id: row.get(0)?,
        chrono_utc: row.get(1)?,
        callsign: row.get(2)?,
        gridsquare: row.get(3)?,
        dxcc: row.get(4)?,
        country: row.get(5)?,
        band: row.get(6)?,
        mode: row.get(7)?,
        cqz: row.get(8)?,
        qsl_rcvd: row.get(9)?,
        lotw_qsl_rcvd: row.get(10)?,
        eqsl_qsl_rcvd: row.get(11)?,
        qso_date: row.get(12)?,
        time_on: row.get(13)?,
    })
}

/// Wąskie wiersze `count` wskazanych `id` dziennika.
pub(crate) fn index_rows_by_ids_sql(count: usize) -> String {
    format!(
        "SELECT {INDEX_ROW_COLUMNS} FROM qso_records WHERE journal_id = ?1 AND id IN ({})",
        placeholders(2, count)
    )
}

/// Pełne rekordy `count` wskazanych `id` dziennika (strona).
pub(crate) fn qsos_by_ids_sql(count: usize) -> String {
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 AND id IN ({})",
        QSO_SQL.select_columns,
        placeholders(2, count)
    )
}

/// `LIKE` z escapowaniem na kolumnach `columns` dziennika (`?1` dziennik, `?2` wzorzec).
pub(crate) fn like_ids_sql(columns: &[&str]) -> String {
    let any = columns
        .iter()
        .map(|c| format!("{c} LIKE ?2 ESCAPE '\\'"))
        .collect::<Vec<_>>()
        .join(" OR ");
    format!("SELECT id FROM qso_records WHERE journal_id = ?1 AND ({any})")
}

/// Niepełna data filtra zaawansowanego: porównanie tekstu `qso_date` w dzienniku.
pub(crate) fn date_text_ids_sql(from: bool, to: bool) -> String {
    let mut sql = "SELECT id FROM qso_records WHERE journal_id = ?1".to_string();
    let next = if from { "?3" } else { "?2" };
    if from {
        sql.push_str(" AND qso_date >= ?2");
    }
    if to {
        sql.push_str(" AND qso_date <= ");
        sql.push_str(next);
    }
    sql
}

/// Zapytanie FTS5 (`?1` = `{kolumny} : "fraza"`).
pub(crate) const FTS_IDS_SQL: &str = "SELECT rowid FROM qso_fts WHERE qso_fts MATCH ?1";

fn placeholders(from: usize, count: usize) -> String {
    (from..from + count)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Wyniki pojedynczej kolumny `id` dla zapytania z parametrami tekstowymi i liczbowymi.
fn ids_of(db: &LogDatabase, sql: &str, params: &[&dyn rusqlite::ToSql]) -> Result<Vec<i64>> {
    let mut stmt = db.conn.prepare_cached(sql)?;
    let rows = stmt.query_map(params, |r| r.get(0))?;
    rows.collect()
}

impl LogDatabase {
    /// Przekazuje wąskie wiersze dziennika w porządku `ORDER_CHRONO_DESC` bez gromadzenia ich
    /// w pamięci (budowa `LogIndex` przy 500k QSO nie tworzy `Vec<QsoRecord>`).
    pub fn for_each_index_row(
        &self,
        journal_id: &str,
        mut visit: impl FnMut(IndexRow) -> Result<()>,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(&index_rows_sql())?;
        let mut rows = stmt.query([journal_id])?;
        while let Some(row) = rows.next()? {
            visit(index_row(row)?)?;
        }
        Ok(())
    }

    /// Wąskie wiersze wskazanych `id` dziennika (delty `LogIndex`); brakujące `id` są
    /// pomijane (rekord usunięty albo w innym dzienniku).
    pub fn index_rows_by_ids(&self, journal_id: &str, ids: &[i64]) -> Result<Vec<IndexRow>> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(ID_CHUNK) {
            let mut stmt = self
                .conn
                .prepare_cached(&index_rows_by_ids_sql(chunk.len()))?;
            let params = std::iter::once(rusqlite::types::Value::from(journal_id.to_string()))
                .chain(chunk.iter().map(|id| rusqlite::types::Value::from(*id)));
            let rows = stmt.query_map(params_from_iter(params), index_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Pełne rekordy widocznej strony (cache stron): `id IN (...)` w porcjach ≤ [`ID_CHUNK`],
    /// bez pól `qso_extra` (tabela ich nie pokazuje). Kolejność wyniku dowolna.
    pub fn qsos_by_ids(&self, journal_id: &str, ids: &[i64]) -> Result<Vec<QsoRecord>> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(ID_CHUNK) {
            let mut stmt = self.conn.prepare_cached(&qsos_by_ids_sql(chunk.len()))?;
            let params = std::iter::once(rusqlite::types::Value::from(journal_id.to_string()))
                .chain(chunk.iter().map(|id| rusqlite::types::Value::from(*id)));
            out.extend(collect_qsos(&mut stmt, params_from_iter(params))?);
        }
        Ok(out)
    }

    /// Pełne rekordy `ids` dziennika **z** polami `qso_extra` (`10B.1b`, `B-09`): porcje
    /// ≤ [`ID_CHUNK`] zamiast zapytania na każde `id` — np. kopia rekordów do cofnięcia
    /// masowego usunięcia. Wynik rosnąco po `id`; brakujące `id` są pomijane.
    pub fn qsos_with_extras_by_ids(&self, journal_id: &str, ids: &[i64]) -> Result<Vec<QsoRecord>> {
        let mut out = self.qsos_by_ids(journal_id, ids)?;
        self.attach_extras(&mut out)?;
        out.sort_by_key(|q| q.id);
        Ok(out)
    }

    /// Jak [`Self::qsos_with_extras_by_ids`], ale z każdego dziennika: próba wysyłki zna QSO po
    /// `id`, a operator mógł je w tym czasie przenieść.
    pub fn qsos_anywhere_by_ids(&self, ids: &[i64]) -> Result<Vec<QsoRecord>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.extend(self.get_qso_by_id(*id)?);
        }
        Ok(out)
    }

    /// Dopisuje pola `qso_extra` do rekordów wczytanych bez nich; kolejność zostaje.
    pub fn attach_extras(&self, qsos: &mut [QsoRecord]) -> Result<()> {
        let ids: Vec<i64> = qsos.iter().filter_map(|qso| qso.id).collect();
        let mut extras: std::collections::HashMap<i64, Vec<(String, String)>> =
            std::collections::HashMap::new();
        for chunk in ids.chunks(ID_CHUNK) {
            let sql = format!(
                "SELECT qso_id, field, value FROM qso_extra WHERE qso_id IN ({}) \
                 ORDER BY qso_id, field",
                placeholders(1, chunk.len())
            );
            let mut stmt = self.conn.prepare_cached(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, field, value) = row?;
                extras.entry(id).or_default().push((field, value));
            }
        }
        for qso in qsos {
            if let Some(fields) = qso.id.and_then(|id| extras.remove(&id)) {
                qso.extra_fields = fields;
            }
        }
        Ok(())
    }

    /// Szybki filtr dziennika na polach poza `LogIndex` (imię, QTH, komentarz), `needle_upper`
    /// wielkimi literami: od 3 znaków FTS5 `trigram` z filtrem kolumn `{name qth comment}`, krócej
    /// `LIKE` z escapowanymi `%`, `_`, `\` (dziennik przez indeks, ASCII bez wielkości liter).
    pub fn quick_text_ids(&self, journal_id: &str, needle_upper: &str) -> Result<Vec<i64>> {
        self.text_ids(journal_id, needle_upper, &["name", "qth", "comment"])
    }

    /// Tekst filtra zaawansowanego (`AdvancedQsoFilter::callsign_query`): znak, imię, komentarz.
    pub fn advanced_text_ids(&self, journal_id: &str, needle_upper: &str) -> Result<Vec<i64>> {
        self.text_ids(journal_id, needle_upper, &["callsign", "name", "comment"])
    }

    /// QSO dziennika z wartością `Y` w polu dodatkowym (filtr stanu w serwisie).
    pub fn marked_ids(&self, journal_id: &str, field: &str) -> Result<Vec<i64>> {
        self.conn
            .prepare_cached(
                "SELECT r.id FROM qso_extra e JOIN qso_records r ON r.id = e.qso_id \
                 WHERE e.field = ?1 AND e.value = 'Y' AND r.journal_id = ?2",
            )?
            .query_map([field, journal_id], |row| row.get(0))?
            .collect()
    }

    /// QSO z fragmentem rejonu RDA lub powiatu, DOK albo innego programu.
    pub fn reference_ids(&self, journal_id: &str, needle: &str) -> Result<Vec<i64>> {
        let sql = format!(
            "SELECT id FROM qso_records WHERE journal_id = ?1 \
             AND ({} OR id IN (SELECT value FROM json_each(?3)))",
            super::search::reference_condition("?2")
        );
        let needle = sanitize_search_text(needle);
        let old = match self.old_rda_ids(Some(journal_id), &needle)? {
            old if old.is_empty() => "[]".to_string(),
            old => old,
        };
        let pattern = format!("%{}%", escape_like(&needle));
        ids_of(self, &sql, &[&journal_id, &pattern, &old])
    }

    /// `id` QSO filtra zaawansowanego.
    pub fn advanced_ids(
        &self,
        filter: &super::AdvancedQsoFilter,
    ) -> Result<std::collections::HashSet<i64>> {
        let (conditions, values) = self.filter_conditions(filter)?;
        let sql = format!(
            "SELECT id FROM qso_records WHERE 1=1{}",
            super::search::where_clause(&conditions)
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let values = values.iter().map(AsRef::as_ref);
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |r| r.get(0))?;
        rows.collect()
    }

    fn text_ids(&self, journal_id: &str, needle_upper: &str, columns: &[&str]) -> Result<Vec<i64>> {
        if let Some(phrase) = fts_phrase(needle_upper) {
            let query = format!("{{{}}} : {phrase}", columns.join(" "));
            return ids_of(self, FTS_IDS_SQL, &[&query]);
        }
        // To samo oczyszczenie co fraza FTS5: `\0` ucinałby wzorzec `LIKE` (`F-LOW-12`).
        let needle = sanitize_search_text(needle_upper);
        let pattern = format!("%{}%", escape_like(&needle));
        ids_of(self, &like_ids_sql(columns), &[&journal_id, &pattern])
    }

    /// Zakres dat filtra zaawansowanego podany niepełną datą (tekstowe porównanie `qso_date`,
    /// jak `search_qsos_advanced`): `id` spełniające oba ograniczenia.
    pub fn date_text_ids(
        &self,
        journal_id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<Vec<i64>> {
        let mut values: Vec<String> = vec![journal_id.to_string()];
        values.extend(from.map(str::to_string));
        values.extend(to.map(super::search::end_of_period));
        let mut stmt = self
            .conn
            .prepare_cached(&date_text_ids_sql(from.is_some(), to.is_some()))?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |r| r.get(0))?;
        rows.collect()
    }
}
