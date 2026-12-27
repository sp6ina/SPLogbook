// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Paleta poleceń (`v1.6.0` #2, `2B`): wyszukiwanie, ostatnio używane, nadawanie, pozycje
//! i niedostępność.

use super::change_history::{start, text};
use super::*;
use crate::core::database::Journal;
use crate::core::i18n::{Language, key, tr};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::command_palette::render_command_palette;
use crate::gui::palette_items::{PaletteItem, RECENT_LIMIT, Run, not_in_palette};
use crate::gui::shortcuts::AppAction;
use crate::gui::state::Tile;
use egui::{Event, Key, Modifiers};
use std::collections::BTreeSet;

fn frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<Event>) -> A11yTree {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1300.0, 900.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        render_command_palette(app, ui.ctx());
    });
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

fn press(ctx: &egui::Context, app: &mut SpLogApp, key: Key) {
    let _ = frame(ctx, app, s17g_key_tap(key, Modifiers::NONE));
}

/// Otwarta paleta z wczytaną listą dzienników.
fn open(ctx: &egui::Context, app: &mut SpLogApp, query: &str) {
    app.gui.chrome.open_command_palette();
    app.gui.chrome.command_palette_query = query.to_string();
    let _ = frame(ctx, app, Vec::new());
    let until = std::time::Instant::now() + SETTLE;
    while app.gui.palette.journals_pending.is_some() {
        assert!(std::time::Instant::now() < until, "the journals were read");
        std::thread::sleep(std::time::Duration::from_millis(2));
        let _ = frame(ctx, app, Vec::new());
    }
}

fn desk() -> (tempfile::TempDir, egui::Context, SpLogApp) {
    let dir = tempfile::tempdir().unwrap();
    let app = start(dir.path());
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    (dir, ctx, app)
}

fn rows(app: &SpLogApp) -> Vec<&PaletteItem> {
    let palette = &app.gui.palette;
    let rows = palette.rows.iter();
    rows.map(|row| &palette.items[row.item]).collect()
}

fn item<'a>(app: &'a SpLogApp, id: &str) -> &'a PaletteItem {
    let mut items = app.gui.palette.items.iter();
    items
        .find(|item| item.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

/// Każda akcja z rejestru skrótów jest w palecie albo na jawnej liście wyjątków.
#[test]
fn v160_2b_every_action_is_in_the_palette_or_listed_as_an_exception() {
    let (_dir, ctx, mut app) = desk();
    open(&ctx, &mut app, "");
    let items = &app.gui.palette.items;
    for action in AppAction::ALL {
        let of_action = |item: &&PaletteItem| match &item.run {
            Run::Action(run) => *run == action,
            Run::Command(index) => {
                crate::gui::command_palette::COMMANDS[*index].action == Some(action)
            }
            _ => false,
        };
        let found: Vec<_> = items.iter().filter(of_action).collect();
        let expected = usize::from(!not_in_palette(action));
        assert_eq!(found.len(), expected, "{action:?}");
        for item in found {
            assert_eq!(item.shortcut, app.shortcut_label(action), "{action:?}");
        }
    }
    let ids: BTreeSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids.len(), items.len(), "ids are unique");
    for item in items {
        assert!(!item.label.is_empty() && !tr(item.group, Language::En).is_empty());
    }
}

/// Każda karta i okno modułu otwiera się z palety.
#[test]
fn v160_2b_every_tile_opens_from_the_palette() {
    let (_dir, ctx, mut app) = desk();
    for (tile, command) in [
        (Tile::Vfo, key::CMD_VFO),
        (Tile::Qso, key::CMD_QSO_ENTRY),
        (Tile::Log, key::CMD_LOGBOOK),
        (Tile::Cluster, key::CMD_CLUSTER),
        (Tile::Bandmap, key::CMD_BANDMAP),
        (Tile::Solar, key::CMD_SOLAR_PANEL),
        (Tile::Satellites, key::CMD_SATELLITES),
        (Tile::WorldMap, key::CMD_WORLD_MAP),
        (Tile::Waterfall, key::CMD_WATERFALL),
        (Tile::Contest, key::CMD_CONTEST_MODULE),
        (Tile::Wsjtx, key::WSJTX_OPEN_WINDOW),
        (Tile::Js8Call, key::JS8_OPEN_WINDOW),
        (Tile::CwMacros, key::CMD_CW_TERMINAL),
        (Tile::Statistics, key::CMD_STATISTICS),
        (Tile::Awards, key::CMD_AWARDS_MATRIX),
        (Tile::Ledger, key::STATION_EQUIPMENT),
        (Tile::Assistant, key::MENU_OPERATOR_ASSISTANT),
    ] {
        app.views.panel_mut(tile).visible = false;
        open(&ctx, &mut app, "");
        let item = item(&app, command.as_str()).clone();
        app.run_palette_item(&ctx, &item);
        assert!(app.views.panel(tile).visible, "{tile:?}");
    }
}

/// Kryterium: samo `Ctrl+Shift+P`, `Enter` ani wpisanie nazwy z `Enter` nie nadaje.
#[test]
fn v160_2b_a_transmitting_command_needs_an_arrow_or_the_mouse() {
    let (_dir, ctx, mut app) = desk();
    // Ręcznie dopisane do ustawień też się nie pokaże jako ostatnio używane.
    app.config.palette.recent = vec!["cmd.ptt_on".into()];
    let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    let _ = frame(&ctx, &mut app, s17g_key_tap(Key::P, ctrl_shift));
    assert!(app.gui.chrome.show_command_palette);
    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.ptt.last_outcome, None);

    open(&ctx, &mut app, text(key::CMD_PTT_ON));
    assert!(rows(&app)[0].transmits, "the exact name comes first");
    assert_eq!(app.selected_palette_row(), None);
    for wanted in [Key::ArrowUp, Key::Enter] {
        press(&ctx, &mut app, wanted);
        assert_eq!(app.ptt.last_outcome, None, "{wanted:?}");
        assert!(app.gui.chrome.show_command_palette);
    }
    press(&ctx, &mut app, Key::ArrowDown);
    assert_eq!(app.selected_palette_row(), Some(0));
    // Zmiana zapytania zdejmuje zaznaczenie polecenia, które nadaje.
    let _ = frame(&ctx, &mut app, vec![Event::Text(" ".into())]);
    assert_eq!(app.selected_palette_row(), None);
    press(&ctx, &mut app, Key::ArrowDown);
    press(&ctx, &mut app, Key::Enter);
    assert!(app.ptt.last_outcome.is_some(), "chosen with the arrow");
    // `Enter` na pustym polu wykonał pierwsze polecenie z listy; nadające nie doszło drugi raz.
    let recent = &app.config.palette.recent;
    assert_eq!(recent, &["cmd.new_qso", "cmd.ptt_on"], "never recorded");
    open(&ctx, &mut app, "");
    let mut recent = app.gui.palette.rows.iter().filter(|row| row.recent);
    assert!(recent.all(|row| !app.gui.palette.items[row.item].transmits));
}

#[tokio::test]
async fn v160_2b_recent_commands_come_first_and_survive_a_restart() {
    let (dir, ctx, mut app) = desk();
    for command in [key::CMD_ABOUT, key::CMD_STATISTICS, key::CMD_ABOUT] {
        open(&ctx, &mut app, text(command));
        press(&ctx, &mut app, Key::Enter);
        assert!(!app.gui.chrome.show_command_palette);
        app.gui.chrome.show_about_window = false;
    }
    let expected = ["cmd.about", "cmd.statistics"];
    assert_eq!(app.config.palette.recent, expected);
    let path = app.paths.config_file_path.clone();
    drop(app);

    let stored = crate::core::station::AppConfig::load_without_secrets(&path);
    let stored = stored.unwrap().palette;
    assert_eq!(stored.recent, expected);
    let mut app = start(dir.path());
    app.config.palette = stored;
    open(&ctx, &mut app, "");
    let ids: Vec<&str> = rows(&app).iter().take(2).map(|i| i.id.as_str()).collect();
    assert_eq!(ids, expected);
    let total = app.gui.palette.rows.len();
    assert_eq!(
        total,
        app.gui.palette.items.len(),
        "nothing is listed twice"
    );

    app.set_palette_recent(true);
    assert_eq!(app.config.palette.recent, [] as [String; 0], "cleared");
    app.set_palette_recent(false);
    let about = item(&app, "cmd.about").clone();
    app.run_palette_item(&ctx, &about);
    assert_eq!(app.config.palette.recent, [] as [String; 0], "switched off");
    app.set_palette_recent(true);
    let ids: Vec<String> = app.gui.palette.items.iter().map(|i| i.id.clone()).collect();
    for id in ids
        .iter()
        .filter(|id| id.starts_with("theme:") || id.starts_with("entry:"))
    {
        let item = item_of(&app, id);
        app.run_palette_item(&ctx, &item);
    }
    assert!(app.config.palette.recent.len() <= RECENT_LIMIT);
}

fn item_of(app: &SpLogApp, id: &str) -> PaletteItem {
    app.palette_items()
        .into_iter()
        .find(|item| item.id == id)
        .unwrap()
}

/// Przełączenie dziennika i profilu pokazuje, na co przełącza; bieżący jest niedostępny.
#[test]
fn v160_2b_switching_shows_the_target() {
    let (_dir, ctx, mut app) = desk();
    let journal = Journal {
        id: "FIELD".into(),
        name: "Field day".into(),
        station_callsign: "SN0FD".into(),
        my_gridsquare: "JO81".into(),
        is_default: false,
        ..Journal::default()
    };
    app.services
        .log_db
        .lock()
        .unwrap()
        .create_journal(&journal)
        .unwrap();
    let mut profile = app.config.station.clone();
    profile.id = "portable".into();
    profile.name = "Portable".into();
    profile.callsign = "SP6INA/P".into();
    profile.gridsquare = "KO00".into();
    app.config.station_profiles.push(profile);

    open(&ctx, &mut app, "field day");
    let first = rows(&app)[0].clone();
    assert_eq!(first.id, "journal:FIELD");
    // Dziennik założony przez program ma w oknie nazwę w języku programu.
    let before = app.active_journal.shown_name(Language::En);
    assert_eq!(first.detail, format!("{before} → Field day · SN0FD · JO81"));
    let current = format!("journal:{}", app.active_journal.id);
    let reason = text(key::PALETTE_ALREADY_ACTIVE);
    assert_eq!(item(&app, &current).unavailable.as_deref(), Some(reason));
    let station = item(&app, "station:portable").clone();
    assert!(
        station.detail.contains("→ SP6INA/P · KO00"),
        "{}",
        station.detail
    );

    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.active_journal.id, "FIELD");
    app.run_palette_item(&ctx, &station);
    assert_eq!(app.config.station.callsign, "SP6INA/P");
}

/// Pozycja niedostępna jest widoczna z powodem, nie wykonuje się i nie zamyka palety.
#[test]
fn v160_2b_an_unavailable_command_says_why() {
    let (_dir, ctx, mut app) = desk();
    open(&ctx, &mut app, "");
    for (id, reason) in [
        ("undo", key::PALETTE_NOTHING_TO_UNDO),
        ("redo", key::PALETTE_NOTHING_TO_REDO),
        ("best_suggestion", key::PALETTE_NO_SUGGESTION),
        ("contest_mode", key::ENTRY_CMD_ERR_NO_SESSION),
        ("next_page", key::PALETTE_ONE_PAGE),
        ("qso.delete", key::PALETTE_NOTHING_SELECTED),
        ("cmd.save_qso", key::PALETTE_NO_CALLSIGN),
        ("cmd.disconnect_cluster", key::PALETTE_CLUSTER_OFF),
    ] {
        assert_eq!(
            item(&app, id).unavailable.as_deref(),
            Some(text(reason)),
            "{id}"
        );
    }
    open(&ctx, &mut app, text(key::CMD_DISCONNECT_CLUSTER));
    press(&ctx, &mut app, Key::Enter);
    assert!(app.gui.chrome.show_command_palette);
    let tree = frame(&ctx, &mut app, Vec::new());
    let status = tree.node(egui::Id::new("command_palette_status")).unwrap();
    let spoken = status.value().unwrap_or_default();
    assert!(spoken.contains(text(key::PALETTE_CLUSTER_OFF)), "{spoken}");
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
    // Stan mógł się zmienić po otwarciu: powód jest sprawdzany jeszcze raz.
    let mut stale = item(&app, "cmd.disconnect_cluster").clone();
    stale.unavailable = None;
    app.run_palette_item(&ctx, &stale);
    let toasts = app.gui.chrome.toasts.visible();
    assert!(
        toasts
            .last()
            .unwrap()
            .message
            .contains(text(key::PALETTE_CLUSTER_OFF))
    );
}

/// Polecenia pola znaku z `2A`: dokładny skutek przed `Enter`, a tekst w polu zostaje.
#[tokio::test]
async fn v160_2b_callsign_commands_work_from_the_palette() {
    let (_dir, ctx, mut app) = desk();
    app.entry.callsign = "SP6ABC".into();
    open(&ctx, &mut app, "14025");
    let first = rows(&app)[0].clone();
    assert!(
        first.detail.ends_with("kHz · 20 m · CW"),
        "{}",
        first.detail
    );
    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.entry.band, "20m");
    assert_eq!(app.cat.rig_state.frequency_hz, 14_025_000);
    assert_eq!(app.entry.callsign, "SP6ABC");

    open(&ctx, &mut app, "40m");
    assert_eq!(rows(&app)[0].id, "entry:40M");
    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.entry.band, "40m");
    open(&ctx, &mut app, "ft8");
    assert_eq!(rows(&app)[0].id, "entry:FT8", "the exact name is first");
    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.entry.mode, "FT8");

    open(&ctx, &mut app, "99999999");
    assert!(rows(&app)[0].unavailable.is_some(), "out of band");
    press(&ctx, &mut app, Key::Enter);
    assert!(app.gui.chrome.show_command_palette);
}

/// Wyszukiwanie w każdym języku znajduje polecenie po jego nazwie, także bez znaków
/// diakrytycznych, a skrót pochodzi z ustawień operatora.
#[test]
fn v160_2b_every_name_finds_its_command() {
    let (_dir, ctx, mut app) = desk();
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        open(&ctx, &mut app, "");
        let labels: Vec<String> = rows(&app).iter().map(|i| i.label.clone()).collect();
        for label in labels.iter().step_by(7) {
            app.gui.chrome.command_palette_query.clone_from(label);
            app.refresh_palette(&ctx);
            assert_eq!(&rows(&app)[0].label, label, "{lang:?}");
        }
    }
    app.gui.appearance.language = Language::Pl;
    let refresh = tr(key::CMD_REFRESH_LOG, Language::Pl);
    open(&ctx, &mut app, "odswiez");
    let row = &app.gui.palette.rows[0];
    assert_eq!(app.gui.palette.items[row.item].label, refresh);
    assert_eq!(row.marked.len(), "odswiez".len(), "the match is marked");
}

/// Klatka z otwartą paletą nie buduje listy ani wyniku od nowa.
#[test]
fn v160_2b_the_list_is_built_only_after_a_change() {
    let (_dir, ctx, mut app) = desk();
    open(&ctx, &mut app, "log");
    let mark = |app: &mut SpLogApp| app.gui.palette.items[0].label = "MARK".into();
    mark(&mut app);
    let rows = app.gui.palette.rows.clone();
    for _ in 0..3 {
        let _ = frame(&ctx, &mut app, Vec::new());
    }
    assert_eq!(app.gui.palette.items[0].label, "MARK");
    assert_eq!(app.gui.palette.rows, rows);
    press(&ctx, &mut app, Key::Escape);
    let _ = frame(&ctx, &mut app, Vec::new());
    assert!(
        app.gui.palette.items.is_empty(),
        "a closed palette keeps nothing"
    );
}

/// `Enter` na przełączniku okna przełącza go i nie wykonuje zaznaczonego polecenia.
#[test]
fn v160_2b_keys_of_another_control_do_not_run_a_command() {
    let (_dir, ctx, mut app) = desk();
    open(&ctx, &mut app, text(key::CMD_ABOUT));
    assert_eq!(app.selected_palette_row(), Some(0));
    let field = egui::Id::new("modal_dialog_focus");
    let mut remembered = app.config.palette.remember_recent;
    for _ in 0..4 {
        press(&ctx, &mut app, Key::Tab);
        assert!(!ctx.memory(|m| m.has_focus(field)));
        press(&ctx, &mut app, Key::Enter);
        if !app.gui.chrome.show_command_palette {
            // Krzyżyk okna też jest kontrolką: zamyka paletę i nic nie wykonuje.
            open(&ctx, &mut app, text(key::CMD_ABOUT));
        }
        assert!(!app.gui.chrome.show_about_window);
        if app.config.palette.remember_recent != remembered {
            remembered = !remembered;
            assert!(!remembered, "the switch was reached and changed");
            return;
        }
    }
    panic!("the switch is not reachable with Tab");
}

/// Paleta i komunikat o przełączeniu nazywają pierwszy dziennik w języku programu.
#[test]
fn v160_6_1_the_palette_names_the_first_journal_in_the_language_of_the_program() {
    let (_dir, ctx, mut app) = desk();
    let club = Journal {
        id: "CLUB".into(),
        name: "Club".into(),
        station_callsign: "SP6KLB".into(),
        is_default: false,
        ..Journal::default()
    };
    let home = app.active_journal.clone();
    app.services
        .db
        .write_blocking(move |db| db.create_journal(&club))
        .unwrap();
    app.gui.appearance.language = Language::Cs;
    open(&ctx, &mut app, "");
    assert!(item(&app, "journal:DEFAULT").label.contains("Hlavní deník"));
    let detail = &item(&app, "journal:CLUB").detail;
    assert!(detail.contains("Hlavní deník"), "{detail}");
    app.switch_active_journal(home);
    let toast = app.gui.chrome.toasts.iter().last().unwrap();
    assert!(toast.message.contains("Hlavní deník"), "{}", toast.message);
}
