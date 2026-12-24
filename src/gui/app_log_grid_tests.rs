// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Tabela dziennika i poprawki bez myszy (`v1.6.0` #2, `2B`).

use super::change_history::{log_with_two, settle, start, station, stored, text, write_as};
use super::*;
use crate::core::database::ChangeOrigin;
use crate::core::i18n::key;
use crate::core::log_cells::CellField;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::log_grid::{CELL_ID, TABLE_ID, table_has_focus};
use crate::gui::state::Tile;
use egui::{Key, Modifiers};

const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

struct Screen {
    app: SpLogApp,
    ctx: egui::Context,
    dir: tempfile::TempDir,
}

fn draw(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.poll_log_pipeline();
    app.handle_input_and_shortcuts(ui.ctx());
    ui.push_id("entry", |ui| {
        ui.set_max_height(500.0);
        crate::gui::qso_entry::render_qso_entry_body(app, ui);
    });
    crate::gui::logbook_table::render_logbook_body(app, ui);
    crate::gui::logbook_table::render_edit_qso_dialog(app, ui.ctx());
    crate::gui::history_window::render_conflict_window(app, ui.ctx());
    crate::gui::bulk_window::render_bulk_edit(app, ui.ctx());
    app.poll_return_focus();
}

impl Screen {
    fn new(app: SpLogApp, dir: tempfile::TempDir) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut screen = Self { app, ctx, dir };
        screen.shown();
        screen
    }

    /// Dziennik z dwiema stacjami i fokusem na tabeli; `id` drugiej strony listy.
    fn with_two() -> (Self, i64) {
        let dir = tempfile::tempdir().unwrap();
        let (app, id) = log_with_two(dir.path());
        let mut screen = Self::new(app, dir);
        screen.focus_table();
        (screen, id)
    }

    /// Dziennik z `count` stacjami, każda minutę po poprzedniej.
    fn with_many(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut app = start(dir.path());
        for n in 0..count {
            let mut qso = station(&format!("SP{}A{n}", n % 10), "20m", 269);
            qso.time_on = format!("{:02}{:02}00", n / 60, n % 60);
            app.services.ingestor.ingest(qso, QsoOrigin::Form).unwrap();
        }
        app.reload_qsos();
        settle(&mut app);
        let mut screen = Self::new(app, dir);
        screen.focus_table();
        screen
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> A11yTree {
        let size = egui::vec2(1500.0, 1600.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.clone().run_ui(input, |ui| draw(&mut self.app, ui));
        output.textures_delta.clear();
        A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
    }

    /// Klatki aż do ustalonego widoku: dziennik, historia i podgląd zmiany zbiorczej.
    fn shown(&mut self) -> A11yTree {
        for _ in 0..3 {
            settle(&mut self.app);
            let _ = self.frame(Vec::new());
        }
        let deadline = std::time::Instant::now() + SETTLE;
        while self.bulk_is_busy() {
            assert!(std::time::Instant::now() < deadline, "the preview is ready");
            std::thread::sleep(std::time::Duration::from_millis(2));
            let _ = self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    fn bulk_is_busy(&self) -> bool {
        let bulk = self.app.log_view.grid.bulk.as_ref();
        bulk.is_some_and(|bulk| bulk.pending.is_some() || bulk.preview.is_none())
    }

    fn press_with(&mut self, key: Key, modifiers: Modifiers) {
        let _ = self.frame(s17g_key_tap(key, modifiers));
        let _ = self.shown();
    }

    fn press(&mut self, key: Key) {
        self.press_with(key, Modifiers::NONE);
    }

    fn write(&mut self, text: &str) {
        let _ = self.frame(vec![egui::Event::Text(text.to_string())]);
        let _ = self.shown();
    }

    fn focus_table(&mut self) {
        self.press_with(Key::L, CTRL_SHIFT);
        assert!(table_has_focus(&self.ctx), "the table takes the focus");
    }

    fn has_focus(&self, id: &str) -> bool {
        self.ctx.memory(|m| m.has_focus(egui::Id::new(id)))
    }

    /// Aktywna komórka na wskazanej kolumnie aktywnego wiersza.
    fn go_to(&mut self, column: &str) {
        self.press(Key::Home);
        for _ in 0..20 {
            if self.app.grid_column().as_deref() == Some(column) {
                return;
            }
            self.press(Key::ArrowRight);
        }
        panic!("no column {column}");
    }

    fn go_to_row(&mut self, id: i64) {
        self.press_with(Key::Home, Modifiers::COMMAND);
        for _ in 0..200 {
            if self.app.log_view.grid.active == Some(id) {
                return;
            }
            self.press(Key::ArrowDown);
        }
        panic!("no row {id}");
    }

    fn active(&self) -> i64 {
        self.app.log_view.grid.active.unwrap()
    }

    fn cell_text(&self) -> Option<&str> {
        let cell = self.app.log_view.grid.cell.as_ref();
        cell.map(|cell| cell.text.as_str())
    }

    fn qso(&self, id: i64) -> QsoRecord {
        stored(&self.app, id).unwrap()
    }
}

/// Wszystkie kolumny, także ukryte domyślnie.
fn show_all_columns(app: &mut SpLogApp) {
    for column in &mut app.config.logbook_columns {
        column.visible = true;
    }
}

/// Kraje testowe także dla zapisu.
fn load_countries(app: &mut SpLogApp) {
    let prefixes = Arc::new(super::spot_status::prefixes());
    let services = &mut app.services;
    services.prefix_matcher = prefixes.clone();
    services.ingestor = crate::core::ingest::QsoIngestor::new(
        services.db.clone(),
        services.awards_engine.clone(),
        services.scp_engine.clone(),
        prefixes,
        services.event_bus.clone(),
    );
}

#[test]
fn v160_2b_the_table_is_one_tab_stop() {
    let mut screen = Screen::with_many(40);
    let mut seen = std::collections::HashSet::new();
    screen.press(Key::Tab);
    assert!(!table_has_focus(&screen.ctx), "Tab leaves the table");
    for _ in 0..200 {
        if table_has_focus(&screen.ctx) {
            break;
        }
        seen.insert(screen.ctx.memory(egui::Memory::focused));
        let _ = screen.frame(s17g_key_tap(Key::Tab, Modifiers::NONE));
        let _ = screen.frame(Vec::new());
    }
    assert!(table_has_focus(&screen.ctx), "Tab comes back to the table");
    assert!(seen.len() < 80, "40 rows add no tab stops: {}", seen.len());
}

#[test]
fn v160_2b_the_keys_walk_over_cells_and_pages() {
    let mut screen = Screen::with_many(120);
    let ids = screen.app.log.result.as_ref().unwrap().ids.clone();
    screen.press_with(Key::Home, Modifiers::COMMAND);
    assert_eq!(screen.active(), ids[0]);
    screen.press(Key::ArrowDown);
    screen.press(Key::ArrowDown);
    screen.press(Key::ArrowUp);
    assert_eq!(screen.active(), ids[1]);
    screen.press(Key::PageDown);
    let page = screen.app.log_view.grid.position;
    assert!(page > 3, "a screen of rows: {page}");
    screen.press(Key::PageUp);
    assert_eq!(screen.active(), ids[1]);
    screen.press_with(Key::End, Modifiers::COMMAND);
    assert_eq!(screen.active(), ids[119]);
    assert_eq!(screen.app.log_view.page, 2, "the last page is shown");
    screen.press(Key::End);
    let columns = &screen.app.config.logbook_columns;
    let last = columns.iter().rfind(|c| c.visible).unwrap().id.clone();
    assert_eq!(screen.app.grid_column(), Some(last));
    assert!(table_has_focus(&screen.ctx), "the arrows stay in the table");

    // Nagłówek: `Enter` sortuje, a aktywne QSO zostaje to samo.
    screen.press_with(Key::Home, Modifiers::COMMAND);
    let active = screen.active();
    screen.go_to("callsign");
    screen.press(Key::ArrowUp);
    assert!(screen.app.log_view.grid.in_header);
    screen.press(Key::Enter);
    assert_eq!(screen.app.log_view.sort_column, 1);
    assert_eq!(screen.active(), active);
    let position = screen.app.log_view.grid.position;
    assert_eq!(
        screen.app.log.result.as_ref().unwrap().ids[position],
        active
    );
}

/// Nowe QSO przesuwa wiersze, ale nie zmienia aktywnego.
#[test]
fn v160_2b_a_new_qso_does_not_move_the_active_row() {
    let mut screen = Screen::with_many(5);
    screen.press_with(Key::Home, Modifiers::COMMAND);
    let active = screen.active();
    let mut qso = station("DL9NEW", "20m", 230);
    qso.time_on = "235900".to_string();
    screen
        .app
        .services
        .ingestor
        .ingest(qso, QsoOrigin::WsjtX)
        .unwrap();
    let _ = screen.shown();
    assert_eq!(screen.active(), active);
    assert_eq!(screen.app.log_view.grid.position, 1, "one row lower");
}

#[test]
fn v160_2b_a_screen_reader_hears_one_cell_at_a_time() {
    let (mut screen, id) = Screen::with_two();
    screen.go_to_row(id);
    screen.go_to("band");
    let tree = screen.shown();
    let spoken = tree.active_descendant(egui::Id::new(TABLE_ID)).unwrap();
    assert_eq!(spoken, "Band: 20m, SP6ABC");
    screen.press(Key::Space);
    let tree = screen.shown();
    assert_eq!(
        tree.active_descendant(egui::Id::new(TABLE_ID)).unwrap(),
        "Band: 20m, SP6ABC, selected"
    );
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
}

/// Kryterium Bramki `#2`: poprawka w tabeli i cofnięcie bez myszy.
#[test]
fn v160_2b_a_cell_is_edited_and_undone_from_the_keyboard() {
    let (mut screen, id) = Screen::with_two();
    show_all_columns(&mut screen.app);
    screen.app.entry.callsign = "SP1ZZZ".to_string();
    screen.go_to_row(id);
    screen.go_to("name");
    screen.press(Key::Enter);
    assert!(screen.has_focus(CELL_ID));
    screen.write("Jan");
    screen.press(Key::Enter);
    assert_eq!(screen.qso(id).name.as_deref(), Some("Jan"));
    assert!(table_has_focus(&screen.ctx));
    screen.press_with(Key::Z, Modifiers::COMMAND);
    assert_eq!(screen.qso(id).name, None);
    screen.press_with(Key::Y, Modifiers::COMMAND);
    assert_eq!(screen.qso(id).name.as_deref(), Some("Jan"));

    // `F2` w tabeli otwiera komórkę i nie zapisuje QSO z formularza; cały tekst jest zaznaczony.
    screen.press(Key::F2);
    assert_eq!(screen.cell_text(), Some("Jan"));
    screen.write("Ola");
    assert_eq!(screen.cell_text(), Some("Ola"));
    screen.press(Key::F2);
    screen.press(Key::Escape);
    assert_eq!(screen.cell_text(), None);
    assert_eq!(screen.qso(id).name.as_deref(), Some("Jan"));
    assert_eq!(screen.app.journal_len(), 2);
    assert_eq!(screen.app.entry.callsign, "SP1ZZZ", "Esc keeps the form");
    assert!(table_has_focus(&screen.ctx));

    screen.press(Key::Escape);
    assert!(
        screen.has_focus("qso_entry_callsign"),
        "Esc leaves the table"
    );
    assert_eq!(screen.app.entry.callsign, "SP1ZZZ");
}

/// `Tab` zapisuje i przechodzi do następnej komórki, którą można edytować.
#[test]
fn v160_2b_tab_saves_and_goes_to_the_next_cell() {
    let (mut screen, id) = Screen::with_two();
    screen.go_to_row(id);
    screen.go_to("rst_s");
    screen.press(Key::Enter);
    screen.write("589");
    screen.press(Key::Tab);
    assert_eq!(screen.qso(id).rst_sent, "589");
    let cell = screen.app.log_view.grid.cell.as_ref().unwrap();
    assert_eq!((cell.id, cell.field), (id, CellField::RstRcvd));
    screen.press_with(Key::Tab, Modifiers::SHIFT);
    let cell = screen.app.log_view.grid.cell.as_ref().unwrap();
    assert_eq!(cell.field, CellField::RstSent);
}

/// Błąd zostaje przy komórce razem z tekstem, a sprzeczne pasmo i częstotliwość poprawia się
/// razem w oknie edycji.
#[test]
fn v160_2b_a_rejected_value_stays_in_the_cell() {
    let (mut screen, id) = Screen::with_two();
    write_as(&screen.app, ChangeOrigin::Api, id, |qso| {
        qso.freq = Some(14.025);
    });
    screen.go_to_row(id);
    screen.go_to("band");
    screen.press(Key::Enter);
    screen.write("40m");
    screen.press(Key::Enter);
    let cell = screen.app.log_view.grid.cell.as_ref().unwrap();
    let error = cell.error.clone().unwrap();
    assert!(error.contains("14.025") && error.contains("40m"), "{error}");
    assert_eq!(cell.text, "40m");
    assert!(screen.has_focus(CELL_ID));
    assert_eq!(screen.qso(id).band, "20m");

    screen.press_with(Key::Enter, Modifiers::COMMAND);
    let draft = screen.app.log_view.editing_qso.as_ref().unwrap();
    assert_eq!(draft.band, "40m", "the typed value goes to the window");
    screen.app.log_view.editing_text.as_mut().unwrap().frequency = "7,025".to_string();
    screen.app.save_edited_qso();
    let saved = screen.qso(id);
    assert_eq!((saved.band.as_str(), saved.freq), ("40m", Some(7.025)));
    let _ = screen.shown();
    assert!(table_has_focus(&screen.ctx), "back in the table");
}

#[test]
fn v160_2b_a_computed_column_says_why_it_is_not_edited() {
    let (mut screen, _) = Screen::with_two();
    screen.go_to("country");
    screen.press(Key::Enter);
    assert_eq!(screen.cell_text(), None);
    let message = screen.app.gui.chrome.status_message.clone().unwrap();
    assert!(message.contains("DXCC Entity"), "{message}");
}

/// Zmiana znaku liczy kraj od nowa i uprzedza o tym przed zapisem; strefa wpisana ręcznie
/// zostaje.
#[test]
fn v160_2b_a_new_callsign_shows_what_will_be_recounted() {
    let (mut screen, id) = Screen::with_two();
    load_countries(&mut screen.app);
    write_as(&screen.app, ChangeOrigin::Api, id, |qso| qso.cqz = Some(1));
    screen.go_to_row(id);
    screen.go_to("callsign");
    screen.press(Key::Enter);
    screen.write("DL5ABC");
    let cell = screen.app.log_view.grid.cell.as_ref().unwrap();
    assert!(cell.note.is_some(), "the change is announced");
    screen.press(Key::Enter);
    let saved = screen.qso(id);
    assert_eq!((saved.callsign.as_str(), saved.dxcc), ("DL5ABC", Some(230)));
    assert_eq!(saved.cqz, Some(1), "a zone entered by hand stays");
}

/// Potwierdzenie z czasu edycji komórki nie ginie, a zmiana tego samego pola pyta.
#[test]
fn v160_2b_a_cell_asks_about_a_field_changed_meanwhile() {
    let (mut screen, id) = Screen::with_two();
    show_all_columns(&mut screen.app);
    screen.go_to_row(id);
    screen.go_to("name");
    screen.press(Key::Enter);
    write_as(&screen.app, ChangeOrigin::Lan, id, |qso| {
        qso.name = Some("Ewa".to_string());
        qso.lotw_qsl_rcvd = "Y".to_string();
    });
    screen.write("Jan");
    screen.press(Key::Enter);
    assert!(screen.app.log_view.history.conflict.is_some());
    assert_eq!(screen.cell_text(), Some("Jan"));
    screen
        .app
        .answer_conflict(Some(crate::core::qso_change::OnConflict::Overwrite));
    let _ = screen.shown();
    let saved = screen.qso(id);
    assert_eq!(
        (saved.name.as_deref(), saved.lotw_qsl_rcvd.as_str()),
        (Some("Jan"), "Y")
    );
    assert_eq!(screen.cell_text(), None);
    assert!(table_has_focus(&screen.ctx));
}

#[test]
fn v160_2b_a_range_is_deleted_and_restored_from_the_keyboard() {
    let mut screen = Screen::with_many(6);
    let ids = screen.app.log.result.as_ref().unwrap().ids.clone();
    screen.go_to_row(ids[1]);
    screen.press_with(Key::ArrowDown, Modifiers::SHIFT);
    screen.press_with(Key::ArrowDown, Modifiers::SHIFT);
    screen.press_with(Key::ArrowUp, Modifiers::SHIFT);
    let selected = screen.app.log_view.selected_qso_ids.clone();
    assert_eq!(selected, std::collections::HashSet::from([ids[1], ids[2]]));
    screen.press(Key::Delete);
    assert!(screen.app.log_view.confirm_bulk_delete);
    assert_eq!(
        screen.app.journal_len(),
        6,
        "nothing is deleted before the answer"
    );
    screen.press(Key::Enter);
    assert_eq!(screen.app.journal_len(), 4);
    assert!(table_has_focus(&screen.ctx));
    screen.press_with(Key::Z, Modifiers::COMMAND);
    assert_eq!(screen.app.journal_len(), 6);

    // Bez zaznaczenia pytanie dotyczy aktywnego wiersza, a `Esc` je zamyka i niczego nie zmienia.
    screen.press(Key::Delete);
    assert_eq!(screen.app.log_view.selected_qso_ids.len(), 1);
    screen.press(Key::Escape);
    assert!(!screen.app.log_view.confirm_bulk_delete);
    assert!(screen.app.log_view.selected_qso_ids.is_empty());
    assert_eq!(screen.app.journal_len(), 6);
    assert!(table_has_focus(&screen.ctx));
}

/// Kryterium Bramki `#2`: zmiana zbiorcza z podglądem, jedną transakcją i jednym cofnięciem,
/// także po zamknięciu programu.
#[test]
fn v160_2b_a_bulk_change_is_previewed_saved_and_undone_once() {
    let mut screen = Screen::with_many(4);
    let ids = screen.app.log.result.as_ref().unwrap().ids.clone();
    write_as(&screen.app, ChangeOrigin::Api, ids[0], |qso| {
        qso.freq = Some(14.025);
    });
    write_as(&screen.app, ChangeOrigin::Api, ids[1], |qso| {
        qso.band = "40m".to_string();
    });
    let before: Vec<QsoRecord> = ids.iter().map(|id| screen.qso(*id)).collect();
    screen.go_to("band");
    screen.press_with(Key::A, Modifiers::COMMAND);
    screen.press_with(Key::Enter, Modifiers::SHIFT);
    screen.write("40m");
    let tree = screen.shown();
    let texts = tree.label_texts();
    let counts = "Will change: 2. Unchanged: 1. Rejected: 1.";
    assert!(texts.iter().any(|t| t == counts), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("20m → 40m")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("14.025 MHz")), "{texts:?}");
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());

    // Pierwszy `Enter` przechodzi do przycisku, dopiero drugi zapisuje.
    screen.press(Key::Enter);
    assert!(screen.app.log_view.grid.bulk.is_some());
    screen.press(Key::Enter);
    assert!(screen.app.log_view.grid.bulk.is_none());
    let bands: Vec<String> = ids.iter().map(|id| screen.qso(*id).band).collect();
    assert_eq!(bands, ["20m", "40m", "40m", "40m"]);

    let Screen { app, dir, .. } = screen;
    drop(app);
    let mut app = start(dir.path());
    app.perform_undo();
    let after: Vec<QsoRecord> = ids.iter().map(|id| stored(&app, *id).unwrap()).collect();
    assert_eq!(after, before);
    super::change_history::assert_equal_to_a_rebuild(&mut app);
}

/// Kryterium Bramki `#2`: całe QSO, poprawka i cofnięcie bez myszy.
#[test]
fn v160_2b_a_qso_is_logged_corrected_and_undone_without_a_mouse() {
    let (mut screen, _) = Screen::with_two();
    screen.press(Key::Escape);
    screen.write("SP9NEW");
    screen.press(Key::Enter);
    assert_eq!(screen.app.journal_len(), 3);
    let last = screen.app.journal_rows();
    let last = last
        .iter()
        .find(|q| q.callsign == "SP9NEW")
        .unwrap()
        .id
        .unwrap();

    screen.press_with(Key::O, Modifiers::COMMAND);
    let open = screen.app.log_view.editing_qso.as_ref().unwrap();
    assert_eq!(open.id, Some(last));
    screen.press(Key::End);
    screen.write("X");
    screen.press(Key::Enter);
    assert!(screen.app.log_view.editing_qso.is_none(), "Enter saves");
    assert_eq!(screen.qso(last).callsign, "SP9NEWX");
    assert!(screen.has_focus("qso_entry_callsign"));

    // `Esc` zamyka okno bez zapisu i też wraca do pola znaku.
    screen.press_with(Key::O, Modifiers::COMMAND);
    screen.write("Y");
    screen.press(Key::Escape);
    assert_eq!(screen.qso(last).callsign, "SP9NEWX");
    assert!(screen.has_focus("qso_entry_callsign"));

    screen.focus_table();
    screen.press_with(Key::Z, Modifiers::COMMAND);
    assert_eq!(screen.qso(last).callsign, "SP9NEW");
}

/// Po restarcie „ostatnie QSO” to ostatni wpis operatora, a nie nowszy import.
#[test]
fn v160_2b_the_last_qso_is_the_operators_own() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = log_with_two(dir.path());
    let own = app
        .services
        .log_db
        .lock()
        .unwrap()
        .last_own_qso("DEFAULT")
        .unwrap();
    app.services
        .ingestor
        .ingest(station("JA1IMP", "15m", 339), QsoOrigin::WsjtX)
        .unwrap();
    drop(app);
    let mut app = start(dir.path());
    app.edit_last_qso();
    let open = app.log_view.editing_qso.as_ref().unwrap();
    assert_eq!((open.id, open.callsign.as_str()), (own, "DL1XYZ"));

    let mut empty = qso_form_test_app();
    empty.gui.appearance.language = crate::core::i18n::Language::En;
    empty.edit_last_qso();
    let message = empty.gui.chrome.status_message.clone().unwrap();
    assert_eq!(message, text(key::GRID_NO_LAST_QSO));
}

/// Pola, których okno edycji nie miało: częstotliwość, strefa CQ i IOTA.
#[test]
fn v160_2b_the_edit_window_checks_the_same_fields() {
    let (mut screen, id) = Screen::with_two();
    screen.app.open_qso_editor(id);
    let tree = screen.shown();
    let fields = tree.names_with_role(egui::accesskit::Role::TextInput);
    for name in [key::QSO_FREQ, key::GEO_CQ_ZONE, key::QSO_IOTA] {
        assert!(fields.iter().any(|f| f == text(name)), "{fields:?}");
    }
    screen.app.log_view.editing_text.as_mut().unwrap().frequency = "7.01".to_string();
    screen.app.save_edited_qso();
    assert!(
        screen.app.log_view.editing_qso.is_some(),
        "a conflict keeps the window"
    );
    assert_eq!(screen.qso(id).freq, None);
    let texts = screen.app.log_view.editing_text.as_mut().unwrap();
    texts.frequency = "14,01".to_string();
    texts.cq_zone = "15".to_string();
    screen.app.save_edited_qso();
    let saved = screen.qso(id);
    assert_eq!((saved.freq, saved.cqz), (Some(14.01), Some(15)));
}

/// `F-MED-12`: przejście do dziennika aktywuje jego zakładkę w doku.
#[test]
fn v160_2b_going_to_the_log_activates_its_tab() {
    let mut app = qso_form_test_app();
    let tabs = vec!["log".to_string(), "qso".to_string()];
    app.gui.workspace.dock_state = egui_dock::DockState::new(tabs);
    app.views.panel_log.visible = true;
    let active = |app: &mut SpLogApp| {
        let dock = &mut app.gui.workspace.dock_state;
        dock.find_active_focused().map(|(_, tab)| tab.clone())
    };
    app.focus_qso_entry();
    assert_eq!(active(&mut app).as_deref(), Some("qso"));
    app.focus_logbook();
    assert_eq!(active(&mut app).as_deref(), Some("log"));
    app.focus_qso_entry();
    app.drill_down(crate::gui::drill_filter::DrillFilter::Band(
        "20m".to_string(),
    ));
    assert_eq!(active(&mut app).as_deref(), Some("log"));
    assert!(app.views.panel(Tile::Log).visible);
}

/// Panel „zrobione” widzi samo potwierdzenie QSO, bez nowej łączności.
#[test]
fn v160_2b_a_confirmation_refreshes_the_worked_panel() {
    let (mut screen, id) = Screen::with_two();
    screen.app.entry.callsign = "SP6ABC".to_string();
    screen.app.on_callsign_changed();
    let _ = screen.shown();
    let before = screen.app.entry.worked.key.clone().unwrap();
    write_as(&screen.app, ChangeOrigin::Confirmation, id, |qso| {
        qso.lotw_qsl_rcvd = "Y".to_string();
    });
    let _ = screen.shown();
    let known = &screen.app.entry.past_qsos_for_active_call;
    assert_eq!(known[0].lotw_qsl_rcvd, "Y");
    assert_ne!(screen.app.entry.worked.key.as_ref(), Some(&before));
}

/// Klik tylko ustawia aktywną komórkę (H-13), a dwuklik ją otwiera.
#[test]
fn v160_2b_a_double_click_edits_the_cell() {
    let (mut screen, id) = Screen::with_two();
    screen.press(Key::Escape);
    screen.app.entry.focus_callsign_requested = false;
    let mut output = screen.ctx.clone().run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    let shapes = {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1500.0, 1600.0),
            )),
            ..Default::default()
        };
        let mut output = screen
            .ctx
            .clone()
            .run_ui(input, |ui| draw(&mut screen.app, ui));
        output.textures_delta.clear();
        output.shapes
    };
    let at = s17g_text_rects(&shapes, "SP6ABC")[0].center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let _ = screen.frame(vec![egui::Event::PointerMoved(at)]);
    let _ = screen.frame(vec![button(true), button(false)]);
    assert_eq!(screen.app.log_view.grid.active, Some(id));
    assert!(!table_has_focus(&screen.ctx), "a click keeps the focus");
    let _ = screen.frame(vec![button(true), button(false)]);
    let _ = screen.frame(Vec::new());
    assert_eq!(screen.cell_text(), Some("SP6ABC"));
    assert!(screen.has_focus(CELL_ID) && !screen.has_focus(TABLE_ID));
}
