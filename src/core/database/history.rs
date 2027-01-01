// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` #2 (`2B`): zmiany pól, trwałe cofanie i przeglądanie `qso_history`.
//!
//! * Zapis podaje, skąd przyszedł ([`ChangeOrigin`]). Wiersze sprzed `1.6` mają `app`: „nieznane”.
//! * Cofać można tylko działania operatora w tym programie: edycję, usunięcie, zmianę zbiorczą i
//!   przywrócenie wersji. Jedno działanie (`action_id`) to jedno cofnięcie w jednej transakcji.
//! * Cofnięcie i ponowienie są wpisami historii z pochodzeniem `undo:N` i `redo:N`, gdzie `N` to
//!   cofane działanie. Stos wylicza [`HistoryStack`] z samej historii, więc działa po ponownym
//!   uruchomieniu.
//! * Każde z nich odwraca ostatnie wykonanie działania pole po polu, więc potwierdzenia i
//!   oznaczenia wysyłki, które przyszły później, zostają.

use super::LogDatabase;
use super::delta::{BATCH_DELTA_LIMIT, BatchKind, Changeset, QsoChange, QsoDelta, WriteTx};
use super::qso_store::{insert_row, stored_record};
use super::upload_queue::Deleted;
use crate::core::qso::{QsoIssue, QsoRecord};
use crate::core::qso_change::{
    FieldChange, FieldConflict, OnConflict, diff, from_snapshot, is_confirmation_field, merge,
};
use rusqlite::{OptionalExtension, Result, params};
use std::collections::HashSet;

/// Skąd przyszła zmiana dziennika (`qso_history.origin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeOrigin {
    /// Wiersz sprzed `1.6` albo z nowszej wersji programu.
    Unknown,
    Form,
    Edit,
    BulkEdit,
    Delete,
    Import,
    Api,
    Lan,
    Wsjtx,
    Js8call,
    Fldigi,
    /// Potwierdzenia LoTW i eQSL.
    Confirmation,
    /// Usunięcie dziennika przenosi jego QSO do domyślnego.
    Journal,
    /// Przywrócenie wersji z wiersza `seq`.
    Version(i64),
    Undo(i64),
    Redo(i64),
    /// Porcja naprawy z okna „Kontrola dziennika”; numer to jej pierwsze działanie.
    Repair(i64),
    /// Porcja cofania naprawy; [`Self::RepairUndone`] je kończy.
    RepairBack(i64),
    RepairUndone(i64),
}

impl std::fmt::Display for ChangeOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Unknown => "app",
            Self::Form => "form",
            Self::Edit => "edit",
            Self::BulkEdit => "bulk_edit",
            Self::Delete => "delete",
            Self::Import => "import",
            Self::Api => "api",
            Self::Lan => "lan",
            Self::Wsjtx => "wsjtx",
            Self::Js8call => "js8call",
            Self::Fldigi => "fldigi",
            Self::Confirmation => "qsl",
            Self::Journal => "journal",
            Self::Version(seq) => return write!(f, "version:{seq}"),
            Self::Undo(action) => return write!(f, "undo:{action}"),
            Self::Redo(action) => return write!(f, "redo:{action}"),
            Self::Repair(run) => return write!(f, "repair:{run}"),
            Self::RepairBack(run) => return write!(f, "repair_back:{run}"),
            Self::RepairUndone(run) => return write!(f, "repair_undone:{run}"),
        };
        f.write_str(name)
    }
}

impl ChangeOrigin {
    const PLAIN: [Self; 12] = [
        Self::Form,
        Self::Edit,
        Self::BulkEdit,
        Self::Delete,
        Self::Import,
        Self::Api,
        Self::Lan,
        Self::Wsjtx,
        Self::Js8call,
        Self::Fldigi,
        Self::Confirmation,
        Self::Journal,
    ];

    /// Pochodzenie zapisane w historii; czego nie zna, to [`Self::Unknown`].
    #[must_use]
    pub fn parse(text: &str) -> Self {
        if let Some((name, number)) = text.split_once(':') {
            return match (name, number.parse()) {
                ("version", Ok(seq)) => Self::Version(seq),
                ("undo", Ok(action)) => Self::Undo(action),
                ("redo", Ok(action)) => Self::Redo(action),
                ("repair", Ok(run)) => Self::Repair(run),
                ("repair_back", Ok(run)) => Self::RepairBack(run),
                ("repair_undone", Ok(run)) => Self::RepairUndone(run),
                _ => Self::Unknown,
            };
        }
        let mut known = Self::PLAIN.into_iter();
        known
            .find(|origin| origin.to_string() == text)
            .unwrap_or(Self::Unknown)
    }

    /// Działanie operatora, które da się cofnąć.
    #[must_use]
    pub const fn can_be_undone(self) -> bool {
        matches!(
            self,
            Self::Edit | Self::BulkEdit | Self::Delete | Self::Version(_)
        )
    }
}

/// Wiersze historii jednego działania; leżą obok siebie, bo zapis jest jedną transakcją.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionSpan {
    pub action_id: i64,
    pub first_seq: i64,
    pub last_seq: i64,
}

/// Działanie na stosie cofania albo ponawiania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackEntry {
    /// Działanie operatora, które wróci albo zostanie powtórzone.
    pub target: i64,
    /// Ostatnie wykonanie tego działania (ono samo, jego cofnięcie albo ponowienie): to ono jest
    /// odwracane.
    pub last: ActionSpan,
    /// `false`: operacja ponad `BATCH_DELTA_LIMIT`, zapisana bez migawek.
    pub detailed: bool,
}

/// Stos cofania i ponawiania dziennika. Ostatni element jest pierwszy do cofnięcia.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryStack {
    pub undo: Vec<StackEntry>,
    pub redo: Vec<StackEntry>,
    /// Naprawy z okna „Kontrola dziennika”: numer i ostatni wiersz. Cofa je to okno.
    pub repairs: Vec<(i64, i64)>,
}

impl HistoryStack {
    /// Czy ostatnie działanie operatora to naprawa, a nie wpis ze stosu cofania.
    #[must_use]
    pub fn repair_is_last(&self) -> bool {
        let last = self.undo.last().map_or(0, |entry| entry.last.last_seq);
        self.repairs.last().is_some_and(|(_, seq)| *seq > last)
    }

    /// Uwzględnia wykonane działanie. Ta sama reguła liczy stos z historii i po każdym zapisie.
    pub fn note(&mut self, origin: ChangeOrigin, last: ActionSpan, detailed: bool) {
        let entry = |target| StackEntry {
            target,
            last,
            detailed,
        };
        match origin {
            ChangeOrigin::Undo(target) => {
                self.undo.retain(|known| known.target != target);
                self.redo.push(entry(target));
            }
            ChangeOrigin::Redo(target) => {
                self.redo.retain(|known| known.target != target);
                self.undo.push(entry(target));
            }
            ChangeOrigin::Repair(run) => {
                self.redo.clear();
                match self.repairs.iter_mut().find(|(known, _)| *known == run) {
                    Some(known) => known.1 = last.last_seq,
                    None => self.repairs.push((run, last.last_seq)),
                }
            }
            ChangeOrigin::RepairUndone(run) => self.repairs.retain(|(known, _)| *known != run),
            origin if origin.can_be_undone() => {
                self.redo.clear();
                self.undo.push(entry(last.action_id));
            }
            _ => {}
        }
    }
}

/// Co zrobiło działanie ze stosu, widziane jako zmiana operatora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Edit,
    Delete,
    Restore,
}

/// Opis działania do podpowiedzi „co się cofnie”.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionSummary {
    pub kind: ActionKind,
    pub count: usize,
    /// Znak pierwszego QSO; pusty, gdy historia nie ma jego wersji.
    pub callsign: String,
    /// Pola zmienione w pierwszym QSO.
    pub changes: Vec<FieldChange>,
}

/// Zmiana pól jednego QSO.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordChange {
    pub id: i64,
    pub changes: Vec<FieldChange>,
}

/// QSO, którego pola zmieniły się w międzyczasie.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordConflict {
    pub id: i64,
    pub callsign: String,
    pub fields: Vec<FieldConflict>,
}

/// Dlaczego działania nie wykonano. Baza zostaje bez zmian.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// QSO nie ma w tym dzienniku.
    Missing,
    /// Takie samo QSO już jest w dzienniku.
    AlreadyInLog {
        callsign: String,
    },
    /// Część QSO dużego usunięcia (`count` z `total`) jest już w dzienniku.
    SomeInLog {
        count: usize,
        total: usize,
    },
    /// Dziennik został usunięty.
    NoJournal,
    /// Historia nie ma pełnych wersji QSO: duża operacja albo przycięte wiersze.
    NoVersions,
    /// Za dużo QSO naraz.
    TooMany {
        limit: usize,
    },
    Invalid {
        callsign: String,
        issue: QsoIssue,
    },
}

/// Wykonane działanie.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionDone {
    pub span: ActionSpan,
    pub origin: ChangeOrigin,
    pub detailed: bool,
    pub changes: Vec<QsoChange>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChangeOutcome {
    Done(ActionDone),
    /// Rekordy mają już te wartości; niczego nie zapisano.
    Unchanged,
    Conflicts(Vec<RecordConflict>),
    Refused(Refusal),
}

/// Zapis zaplanowany po sprawdzeniu wszystkich rekordów działania.
pub(super) enum Step {
    Update {
        before: Box<QsoRecord>,
        after: Box<QsoRecord>,
    },
    Insert(Box<QsoRecord>),
    Delete(Box<QsoRecord>),
}

/// Co zrobić z działaniem, które nie ma już czego zmienić.
enum NoChange {
    /// Nic nie zapisywać.
    Skip,
    /// Zostawić wpis w historii, inaczej cofnięcie wracałoby na stos w nieskończoność;
    /// `None`, gdy nie ma już żadnego rekordu działania.
    Note(Option<Box<QsoRecord>>),
}

/// Plan działania: zapisy albo powód, dla którego ich nie będzie.
#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    conflicts: Vec<RecordConflict>,
    refused: Option<Refusal>,
}

/// Co zrobił wiersz historii.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOp {
    Added,
    Changed,
    Deleted,
    /// Operacja zbiorcza bez pełnych wersji QSO.
    Batch,
}

/// Wiersz historii do pokazania.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryRow {
    pub seq: i64,
    pub qso_id: i64,
    pub op: HistoryOp,
    pub before: Option<Box<QsoRecord>>,
    pub after: Option<Box<QsoRecord>>,
    /// Ile QSO objęła operacja [`HistoryOp::Batch`].
    pub batch_count: usize,
}

impl HistoryRow {
    /// Pola zmienione przez ten wiersz; puste dla dodania, usunięcia i operacji zbiorczej.
    #[must_use]
    pub fn changes(&self) -> Vec<FieldChange> {
        match (&self.before, &self.after) {
            (Some(before), Some(after)) => diff(before, after),
            _ => Vec::new(),
        }
    }

    /// QSO, którego dotyczy wiersz: wersja po zmianie albo usunięta.
    #[must_use]
    pub fn qso(&self) -> Option<&QsoRecord> {
        self.after.as_deref().or(self.before.as_deref())
    }
}

/// Działanie w historii: wspólny czas i pochodzenie wierszy.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryAction {
    pub action_id: i64,
    pub origin: ChangeOrigin,
    pub at_utc: i64,
    /// Wszystkie wiersze działania pasujące do pytania.
    pub total: usize,
    /// Najwyżej [`HistoryAction::SHOWN_ROWS`] pierwszych.
    pub rows: Vec<HistoryRow>,
}

impl HistoryAction {
    pub const SHOWN_ROWS: usize = 20;
}

/// Wynik usunięcia QSO.
#[derive(Debug, Default)]
pub struct Removed {
    pub count: usize,
    pub done: Option<ActionDone>,
    /// Pełne QSO sprzed usunięcia, o ile o nie proszono.
    pub copies: Vec<QsoRecord>,
}

/// Która historia: całego dziennika albo jednego QSO, opcjonalnie tylko znaki od `call`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryFilter {
    pub journal_id: String,
    pub qso_id: Option<i64>,
    pub call: String,
}

/// Strona historii, od najnowszych.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HistoryPage {
    pub actions: Vec<HistoryAction>,
    /// Od którego `seq` zaczyna się starsza strona.
    pub older_from: Option<i64>,
}

/// Ile najnowszych wierszy historii przejrzeć w poszukiwaniu ostatniego wpisu operatora.
const LAST_QSO_ROWS: i64 = 20_000;

/// Wiersz historii prosto z bazy.
struct RawRow {
    seq: i64,
    qso_id: i64,
    op: String,
    before: Option<String>,
    after: Option<String>,
}

const RAW_COLUMNS: &str = "seq, action_id, qso_id, op, origin, at_utc, before_json, after_json";

impl RawRow {
    fn read(row: &rusqlite::Row<'_>) -> Result<Self> {
        Ok(Self {
            seq: row.get(0)?,
            qso_id: row.get(2)?,
            op: row.get(3)?,
            before: row.get(6)?,
            after: row.get(7)?,
        })
    }

    fn parsed(self) -> HistoryRow {
        let op = match self.op.as_str() {
            "I" => HistoryOp::Added,
            "U" => HistoryOp::Changed,
            "D" => HistoryOp::Deleted,
            _ => HistoryOp::Batch,
        };
        if op == HistoryOp::Batch {
            let summary = self.after.as_deref().unwrap_or_default();
            let summary: serde_json::Value = serde_json::from_str(summary).unwrap_or_default();
            let count = summary["count"].as_u64().unwrap_or_default();
            return HistoryRow {
                seq: self.seq,
                qso_id: self.qso_id,
                op,
                before: None,
                after: None,
                batch_count: usize::try_from(count).unwrap_or_default(),
            };
        }
        let version = |json: Option<String>| {
            let read = from_snapshot(&json?);
            read.inspect_err(|e| log::warn!("history row {}: {e}", self.seq))
                .ok()
                .map(Box::new)
        };
        HistoryRow {
            seq: self.seq,
            qso_id: self.qso_id,
            op,
            before: version(self.before),
            after: version(self.after),
            batch_count: 0,
        }
    }
}

fn call_of(qso: &QsoRecord) -> String {
    qso.callsign.clone()
}

fn journal_of(qso: &QsoRecord) -> &str {
    qso.journal_id.as_deref().unwrap_or("DEFAULT")
}

impl LogDatabase {
    /// Stos cofania dziennika wyliczony z historii. Działanie, którego najstarsze wiersze mogły
    /// zostać przycięte, nie wraca wcale: nie można go cofnąć tylko w części.
    pub fn history_stack(&self, journal_id: &str) -> Result<HistoryStack> {
        let mut stack = HistoryStack::default();
        let mut stmt = self.conn.prepare(
            "SELECT action_id, origin, MIN(seq), MAX(seq), MAX(op = 'B') FROM qso_history \
             WHERE journal_id = ?1 GROUP BY action_id, origin ORDER BY MIN(seq)",
        )?;
        let mut rows = stmt.query(params![journal_id])?;
        while let Some(row) = rows.next()? {
            let origin = ChangeOrigin::parse(&row.get::<_, String>(1)?);
            let span = ActionSpan {
                action_id: row.get(0)?,
                first_seq: row.get(2)?,
                last_seq: row.get(3)?,
            };
            stack.note(origin, span, !row.get::<_, bool>(4)?);
        }
        let oldest = self.oldest_history_seq()?;
        let whole = |entry: &StackEntry| oldest <= 1 || entry.last.first_seq != oldest;
        stack.undo.retain(whole);
        stack.redo.retain(whole);
        Ok(stack)
    }

    fn oldest_history_seq(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COALESCE(MIN(seq), 0) FROM qso_history", [], |r| {
                r.get(0)
            })
    }

    /// Opisuje działanie ze stosu cofania (`undo`) albo ponawiania. Wpis do ponowienia jest
    /// zapisanym cofnięciem, więc jego wiersze czyta się w drugą stronę.
    pub fn describe_action(&self, entry: StackEntry, undo: bool) -> Result<Option<ActionSummary>> {
        let Some(row) = self.history_row(entry.last.first_seq)? else {
            return Ok(None);
        };
        let rows = entry.last.last_seq - entry.last.first_seq + 1;
        let mut changes = row.changes();
        if !undo {
            changes = changes.iter().map(FieldChange::reversed).collect();
        }
        Ok(Some(ActionSummary {
            kind: match (row.op, undo) {
                (HistoryOp::Changed, _) => ActionKind::Edit,
                (HistoryOp::Added, true) | (HistoryOp::Deleted, false) => ActionKind::Restore,
                _ => ActionKind::Delete,
            },
            count: match row.op {
                HistoryOp::Batch => row.batch_count,
                _ => usize::try_from(rows).unwrap_or_default(),
            },
            callsign: row.qso().map(call_of).unwrap_or_default(),
            changes,
        }))
    }

    /// `id` QSO, które operator zapisał jako ostatnie. Gdy historia go nie pamięta, najnowszy
    /// rekord dziennika.
    pub fn last_own_qso(&self, journal_id: &str) -> Result<Option<i64>> {
        let origin = ChangeOrigin::Form.to_string();
        let own = self
            .conn
            .prepare_cached(
                "SELECT h.qso_id FROM qso_history h \
                 JOIN qso_records q ON q.id = h.qso_id AND q.journal_id = ?1 \
                 WHERE h.journal_id = ?1 AND h.op = 'I' AND h.origin = ?2 \
                 AND h.seq > (SELECT COALESCE(MAX(seq), 0) FROM qso_history) - ?3 \
                 ORDER BY h.seq DESC LIMIT 1",
            )?
            .query_row(params![journal_id, origin, LAST_QSO_ROWS], |row| row.get(0))
            .optional()?;
        if own.is_some() {
            return Ok(own);
        }
        self.conn.query_row(
            "SELECT MAX(id) FROM qso_records WHERE journal_id = ?1",
            params![journal_id],
            |row| row.get(0),
        )
    }

    fn history_row(&self, seq: i64) -> Result<Option<HistoryRow>> {
        let sql = format!("SELECT {RAW_COLUMNS} FROM qso_history WHERE seq = ?1");
        let row = self
            .conn
            .query_row(&sql, params![seq], RawRow::read)
            .optional()?;
        Ok(row.map(RawRow::parsed))
    }

    /// Wiersze działania; `None`, gdy historia nie ma ich wszystkich z pełnymi wersjami.
    pub fn action_rows(&self, span: ActionSpan) -> Result<Option<Vec<HistoryRow>>> {
        let sql = format!(
            "SELECT {RAW_COLUMNS} FROM qso_history WHERE seq BETWEEN ?1 AND ?2 \
             AND action_id = ?3 ORDER BY seq"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let range = params![span.first_seq, span.last_seq, span.action_id];
        let rows = stmt.query_map(range, RawRow::read)?;
        let rows: Vec<HistoryRow> = rows
            .map(|row| row.map(RawRow::parsed))
            .collect::<Result<_>>()?;
        let complete = |row: &HistoryRow| match row.op {
            HistoryOp::Added => row.after.is_some(),
            HistoryOp::Changed => row.before.is_some() && row.after.is_some(),
            HistoryOp::Deleted => row.before.is_some(),
            HistoryOp::Batch => false,
        };
        let expected = span.last_seq - span.first_seq + 1;
        let whole = i64::try_from(rows.len()) == Ok(expected) && rows.iter().all(complete);
        Ok(whole.then_some(rows))
    }

    /// Zmienia pola wskazanych QSO w jednej transakcji: wszystko albo nic. `finish` poprawia i
    /// sprawdza rekord po nałożeniu zmian; dostaje też jego stan sprzed nich.
    pub fn change_records(
        &self,
        journal_id: &str,
        records: &[RecordChange],
        on_conflict: OnConflict,
        finish: &dyn Fn(&QsoRecord, &mut QsoRecord) -> std::result::Result<(), QsoIssue>,
    ) -> Result<ChangeOutcome> {
        if records.len() > BATCH_DELTA_LIMIT {
            return Ok(ChangeOutcome::Refused(Refusal::TooMany {
                limit: BATCH_DELTA_LIMIT,
            }));
        }
        let tx = self.write_tx()?;
        let mut plan = Plan::default();
        for record in records {
            let current = self.get_qso_by_id_scoped(record.id, journal_id)?;
            let Some(current) = current else {
                plan.refuse(Refusal::Missing);
                break;
            };
            plan.change(current, &record.changes, on_conflict, finish);
        }
        self.carry_out(tx, plan, journal_id, NoChange::Skip)
    }

    /// Odwraca ostatnie wykonanie działania: cofa je (`undo`) albo ponawia. `on_conflict` mówi, co
    /// zrobić z polami, które od tego czasu zmienił ktoś inny.
    pub fn reverse_action(
        &self,
        journal_id: &str,
        entry: StackEntry,
        undo: bool,
        on_conflict: OnConflict,
    ) -> Result<ChangeOutcome> {
        let origin = if undo {
            ChangeOrigin::Undo(entry.target)
        } else {
            ChangeOrigin::Redo(entry.target)
        };
        self.with_origin(origin, |db| {
            let tx = db.write_tx()?;
            let oldest = db.oldest_history_seq()?;
            let rows = db.action_rows(entry.last)?;
            let Some(rows) = rows.filter(|_| oldest <= 1 || oldest != entry.last.first_seq) else {
                return Ok(ChangeOutcome::Refused(Refusal::NoVersions));
            };
            let mut plan = Plan::default();
            let mut marker = None;
            for row in rows.into_iter().rev() {
                let current = db.snapshot_qso(row.qso_id)?;
                let here = current.filter(|qso| journal_of(qso) == journal_id);
                if marker.is_none() {
                    marker.clone_from(&here);
                }
                match row.op {
                    HistoryOp::Changed => {
                        let back: Vec<_> =
                            row.changes().iter().map(FieldChange::reversed).collect();
                        match here {
                            Some(here) => plan.change(here, &back, on_conflict, &|_, _| Ok(())),
                            None => plan.refuse(Refusal::Missing),
                        }
                    }
                    HistoryOp::Deleted => {
                        if let Some(before) = row.before {
                            db.plan_insert(&mut plan, *before)?;
                        }
                    }
                    HistoryOp::Added => {
                        if let (Some(here), Some(after)) = (here, row.after) {
                            plan.delete(here, &after, on_conflict);
                        }
                    }
                    HistoryOp::Batch => plan.refuse(Refusal::NoVersions),
                }
                if plan.refused.is_some() {
                    break;
                }
            }
            db.carry_out(tx, plan, journal_id, NoChange::Note(marker.map(Box::new)))
        })
    }

    /// Przywraca wersję QSO z wiersza `seq`: sprzed zmiany albo po niej. Rekord, który jest w
    /// dzienniku, zachowuje potwierdzenia i oznaczenia wysyłki; usunięty wraca z tym samym `id`.
    pub fn restore_version(
        &self,
        journal_id: &str,
        seq: i64,
        after: bool,
    ) -> Result<ChangeOutcome> {
        self.with_origin(ChangeOrigin::Version(seq), |db| {
            let tx = db.write_tx()?;
            let row = db.history_row(seq)?;
            let version = row.and_then(|row| if after { row.after } else { row.before });
            let Some(version) = version else {
                return Ok(ChangeOutcome::Refused(Refusal::NoVersions));
            };
            let mut plan = Plan::default();
            match db.snapshot_qso(version.id.unwrap_or_default())? {
                Some(current) if journal_of(&current) == journal_id => {
                    let mut changes = diff(&current, &version);
                    changes.retain(|c| !is_confirmation_field(&c.field));
                    plan.change(current, &changes, OnConflict::Overwrite, &|_, _| Ok(()));
                }
                Some(_) => plan.refuse(Refusal::Missing),
                None => db.plan_insert(&mut plan, *version)?,
            }
            db.carry_out(tx, plan, journal_id, NoChange::Skip)
        })
    }

    /// Usuwa QSO jako działanie operatora; `None`, gdy żadnego z nich nie ma w dzienniku.
    pub fn delete_records(&self, journal_id: &str, ids: &[i64]) -> Result<Option<ActionDone>> {
        self.delete_records_keeping(journal_id, ids)
            .map(|gone| gone.done)
    }

    /// Jak [`Self::delete_records`]. Dużego usunięcia historia nie zapisuje wersjami, więc wynik
    /// ma wtedy pełne kopie QSO z chwili usunięcia.
    pub fn delete_records_keeping(&self, journal_id: &str, ids: &[i64]) -> Result<Removed> {
        self.with_origin(ChangeOrigin::Delete, |db| {
            db.delete_rows(ids, Some(journal_id), ids.len() > BATCH_DELTA_LIMIT)
        })
    }

    /// Cofa usunięcie zapisane bez pełnych wersji: `records` to kopie, które ma program od czasu
    /// usunięcia. Gdy część z nich jest już w dzienniku, odmawia ([`Refusal::SomeInLog`]), chyba
    /// że operator chce tylko pozostałych (`rest_only`). Zwraca też `id` QSO, które wróciły.
    /// Ponawia je [`Self::repeat_large_delete`].
    pub fn undo_large_delete(
        &self,
        journal_id: &str,
        target: i64,
        mut records: Vec<QsoRecord>,
        rest_only: bool,
    ) -> Result<(ChangeOutcome, Vec<i64>)> {
        let refused = |refusal| Ok((ChangeOutcome::Refused(refusal), Vec::new()));
        if !self.has_journal(journal_id)? {
            return refused(Refusal::NoJournal);
        }
        let total = records.len();
        let mut missing = Vec::with_capacity(total);
        for qso in &records {
            missing.push(!self.is_in_log(journal_id, qso)?);
        }
        let count = missing.iter().filter(|missing| !**missing).count();
        if count > 0 && (count == total || !rest_only) {
            return refused(Refusal::SomeInLog { count, total });
        }
        let mut missing = missing.into_iter();
        records.retain(|_| missing.next().unwrap_or_default());
        let restored = self.with_origin(ChangeOrigin::Undo(target), |db| {
            let tx = db.write_tx()?;
            let (ids, done) = db.restore_rows(journal_id, &records)?;
            db.requeue_deleted(Deleted::Large(target), &ids.iter().copied().collect())?;
            tx.commit()?;
            Ok((ids, done))
        });
        match restored {
            Ok((ids, done)) => Ok((
                done.map_or(ChangeOutcome::Unchanged, ChangeOutcome::Done),
                ids,
            )),
            // Zapis innego programu między sprawdzeniem a transakcją.
            Err(e) if super::is_identity_conflict(&e) => {
                let callsign = records.first().map(call_of).unwrap_or_default();
                refused(Refusal::AlreadyInLog { callsign })
            }
            Err(e) => Err(e),
        }
    }

    /// Ponawia usunięcie cofnięte przez [`Self::undo_large_delete`]: usuwa `ids`, które wtedy
    /// wróciły. Zwraca ich stan sprzed usunięcia, bo historia go nie zapisze.
    pub fn repeat_large_delete(
        &self,
        journal_id: &str,
        target: i64,
        ids: &[i64],
    ) -> Result<(ChangeOutcome, Vec<QsoRecord>)> {
        let gone = self.with_origin(ChangeOrigin::Redo(target), |db| {
            db.delete_rows(ids, Some(journal_id), true)
        })?;
        Ok((
            gone.done
                .map_or(ChangeOutcome::Unchanged, ChangeOutcome::Done),
            gone.copies,
        ))
    }

    /// Strona historii: `limit` działań od `before_seq` w dół (`i64::MAX` = najnowsze).
    pub fn history_page(
        &self,
        filter: &HistoryFilter,
        before_seq: i64,
        limit: usize,
    ) -> Result<HistoryPage> {
        let call: String = filter.call.trim().to_uppercase();
        let call: String = call
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect();
        let pattern = (!call.is_empty()).then(|| format!("%\"callsign\":\"{call}%"));
        // Historia QSO jest po `id`, także z czasu, gdy było w innym dzienniku.
        let scope = if filter.qso_id.is_some() {
            "qso_id = ?2"
        } else {
            "journal_id = ?1 AND ?2 IS NULL"
        };
        let sql = format!(
            "SELECT {RAW_COLUMNS} FROM qso_history WHERE {scope} AND ?1 IS NOT NULL AND seq < ?3 \
             AND (?4 IS NULL OR before_json LIKE ?4 OR after_json LIKE ?4) ORDER BY seq DESC"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(params![
            filter.journal_id,
            filter.qso_id,
            before_seq,
            pattern
        ])?;
        let mut page = HistoryPage::default();
        let mut last_seq = before_seq;
        while let Some(row) = rows.next()? {
            let action_id: i64 = row.get(1)?;
            let known = page.actions.last().map(|action| action.action_id);
            if known != Some(action_id) {
                if page.actions.len() >= limit {
                    page.older_from = Some(last_seq);
                    break;
                }
                page.actions.push(HistoryAction {
                    action_id,
                    origin: ChangeOrigin::parse(&row.get::<_, String>(4)?),
                    at_utc: row.get(5)?,
                    total: 0,
                    rows: Vec::new(),
                });
            }
            last_seq = row.get(0)?;
            if let Some(action) = page.actions.last_mut() {
                action.total += 1;
                if action.rows.len() < HistoryAction::SHOWN_ROWS {
                    action.rows.push(RawRow::read(row)?.parsed());
                }
            }
        }
        Ok(page)
    }

    pub(crate) fn has_journal(&self, journal_id: &str) -> Result<bool> {
        self.conn
            .prepare_cached("SELECT 1 FROM journals WHERE id = ?1")?
            .exists(params![journal_id])
    }

    /// Czy usunięte QSO już wróciło: jest rekord o tym `id` (baza nie nadaje ich ponownie) albo
    /// takie samo QSO w dzienniku.
    fn is_in_log(&self, journal_id: &str, qso: &QsoRecord) -> Result<bool> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM qso_records WHERE id = ?1 OR (journal_id = ?2 AND identity_key = ?3)",
            )?
            .exists(params![
                qso.id,
                journal_id,
                qso.identity().canonical_key()
            ])
    }

    /// Dopisuje do planu powrót usuniętego QSO, o ile jest gdzie wrócić.
    fn plan_insert(&self, plan: &mut Plan, qso: QsoRecord) -> Result<()> {
        if !self.has_journal(journal_of(&qso))? {
            plan.refuse(Refusal::NoJournal);
            return Ok(());
        }
        if self.is_in_log(journal_of(&qso), &qso)? {
            plan.refuse(Refusal::AlreadyInLog {
                callsign: call_of(&qso),
            });
        } else {
            plan.steps.push(Step::Insert(Box::new(qso)));
        }
        Ok(())
    }

    /// Wykonuje plan w otwartej transakcji.
    fn carry_out(
        &self,
        tx: WriteTx<'_>,
        plan: Plan,
        journal_id: &str,
        no_change: NoChange,
    ) -> Result<ChangeOutcome> {
        if let Some(refused) = plan.refused {
            return Ok(ChangeOutcome::Refused(refused));
        }
        if !plan.conflicts.is_empty() {
            return Ok(ChangeOutcome::Conflicts(plan.conflicts));
        }
        let mut steps = plan.steps;
        let mut set = self.begin_changeset(&tx)?;
        if steps.is_empty() {
            match no_change {
                NoChange::Skip => return Ok(ChangeOutcome::Unchanged),
                NoChange::Note(Some(qso)) => steps.push(Step::Update {
                    before: qso.clone(),
                    after: qso,
                }),
                NoChange::Note(None) => return self.record_empty_action(tx, set, journal_id),
            }
        }
        for step in steps {
            let callsign = match &step {
                Step::Update { after: qso, .. } | Step::Insert(qso) | Step::Delete(qso) => {
                    call_of(qso)
                }
            };
            match self.write_step(&tx, &mut set, step) {
                Ok(()) => {}
                // Transakcja wycofuje się przy wyjściu.
                Err(e) if super::is_identity_conflict(&e) => {
                    return Ok(ChangeOutcome::Refused(Refusal::AlreadyInLog { callsign }));
                }
                Err(e) => return Err(e),
            }
        }
        let own = tx.commit()?;
        let Some(done) = set.done(true) else {
            return Ok(ChangeOutcome::Unchanged);
        };
        let single = done.changes.len() == 1;
        self.publish_delta(own, set.into_delta((!single).then_some(BatchKind::Edit)));
        Ok(ChangeOutcome::Done(done))
    }

    /// Wpis o cofnięciu działania, po którym nie ma już żadnego rekordu.
    pub(super) fn record_empty_action(
        &self,
        tx: WriteTx<'_>,
        mut set: Changeset,
        journal_id: &str,
    ) -> Result<ChangeOutcome> {
        set.batch_row(&tx, BatchKind::Edit, journal_id, &[])?;
        let own = tx.commit()?;
        let done = set.done(false);
        self.publish_delta(
            own,
            Some(QsoDelta::JournalReset {
                seq: set.last_seq(),
                journal_ids: vec![journal_id.to_string()],
            }),
        );
        Ok(done.map_or(ChangeOutcome::Unchanged, ChangeOutcome::Done))
    }

    pub(super) fn write_step(
        &self,
        tx: &WriteTx<'_>,
        set: &mut Changeset,
        step: Step,
    ) -> Result<()> {
        match step {
            Step::Update { before, after } => {
                let id = before.id.unwrap_or_default();
                super::qso_store::overwrite_row(tx, id, &after)?;
                let after = self.snapshot_qso(id)?.map_or(after, Box::new);
                // Znacznik wysyłki nie jest zmianą operatora, więc nie trafia do historii.
                self.note_change_after_upload(&before, &after)?;
                set.record(tx, QsoChange::Updated { before, after })
            }
            Step::Insert(qso) => {
                let id = insert_row(tx, &qso, qso.id)?;
                self.requeue_deleted(Deleted::Qso(id), &HashSet::from([id]))?;
                set.record(tx, QsoChange::Inserted(Box::new(stored_record(&qso, id))))
            }
            Step::Delete(qso) => {
                let id = qso.id.unwrap_or_default();
                let queued = self.queued_uploads(id)?;
                if !queued.is_empty() {
                    set.queued.insert(id, queued);
                }
                tx.prepare_cached("DELETE FROM qso_records WHERE id = ?1")?
                    .execute(params![qso.id])?;
                set.record(tx, QsoChange::Deleted(qso))
            }
        }
    }
}

impl Plan {
    fn refuse(&mut self, refusal: Refusal) {
        self.refused.get_or_insert(refusal);
    }

    fn change(
        &mut self,
        current: QsoRecord,
        changes: &[FieldChange],
        on_conflict: OnConflict,
        finish: &dyn Fn(&QsoRecord, &mut QsoRecord) -> std::result::Result<(), QsoIssue>,
    ) {
        let Ok(merged) = merge(&current, changes, on_conflict) else {
            self.refuse(Refusal::NoVersions);
            return;
        };
        if !merged.conflicts.is_empty() {
            self.conflicts.push(RecordConflict {
                id: current.id.unwrap_or_default(),
                callsign: call_of(&current),
                fields: merged.conflicts,
            });
            return;
        }
        if merged.applied == 0 {
            return;
        }
        let mut after = merged.record;
        if let Err(issue) = finish(&current, &mut after) {
            self.refuse(Refusal::Invalid {
                callsign: call_of(&current),
                issue,
            });
        } else if !diff(&current, &after).is_empty() {
            self.steps.push(Step::Update {
                before: Box::new(current),
                after: Box::new(after),
            });
        }
    }

    /// Ponowne usunięcie. Zmiana zrobiona po cofnięciu jest powodem do pytania, poza
    /// potwierdzeniami, które i tak zostają w historii razem z całym rekordem.
    fn delete(&mut self, current: QsoRecord, known: &QsoRecord, on_conflict: OnConflict) {
        let mut changed = diff(known, &current);
        changed.retain(|c| !is_confirmation_field(&c.field));
        match on_conflict {
            OnConflict::Ask if !changed.is_empty() => self.conflicts.push(RecordConflict {
                id: current.id.unwrap_or_default(),
                callsign: call_of(&current),
                fields: changed
                    .into_iter()
                    .map(|change| FieldConflict {
                        field: change.field,
                        base: change.before,
                        wanted: serde_json::Value::Null,
                        current: change.after,
                    })
                    .collect(),
            }),
            OnConflict::Keep if !changed.is_empty() => {}
            _ => self.steps.push(Step::Delete(Box::new(current))),
        }
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
