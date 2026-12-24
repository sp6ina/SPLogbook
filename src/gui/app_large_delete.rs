// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Cofanie i ponawianie usunięcia ponad `BATCH_DELTA_LIMIT` QSO z kopii w pamięci programu
//! (`v1.6.0` #2, `2B.1`). Kopia jest jedyna, więc odmowa ani błąd jej nie kasują.

use super::app_history::refusal_message;
use super::*;
use crate::core::database::QsoChange;
use crate::core::database::history::{ActionDone, ChangeOutcome, Refusal};
use crate::core::i18n::{Msg, key};
use crate::core::ingest::IngestError;
use crate::gui::state::history::{LargeQuestion, LargeStep};

/// Odpowiedź na [`LargeQuestion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LargeAnswer {
    RestoreRest,
    Leave,
    Skip,
}

impl SpLogApp {
    /// Cofa albo ponawia duże usunięcie `target`. `rest_only`: operator chce tylko QSO, których
    /// nie ma w dzienniku; bez tego niepełne cofnięcie najpierw pyta.
    pub(crate) fn change_large_delete(&mut self, target: i64, step: LargeStep, rest_only: bool) {
        let Some(copy) = self.log_view.history.copy_mut(target) else {
            return;
        };
        let journal = copy.journal_id.clone();
        let db = &self.services.db;
        let result = if step == LargeStep::Redo {
            let ids: Vec<i64> = copy.moved.iter().copied().collect();
            db.write_blocking(move |db| db.repeat_large_delete(&journal, target, &ids))
                .map(|(outcome, gone)| {
                    let ids: Vec<i64> = gone.iter().filter_map(|qso| qso.id).collect();
                    (outcome, ids, gone)
                })
        } else {
            let whole = step == LargeStep::Restore;
            let wanted =
                |qso: &&QsoRecord| whole || qso.id.is_some_and(|id| copy.moved.contains(&id));
            let records: Vec<QsoRecord> = copy.records.iter().filter(wanted).cloned().collect();
            db.write_blocking(move |db| db.undo_large_delete(&journal, target, records, rest_only))
                .map(|(outcome, ids)| (outcome, ids, Vec::new()))
        };
        let lang = self.gui.appearance.language;
        let (reason, rest) = match result {
            Ok((ChangeOutcome::Done(done), ids, gone)) => {
                self.finish_large_delete(target, step, &done, &ids, gone);
                return;
            }
            // Nie ma już czego usuwać, więc działanie nie może zasłaniać wcześniejszych.
            Ok((ChangeOutcome::Unchanged | ChangeOutcome::Conflicts(_), ..)) => {
                self.say(Msg::new(key::HISTORY_UNCHANGED));
                self.skip_large_delete(target);
                return;
            }
            Ok((ChangeOutcome::Refused(refusal), ..)) => {
                let rest = match &refusal {
                    Refusal::SomeInLog { count, total } => total - count,
                    _ => 0,
                };
                (refusal_message(&refusal, lang).text(lang), rest)
            }
            Err(e) => {
                log::error!("large deletion {target}: {e}");
                let reason = IngestError::Storage(e).msg().text(lang);
                let text = Msg::new(key::MSG_QSO_CHANGES_NOT_SAVED).arg("reason", reason);
                (text.text(lang), 0)
            }
        };
        self.log_view.history.large = Some(LargeQuestion {
            target,
            step,
            reason,
            rest,
        });
    }

    /// Kopia, widok, stos i komunikat po wykonanym cofnięciu albo ponowieniu. `gone` to QSO w
    /// stanie sprzed ponownego usunięcia, np. z potwierdzeniem, które przyszło po cofnięciu.
    fn finish_large_delete(
        &mut self,
        target: i64,
        step: LargeStep,
        done: &ActionDone,
        ids: &[i64],
        gone: Vec<QsoRecord>,
    ) {
        if let Some(copy) = self.log_view.history.copy_mut(target) {
            copy.moved = ids.iter().copied().collect();
            copy.skipped = false;
            let mut gone: std::collections::HashMap<Option<i64>, QsoRecord> =
                gone.into_iter().map(|qso| (qso.id, qso)).collect();
            for known in &mut copy.records {
                if let Some(current) = gone.remove(&known.id) {
                    *known = current;
                }
            }
        }
        let message = if step == LargeStep::Redo {
            self.log_view.selected_qso_ids.clear();
            key::MSG_QSO_DELETED_MULTIPLE
        } else {
            key::MSG_QSO_RESTORED_MULTIPLE
        };
        let changes = done.changes.iter();
        let after: Vec<QsoRecord> = changes.filter_map(QsoChange::after).cloned().collect();
        self.apply_own_mutation(ids, &after);
        self.note_action(done, None);
        self.say(Msg::new(message).arg("count", ids.len()));
    }

    /// Zdejmuje działanie ze stosu; kopia zostaje w oknie historii zmian.
    fn skip_large_delete(&mut self, target: i64) {
        if let Some(copy) = self.log_view.history.copy_mut(target) {
            copy.skipped = true;
        }
        self.refresh_history_hints();
    }

    pub(crate) fn answer_large_question(&mut self, answer: LargeAnswer) {
        let Some(question) = self.log_view.history.large.take() else {
            return;
        };
        match answer {
            LargeAnswer::RestoreRest => {
                self.change_large_delete(question.target, question.step, true);
            }
            LargeAnswer::Skip => self.skip_large_delete(question.target),
            LargeAnswer::Leave => {}
        }
    }
}
