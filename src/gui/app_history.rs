// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zmiany dziennika zlecone przez operatora: edycja, usunięcie, cofnięcie, ponowienie i
//! przywrócenie wersji (`v1.6.0` #2, `2B`). Klatka czyta tylko gotowe wyniki; bazę czytają
//! osobne wątki.

use super::*;
use crate::core::database::delta::BATCH_DELTA_LIMIT;
use crate::core::database::history::{
    ActionDone, ActionKind, ActionSummary, ChangeOutcome, HistoryFilter, HistoryPage, HistoryRow,
    Refusal, StackEntry,
};
use crate::core::database::{ChangeOrigin, DbError, LogDatabase, QsoChange};
use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::ingest::IngestError;
use crate::core::qso_change::{OnConflict, value_text};
use crate::gui::app::app_log_grid::ChangeResult;
use crate::gui::state::history::{
    HistoryEntry, HistoryLine, HistoryRequest, HistoryView, LARGE_DELETE_COPIES, LoadedStack,
    LogChange, PendingChange, ReadError,
};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::mpsc::{TryRecvError, sync_channel};
use std::time::{Duration, Instant};

/// Działania na stronie okna historii.
pub(crate) const HISTORY_PAGE_ACTIONS: usize = 25;
/// Przerwa po nieudanym odczycie stosu.
const RETRY: Duration = Duration::from_secs(5);

/// Stos dziennika bez działań, których nie da się odwrócić: duże usunięcie bez kopii w pamięci.
fn read_stack(
    db: &LogDatabase,
    journal: &str,
    copies: &HashSet<i64>,
) -> Result<LoadedStack, DbError> {
    let mut stack = db.history_stack(journal)?;
    let usable = |entry: &StackEntry| entry.detailed || copies.contains(&entry.target);
    stack.undo.retain(usable);
    stack.redo.retain(usable);
    let describe = |entry: Option<&StackEntry>, undo| match entry {
        Some(entry) => db.describe_action(*entry, undo),
        None => Ok(None),
    };
    Ok(LoadedStack {
        undo: describe(stack.undo.last(), true)?,
        redo: describe(stack.redo.last(), false)?,
        stack,
    })
}

/// Wiersze okna historii: porównanie wersji jest tu, a nie w klatce.
fn history_view(page: HistoryPage) -> HistoryView {
    let line = |row: HistoryRow| HistoryLine {
        seq: row.seq,
        qso_id: row.qso_id,
        op: row.op,
        callsign: row.qso().map(|q| q.callsign.clone()).unwrap_or_default(),
        qso_time: row
            .qso()
            .map(|q| format!("{} {}", q.qso_date, q.time_on))
            .unwrap_or_default(),
        changes: row.changes(),
        has_before: row.before.is_some(),
        has_after: row.after.is_some(),
        batch_count: row.batch_count,
    };
    let time = |at_utc| {
        jiff::Timestamp::from_second(at_utc)
            .map(|at| at.strftime("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default()
    };
    HistoryView {
        entries: page
            .actions
            .into_iter()
            .map(|action| HistoryEntry {
                time: time(action.at_utc),
                origin: action.origin,
                total: action.total,
                lines: action.rows.into_iter().map(line).collect(),
            })
            .collect(),
        older_from: page.older_from,
    }
}

/// Nazwa pola QSO w języku programu; pola bez własnej nazwy mają nazwę z ADIF.
#[must_use]
pub fn field_name(field: &str, lang: Language) -> String {
    let known = match field {
        "callsign" => key::QSO_CALLSIGN,
        "band" => key::QSO_BAND,
        "mode" => key::QSO_MODE,
        "freq" => key::QSO_FREQ,
        "qso_date" => key::QSO_DATE,
        "time_on" => key::QSO_TIME,
        "rst_sent" => key::QSO_RST_SENT,
        "rst_rcvd" => key::QSO_RST_RCVD,
        "name" => key::QSO_NAME,
        "gridsquare" => key::QSO_LOCATOR,
        "qth" => key::QSO_QTH,
        "comment" => key::QSO_COMMENT,
        "country" => key::GEO_COUNTRY,
        "cqz" => key::GEO_CQ_ZONE,
        "iota" => key::QSO_IOTA,
        other => return other.trim_start_matches('+').to_uppercase(),
    };
    crate::gui::a11y::clean_name(tr(known, lang)).to_string()
}

/// Wartość pola do pokazania; brak wartości jest nazwany, a długi tekst skrócony.
#[must_use]
pub fn shown_value(value: &serde_json::Value, lang: Language) -> String {
    const LONGEST: usize = 40;
    let text = value_text(value);
    if text.trim().is_empty() {
        return tr(key::HISTORY_NO_VALUE, lang).to_string();
    }
    if text.chars().count() > LONGEST {
        let start: String = text.chars().take(LONGEST).collect();
        return format!("{start}…");
    }
    text
}

/// Co cofnie albo ponowi działanie, np. „edycja SP6ABC, 20m → 40m”.
#[must_use]
pub fn action_text(summary: &ActionSummary, lang: Language) -> String {
    let what = match (summary.kind, summary.count) {
        (ActionKind::Edit, 1) => key::HISTORY_WHAT_EDIT,
        (ActionKind::Edit, _) => key::HISTORY_WHAT_EDITS,
        (ActionKind::Delete, 1) => key::HISTORY_WHAT_DELETE,
        (ActionKind::Delete, _) => key::HISTORY_WHAT_DELETES,
        (ActionKind::Restore, 1) => key::HISTORY_WHAT_RESTORE,
        (ActionKind::Restore, _) => key::HISTORY_WHAT_RESTORES,
    };
    let what = if summary.count == 1 {
        Msg::new(what).arg("call", &summary.callsign)
    } else {
        Msg::new(what).arg("count", summary.count)
    };
    let mut text = what.text(lang);
    let Some(change) = summary.changes.first() else {
        return text;
    };
    if summary.kind == ActionKind::Edit {
        text.push_str(", ");
        // Pasmo, emisję i znak widać po samych wartościach.
        if !["callsign", "band", "mode"].contains(&change.field.as_str()) {
            text.push_str(&field_name(&change.field, lang));
            text.push(' ');
        }
        // Przy wielu QSO wartość „przed” bywa różna, więc jest tylko nowa.
        if summary.count == 1 {
            text.push_str(&shown_value(&change.before, lang));
            text.push(' ');
        }
        text.push_str("→ ");
        text.push_str(&shown_value(&change.after, lang));
        if summary.changes.len() > 1 {
            let _ = write!(text, " (+{})", summary.changes.len() - 1);
        }
    }
    text
}

/// Tekst polecenia cofania albo ponawiania z dokładnym opisem działania.
#[must_use]
pub fn reverse_label(app: &SpLogApp, undo: bool) -> String {
    let lang = app.gui.appearance.language;
    let history = &app.log_view.history;
    let (label, hint) = if undo {
        (key::LOG_UNDO, history.undo_hint())
    } else {
        (key::LOG_REDO, history.redo_hint())
    };
    match hint {
        Some(summary) => format!("{}: {}", tr(label, lang), action_text(summary, lang)),
        None => tr(label, lang).to_string(),
    }
}

fn refusal_message(refusal: &Refusal, lang: Language) -> Msg {
    match refusal {
        Refusal::Missing => Msg::new(key::HISTORY_REFUSED_MISSING),
        Refusal::AlreadyInLog { callsign } => {
            Msg::new(key::HISTORY_REFUSED_IN_LOG).arg("call", callsign)
        }
        Refusal::NoJournal => Msg::new(key::HISTORY_REFUSED_NO_JOURNAL),
        Refusal::NoVersions => Msg::new(key::HISTORY_REFUSED_NO_VERSIONS),
        Refusal::TooMany { limit } => Msg::new(key::HISTORY_REFUSED_TOO_MANY).arg("limit", limit),
        Refusal::Invalid { issue, .. } => {
            Msg::new(key::MSG_QSO_CHANGES_NOT_SAVED).arg("reason", issue.msg().text(lang))
        }
    }
}

impl SpLogApp {
    /// Odbiera w klatce wyniki wątków historii i zleca brakujące odczyty.
    pub(crate) fn poll_history(&mut self) {
        self.poll_history_stack();
        self.poll_history_window();
    }

    fn poll_history_stack(&mut self) {
        let history = &mut self.log_view.history;
        if history.loaded.is_some() {
            return;
        }
        let received = match history
            .pending
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv)
        {
            Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(received)) => received,
            Some(Err(TryRecvError::Disconnected)) => Err(ReadError::Stopped),
            None => {
                if history.retry_at.is_none_or(|at| at <= Instant::now()) {
                    self.start_history_stack();
                }
                return;
            }
        };
        history.pending = None;
        match received {
            Ok(loaded) => history.loaded = Some(loaded),
            Err(e) => {
                log::warn!("undo history: {e}");
                history.retry_at = Some(Instant::now() + RETRY);
            }
        }
    }

    /// Liczy stos w tle: po starcie, zmianie dziennika i podmianie bazy.
    fn start_history_stack(&mut self) {
        let (journal, db) = (self.active_journal.id.clone(), self.services.db.clone());
        let copies = self.copied_deletes();
        let (sender, receiver) = sync_channel(1);
        let wake = self.repaint_waker();
        let spawned = std::thread::Builder::new()
            .name("undo-history".to_string())
            .spawn(move || {
                let read = db.read_blocking(move |db| Ok(read_stack(db, &journal, &copies)));
                let read = read.and_then(|stack| stack).map_err(ReadError::Db);
                if sender.send(read).is_ok() {
                    wake();
                }
            });
        let history = &mut self.log_view.history;
        match spawned {
            Ok(_) => history.pending = Some(receiver),
            Err(e) => {
                log::warn!("undo history: {e}");
                history.retry_at = Some(Instant::now() + RETRY);
            }
        }
    }

    fn copied_deletes(&self) -> HashSet<i64> {
        let copies = &self.log_view.history.copies;
        copies.iter().map(|(target, _)| *target).collect()
    }

    /// Czyta stos od nowa na polecenie operatora (cofnięcie, zapis), nie w klatce.
    fn read_history_stack(&mut self) -> bool {
        let journal = self.active_journal.id.clone();
        let copies = self.copied_deletes();
        let read = self
            .services
            .db
            .read_blocking(move |db| Ok(read_stack(db, &journal, &copies)));
        let history = &mut self.log_view.history;
        history.pending = None;
        match read.and_then(|stack| stack) {
            Ok(loaded) => history.loaded = Some(loaded),
            Err(e) => {
                history.loaded = None;
                self.report_error(
                    Msg::new(key::HISTORY_READ_ERROR)
                        .arg("err", e)
                        .text(self.gui.appearance.language),
                );
                return false;
            }
        }
        true
    }

    /// Dopisuje wykonane działanie do stosu; `copies` to QSO z usunięcia bez wersji w historii.
    fn note_action(&mut self, done: &ActionDone, copies: Option<Vec<QsoRecord>>) {
        let history = &mut self.log_view.history;
        if let Some(copies) = copies {
            if history.copies.len() >= LARGE_DELETE_COPIES {
                history.copies.pop_front();
            }
            history.copies.push_back((done.span.action_id, copies));
        }
        let Some(loaded) = history.loaded.as_mut() else {
            self.read_history_stack();
            return;
        };
        loaded.stack.note(done.origin, done.span, done.detailed);
        self.refresh_history_hints();
    }

    /// Opisuje najbliższe cofnięcie i ponowienie (dwa odczyty po kluczu).
    fn refresh_history_hints(&mut self) {
        let copied = self.copied_deletes();
        let history = &mut self.log_view.history;
        let Some(loaded) = history.loaded.as_mut() else {
            return;
        };
        let usable = |entry: &StackEntry| entry.detailed || copied.contains(&entry.target);
        loaded.stack.undo.retain(usable);
        loaded.stack.redo.retain(usable);
        let (undo, redo) = (
            loaded.stack.undo.last().copied(),
            loaded.stack.redo.last().copied(),
        );
        let used: HashSet<i64> = [&loaded.stack.undo, &loaded.stack.redo]
            .into_iter()
            .flatten()
            .map(|entry| entry.target)
            .collect();
        history.copies.retain(|(target, _)| used.contains(target));
        let described = self.services.db.read_blocking(move |db| {
            let describe = |entry: Option<StackEntry>, undo| match entry {
                Some(entry) => db.describe_action(entry, undo),
                None => Ok(None),
            };
            Ok((describe(undo, true)?, describe(redo, false)?))
        });
        if let Some(loaded) = self.log_view.history.loaded.as_mut() {
            (loaded.undo, loaded.redo) = described
                .inspect_err(|e| log::warn!("undo history: {e}"))
                .unwrap_or_default();
        }
    }

    /// Cofa ostatnie działanie operatora w aktywnym dzienniku, także sprzed zamknięcia programu.
    pub fn perform_undo(&mut self) {
        self.reverse_last(true);
    }

    /// Ponawia ostatnio cofnięte działanie.
    pub fn perform_redo(&mut self) {
        self.reverse_last(false);
    }

    fn reverse_last(&mut self, undo: bool) {
        if self.log_view.history.loaded.is_none() && !self.read_history_stack() {
            return;
        }
        let loaded = self.log_view.history.loaded.as_ref();
        let last = loaded.and_then(|loaded| {
            let entries = if undo {
                &loaded.stack.undo
            } else {
                &loaded.stack.redo
            };
            entries.last().copied()
        });
        let Some(entry) = last else {
            self.say(Msg::new(if undo {
                key::HISTORY_NOTHING_TO_UNDO
            } else {
                key::HISTORY_NOTHING_TO_REDO
            }));
            return;
        };
        self.run_change(LogChange::Reverse { entry, undo }, OnConflict::Ask);
    }

    /// Wykonuje zmianę dziennika. `true`, gdy dziennik ma już jej wynik; `false` po odmowie,
    /// błędzie albo gdy trzeba zapytać o pola zmienione w międzyczasie.
    pub(crate) fn run_change(&mut self, change: LogChange, on_conflict: OnConflict) -> bool {
        match self.try_change(change, on_conflict) {
            ChangeResult::Saved => true,
            ChangeResult::Asked => false,
            ChangeResult::Failed(text) => {
                self.report_error(text);
                false
            }
        }
    }

    /// Jak [`Self::run_change`], ale powód niepowodzenia oddaje wywołującemu.
    pub(crate) fn try_change(
        &mut self,
        change: LogChange,
        on_conflict: OnConflict,
    ) -> ChangeResult {
        let journal = self.active_journal.id.clone();
        let ingestor = &self.services.ingestor;
        let outcome = match &change {
            LogChange::Edit { records, origin } => {
                ingestor.edit_records(&journal, records.clone(), on_conflict, *origin)
            }
            LogChange::Reverse { entry, undo } if entry.detailed => {
                ingestor.reverse_action(&journal, *entry, *undo, on_conflict)
            }
            LogChange::Reverse { entry, undo } => self.reverse_large_delete(*entry, *undo),
            LogChange::Version { seq, after } => ingestor.restore_version(&journal, *seq, *after),
        };
        let lang = self.gui.appearance.language;
        match outcome {
            Ok(ChangeOutcome::Done(done)) => {
                self.finish_change(&change, &done);
                ChangeResult::Saved
            }
            Ok(ChangeOutcome::Unchanged) => {
                self.say(Msg::new(key::HISTORY_UNCHANGED));
                ChangeResult::Saved
            }
            Ok(ChangeOutcome::Conflicts(conflicts)) => {
                self.log_view.history.conflict = Some(PendingChange { change, conflicts });
                ChangeResult::Asked
            }
            Ok(ChangeOutcome::Refused(refusal)) => {
                let mut text = refusal_message(&refusal, lang).text(lang);
                if let LogChange::Reverse { entry, undo } = change {
                    self.skip_action(entry, undo);
                    text = format!("{text} {}", tr(key::HISTORY_SKIPPED, lang));
                }
                ChangeResult::Failed(text)
            }
            Err(e) => ChangeResult::Failed(
                Msg::new(key::MSG_QSO_CHANGES_NOT_SAVED)
                    .arg("reason", e.msg().text(lang))
                    .text(lang),
            ),
        }
    }

    /// Działanie, którego nie da się odwrócić, nie zasłania wcześniejszych.
    fn skip_action(&mut self, entry: StackEntry, undo: bool) {
        if let Some(loaded) = self.log_view.history.loaded.as_mut() {
            let entries = if undo {
                &mut loaded.stack.undo
            } else {
                &mut loaded.stack.redo
            };
            entries.retain(|known| known.target != entry.target);
            self.refresh_history_hints();
        }
    }

    fn reverse_large_delete(
        &self,
        entry: StackEntry,
        undo: bool,
    ) -> Result<ChangeOutcome, IngestError> {
        let copies = &self.log_view.history.copies;
        let Some((_, records)) = copies.iter().find(|(target, _)| *target == entry.target) else {
            return Ok(ChangeOutcome::Refused(Refusal::NoVersions));
        };
        let (journal, target) = (self.active_journal.id.clone(), entry.target);
        let db = &self.services.db;
        let outcome = if undo {
            let records = records.clone();
            db.write_blocking(move |db| db.undo_large_delete(&journal, target, &records))
        } else {
            let ids: Vec<i64> = records.iter().filter_map(|qso| qso.id).collect();
            db.write_blocking(move |db| db.repeat_large_delete(&journal, target, &ids))
        };
        outcome.map_err(IngestError::Storage)
    }

    /// Widok, zdarzenia, stos i komunikat po wykonanej zmianie.
    fn finish_change(&mut self, change: &LogChange, done: &ActionDone) {
        let lang = self.gui.appearance.language;
        let message = match change {
            LogChange::Edit { .. } if done.changes.len() == 1 => {
                let call = done.changes[0].after().map(|qso| qso.callsign.clone());
                Msg::new(key::MSG_QSO_UPDATED_CALL).arg("call", call.unwrap_or_default())
            }
            LogChange::Edit { .. } => {
                Msg::new(key::HISTORY_EDITED_MANY).arg("count", done.changes.len())
            }
            LogChange::Reverse { undo, .. } => self.reversed_message(*undo),
            LogChange::Version { .. } => {
                let call = done.changes.first().and_then(QsoChange::after);
                let call = call.map(|qso| qso.callsign.clone()).unwrap_or_default();
                Msg::new(key::HISTORY_VERSION_RESTORED).arg("call", call)
            }
        };
        let mut ids: Vec<i64> = done.changes.iter().filter_map(QsoChange::id).collect();
        if let LogChange::Reverse { entry, .. } = change
            && !done.detailed
        {
            let copies = self.log_view.history.copies.iter();
            let mut copies = copies.filter(|(target, _)| *target == entry.target);
            ids = copies
                .next()
                .map(|(_, records)| records.iter().filter_map(|qso| qso.id).collect())
                .unwrap_or_default();
        }
        let after: Vec<QsoRecord> = done
            .changes
            .iter()
            .filter_map(|change| change.after().cloned())
            .collect();
        for change in &done.changes {
            if let (None, Some(id)) = (change.after(), change.id()) {
                self.log_view.selected_qso_ids.remove(&id);
            }
        }
        self.apply_own_mutation(&ids, &after);
        // MED-08: `QsoLogged` dopiero po nowym stanie widoku i dyplomów.
        for change in &done.changes {
            if let QsoChange::Updated { after, .. } = change {
                self.defer_qso_updated_event(after);
            }
        }
        self.note_action(done, None);
        self.gui.chrome.status_message = Some(message.text(lang));
        if !matches!(change, LogChange::Edit { .. }) {
            self.say(message);
        }
    }

    /// Co zostało cofnięte albo ponowione; opis pochodzi z podpowiedzi sprzed działania.
    fn reversed_message(&self, undo: bool) -> Msg {
        let history = &self.log_view.history;
        let hint = if undo {
            history.undo_hint()
        } else {
            history.redo_hint()
        };
        let Some(summary) = hint else {
            return Msg::new(if undo { key::LOG_UNDO } else { key::LOG_REDO });
        };
        match (summary.kind, undo, summary.count) {
            (ActionKind::Delete, true, 1) => {
                Msg::new(key::MSG_QSO_RESTORED_CALL).arg("call", &summary.callsign)
            }
            (ActionKind::Delete, true, count) => {
                Msg::new(key::MSG_QSO_RESTORED_MULTIPLE).arg("count", count)
            }
            (ActionKind::Delete, false, 1) => {
                Msg::new(key::MSG_QSO_REDO_DELETED_CALL).arg("call", &summary.callsign)
            }
            (ActionKind::Delete, false, count) => {
                Msg::new(key::MSG_QSO_DELETED_MULTIPLE).arg("count", count)
            }
            (_, undo, _) => Msg::new(if undo {
                key::HISTORY_UNDONE
            } else {
                key::HISTORY_REDONE
            })
            .arg("what", action_text(summary, self.gui.appearance.language)),
        }
    }

    /// Usuwa QSO aktywnego dziennika jako jedno działanie do cofnięcia. Zwraca liczbę usuniętych.
    /// Dużego usunięcia historia nie zapisuje wersjami, więc najpierw powstaje kopia; bez niej nic
    /// nie jest usuwane (`F-MED-11`).
    pub(crate) fn delete_qsos(&mut self, ids: &[i64]) -> Result<usize, DbError> {
        let journal = self.active_journal.id.clone();
        let copies = if ids.len() > BATCH_DELTA_LIMIT {
            let (journal, wanted) = (journal.clone(), ids.to_vec());
            let read = self
                .services
                .db
                .read_blocking(move |db| db.qsos_with_extras_by_ids(&journal, &wanted))?;
            Some(read)
        } else {
            None
        };
        let doomed = ids.to_vec();
        let done = self
            .services
            .db
            .write_blocking(move |db| db.delete_records(&journal, &doomed))?;
        let Some(done) = done else {
            return Ok(0);
        };
        let count = copies.as_ref().map_or(done.changes.len(), Vec::len);
        let gone: HashSet<i64> = ids.iter().copied().collect();
        self.log_view
            .selected_qso_ids
            .retain(|id| !gone.contains(id));
        self.apply_own_mutation(ids, &[]);
        self.note_action(&done, copies);
        Ok(count)
    }

    /// Otwiera edycję QSO z aktywnego dziennika ze świeżym, pełnym rekordem.
    pub(crate) fn open_qso_editor(&mut self, id: i64) {
        match self.read_qso(id) {
            Ok(Some(qso)) => self.log_view.open_editor(qso),
            Ok(None) => self.report_edit_error(id, "not found"),
            Err(e) => self.report_edit_error(id, &e.to_string()),
        }
    }

    fn read_qso(&self, id: i64) -> Result<Option<QsoRecord>, DbError> {
        let journal = self.active_journal.id.clone();
        self.services
            .db
            .read_blocking(move |db| db.get_qso_by_id_scoped(id, &journal))
    }

    fn report_edit_error(&mut self, id: i64, err: &str) {
        self.report_error(
            Msg::new(key::MSG_QSO_UPDATE_ERROR_ID)
                .arg("id", id)
                .arg("err", err)
                .text(self.gui.appearance.language),
        );
    }

    /// Zapisuje z okna edycji tylko pola zmienione przez operatora. Okno zostaje otwarte po
    /// błędzie i na czas pytania o pola, które zmieniły się w międzyczasie.
    pub fn save_edited_qso(&mut self) {
        let Some(mut qso) = self.log_view.editing_qso.clone() else {
            return;
        };
        let Some(id) = qso.id else {
            return;
        };
        let texts = self.log_view.editing_text.as_ref();
        if let Some(Err(issue)) = texts.map(|texts| texts.write(&mut qso)) {
            let lang = self.gui.appearance.language;
            self.report_error(
                Msg::new(key::MSG_QSO_CHANGES_NOT_SAVED)
                    .arg("reason", issue.msg().text(lang))
                    .text(lang),
            );
            return;
        }
        let known = self.log_view.editing_base.clone();
        let base = match known.filter(|base| base.id == Some(id)) {
            Some(base) => base,
            None => match self.read_qso(id) {
                Ok(Some(base)) => {
                    // Rekord bez wersji wyjściowej (np. wiersz tabeli) nie wie o polach
                    // dodatkowych, więc ich brak nie jest ich usunięciem.
                    if qso.extra_fields.is_empty() {
                        qso.extra_fields.clone_from(&base.extra_fields);
                    }
                    base
                }
                Ok(None) => return self.report_edit_error(id, "not found"),
                Err(e) => return self.report_edit_error(id, &e.to_string()),
            },
        };
        let change = LogChange::Edit {
            records: vec![crate::core::database::history::RecordChange {
                id,
                changes: crate::core::qso_change::diff(&base, &qso),
            }],
            origin: ChangeOrigin::Edit,
        };
        if self.run_change(change, OnConflict::Ask) {
            self.finish_editing();
        }
    }

    /// Zamyka okno edycji po zapisie i pokazuje ostrzeżenia o zapisanym QSO.
    fn finish_editing(&mut self) {
        let lang = self.gui.appearance.language;
        let warnings = self.log_view.editing_qso.as_ref().map(QsoRecord::warnings);
        self.log_view.close_editor();
        let warnings: Vec<String> = warnings
            .unwrap_or_default()
            .iter()
            .map(|warning| warning.msg().text(lang))
            .collect();
        if !warnings.is_empty() {
            let label = tr(key::LOG_WARNINGS_LABEL, lang);
            self.report_warning(format!("{label}: {}", warnings.join("; ")));
        }
    }

    /// Odpowiedź na pytanie o konflikt; `None` porzuca zmianę, a okno edycji zostaje otwarte.
    pub(crate) fn answer_conflict(&mut self, answer: Option<OnConflict>) {
        let Some(pending) = self.log_view.history.conflict.take() else {
            return;
        };
        let Some(answer) = answer else {
            return;
        };
        let edited = match &pending.change {
            LogChange::Edit {
                origin: ChangeOrigin::Edit,
                records,
            } => records.first().map(|record| record.id),
            _ => None,
        };
        let bulk = matches!(
            &pending.change,
            LogChange::Edit {
                origin: ChangeOrigin::BulkEdit,
                ..
            }
        );
        if !self.run_change(pending.change, answer) {
            return;
        }
        let view = &mut self.log_view;
        if bulk {
            view.grid.bulk = None;
        } else if edited.is_some() && view.editing_qso.as_ref().and_then(|qso| qso.id) == edited {
            self.finish_editing();
        } else if view.grid.cell.as_ref().map(|cell| cell.id) == edited {
            view.grid.cell = None;
            view.grid.focus_requested = true;
        }
    }

    fn poll_history_window(&mut self) {
        let window = &mut self.log_view.history.window;
        if let Some(pending) = &window.pending {
            match pending.try_recv() {
                Ok(view) => {
                    window.view = Some(view);
                    window.pending = None;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => window.pending = None,
            }
        }
        if !window.is_open {
            return;
        }
        let request = HistoryRequest {
            filter: HistoryFilter {
                journal_id: self.active_journal.id.clone(),
                qso_id: window.qso.as_ref().map(|(id, _)| *id),
                call: window.call.trim().to_uppercase(),
            },
            before_seq: window.pages.last().copied().unwrap_or(i64::MAX),
            revision: self.log_view.log_revision,
        };
        if window
            .view
            .as_ref()
            .is_some_and(|(shown, _)| *shown == request)
        {
            return;
        }
        let (sender, receiver) = sync_channel(1);
        let (db, wake) = (self.services.db.clone(), self.repaint_waker());
        let failed = request.clone();
        let spawned = std::thread::Builder::new()
            .name("change-history".to_string())
            .spawn(move || {
                let (filter, before) = (request.filter.clone(), request.before_seq);
                let page = db.read_blocking(move |db| {
                    db.history_page(&filter, before, HISTORY_PAGE_ACTIONS)
                });
                let view = page.map(history_view).map_err(ReadError::Db);
                if sender.send((request, view)).is_ok() {
                    wake();
                }
            });
        let window = &mut self.log_view.history.window;
        match spawned {
            Ok(_) => window.pending = Some(receiver),
            Err(e) => window.view = Some((failed, Err(ReadError::Thread(e)))),
        }
    }
}
