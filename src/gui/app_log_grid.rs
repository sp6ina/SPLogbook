// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Tabela dziennika bez myszy (`v1.6.0` #2, `2B`): chodzenie po komórkach, edycja w wierszu,
//! zmiana zbiorcza i poprawka ostatniego QSO.

use super::*;
use crate::core::database::ChangeOrigin;
use crate::core::database::delta::BATCH_DELTA_LIMIT;
use crate::core::database::history::RecordChange;
use crate::core::i18n::{Msg, key, tr};
use crate::core::log_cells::{CellField, Recount, edit_cell, recount_station};
use crate::core::qso_change::{OnConflict, diff};
use crate::gui::state::history::{LogChange, ReadError};
use crate::gui::state::log_grid::{BulkEdit, BulkRequest, CellEdit, ReturnFocus, position_of};
use std::sync::mpsc::{TryRecvError, sync_channel};

/// Krok po tabeli.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridStep {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
    Left,
    Right,
    RowStart,
    RowEnd,
}

/// Wynik zmiany dziennika zleconej z komórki albo okna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChangeResult {
    Saved,
    /// Otwarte jest pytanie o pola zmienione w międzyczasie.
    Asked,
    Failed(String),
}

impl SpLogApp {
    fn grid_columns(&self) -> Vec<String> {
        let columns = self.config.logbook_columns.iter();
        columns
            .filter(|column| column.visible)
            .map(|column| column.id.clone())
            .collect()
    }

    /// Aktywna kolumna; ukryta albo jeszcze niewybrana to pierwsza widoczna.
    pub(crate) fn grid_column(&self) -> Option<String> {
        let active = &self.log_view.grid.column;
        let mut visible = self.config.logbook_columns.iter().filter(|c| c.visible);
        let first = visible.clone().next();
        visible
            .find(|column| column.id == *active)
            .or(first)
            .map(|column| column.id.clone())
    }

    /// Po zmianie wyniku (nowe QSO, sortowanie, filtr) szuka aktywnego wiersza po `id`, a gdy
    /// go już nie ma, zostaje w tym samym miejscu listy. `follow`: tabela pokazuje jego stronę.
    pub(crate) fn sync_grid(&mut self, follow: bool) {
        let (Some(result), Some(view)) = (&self.log.result, &self.log.result_key) else {
            return;
        };
        let grid = &mut self.log_view.grid;
        let Some(active) = grid.active else {
            return;
        };
        let current = (view, result.revision);
        let seen = grid.seen.as_ref().map(|(view, revision)| (view, *revision));
        if seen == Some(current) {
            return;
        }
        grid.seen = Some((view.clone(), result.revision));
        let position = position_of(&result.ids, active, grid.position)
            .or_else(|| Some(grid.position.min(result.ids.len().checked_sub(1)?)));
        let Some(position) = position else {
            grid.active = None;
            return;
        };
        grid.position = position;
        grid.active = result.ids.get(position).copied();
        if follow {
            grid.scroll = true;
            if let Some(page) = position.checked_div(self.log_view.page_size) {
                self.log_view.page = page;
            }
        }
    }

    /// Ustawia aktywną komórkę, np. po kliknięciu.
    pub(crate) fn activate_cell(&mut self, id: i64, column: &str) {
        let Some(result) = &self.log.result else {
            return;
        };
        let grid = &mut self.log_view.grid;
        if let Some(position) = position_of(&result.ids, id, grid.position) {
            grid.position = position;
        }
        grid.active = Some(id);
        grid.column = column.to_string();
        grid.in_header = false;
        grid.range = None;
    }

    /// Pierwsze wejście do tabeli: pierwszy wiersz bieżącej strony.
    pub(crate) fn enter_grid(&mut self) {
        if self.log_view.grid.active.is_some() {
            return;
        }
        let first = self.log_view.page * self.log_view.page_size;
        let Some(id) = self.log.result.as_ref().and_then(|r| r.ids.get(first)) else {
            return;
        };
        let grid = &mut self.log_view.grid;
        grid.active = Some(*id);
        grid.position = first;
        grid.in_header = false;
    }

    /// Przesuwa aktywną komórkę; `extend` zaznacza zakres wierszy.
    pub(crate) fn move_in_grid(&mut self, step: GridStep, extend: bool) {
        let columns = self.grid_columns();
        let column = self.grid_column();
        // Liczba częściowo widocznych wierszy zależy od przewinięcia, więc strona to całe wiersze.
        let screen = self.log.rows_per_screen.max(1);
        let Some(result) = &self.log.result else {
            return;
        };
        let grid = &mut self.log_view.grid;
        let at = columns.iter().position(|id| Some(id) == column.as_ref());
        let at = at.unwrap_or_default();
        let last_column = columns.len().saturating_sub(1);
        let column = match step {
            GridStep::Left => Some(at.saturating_sub(1)),
            GridStep::Right => Some((at + 1).min(last_column)),
            GridStep::RowStart => Some(0),
            GridStep::RowEnd => Some(last_column),
            _ => None,
        };
        if let Some(column) = column {
            if let Some(id) = columns.get(column) {
                grid.column.clone_from(id);
            }
            return;
        }
        let Some(last) = result.ids.len().checked_sub(1) else {
            return;
        };
        let at = grid.position.min(last);
        let to = match step {
            GridStep::Up if at == 0 && !extend => {
                grid.in_header = true;
                return;
            }
            GridStep::Down if grid.in_header => at,
            GridStep::Up => at.saturating_sub(1),
            GridStep::Down => (at + 1).min(last),
            GridStep::PageUp => at.saturating_sub(screen),
            GridStep::PageDown => (at + screen).min(last),
            GridStep::First => 0,
            _ => last,
        };
        if extend {
            if grid.range.is_none() {
                grid.range = grid.active.map(|id| (id, Vec::new()));
            }
            grid.extend_range(&result.ids, to, &mut self.log_view.selected_qso_ids);
        } else {
            grid.range = None;
        }
        grid.in_header = false;
        grid.position = to;
        grid.active = result.ids.get(to).copied();
        grid.scroll = true;
        if let Some(page) = to.checked_div(self.log_view.page_size) {
            self.log_view.page = page;
        }
    }

    /// `Spacja`: zaznacza albo odznacza aktywny wiersz, a w nagłówku całą stronę.
    pub(crate) fn toggle_active_row(&mut self) {
        let grid = &mut self.log_view.grid;
        grid.range = None;
        if grid.in_header {
            self.select_page();
        } else if let Some(id) = grid.active
            && !self.log_view.selected_qso_ids.remove(&id)
        {
            self.log_view.selected_qso_ids.insert(id);
        }
    }

    /// Zaznacza bieżącą stronę, a gdy jest już zaznaczona, odznacza ją.
    pub(crate) fn select_page(&mut self) {
        let (page, size) = (self.log_view.page, self.log_view.page_size);
        let Some(result) = &self.log.result else {
            return;
        };
        let ids = result.page(page, size);
        let selected = &mut self.log_view.selected_qso_ids;
        if ids.iter().all(|id| selected.contains(id)) {
            for id in ids {
                selected.remove(id);
            }
        } else {
            selected.extend(ids);
        }
    }

    /// `Delete`: pyta o usunięcie zaznaczonych QSO, a bez zaznaczenia aktywnego.
    pub(crate) fn delete_from_grid(&mut self) {
        let selected = &mut self.log_view.selected_qso_ids;
        if selected.is_empty() {
            let Some(id) = self.log_view.grid.active else {
                return;
            };
            selected.insert(id);
            self.log_view.grid.implicit_selection = true;
        }
        self.log_view.grid.return_to = Some(ReturnFocus::Table);
        self.log_view.confirm_bulk_delete = true;
    }

    /// Sortuje po kolumnie tak jak kliknięcie jej nagłówka.
    pub(crate) fn sort_by_column(&mut self, column: &str) {
        let view = &mut self.log_view;
        match crate::gui::logbook_table::sort_col_id_for(column) {
            Some(id) if id == view.sort_column => view.sort_asc = !view.sort_asc,
            Some(id) => {
                view.sort_column = id;
                view.sort_asc = false;
            }
            None => self.say(Msg::new(key::GRID_NOT_SORTABLE)),
        }
    }

    /// Zaczyna edycję aktywnej komórki. Kolumna wyliczana mówi, dlaczego się jej nie edytuje.
    pub(crate) fn edit_active_cell(&mut self) {
        let Some(column) = self.grid_column() else {
            return;
        };
        if self.log_view.grid.in_header {
            self.sort_by_column(&column);
            return;
        }
        let Some(id) = self.log_view.grid.active else {
            return;
        };
        let Some(field) = CellField::from_column(&column) else {
            let label = crate::gui::logbook_table::column_name(&self.config, &column, self.lang());
            self.say(Msg::new(key::GRID_COMPUTED_COLUMN).arg("column", label));
            return;
        };
        let open = self.log_view.grid.cell.as_ref();
        if open.is_some_and(|cell| (cell.id, cell.field) == (id, field)) {
            return;
        }
        // Wpis z innej komórki nie ginie: zapis albo powrót do niej z powodem.
        if !self.save_cell() {
            return;
        }
        let Some(row) = self.log_rows_by_id(&[id]).remove(&id) else {
            return;
        };
        self.log_view.grid.column = column;
        self.log_view.grid.cell = Some(CellEdit {
            id,
            field,
            text: field.text(&row),
            base: row.as_ref().clone(),
            error: None,
            note: None,
            focus: true,
        });
    }

    /// Zapisuje otwartą komórkę. `false`: wpis został odrzucony albo czeka na decyzję, a tekst
    /// i powód zostają przy komórce.
    pub(crate) fn save_cell(&mut self) -> bool {
        let Some(cell) = self.log_view.grid.cell.clone() else {
            return true;
        };
        let error = match edit_cell(&cell.base, cell.field, &cell.text) {
            Err(issue) => issue.msg().text(self.lang()),
            Ok(after) => {
                let changes = diff(&cell.base, &after);
                if changes.is_empty() {
                    self.log_view.grid.cell = None;
                    return true;
                }
                let change = LogChange::Edit {
                    records: vec![RecordChange {
                        id: cell.id,
                        changes,
                    }],
                    origin: ChangeOrigin::Edit,
                };
                match self.try_change(change, OnConflict::Ask) {
                    ChangeResult::Saved => {
                        self.log_view.grid.cell = None;
                        return true;
                    }
                    ChangeResult::Asked => return false,
                    ChangeResult::Failed(error) => error,
                }
            }
        };
        if let Some(cell) = &mut self.log_view.grid.cell {
            cell.error = Some(error);
            cell.focus = true;
        }
        false
    }

    /// `Tab` w komórce: zapis i następna (albo poprzednia) kolumna, którą można edytować.
    pub(crate) fn save_cell_and_step(&mut self, back: bool) {
        if !self.save_cell() {
            return;
        }
        let columns = self.grid_columns();
        let column = self.grid_column();
        let at = columns.iter().position(|id| Some(id) == column.as_ref());
        let editable = |id: &&String| CellField::from_column(id).is_some();
        let at = at.unwrap_or_default();
        let next = if back {
            columns.iter().take(at).rfind(editable)
        } else {
            columns.iter().skip(at + 1).find(editable)
        };
        match next {
            Some(next) => {
                self.log_view.grid.column.clone_from(next);
                self.edit_active_cell();
            }
            None => self.log_view.grid.focus_requested = true,
        }
    }

    /// Co stanie się z krajem i strefami po zapisie nowego znaku.
    pub(crate) fn recount_note(&self, before: &QsoRecord, after: &QsoRecord) -> Option<String> {
        let prefixes = &self.services.prefix_matcher;
        let mut after = after.clone();
        let zone = |zone: Option<u32>| zone.map_or_else(|| "–".into(), |z| z.to_string());
        match recount_station(before, &mut after, &|call| prefixes.lookup(call)) {
            Recount::Same => None,
            Recount::KeptByHand => Some(tr(key::CELL_COUNTRY_KEPT, self.lang()).to_string()),
            Recount::Recounted => Some(
                Msg::new(key::CELL_COUNTRY_RECOUNTED)
                    .arg("country", after.country.as_deref().unwrap_or("–"))
                    .arg("cq", zone(after.cqz))
                    .arg("itu", zone(after.ituz))
                    .text(self.lang()),
            ),
        }
    }

    /// Odświeża uwagę przy komórce znaku: co stanie się z krajem i strefami.
    pub(crate) fn note_cell_change(&mut self) {
        let Some(cell) = &self.log_view.grid.cell else {
            return;
        };
        let after = edit_cell(&cell.base, cell.field, &cell.text).ok();
        let note = after.and_then(|after| self.recount_note(&cell.base, &after));
        if let Some(cell) = &mut self.log_view.grid.cell {
            cell.note = note;
            cell.error = None;
        }
    }

    /// Pełne okno edycji aktywnego wiersza; wpis z otwartej komórki przechodzi do okna.
    pub(crate) fn open_active_row(&mut self) {
        let Some(id) = self.log_view.grid.active else {
            return;
        };
        let cell = self.log_view.grid.cell.take();
        self.open_qso_editor(id);
        self.log_view.grid.return_to = Some(ReturnFocus::Table);
        if let Some(cell) = cell {
            self.log_view.draft(cell.field, &cell.text);
        }
    }

    /// „Popraw ostatnie QSO”: edycja ostatnio zapisanego QSO, potem powrót do pola znaku.
    pub(crate) fn edit_last_qso(&mut self) {
        let journal = self.active_journal.id.clone();
        let last = self
            .services
            .db
            .read_blocking(move |db| db.last_own_qso(&journal));
        match last {
            Ok(Some(id)) => {
                self.open_qso_editor(id);
                self.log_view.grid.return_to = Some(ReturnFocus::Entry);
            }
            Ok(None) => self.say(Msg::new(key::GRID_NO_LAST_QSO)),
            Err(e) => self.report_error(
                Msg::new(key::HISTORY_READ_ERROR)
                    .arg("err", e)
                    .text(self.lang()),
            ),
        }
    }

    /// Po zamknięciu okna fokus wraca tam, skąd je otwarto.
    pub(crate) fn poll_return_focus(&mut self) {
        // Zaznaczenie zrobione tylko na czas pytania o usunięcie znika razem z nim.
        if !self.log_view.confirm_bulk_delete
            && std::mem::take(&mut self.log_view.grid.implicit_selection)
        {
            self.log_view.selected_qso_ids.clear();
        }
        let view = &self.log_view;
        let busy = view.editing_qso.is_some()
            || view.confirm_bulk_delete
            || view.grid.bulk.is_some()
            || view.history.conflict.is_some()
            || view.history.large.is_some()
            || view.history.window.is_open;
        if busy {
            return;
        }
        match self.log_view.grid.return_to.take() {
            Some(ReturnFocus::Entry) => self.focus_qso_entry(),
            Some(ReturnFocus::Table) => self.log_view.grid.focus_requested = true,
            None => {}
        }
    }

    /// Otwiera zmianę jednego pola w zaznaczonych QSO (bez zaznaczenia w aktywnym).
    pub(crate) fn open_bulk_edit(&mut self) {
        let mut ids: Vec<i64> = self.log_view.selected_qso_ids.iter().copied().collect();
        if ids.is_empty() {
            ids.extend(self.log_view.grid.active);
        }
        if ids.is_empty() {
            return;
        }
        if ids.len() > BATCH_DELTA_LIMIT {
            self.report_error(
                Msg::new(key::HISTORY_REFUSED_TOO_MANY)
                    .arg("limit", BATCH_DELTA_LIMIT)
                    .text(self.lang()),
            );
            return;
        }
        ids.sort_unstable();
        let column = self.grid_column().unwrap_or_default();
        self.log_view.grid.return_to = Some(ReturnFocus::Table);
        self.log_view.grid.bulk = Some(BulkEdit {
            ids,
            field: CellField::from_column(&column).unwrap_or(CellField::Comment),
            text: String::new(),
            preview: None,
            pending: None,
            focus: true,
        });
    }

    /// Podgląd zmiany zbiorczej liczy osobny wątek, najwyżej jeden naraz.
    pub(crate) fn poll_bulk_edit(&mut self) {
        let revision = self.log_view.log_revision;
        let Some(bulk) = &mut self.log_view.grid.bulk else {
            return;
        };
        if let Some(pending) = &bulk.pending {
            match pending.try_recv() {
                Ok(answer) => bulk.preview = Some(answer),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {}
            }
            bulk.pending = None;
        }
        let request = BulkRequest {
            field: bulk.field,
            text: bulk.text.clone(),
            revision,
        };
        if bulk
            .preview
            .as_ref()
            .is_some_and(|(shown, _)| *shown == request)
        {
            return;
        }
        let (sender, receiver) = sync_channel(1);
        let (ids, failed) = (bulk.ids.clone(), request.clone());
        let (journal, wake) = (self.active_journal.id.clone(), self.repaint_waker());
        let ingestor = self.services.ingestor.clone();
        let spawned = std::thread::Builder::new()
            .name("bulk-edit".to_string())
            .spawn(move || {
                let plan = ingestor.plan_bulk_edit(&journal, ids, request.field, &request.text);
                if sender.send((request, plan.map_err(ReadError::Db))).is_ok() {
                    wake();
                }
            });
        let Some(bulk) = &mut self.log_view.grid.bulk else {
            return;
        };
        match spawned {
            Ok(_) => bulk.pending = Some(receiver),
            Err(e) => bulk.preview = Some((failed, Err(ReadError::Thread(e)))),
        }
    }

    /// Zapisuje przyjęte QSO z podglądu jedną transakcją; jedno cofnięcie przywraca wszystkie.
    pub(crate) fn apply_bulk_edit(&mut self) {
        let Some(bulk) = &self.log_view.grid.bulk else {
            return;
        };
        let Some((_, Ok(plan))) = &bulk.preview else {
            return;
        };
        let field = bulk.field;
        let records = plan.accepted.iter().filter_map(|(before, after)| {
            let mut wanted = before.clone();
            field.write(&mut wanted, &field.text(after)).ok()?;
            Some(RecordChange {
                id: before.id?,
                changes: diff(before, &wanted),
            })
        });
        let change = LogChange::Edit {
            records: records.collect(),
            origin: ChangeOrigin::BulkEdit,
        };
        if self.run_change(change, OnConflict::Ask) {
            self.log_view.grid.bulk = None;
        }
    }
}
