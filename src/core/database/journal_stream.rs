// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.5.0` #5 (5B.2): strumieniowy odczyt całego dziennika bez `Vec<QsoRecord>`.
//!
//! Eksport ADI, ADX i CSV oraz przebudowa dyplomów czytają rekord po rekordzie przez pulę
//! RO `DbHandle` (blokada pisarza nie jest trzymana przez czas odczytu dziennika). Nagłówki
//! ADI/ADX zależą od wszystkich rekordów (`USERDEF`), więc eksport robi dwa przebiegi w jednej
//! transakcji odczytu — oba widzą tę samą migawkę, a wynik jest bajt w bajt taki jak
//! eksport z wycinka (`export_adif`, `export_adx`, `export_csv`).

use super::LogDatabase;
use super::schema::{ORDER_CHRONO_ASC, ORDER_CHRONO_DESC, QSO_SQL, qso_from_row};
use crate::core::adif::{AdifEngine, ExportHeader};
use crate::core::contest_spot::{ContestScope, ContestSnapshot};
use crate::core::csv_export::{CsvColumn, CsvDialect, csv_header_line, csv_row_line};
use crate::core::own_station::fill_own_call;
use crate::core::qso::QsoRecord;
use rusqlite::{Result, params};
use std::collections::HashMap;
use std::io::Write;
use std::ops::ControlFlow;

/// Błąd eksportu strumieniowego: odczyt bazy albo zapis do pliku.
#[derive(Debug)]
pub enum ExportStreamError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl std::fmt::Display for ExportStreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ExportStreamError {}

impl From<rusqlite::Error> for ExportStreamError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<std::io::Error> for ExportStreamError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Pełne rekordy dziennika; `newest_first` = `ORDER_CHRONO_DESC`, inaczej `ORDER_CHRONO_ASC`.
pub(crate) fn journal_qsos_sql(newest_first: bool) -> String {
    let order = if newest_first {
        ORDER_CHRONO_DESC
    } else {
        ORDER_CHRONO_ASC
    };
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 ORDER BY {order}",
        QSO_SQL.select_columns
    )
}

/// QSO dziennika w oknie `chrono_utc` (sesja zawodów).
pub(crate) fn chrono_window_sql() -> String {
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 AND chrono_utc >= ?2 \
         AND chrono_utc <= ?3 ORDER BY {ORDER_CHRONO_DESC}",
        QSO_SQL.select_columns
    )
}

/// QSO dziennika z `chrono_utc = NULL` (data lub czas spoza formatu ADIF).
pub(crate) fn chrono_null_sql() -> String {
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 AND chrono_utc IS NULL \
         ORDER BY id DESC",
        QSO_SQL.select_columns
    )
}

/// Kolumny rekordów potrzebne dyplomom (`AwardKeys`) — wąski strumień przebudowy (`v1.5.0` #6).
pub(crate) const AWARD_ROW_COLUMNS: &str = "id, callsign, band, mode, dxcc, cqz, state, \
     continent, iota, sota_ref, pota_ref, pga_ref, wwff_ref, comment, gridsquare, prop_mode, \
     qsl_rcvd, lotw_qsl_rcvd, eqsl_qsl_rcvd, qso_date, time_on, journal_id, \
     submode, cnty, vucc_grids";

/// Wąski strumień dyplomów dziennika (rosnąco po `chrono_utc`, indeks dziennika).
pub(crate) fn award_rows_sql() -> String {
    format!(
        "SELECT {AWARD_ROW_COLUMNS} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_ASC}"
    )
}

/// Pola spoza mapowania (`qso_extra`) wszystkich rekordów dziennika.
pub(crate) const JOURNAL_EXTRAS_SQL: &str = "SELECT e.qso_id, e.field, e.value FROM qso_extra e \
     JOIN qso_records q ON q.id = e.qso_id \
     WHERE q.journal_id = ?1 ORDER BY e.qso_id, e.field";

impl LogDatabase {
    /// Przekazuje rekordy dziennika po jednym, bez gromadzenia ich w pamięci. `visit` może
    /// przerwać odczyt (`ControlFlow::Break`).
    pub fn for_each_qso_for_journal(
        &self,
        journal_id: &str,
        newest_first: bool,
        mut visit: impl FnMut(QsoRecord) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(&journal_qsos_sql(newest_first))?;
        let mut rows = stmt.query(params![journal_id])?;
        while let Some(row) = rows.next()? {
            if visit(qso_from_row(row)?).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Przekazuje rekordy dziennika z samymi polami dyplomów (`AWARD_ROW_COLUMNS`; reszta
    /// `QsoRecord` domyślna) — przebudowa `AwardsEngine` bez pełnych rekordów.
    pub fn for_each_award_row(
        &self,
        journal_id: &str,
        mut visit: impl FnMut(QsoRecord) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(&award_rows_sql())?;
        let mut rows = stmt.query(params![journal_id])?;
        while let Some(r) = rows.next()? {
            let qso = QsoRecord {
                id: Some(r.get(0)?),
                callsign: r.get(1)?,
                band: r.get(2)?,
                mode: r.get(3)?,
                dxcc: r.get(4)?,
                cqz: r.get(5)?,
                state: r.get(6)?,
                continent: r.get(7)?,
                iota: r.get(8)?,
                sota_ref: r.get(9)?,
                pota_ref: r.get(10)?,
                pga_ref: r.get(11)?,
                wwff_ref: r.get(12)?,
                comment: r.get(13)?,
                gridsquare: r.get(14)?,
                prop_mode: r.get(15)?,
                qsl_rcvd: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
                lotw_qsl_rcvd: r.get::<_, Option<String>>(17)?.unwrap_or_default(),
                eqsl_qsl_rcvd: r.get::<_, Option<String>>(18)?.unwrap_or_default(),
                qso_date: r.get(19)?,
                time_on: r.get(20)?,
                journal_id: r.get(21)?,
                submode: r.get(22)?,
                cnty: r.get(23)?,
                vucc_grids: r.get(24)?,
                ..QsoRecord::default()
            };
            if visit(qso).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Pola `qso_extra` rekordów dziennika (zwykle nieliczne), wg `id` rekordu.
    pub fn extra_fields_for_journal(
        &self,
        journal_id: &str,
    ) -> Result<HashMap<i64, Vec<(String, String)>>> {
        let mut stmt = self.conn.prepare_cached(JOURNAL_EXTRAS_SQL)?;
        let rows = stmt.query_map(params![journal_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut by_id: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        for row in rows {
            let (id, field, value) = row?;
            by_id.entry(id).or_default().push((field, value));
        }
        Ok(by_id)
    }

    /// QSO dziennika, które mogą należeć do okna czasu `[from, to]` (sekundy UTC): rekordy
    /// z `chrono_utc` w oknie i wszystkie z `chrono_utc = NULL` (wywołujący filtruje je
    /// dokładnie, np. `ContestSession::contains`). Od najnowszego.
    pub fn qsos_in_chrono_window(
        &self,
        journal_id: &str,
        from: i64,
        to: i64,
    ) -> Result<Vec<QsoRecord>> {
        let mut out = Vec::new();
        let mut stmt = self.conn.prepare_cached(&chrono_window_sql())?;
        let rows = stmt.query_map(params![journal_id, from, to], qso_from_row)?;
        for row in rows {
            out.push(row?);
        }
        let mut stmt = self.conn.prepare_cached(&chrono_null_sql())?;
        let rows = stmt.query_map(params![journal_id], qso_from_row)?;
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// QSO sesji zawodów gotowe do oceny spotów i `qso_history.seq`, w jednej migawce odczytu;
    /// `None` — anulowano.
    pub fn contest_snapshot(
        &self,
        scope: &ContestScope,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(i64, ContestSnapshot)>> {
        let session = scope.session();
        let (from, to) = session.chrono_window();
        let (seq, rows) = self.read_snapshot(|db| {
            Ok((
                db.history_seq()?,
                db.qsos_in_chrono_window(&session.journal_id, from, to)?,
            ))
        })?;
        if cancelled() {
            return Ok(None);
        }
        Ok(Some((seq, ContestSnapshot::new(scope.clone(), &rows))))
    }

    /// Eksport ADI dziennika w porządku chronologicznym z polami `qso_extra`; zwraca liczbę
    /// rekordów. Bajt w bajt jak `export_adif(get_all_qsos_for_journal_with_extras(..))`.
    pub fn export_journal_adif<W: Write>(
        &self,
        journal_id: &str,
        writer: W,
    ) -> std::result::Result<usize, ExportStreamError> {
        self.export_journal_document(journal_id, writer, ExportFormat::Adif)
    }

    /// Wszystkie QSO bazy, ze wszystkich dzienników, w jednym pliku ADIF; zwraca ich liczbę.
    pub fn export_whole_log_adif<W: Write>(
        &self,
        mut writer: W,
    ) -> std::result::Result<usize, ExportStreamError> {
        let mut journals = self.journal_ids()?;
        journals.sort();
        journals.dedup();
        let mut all = Vec::new();
        for journal in journals {
            let call = self.known_own_call(&journal)?;
            let mut qsos = self.get_all_qsos_for_journal_with_extras(&journal)?;
            for qso in &mut qsos {
                fill_own_call(qso, call.as_deref());
            }
            all.append(&mut qsos);
        }
        writer.write_all(crate::core::adif::export_adif(&all).as_bytes())?;
        writer.flush()?;
        Ok(all.len())
    }

    /// Eksport ADX dziennika; bajt w bajt jak `export_adx(get_all_qsos_for_journal_with_extras(..))`.
    pub fn export_journal_adx<W: Write>(
        &self,
        journal_id: &str,
        writer: W,
    ) -> std::result::Result<usize, ExportStreamError> {
        self.export_journal_document(journal_id, writer, ExportFormat::Adx)
    }

    /// Eksport CSV rekordów dziennika (porządek chronologiczny), dla których `keep` zwraca
    /// `true`; bajt w bajt jak `export_csv` na tych samych rekordach. Zwraca liczbę wierszy.
    pub fn export_journal_csv<W: Write>(
        &self,
        journal_id: &str,
        columns: &[CsvColumn],
        dialect: impl Into<CsvDialect>,
        include_header: bool,
        mut keep: impl FnMut(&QsoRecord) -> bool,
        mut writer: W,
    ) -> std::result::Result<usize, ExportStreamError> {
        let dialect = dialect.into();
        // Pola dodatkowe i wiersze z jednej chwili; wewnątrz otwartej migawki już tak jest.
        let snapshot = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        if include_header {
            writer.write_all(csv_header_line(columns, dialect.delimiter).as_bytes())?;
        }
        let mut extras = self.extra_fields_for_journal(journal_id)?;
        let mut count = 0usize;
        let mut failure = None;
        self.for_each_qso_for_journal(journal_id, false, |mut qso| {
            if let Some(fields) = qso.id.and_then(|id| extras.remove(&id)) {
                qso.extra_fields = fields;
            }
            if !keep(&qso) {
                return ControlFlow::Continue(());
            }
            match writer.write_all(csv_row_line(&qso, columns, dialect).as_bytes()) {
                Ok(()) => {
                    count += 1;
                    ControlFlow::Continue(())
                }
                Err(e) => {
                    failure = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        if let Some(e) = failure {
            return Err(e.into());
        }
        if let Some(snapshot) = snapshot {
            snapshot.commit()?;
        }
        writer.flush()?;
        Ok(count)
    }

    fn export_journal_document<W: Write>(
        &self,
        journal_id: &str,
        mut writer: W,
        format: ExportFormat,
    ) -> std::result::Result<usize, ExportStreamError> {
        // Jedna migawka dla obu przebiegów (nagłówek zależy od wszystkich rekordów).
        let snapshot = self.conn.unchecked_transaction()?;
        let mut extras = self.extra_fields_for_journal(journal_id)?;
        let mut header = ExportHeader::default();
        self.for_each_qso_for_journal(journal_id, false, |qso| {
            header.add(&qso);
            if let Some(fields) = qso.id.and_then(|id| extras.get(&id)) {
                header.add_extras(fields);
            }
            ControlFlow::Continue(())
        })?;
        match format {
            ExportFormat::Adif => {
                AdifEngine::write_adif_header(&mut writer, &header)?;
            }
            ExportFormat::Adx => {
                AdifEngine::write_adx_header(&mut writer, &header)?;
            }
        }
        let call = self.known_own_call(journal_id)?;
        let mut count = 0usize;
        let mut failure = None;
        self.for_each_qso_for_journal(journal_id, false, |mut qso| {
            fill_own_call(&mut qso, call.as_deref());
            if let Some(fields) = qso.id.and_then(|id| extras.remove(&id)) {
                qso.extra_fields = fields;
            }
            let written = match format {
                ExportFormat::Adif => AdifEngine::write_adif_record(&mut writer, &qso),
                ExportFormat::Adx => AdifEngine::write_adx_record(&mut writer, &qso),
            };
            match written {
                Ok(()) => {
                    count += 1;
                    ControlFlow::Continue(())
                }
                Err(e) => {
                    failure = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        drop(snapshot);
        if let Some(e) = failure {
            return Err(e.into());
        }
        if format == ExportFormat::Adx {
            AdifEngine::write_adx_footer(&mut writer)?;
        }
        writer.flush()?;
        Ok(count)
    }
}

impl LogDatabase {
    /// Rekordy wyniku filtra zaawansowanego po jednym, w porządku
    /// [`LogDatabase::search_qsos_advanced`] (od najnowszego), bez `Vec<QsoRecord>`.
    pub fn for_each_filtered_qso(
        &self,
        filter: &super::AdvancedQsoFilter,
        mut visit: impl FnMut(QsoRecord) -> ControlFlow<()>,
    ) -> Result<()> {
        let (conditions, values) = self.filter_conditions(filter)?;
        let sql = super::search::advanced_list_sql(&conditions);
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> =
            values.iter().map(std::convert::AsRef::as_ref).collect();
        let mut rows = stmt.query(params.as_slice())?;
        while let Some(row) = rows.next()? {
            if visit(qso_from_row(row)?).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Eksport ADI wyniku filtra zaawansowanego strumieniowo (`10B.1b`, `B-04`): dwa
    /// przebiegi w jednej migawce odczytu (nagłówek `USERDEF` zależy od wszystkich rekordów),
    /// pola `qso_extra` dziennika filtra; bajt w bajt jak
    /// `export_adif(search_qsos_for_export(filter))`. Zwraca liczbę rekordów.
    pub fn export_filtered_adif<W: Write>(
        &self,
        filter: &super::AdvancedQsoFilter,
        mut writer: W,
    ) -> std::result::Result<usize, ExportStreamError> {
        let snapshot = self.conn.unchecked_transaction()?;
        let mut extras = match filter.journal_id.as_deref() {
            Some(journal_id) => self.extra_fields_for_journal(journal_id)?,
            None => HashMap::new(),
        };
        let mut header = ExportHeader::default();
        self.for_each_filtered_qso(filter, |qso| {
            header.add(&qso);
            if let Some(fields) = qso.id.and_then(|id| extras.get(&id)) {
                header.add_extras(fields);
            }
            ControlFlow::Continue(())
        })?;
        AdifEngine::write_adif_header(&mut writer, &header)?;
        let mut calls = JournalCalls::default();
        let mut count = 0usize;
        let mut failure = None;
        self.for_each_filtered_qso(filter, |mut qso| {
            if let Err(e) = calls.fill(self, &mut qso) {
                failure = Some(e.into());
                return ControlFlow::Break(());
            }
            if let Some(fields) = qso.id.and_then(|id| extras.remove(&id)) {
                qso.extra_fields = fields;
            }
            match AdifEngine::write_adif_record(&mut writer, &qso) {
                Ok(()) => {
                    count += 1;
                    ControlFlow::Continue(())
                }
                Err(e) => {
                    failure = Some(ExportStreamError::from(e));
                    ControlFlow::Break(())
                }
            }
        })?;
        drop(snapshot);
        if let Some(e) = failure {
            return Err(e);
        }
        writer.flush()?;
        Ok(count)
    }
}

/// Znaki dzienników, z których pochodzą QSO; każdy dziennik jest pytany raz.
#[derive(Default)]
pub(crate) struct JournalCalls(HashMap<String, Option<String>>);

impl JournalCalls {
    pub(crate) fn fill(&mut self, db: &LogDatabase, qso: &mut QsoRecord) -> Result<()> {
        let journal = qso.journal_id.as_deref().unwrap_or("DEFAULT");
        if !self.0.contains_key(journal) {
            let call = db.known_own_call(journal)?;
            self.0.insert(journal.to_string(), call);
        }
        let call = self.0.get(journal).and_then(Option::as_deref);
        fill_own_call(qso, call);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Adif,
    Adx,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::csv_export::{CsvDelimiter, export_csv};
    use crate::core::database::Journal;

    /// Dziennik z rekordami o wszystkich wariantach nagłówka (`PGA_REF`/menedżer QSL puste,
    /// niepuste, brak), polami `qso_extra`, złymi datami, polskimi znakami i drugim dziennikiem.
    fn varied_db(dir: &std::path::Path) -> LogDatabase {
        let db = LogDatabase::open(dir.join("log.db")).unwrap();
        db.create_journal(&Journal {
            id: "PORT".into(),
            name: "Portable".into(),
            ..Default::default()
        })
        .unwrap();
        for n in 0..300u32 {
            let mut q = QsoRecord::new(format!("SP{}ABC", n % 10), "20m", "CW");
            q.qso_date = match n % 25 {
                0 => "20260230".to_string(),
                1 => "2026-03-04".to_string(),
                _ => format!("2026{:02}{:02}", 1 + n % 12, 1 + n % 28),
            };
            q.time_on = format!("{:02}{:02}{:02}", n % 24, n % 60, (n * 7) % 60);
            q.name = (n % 3 == 0).then(|| "Łukasz \"<&>\" Żółw".to_string());
            q.comment = (n % 4 == 0).then(|| "a,b;c\nnowa".to_string());
            q.pga_ref = match n % 50 {
                7 => Some("WR01".to_string()),
                8 => Some(String::new()),
                _ => None,
            };
            q.qsl_manager = (n % 60 == 9).then(|| "SP6INA".to_string());
            if n % 11 == 0 {
                q.extra_fields = vec![
                    ("MY_CUSTOM".to_string(), format!("v{n}")),
                    ("APP_X".to_string(), "<x>".to_string()),
                ];
            }
            q.journal_id = Some(if n % 7 == 0 { "PORT" } else { "DEFAULT" }.to_string());
            db.insert_qso(&q).unwrap();
        }
        db
    }

    #[test]
    fn v150_stream_adif_adx_and_csv_are_byte_identical_to_the_slice_export() {
        let dir = tempfile::tempdir().unwrap();
        let db = varied_db(dir.path());
        for journal in ["DEFAULT", "PORT", "EMPTY"] {
            let rows = db.get_all_qsos_for_journal_with_extras(journal).unwrap();

            let mut adif = Vec::new();
            let count = db.export_journal_adif(journal, &mut adif).unwrap();
            assert_eq!(count, rows.len());
            let expected = crate::core::adif::export_adif(&rows);
            assert_eq!(String::from_utf8(adif).unwrap(), expected, "ADI {journal}");

            let mut adx = Vec::new();
            assert_eq!(
                db.export_journal_adx(journal, &mut adx).unwrap(),
                rows.len()
            );
            let expected = crate::core::adif::export_adx(&rows);
            assert_eq!(String::from_utf8(adx).unwrap(), expected, "ADX {journal}");

            let plain = db.get_all_qsos_for_journal(journal).unwrap();
            for header in [true, false] {
                for delimiter in [CsvDelimiter::Comma, CsvDelimiter::Semicolon] {
                    let keep = |q: &QsoRecord| q.callsign.contains('3') || q.name.is_some();
                    let mut csv = Vec::new();
                    let count = db
                        .export_journal_csv(
                            journal,
                            CsvColumn::ALL,
                            delimiter,
                            header,
                            keep,
                            &mut csv,
                        )
                        .unwrap();
                    let chosen: Vec<QsoRecord> =
                        plain.iter().filter(|q| keep(q)).cloned().collect();
                    assert_eq!(count, chosen.len());
                    let expected = export_csv(&chosen, CsvColumn::ALL, delimiter, header);
                    assert_eq!(String::from_utf8(csv).unwrap(), expected, "CSV {journal}");
                }
            }
        }
        // Nagłówek ADI ma oba pola `USERDEF`, ADX także (wariant pustego `PGA_REF`).
        let mut adif = Vec::new();
        db.export_journal_adif("DEFAULT", &mut adif).unwrap();
        let adif = String::from_utf8(adif).unwrap();
        assert!(adif.contains("PGA_REF") && adif.contains("QSL_VIA_MANAGER"));
        assert!(
            adif.contains("<MY_CUSTOM:"),
            "qso_extra fields are exported"
        );
    }

    #[test]
    fn v150_chrono_window_keeps_null_rows_for_the_exact_filter() {
        let db = LogDatabase::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for (date, time) in [
            ("20260101", "1200"),
            ("20260102", "1200"),
            ("2026/01/01", "1300"),
        ] {
            let mut q = QsoRecord::new("SP6INA", "20m", "CW");
            q.qso_date = date.to_string();
            q.time_on = time.to_string();
            ids.push(db.insert_qso(&q).unwrap());
        }
        let day = crate::core::database::schema::chrono_utc("20260101", "1200").unwrap();
        let rows = db
            .qsos_in_chrono_window("DEFAULT", day - 10, day + 10)
            .unwrap();
        let found: Vec<i64> = rows.iter().filter_map(|q| q.id).collect();
        // Rekord w oknie oraz rekord z `chrono_utc = NULL` (data z `/`), bez rekordu spoza okna.
        assert_eq!(found, [ids[0], ids[2]]);
    }
}
