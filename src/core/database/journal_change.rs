// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zmiana danych dziennika i jego usunięcie. Zapisane QSO zachowują znak, którym je zrobiono.
//!
//! QSO bez własnego znaku wychodzi w pliku i w wysyłce ze znakiem swojego dziennika. Dlatego
//! zanim ten znak się zmieni albo QSO trafi do innego dziennika, dostaje je na stałe — w tej
//! samej transakcji. Dla serwisów treść QSO jest wtedy ta sama, więc nie jest to „zmiana po
//! wysłaniu”.

use super::LogDatabase;
use super::delta::{BatchKind, QsoDelta};
use super::history::ChangeOrigin;
use super::journals::{Journal, JournalError};
use rusqlite::{Connection, OptionalExtension, Result, params};

/// QSO dostające znak jednym poleceniem przed samą zmianą, żeby zapis nowego QSO nie czekał na
/// cały dziennik.
pub const STAMP_CHUNK: usize = 5_000;

/// Ile duplikatów pokazuje pytanie o usunięcie dziennika.
pub const SHOWN_DUPLICATES: usize = 20;

/// QSO dziennika `?1`, które dziennik `?2` już ma.
const DUPLICATES: &str = "FROM qso_records moved JOIN qso_records there \
     ON there.journal_id = ?2 AND there.identity_key = moved.identity_key \
     WHERE moved.journal_id = ?1";

pub(super) const NO_OWN_CALL: &str = "(station_callsign IS NULL OR TRIM(station_callsign) = '')";

/// QSO, które po przeniesieniu byłoby drugim takim samym w dzienniku docelowym.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateQso {
    pub id: i64,
    pub callsign: String,
    pub qso_date: String,
    pub time_on: String,
    pub band: String,
    pub mode: String,
}

/// QSO dziennika zapisane bez własnego znaku.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlankCalls {
    pub count: usize,
    /// Daty najstarszego i najnowszego (`RRRRMMDD`).
    pub first: String,
    pub last: String,
    /// Największe `id`: odpowiedź operatora nie obejmuje QSO, które przyszły po policzeniu.
    pub upto: i64,
}

/// Co się stanie po usunięciu dziennika `id` i przeniesieniu jego QSO do `target`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalRemoval {
    pub id: String,
    pub target: String,
    pub qsos: usize,
    /// QSO, które czekają na wysłanie przynajmniej do jednego serwisu.
    pub queued: usize,
    /// QSO bez własnego znaku w dzienniku, który też go nie ma, a docelowy ma: po przeniesieniu
    /// wyszłyby ze znakiem dziennika docelowego.
    pub without_call: usize,
    pub duplicates: usize,
    /// Pierwsze [`SHOWN_DUPLICATES`].
    pub examples: Vec<DuplicateQso>,
}

impl LogDatabase {
    /// Zapisuje dane dziennika z okna: wszystko poza znacznikiem aktywnego. Zwraca liczbę QSO,
    /// które dostały przy tym dotychczasowy znak dziennika.
    ///
    /// Odmawia, gdy dziennik czeka na odpowiedź o znaku ([`crate::core::open_calls`]).
    pub fn save_journal(&self, journal: &Journal) -> std::result::Result<usize, JournalError> {
        if self.open_calls().contains(&journal.id) {
            return Err(JournalError::OpenCall(journal.id.clone()));
        }
        let saved = self.change_journal(journal, |tx| {
            tx.execute(
                "UPDATE journals SET name = ?2, station_callsign = ?3, operator = ?4, \
                 my_gridsquare = ?5, my_pga = ?6, description = ?7 WHERE id = ?1",
                params![
                    journal.id,
                    journal.name,
                    journal.station_callsign,
                    journal.operator,
                    journal.my_gridsquare,
                    journal.my_pga,
                    journal.description
                ],
            )
        });
        saved?.ok_or_else(|| JournalError::NotFound(journal.id.clone()))
    }

    /// Zapis wiersza dziennika (`write`) razem ze znakiem dla QSO, które go nie mają. `None`, gdy
    /// takiego dziennika nie ma.
    pub(super) fn change_journal(
        &self,
        journal: &Journal,
        write: impl FnOnce(&Connection) -> Result<usize>,
    ) -> std::result::Result<Option<usize>, JournalError> {
        let tx = self.write_tx()?;
        let new = crate::core::own_station::own_call(&journal.station_callsign);
        let former = self.journal_own_call(&journal.id)?;
        if former != new && self.open_calls().contains(&journal.id) {
            return Err(JournalError::OpenCall(journal.id.clone()));
        }
        let kept = match former.filter(|former| new.as_ref() != Some(former)) {
            Some(former) => self.keep_own_call(&tx, &journal.id, &former)?,
            None => 0,
        };
        if write(&tx)? == 0 {
            return Ok(None);
        }
        let seq = self.history_seq()?;
        let own = tx.commit()?;
        if kept > 0 {
            self.publish_delta(
                own,
                Some(QsoDelta::JournalReset {
                    seq,
                    journal_ids: vec![journal.id.clone()],
                }),
            );
        }
        Ok(Some(kept))
    }

    /// Daje znak dziennika najwyżej [`STAMP_CHUNK`] QSO o `id` większym niż `after`. Zwraca
    /// ostatnie `id`; `None`, gdy nie ma już czego uzupełniać. Każda porcja to osobne zadanie
    /// pisarza: zmiana znaku dużego dziennika nie zatrzymuje zapisu nowych QSO.
    pub fn keep_own_call_ahead(&self, journal_id: &str, after: i64) -> Result<Option<i64>> {
        match self.known_own_call(journal_id)? {
            Some(call) => self.give_own_call_ahead(journal_id, &call, after, i64::MAX),
            None => Ok(None),
        }
    }

    /// Ile QSO dziennika nie ma własnego znaku i z jakiego są czasu.
    pub fn blank_calls(&self, journal_id: &str) -> Result<BlankCalls> {
        self.conn
            .prepare_cached(&format!(
                "SELECT COUNT(*), COALESCE(MIN(qso_date), ''), COALESCE(MAX(qso_date), ''), \
                 COALESCE(MAX(id), 0) FROM qso_records WHERE journal_id = ?1 AND {NO_OWN_CALL}"
            ))?
            .query_row([journal_id], |row| {
                Ok(BlankCalls {
                    count: usize::try_from(row.get::<_, i64>(0)?).unwrap_or_default(),
                    first: row.get(1)?,
                    last: row.get(2)?,
                    upto: row.get(3)?,
                })
            })
    }

    /// Odpowiedź operatora: porcjami jak [`Self::keep_own_call_ahead`], ale wybranym znakiem i
    /// tylko do QSO `upto`. Resztę robi [`Self::settle_own_call`].
    pub fn give_own_call_ahead(
        &self,
        journal_id: &str,
        call: &str,
        after: i64,
        upto: i64,
    ) -> Result<Option<i64>> {
        let tx = self.write_tx()?;
        let mut ids = blank_ids(&tx, journal_id, after, STAMP_CHUNK)?;
        ids.retain(|id| *id <= upto);
        self.stamp(&tx, journal_id, call, &ids)?;
        let seq = self.history_seq()?;
        let own = tx.commit()?;
        if ids.len() == STAMP_CHUNK {
            return Ok(ids.last().copied());
        }
        if !ids.is_empty() || after > 0 {
            self.publish_delta(
                own,
                Some(QsoDelta::JournalReset {
                    seq,
                    journal_ids: vec![journal_id.to_string()],
                }),
            );
        }
        Ok(None)
    }

    /// Kończy pytanie o znak dziennika: QSO bez znaku (do `upto`) i ich wersje w historii dostają
    /// `call`, a wiersz dziennika dane z `journal`. `None`: dziennik nie miał takich QSO, więc nic
    /// nie jest wpisywane. Zwraca `false` bez żadnej zmiany, gdy przybyły QSO, których operator
    /// jeszcze nie widział.
    pub fn settle_own_call(
        &self,
        journal: &Journal,
        call: Option<&str>,
        upto: i64,
    ) -> Result<bool> {
        let tx = self.write_tx()?;
        let upto = if call.is_some() { upto } else { 0 };
        if !blank_ids(&tx, &journal.id, upto, 1)?.is_empty() {
            return Ok(false);
        }
        let stamped = match call {
            Some(call) => self.keep_own_call(&tx, &journal.id, call)?,
            None => 0,
        };
        tx.execute(
            "UPDATE journals SET station_callsign = ?2, operator = ?3, my_gridsquare = ?4, \
             my_pga = ?5 WHERE id = ?1",
            params![
                journal.id,
                journal.station_callsign,
                journal.operator,
                journal.my_gridsquare,
                journal.my_pga
            ],
        )?;
        let seq = self.history_seq()?;
        let own = tx.commit()?;
        if stamped > 0 {
            self.publish_delta(
                own,
                Some(QsoDelta::JournalReset {
                    seq,
                    journal_ids: vec![journal.id.clone()],
                }),
            );
        }
        Ok(true)
    }

    /// Daje znak `call` wszystkim QSO dziennika bez własnego i ich wersjom w historii: cofnięcie
    /// edycji albo usunięcia zrobione po zmianie nie może przywrócić QSO bez znaku.
    fn keep_own_call(&self, tx: &Connection, journal_id: &str, call: &str) -> Result<usize> {
        let ids = blank_ids(tx, journal_id, 0, usize::MAX)?;
        self.stamp(tx, journal_id, call, &ids)?;
        let blank = |json: &str| {
            format!(
                "({json} IS NOT NULL \
                 AND TRIM(COALESCE(json_extract({json}, '$.station_callsign'), '')) = '')"
            )
        };
        let set = |json: &str| {
            format!(
                "{json} = CASE WHEN {} THEN json_set({json}, '$.station_callsign', ?2) \
                 ELSE {json} END",
                blank(json)
            )
        };
        tx.execute(
            &format!(
                "UPDATE qso_history SET {}, {} \
                 WHERE journal_id = ?1 AND op IN ('I', 'U', 'D') AND ({} OR {})",
                set("before_json"),
                set("after_json"),
                blank("before_json"),
                blank("after_json")
            ),
            params![journal_id, call],
        )?;
        Ok(ids.len())
    }

    /// Wpisuje znak i jeden wiersz `B` w historii.
    fn stamp(&self, tx: &Connection, journal_id: &str, call: &str, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        {
            let mut stmt =
                tx.prepare_cached("UPDATE qso_records SET station_callsign = ?2 WHERE id = ?1")?;
            for id in ids {
                stmt.execute(params![id, call])?;
            }
        }
        let mut set = self.with_origin(ChangeOrigin::Journal, |db| db.begin_changeset(tx))?;
        set.batch_row(tx, BatchKind::Edit, journal_id, ids)
    }

    /// Co się stanie po usunięciu dziennika `id`, gdy jego QSO przejdą do `target`.
    pub fn journal_removal(&self, id: &str, target: &str) -> Result<JournalRemoval> {
        let count = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<usize> {
            let n: i64 = self
                .conn
                .prepare_cached(sql)?
                .query_row(params, |r| r.get(0))?;
            Ok(usize::try_from(n).unwrap_or_default())
        };
        let examples = self
            .conn
            .prepare_cached(&format!(
                "SELECT moved.id, moved.callsign, moved.qso_date, moved.time_on, moved.band, \
                 moved.mode {DUPLICATES} ORDER BY moved.qso_date DESC, moved.time_on DESC LIMIT ?3"
            ))?
            .query_map(params![id, target, SHOWN_DUPLICATES as i64], |row| {
                Ok(DuplicateQso {
                    id: row.get(0)?,
                    callsign: row.get(1)?,
                    qso_date: row.get(2)?,
                    time_on: row.get(3)?,
                    band: row.get(4)?,
                    mode: row.get(5)?,
                })
            })?
            .collect::<Result<_>>()?;
        let borrows_call =
            self.journal_own_call(id)?.is_none() && self.journal_own_call(target)?.is_some();
        Ok(JournalRemoval {
            id: id.to_string(),
            target: target.to_string(),
            qsos: count(
                "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1",
                &[&id],
            )?,
            queued: count(
                "SELECT COUNT(DISTINCT upload_queue.qso_id) FROM upload_queue \
                 JOIN qso_records r ON r.id = upload_queue.qso_id WHERE r.journal_id = ?1",
                &[&id],
            )?,
            without_call: if borrows_call {
                count(
                    &format!(
                        "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1 AND {NO_OWN_CALL}"
                    ),
                    &[&id],
                )?
            } else {
                0
            },
            duplicates: count(&format!("SELECT COUNT(*) {DUPLICATES}"), &[&id, &target])?,
            examples,
        })
    }

    /// Usuwa dziennik, a jego QSO przenosi do `target` w tej samej transakcji. QSO bez własnego
    /// znaku dostają najpierw znak usuwanego dziennika. Zwraca liczbę przeniesionych.
    ///
    /// Odmawia usunięcia dziennika `DEFAULT` i aktywnego oraz przeniesienia, które dałoby drugie
    /// takie samo QSO: program sam żadnego nie kasuje.
    pub fn delete_journal_into(
        &self,
        id: &str,
        target: &str,
    ) -> std::result::Result<usize, JournalError> {
        if id == "DEFAULT" {
            return Err(JournalError::CannotDeleteDefault);
        }
        if id == target || !self.has_journal(target)? {
            return Err(JournalError::NotFound(target.to_string()));
        }
        if self.open_calls().contains(id) {
            return Err(JournalError::OpenCall(id.to_string()));
        }
        let tx = self.write_tx()?;
        let active: Option<bool> = tx
            .prepare_cached("SELECT is_default <> 0 FROM journals WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        match active {
            None => return Err(JournalError::NotFound(id.to_string())),
            Some(true) => return Err(JournalError::CannotDeleteActive),
            Some(false) => {}
        }
        let duplicates: i64 = tx
            .prepare_cached(&format!("SELECT COUNT(*) {DUPLICATES}"))?
            .query_row([id, target], |row| row.get(0))?;
        if duplicates > 0 {
            return Err(JournalError::Duplicates {
                count: usize::try_from(duplicates).unwrap_or_default(),
                target: target.to_string(),
            });
        }
        if let Some(call) = self.journal_own_call(id)? {
            self.keep_own_call(&tx, id, &call)?;
        }
        // `v1.5.0` #6: przeniesienie to wiersz `B` w `qso_history` i delta `JournalReset` obu
        // dzienników po `COMMIT` (dyplomy i `LogIndex` przebudowują się).
        let moved: Vec<i64> = tx
            .prepare("SELECT id FROM qso_records WHERE journal_id = ?1")?
            .query_map([id], |row| row.get(0))?
            .collect::<Result<_>>()?;
        tx.execute(
            "UPDATE qso_records SET journal_id = ?2 WHERE journal_id = ?1",
            [id, target],
        )?;
        tx.execute("DELETE FROM journals WHERE id = ?1", [id])?;
        if !moved.is_empty() {
            let mut set = self.with_origin(ChangeOrigin::Journal, |db| db.begin_changeset(&tx))?;
            set.batch_row(&tx, BatchKind::Restore, target, &moved)?;
        }
        let seq = self.history_seq()?;
        let own = tx.commit()?;
        if !moved.is_empty() {
            self.publish_delta(
                own,
                Some(QsoDelta::JournalReset {
                    seq,
                    journal_ids: vec![id.to_string(), target.to_string()],
                }),
            );
        }
        Ok(moved.len())
    }
}

/// QSO dziennika bez własnego znaku, rosnąco po `id`.
fn blank_ids(tx: &Connection, journal_id: &str, after: i64, limit: usize) -> Result<Vec<i64>> {
    tx.prepare_cached(&format!(
        "SELECT id FROM qso_records WHERE journal_id = ?1 AND id > ?2 AND {NO_OWN_CALL} \
         ORDER BY id LIMIT ?3"
    ))?
    .query_map(
        params![journal_id, after, i64::try_from(limit).unwrap_or(i64::MAX)],
        |row| row.get(0),
    )?
    .collect()
}

#[cfg(test)]
#[path = "journal_change_tests.rs"]
mod tests;
