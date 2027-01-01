pub type DistinctCallsigns = Vec<String>;

// SPDX-License-Identifier: GPL-3.0-or-later

// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::LogDatabase;
use super::history::{ActionDone, Removed};

use super::migration_12::{FTS_INSERT, FTS_ROW_SELECT};
use super::schema::{
    ORDER_CHRONO_ASC, ORDER_CHRONO_DESC, QSO_DATA_COLUMN_COUNT, QSO_SQL, bind_params, collect_qsos,
    for_storage, qso_from_row,
};

use super::delta::{BATCH_DELTA_LIMIT, BatchKind, QsoChange};
use crate::core::qso::{QsoIdentity, QsoRecord};

use rusqlite::{OptionalExtension, Result, params};

use std::collections::{HashMap, HashSet};

impl LogDatabase {
    /// Pobiera QSO po ID
    pub fn get_qso_by_id(&self, id: i64) -> Result<Option<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records WHERE id = ?1",
            QSO_SQL.select_columns
        );

        let row = self
            .conn
            .query_row(&sql, params![id], qso_from_row)
            .optional()?;
        self.with_extra_fields(row)
    }

    /// Pobiera QSO po ID w kontekście konkretnego profilu/dziennika.
    /// Zwraca None, jeśli rekord o podanym ID nie istnieje w tym dzienniku.
    pub fn get_qso_by_id_scoped(&self, id: i64, journal_id: &str) -> Result<Option<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records WHERE id = ?1 AND journal_id = ?2",
            QSO_SQL.select_columns
        );

        let row = self
            .conn
            .query_row(&sql, params![id, journal_id], qso_from_row)
            .optional()?;
        self.with_extra_fields(row)
    }

    /// Wstawia nowy rekord QSO do bazy i zwraca nadane ID (`v1.5.0` #6: wiersz `I` w
    /// `qso_history` w tej samej transakcji, `QsoDelta` po `COMMIT`).
    pub fn insert_qso(&self, qso: &QsoRecord) -> Result<i64> {
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let id = insert_row(&tx, qso, None)?;
        set.record(&tx, QsoChange::Inserted(Box::new(stored_record(qso, id))))?;
        let own = tx.commit()?;
        self.publish_delta(own, set.into_delta(None));
        Ok(id)
    }

    /// Przywraca usunięte QSO zachowując jego oryginalny identyfikator pod warunkiem zgodności z journal_id
    pub fn restore_qso_scoped(&self, journal_id: &str, qso: &QsoRecord) -> Result<i64> {
        let mut owned = qso.clone();
        owned.journal_id = Some(journal_id.to_string());
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let id = insert_row(&tx, &owned, owned.id)?;
        set.record(
            &tx,
            QsoChange::Inserted(Box::new(stored_record(&owned, id))),
        )?;
        let own = tx.commit()?;
        self.publish_delta(own, set.into_delta(None));
        Ok(id)
    }

    /// Bezpieczne atomowe przywracanie wielu łączności w pojedynczej transakcji
    pub fn restore_multiple_qsos_scoped(
        &self,
        journal_id: &str,
        qsos: &[QsoRecord],
    ) -> Result<Vec<i64>> {
        self.restore_rows(journal_id, qsos).map(|(ids, _)| ids)
    }

    /// Jak [`Self::restore_multiple_qsos_scoped`], razem z opisem działania w historii.
    pub(super) fn restore_rows(
        &self,
        journal_id: &str,
        qsos: &[QsoRecord],
    ) -> Result<(Vec<i64>, Option<ActionDone>)> {
        if qsos.is_empty() {
            return Ok((Vec::new(), None));
        }
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let per_row = qsos.len() <= BATCH_DELTA_LIMIT;
        let mut restored_ids = Vec::with_capacity(qsos.len());
        for q in qsos {
            let mut owned = q.clone();
            owned.journal_id = Some(journal_id.to_string());
            let id = insert_row(&tx, &owned, owned.id)?;
            if per_row {
                set.record(
                    &tx,
                    QsoChange::Inserted(Box::new(stored_record(&owned, id))),
                )?;
            } else {
                set.push(QsoChange::Inserted(Box::default()));
            }
            restored_ids.push(id);
        }
        if !per_row {
            set.batch_row(&tx, BatchKind::Restore, journal_id, &restored_ids)?;
        }
        let own = tx.commit()?;
        let done = set.done(per_row);
        self.publish_delta(
            own,
            set.into_batch_delta(BatchKind::Restore, vec![journal_id.to_string()], per_row),
        );
        Ok((restored_ids, done))
    }

    /// Przywraca usunięte QSO zachowując jego oryginalny identyfikator
    pub fn restore_qso(&self, qso: &QsoRecord) -> Result<i64> {
        let jid = qso.journal_id.as_deref().unwrap_or("DEFAULT");
        self.restore_qso_scoped(jid, qso)
    }

    /// Masowe wstawianie łączności w pojedynczej transakcji (bardzo szybki import ADIF).
    ///
    /// Migracja 12 (O5): triggery `qso_fts` są wstrzymane flagą `fts_control.suspended` na czas
    /// partii, a nowe rekordy (z `NOTES` z `qso_extra` tej samej partii) trafiają do `qso_fts`
    /// jednym `INSERT … SELECT` przed zatwierdzeniem. Wszystko w jednej transakcji: błąd wycofuje
    /// rekordy, FTS, flagę i wiersz `B` historii (`v1.5.0` #6), a czytelnicy WAL nigdy nie widzą
    /// `suspended = 1`. Delta po `COMMIT`: rekordy partii do `BATCH_DELTA_LIMIT`, większa partia
    /// to `JournalReset` dotkniętych dzienników.
    pub fn batch_insert_qsos(&self, qsos: &[QsoRecord]) -> Result<usize> {
        self.batch_insert(qsos, false)
            .map(|kept| kept.iter().filter(|k| **k).count())
    }

    /// Jak [`Self::batch_insert_qsos`] dla importu (`10B.1a`, `A-MED-05`): rekord, którego
    /// tożsamość (`journal_id`, `identity_key` — indeks `idx_qso_identity_unique`) jest już w
    /// bazie, jest pomijany w tej samej transakcji zamiast wycofywać całą partię. Chroni okno
    /// między odczytem tożsamości z puli a zapisem partii (równoległy zapis WSJT-X, API, GUI,
    /// sync). Zwraca, które rekordy (w kolejności wejścia) zapisano.
    pub fn batch_insert_new_qsos(&self, qsos: &[QsoRecord]) -> Result<Vec<bool>> {
        self.batch_insert(qsos, true)
    }

    fn batch_insert(&self, qsos: &[QsoRecord], skip_existing: bool) -> Result<Vec<bool>> {
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let keep_rows = qsos.len() <= BATCH_DELTA_LIMIT;
        let last_id_before = Self::max_qso_id(&tx)?;
        tx.execute("UPDATE fts_control SET suspended = 1 WHERE id = 1", [])?;
        let mut ids = Vec::with_capacity(qsos.len());
        let mut kept = Vec::with_capacity(qsos.len());
        let mut journals: Vec<String> = Vec::new();
        for qso in qsos {
            if skip_existing
                && let (Some(journal), Some(key)) =
                    (qso.journal_id.as_deref(), qso.identity().canonical_key())
            {
                // NULL `journal_id` i niepełna tożsamość (NULL `identity_key`) nie podlegają
                // unikalności indeksu — tylko pełna para jest sprawdzana.
                let exists = tx
                    .prepare_cached(
                        "SELECT 1 FROM qso_records WHERE journal_id = ?1 AND identity_key = ?2",
                    )?
                    .exists(params![journal, key])?;
                if exists {
                    kept.push(false);
                    continue;
                }
            }
            kept.push(true);
            let id = insert_row(&tx, qso, None)?;
            ids.push(id);
            let stored = stored_record(qso, id);
            let journal = stored
                .journal_id
                .clone()
                .unwrap_or_else(|| "DEFAULT".to_string());
            if !journals.contains(&journal) {
                journals.push(journal);
            }
            set.push(QsoChange::Inserted(Box::new(if keep_rows {
                stored
            } else {
                QsoRecord::default()
            })));
        }
        tx.execute(
            &format!("{FTS_INSERT} {FTS_ROW_SELECT} WHERE r.id > ?1"),
            params![last_id_before],
        )?;
        tx.execute("UPDATE fts_control SET suspended = 0 WHERE id = 1", [])?;
        if !ids.is_empty() {
            set.batch_row(&tx, BatchKind::Import, &journals.join(","), &ids)?;
        }
        let own = tx.commit()?;
        let count = ids.len();
        if count > 0 {
            self.publish_delta(
                own,
                set.into_batch_delta(BatchKind::Import, journals, keep_rows),
            );
        }
        debug_assert_eq!(count, kept.iter().filter(|k| **k).count());
        Ok(kept)
    }

    /// Identyfikatory QSO pasujące do tekstu w `qso_fts` (FTS5 `trigram`, `MATCH`): znak,
    /// nazwa, QTH, komentarz, notatki i referencje IOTA/SOTA/POTA, bez rozróżniania wielkości
    /// liter. Tekst krótszy niż 3 znaki nie tworzy żadnego trigramu — pusta lista.
    pub fn fts_match_ids(&self, text: &str) -> Result<Vec<i64>> {
        let Some(phrase) = fts_phrase(text) else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rowid FROM qso_fts WHERE qso_fts MATCH ?1")?;
        let ids = stmt.query_map(params![phrase], |r| r.get(0))?;
        ids.collect()
    }

    /// Pobiera listę poprzednich łączności z daną stacją (do podglądu w locie)
    pub fn find_previous_qsos(&self, callsign: &str) -> Result<Vec<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records WHERE callsign = ?1 ORDER BY {ORDER_CHRONO_DESC}",
            QSO_SQL.select_columns
        );

        let mut stmt = self.conn.prepare(&sql)?;

        collect_qsos(&mut stmt, params![callsign.to_uppercase()])
    }

    /// Pobiera listę poprzednich łączności z daną stacją w wybranym profilu/dzienniku.
    pub fn find_previous_qsos_for_journal(
        &self,
        journal_id: &str,
        callsign: &str,
    ) -> Result<Vec<QsoRecord>> {
        let mut stmt = self.conn.prepare(&sql_previous_for_journal())?;

        collect_qsos(&mut stmt, params![journal_id, callsign.to_uppercase()])
    }

    /// Usuwa łączność z bazy po ID z wymuszeniem przynależności do journal_id
    pub fn delete_qso_scoped(&self, id: i64, journal_id: &str) -> Result<bool> {
        Ok(self.delete_rows(&[id], Some(journal_id), false)?.count > 0)
    }

    /// Bezpieczne masowe usuwanie wielu rekordów QSO po ID z wymuszeniem przynależności do journal_id
    pub fn delete_multiple_qsos_scoped(&self, ids: &[i64], journal_id: &str) -> Result<usize> {
        self.delete_rows(ids, Some(journal_id), false)
            .map(|gone| gone.count)
    }

    /// Usuwa łączność z bazy po ID (domyślny dziennik lub bez sprawdzania)
    pub fn delete_qso(&self, id: i64) -> Result<()> {
        self.delete_rows(&[id], None, false).map(|_| ())
    }

    /// Bezpieczne masowe usuwanie wielu rekordów QSO po ID
    pub fn delete_multiple_qsos(&self, ids: &[i64]) -> Result<usize> {
        self.delete_rows(ids, None, false).map(|gone| gone.count)
    }

    /// Usunięcie rekordów `ids` (opcjonalnie tylko z dziennika `journal_id`) w jednej
    /// transakcji z wierszami `D` (do `BATCH_DELTA_LIMIT`, inaczej jeden `B`) i deltą po `COMMIT`.
    /// `keep`: oddaj też pełne kopie usuniętych QSO dziennika `journal_id`.
    pub(super) fn delete_rows(
        &self,
        ids: &[i64],
        journal_id: Option<&str>,
        keep: bool,
    ) -> Result<Removed> {
        if ids.is_empty() {
            return Ok(Removed::default());
        }
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let per_row = ids.len() <= BATCH_DELTA_LIMIT;
        // W tej samej transakcji co usunięcie: nikt nie zmieni QSO między kopią a usunięciem.
        let copies = match journal_id {
            Some(journal) if keep => self.qsos_with_extras_by_ids(journal, ids)?,
            _ => Vec::new(),
        };
        let mut deleted = Vec::new();
        let mut journals: Vec<String> = Vec::new();
        {
            let mut stmt = tx.prepare_cached(
                "DELETE FROM qso_records WHERE id = ?1 AND (?2 IS NULL OR journal_id = ?2)",
            )?;
            for id in ids {
                let before = if per_row {
                    self.snapshot_qso(*id)?
                } else {
                    None
                };
                let queued = self.queued_uploads(*id)?;
                if stmt.execute(params![id, journal_id])? == 0 {
                    continue;
                }
                if !queued.is_empty() {
                    set.queued.insert(*id, queued);
                }
                deleted.push(*id);
                if let Some(before) = before {
                    let journal = before
                        .journal_id
                        .clone()
                        .unwrap_or_else(|| "DEFAULT".into());
                    if !journals.contains(&journal) {
                        journals.push(journal);
                    }
                    set.record(&tx, QsoChange::Deleted(Box::new(before)))?;
                } else {
                    set.push(QsoChange::Deleted(Box::default()));
                }
            }
        }
        if !per_row && !deleted.is_empty() {
            let journal = journal_id.unwrap_or("*");
            set.batch_row(&tx, BatchKind::Delete, journal, &deleted)?;
            journals = match journal_id {
                Some(journal) => vec![journal.to_string()],
                // Usunięcie bez zakresu i bez migawek: przebudowa wszystkich dzienników.
                None => self.journal_ids()?,
            };
        }
        let own = tx.commit()?;
        let count = deleted.len();
        let done = set.done(per_row);
        if count == 1 && per_row {
            self.publish_delta(own, set.into_delta(None));
        } else if count > 0 {
            self.publish_delta(
                own,
                set.into_batch_delta(BatchKind::Delete, journals, per_row),
            );
        }
        Ok(Removed {
            count,
            done,
            copies,
        })
    }

    /// Wszystkie dzienniki z QSO i `DEFAULT` (delta `JournalReset` operacji bez zakresu).
    pub(crate) fn journal_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT COALESCE(journal_id, 'DEFAULT') FROM qso_records")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        let mut out: Vec<String> = rows.collect::<Result<_>>()?;
        out.push("DEFAULT".to_string());
        Ok(out)
    }

    /// Aktualizuje istniejący rekord QSO w bazie po ID pod warunkiem zgodności journal_id
    pub fn update_qso_scoped(&self, id: i64, journal_id: &str, qso: &QsoRecord) -> Result<bool> {
        let mut owned = qso.clone();
        owned.journal_id = Some(journal_id.to_string());
        self.update_row(id, Some(journal_id), &owned)
    }

    /// Aktualizuje istniejący rekord QSO w bazie po ID
    pub fn update_qso(&self, id: i64, qso: &QsoRecord) -> Result<()> {
        self.update_row(id, None, qso).map(|_| ())
    }

    /// Aktualizacja rekordu z wierszem `U` (migawki przed i po, z `qso_extra`) i deltą po
    /// `COMMIT`. `qso_extra` jest zastępowane tylko, gdy rekord niesie pola dodatkowe (jak
    /// dotąd).
    fn update_row(&self, id: i64, journal_id: Option<&str>, qso: &QsoRecord) -> Result<bool> {
        let stored = for_storage(qso);
        let data_params = bind_params(&stored);
        let identity_key = qso.identity().canonical_key();
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(QSO_DATA_COLUMN_COUNT + 3);
        params.extend_from_slice(&data_params);
        params.push(&identity_key);
        params.push(&id);
        if let Some(journal) = journal_id.as_ref() {
            params.push(journal);
        }
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let before = self.snapshot_qso(id)?;
        let rows = {
            let sql = if journal_id.is_some() {
                &QSO_SQL.update_scoped
            } else {
                &QSO_SQL.update
            };
            let mut stmt = tx.prepare_cached(sql)?;
            stmt.execute(params.as_slice())?
        };
        if rows > 0 {
            if !qso.extra_fields.is_empty() {
                replace_extra_fields(&tx, id, &qso.extra_fields)?;
            }
            if let (Some(before), Some(after)) = (before, self.snapshot_qso(id)?) {
                self.note_change_after_upload(&before, &after)?;
                set.record(
                    &tx,
                    QsoChange::Updated {
                        before: Box::new(before),
                        after: Box::new(after),
                    },
                )?;
            }
        }
        let own = tx.commit()?;
        self.publish_delta(own, set.into_delta(None));
        Ok(rows > 0)
    }

    /// Pobiera ostatnio zarejestrowane łączności dla wybranego profilu/dziennika
    pub fn get_recent_qsos_for_journal(
        &self,
        journal_id: &str,
        limit: usize,
    ) -> Result<Vec<QsoRecord>> {
        let mut stmt = self.conn.prepare(&sql_recent_for_journal())?;

        collect_qsos(&mut stmt, params![journal_id, limit as i64])
    }

    /// Pobiera wszystkie łączności dla wybranego profilu/dziennika
    pub fn get_all_qsos_for_journal(&self, journal_id: &str) -> Result<Vec<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_ASC}",
            QSO_SQL.select_columns
        );

        let mut stmt = self.conn.prepare(&sql)?;

        collect_qsos(&mut stmt, params![journal_id])
    }

    /// Chronological position of every QSO within its journal, independent of
    /// the logbook's pagination, search and display sort.
    pub fn qso_numbers_for_journal(&self, journal_id: &str) -> Result<HashMap<i64, usize>> {
        let mut stmt = self.conn.prepare(&sql_numbers_for_journal())?;

        let rows = stmt.query_map(params![journal_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? as usize))
        })?;

        rows.collect()
    }

    /// Pobiera ostatnio zarejestrowane łączności (domyślnie)
    pub fn get_recent_qsos(&self, limit: usize) -> Result<Vec<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records ORDER BY {ORDER_CHRONO_DESC} LIMIT ?1",
            QSO_SQL.select_columns
        );

        let mut stmt = self.conn.prepare(&sql)?;

        collect_qsos(&mut stmt, params![limit as i64])
    }

    /// Pobiera stronicowaną listę łączności bezpośrednio w SQLite (`LIMIT ?1 OFFSET ?2`).
    pub fn get_qsos_paginated(&self, limit: usize, offset: usize) -> Result<Vec<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records ORDER BY {ORDER_CHRONO_DESC} LIMIT ?1 OFFSET ?2",
            QSO_SQL.select_columns
        );

        let mut stmt = self.conn.prepare(&sql)?;

        collect_qsos(&mut stmt, params![limit as i64, offset as i64])
    }

    /// Pobiera stronicowaną listę łączności dla wybranego profilu/dziennika (`LIMIT ?2 OFFSET ?3`).
    pub fn get_qsos_paginated_for_journal(
        &self,
        journal_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<QsoRecord>> {
        let mut stmt = self.conn.prepare(&sql_paginated_for_journal())?;

        collect_qsos(&mut stmt, params![journal_id, limit as i64, offset as i64])
    }

    /// Czy znak był już zrobiony w którymkolwiek dzienniku; z pasmem i emisją — czy był
    /// zrobiony na tym paśmie tą emisją. Korzysta z indeksu `(callsign, band, mode)`.
    pub fn worked_before(
        &self,
        callsign: &str,
        band: Option<&str>,
        mode: Option<&str>,
    ) -> Result<bool> {
        let call = callsign.trim().to_uppercase();
        let found = match (band, mode) {
            (Some(band), Some(mode)) => self
                .conn
                .query_row(
                    "SELECT 1 FROM qso_records WHERE callsign = ?1 \
                     AND band = ?2 COLLATE NOCASE AND mode = ?3 COLLATE NOCASE LIMIT 1",
                    params![call, band.trim(), mode.trim()],
                    |_| Ok(()),
                )
                .optional()?,
            _ => self
                .conn
                .query_row(
                    "SELECT 1 FROM qso_records WHERE callsign = ?1 LIMIT 1",
                    params![call],
                    |_| Ok(()),
                )
                .optional()?,
        };
        Ok(found.is_some())
    }

    /// Wszystkie unikalne, niepuste znaki wywoławcze ze wszystkich dzienników — źródło
    /// podpowiedzi SCP i korekty rozmytej. Bez limitu: limit z `ORDER BY callsign`
    /// pomijał znaki z dalszej części alfabetu w dużych dziennikach.
    pub fn get_distinct_callsigns(&self) -> Result<DistinctCallsigns> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT UPPER(callsign) FROM qso_records \
             WHERE callsign IS NOT NULL AND TRIM(callsign) <> ''",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect()
    }

    /// Wszystkie unikalne, niepuste znaki wywoławcze dziennika — **bez limitu i bez sortowania**
    /// (STAGE-V140-S1). Źródło SCP: limit połączony z `ORDER BY callsign` ucinał alfabetycznie
    /// każdy dziennik większy niż limit (np. 0 z 5710 znaków SP przy 47 tys. unikalnych).
    ///
    /// Bez `UPPER(...)` (STAGE-V141 #2, P-03): znaki są normalizowane do wielkich liter przy
    /// zapisie, a `ScpEngine::insert` i tak robi `trim` + wielkie litery i usuwa duplikaty, więc
    /// funkcja na każdym wierszu była zbędna. Wynik to surowe wartości z kolumny.
    pub fn get_all_distinct_callsigns_for_journal(
        &self,
        journal_id: &str,
    ) -> Result<DistinctCallsigns> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT callsign FROM qso_records \
             WHERE journal_id = ?1 AND callsign IS NOT NULL AND TRIM(callsign) <> ''",
        )?;
        let rows = stmt.query_map(params![journal_id], |row| row.get::<_, String>(0))?;
        rows.collect()
    }

    /// Pobiera unikalne, niepuste znaki wywoławcze z wybranego profilu/dziennika.
    pub fn get_distinct_callsigns_for_journal(
        &self,
        journal_id: &str,
        limit: usize,
    ) -> Result<DistinctCallsigns> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT UPPER(callsign) FROM qso_records \
             WHERE journal_id = ?1 AND callsign IS NOT NULL AND TRIM(callsign) <> '' \
             ORDER BY callsign LIMIT ?2",
        )?;

        let rows = stmt.query_map(params![journal_id, limit as i64], |row| {
            row.get::<_, String>(0)
        })?;

        let mut res = Vec::new();

        for r in rows {
            res.push(r?);
        }

        Ok(res)
    }

    /// Zwraca zbiór tożsamości łączności (`QsoIdentity`) już zapisanych w wybranym dzienniku.
    /// Używane do idempotentnego importu ADIF: ponowny import identycznego pliku nie tworzy
    /// duplikatów, bo rekordy o tej samej tożsamości są pomijane.
    pub fn existing_identities(&self, journal_id: &str) -> Result<HashSet<QsoIdentity>> {
        let mut all = HashSet::new();
        self.for_each_identity(journal_id, |_, identity| {
            all.insert(identity);
        })?;
        Ok(all)
    }

    /// Pełne rekordy o wskazanych tożsamościach, razem z polami `qso_extra` (`v1.6.0` 5B, I).
    /// Dziennik jest czytany po samych kolumnach tożsamości, a cały rekord tylko dla trafień.
    pub fn qsos_by_identities(
        &self,
        journal_id: &str,
        wanted: &HashSet<QsoIdentity>,
    ) -> Result<Vec<QsoRecord>> {
        let mut ids = Vec::new();
        self.for_each_identity(journal_id, |id, identity| {
            if wanted.contains(&identity) {
                ids.push(id);
            }
        })?;
        self.qsos_with_extras_by_ids(journal_id, &ids)
    }

    /// Numer ostatnio zapisanego QSO, ze wszystkich dzienników.
    pub fn last_qso_id(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT IFNULL(MAX(id), 0) FROM qso_records", [], |row| {
                row.get(0)
            })
    }

    /// Tożsamości QSO dziennika zapisanych po QSO `after`.
    pub fn identities_after(&self, journal_id: &str, after: i64) -> Result<Vec<QsoIdentity>> {
        let mut found = Vec::new();
        self.visit_identities(
            "id > ?2 AND +journal_id = ?1",
            params![journal_id, after],
            |_, identity| found.push(identity),
        )?;
        Ok(found)
    }

    fn for_each_identity(
        &self,
        journal_id: &str,
        visit: impl FnMut(i64, QsoIdentity),
    ) -> Result<()> {
        self.visit_identities("journal_id = ?1", params![journal_id], visit)
    }

    fn visit_identities(
        &self,
        condition: &str,
        values: &[&dyn rusqlite::ToSql],
        mut visit: impl FnMut(i64, QsoIdentity),
    ) -> Result<()> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT callsign, band, mode, submode, qso_date, time_on, freq, id \
             FROM qso_records WHERE {condition}"
        ))?;

        let rows = stmt.query_map(values, |row| {
            let callsign: String = row.get(0)?;
            let band: String = row.get(1)?;
            let mode: String = row.get(2)?;
            let submode: Option<String> = row.get(3)?;
            let qso_date: String = row.get(4)?;
            let time_on: String = row.get(5)?;
            let freq: Option<f64> = row.get(6)?;
            let identity = QsoIdentity::from_detailed_fields(
                &callsign,
                &band,
                freq,
                &mode,
                submode.as_deref(),
                &qso_date,
                &time_on,
            );
            Ok((row.get::<_, i64>(7)?, identity))
        })?;
        for row in rows {
            let (id, identity) = row?;
            visit(id, identity);
        }
        Ok(())
    }

    /// Sprawdza, czy w danym dzienniku istnieje już rekord o podanej tożsamości `QsoIdentity`.
    /// Ogranicza kandydatów przez UPPER(callsign), a ostateczne porównanie wykonuje przez
    /// `QsoIdentity` w Rust z zachowaniem precyzji sekund, częstotliwości i subemisji.
    pub fn has_identity(&self, journal_id: &str, identity: &QsoIdentity) -> Result<bool> {
        let Some(canonical_key) = identity.canonical_key() else {
            return Ok(false);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT 1 FROM qso_records WHERE journal_id = ?1 AND identity_key = ?2 LIMIT 1",
        )?;
        stmt.exists(params![journal_id, canonical_key])
    }

    /// Pobiera wszystkie łączności z logu (np. do eksportu całego dziennika)
    pub fn get_all_qsos(&self) -> Result<Vec<QsoRecord>> {
        let sql = format!(
            "SELECT {} FROM qso_records ORDER BY {ORDER_CHRONO_DESC}",
            QSO_SQL.select_columns
        );

        let mut stmt = self.conn.prepare(&sql)?;

        collect_qsos(&mut stmt, [])
    }

    /// Liczba wszystkich łączności w logu
    pub fn count_all(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM qso_records", [], |row| row.get(0))?;

        Ok(count as usize)
    }

    /// Liczba łączności w pojedynczym dzienniku.
    pub fn count_qsos_for_journal(&self, journal_id: &str) -> Result<usize> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1",
            [journal_id],
            |row| row.get(0),
        )?;

        Ok(count as usize)
    }
}

/// Tekst zapytania „ostatnie N QSO dziennika” — współdzielony z testami planu zapytań
/// (STAGE-V140-S1), aby `EXPLAIN QUERY PLAN` sprawdzał dokładnie produkcyjny SQL.
pub(super) fn sql_recent_for_journal() -> String {
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_DESC} LIMIT ?2",
        QSO_SQL.select_columns
    )
}

/// Tekst zapytania strony dziennika (`LIMIT ?2 OFFSET ?3`).
pub(super) fn sql_paginated_for_journal() -> String {
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 ORDER BY {ORDER_CHRONO_DESC} LIMIT ?2 OFFSET ?3",
        QSO_SQL.select_columns
    )
}

/// Tekst zapytania poprzednich QSO ze znakiem w dzienniku.
pub(super) fn sql_previous_for_journal() -> String {
    format!(
        "SELECT {} FROM qso_records WHERE journal_id = ?1 AND callsign = ?2 ORDER BY {ORDER_CHRONO_DESC}",
        QSO_SQL.select_columns
    )
}

/// Tekst zapytania numerów chronologicznych QSO w dzienniku.
pub(super) fn sql_numbers_for_journal() -> String {
    format!(
        "SELECT id, ROW_NUMBER() OVER (ORDER BY {ORDER_CHRONO_ASC}) \
         FROM qso_records WHERE journal_id = ?1"
    )
}

impl LogDatabase {
    fn with_extra_fields(&self, row: Option<QsoRecord>) -> Result<Option<QsoRecord>> {
        let Some(mut qso) = row else {
            return Ok(None);
        };
        if let Some(id) = qso.id {
            qso.extra_fields = read_extra_fields(&self.conn, id)?;
        }
        Ok(Some(qso))
    }

    /// Ostatnia niepusta wymiana odebrana od stacji `callsign` i skąd pochodzi (data i zawody).
    pub fn last_exchange_from(
        &self,
        journal_id: &str,
        callsign: &str,
    ) -> Result<Option<(String, String)>> {
        let mut statement = self.conn.prepare_cached(&sql_previous_for_journal())?;
        for q in statement.query_map(params![journal_id, callsign], qso_from_row)? {
            let q = q?;
            let text = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
            if let Some(exchange) = text(q.srx_string) {
                let source = match text(q.contest_id) {
                    Some(contest) => format!("{}, {contest}", q.qso_date),
                    None => q.qso_date,
                };
                return Ok(Some((exchange, source)));
            }
        }
        Ok(None)
    }

    /// Fills `extra_fields` of journal rows (one query for the journal), for ADIF export.
    pub fn attach_extra_fields_for_journal(
        &self,
        journal_id: &str,
        qsos: &mut [QsoRecord],
    ) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT e.qso_id, e.field, e.value FROM qso_extra e \
             JOIN qso_records q ON q.id = e.qso_id \
             WHERE q.journal_id = ?1 ORDER BY e.qso_id, e.field",
        )?;
        let mut by_id: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        let rows = stmt.query_map(params![journal_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, field, value) = row?;
            by_id.entry(id).or_default().push((field, value));
        }
        for qso in qsos.iter_mut() {
            if let Some(fields) = qso.id.and_then(|id| by_id.remove(&id)) {
                qso.extra_fields = fields;
            }
        }
        Ok(())
    }

    /// The whole journal in chronological order with `extra_fields`, for ADIF export.
    pub fn get_all_qsos_for_journal_with_extras(&self, journal_id: &str) -> Result<Vec<QsoRecord>> {
        self.read_snapshot(|db| {
            let mut qsos = db.get_all_qsos_for_journal(journal_id)?;
            db.attach_extra_fields_for_journal(journal_id, &mut qsos)?;
            Ok(qsos)
        })
    }

    /// Liczba rekordów i treść eksportu ADX dziennika razem z polami spoza mapowania
    /// (`qso_extra`, M-01), jak w eksporcie ADI.
    pub fn journal_adx_export(&self, journal_id: &str) -> Result<(usize, String)> {
        let mut qsos = self.get_all_qsos_for_journal_with_extras(journal_id)?;
        let call = self.known_own_call(journal_id)?;
        for qso in &mut qsos {
            crate::core::own_station::fill_own_call(qso, call.as_deref());
        }
        Ok((qsos.len(), crate::core::adif::export_adx(&qsos)))
    }
}

/// Zapisuje cały rekord `id` w transakcji wywołującego; brak pól dodatkowych też jest zmianą.
pub(super) fn overwrite_row(conn: &rusqlite::Connection, id: i64, qso: &QsoRecord) -> Result<()> {
    let stored = for_storage(qso);
    let data_params = bind_params(&stored);
    let identity_key = qso.identity().canonical_key();
    let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(QSO_DATA_COLUMN_COUNT + 2);
    params.extend_from_slice(&data_params);
    params.push(&identity_key);
    params.push(&id);
    conn.prepare_cached(&QSO_SQL.update)?
        .execute(params.as_slice())?;
    replace_extra_fields(conn, id, &qso.extra_fields)
}

/// Wstawia wiersz rekordu (z `id`, gdy podane) i jego `qso_extra`; zwraca `id`.
pub(super) fn insert_row(
    conn: &rusqlite::Connection,
    qso: &QsoRecord,
    id: Option<i64>,
) -> Result<i64> {
    let stored = for_storage(qso);
    let data_params = bind_params(&stored);
    let identity_key = qso.identity().canonical_key();
    let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(QSO_DATA_COLUMN_COUNT + 2);
    params.extend_from_slice(&data_params);
    let id = if let Some(id) = id.as_ref() {
        params.push(id);
        params.push(&identity_key);
        let mut stmt = conn.prepare_cached(&QSO_SQL.insert_with_id)?;
        stmt.execute(params.as_slice())?;
        *id
    } else {
        params.push(&identity_key);
        let mut stmt = conn.prepare_cached(&QSO_SQL.insert)?;
        stmt.execute(params.as_slice())?;
        conn.last_insert_rowid()
    };
    write_extra_fields(conn, id, &qso.extra_fields)?;
    Ok(id)
}

/// Rekord tak, jak został zapisany (`for_storage`) z nadanym `id` — stan „po” delty.
pub(super) fn stored_record(qso: &QsoRecord, id: i64) -> QsoRecord {
    let mut stored = for_storage(qso).into_owned();
    stored.id = Some(id);
    stored
}

fn write_extra_fields(
    conn: &rusqlite::Connection,
    qso_id: i64,
    fields: &[(String, String)],
) -> Result<()> {
    if fields.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO qso_extra (qso_id, field, value) VALUES (?1, ?2, ?3)",
    )?;
    for (field, value) in fields {
        stmt.execute(params![qso_id, field, value])?;
    }
    Ok(())
}

fn replace_extra_fields(
    conn: &rusqlite::Connection,
    qso_id: i64,
    fields: &[(String, String)],
) -> Result<()> {
    conn.execute("DELETE FROM qso_extra WHERE qso_id = ?1", params![qso_id])?;
    write_extra_fields(conn, qso_id, fields)
}

fn read_extra_fields(conn: &rusqlite::Connection, qso_id: i64) -> Result<Vec<(String, String)>> {
    let mut stmt =
        conn.prepare_cached("SELECT field, value FROM qso_extra WHERE qso_id = ?1 ORDER BY field")?;
    let rows = stmt.query_map(params![qso_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect()
}

/// Fraza FTS5 dla tokenizera `trigram`: cały tekst w cudzysłowie z podwojonym `"`, więc znaki
/// składni zapytań (`-`, `/`, `*`, `:`, `^`, nawiasy, `AND`/`OR`/`NOT`) są dosłowne.
/// `None` dla tekstu krótszego niż 3 znaki (brak trigramu).
#[must_use]
pub fn fts_phrase(text: &str) -> Option<String> {
    let text = sanitize_search_text(text);
    if text.chars().count() < 3 {
        return None;
    }
    Some(format!("\"{}\"", text.replace('"', "\"\"")))
}

/// Najwięcej znaków tekstu wyszukiwania (`10B.1a`, `C-05`): dłuższe wejście tworzyłoby
/// tysiące trigramów FTS5 (koszt CPU) bez sensu dla znaku, nazwy czy komentarza.
pub const MAX_SEARCH_TEXT_CHARS: usize = 128;

/// Tekst wyszukiwania bez znaków sterujących i ograniczony do [`MAX_SEARCH_TEXT_CHARS`]
/// (`10B.1a`, `A-LOW-01` / `C-05`): FTS5 czyta argument `MATCH` jak łańcuch C, więc `\0`
/// ucinał frazę w połowie cudzysłowu (błąd składni → HTTP 500 w REST API), a `LIKE` ucinał
/// wzorzec.
#[must_use]
pub fn sanitize_search_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_SEARCH_TEXT_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}
