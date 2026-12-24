// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Klawisze tabeli dziennika i edycja w komórce (`v1.6.0` #2, `2B`). Tabela to jeden przystanek
//! `Tab`; czytnik ekranu dostaje aktywną komórkę jako `active_descendant`, więc każdy krok to
//! jeden komunikat.

use crate::core::i18n::{Language, Msg, key, tr};
use crate::core::log_cells::CellField;
use crate::core::qso::QsoRecord;
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::app::app_log_grid::GridStep;
use crate::gui::logbook_table::column_name;
use crate::gui::shortcuts::{AppAction, ShortcutRegistry};
use crate::gui::state::log_grid::CellEdit;
use crate::gui::theme::Palette;
use eframe::egui::{self, Event, Key, Modifiers, Sense};
use egui::accesskit::{Live, Role};

pub const TABLE_ID: &str = "logbook_table";
pub const CELL_ID: &str = "logbook_cell_edit";

/// Klawisze strzałek i `Esc` należą do tabeli, `Tab` wychodzi z niej.
const TABLE_KEYS: egui::EventFilter = egui::EventFilter {
    tab: false,
    horizontal_arrows: true,
    vertical_arrows: true,
    escape: true,
};
/// W komórce także `Tab`: zapisuje i przechodzi dalej.
const CELL_KEYS: egui::EventFilter = egui::EventFilter {
    tab: true,
    ..TABLE_KEYS
};

#[must_use]
pub fn table_has_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(egui::Id::new(TABLE_ID)))
}

/// Czy operator pracuje w tabeli: wtedy strona podąża za aktywnym wierszem.
#[must_use]
pub fn is_in_use(app: &SpLogApp, ctx: &egui::Context) -> bool {
    app.log_view.grid.cell.is_some() || app.log_view.grid.focus_requested || table_has_focus(ctx)
}

/// Czy klawisz obsługuje tabela. Pozostałe, np. zmiana strony pulpitu, idą dalej.
fn is_table_key(key: Key, modifiers: Modifiers) -> bool {
    if modifiers.alt {
        return false;
    }
    match key {
        Key::ArrowUp
        | Key::ArrowDown
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::Home
        | Key::End
        | Key::Enter => true,
        Key::A => modifiers.command && !modifiers.shift,
        Key::PageUp | Key::PageDown => !modifiers.command,
        Key::Space | Key::Delete | Key::Backspace | Key::Escape | Key::P => modifiers.is_none(),
        _ => false,
    }
}

/// Zabiera z klatki naciśnięcia spełniające warunek.
fn take_keys(
    ctx: &egui::Context,
    wanted: impl Fn(Key, Modifiers) -> bool,
) -> Vec<(Key, Modifiers)> {
    ctx.input_mut(|input| {
        let mut taken = Vec::new();
        input.events.retain(|event| match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if wanted(*key, *modifiers) => {
                taken.push((*key, *modifiers));
                false
            }
            _ => true,
        });
        taken
    })
}

/// Obsługuje klawisze tabeli, gdy ma fokus i nie ma nad nią okna.
pub fn handle_keys(app: &mut SpLogApp, ctx: &egui::Context) {
    if app.any_modal_open() {
        return;
    }
    if ctx.memory(|m| m.has_focus(egui::Id::new(CELL_ID))) {
        handle_cell_keys(app, ctx);
        return;
    }
    if !table_has_focus(ctx) {
        return;
    }
    app.enter_grid();
    // Odpięte okno dziennika ma własne zdarzenia, których nie widzi obsługa skrótów programu.
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        match ShortcutRegistry::standard().take_in_table(ctx) {
            Some(AppAction::EditCell) => app.edit_active_cell(),
            Some(AppAction::Undo) => app.perform_undo(),
            Some(AppAction::Redo) => app.perform_redo(),
            _ => {}
        }
    }
    let copied = ctx.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| !matches!(event, Event::Copy));
        input.events.len() != before
    });
    if copied {
        copy_active_cell(app, ctx);
    }
    for (key, modifiers) in take_keys(ctx, is_table_key) {
        handle_key(app, ctx, key, modifiers);
    }
    show_main_window(app, ctx);
}

/// Okna edycji i pole znaku są w głównym oknie programu; tabela może być w osobnym.
fn show_main_window(app: &SpLogApp, ctx: &egui::Context) {
    let view = &app.log_view;
    let elsewhere = view.editing_qso.is_some()
        || view.grid.bulk.is_some()
        || app.entry.focus_callsign_requested;
    if elsewhere && ctx.viewport_id() != egui::ViewportId::ROOT {
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
    }
}

fn handle_key(app: &mut SpLogApp, ctx: &egui::Context, key: Key, modifiers: Modifiers) {
    let (jump, extend) = (modifiers.command, modifiers.shift);
    let step = match key {
        Key::ArrowUp | Key::Home if jump => GridStep::First,
        Key::ArrowDown | Key::End if jump => GridStep::Last,
        Key::ArrowLeft if jump => GridStep::RowStart,
        Key::ArrowRight if jump => GridStep::RowEnd,
        Key::ArrowUp => GridStep::Up,
        Key::ArrowDown => GridStep::Down,
        Key::ArrowLeft => GridStep::Left,
        Key::ArrowRight => GridStep::Right,
        Key::PageUp => GridStep::PageUp,
        Key::PageDown => GridStep::PageDown,
        Key::Home => GridStep::RowStart,
        Key::End => GridStep::RowEnd,
        Key::Enter if jump => return app.open_active_row(),
        Key::Enter if extend => return app.open_bulk_edit(),
        Key::Enter => return app.edit_active_cell(),
        Key::Space => return app.toggle_active_row(),
        Key::A => return app.select_page(),
        Key::Delete | Key::Backspace => return app.delete_from_grid(),
        Key::P => return play_active_row(app),
        _ => {
            // `Esc`: z powrotem do pola znaku.
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(TABLE_ID)));
            return app.focus_qso_entry();
        }
    };
    // Zakres po tysiącach wierszy zaznacza się przyciskiem strony, nie jednym klawiszem.
    let extend = extend && !matches!(step, GridStep::First | GridStep::Last);
    app.move_in_grid(step, extend);
}

fn handle_cell_keys(app: &mut SpLogApp, ctx: &egui::Context) {
    let wanted = |key, modifiers: Modifiers| {
        matches!(key, Key::Enter | Key::Tab | Key::Escape) && !modifiers.alt
    };
    for (key, modifiers) in take_keys(ctx, wanted) {
        match key {
            Key::Escape => {
                app.log_view.grid.cell = None;
                app.log_view.grid.focus_requested = true;
            }
            Key::Tab => app.save_cell_and_step(modifiers.shift),
            _ if modifiers.command => {
                app.open_active_row();
                show_main_window(app, ctx);
            }
            _ => {
                if app.save_cell() {
                    app.log_view.grid.focus_requested = true;
                }
            }
        }
    }
}

fn active_row(app: &mut SpLogApp) -> Option<std::sync::Arc<QsoRecord>> {
    let id = app.log_view.grid.active?;
    app.log_rows_by_id(&[id]).remove(&id)
}

fn copy_active_cell(app: &mut SpLogApp, ctx: &egui::Context) {
    let Some(column) = app.grid_column() else {
        return;
    };
    if let Some(row) = active_row(app) {
        ctx.copy_text(cell_text(&row, &column));
    }
}

fn play_active_row(app: &mut SpLogApp) {
    if let Some(path) = active_row(app).and_then(|row| row.audio_file.clone()) {
        let _ =
            crate::media::audio_recorder::AudioRecorder::play_audio(std::path::Path::new(&path));
    }
}

/// Treść komórki jako tekst: dla czytnika ekranu i schowka.
#[must_use]
pub fn cell_text(qso: &QsoRecord, column: &str) -> String {
    if let Some(field) = CellField::from_column(column) {
        return field.text(qso);
    }
    match column {
        "country" => qso.country.clone().unwrap_or_default(),
        "qsl" => {
            let marks = [
                ("LoTW", &qso.lotw_qsl_rcvd),
                ("eQSL", &qso.eqsl_qsl_rcvd),
                ("QSL", &qso.qsl_rcvd),
            ];
            let received = marks.into_iter().filter(|(_, status)| *status == "Y");
            let received: Vec<&str> = received.map(|(name, _)| name).collect();
            received.join(", ")
        }
        _ => String::new(),
    }
}

/// Co widzi rysowanie tabeli: kopia stanu na jedną klatkę, bez dostępu do programu.
pub struct GridView {
    pub focused: bool,
    pub active: Option<i64>,
    pub in_header: bool,
    pub column: Option<String>,
    pub palette: Palette,
    pub lang: Language,
    /// Węzeł aktywnej komórki, jeżeli jest na ekranie.
    pub drawn: Option<egui::Id>,
}

impl GridView {
    #[must_use]
    pub fn new(app: &SpLogApp, ctx: &egui::Context, palette: Palette) -> Self {
        let grid = &app.log_view.grid;
        Self {
            focused: table_has_focus(ctx) || grid.focus_requested,
            active: grid.active,
            in_header: grid.in_header,
            column: app.grid_column(),
            palette,
            lang: app.gui.appearance.language,
            drawn: None,
        }
    }

    fn is_active(&self, row: Option<i64>, column: &str) -> bool {
        self.column.as_deref() == Some(column)
            && if row.is_none() {
                self.in_header
            } else {
                !self.in_header && self.active == row
            }
    }

    /// Obrysowuje aktywną komórkę i opisuje ją czytnikowi ekranu. `row`: `None` to nagłówek.
    pub fn mark_cell(
        &mut self,
        ui: &egui::Ui,
        row: Option<i64>,
        column: &str,
        text: impl Fn() -> String,
    ) {
        if !self.is_active(row, column) {
            return;
        }
        let rect = ui.max_rect();
        if self.focused {
            let stroke = egui::Stroke::new(2.0, self.palette.accent);
            ui.painter()
                .rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
        }
        let id = egui::Id::new(("logbook_cell", row, column));
        let _ = ui.interact(rect, id, Sense::hover());
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(if row.is_none() {
                Role::ColumnHeader
            } else {
                Role::Cell
            });
            node.set_label(a11y::clean_name(&text()));
        });
        self.drawn = Some(id);
    }

    /// Węzeł tabeli wskazuje aktywną komórkę.
    pub fn describe_table(&self, table: &egui::Response) {
        table.ctx.accesskit_node_builder(table.id, |node| {
            node.set_role(Role::Table);
            node.set_label(tr(key::TAB_LOGBOOK, self.lang));
            node.set_description(tr(key::GRID_KEYS, self.lang));
            if let Some(cell) = self.drawn {
                node.set_active_descendant(cell.accesskit_id());
            }
        });
    }
}

/// Nazwa komórki dla czytnika: kolumna, wartość, znak i zaznaczenie.
#[must_use]
pub fn spoken_cell(label: &str, value: &str, call: &str, selected: bool, lang: Language) -> String {
    let value = if value.trim().is_empty() {
        tr(key::HISTORY_NO_VALUE, lang)
    } else {
        value
    };
    let mut text = format!("{label}: {value}");
    if value != call {
        text.push_str(", ");
        text.push_str(call);
    }
    if selected {
        text.push_str(", ");
        text.push_str(tr(key::GRID_SELECTED, lang));
    }
    text
}

/// Pole edycji w komórce. Powód odrzucenia i uwaga są tuż pod nią. Zwraca `true` po zmianie.
pub fn render_cell_editor(
    ui: &mut egui::Ui,
    cell: &mut CellEdit,
    palette: &Palette,
    label: &str,
) -> bool {
    let id = egui::Id::new(CELL_ID);
    let color = if cell.error.is_some() {
        palette.danger
    } else {
        palette.accent
    };
    let field = egui::TextEdit::singleline(&mut cell.text)
        .id(id)
        .char_limit(500)
        .margin(egui::Margin::symmetric(3, 0))
        .event_filter(CELL_KEYS)
        .return_key(None)
        .desired_width(f32::INFINITY);
    let response = ui.add(field);
    ui.painter().rect_stroke(
        response.rect,
        2.0,
        egui::Stroke::new(2.0, color),
        egui::StrokeKind::Inside,
    );
    if std::mem::take(&mut cell.focus) {
        select_all(ui.ctx(), id, cell.text.chars().count());
        response.request_focus();
    }
    let response = a11y::named_with(response, || format!("{label}: {}", cell.base.callsign));
    if let Some(error) = &cell.error {
        a11y::live_text(&response, Live::Assertive, error);
    }
    if cell.error.is_some() || cell.note.is_some() {
        response.show_tooltip_ui(|ui| {
            if let Some(error) = &cell.error {
                ui.colored_label(palette.danger, format!("⚠ {error}"));
            }
            if let Some(note) = &cell.note {
                ui.label(note);
            }
        });
    }
    response.changed()
}

/// Cały tekst zaznaczony: wpisanie nowej wartości zastępuje starą.
fn select_all(ctx: &egui::Context, id: egui::Id, length: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let range = egui::text::CCursorRange::two(
        egui::text::CCursor::new(0),
        egui::text::CCursor::new(length),
    );
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}

/// Pole wyboru wiersza poza kolejnością `Tab`: z klawiatury działa `Spacja`.
pub fn row_checkbox(ui: &mut egui::Ui, checked: bool, name: impl Fn() -> String) -> bool {
    let mark = if checked { "☑" } else { "☐" };
    let button = egui::Button::new(mark).frame(false).sense(Sense::CLICK);
    let response = ui.add(button);
    response.widget_info(|| {
        let name = name();
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, checked, name)
    });
    response.clicked()
}

/// Mały przycisk wiersza poza kolejnością `Tab`.
pub fn row_button(ui: &mut egui::Ui, icon: &str) -> egui::Response {
    ui.add(egui::Button::new(icon).small().sense(Sense::CLICK))
}

/// Blokuje strzałkom i `Esc` wyjście z tabeli i spełnia prośbę o fokus.
pub fn keep_focus(app: &mut SpLogApp, table: &egui::Response) {
    let grid = &mut app.log_view.grid;
    if std::mem::take(&mut grid.focus_requested) {
        table.request_focus();
        if table.ctx.viewport_id() != egui::ViewportId::ROOT {
            table.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        app.enter_grid();
    }
    table
        .ctx
        .memory_mut(|m| m.set_focus_lock_filter(table.id, TABLE_KEYS));
}

/// Nazwa kolumny nagłówka z poleceniem sortowania.
#[must_use]
pub fn header_name(app: &SpLogApp, column: &str) -> String {
    let lang = app.gui.appearance.language;
    let label = column_name(&app.config, column, lang);
    if crate::gui::logbook_table::sort_col_id_for(column).is_some() {
        Msg::new(key::GRID_HEADER_SORTS)
            .arg("column", label)
            .text(lang)
    } else {
        label
    }
}
