// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Kontrola dziennika” w bazie: odczyt, naprawa porcjami i cofnięcie całej naprawy.
//!
//! Naprawa to wiele działań w `qso_history`, każde najwyżej [`REPAIR_CHUNK`] QSO z pełnymi
//! wersjami. Łączy je pochodzenie `repair:N`, gdzie `N` to numer pierwszego z nich. Cofnięcie idzie
//! od ostatniego (`repair_back:N`), a pierwsze zamyka je wierszem `repair_undone:N`, więc
//! przerwane można dokończyć także po ponownym uruchomieniu.

use super::LogDatabase;
use super::delta::{BatchKind, Changeset, WriteTx};
use super::history::{ActionSpan, ChangeOrigin, HistoryOp, Step};
use super::journals::Journal;
use crate::core::log_check::{LogCheck, LogChecker, OwnValues, Repairs, fingerprint};
use crate::core::qso::QsoRecord;
use crate::core::qso_change::{FieldChange, OnConflict, merge};
use crate::core::upload_plan::UploadTarget;
use crate::core::upload_state::sent_field;
use rusqlite::{Result, params};
use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Ile QSO naprawia jedna transakcja. Mniej niż `BATCH_DELTA_LIMIT`, żeby nowe QSO nie czekało na
/// zapis.
pub const REPAIR_CHUNK: usize = 512;

const _: () = assert!(REPAIR_CHUNK <= super::delta::BATCH_DELTA_LIMIT);

/// Postęp pracy w tle i prośba o przerwanie.
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub stop: AtomicBool,
}

impl Progress {
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Jedno QSO do naprawy: `seen` to jego skrót z podglądu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fix {
    pub id: i64,
    pub seen: u64,
    pub repairs: Repairs,
}

/// Dlaczego QSO zostało bez zmian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Zmieniło się po podglądzie (naprawa) albo po naprawie (cofnięcie).
    Changed,
    /// Nie ma go już w tym dzienniku.
    Missing,
    /// Po zmianie byłoby takie samo jak inne QSO w dzienniku.
    SameQso,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub id: i64,
    /// Znak, data i godzina; puste, gdy QSO już nie ma.
    pub text: String,
    pub reason: SkipReason,
}

/// Wynik jednej porcji.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChunkDone {
    /// Numer naprawy: podaj go następnej porcji. `None`, dopóki nic nie zapisano.
    pub run: Option<i64>,
    pub changed: usize,
    pub skipped: Vec<Skipped>,
}

/// Naprawa zapisana w historii, której jeszcze nie cofnięto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairRun {
    pub run: i64,
    pub at_utc: i64,
    pub count: usize,
    pub actions: Vec<ActionSpan>,
    /// `false`, gdy historia nie ma już początku naprawy: nie da się jej cofnąć w całości.
    pub whole: bool,
    /// Cofanie zaczęto i przerwano.
    pub half_undone: bool,
}

fn describe(qso: &QsoRecord) -> String {
    format!("{} · {} {}", qso.callsign, qso.qso_date, qso.time_on)
}

impl LogDatabase {
    /// `id` QSO wysłanych do serwisu, którego stan jest w polu dodatkowym, a nie w kolumnie.
    fn sent_by_extra(&self, journal_id: &str) -> Result<HashSet<i64>> {
        let targets = UploadTarget::ALL.map(|target| {
            let sent = sent_field(target);
            let blank = sent
                .status_column
                .map(|column| format!(" AND COALESCE(q.{column}, '') = ''"));
            format!(
                "(e.field = '{}'{})",
                sent.status_extra,
                blank.unwrap_or_default()
            )
        });
        let sql = format!(
            "SELECT e.qso_id FROM qso_extra e JOIN qso_records q ON q.id = e.qso_id \
             WHERE q.journal_id = ?1 AND TRIM(e.value) = 'Y' AND ({})",
            targets.join(" OR ")
        );
        self.conn
            .prepare(&sql)?
            .query_map(params![journal_id], |row| row.get(0))?
            .collect()
    }

    /// Sprawdza dziennik QSO po QSO; `None`, gdy operator przerwał.
    pub fn check_journal(
        &self,
        journal: &Journal,
        countries: &crate::core::prefix::PrefixMatcher,
        progress: &Progress,
    ) -> Result<Option<LogCheck>> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM qso_records WHERE journal_id = ?1",
            params![journal.id],
            |row| row.get(0),
        )?;
        let count = usize::try_from(count).unwrap_or_default();
        progress.total.store(count, Ordering::Relaxed);
        let mut checker = LogChecker::new(journal, countries);
        checker.note_sent(self.sent_by_extra(&journal.id)?);
        self.for_each_qso_for_journal(&journal.id, true, |qso| {
            checker.add(&qso);
            progress.done.fetch_add(1, Ordering::Relaxed);
            if progress.stopped() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })?;
        Ok((!progress.stopped()).then(|| checker.finish()))
    }

    /// Naprawia porcję QSO w jednej transakcji. QSO inne niż w podglądzie zostają bez zmian.
    pub fn repair_qsos(
        &self,
        journal_id: &str,
        run: Option<i64>,
        fixes: &[Fix],
        own: &OwnValues,
    ) -> Result<ChunkDone> {
        let tx = self.write_tx()?;
        let mut set = self.begin_changeset(&tx)?;
        let run = run.unwrap_or(set.action_id());
        set.set_origin(ChangeOrigin::Repair(run));
        let mut done = ChunkDone::default();
        self.with_origin(ChangeOrigin::Repair(run), |db| -> Result<()> {
            for fix in fixes {
                let Some(before) = db.here(fix.id, journal_id, &mut done.skipped)? else {
                    continue;
                };
                let mut after = before.clone();
                fix.repairs.apply(&mut after, own);
                if fingerprint(&before) != fix.seen {
                    done.skipped.push(Skipped {
                        id: fix.id,
                        text: describe(&before),
                        reason: SkipReason::Changed,
                    });
                } else if after != before {
                    db.write_repair(&tx, &mut set, before, after, &mut done)?;
                }
            }
            Ok(())
        })?;
        done.run = (done.changed > 0).then_some(run);
        self.close_chunk(tx, set)?;
        Ok(done)
    }

    /// Naprawy dziennika od najnowszej, bez cofniętych.
    pub fn repair_runs(&self, journal_id: &str) -> Result<Vec<RepairRun>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT action_id, origin, MIN(seq), MAX(seq), MIN(at_utc), COUNT(*) FROM qso_history \
             WHERE journal_id = ?1 AND origin LIKE 'repair%' \
             GROUP BY action_id, origin ORDER BY MIN(seq)",
        )?;
        let mut runs: Vec<RepairRun> = Vec::new();
        let mut rows = stmt.query(params![journal_id])?;
        while let Some(row) = rows.next()? {
            let span = ActionSpan {
                action_id: row.get(0)?,
                first_seq: row.get(2)?,
                last_seq: row.get(3)?,
            };
            let count = usize::try_from(row.get::<_, i64>(5)?).unwrap_or_default();
            match ChangeOrigin::parse(&row.get::<_, String>(1)?) {
                ChangeOrigin::Repair(run) => {
                    if let Some(known) = runs.iter_mut().find(|known| known.run == run) {
                        known.count += count;
                        known.actions.push(span);
                        continue;
                    }
                    runs.push(RepairRun {
                        run,
                        at_utc: row.get(4)?,
                        count,
                        actions: vec![span],
                        whole: span.action_id == run,
                        half_undone: false,
                    });
                }
                ChangeOrigin::RepairBack(run) => {
                    for known in runs.iter_mut().filter(|known| known.run == run) {
                        known.half_undone = true;
                    }
                }
                ChangeOrigin::RepairUndone(run) => runs.retain(|known| known.run != run),
                _ => {}
            }
        }
        runs.reverse();
        Ok(runs)
    }

    /// Cofa jedno działanie naprawy `run`; `last` zamyka cofanie. Pole poprawione po naprawie
    /// zostaje takie, jakie jest.
    pub fn undo_repair(
        &self,
        journal_id: &str,
        run: i64,
        action: ActionSpan,
        last: bool,
    ) -> Result<ChunkDone> {
        let Some(rows) = self.action_rows(action)? else {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        };
        let origin = if last {
            ChangeOrigin::RepairUndone(run)
        } else {
            ChangeOrigin::RepairBack(run)
        };
        let tx = self.write_tx()?;
        let mut done = ChunkDone {
            run: Some(run),
            ..ChunkDone::default()
        };
        self.with_origin(origin, |db| {
            let mut set = db.begin_changeset(&tx)?;
            for row in rows.iter().rev().filter(|row| row.op == HistoryOp::Changed) {
                let Some(now) = db.here(row.qso_id, journal_id, &mut done.skipped)? else {
                    continue;
                };
                let back: Vec<_> = row.changes().iter().map(FieldChange::reversed).collect();
                let merged = match merge(&now, &back, OnConflict::Keep) {
                    Ok(merged) => merged,
                    Err(e) => {
                        log::error!("undoing a repair of QSO {}: {e}", row.qso_id);
                        continue;
                    }
                };
                let foreign = merge(&now, &back, OnConflict::Ask)
                    .is_ok_and(|asked| !asked.conflicts.is_empty());
                if foreign {
                    done.skipped.push(Skipped {
                        id: row.qso_id,
                        text: describe(&now),
                        reason: SkipReason::Changed,
                    });
                }
                if merged.record != now {
                    db.write_repair(&tx, &mut set, now, merged.record, &mut done)?;
                }
            }
            if last && done.changed == 0 {
                return db.record_empty_action(tx, set, journal_id).map(|_| ());
            }
            db.close_chunk(tx, set)
        })?;
        Ok(done)
    }

    fn here(
        &self,
        id: i64,
        journal_id: &str,
        skipped: &mut Vec<Skipped>,
    ) -> Result<Option<QsoRecord>> {
        let found = self.get_qso_by_id_scoped(id, journal_id)?;
        if found.is_none() {
            skipped.push(Skipped {
                id,
                text: String::new(),
                reason: SkipReason::Missing,
            });
        }
        Ok(found)
    }

    /// Zapisuje jedną poprawkę. Zderzenie z innym QSO wycofuje tylko ten zapis.
    fn write_repair(
        &self,
        tx: &WriteTx<'_>,
        set: &mut Changeset,
        before: QsoRecord,
        after: QsoRecord,
        done: &mut ChunkDone,
    ) -> Result<()> {
        let (id, text) = (before.id.unwrap_or_default(), describe(&before));
        let step = Step::Update {
            before: Box::new(before),
            after: Box::new(after),
        };
        match self.write_step(tx, set, step) {
            Ok(()) => done.changed += 1,
            Err(e) if super::is_identity_conflict(&e) => done.skipped.push(Skipped {
                id,
                text,
                reason: SkipReason::SameQso,
            }),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn close_chunk(&self, tx: WriteTx<'_>, set: Changeset) -> Result<()> {
        let own = tx.commit()?;
        self.publish_delta(own, set.into_delta(Some(BatchKind::Edit)));
        Ok(())
    }
}

#[cfg(test)]
#[path = "log_repair_tests.rs"]
mod tests;
