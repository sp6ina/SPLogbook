// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolejka „Do zawołania” w aplikacji (`v1.6.0` #4, `4A` commit 4): jedno kliknięcie to jedno
//! `Reply`, a sama kolejka nigdy nie nadaje.

use super::callers::{NOON, Station, draw, en, hear, reply_to, row, station};
use super::*;
use crate::core::i18n::{Language, Msg, key};
use crate::digital::call_queue::Readiness;
use crate::digital::wsjtx::SpecialOperation;
use crate::gui::shortcuts::AppAction;
use crate::gui::state::callers::WsjtxView;

fn queue(app: &SpLogApp) -> Vec<String> {
    let items = app.digital.wsjtx.queue.list.items().iter();
    items.map(|item| item.call.clone()).collect()
}

/// Numer stacji w kolejce.
fn number(app: &SpLogApp, call: &str) -> u64 {
    let mut items = app.digital.wsjtx.queue.list.items().iter();
    items.find(|item| item.call == call).unwrap().number
}

fn state(app: &mut SpLogApp, call: &str) -> Readiness {
    let now = app.feeds.clock.now().unix;
    let rows = app.queue_rows(now, false);
    let found = rows.into_iter().find(|row| row.call == call);
    found.unwrap().readiness
}

/// Program z kolejką na ekranie: JA1XX i JA2XX wołają CQ, a K9XX jeszcze nie było słychać.
pub(super) fn queued() -> Station {
    let mut station = station();
    let app = &mut station.app;
    hear(
        app,
        "WSJT-X",
        14_074_000,
        &["CQ JA1XX PM95", "CQ JA2XX PM96"],
    );
    for call in ["K9XX", "JA1XX", "JA2XX"] {
        assert!(app.enqueue_call(call, "", ""));
    }
    app.digital.wsjtx.callers.view = WsjtxView::Queue;
    let _ = std::mem::take(&mut app.gui.chrome.toasts);
    station
}

/// Ustawia fokus na przycisku o nazwie `name` (albo zaczynającej się od niej) i trzyma
/// Enter: pierwsze wciśnięcie i pięć powtórzeń klawiatury.
pub(super) fn hold_enter(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    view: &mut dyn FnMut(&mut SpLogApp, &mut egui::Ui),
    name: &str,
) {
    ctx.enable_accesskit();
    let mut update = None;
    for _ in 0..3 {
        let mut output = ctx.run_ui(s17g_input(Vec::new()), |ui| view(app, ui));
        output.textures_delta.clear();
        update = output.platform_output.accesskit_update;
    }
    let update = update.unwrap();
    let named = |exact: bool| {
        let mut nodes = update.nodes.iter();
        nodes.find(|(_, node)| {
            let label = node.label().unwrap_or_default();
            let found = label == name || (!exact && label.starts_with(name));
            found && node.role() == egui::accesskit::Role::Button
        })
    };
    let button = named(true).or_else(|| named(false));
    let focus = egui::accesskit::ActionRequest {
        action: egui::accesskit::Action::Focus,
        target_tree: update.tree_id,
        target_node: button.unwrap_or_else(|| panic!("no button {name}")).0,
        data: None,
    };
    s17g_frame(
        ctx,
        app,
        vec![egui::Event::AccessKitActionRequest(focus)],
        view,
    );
    for _ in 0..6 {
        let enter = key_press(egui::Key::Enter, egui::Modifiers::NONE);
        s17g_frame(ctx, app, vec![enter], view);
    }
    let release = egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    s17g_frame(ctx, app, vec![release], view);
}

/// Przytrzymany Enter na każdym przycisku, który nadaje, to jedno polecenie; także za drugim
/// razem, gdy okno pokazuje już wynik poprzedniego.
#[tokio::test]
async fn v160_4a_a_held_key_answers_once() {
    for (view, name) in [
        (WsjtxView::Decodes, key::WSJTX_REPLY),
        (WsjtxView::Stations, key::WSJTX_REPLY),
        (WsjtxView::Queue, key::QUEUE_CALL_NEXT),
    ] {
        let mut station = queued();
        station.app.digital.wsjtx.callers.view = view;
        let ctx = egui::Context::default();
        let name = en(name).split('{').next().unwrap();
        hold_enter(&ctx, &mut station.app, &mut super::callers::window, name);
        assert_eq!(s8_sent(&mut station.rx).len(), 1, "{view:?}");
        if view != WsjtxView::Queue {
            hold_enter(&ctx, &mut station.app, &mut super::callers::window, name);
            assert_eq!(s8_sent(&mut station.rx).len(), 1, "{view:?} again");
        }
    }
}

fn status_of(id: &str, change: impl FnOnce(&mut WsjtxStatus)) -> WsjtxMessage {
    let mut status = WsjtxStatus {
        id: id.to_string(),
        dial_freq: 14_074_000,
        mode: "FT8".to_string(),
        ..WsjtxStatus::default()
    };
    change(&mut status);
    WsjtxMessage::Status(Box::new(status))
}

/// Wciska i puszcza przycisk o podanym napisie.
fn click(ctx: &egui::Context, app: &mut SpLogApp, text: &str) {
    for _ in 0..3 {
        draw(ctx, app, Vec::new());
    }
    let shapes = draw(ctx, app, Vec::new());
    let found = s17g_text_rects(&shapes, text);
    assert!(
        !found.is_empty(),
        "{text}: {:?}",
        super::map::texts(&shapes)
    );
    let at = found[0].center();
    draw(ctx, app, vec![egui::Event::PointerMoved(at)]);
    draw(ctx, app, vec![s17g_pointer(at, true)]);
    draw(ctx, app, vec![s17g_pointer(at, false)]);
}

fn call_next(call: &str) -> String {
    let text = Msg::new(key::QUEUE_CALL_NEXT).arg("call", call);
    text.text(Language::En)
}

/// „Zawołaj następną” pokazuje znak pierwszej stacji, którą da się zawołać, i woła właśnie ją.
#[tokio::test]
async fn v160_4a_call_next_shows_the_callsign_and_sends_one_reply() {
    let Station {
        mut app, mut rx, ..
    } = queued();
    assert_eq!(state(&mut app, "K9XX"), Readiness::NeverHeard);
    let ctx = egui::Context::default();
    click(&ctx, &mut app, &call_next("JA1XX"));
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", "CQ JA1XX PM95")]);
    for _ in 0..20 {
        draw(&ctx, &mut app, Vec::new());
    }
    assert_eq!(s8_sent(&mut rx), [], "one click, one packet");
}

/// Między wciśnięciem a puszczeniem pierwsza stacja się zmieniła: nikt nie jest wołany.
#[tokio::test]
async fn v160_4a_call_next_never_calls_a_station_that_was_not_shown() {
    let Station {
        mut app, mut rx, ..
    } = queued();
    let ctx = egui::Context::default();
    for _ in 0..3 {
        draw(&ctx, &mut app, Vec::new());
    }
    let shapes = draw(&ctx, &mut app, Vec::new());
    let at = s17g_text_rects(&shapes, &call_next("JA1XX"))[0].center();
    draw(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
    draw(&ctx, &mut app, vec![s17g_pointer(at, true)]);
    hear(&mut app, "WSJT-X", 14_074_000, &["K2XX JA1XX -05"]);
    let shapes = draw(&ctx, &mut app, Vec::new());
    assert_ne!(s17g_text_rects(&shapes, &call_next("JA2XX")), []);
    draw(&ctx, &mut app, vec![s17g_pointer(at, false)]);
    assert_eq!(s8_sent(&mut rx), []);
}

/// CQ starsze niż dwa okresy, zajęta i cicha stacja: przycisk nie działa, a powód jest podany.
#[tokio::test]
async fn v160_4a_a_station_that_cannot_be_called_says_why() {
    let Station {
        mut app,
        mut rx,
        clock,
        ..
    } = queued();
    hear(&mut app, "WSJT-X", 14_074_000, &["K2XX JA2XX -05"]);
    let with = "K2XX".to_string();
    assert_eq!(state(&mut app, "JA2XX"), Readiness::Busy { with });
    clock.advance(45);
    assert_eq!(state(&mut app, "JA1XX"), Readiness::NoFreshCq);
    app.call_queued(number(&app, "JA1XX"), true);
    clock.advance(60);
    assert_eq!(state(&mut app, "JA1XX"), Readiness::Silent);
    app.call_queued(number(&app, "JA1XX"), true);
    assert_eq!(s8_sent(&mut rx), []);
    assert_eq!(app.gui.chrome.toasts.len(), 2);

    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..3 {
        texts = super::map::texts(&draw(&ctx, &mut app, Vec::new()));
    }
    for reason in [
        key::QUEUE_SILENT,
        key::QUEUE_NEVER_HEARD,
        key::QUEUE_NOBODY_READY,
    ] {
        let reason = en(reason);
        assert!(texts.iter().any(|text| text.contains(reason)), "{texts:?}");
    }
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Close {
            id: "WSJT-X".into(),
        }],
    );
    assert_eq!(state(&mut app, "JA1XX"), Readiness::NoProgram);
}

/// W trakcie QSO jedno kliknięcie nie wystarcza: dopiero drugie, nazwane, wysyła jeden pakiet.
#[tokio::test]
async fn v160_4a_calling_during_a_contact_needs_a_second_click() {
    let Station {
        mut app, mut rx, ..
    } = queued();
    let running = status_of("WSJT-X", |status| {
        status.dx_call = "K2XX".to_string();
        status.tx_enabled = true;
    });
    s8_feed(&mut app, vec![running]);
    let ctx = egui::Context::default();
    click(&ctx, &mut app, &call_next("JA1XX"));
    assert_eq!(s8_sent(&mut rx), []);
    let anyway = Msg::new(key::QUEUE_CALL_ANYWAY).arg("call", "JA1XX");
    click(&ctx, &mut app, &anyway.text(Language::En));
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", "CQ JA1XX PM95")]);
    assert_eq!(app.digital.wsjtx.queue.confirm, None);

    app.call_queued(number(&app, "JA2XX"), false);
    click(&ctx, &mut app, en(key::BTN_CANCEL));
    assert_eq!(app.digital.wsjtx.queue.confirm, None);
    assert_eq!(s8_sent(&mut rx), []);
}

/// Fox prowadzi własną kolejkę, więc ta jest tylko do podglądu; przy Hound jest ostrzeżenie.
#[tokio::test]
async fn v160_4a_fox_only_looks_and_hound_is_warned() {
    let Station {
        mut app, mut rx, ..
    } = queued();
    let ctx = egui::Context::default();
    for (mode, hint, sent) in [
        (SpecialOperation::Fox, key::QUEUE_FOX_HINT, 0),
        (SpecialOperation::Hound, key::QUEUE_HOUND_HINT, 1),
    ] {
        let status = status_of("WSJT-X", |status| status.special = Some(mode));
        s8_feed(&mut app, vec![status]);
        let mut texts = Vec::new();
        for _ in 0..3 {
            texts = super::map::texts(&draw(&ctx, &mut app, Vec::new()));
        }
        let hint = en(hint);
        assert!(texts.iter().any(|text| text.contains(hint)), "{texts:?}");
        app.call_queued(number(&app, "JA1XX"), true);
        assert_eq!(s8_sent(&mut rx).len(), sent, "{mode:?}");
    }
}

/// Zapisane QSO usuwa stację dla tego pasma i emisji; stare QSO z importu jej nie usuwa.
#[tokio::test]
async fn v160_4a_a_saved_contact_leaves_the_queue() {
    let Station { mut app, _dir, .. } = queued();
    app.digital.wsjtx.queue.list.clear();
    for band in ["20m", "40m"] {
        assert!(app.enqueue_call("JA1XX", band, "FT8"));
    }
    let save = |app: &mut SpLogApp, date: &str| {
        let mut qso = QsoRecord::new("JA1XX", "20m", "FT8");
        qso.qso_date = date.to_string();
        qso.time_on = "115900".to_string();
        app.handle_wsjtx_qso(qso);
        assert!(app.settle_log(SETTLE));
    };
    save(&mut app, "20200101");
    assert_eq!(queue(&app), ["JA1XX", "JA1XX"]);
    save(&mut app, "20261224");
    let left = app.digital.wsjtx.queue.list.items();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].band, "40m");
}

/// Dodaje tylko operator; program podpowiada potrzebne stacje, a dekody, alerty i zmiany listy
/// niczego nie wysyłają.
#[tokio::test]
async fn v160_4a_the_queue_never_fills_or_calls_by_itself() {
    let Station {
        mut app,
        mut rx,
        clock,
        ..
    } = station();
    app.config.callers.alerts = true;
    app.digital.wsjtx.callers.view = WsjtxView::Queue;
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    assert_eq!(queue(&app), Vec::<String>::new());
    let suggested = app.queue_suggestions(NOON);
    let calls: Vec<&str> = suggested.iter().map(|s| s.call.as_str()).collect();
    assert_eq!(calls, ["JA1XX"], "a new country is only suggested");

    assert!(app.enqueue_call("JA1XX", "20m", "FT8"));
    assert_eq!(app.queue_suggestions(NOON), []);
    let ctx = egui::Context::default();
    for n in 0..200_u32 {
        let letter = char::from(b'A' + (n % 26) as u8);
        let other = format!("CQ JA{}{letter}X PM95", n % 10);
        hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95", &other]);
        app.digital.wsjtx.queue.by_need = n % 2 == 0;
        let first = number(&app, "JA1XX");
        app.digital.wsjtx.queue.list.shift(first, n % 3 == 0);
        draw(&ctx, &mut app, Vec::new());
        clock.advance(1);
    }
    assert_eq!(queue(&app), ["JA1XX"]);
    assert_eq!(s8_sent(&mut rx), []);
}

/// Polecenie z palety woła tylko stację, której znak okno już pokazuje. Inaczej otwiera okno.
#[tokio::test]
async fn v160_4a_the_command_opens_the_window_before_it_calls() {
    let Station {
        mut app,
        mut rx,
        clock,
        ..
    } = queued();
    let ctx = egui::Context::default();
    app.digital.wsjtx.callers.view = WsjtxView::Stations;
    app.run_action(&ctx, AppAction::CallNextQueued);
    assert_eq!(s8_sent(&mut rx), []);
    assert_eq!(app.digital.wsjtx.callers.view, WsjtxView::Queue);
    draw(&ctx, &mut app, Vec::new());
    app.run_action(&ctx, AppAction::CallNextQueued);
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", "CQ JA1XX PM95")]);

    app.digital.wsjtx.queue.selected = Some(number(&app, "JA2XX"));
    app.run_action(&ctx, AppAction::CallQueued);
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", "CQ JA2XX PM96")]);
    clock.advance(10);
    app.run_action(&ctx, AppAction::CallNextQueued);
    assert_eq!(s8_sent(&mut rx), [], "the list has not been drawn since");
}

/// Skróty nie mają wzorcowego klawisza, a przytrzymany klawisz woła raz.
#[tokio::test]
async fn v160_4a_a_held_key_calls_once() {
    let Station {
        mut app, mut rx, ..
    } = queued();
    let mut prefs = crate::core::shortcuts::ShortcutPrefs::default();
    for (action, key) in [
        (AppAction::CallNextQueued, "Ctrl+Shift+F9"),
        (AppAction::CallQueued, "Ctrl+Shift+F10"),
    ] {
        let registry = &app.gui.shortcuts.registry;
        assert_eq!(registry.label_for_action(action), None, "no default key");
        assert!(action.transmits(), "a new key needs a confirmation");
        let id = action.id().to_string();
        prefs.changes.insert(id.clone(), vec![key.to_string()]);
        prefs.transmit_confirmed.insert(id);
    }
    let chosen = crate::gui::app::app_shortcuts::load_shortcuts(&prefs);
    assert_eq!(chosen.rejected, []);
    app.gui.shortcuts = chosen;
    let ctx = egui::Context::default();
    let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        app.handle_input_and_shortcuts(ui.ctx());
        crate::gui::wsjtx_window::render_wsjtx_window(app, ui.ctx());
    };
    s17g_warm_up(&ctx, &mut app, &mut view);
    let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let down = key_press(egui::Key::F9, modifiers);
    for _ in 0..20 {
        s17g_frame(&ctx, &mut app, vec![down.clone()], &mut view);
    }
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", "CQ JA1XX PM95")]);
}

/// Przycisk ➕ przy stacji dodaje ją na jej paśmie i emisji; po ponownym starcie kolejka jest
/// pusta.
#[tokio::test]
async fn v160_4a_a_station_is_added_from_the_list_and_forgotten_at_exit() {
    let Station { mut app, .. } = station();
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    let ctx = egui::Context::default();
    click(&ctx, &mut app, "➕");
    let item = &app.digital.wsjtx.queue.list.items()[0];
    let added = (item.call.as_str(), item.band.as_str(), item.mode.as_str());
    assert_eq!(added, ("JA1XX", "20m", "FT8"));
    assert_eq!(row(&app, "JA1XX").band, "20m");
    app.save_station_config();
    let saved = serde_json::to_string(&app.config).unwrap();
    assert!(!saved.contains("JA1XX"), "the queue is never saved");
}

/// Każda kontrolka kolejki ma nazwę w każdym języku.
#[tokio::test]
async fn v160_4a_the_queue_is_named_for_a_screen_reader() {
    let Station { mut app, .. } = queued();
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_settle(&ctx, &mut app, super::callers::window);
        assert_eq!(tree.unnamed_controls(), Vec::<String>::new(), "{lang:?}");
        let buttons = tree.names_with_role(egui::accesskit::Role::Button);
        for call in ["JA1XX", "K9XX"] {
            assert!(buttons.iter().any(|b| b.ends_with(call)), "{buttons:?}");
        }
    }
}

/// Spot FT8 albo FT4 można dodać z listy klastra; spot CW nie ma tego przycisku, a bez nasłuchu
/// WSJT-X nie ma go żaden.
#[tokio::test]
async fn v160_4a_a_digital_spot_is_added_from_the_cluster() {
    let Station { mut app, .. } = station();
    app.cluster.spots.replace_all(vec![
        s9_spot("K1ABC", 14_074.0, "FT8 -10 dB"),
        s9_spot("K2ABC", 14_025.0, "CW"),
    ]);
    let ctx = egui::Context::default();
    let mut view = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut view);
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut view);
    // Pierwszy ➕ to przycisk paska nad tabelą, drugi stoi przy spocie FT8.
    let found = s17g_text_rects(&shapes, "➕");
    assert_eq!(found.len(), 2);
    let at = found[1].center();
    for event in [
        egui::Event::PointerMoved(at),
        s17g_pointer(at, true),
        s17g_pointer(at, false),
    ] {
        s17g_frame(&ctx, &mut app, vec![event], &mut view);
    }
    let item = &app.digital.wsjtx.queue.list.items()[0];
    let added = (item.call.as_str(), item.band.as_str(), item.mode.as_str());
    assert_eq!(added, ("K1ABC", "20m", "FT8"));
    app.digital.wsjtx.out = None;
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut view);
    let left = s17g_text_rects(&shapes, "➕");
    assert_eq!(left.len(), 1, "only the button of the toolbar");
}
